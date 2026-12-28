use chrono::{DateTime, Days, NaiveDate, TimeZone, Utc};
use redb::ReadableMultimapTable;

use super::usage::OverQuota;
use super::{
    Bound, Db, DbContext, DbResult, ENTRIES_BY_ACCOUNT, ENTRIES_BY_DAY, QuotaExceeded,
    TIME_ENTRIES, WriteTxn, day_in, index_in, read_in, rows_in, txn_refuse_over_quota,
};
use crate::models::{AccountId, Quota, TimeEntryRow};

/// Most time entries one account may start on one UTC day, the admin's included.
pub const MAX_ENTRIES_PER_DAY: usize = 500;

/// Most time entries one account's named API tokens may start on one UTC day, apart from the
/// [`MAX_ENTRIES_PER_DAY`] its people and its unnamed bootstrap token may.
pub const MAX_AGENT_ENTRIES_PER_DAY: usize = 5000;

/// The day bucket of [`ENTRIES_BY_DAY`] an entry is filed in.
#[derive(Copy, Clone)]
enum DayBucket {
    /// Entries not written by a named API token, the unnamed bootstrap token's included.
    People,
    /// Entries written by a named API token.
    Agent,
}

/// Returns the key of [`ENTRIES_BY_DAY`] that `account`'s entries in `bucket` started on `day` sit
/// under.
#[must_use]
fn day_key(account: &str, day: &str, bucket: DayBucket) -> String {
    match bucket {
        DayBucket::People => format!("{account}|{day}"),
        DayBucket::Agent => format!("{account}|{day}|agent"),
    }
}

/// Returns the key of [`ENTRIES_BY_DAY`] `entry` sits under, absent when its start does not
/// parse.
#[must_use]
fn entry_day_key(entry: &TimeEntryRow) -> Option<String> {
    let bucket = if entry.token_name.is_some() {
        DayBucket::Agent
    } else {
        DayBucket::People
    };
    day_in(&entry.started_at, &Utc).map(|day| day_key(&entry.account_id, &day, bucket))
}

/// Refuses, with [`QuotaExceeded`], storing `entry` over `before`, the entry it replaces, when a
/// new entry takes its account past the time entry quota, or when a new or moved entry takes its
/// day bucket past [`MAX_ENTRIES_PER_DAY`], or [`MAX_AGENT_ENTRIES_PER_DAY`] for an entry written
/// by a named API token, inside that write's transaction. A write under [`OverQuota::Allow`] is
/// never refused.
pub(crate) fn txn_refuse_entry(
    txn: &WriteTxn<'_>,
    entry: &TimeEntryRow,
    before: Option<&TimeEntryRow>,
    over: OverQuota,
) -> DbResult<()> {
    if over == OverQuota::Allow {
        return Ok(());
    }
    if before.is_none() {
        let held = txn
            .open_multimap_table(ENTRIES_BY_ACCOUNT)
            .context("Failed to open the entries by account index")?
            .get(entry.account_id.as_str())
            .context("Failed to read the entries by account index")?
            .len();
        txn_refuse_over_quota(
            txn,
            &entry.account_id,
            Quota::TimeEntriesPerAccount,
            held as usize + 1,
        )
        .context_with_cause("Failed to check the time entry quota")?;
    }
    let Some(key) = entry_day_key(entry) else {
        return Ok(());
    };
    if before.and_then(entry_day_key).as_ref() == Some(&key) {
        return Ok(());
    }
    let held = txn
        .open_multimap_table(ENTRIES_BY_DAY)
        .context("Failed to open the entries by day index")?
        .get(key.as_str())
        .context("Failed to read the entries by day index")?
        .len();
    let (bound, limit) = if entry.token_name.is_some() {
        (Bound::AgentEntriesPerDay, MAX_AGENT_ENTRIES_PER_DAY)
    } else {
        (Bound::EntriesPerDay, MAX_ENTRIES_PER_DAY)
    };
    if held as usize >= limit {
        return Err(Box::new(QuotaExceeded {
            bound,
            limit: limit as u64,
        }));
    }
    Ok(())
}

