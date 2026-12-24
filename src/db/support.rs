use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use redb::{Database, ReadableTable};

use super::usage::txn_count_usage;
use super::{
    ACCOUNT_USAGE, API_TOKENS, AccountId, Actor, ApiTokenRecord, AppState, AttachmentFiles,
    BOARD_ACTIVITY, BOARD_USAGE, Backups, Db, DbResult, DiskGuard, HistoryKind, Limits, META,
    OverQuota, Prober, RepeatSchedule, SCHEMA_VERSION_KEY, mutate_task, mutate_task_as, push_event,
    rows_in, txn_recount_usage,
};
use crate::disk::{DiskProbe, MIB};
use crate::models::InstanceMode;

/// Opens the database at `path` in multi mode with its admin and a member who may store 1 MiB,
/// and returns it with the member.
pub(crate) fn db_with_member(path: &Path) -> (Db, AccountId) {
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    db.create_user("admin").expect("admin");
    let member = db.create_user("bob").expect("member");
    db.apply_mode(InstanceMode::Multi).expect("mode");
    db.update_instance_settings(|settings| settings.quotas.stored_mib_per_account = 1)
        .expect("quotas");
    (db, member)
}

/// Counts bytes against `account` until it stores `room` bytes short of its 1 MiB quota.
pub(crate) fn leave_room(db: &Db, account: &AccountId, room: u64) {
    let fill = MIB - room - stored(db, account);
    let txn = db.db.begin_write().expect("write");
    txn_count_usage(&txn, account.as_str(), fill, 0).expect("fill");
    txn.commit().expect("commit");
}

/// Returns the bytes `account` stores, as kept.
#[must_use]
pub(crate) fn stored(db: &Db, account: &AccountId) -> u64 {
    db.stored_bytes_by_account()
        .expect("usage")
        .get(account.as_str())
        .copied()
        .unwrap_or_default()
}

/// Returns what every account stores as counted from scratch, leaving the kept counts as
/// they were.
#[must_use]
pub(crate) fn recounted(db: &Db) -> HashMap<String, u64> {
    let txn = db.db.begin_write().expect("write");
    txn_recount_usage(&txn).expect("recount");
    let mut usage = HashMap::new();
    for item in txn
        .open_table(ACCOUNT_USAGE)
        .expect("table")
        .iter()
        .expect("iter")
    {
        let (account, bytes) = item.expect("row");
        usage.insert(account.value().to_string(), bytes.value());
    }
    txn.abort().expect("abort");
    usage
}

/// Asserts that the kept counts match a count from scratch, ignoring accounts at zero.
pub(crate) fn assert_counts_match(db: &Db) {
    let mut kept = db.stored_bytes_by_account().expect("usage");
    kept.retain(|_, bytes| *bytes > 0);
    assert_eq!(kept, recounted(db));
}

pub(crate) fn stamp_schema_version(path: &str, version: u64) {
    let raw = Database::create(path).expect("raw open");
    let txn = raw.begin_write().expect("write txn");
    txn.open_table(META)
        .expect("meta table")
        .insert(SCHEMA_VERSION_KEY, version)
        .expect("stamp");
    txn.commit().expect("commit");
}

pub(crate) fn drop_seeded_roles(db: &Db, account: &AccountId) {
    for role in db.list_agent_roles(account.as_str()).expect("roles") {
        db.delete_agent_role(account.as_str(), &role.id)
            .expect("delete");
    }
}

/// Returns the live API tokens of every account, oldest first.
pub(crate) fn list_api_tokens(db: &Db) -> DbResult<Vec<ApiTokenRecord>> {
    let txn = db.db.begin_read()?;
    let mut out: Vec<ApiTokenRecord> = rows_in(&txn.open_table(API_TOKENS)?)?;
    out.sort_by_key(|t| t.created_at);
    Ok(out)
}

/// Stores `at` as the time board `board` was last used, even when it is earlier, and drops the
/// touches recorded in memory for it.
pub(crate) fn set_board_last_used(db: &Db, board: &str, at: i64) {
    db.forget_board_activity(board);
    let txn = db.db.begin_write().expect("write");
    txn.open_table(BOARD_ACTIVITY)
        .expect("table")
        .insert(board, at)
        .expect("insert");
    txn.commit().expect("commit");
}

/// Returns the stored time board `board` was last used, without the touches in memory.
#[must_use]
pub(crate) fn stored_board_last_used(db: &Db, board: &str) -> Option<i64> {
    let txn = db.db.begin_read().expect("read");
    txn.open_table(BOARD_ACTIVITY)
        .expect("table")
        .get(board)
        .expect("get")
        .map(|at| at.value())
}

