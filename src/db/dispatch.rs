use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use redb::{ReadableMultimapTable, ReadableTable};

use super::outbox::{due_stamp, txn_remove_event};
use super::{
    Db, DbContext, DbResult, WEBHOOK_OUTBOX, WEBHOOK_OUTBOX_BY_DUE, WEBHOOK_OUTBOX_BY_HOOK,
    WEBHOOKS, WriteTxn, mmap_insert, mmap_remove, txn_read_one, write_one,
};
use crate::models::{OutboxRow, WebhookEvent, WebhookRow};

/// One queued event claimed for a delivery try, with what the try needs from its webhook.
#[derive(Clone, Debug)]
pub struct Delivery {
    /// The outbox key of the event.
    pub key: String,
    /// The webhook the event is for.
    pub webhook_id: String,
    /// What happened.
    pub event: WebhookEvent,
    /// The JSON body to send as stored.
    pub body: String,
    /// Count of failed tries.
    pub attempts: u32,
    /// The URL the webhook calls.
    pub url: String,
    /// Hex of the random bytes that sign the body.
    pub secret: String,
}

/// Returns `at` as the text an outbox row stores.
#[must_use]
fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Returns whether `row` is due at `now`.
#[must_use]
fn is_due(row: &OutboxRow, now: DateTime<Utc>) -> bool {
    row.next_attempt_at
        .as_deref()
        .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
        .is_none_or(|at| at <= now)
}

/// Removes event `key` and its index entry inside an open write transaction.
fn txn_drop_event(txn: &WriteTxn<'_>, key: &str) -> DbResult<()> {
    if let Some(row) =
        txn_remove_event(txn, key).context("Failed to remove the outbox event row")?
    {
        mmap_remove(txn, WEBHOOK_OUTBOX_BY_HOOK, &row.webhook_id, key)
            .context("Failed to remove the outbox hook index row")?;
    }
    Ok(())
}

/// Removes every index entry whose event is gone, inside an open write transaction.
fn txn_drop_orphan_index_entries(txn: &WriteTxn<'_>) -> DbResult<()> {
    let events = txn
        .open_table(WEBHOOK_OUTBOX)
        .context("Failed to open the outbox table")?;
    let mut index = txn
        .open_multimap_table(WEBHOOK_OUTBOX_BY_HOOK)
        .context("Failed to open the outbox hook index")?;
    let mut orphans = Vec::new();
    for item in index
        .iter()
        .context("Failed to read the outbox hook index")?
    {
        let (hook, values) = item.context("Failed to read an outbox hook index entry")?;
        for value in values {
            let value = value.context("Failed to read an outbox hook index key")?;
            if events
                .get(value.value())
                .context("Failed to read the outbox event row")?
                .is_none()
            {
                orphans.push((hook.value().to_string(), value.value().to_string()));
            }
        }
    }
    for (hook, key) in orphans {
        index
            .remove(hook.as_str(), key.as_str())
            .context("Failed to remove the outbox hook index row")?;
    }
    Ok(())
}