/// Indexes `entry` by its account and day, dropping the day of `before`, the entry it replaces,
/// inside an open write transaction.
pub(crate) fn txn_index_entry(
    txn: &WriteTxn<'_>,
    entry: &TimeEntryRow,
    before: Option<&TimeEntryRow>,
) -> DbResult<()> {
    if let Some(before) = before {
        txn_unindex_entry(txn, before).context("Failed to remove the replaced entry's indexes")?;
    }
    txn.open_multimap_table(ENTRIES_BY_ACCOUNT)
        .context("Failed to open the entries by account index")?
        .insert(entry.account_id.as_str(), entry.id.as_str())
        .context("Failed to write the entries by account index row")?;
    if let Some(key) = entry_day_key(entry) {
        txn.open_multimap_table(ENTRIES_BY_DAY)
            .context("Failed to open the entries by day index")?
            .insert(key.as_str(), entry.id.as_str())
            .context("Failed to write the entries by day index row")?;
    }
    Ok(())
}

/// Drops `entry` from the indexes of its account and day, inside an open write transaction.
pub(crate) fn txn_unindex_entry(txn: &WriteTxn<'_>, entry: &TimeEntryRow) -> DbResult<()> {
    txn.open_multimap_table(ENTRIES_BY_ACCOUNT)
        .context("Failed to open the entries by account index")?
        .remove(entry.account_id.as_str(), entry.id.as_str())
        .context("Failed to remove the entries by account index row")?;
    if let Some(key) = entry_day_key(entry) {
        txn.open_multimap_table(ENTRIES_BY_DAY)
            .context("Failed to open the entries by day index")?
            .remove(key.as_str(), entry.id.as_str())
            .context("Failed to remove the entries by day index row")?;
    }
    Ok(())
}

/// Rebuilds the indexes of every time entry by account and day, inside an open write transaction.
pub(crate) fn txn_reindex_entries(txn: &WriteTxn<'_>) -> DbResult<()> {
    for index in [ENTRIES_BY_ACCOUNT, ENTRIES_BY_DAY] {
        txn.delete_multimap_table(index)
            .context("Failed to remove the time entry index")?;
        txn.open_multimap_table(index)
            .context("Failed to open the time entry index")?;
    }
    let entries: Vec<TimeEntryRow> = rows_in(
        &txn.open_table(TIME_ENTRIES)
            .context("Failed to open the time entries table")?,
    )
    .context("Failed to read the time entries")?;
    for entry in &entries {
        txn_index_entry(txn, entry, None).context("Failed to index a time entry")?;
    }
    Ok(())
}

/// Returns the instant `entry` started at in Unix seconds, zero when it does not parse.
#[must_use]
pub(crate) fn started_instant(entry: &TimeEntryRow) -> i64 {
    DateTime::parse_from_rfc3339(&entry.started_at).map_or(0, |dt| dt.timestamp())
}

impl Db {
    /// Returns every time entry `account` logged, in no set order.
    pub fn account_entries(&self, account: &AccountId) -> DbResult<Vec<TimeEntryRow>> {
        let txn = self.read().context("Failed to begin a read transaction")?;
        let mut out = Vec::new();
        for id in index_in(&txn, ENTRIES_BY_ACCOUNT, account.as_str())
            .context("Failed to read the entries by account index")?
        {
            out.extend(
                read_in::<TimeEntryRow>(&txn, TIME_ENTRIES, &id)
                    .context("Failed to read the time entry row")?,
            );
        }
        Ok(out)
    }

    /// Returns `account`'s time entries that started today in `zone`, newest first.
    pub fn entries_today<Tz: TimeZone>(
        &self,
        account: &AccountId,
        zone: &Tz,
    ) -> DbResult<Vec<TimeEntryRow>> {
        self.entries_on(account, Utc::now().with_timezone(zone).date_naive(), zone)
    }

