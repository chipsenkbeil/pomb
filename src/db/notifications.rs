use chrono::Utc;
use redb::ReadableTable;

use super::{
    ACCOUNT_SETTINGS, BOARDS, COLUMNS, Db, DbContext, DbResult, MAX_HISTORY_TEXT_CHARS, META,
    NOTIFICATIONS, WriteTxn, cut_text, read_in,
};
use crate::models::{
    AccountId, Actor, ActorKind, BoardRow, ColumnRow, NotificationKind, NotificationRow, Settings,
    TaskRow,
};

/// Most notifications an account keeps. Past it each new one drops the account's oldest.
pub const MAX_NOTIFICATIONS_PER_ACCOUNT: usize = 500;

/// Digits of a sequence number in a key, which sorts an account's notifications in order.
const SEQ_DIGITS: usize = 20;

/// A change that is not a task save, which notifies the account that owns what changed.
#[derive(Copy, Clone, Debug)]
pub enum Change<'a> {
    /// The task was deleted.
    TaskDeleted(&'a TaskRow),
    /// The column was renamed to `name`.
    ColumnRenamed {
        /// The column as it was stored before.
        column: &'a ColumnRow,
        /// The new name.
        name: &'a str,
    },
    /// The column was deleted.
    ColumnDeleted(&'a ColumnRow),
    /// The board was deleted.
    BoardDeleted(&'a BoardRow),
}

/// One page of an account's notifications, newest first.
#[derive(Clone, Debug, PartialEq)]
pub struct NotificationPage {
    /// Each notification with its sequence number.
    pub items: Vec<(u64, NotificationRow)>,
    /// The sequence number to pass as `before` for the next page, absent on the last page.
    pub next_before: Option<u64>,
    /// How many notifications the account has not read, across every page.
    pub unread: usize,
}

/// Returns the key in [`META`] of the highest sequence number handed out to `account`, which
/// never decreases while the account exists.
fn seq_meta_key(account: &str) -> String {
    format!("notification_seq|{account}")
}

/// Returns the key of notification `seq` of `account`.
fn notification_key(account: &str, seq: u64) -> String {
    format!("{account}|{seq:0width$}", width = SEQ_DIGITS)
}

/// Returns the sequence number a key holds.
fn seq_of(key: &str) -> Option<u64> {
    key.rsplit_once('|')?.1.parse().ok()
}

/// Returns the first and last key an account's notifications can have.
fn account_keys(account: &str) -> (String, String) {
    (
        notification_key(account, 0),
        notification_key(account, u64::MAX),
    )
}

/// Returns whether a change by `kind` is one the account owner did not make in the browser, which
/// is the only change that notifies the owner.
fn is_another_party(kind: ActorKind) -> bool {
    kind == ActorKind::ApiToken
}

/// Returns a notification of `kind` made by `actor` at `at`.
fn notification(
    kind: NotificationKind,
    board: &BoardRow,
    task: Option<&TaskRow>,
    detail: Option<&str>,
    actor: Actor<'_>,
    at: &str,
) -> NotificationRow {
    NotificationRow {
        kind,
        board_id: board.id.clone(),
        board_name: cut_text(&board.name, MAX_HISTORY_TEXT_CHARS),
        task_id: task.map(|task| task.id.clone()),
        task_name: task.map(|task| cut_text(&task.name, MAX_HISTORY_TEXT_CHARS)),
        detail: detail.map(|detail| cut_text(detail, MAX_HISTORY_TEXT_CHARS)),
        actor: actor.name.to_string(),
        actor_kind: actor.kind,
        token_name: actor.token_name.map(str::to_string),
        created_at: at.to_string(),
        read: false,
    }
}

/// Appends `rows` to `account`, inside an open write transaction, except the kinds the account
/// muted, and drops its oldest past [`MAX_NOTIFICATIONS_PER_ACCOUNT`].
fn txn_append(txn: &WriteTxn<'_>, account: &str, rows: &[NotificationRow]) -> DbResult<()> {
    let muted = read_in::<Settings>(txn, ACCOUNT_SETTINGS, account)
        .context("Failed to read the account settings row")?
        .map(|settings| settings.muted_notifications)
        .unwrap_or_default();
    let rows: Vec<&NotificationRow> = rows
        .iter()
        .filter(|row| !muted.contains(&row.kind))
        .collect();
    if rows.is_empty() {
        return Ok(());
    }
    let mut table = txn
        .open_table(NOTIFICATIONS)
        .context("Failed to open the notifications table")?;
    let (first, last) = account_keys(account);
    let mut meta = txn
        .open_table(META)
        .context("Failed to open the meta table")?;
    let meta_key = seq_meta_key(account);
    let issued = meta
        .get(meta_key.as_str())
        .context("Failed to read the notification sequence")?
        .map_or(0, |value| value.value());
    let mut seq = table
        .range(first.as_str()..=last.as_str())
        .context("Failed to read the notification rows")?
        .next_back()
        .transpose()
        .context("Failed to read the last notification row")?
        .and_then(|(key, _)| seq_of(key.value()))
        .unwrap_or(0)
        .max(issued);
    for row in rows {
        seq += 1;
        let raw = serde_json::to_vec(row).context("Failed to serialize the notification")?;
        table
            .insert(notification_key(account, seq).as_str(), raw.as_slice())
            .context("Failed to write the notification row")?;
        if let Some(dropped) = seq
            .checked_sub(MAX_NOTIFICATIONS_PER_ACCOUNT as u64)
            .filter(|dropped| *dropped > 0)
        {
            table
                .remove(notification_key(account, dropped).as_str())
                .context("Failed to remove the notification row")?;
        }
    }
    meta.insert(meta_key.as_str(), seq)
        .context("Failed to store the notification sequence")?;
    Ok(())
}

/// Writes the notifications the save of task `before` into `after` makes for the owner of its
/// board, inside the open write transaction that stores `after`. A task with no `before` is new.
pub(crate) fn txn_record_task_notifications(
    txn: &WriteTxn<'_>,
    before: Option<&TaskRow>,
    after: &TaskRow,
    actor: Actor<'_>,
) -> DbResult<()> {
    let Some(column) = read_in::<ColumnRow>(txn, COLUMNS, &after.column_id)
        .context("Failed to read the column row")?
    else {
        return Ok(());
    };
    let Some(board) = read_in::<BoardRow>(txn, BOARDS, &column.board_id)
        .context("Failed to read the board row")?
    else {
        return Ok(());
    };
    let owner = board.owner_id.as_str();
    if owner.is_empty() {
        return Ok(());
    }
    let at = Utc::now().to_rfc3339();
    let mut rows = Vec::new();
    if is_another_party(actor.kind)
        && after.watched
        && before.is_some_and(|before| before.column_id != after.column_id)
    {
        rows.push(notification(
            NotificationKind::TaskMoved,
            &board,
            Some(after),
            Some(&column.name),
            actor,
            &at,
        ));
    }
    if before.is_some() && after.watched {
        for comment in after.comments.iter().filter(|comment| {
            is_another_party(comment.actor_kind)
                && !before.is_some_and(|before| before.comments.iter().any(|c| c.id == comment.id))
        }) {
            let author = Actor {
                name: &comment.author,
                token_name: comment.token_name.as_deref(),
                kind: comment.actor_kind,
                parent_token: comment.parent_token.as_ref(),
                stamp: Some(&comment.stamp),
            };
            rows.push(notification(
                NotificationKind::CommentAdded,
                &board,
                Some(after),
                None,
                author,
                &at,
            ));
        }
    }
    txn_append(txn, owner, &rows)
}

/// Removes every notification of `account`, inside an open write transaction.
pub(crate) fn txn_remove_notifications(txn: &WriteTxn<'_>, account: &str) -> DbResult<()> {
    let mut table = txn
        .open_table(NOTIFICATIONS)
        .context("Failed to open the notifications table")?;
    let (first, last) = account_keys(account);
    let keys = table
        .range(first.as_str()..=last.as_str())
        .context("Failed to read the notification rows")?
        .map(|entry| entry.map(|(key, _)| key.value().to_string()))
        .collect::<Result<Vec<_>, _>>()
        .context("Failed to read the notification keys")?;
    for key in keys {
        table
            .remove(key.as_str())
            .context("Failed to remove the notification row")?;
    }
    txn.open_table(META)
        .context("Failed to open the meta table")?
        .remove(seq_meta_key(account).as_str())
        .context("Failed to clear the notification sequence")?;
    Ok(())
}

/// Returns how many notifications of `account` are unread, inside an open write transaction.
fn txn_unread(txn: &WriteTxn<'_>, account: &str) -> DbResult<usize> {
    let table = txn
        .open_table(NOTIFICATIONS)
        .context("Failed to open the notifications table")?;
    let (first, last) = account_keys(account);
    let mut unread = 0;
    for entry in table
        .range(first.as_str()..=last.as_str())
        .context("Failed to read the notification rows")?
    {
        let row: NotificationRow = serde_json::from_slice(
            entry
                .context("Failed to read the notification row")?
                .1
                .value(),
        )
        .context("Failed to parse the notification")?;
        unread += usize::from(!row.read);
    }
    Ok(unread)
}

impl Db {
    /// Records a notification for the board's owner when a token makes `change`. Nothing is
    /// recorded for a deleted task the owner does not follow.
    pub fn notify(&self, change: Change<'_>, actor: Actor<'_>) -> DbResult<()> {
        if !is_another_party(actor.kind) {
            return Ok(());
        }
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let at = Utc::now().to_rfc3339();
        let (board, task, kind, detail) = match change {
            Change::TaskDeleted(task) => {
                let Some(column) = read_in::<ColumnRow>(&txn, COLUMNS, &task.column_id)
                    .context("Failed to read the column row")?
                else {
                    return Ok(());
                };
                let Some(board) = read_in::<BoardRow>(&txn, BOARDS, &column.board_id)
                    .context("Failed to read the board row")?
                else {
                    return Ok(());
                };
                if !task.watched {
                    return Ok(());
                }
                (board, Some(task), NotificationKind::TaskDeleted, None)
            }
            Change::ColumnRenamed { column, name } => {
                let Some(board) = read_in::<BoardRow>(&txn, BOARDS, &column.board_id)
                    .context("Failed to read the board row")?
                else {
                    return Ok(());
                };
                (board, None, NotificationKind::ColumnRenamed, Some(name))
            }
            Change::ColumnDeleted(column) => {
                let Some(board) = read_in::<BoardRow>(&txn, BOARDS, &column.board_id)
                    .context("Failed to read the board row")?
                else {
                    return Ok(());
                };
                (
                    board,
                    None,
                    NotificationKind::ColumnDeleted,
                    Some(column.name.as_str()),
                )
            }
            Change::BoardDeleted(board) => {
                (board.clone(), None, NotificationKind::BoardDeleted, None)
            }
        };
        if board.owner_id.is_empty() {
            return Ok(());
        }
        let row = notification(kind, &board, task, detail, actor, &at);
        txn_append(&txn, &board.owner_id, &[row]).context("Failed to append the notification")?;
        txn.commit()
    }

    /// Returns up to `limit` notifications of `account`, newest first, older than the sequence
    /// number `before` when given.
    pub fn notifications(
        &self,
        account: &AccountId,
        before: Option<u64>,
        limit: usize,
    ) -> DbResult<NotificationPage> {
        let txn = self.read().context("Failed to begin a read transaction")?;
        let table = txn
            .open_table(NOTIFICATIONS)
            .context("Failed to open the notifications table")?;
        let (first, last) = account_keys(account.as_str());
        let mut items = Vec::new();
        let mut next_before = None;
        let mut unread = 0;
        for entry in table
            .range(first.as_str()..=last.as_str())
            .context("Failed to read the notification rows")?
            .rev()
        {
            let (key, value) = entry.context("Failed to read the notification row")?;
            let Some(seq) = seq_of(key.value()) else {
                continue;
            };
            let row: NotificationRow = serde_json::from_slice(value.value())
                .context("Failed to parse the notification")?;
            unread += usize::from(!row.read);
            if before.is_some_and(|before| seq >= before) {
                continue;
            }
            if items.len() < limit {
                items.push((seq, row));
            } else if next_before.is_none() {
                next_before = items.last().map(|(seq, _)| *seq);
            }
        }
        Ok(NotificationPage {
            items,
            next_before,
            unread,
        })
    }

    /// Marks notification `seq` of `account` read and returns how many remain unread, or [`None`]
    /// when the account has no such notification.
    pub fn mark_notification_read(&self, account: &AccountId, seq: u64) -> DbResult<Option<usize>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let key = notification_key(account.as_str(), seq);
        let row = {
            let table = txn
                .open_table(NOTIFICATIONS)
                .context("Failed to open the notifications table")?;
            let Some(guard) = table
                .get(key.as_str())
                .context("Failed to read the notification row")?
            else {
                return Ok(None);
            };
            let mut row: NotificationRow = serde_json::from_slice(guard.value())
                .context("Failed to parse the notification")?;
            row.read = true;
            row
        };
        txn.open_table(NOTIFICATIONS)
            .context("Failed to open the notifications table")?
            .insert(
                key.as_str(),
                serde_json::to_vec(&row)
                    .context("Failed to serialize the notification")?
                    .as_slice(),
            )
            .context("Failed to write the notification row")?;
        let unread = txn_unread(&txn, account.as_str())
            .context("Failed to count the unread notifications")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(Some(unread))
    }

    /// Marks every notification of `account` read.
    pub fn mark_all_notifications_read(&self, account: &AccountId) -> DbResult<()> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        {
            let mut table = txn
                .open_table(NOTIFICATIONS)
                .context("Failed to open the notifications table")?;
            let (first, last) = account_keys(account.as_str());
            let mut unread = Vec::new();
            for entry in table
                .range(first.as_str()..=last.as_str())
                .context("Failed to read the notification rows")?
            {
                let (key, value) = entry.context("Failed to read the notification row")?;
                let mut row: NotificationRow = serde_json::from_slice(value.value())
                    .context("Failed to parse the notification")?;
                if !row.read {
                    row.read = true;
                    unread.push((key.value().to_string(), row));
                }
            }
            for (key, row) in unread {
                table
                    .insert(
                        key.as_str(),
                        serde_json::to_vec(&row)
                            .context("Failed to serialize the notification")?
                            .as_slice(),
                    )
                    .context("Failed to write the notification row")?;
            }
        }
        txn.commit()
    }

    /// Removes notification `seq` of `account` and returns how many remain unread, or [`None`]
    /// when the account has no such notification.
    pub fn delete_notification(&self, account: &AccountId, seq: u64) -> DbResult<Option<usize>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let removed = txn
            .open_table(NOTIFICATIONS)
            .context("Failed to open the notifications table")?
            .remove(notification_key(account.as_str(), seq).as_str())
            .context("Failed to remove the notification row")?
            .is_some();
        if !removed {
            return Ok(None);
        }
        let unread = txn_unread(&txn, account.as_str())
            .context("Failed to count the unread notifications")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(Some(unread))
    }

    /// Removes every notification of `account`.
    pub fn delete_all_notifications(&self, account: &AccountId) -> DbResult<()> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        {
            let mut table = txn
                .open_table(NOTIFICATIONS)
                .context("Failed to open the notifications table")?;
            let (first, last) = account_keys(account.as_str());
            table
                .retain_in(first.as_str()..=last.as_str(), |_, _| false)
                .context("Failed to remove the notification rows")?;
        }
        txn.commit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{MoveGuards, NewComment};
    use crate::models::{API_TOKEN_ACTOR, InstanceMode, WriterKind};

    const TOKEN: Actor<'static> = Actor {
        name: API_TOKEN_ACTOR,
        token_name: Some("ci"),
        kind: ActorKind::ApiToken,
        parent_token: None,
        stamp: None,
    };

    const PERSON: Actor<'static> = Actor {
        name: "owner",
        token_name: None,
        kind: ActorKind::User,
        parent_token: None,
        stamp: None,
    };

    /// An account with a board of a Todo and a Done column, and a second account.
    struct Fixture {
        _dir: tempfile::TempDir,
        db: Db,
        owner: AccountId,
        other: AccountId,
        board: String,
        todo: String,
        done: String,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("test.redb").to_str().expect("utf8 path"))
            .expect("connect");
        db.apply_mode(InstanceMode::Multi).expect("mode");
        let owner = db.create_user("owner").expect("owner");
        let other = db.create_user("other").expect("other");
        let board = db.create_board(&owner, "Work").expect("board");
        let todo = db.create_column(&board, "Todo", None).expect("column");
        let done = db.create_column(&board, "Done", None).expect("column");
        Fixture {
            _dir: dir,
            db,
            owner,
            other,
            board,
            todo,
            done,
        }
    }

    impl Fixture {
        fn followed(&self) -> String {
            let task = self
                .db
                .create_task(&self.todo, None, "Follow", 1, None)
                .expect("task");
            self.db.set_task_watched(&task, true).expect("watch");
            task
        }

        fn comment(&self, task: &str, actor: Actor<'_>) {
            let new = NewComment {
                author: actor.name,
                body: "hello",
                actor_kind: actor.kind,
                credential_kind: WriterKind::Agent,
                token_name: actor.token_name,
                token_id: None,
                account_id: None,
                kind: None,
                proposal: None,
            };
            self.db
                .add_comment(task, new, actor, None)
                .expect("comment");
        }

        fn page(&self, before: Option<u64>, limit: usize) -> NotificationPage {
            self.db
                .notifications(&self.owner, before, limit)
                .expect("page")
        }

        fn board_row(&self) -> BoardRow {
            self.db.board(&self.board).expect("read").expect("board")
        }
    }

    fn seqs(page: &NotificationPage) -> Vec<u64> {
        page.items.iter().map(|(seq, _)| *seq).collect()
    }

    #[test]
    fn a_change_by_the_owner_in_the_browser_should_notify_no_one() {
        let fx = fixture();
        let task = fx.followed();
        fx.comment(&task, PERSON);
        fx.db
            .move_task_logged(&task, &fx.done, None, 0.0, MoveGuards::default(), PERSON)
            .expect("move");
        assert_eq!(fx.page(None, 10).items.len(), 0);
    }

    #[test]
    fn a_change_by_the_server_should_notify_no_one() {
        let fx = fixture();
        let task = fx.followed();
        fx.db
            .move_task_logged(
                &task,
                &fx.done,
                None,
                0.0,
                MoveGuards::default(),
                Actor::SYSTEM,
            )
            .expect("move");
        assert_eq!(fx.page(None, 10).items.len(), 0);
    }

    #[test]
    fn pages_should_run_newest_first_and_resume_from_the_cursor() {
        let fx = fixture();
        let task = fx.followed();
        for _ in 0..5 {
            fx.comment(&task, TOKEN);
        }
        let first = fx.page(None, 2);
        assert_eq!(seqs(&first), [5, 4]);
        assert_eq!((first.next_before, first.unread), (Some(4), 5));
        let second = fx.page(first.next_before, 2);
        assert_eq!(seqs(&second), [3, 2]);
        assert_eq!(second.next_before, Some(2));
        let last = fx.page(second.next_before, 2);
        assert_eq!(seqs(&last), [1]);
        assert_eq!(last.next_before, None);
    }

    #[test]
    fn marking_one_read_should_lower_the_unread_count_by_one() {
        let fx = fixture();
        let task = fx.followed();
        for _ in 0..3 {
            fx.comment(&task, TOKEN);
        }
        let unread = fx.db.mark_notification_read(&fx.owner, 2).expect("mark");
        assert_eq!(unread, Some(2));
        let page = fx.page(None, 10);
        let read: Vec<_> = page
            .items
            .iter()
            .map(|(seq, row)| (*seq, row.read))
            .collect();
        assert_eq!(read, [(3, false), (2, true), (1, false)]);
        assert_eq!(page.unread, 2);
        assert_eq!(
            fx.db.mark_notification_read(&fx.owner, 9).expect("mark"),
            None
        );
    }

    #[test]
    fn marking_all_read_should_clear_the_unread_count() {
        let fx = fixture();
        let task = fx.followed();
        for _ in 0..3 {
            fx.comment(&task, TOKEN);
        }
        fx.db
            .mark_all_notifications_read(&fx.owner)
            .expect("mark all");
        let page = fx.page(None, 10);
        assert_eq!(page.unread, 0);
        assert!(page.items.iter().all(|(_, row)| row.read));
    }

    #[test]
    fn deleting_one_should_remove_only_it_and_report_the_unread_count() {
        let fx = fixture();
        let task = fx.followed();
        for _ in 0..3 {
            fx.comment(&task, TOKEN);
        }
        fx.db.mark_notification_read(&fx.owner, 3).expect("mark");
        assert_eq!(
            fx.db.delete_notification(&fx.owner, 2).expect("delete"),
            Some(1)
        );
        assert_eq!(seqs(&fx.page(None, 10)), [3, 1]);
        assert_eq!(
            fx.db.delete_notification(&fx.owner, 2).expect("delete"),
            None
        );
    }

    #[test]
    fn deleting_all_should_empty_the_account_and_leave_the_others() {
        let fx = fixture();
        let task = fx.followed();
        for _ in 0..3 {
            fx.comment(&task, TOKEN);
        }
        let row = notification(
            NotificationKind::BoardDeleted,
            &fx.board_row(),
            None,
            None,
            TOKEN,
            "2026-11-03T00:00:00Z",
        );
        let txn = fx.db.db.begin_write().expect("write");
        txn_append(&txn, fx.other.as_str(), &[row]).expect("append");
        txn.commit().expect("commit");
        fx.db
            .delete_all_notifications(&fx.owner)
            .expect("delete all");
        let mine = fx.page(None, 10);
        assert_eq!((mine.items.len(), mine.unread), (0, 0));
        assert_eq!(
            fx.db
                .notifications(&fx.other, None, 10)
                .expect("page")
                .items
                .len(),
            1
        );
    }

    #[test]
    fn another_account_should_see_and_mark_none_of_them() {
        let fx = fixture();
        let task = fx.followed();
        fx.comment(&task, TOKEN);
        let theirs = fx.db.notifications(&fx.other, None, 10).expect("page");
        assert_eq!((theirs.items.len(), theirs.unread), (0, 0));
        assert_eq!(
            fx.db.mark_notification_read(&fx.other, 1).expect("mark"),
            None
        );
        fx.db
            .mark_all_notifications_read(&fx.other)
            .expect("mark all");
        assert_eq!(fx.page(None, 10).unread, 1);
    }

    #[test]
    fn an_account_should_keep_only_its_newest_notifications() {
        let fx = fixture();
        let row = notification(
            NotificationKind::BoardDeleted,
            &fx.board_row(),
            None,
            None,
            TOKEN,
            "2026-01-01T00:00:00Z",
        );
        let rows = vec![row; MAX_NOTIFICATIONS_PER_ACCOUNT + 1];
        let txn = fx.db.db.begin_write().expect("write");
        txn_append(&txn, fx.owner.as_str(), &rows).expect("append");
        txn.commit().expect("commit");
        let page = fx.page(None, MAX_NOTIFICATIONS_PER_ACCOUNT + 1);
        assert_eq!(page.items.len(), MAX_NOTIFICATIONS_PER_ACCOUNT);
        assert_eq!(page.items.last().map(|(seq, _)| *seq), Some(2));
    }

    #[test]
    fn a_notification_id_should_not_be_reused_after_the_newest_is_dismissed() {
        let fx = fixture();
        let task = fx.followed();
        fx.comment(&task, TOKEN);
        fx.comment(&task, TOKEN);
        assert_eq!(
            fx.db.delete_notification(&fx.owner, 2).expect("delete"),
            Some(1)
        );
        fx.comment(&task, TOKEN);
        assert_eq!(seqs(&fx.page(None, 10)), [3, 1]);
    }

    #[test]
    fn a_notification_id_should_not_be_reused_after_every_notification_is_cleared() {
        let fx = fixture();
        let task = fx.followed();
        fx.comment(&task, TOKEN);
        fx.comment(&task, TOKEN);
        fx.db
            .delete_all_notifications(&fx.owner)
            .expect("delete all");
        fx.comment(&task, TOKEN);
        assert_eq!(seqs(&fx.page(None, 10)), [3]);
    }

    #[test]
    fn deleting_an_account_should_leave_no_notification_sequence_key() {
        let fx = fixture();
        let board = fx.db.create_board(&fx.other, "Theirs").expect("board");
        let row = fx.db.board(&board).expect("read").expect("board");
        fx.db
            .notify(Change::BoardDeleted(&row), TOKEN)
            .expect("notify");
        let key = seq_meta_key(fx.other.as_str());
        let held = |fx: &Fixture| {
            let txn = fx.db.db.begin_read().expect("read");
            let table = txn.open_table(META).expect("meta");
            table
                .get(key.as_str())
                .expect("get")
                .map(|value| value.value())
        };
        assert_eq!(held(&fx), Some(1));
        fx.db.delete_member(fx.other.as_str()).expect("delete");
        assert_eq!(held(&fx), None);
    }

    #[test]
    fn deleting_an_account_should_delete_its_notifications() {
        let fx = fixture();
        let board = fx.db.create_board(&fx.other, "Theirs").expect("board");
        let row = fx.db.board(&board).expect("read").expect("board");
        fx.db
            .notify(Change::BoardDeleted(&row), TOKEN)
            .expect("notify");
        let held = fx.db.notifications(&fx.other, None, 10).expect("page");
        assert_eq!(held.items.len(), 1);
        fx.db.delete_member(fx.other.as_str()).expect("delete");
        let left = fx.db.notifications(&fx.other, None, 10).expect("page");
        assert_eq!(left.items.len(), 0);
    }

    #[test]
    fn a_new_task_row_carrying_token_comments_should_record_no_comment_notification() {
        let fx = fixture();
        let task = fx.followed();
        fx.comment(&task, TOKEN);
        assert_eq!(fx.page(None, 10).items.len(), 1);
        let row = fx.db.task(&task).expect("read").expect("task");
        let txn = fx.db.db.begin_write().expect("write");
        txn_record_task_notifications(&txn, None, &row, TOKEN).expect("record");
        txn.commit().expect("commit");
        let comments = fx
            .page(None, 10)
            .items
            .iter()
            .filter(|(_, row)| row.kind == NotificationKind::CommentAdded)
            .count();
        assert_eq!(comments, 1);
    }

    #[test]
    fn a_muted_kind_should_not_be_recorded_for_that_account_only() {
        let fx = fixture();
        let task = fx.followed();
        let theirs = fx.db.create_board(&fx.other, "Theirs").expect("board");
        let theirs_row = fx.db.board(&theirs).expect("read").expect("board");
        let muted = Settings {
            muted_notifications: vec![
                NotificationKind::CommentAdded,
                NotificationKind::BoardDeleted,
            ],
            ..Settings::default()
        };
        fx.db.update_settings(&fx.owner, &muted).expect("settings");
        fx.comment(&task, TOKEN);
        fx.db
            .move_task_logged(&task, &fx.done, None, 0.0, MoveGuards::default(), TOKEN)
            .expect("move");
        fx.db
            .notify(Change::BoardDeleted(&theirs_row), TOKEN)
            .expect("notify");
        let kinds: Vec<NotificationKind> = fx
            .page(None, 10)
            .items
            .iter()
            .map(|(_, row)| row.kind)
            .collect();
        assert_eq!(kinds, vec![NotificationKind::TaskMoved]);
        let theirs_page = fx.db.notifications(&fx.other, None, 10).expect("page");
        assert_eq!(
            theirs_page.items.len(),
            1,
            "the other account muted nothing"
        );
    }
}