impl Db {
    /// Handles up to `limit` of the oldest queued events due at `now`, at most one for each
    /// webhook and none for a webhook in `busy`. An event whose webhook is gone or disabled is
    /// removed, and so is one that cannot be decoded, along with any index entry left without an
    /// event. Any other is held back for `lease` and returned, so no second claim takes it while
    /// its try runs or the lease lasts.
    pub fn claim_deliveries(
        &self,
        now: DateTime<Utc>,
        lease: TimeDelta,
        limit: usize,
        busy: &HashSet<String>,
    ) -> DbResult<Vec<Delivery>> {
        let mut due = Vec::new();
        let mut undecodable = Vec::new();
        let mut dangling = Vec::new();
        let mut taken: HashSet<String> = HashSet::new();
        {
            let txn = self
                .db
                .begin_read()
                .context("Failed to begin a read transaction")?;
            let table = txn
                .open_table(WEBHOOK_OUTBOX)
                .context("Failed to open the outbox table")?;
            let index = txn
                .open_multimap_table(WEBHOOK_OUTBOX_BY_DUE)
                .context("Failed to open the due index")?;
            let hooks = txn
                .open_table(WEBHOOKS)
                .context("Failed to open the webhooks table")?;
            let bound = stamp(now);
            let mut stamps: BTreeMap<String, String> = BTreeMap::new();
            let due_keys = index
                .range(..=bound.as_str())
                .context("Failed to read the due index")?;
            for item in due_keys {
                let (at, values) = item.context("Failed to read a due index entry")?;
                for value in values {
                    let value = value.context("Failed to read a due index key")?;
                    stamps.insert(value.value().to_string(), at.value().to_string());
                }
            }
            let mut enabled: HashMap<String, bool> = HashMap::new();
            for (key, at) in stamps {
                if due.len() >= limit {
                    break;
                }
                let found = table
                    .get(key.as_str())
                    .context("Failed to read a due event")?;
                let Some(guard) = found else {
                    dangling.push((at, key));
                    continue;
                };
                let Ok(row) = serde_json::from_slice::<OutboxRow>(guard.value()) else {
                    undecodable.push((at, key));
                    continue;
                };
                if !is_due(&row, now) {
                    continue;
                }
                let live = match enabled.get(&row.webhook_id) {
                    Some(live) => *live,
                    None => {
                        let hook = hooks
                            .get(row.webhook_id.as_str())
                            .context("Failed to read the webhook row")?;
                        let live = match hook {
                            Some(guard) => {
                                serde_json::from_slice::<WebhookRow>(guard.value())
                                    .context("Failed to parse the webhook row")?
                                    .enabled
                            }
                            None => false,
                        };
                        enabled.insert(row.webhook_id.clone(), live);
                        live
                    }
                };
                if !live || (!busy.contains(&row.webhook_id) && taken.insert(row.webhook_id)) {
                    due.push(key);
                }
            }
        }
        if due.is_empty() && undecodable.is_empty() && dangling.is_empty() {
            return Ok(Vec::new());
        }
        let held_until = stamp(now + lease);
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        for (at, key) in &dangling {
            mmap_remove(&txn, WEBHOOK_OUTBOX_BY_DUE, at, key)
                .context("Failed to drop a stale due index entry")?;
        }
        for (at, key) in &undecodable {
            txn.open_table(WEBHOOK_OUTBOX)
                .context("Failed to open the outbox")?
                .remove(key.as_str())
                .context("Failed to drop an unreadable event")?;
            mmap_remove(&txn, WEBHOOK_OUTBOX_BY_DUE, at, key)
                .context("Failed to drop a stale due index entry")?;
            eprintln!("pomb: dropped a webhook event that could not be read");
        }
        if !undecodable.is_empty() {
            txn_drop_orphan_index_entries(&txn)
                .context("Failed to drop the orphaned outbox index entries")?;
        }
        let mut claimed = Vec::new();
        for key in due {
            let held = txn_read_one::<OutboxRow>(&txn, WEBHOOK_OUTBOX, &key)
                .context("Failed to read the outbox event row")?;
            let Some(mut row) = held else {
                continue;
            };
            if !is_due(&row, now) {
                continue;
            }
            let hook = txn_read_one::<WebhookRow>(&txn, WEBHOOKS, &row.webhook_id)
                .context("Failed to read the webhook row")?
                .filter(|hook| hook.enabled);
            let Some(hook) = hook else {
                txn_drop_event(&txn, &key).context("Failed to drop the outbox event")?;
                continue;
            };
            mmap_remove(&txn, WEBHOOK_OUTBOX_BY_DUE, due_stamp(&row), &key)
                .context("Failed to leave the old due stamp")?;
            mmap_insert(&txn, WEBHOOK_OUTBOX_BY_DUE, &held_until, &key)
                .context("Failed to index the lease stamp")?;
            row.next_attempt_at = Some(held_until.clone());
            write_one(&txn, WEBHOOK_OUTBOX, &key, &row)
                .context("Failed to write the outbox event row")?;
            claimed.push(Delivery {
                key,
                webhook_id: row.webhook_id,
                event: row.event,
                body: row.body,
                attempts: row.attempts,
                url: hook.url,
                secret: hook.secret,
            });
        }
        txn.commit().context("Failed to commit the transaction")?;
        Ok(claimed)
    }