    /// Returns `account`'s time entries that started on `day` in `zone`, newest first.
    fn entries_on<Tz: TimeZone>(
        &self,
        account: &AccountId,
        day: NaiveDate,
        zone: &Tz,
    ) -> DbResult<Vec<TimeEntryRow>> {
        let wanted = day.format("%Y-%m-%d").to_string();
        let utc_days = [
            day.checked_sub_days(Days::new(1)),
            Some(day),
            day.checked_add_days(Days::new(1)),
        ];
        let txn = self.read().context("Failed to begin a read transaction")?;
        let mut out = Vec::new();
        for utc_day in utc_days.into_iter().flatten() {
            let utc_day = utc_day.format("%Y-%m-%d").to_string();
            for bucket in [DayBucket::People, DayBucket::Agent] {
                let key = day_key(account.as_str(), &utc_day, bucket);
                for id in index_in(&txn, ENTRIES_BY_DAY, &key)
                    .context("Failed to read the entries by day index")?
                {
                    let entry = read_in::<TimeEntryRow>(&txn, TIME_ENTRIES, &id)
                        .context("Failed to read the time entry row")?;
                    out.extend(entry.filter(|entry| {
                        day_in(&entry.started_at, zone).as_deref() == Some(wanted.as_str())
                    }));
                }
            }
        }

        // Newest start first. Timer rows are stored in UTC and edited rows with a local offset, so
        // compare instants, not strings.
        out.sort_by(|a, b| {
            started_instant(b)
                .cmp(&started_instant(a))
                .then_with(|| b.id.cmp(&a.id))
        });
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use chrono::{FixedOffset, Local};

    use super::*;
    use crate::db::{
        EntryEdit, MAX_TASK_ROW_BYTES, META, NewComment, NewTimeEntry, SCHEMA_VERSION_KEY, in_chain,
    };
    use crate::models::{
        Actor, ActorKind, EntryKind, HistoryKind, InstanceMode, ParentToken, Quotas, WriterKind,
        format_minutes,
    };

    fn edit(started_at: &str) -> EntryEdit<'_> {
        EntryEdit {
            seconds: 60,
            note: "",
            started_at,
            labels: &[],
        }
    }

