use std::error::Error;
use std::fmt::{self, Write as _};

use chrono::{DateTime, Utc};
use rand::{RngCore, thread_rng};
use uuid::Uuid;

use super::outbox::txn_remove_webhook_outbox;
use super::usage::{OverQuota, txn_remove_owned, txn_store_owned};
use super::{
    Bound, COLUMNS, Db, DbContext, DbResult, MAX_WEBHOOKS_PER_BOARD, QuotaExceeded, WEBHOOKS,
    WEBHOOKS_BY_BOARD, WriteTxn, mmap_get, mmap_insert, mmap_remove, read_one, txn_mmap_get,
    txn_read_one, txn_refuse_stranded_board,
};
use crate::models::{ColumnRow, WebhookEvent, WebhookRow};

/// Bytes of randomness in a webhook's secret.
const SECRET_BYTES: usize = 32;

/// A webhook to store, before it has an id, a secret or a creation time.
#[derive(Clone, Debug)]
pub struct NewWebhook {
    /// The board the webhook belongs to.
    pub board_id: String,
    /// The name the settings show.
    pub name: String,
    /// The URL the webhook calls.
    pub url: String,
    /// The events the webhook receives.
    pub events: Vec<WebhookEvent>,
    /// The column whose events the webhook receives, or `None` for every column.
    pub column_id: Option<String>,
    /// Whether the webhook receives events.
    pub enabled: bool,
}

/// Webhook fields one update may change, where `None` leaves a field alone.
#[derive(Clone, Debug, Default)]
pub struct WebhookPatch {
    /// The new name.
    pub name: Option<String>,
    /// The new URL.
    pub url: Option<String>,
    /// The new events.
    pub events: Option<Vec<WebhookEvent>>,
    /// The new column filter, where `Some(None)` clears it.
    pub column_id: Option<Option<String>>,
    /// The new enabled flag.
    pub enabled: Option<bool>,
}

/// Refusal of a webhook whose column filter names a column that is not on its board.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct WebhookColumnMissing;

impl fmt::Display for WebhookColumnMissing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("column_id is not a column of this board")
    }
}

impl Error for WebhookColumnMissing {}

/// Refuses a column filter that names no column of board `board_id`, read inside an open write
/// transaction.
fn txn_check_filter(txn: &WriteTxn<'_>, board_id: &str, column_id: Option<&str>) -> DbResult<()> {
    let Some(column_id) = column_id else {
        return Ok(());
    };
    match txn_read_one::<ColumnRow>(txn, COLUMNS, column_id)
        .context("Failed to read the column row")?
    {
        Some(column) if column.board_id == board_id => Ok(()),
        _ => Err(Box::new(WebhookColumnMissing)),
    }
}