    /// Removes event `key` once it needs no more tries.
    pub fn finish_delivery(&self, key: &str) -> DbResult<()> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        txn_drop_event(&txn, key).context("Failed to drop the outbox event")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(())
    }

    /// Records one more failed try of event `key` and makes `retry_at` its next try time. A missing event
    /// stays missing.
    pub fn retry_delivery(&self, key: &str, retry_at: DateTime<Utc>) -> DbResult<()> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let held = txn_read_one::<OutboxRow>(&txn, WEBHOOK_OUTBOX, key)
            .context("Failed to read the outbox event row")?;
        if let Some(mut row) = held {
            mmap_remove(&txn, WEBHOOK_OUTBOX_BY_DUE, due_stamp(&row), key)
                .context("Failed to leave the old due stamp")?;
            row.attempts += 1;
            row.next_attempt_at = Some(stamp(retry_at));
            mmap_insert(&txn, WEBHOOK_OUTBOX_BY_DUE, due_stamp(&row), key)
                .context("Failed to index the retry stamp")?;
            write_one(&txn, WEBHOOK_OUTBOX, key, &row)
                .context("Failed to write the outbox event row")?;
        }
        txn.commit().context("Failed to commit the transaction")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{META, NewWebhook, SCHEMA_VERSION, SCHEMA_VERSION_KEY};

    struct Fixture {
        _dir: tempfile::TempDir,
        db: Db,
        column: String,
        board: String,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let path = dir.path().join("claim.redb");
            let db = Db::connect(path.to_str().expect("utf8")).expect("connect");
            let owner = db.create_user("admin").expect("admin");
            let board = db.create_board(&owner, "Hooks").expect("board");
            let column = db.create_column(&board, "Todo", None).expect("column");
            Self {
                _dir: dir,
                db,
                column,
                board,
            }
        }

        fn webhook(&self) -> WebhookRow {
            self.db
                .create_webhook(NewWebhook {
                    board_id: self.board.clone(),
                    name: "Hook".to_string(),
                    url: "https://example.com/hook".to_string(),
                    events: vec![WebhookEvent::TaskCreated],
                    column_id: None,
                    enabled: true,
                })
                .expect("webhook")
        }

        fn queue(&self, name: &str) {
            self.db
                .create_task(&self.column, None, name, 1, None)
                .expect("task");
        }

        fn claim(&self, limit: usize, busy: &HashSet<String>) -> Vec<Delivery> {
            self.db
                .claim_deliveries(Utc::now(), TimeDelta::seconds(30), limit, busy)
                .expect("claim")
        }
    }

    #[test]
    fn claim_deliveries_should_take_one_event_for_each_webhook() {
        let fx = Fixture::new();
        let first = fx.webhook();
        let second = fx.webhook();
        fx.queue("One");
        fx.queue("Two");
        let claimed = fx.claim(10, &HashSet::new());
        let mut hooks: Vec<_> = claimed.iter().map(|d| d.webhook_id.clone()).collect();
        hooks.sort();
        let mut expected = vec![first.id, second.id];
        expected.sort();
        assert_eq!(hooks, expected);
    }

    #[test]
    fn claim_deliveries_should_skip_a_busy_webhook() {
        let fx = Fixture::new();
        let busy = fx.webhook();
        let free = fx.webhook();
        fx.queue("One");
        let claimed = fx.claim(10, &HashSet::from([busy.id.clone()]));
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].webhook_id, free.id);
        assert_eq!(fx.db.webhook_outbox(&busy.id).expect("outbox").len(), 1);
    }

    #[test]
    fn claim_deliveries_should_drop_an_unreadable_event_and_keep_scanning() {
        let fx = Fixture::new();
        let hook = fx.webhook();
        fx.queue("Readable");
        let txn = fx.db.db.begin_write().expect("write");
        txn.open_table(WEBHOOK_OUTBOX)
            .expect("table")
            .insert("00000000000000000000", b"not json".as_slice())
            .expect("insert");
        txn.open_multimap_table(WEBHOOK_OUTBOX_BY_DUE)
            .expect("due index")
            .insert("", "00000000000000000000")
            .expect("insert");
        txn.commit().expect("commit");
        let claimed = fx.claim(10, &HashSet::new());
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].webhook_id, hook.id);
        let txn = fx.db.db.begin_read().expect("read");
        let table = txn.open_table(WEBHOOK_OUTBOX).expect("table");
        assert!(table.get("00000000000000000000").expect("get").is_none());
    }

    #[test]
    fn claim_deliveries_should_drop_the_index_entry_of_an_unreadable_event() {
        let fx = Fixture::new();
        let hook = fx.webhook();
        fx.queue("Readable");
        let txn = fx.db.db.begin_write().expect("write");
        txn.open_table(WEBHOOK_OUTBOX)
            .expect("table")
            .insert("00000000000000000000", b"not json".as_slice())
            .expect("insert");
        txn.open_multimap_table(WEBHOOK_OUTBOX_BY_DUE)
            .expect("due index")
            .insert("", "00000000000000000000")
            .expect("insert");
        txn.open_multimap_table(WEBHOOK_OUTBOX_BY_HOOK)
            .expect("index")
            .insert(hook.id.as_str(), "00000000000000000000")
            .expect("insert");
        txn.commit().expect("commit");
        let claimed = fx.claim(10, &HashSet::new());
        assert_eq!(claimed.len(), 1);
        let txn = fx.db.db.begin_read().expect("read");
        let index = txn
            .open_multimap_table(WEBHOOK_OUTBOX_BY_HOOK)
            .expect("index");
        let keys: Vec<String> = index
            .get(hook.id.as_str())
            .expect("get")
            .map(|guard| guard.expect("value").value().to_string())
            .collect();
        assert_eq!(keys.len(), 1);
        assert_ne!(keys[0], "00000000000000000000");
    }

    #[test]
    fn claim_deliveries_should_drain_a_disabled_webhook_in_one_claim() {
        let fx = Fixture::new();
        let hook = fx.webhook();
        fx.queue("One");
        fx.queue("Two");
        fx.queue("Three");
        let mut off = hook.clone();
        off.enabled = false;
        let txn = fx.db.db.begin_write().expect("write");
        write_one(&txn, WEBHOOKS, &hook.id, &off).expect("write");
        txn.commit().expect("commit");
        let claimed = fx.claim(10, &HashSet::new());
        assert!(claimed.is_empty());
        assert!(fx.db.webhook_outbox(&hook.id).expect("outbox").is_empty());
        assert!(due_index(&fx.db).is_empty());
    }

    #[test]
    fn claim_deliveries_should_drop_a_due_index_entry_without_an_event() {
        let fx = Fixture::new();
        fx.webhook();
        fx.queue("Readable");
        let txn = fx.db.db.begin_write().expect("write");
        txn.open_multimap_table(WEBHOOK_OUTBOX_BY_DUE)
            .expect("due index")
            .insert("", UNREADABLE_KEY)
            .expect("insert");
        txn.commit().expect("commit");
        assert_eq!(fx.claim(10, &HashSet::new()).len(), 1);
        assert!(
            due_index(&fx.db)
                .iter()
                .all(|(_, key)| key != UNREADABLE_KEY)
        );
    }

    const UNREADABLE_KEY: &str = "00000000000000000000";

    fn due_index(db: &Db) -> Vec<(String, String)> {
        let txn = db.db.begin_read().expect("read");
        let index = txn
            .open_multimap_table(WEBHOOK_OUTBOX_BY_DUE)
            .expect("due index");
        let mut entries = Vec::new();
        for item in index.iter().expect("iter") {
            let (at, values) = item.expect("item");
            for value in values {
                entries.push((
                    at.value().to_string(),
                    value.expect("value").value().to_string(),
                ));
            }
        }
        entries
    }

    fn indexed_rows(db: &Db, hook: &str) -> Vec<(String, String)> {
        let mut entries: Vec<_> = db
            .webhook_outbox(hook)
            .expect("outbox")
            .into_iter()
            .map(|row| (row.next_attempt_at.unwrap_or_default(), row.id))
            .collect();
        entries.sort();
        entries
    }

    #[test]
    fn claim_deliveries_should_leave_a_backed_off_row_unread() {
        let fx = Fixture::new();
        fx.webhook();
        let later = stamp(Utc::now() + TimeDelta::hours(1));

        // Store unreadable bytes under a due stamp in the future
        let txn = fx.db.db.begin_write().expect("write");
        txn.open_table(WEBHOOK_OUTBOX)
            .expect("table")
            .insert(UNREADABLE_KEY, b"not json".as_slice())
            .expect("insert");
        txn.open_multimap_table(WEBHOOK_OUTBOX_BY_DUE)
            .expect("due index")
            .insert(later.as_str(), UNREADABLE_KEY)
            .expect("insert");
        txn.commit().expect("commit");

        // Claim and check that the row was neither claimed nor dropped
        assert!(fx.claim(10, &HashSet::new()).is_empty());
        let txn = fx.db.db.begin_read().expect("read");
        let table = txn.open_table(WEBHOOK_OUTBOX).expect("table");
        let kept = table.get(UNREADABLE_KEY).expect("get").expect("row");
        assert_eq!(kept.value(), b"not json");
        assert_eq!(due_index(&fx.db), [(later, UNREADABLE_KEY.to_string())]);
    }

    #[test]
    fn claim_deliveries_should_keep_the_oldest_first_order() {
        let fx = Fixture::new();
        let hooks = [fx.webhook(), fx.webhook(), fx.webhook()];
        fx.queue("One");

        // Back the oldest event off into the past so the index order differs from the key order
        let mut keys: Vec<String> = hooks
            .iter()
            .flat_map(|hook| fx.db.webhook_outbox(&hook.id).expect("outbox"))
            .map(|row| row.id)
            .collect();
        keys.sort();
        assert_eq!(keys.len(), 3);
        fx.db
            .retry_delivery(&keys[0], Utc::now() - TimeDelta::minutes(1))
            .expect("retry");

        // Claim two and expect the two oldest keys
        let claimed: Vec<String> = fx
            .claim(2, &HashSet::new())
            .into_iter()
            .map(|delivery| delivery.key)
            .collect();
        assert_eq!(claimed, keys[..2]);
    }

    #[test]
    fn outbox_index_should_follow_retry_and_removal() {
        let fx = Fixture::new();
        let hook = fx.webhook();
        fx.queue("One");
        fx.queue("Two");
        let keys: Vec<String> = indexed_rows(&fx.db, &hook.id)
            .into_iter()
            .map(|(_, key)| key)
            .collect();

        // New events sit under the empty stamp
        assert_eq!(due_index(&fx.db), indexed_rows(&fx.db, &hook.id));
        assert!(due_index(&fx.db).iter().all(|(at, _)| at.is_empty()));

        // A retry moves its entry to the retry stamp
        fx.db
            .retry_delivery(&keys[0], Utc::now() + TimeDelta::hours(1))
            .expect("retry");
        let after_retry = due_index(&fx.db);
        assert_eq!(after_retry, indexed_rows(&fx.db, &hook.id));
        assert_eq!(after_retry[0], (String::new(), keys[1].clone()));
        assert_eq!(after_retry[1].1, keys[0]);

        // A claim moves its entry to the lease stamp, and a finish removes it
        assert_eq!(fx.claim(10, &HashSet::new()).len(), 1);
        assert_eq!(due_index(&fx.db), indexed_rows(&fx.db, &hook.id));
        fx.db.finish_delivery(&keys[1]).expect("finish");
        assert_eq!(due_index(&fx.db), indexed_rows(&fx.db, &hook.id));
        assert_eq!(due_index(&fx.db).len(), 1);

        // Removing the webhook clears what is left
        assert!(fx.db.delete_webhook(&hook.id).expect("delete"));
        assert!(due_index(&fx.db).is_empty());
    }

    #[test]
    fn schema_upgrade_should_index_existing_outbox_rows() {
        let fx = Fixture::new();
        let hook = fx.webhook();
        fx.queue("One");
        fx.queue("Two");
        let later = Utc::now() + TimeDelta::hours(1);
        let keys: Vec<String> = indexed_rows(&fx.db, &hook.id)
            .into_iter()
            .map(|(_, key)| key)
            .collect();
        fx.db.retry_delivery(&keys[0], later).expect("retry");

        // Leave a file as schema version 108 wrote it, with no index and one unreadable row
        let txn = fx.db.db.begin_write().expect("write");
        assert!(
            txn.delete_multimap_table(WEBHOOK_OUTBOX_BY_DUE)
                .expect("drop index")
        );
        txn.open_table(WEBHOOK_OUTBOX)
            .expect("table")
            .insert(UNREADABLE_KEY, b"not json".as_slice())
            .expect("insert");
        txn.open_table(META)
            .expect("meta")
            .insert(SCHEMA_VERSION_KEY, 108)
            .expect("stamp");
        txn.commit().expect("commit");
        let Fixture { _dir: dir, db, .. } = fx;
        drop(db);

        // Reopen and expect every row indexed under its own stamp and the file restamped
        let db = Db::connect(dir.path().join("claim.redb").to_str().expect("utf8")).expect("open");
        assert_eq!(
            due_index(&db),
            [
                (String::new(), UNREADABLE_KEY.to_string()),
                (String::new(), keys[1].clone()),
                (stamp(later), keys[0].clone()),
            ]
        );
        let txn = db.db.begin_read().expect("read");
        let stamped = txn.open_table(META).expect("meta");
        let version = stamped
            .get(SCHEMA_VERSION_KEY)
            .expect("get")
            .expect("stamp");
        assert_eq!(version.value(), SCHEMA_VERSION);

        // The next claim drops the unreadable row the upgrade indexed
        let claimed = db
            .claim_deliveries(Utc::now(), TimeDelta::seconds(30), 10, &HashSet::new())
            .expect("claim");
        assert_eq!(claimed.len(), 1);
        assert!(due_index(&db).iter().all(|(_, key)| key != UNREADABLE_KEY));
    }
}