/// Stores `bytes` as the kept count of board `board`, whatever its rows hold.
pub fn set_board_usage(db: &Db, board: &str, bytes: u64) {
    let txn = db.db.begin_write().expect("write");
    txn.open_table(BOARD_USAGE)
        .expect("table")
        .insert(board, bytes)
        .expect("insert");
    txn.commit().expect("commit");
}

/// Returns how many attachment files the database holds.
#[must_use]
pub(crate) fn attachment_data_count(db: &Db) -> usize {
    count(&db.files)
}

/// Turns the file into one a version 13 binary wrote: no table of board uses, stamped 13.
pub(crate) fn rewind_to_schema_13(db: &Db) {
    let txn = db.db.begin_write().expect("write");
    txn.delete_table(BOARD_ACTIVITY).expect("drop table");
    txn.open_table(META)
        .expect("meta")
        .insert(SCHEMA_VERSION_KEY, 13)
        .expect("stamp");
    txn.commit().expect("commit");
}

/// Returns the schema version stamped in the database, or `None` when it has no stamp.
#[must_use]
pub(crate) fn stored_schema_version(db: &Db) -> Option<u64> {
    let txn = db.db.begin_read().expect("read");
    txn.open_table(META)
        .expect("meta")
        .get(SCHEMA_VERSION_KEY)
        .expect("get")
        .map(|stamp| stamp.value())
}

/// Sets (Some) or clears (None) a task's due date (RFC3339) and repeat schedule. Without a due
/// date the repeat is cleared too. Returns false when the task does not exist.
pub(crate) fn set_task_due(
    db: &Db,
    task_id: &str,
    due_at: Option<&str>,
    repeat: Option<RepeatSchedule>,
) -> DbResult<bool> {
    let due_at = due_at.map(str::to_string);
    let repeat = repeat.filter(|_| due_at.is_some());
    mutate_task(&db.db, task_id, |task| {
        task.due_at = due_at.clone();
        task.due_repeat = repeat.clone();

        // Clearing the due date also clears its done flag and target column, since no date is
        // left to reach
        if due_at.is_none() {
            task.due_done = false;
            task.due_target_column_id = None;
        }
    })
}

/// Appends a history event whose detail is `bytes` bytes long. Returns false when the task does
/// not exist.
pub fn pad_task_history(db: &Db, task_id: &str, bytes: usize) -> DbResult<bool> {
    mutate_task_as(&db.db, task_id, OverQuota::Allow, Actor::SYSTEM, |task| {
        push_event(task, HistoryKind::Moved, String::new(), Actor::SYSTEM);
        if let Some(event) = task.history.last_mut() {
            event.detail = "h".repeat(bytes);
        }
    })
}

/// Replaces the prober, to reach a local server or another resolver.
#[must_use]
pub fn with_prober(mut state: AppState, prober: Prober) -> AppState {
    state.prober = prober;
    state
}

/// Replaces the request limits, to run them on another clock. They follow the same numbers.
#[must_use]
pub fn with_limits(mut state: AppState, limits: Limits) -> AppState {
    limits.apply(&state.limits.settings());
    state.limits = limits;
    state
}

/// Replaces the disk guard, to measure through another probe. It follows the same limits and
/// guards the backups too.
#[must_use]
pub(crate) fn with_disk(mut state: AppState, disk: DiskGuard) -> AppState {
    disk.apply(&state.disk.limits());
    state.backups = Backups::new(state.backups.dir().to_path_buf()).with_disk(disk.clone());
    state.disk = disk;
    state
}

/// Returns a disk guard over `db` whose clock never moves, so its measurement never goes stale.
/// It measures the directory the database file sits in.
#[must_use]
pub(crate) fn held_disk(db: &Db) -> DiskGuard {
    let born = Instant::now();
    let dir = db
        .path()
        .parent()
        .expect("the database file has a directory");
    DiskGuard::with_clock(DiskProbe::of(db), dir, Arc::new(move || born))
}

/// Copies the attachment files of the database at `from` to the store of the database at `to`.
pub fn copy_attachments_beside(from: &Path, to: &Path) {
    let (from, to) = (
        AttachmentFiles::beside(from),
        AttachmentFiles::open(to).expect("open"),
    );
    for entry in fs::read_dir(from.dir()).expect("dir") {
        let path = entry.expect("entry").path();
        fs::copy(&path, to.dir().join(path.file_name().expect("name"))).expect("copy");
    }
}

/// Returns how many files the directory holds.
#[must_use]
pub(crate) fn count(files: &AttachmentFiles) -> usize {
    fs::read_dir(files.dir()).expect("dir").count()
}