/// Returns a fresh secret as lowercase hex.
fn new_secret() -> String {
    let mut raw = [0u8; SECRET_BYTES];
    thread_rng().fill_bytes(&mut raw);
    raw.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

impl Db {
    /// Returns webhook `id`.
    pub fn webhook(&self, id: &str) -> DbResult<Option<WebhookRow>> {
        read_one(&self.db, WEBHOOKS, id)
    }

    /// Returns a board's webhooks, oldest first.
    pub fn list_webhooks(&self, board_id: &str) -> DbResult<Vec<WebhookRow>> {
        let mut hooks = Vec::new();
        for id in mmap_get(&self.db, WEBHOOKS_BY_BOARD, board_id)
            .context("Failed to read the board's webhook ids")?
        {
            hooks.extend(self.webhook(&id).context("Failed to read the webhook")?);
        }
        hooks.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(hooks)
    }

    /// Stores a new webhook on its board, giving it an id, a secret and a creation time, and
    /// refuses it with [`QuotaExceeded`] while the board holds [`MAX_WEBHOOKS_PER_BOARD`].
    pub fn create_webhook(&self, new: NewWebhook) -> DbResult<WebhookRow> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        txn_refuse_stranded_board(&txn, &new.board_id)
            .context_with_cause("Failed to check that the board is not stranded")?;
        let held = txn_mmap_get(&txn, WEBHOOKS_BY_BOARD, &new.board_id)
            .context("Failed to read the board's webhook ids")?
            .len();
        if held >= MAX_WEBHOOKS_PER_BOARD {
            return Err(Box::new(QuotaExceeded {
                bound: Bound::WebhooksPerBoard,
                limit: MAX_WEBHOOKS_PER_BOARD as u64,
            }));
        }
        txn_check_filter(&txn, &new.board_id, new.column_id.as_deref())
            .context_with_cause("Failed to check the webhook column filter")?;
        let hook = WebhookRow {
            id: Uuid::new_v4().to_string(),
            board_id: new.board_id,
            name: new.name,
            url: new.url,
            events: new.events,
            column_id: new.column_id,
            enabled: new.enabled,
            secret: new_secret(),
            created_at: Utc::now().to_rfc3339(),
            last_refused_at: None,
        };
        txn_store_owned(&txn, WEBHOOKS, &hook.id, &hook, OverQuota::Refuse)
            .context_with_cause("Failed to store the webhook")?;
        mmap_insert(&txn, WEBHOOKS_BY_BOARD, &hook.board_id, &hook.id)
            .context("Failed to write the board's webhook row")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(hook)
    }

    /// Applies `patch` to webhook `id` and returns it as stored, or [`None`] when it is unknown.
    pub fn update_webhook(&self, id: &str, patch: WebhookPatch) -> DbResult<Option<WebhookRow>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let held = txn_read_one::<WebhookRow>(&txn, WEBHOOKS, id)
            .context("Failed to read the webhook row")?;
        let Some(mut hook) = held else {
            return Ok(None);
        };
        if let Some(name) = patch.name {
            hook.name = name;
        }
        if let Some(url) = patch.url {
            if url != hook.url {
                hook.last_refused_at = None;
            }
            hook.url = url;
        }
        if let Some(events) = patch.events {
            hook.events = events;
        }
        if let Some(column_id) = patch.column_id {
            txn_check_filter(&txn, &hook.board_id, column_id.as_deref())
                .context_with_cause("Failed to check the webhook column filter")?;
            hook.column_id = column_id;
        }
        if let Some(enabled) = patch.enabled {
            hook.enabled = enabled;
        }
        txn_store_owned(&txn, WEBHOOKS, id, &hook, OverQuota::Refuse)
            .context_with_cause("Failed to store the webhook")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(Some(hook))
    }

    /// Stores `at` as the time webhook `id` last had a delivery to `url` refused for a non-public
    /// address. It leaves a deleted webhook alone, and one whose URL has changed since.
    pub fn mark_webhook_refused(&self, id: &str, url: &str, at: DateTime<Utc>) -> DbResult<()> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the refusal write")?;
        let hook = txn_read_one::<WebhookRow>(&txn, WEBHOOKS, id)
            .context("Failed to read the refused webhook")?;
        let Some(mut hook) = hook.filter(|hook| hook.url == url) else {
            return Ok(());
        };
        hook.last_refused_at = Some(at.to_rfc3339());
        txn_store_owned(&txn, WEBHOOKS, id, &hook, OverQuota::Allow)
            .context("Failed to store the refusal")?;
        txn.commit().context("Failed to commit the refusal")?;
        Ok(())
    }

    /// Deletes webhook `id` and the events queued for it. Returns false when it is unknown.
    pub fn delete_webhook(&self, id: &str) -> DbResult<bool> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let removed = txn_remove_owned::<WebhookRow>(&txn, WEBHOOKS, id)
            .context("Failed to remove the webhook row")?;
        let Some(hook) = removed else {
            return Ok(false);
        };
        mmap_remove(&txn, WEBHOOKS_BY_BOARD, &hook.board_id, id)
            .context("Failed to remove the board's webhook row")?;
        txn_remove_webhook_outbox(&txn, id)
            .context("Failed to remove the webhook's queued events")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::support::{db_with_member, leave_room};
    use crate::db::{QuotaExceeded, Stranded, in_chain};
    use crate::models::Quota;

    fn new_webhook(board: &str, column: Option<&str>) -> NewWebhook {
        NewWebhook {
            board_id: board.to_string(),
            name: "Hook".to_string(),
            url: "https://example.com/hook".to_string(),
            events: vec![WebhookEvent::TaskCreated],
            column_id: column.map(str::to_string),
            enabled: true,
        }
    }

    fn column_patch() -> WebhookPatch {
        WebhookPatch {
            column_id: Some(Some("no-such-column".to_string())),
            ..WebhookPatch::default()
        }
    }

    #[test]
    fn create_webhook_should_carry_the_column_filter_text_under_its_context() {
        // Open a database with a board that has no columns
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("hooks.redb").to_str().expect("utf8")).expect("db");
        let admin = db.create_user("admin").expect("admin");
        let board = db.create_board(&admin, "Board").expect("board");

        // Create a webhook that filters on a column the board lacks
        let error = db
            .create_webhook(new_webhook(&board, Some("no-such-column")))
            .expect_err("a column that is not on the board");

        // The message leads with its cause's text, and the cause stays in the chain
        assert_eq!(
            error.to_string(),
            format!("Failed to check the webhook column filter: {WebhookColumnMissing}")
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(
            in_chain::<WebhookColumnMissing>(chain),
            Some(&WebhookColumnMissing)
        );
    }

    #[test]
    fn create_webhook_should_carry_the_stored_bytes_text_under_its_context() {
        // Give a member a board and fill the member's storage
        let dir = tempfile::tempdir().expect("tempdir");
        let (db, member) = db_with_member(&dir.path().join("hooks.redb"));
        let board = db.create_board(&member, "Bob").expect("board");
        leave_room(&db, &member, 0);

        // Create a webhook on the board
        let error = db
            .create_webhook(new_webhook(&board, None))
            .expect_err("a member with no room left");

        // The message leads with its cause's text, and the cause stays in the chain
        let full = QuotaExceeded::of(Quota::StoredMibPerAccount, 1);
        assert_eq!(
            error.to_string(),
            format!("Failed to store the webhook: Failed to check the stored bytes quota: {full}")
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<QuotaExceeded>(chain), Some(&full));
    }

    #[test]
    fn update_webhook_should_carry_the_column_filter_text_under_its_context() {
        // Open a database with a webhook on a board that has no columns
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("hooks.redb").to_str().expect("utf8")).expect("db");
        let admin = db.create_user("admin").expect("admin");
        let board = db.create_board(&admin, "Board").expect("board");
        let hook = db
            .create_webhook(new_webhook(&board, None))
            .expect("webhook");

        // Point the webhook at a column the board lacks
        let error = db
            .update_webhook(&hook.id, column_patch())
            .expect_err("a column that is not on the board");

        // The message leads with its cause's text, and the cause stays in the chain
        assert_eq!(
            error.to_string(),
            format!("Failed to check the webhook column filter: {WebhookColumnMissing}")
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(
            in_chain::<WebhookColumnMissing>(chain),
            Some(&WebhookColumnMissing)
        );
    }

    #[test]
    fn update_webhook_should_carry_the_stored_bytes_text_under_its_context() {
        // Give a member a webhook and fill the member's storage
        let dir = tempfile::tempdir().expect("tempdir");
        let (db, member) = db_with_member(&dir.path().join("hooks.redb"));
        let board = db.create_board(&member, "Bob").expect("board");
        let hook = db
            .create_webhook(new_webhook(&board, None))
            .expect("webhook");
        leave_room(&db, &member, 0);
        let patch = WebhookPatch {
            name: Some("A much longer name than before".to_string()),
            ..WebhookPatch::default()
        };

        // Rename the webhook to a longer name
        let error = db
            .update_webhook(&hook.id, patch)
            .expect_err("a member with no room left");

        // The message leads with its cause's text, and the cause stays in the chain
        let full = QuotaExceeded::of(Quota::StoredMibPerAccount, 1);
        assert_eq!(
            error.to_string(),
            format!("Failed to store the webhook: Failed to check the stored bytes quota: {full}")
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<QuotaExceeded>(chain), Some(&full));
    }

    #[test]
    fn create_webhook_should_carry_the_missing_board_text_under_its_context() {
        // Open a database and describe a webhook for a board that does not exist
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("hooks.redb").to_str().expect("utf8")).expect("db");
        db.create_user("admin").expect("admin");
        let new = NewWebhook {
            board_id: "no-such-board".to_string(),
            name: "Hook".to_string(),
            url: "https://example.com/hook".to_string(),
            events: vec![WebhookEvent::TaskCreated],
            column_id: None,
            enabled: true,
        };

        // Create a webhook on a board that does not exist
        let error = db.create_webhook(new).expect_err("a board that is gone");

        // The message leads with its cause's text, and the cause stays in the chain
        let gone = Stranded::BoardGone("no-such-board".to_string());
        assert_eq!(
            error.to_string(),
            format!("Failed to check that the board is not stranded: {gone}")
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<Stranded>(chain), Some(&gone));
    }
}