    /// An open database with its admin and a member, in multi mode.
    struct Fixture {
        /// Keeps the database directory alive.
        _dir: tempfile::TempDir,
        /// The database.
        db: Db,
        /// The admin.
        admin: AccountId,
        /// The member.
        member: AccountId,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("entries.redb").to_str().expect("utf8")).expect("db");
        let admin = db.create_user("admin").expect("admin");
        let member = db.create_user("bob").expect("member");
        db.apply_mode(InstanceMode::Multi).expect("mode");
        Fixture {
            _dir: dir,
            db,
            admin,
            member,
        }
    }

    /// Logs a task-less manual entry for `account` started at `started_at`.
    fn log(db: &Db, account: &AccountId, started_at: &str) -> DbResult<Option<String>> {
        log_by(db, account, started_at, None)
    }

    /// Logs a task-less manual entry for `account` started at `started_at`, written by the API
    /// token `token_name` when it is set.
    fn log_by(
        db: &Db,
        account: &AccountId,
        started_at: &str,
        token_name: Option<&str>,
    ) -> DbResult<Option<String>> {
        db.create_entry_full(
            account,
            NewTimeEntry {
                task_id: None,
                started_at,
                minutes: 1,
                seconds: 60,
                note: "",
                kind: EntryKind::Manual,
                interrupted: false,
                interrupt_reason: None,
                labels: &[],
                created_by: "",
                activity_id: None,
                role: None,
                token_name,
                parent_token: None,
                role_id: None,
                role_name: None,
                cost_micros: None,
                input_tokens: None,
                output_tokens: None,
            },
        )
    }

    /// Returns the bound `result` was refused past.
    fn refused_bound(result: DbResult<Option<String>>) -> Bound {
        let error = result.expect_err("refused");
        in_chain::<QuotaExceeded>(&*error)
            .map(|refusal| refusal.bound)
            .unwrap_or_else(|| panic!("not a quota refusal: {error}"))
    }

    #[test]
    fn entries_today_should_read_only_the_account_and_its_days() {
        let fx = fixture();
        let now = Utc::now().to_rfc3339();
        let mine = log(&fx.db, &fx.member, &now).expect("log").expect("id");
        log(&fx.db, &fx.admin, &now).expect("log");
        log(&fx.db, &fx.member, "2020-01-02T10:00:00Z").expect("log");

        let today = fx.db.entries_today(&fx.member, &Local).expect("today");
        assert_eq!(
            today
                .iter()
                .map(|entry| entry.id.as_str())
                .collect::<Vec<_>>(),
            [mine.as_str()]
        );
        assert_eq!(fx.db.account_entries(&fx.member).expect("all").len(), 2);
    }

    #[test]
    fn entries_on_should_find_a_local_day_that_spans_two_utc_days() {
        for (offset, hours) in [("-12:00", -12), ("+14:00", 14)] {
            let fx = fixture();
            let zone = FixedOffset::east_opt(hours * 3600).expect("offset");
            let start = |at: &str| format!("{at}{offset}");
            let mut wanted = Vec::new();
            for at in ["2020-06-15T00:05:00", "2020-06-15T23:55:00"] {
                let id = log(&fx.db, &fx.member, &start(at))
                    .expect("log")
                    .expect("id");
                wanted.push(id);
            }
            for at in ["2020-06-14T23:55:00", "2020-06-16T00:05:00"] {
                log(&fx.db, &fx.member, &start(at)).expect("log");
            }
            let day = NaiveDate::from_ymd_opt(2020, 6, 15).expect("date");
            let found = fx.db.entries_on(&fx.member, day, &zone).expect("day");
            let mut found: Vec<String> = found.into_iter().map(|entry| entry.id).collect();
            found.sort_unstable();
            wanted.sort_unstable();
            assert_eq!(found, wanted, "{offset}");
        }
    }

    #[test]
    fn entry_should_move_between_days_when_its_start_changes() {
        let fx = fixture();
        let id = log(&fx.db, &fx.member, "2020-01-02T10:00:00Z")
            .expect("log")
            .expect("id");
        let now = Utc::now().to_rfc3339();
        assert!(
            fx.db
                .update_entry(&id, "", edit(&now), Actor::SYSTEM)
                .expect("update")
        );
        assert_eq!(
            fx.db
                .entries_today(&fx.member, &Local)
                .expect("today")
                .len(),
            1
        );
        assert!(fx.db.delete_entry(&id, Actor::SYSTEM).expect("delete"));
        assert!(
            fx.db
                .entries_today(&fx.member, &Local)
                .expect("today")
                .is_empty()
        );
        assert!(fx.db.account_entries(&fx.member).expect("all").is_empty());
        assert!(fx.db.entry(&id).expect("read").is_none());
    }

    #[test]
    fn day_cap_should_refuse_the_admin_too_past_its_entries_of_one_day() {
        let fx = fixture();
        let day = "2020-01-02T10:00:00Z";
        for _ in 0..MAX_ENTRIES_PER_DAY {
            log(&fx.db, &fx.admin, day).expect("under the cap");
        }
        assert_eq!(
            refused_bound(log(&fx.db, &fx.admin, day)),
            Bound::EntriesPerDay
        );
        log(&fx.db, &fx.member, day).expect("each account has its own days");
        let moved = log(&fx.db, &fx.admin, "2020-01-03T10:00:00Z")
            .expect("another day")
            .expect("id");
        let refused = fx.db.update_entry(&moved, "", edit(day), Actor::SYSTEM);
        let refusal = refused.expect_err("a full day");
        assert_eq!(
            in_chain::<QuotaExceeded>(&*refusal).map(|refusal| refusal.bound),
            Some(Bound::EntriesPerDay)
        );
    }

    /// Fills the day bucket `key` of the day index with `count` placeholder ids.
    fn fill_day(db: &Db, key: &str, count: usize) {
        let txn = db.db.begin_write().expect("write");
        {
            let mut index = txn.open_multimap_table(ENTRIES_BY_DAY).expect("index");
            for n in 0..count {
                index
                    .insert(key, format!("filler-{n}").as_str())
                    .expect("fill");
            }
        }
        txn.commit().expect("commit");
    }

    #[test]
    fn agent_entries_should_leave_the_day_cap_to_people() {
        let fx = fixture();
        let day = "2020-01-02T10:00:00Z";
        let agent_day = day_key(fx.admin.as_str(), "2020-01-02", DayBucket::Agent);
        fill_day(&fx.db, &agent_day, 600);
        for _ in 0..MAX_ENTRIES_PER_DAY {
            log(&fx.db, &fx.admin, day).expect("a person under the cap");
        }
        assert_eq!(
            refused_bound(log(&fx.db, &fx.admin, day)),
            Bound::EntriesPerDay
        );
        let token = log_by(&fx.db, &fx.admin, day, Some("agent")).expect("a token has its own day");
        assert!(token.is_some());
    }

    #[test]
    fn agent_day_cap_should_refuse_past_its_own_limit() {
        let fx = fixture();
        let day = "2020-01-02T10:00:00Z";
        fill_day(
            &fx.db,
            &day_key(fx.admin.as_str(), "2020-01-02", DayBucket::Agent),
            MAX_AGENT_ENTRIES_PER_DAY,
        );
        let refusal = log_by(&fx.db, &fx.admin, day, Some("agent")).expect_err("a full day");
        let refusal = in_chain::<QuotaExceeded>(&*refusal).expect("quota");
        assert_eq!(refusal.bound, Bound::AgentEntriesPerDay);
        assert_eq!(refusal.limit, MAX_AGENT_ENTRIES_PER_DAY as u64);
        let moved = log_by(&fx.db, &fx.admin, "2020-01-03T10:00:00Z", Some("agent"))
            .expect("another day")
            .expect("id");
        let refused = fx.db.update_entry(&moved, "", edit(day), Actor::SYSTEM);
        let refusal = refused.expect_err("a full agent day");
        assert_eq!(
            in_chain::<QuotaExceeded>(&*refusal).map(|refusal| refusal.bound),
            Some(Bound::AgentEntriesPerDay)
        );
        log(&fx.db, &fx.admin, day).expect("people keep their own day");
    }

    #[test]
    fn entry_day_index_should_split_agent_entries_on_upgrade() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("upgrade.redb");
        let path = path.to_str().expect("utf8");
        let now = Utc::now().to_rfc3339();
        let member = {
            let db = Db::connect(path).expect("db");
            db.create_user("admin").expect("admin");
            let member = db.create_user("bob").expect("member");
            log(&db, &member, &now).expect("person");
            log_by(&db, &member, &now, Some("agent")).expect("token");
            log_by(&db, &member, "2020-01-02T10:00:00Z", Some("agent")).expect("token");
            let entries = db.account_entries(&member).expect("all");
            let txn = db.db.begin_write().expect("write");
            txn.delete_multimap_table(ENTRIES_BY_DAY).expect("drop");
            {
                let mut index = txn.open_multimap_table(ENTRIES_BY_DAY).expect("index");
                for entry in &entries {
                    let day = day_in(&entry.started_at, &Utc).expect("day");
                    index
                        .insert(
                            day_key(member.as_str(), &day, DayBucket::People).as_str(),
                            entry.id.as_str(),
                        )
                        .expect("old key");
                }
            }
            txn.open_table(META)
                .expect("meta")
                .insert(SCHEMA_VERSION_KEY, 102)
                .expect("stamp");
            txn.commit().expect("commit");
            member
        };
        let db = Db::connect(path).expect("upgrade from version 102");
        assert_eq!(db.account_entries(&member).expect("all").len(), 3);
        assert_eq!(db.entries_today(&member, &Local).expect("today").len(), 2);
        let txn = db.read().expect("read");
        let today = day_in(&now, &Utc).expect("day");
        let agents = index_in(
            &txn,
            ENTRIES_BY_DAY,
            &day_key(member.as_str(), &today, DayBucket::Agent),
        )
        .expect("index");
        let people = index_in(
            &txn,
            ENTRIES_BY_DAY,
            &day_key(member.as_str(), &today, DayBucket::People),
        )
        .expect("index");
        assert_eq!((agents.len(), people.len()), (1, 1));
    }

    #[test]
    fn quota_should_refuse_a_member_past_its_time_entries() {
        const LIMIT: u32 = 3;
        let fx = fixture();
        fx.db
            .update_instance_settings(|settings| {
                settings.quotas = Quotas {
                    time_entries_per_account: LIMIT,
                    ..Quotas::default()
                };
            })
            .expect("settings");
        let now = Utc::now().to_rfc3339();
        for _ in 0..LIMIT {
            log(&fx.db, &fx.member, &now).expect("under the quota");
        }
        assert_eq!(
            refused_bound(log(&fx.db, &fx.member, &now)),
            Bound::Quota(Quota::TimeEntriesPerAccount)
        );
        for _ in 0..=LIMIT {
            log(&fx.db, &fx.admin, &now).expect("the admin has no quota");
        }
    }

    #[test]
    fn entry_indexes_should_be_built_when_a_version_15_file_is_upgraded() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("upgrade.redb");
        let path = path.to_str().expect("utf8");
        let member = {
            let db = Db::connect(path).expect("db");
            db.create_user("admin").expect("admin");
            let member = db.create_user("bob").expect("member");
            log(&db, &member, &Utc::now().to_rfc3339()).expect("log");
            log(&db, &member, "2020-01-02T10:00:00Z").expect("log");
            let txn = db.db.begin_write().expect("write");
            txn.delete_multimap_table(ENTRIES_BY_ACCOUNT)
                .expect("drop index");
            txn.delete_multimap_table(ENTRIES_BY_DAY)
                .expect("drop index");
            txn.open_table(META)
                .expect("meta")
                .insert(SCHEMA_VERSION_KEY, 15)
                .expect("stamp");
            txn.commit().expect("commit");
            member
        };
        let db = Db::connect(path).expect("upgrade from version 15");
        assert_eq!(db.account_entries(&member).expect("all").len(), 2);
        assert_eq!(db.entries_today(&member, &Local).expect("today").len(), 1);
    }

    fn board_task(fx: &Fixture, name: &str) -> String {
        let board = fx.db.create_board(&fx.admin, "Board").expect("board");
        let column = fx.db.create_column(&board, "Todo", None).expect("column");
        fx.db
            .create_task(&column, None, name, 1, None)
            .expect("task")
    }

    #[must_use]
    fn row_bytes(db: &Db, task: &str) -> usize {
        let row = db.task(task).expect("read").expect("task");
        serde_json::to_vec(&row).expect("json").len()
    }

    #[must_use]
    fn comment(body: &str) -> NewComment<'_> {
        NewComment {
            author: "bob",
            body,
            actor_kind: ActorKind::User,
            credential_kind: WriterKind::Agent,
            token_name: None,
            token_id: None,
            account_id: None,
            kind: None,
            proposal: None,
        }
    }

    fn fill_task_row(fx: &Fixture, task: &str) {
        const COMMENT_BYTES: usize = 5000;
        const WHOLE_SECOND_STAMP_BYTES: usize = 25;
        let db = &fx.db;

        // Measure a real time-log event on a probe task
        let column = db.task(task).expect("read").expect("task").column_id;
        let probe = db
            .create_task(&column, None, "Probe", 1, None)
            .expect("probe task");
        db.log_task_time(
            &fx.admin,
            timed(Some(&probe), ""),
            "Logged time",
            Actor::SYSTEM,
        )
        .expect("probe entry");
        let probe_row = db.task(&probe).expect("read").expect("probe task");
        let probe_event = probe_row
            .history
            .iter()
            .rfind(|event| event.kind == HistoryKind::TimeLogged)
            .expect("probe event");
        let probe_event_bytes = serde_json::to_vec(probe_event).expect("json").len();
        let probe_stamp_len = probe_event.created_at.len();
        db.add_comment(task, comment(""), Actor::SYSTEM, None)
            .expect("first comment");
        let before = row_bytes(db, task);
        db.add_comment(task, comment(""), Actor::SYSTEM, None)
            .expect("probe comment");
        let overhead = row_bytes(db, task) - before;

        // Shrink the last comment until the row takes it
        'fill: while let Some(room) = MAX_TASK_ROW_BYTES.checked_sub(row_bytes(db, task) + overhead)
        {
            let mut len = room.min(COMMENT_BYTES);
            loop {
                let body = "c".repeat(len);
                if db
                    .add_comment(task, comment(&body), Actor::SYSTEM, None)
                    .is_ok()
                {
                    break;
                }
                if len == 0 {
                    break 'fill;
                }
                len -= 1;
            }
        }

        // Check no time-log event still fits in the remaining room
        let smallest_event = probe_event_bytes - probe_stamp_len + WHOLE_SECOND_STAMP_BYTES;
        let left = MAX_TASK_ROW_BYTES.saturating_sub(row_bytes(db, task));
        assert!(
            left < smallest_event,
            "{left} bytes left for a {smallest_event} byte event in a {} byte row",
            row_bytes(db, task)
        );
    }

    #[must_use]
    fn timed<'a>(task_id: Option<&'a str>, note: &'a str) -> NewTimeEntry<'a> {
        NewTimeEntry {
            task_id,
            started_at: "2026-11-11T09:00:00Z",
            minutes: 5,
            seconds: 300,
            note,
            kind: EntryKind::Manual,
            interrupted: false,
            interrupt_reason: None,
            labels: &[],
            created_by: "",
            activity_id: None,
            role: None,
            token_name: None,
            parent_token: None,
            role_id: None,
            role_name: None,
            cost_micros: None,
            input_tokens: None,
            output_tokens: None,
        }
    }

    #[test]
    fn time_entry_should_record_the_parent_token() {
        let fx = fixture();
        let task = board_task(&fx, "Timed");

        // Log one entry as a child token and one as the owner
        let parent = ParentToken {
            id: "lead-id".to_string(),
            name: "lead".to_string(),
        };
        let child = NewTimeEntry {
            parent_token: Some(&parent),
            token_name: Some("kid"),
            ..timed(Some(&task), "child")
        };
        fx.db
            .log_task_time(&fx.admin, child, "Logged 5m", Actor::SYSTEM)
            .expect("log")
            .expect("task");
        fx.db
            .log_task_time(
                &fx.admin,
                timed(Some(&task), "own"),
                "Logged 5m",
                Actor::SYSTEM,
            )
            .expect("log")
            .expect("task");

        // Only the child's entry names its parent
        let entries = fx.db.list_entries(&task).expect("entries");
        let parent_of = |note: &str| {
            entries
                .iter()
                .find(|entry| entry.note == note)
                .expect("entry")
                .parent_token
                .clone()
        };
        assert_eq!(parent_of("child"), Some(parent));
        assert_eq!(parent_of("own"), None);
    }

    #[test]
    fn log_task_time_should_store_no_entry_when_the_event_write_fails() {
        let fx = fixture();
        let task = board_task(&fx, "Full");
        fill_task_row(&fx, &task);
        let result = fx.db.log_task_time(
            &fx.admin,
            timed(Some(&task), ""),
            "Logged time",
            Actor::SYSTEM,
        );
        assert_eq!(refused_bound(result), Bound::TaskRowBytes);
        assert!(fx.db.list_entries(&task).expect("entries").is_empty());
    }

    #[test]
    fn log_task_time_should_store_a_timer_entry_and_no_event_at_the_row_cap() {
        let fx = fixture();
        let task = board_task(&fx, "Full");
        fill_task_row(&fx, &task);
        let events = |db: &Db| {
            let row = db.task(&task).expect("read").expect("task");
            row.history
                .iter()
                .filter(|event| event.kind == HistoryKind::TimeLogged)
                .count()
        };
        let before = events(&fx.db);
        let entry = NewTimeEntry {
            kind: EntryKind::Stopwatch,
            ..timed(Some(&task), "")
        };
        let id = fx
            .db
            .log_task_time(&fx.admin, entry, "Logged time", Actor::SYSTEM)
            .expect("logged")
            .expect("entry id");
        let stored = fx.db.list_entries(&task).expect("entries");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].id, id);
        assert_eq!(events(&fx.db), before);
    }

    #[test]
    fn update_entry_should_keep_the_entry_when_the_event_write_fails() {
        let fx = fixture();
        let full = board_task(&fx, "Full");
        let other = board_task(&fx, "Other");
        fill_task_row(&fx, &full);
        let entry = fx
            .db
            .log_task_time(
                &fx.admin,
                timed(Some(&other), "before"),
                "Logged time",
                Actor::SYSTEM,
            )
            .expect("logged")
            .expect("entry id");
        let refusal = fx
            .db
            .update_entry(
                &entry,
                &full,
                EntryEdit {
                    seconds: 120,
                    note: "after",
                    started_at: "2026-11-11T10:00:00Z",
                    labels: &[],
                },
                Actor::SYSTEM,
            )
            .expect_err("refused");
        assert_eq!(
            in_chain::<QuotaExceeded>(&*refusal).map(|r| r.bound),
            Some(Bound::TaskRowBytes)
        );
        let kept = fx.db.entry(&entry).expect("read").expect("entry");
        assert_eq!(kept.task_id, other);
        assert_eq!(kept.note, "before");
        assert_eq!(kept.minutes, 5);
    }

    #[must_use]
    fn time_edits(db: &Db, task: &str) -> Vec<(Option<String>, Option<String>)> {
        let row = db.task(task).expect("read").expect("task");
        row.history
            .iter()
            .filter(|event| event.kind == HistoryKind::TimeEdited)
            .map(|event| (event.from.clone(), event.to.clone()))
            .collect()
    }

    #[test]
    fn update_entry_should_record_a_move_on_both_tasks() {
        let fx = fixture();
        let from = board_task(&fx, "From");
        let to = board_task(&fx, "To");
        let entry = fx
            .db
            .log_task_time(
                &fx.admin,
                timed(Some(&from), ""),
                "Logged time",
                Actor::SYSTEM,
            )
            .expect("logged")
            .expect("entry id");
        let moved = fx
            .db
            .update_entry(
                &entry,
                &to,
                EntryEdit {
                    seconds: 300,
                    note: "",
                    started_at: "2026-11-11T09:00:00Z",
                    labels: &[],
                },
                Actor::SYSTEM,
            )
            .expect("moved");
        assert!(moved);
        assert_eq!(
            time_edits(&fx.db, &from),
            vec![(Some(format_minutes(5)), Some(format_minutes(0)))]
        );
        assert_eq!(
            time_edits(&fx.db, &to),
            vec![(Some(format_minutes(0)), Some(format_minutes(5)))]
        );
    }

    #[test]
    fn update_entry_should_add_no_event_to_other_tasks_when_the_task_stays() {
        let fx = fixture();
        let task = board_task(&fx, "Same");
        let other = board_task(&fx, "Other");
        let entry = fx
            .db
            .log_task_time(
                &fx.admin,
                timed(Some(&task), ""),
                "Logged time",
                Actor::SYSTEM,
            )
            .expect("logged")
            .expect("entry id");
        fx.db
            .update_entry(
                &entry,
                &task,
                EntryEdit {
                    seconds: 120,
                    note: "after",
                    started_at: "2026-11-11T10:00:00Z",
                    labels: &[],
                },
                Actor::SYSTEM,
            )
            .expect("edited");
        assert!(time_edits(&fx.db, &other).is_empty());
        assert_eq!(time_edits(&fx.db, &task).len(), 1);
    }

    #[test]
    fn update_entry_should_refuse_a_move_out_of_a_full_task_and_keep_the_entry() {
        let fx = fixture();
        let full = board_task(&fx, "Full");
        let to = board_task(&fx, "To");
        let entry = fx
            .db
            .log_task_time(
                &fx.admin,
                timed(Some(&full), "before"),
                "Logged time",
                Actor::SYSTEM,
            )
            .expect("logged")
            .expect("entry id");
        fill_task_row(&fx, &full);
        let refusal = fx
            .db
            .update_entry(
                &entry,
                &to,
                EntryEdit {
                    seconds: 120,
                    note: "after",
                    started_at: "2026-11-11T10:00:00Z",
                    labels: &[],
                },
                Actor::SYSTEM,
            )
            .expect_err("refused");
        assert_eq!(
            in_chain::<QuotaExceeded>(&*refusal).map(|r| r.bound),
            Some(Bound::TaskRowBytes)
        );
        let kept = fx.db.entry(&entry).expect("read").expect("entry");
        assert_eq!(kept.task_id, full);
        assert_eq!(kept.note, "before");
        assert!(time_edits(&fx.db, &to).is_empty());
    }
}
