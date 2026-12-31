use chrono::Utc;

use super::agents::txn_remove_grants_of_board;
use super::membership::handle_owner_in;
use super::usage::{OverQuota, txn_board_bytes, txn_count_usage, txn_refuse_over_bytes};
use super::{
    ACTIVE_TIMER, BOARD_MEMBERS, BOARDS, BOARDS_BY_MEMBER, BOARDS_BY_OWNER, COLUMNS, Db, DbContext,
    DbResult, MEMBERS_BY_BOARD, Reads, RoleDenied, TASKS, USERNAMES, USERS, WriteTxn, index_in,
    mmap_insert, mmap_remove, read_in, txn_clear_timer_if, txn_mmap_get, txn_prune_token_sets,
    txn_read_one, txn_refuse_over_quota, txn_store_board, write_one,
};
use crate::models::{
    AccountId, AccountStatus, ActiveTimer, BoardMemberRow, BoardRole, BoardRow, ColumnRow, Quota,
    TaskHead, UserRow,
};

/// Returns the key of [`BOARD_MEMBERS`] that `account`'s role on `board_id` sits under.
#[must_use]
fn member_key(board_id: &str, account: &str) -> String {
    format!("{board_id}|{account}")
}

/// One account on a board with the role it holds there.
#[derive(Clone, Debug)]
pub struct BoardMember {
    /// The account.
    pub user: UserRow,
    /// The role the account holds on the board.
    pub role: BoardRole,
}

/// Typed outcome for [`Db::set_board_member`].
#[derive(Clone, Debug)]
pub enum MemberSet {
    /// The account joined the board with its role, or holds it now.
    Set(BoardMember),
    /// When the board does not exist.
    NoBoard,
    /// When no active account has the handle.
    NoAccount,
    /// When the account owns the board, and its role does not change.
    IsOwner,
    /// When the role asked for is owner, which only the board's owner holds.
    OwnerRole,
}

/// Typed outcome for [`Db::change_board_owner`].
#[derive(Clone, Debug)]
pub enum OwnerChange {
    /// The account owns the board now, and the previous owner is a member.
    Changed(BoardMember),
    /// When the board does not exist.
    NoBoard,
    /// When no active account has the handle.
    NoAccount,
    /// When the account owns the board already.
    IsOwner,
    /// When the account holds no role on the board, and only a member may take it over.
    NotMember,
}

/// Returns the role `account` holds on board `board_id`, through ownership or a member row, read
/// inside an open transaction. It is absent when the board is gone or the account holds none.
pub(crate) fn role_in(
    txn: &impl Reads,
    account: &AccountId,
    board_id: &str,
) -> DbResult<Option<BoardRole>> {
    let Some(board) =
        read_in::<BoardRow>(txn, BOARDS, board_id).context("Failed to read the board row")?
    else {
        return Ok(None);
    };
    if board.owner_id == account.as_str() {
        return Ok(Some(BoardRole::Owner));
    }
    let key = member_key(board_id, account.as_str());
    Ok(read_in::<BoardMemberRow>(txn, BOARD_MEMBERS, &key)
        .context("Failed to read the board member row")?
        .map(|row| row.role))
}

/// Returns the role `account` holds on the board that task `task_id` sits on, read inside an open
/// transaction.
pub(crate) fn task_role_in(
    txn: &impl Reads,
    account: &AccountId,
    task_id: &str,
) -> DbResult<Option<BoardRole>> {
    let Some(head) =
        read_in::<TaskHead>(txn, TASKS, task_id).context("Failed to read the task head")?
    else {
        return Ok(None);
    };
    let Some(column) = read_in::<ColumnRow>(txn, COLUMNS, &head.column_id)
        .context("Failed to read the column row")?
    else {
        return Ok(None);
    };
    role_in(txn, account, &column.board_id)
}

/// Returns the accounts that hold a role on board `board_id`: its owner, then its members, read
/// inside an open write transaction.
pub(crate) fn txn_board_accounts(txn: &WriteTxn<'_>, board_id: &str) -> DbResult<Vec<String>> {
    let mut accounts: Vec<String> = txn_read_one::<BoardRow>(txn, BOARDS, board_id)
        .context("Failed to read the board row")?
        .map(|board| board.owner_id)
        .into_iter()
        .collect();
    accounts.extend(
        txn_mmap_get(txn, MEMBERS_BY_BOARD, board_id)
            .context("Failed to read the members of the board")?,
    );
    Ok(accounts)
}

/// Deletes every member row of board `board_id` inside an open write transaction, with the active
/// timer of each member that runs on one of `task_ids`.
pub(crate) fn txn_remove_members_of_board(
    txn: &WriteTxn<'_>,
    board_id: &str,
    task_ids: &[String],
) -> DbResult<()> {
    for account in txn_mmap_get(txn, MEMBERS_BY_BOARD, board_id)
        .context("Failed to read the members of the board")?
    {
        txn_clear_timer_if(txn, &account, |task_id| {
            task_ids.iter().any(|id| id == task_id)
        })
        .context("Failed to clear the active timer of the member")?;
        txn_unjoin(txn, board_id, &account)
            .context("Failed to remove the member from the board")?;
    }
    Ok(())
}

/// Deletes every member row of `account` inside an open write transaction.
pub(crate) fn txn_remove_memberships_of(txn: &WriteTxn<'_>, account: &str) -> DbResult<()> {
    for board_id in txn_mmap_get(txn, BOARDS_BY_MEMBER, account)
        .context("Failed to read the boards the account joined")?
    {
        txn_unjoin(txn, &board_id, account)
            .context("Failed to remove the member from the board")?;
    }
    Ok(())
}

/// Returns whether `account` holds a role on a board it does not own, read inside an open
/// write transaction.
pub(crate) fn txn_has_memberships(txn: &WriteTxn<'_>, account: &str) -> DbResult<bool> {
    Ok(!txn_mmap_get(txn, BOARDS_BY_MEMBER, account)
        .context("Failed to read the boards the account joined")?
        .is_empty())
}

/// Deletes the member row of `account` on `board_id` and its index entries inside an open write
/// transaction, and returns whether the account held a row.
fn txn_drop_member_row(txn: &WriteTxn<'_>, board_id: &str, account: &str) -> DbResult<bool> {
    let removed = txn
        .open_table(BOARD_MEMBERS)
        .context("Failed to open the board members table")?
        .remove(member_key(board_id, account).as_str())
        .context("Failed to remove the board member row")?
        .is_some();
    mmap_remove(txn, MEMBERS_BY_BOARD, board_id, account)
        .context("Failed to remove the member from the board index")?;
    mmap_remove(txn, BOARDS_BY_MEMBER, account, board_id)
        .context("Failed to remove the board from the member index")?;
    Ok(removed)
}

/// Removes the member row of `account` on `board_id` as a leave, so the board also leaves every
/// token and device request of the account and every export template and private report bookmark
/// the account saved there, and its shared report bookmarks pass to the board owner, inside an
/// open write transaction. It returns whether the account held a row.
fn txn_unjoin(txn: &WriteTxn<'_>, board_id: &str, account: &str) -> DbResult<bool> {
    let removed = txn_drop_member_row(txn, board_id, account)
        .context("Failed to remove the board member row")?;
    if removed {
        txn_prune_token_sets(txn, account, board_id)
            .context("Failed to prune the board from the token sets")?;
        txn_drop_saved_views(txn, board_id, account)
            .context("Failed to drop the saved views of the member")?;
    }
    Ok(removed)
}

/// Drops the export templates and private report bookmarks of `account` on `board_id` and hands its
/// shared report bookmarks to the board owner, inside an open write transaction. A board that is
/// gone is left alone.
fn txn_drop_saved_views(txn: &WriteTxn<'_>, board_id: &str, account: &str) -> DbResult<()> {
    let Some(mut board) =
        txn_read_one::<BoardRow>(txn, BOARDS, board_id).context("Failed to read the board row")?
    else {
        return Ok(());
    };
    board
        .export_templates
        .retain(|template| template.owner_id != account);
    board
        .report_bookmarks
        .retain(|bookmark| bookmark.shared || bookmark.owner_id != account);
    for bookmark in &mut board.report_bookmarks {
        if bookmark.owner_id == account {
            bookmark.owner_id.clone_from(&board.owner_id);
        }
    }
    txn_store_board(txn, &board, OverQuota::Allow).context("Failed to write the board row")
}

impl Db {
    /// Returns every account on board `board_id` with its role, the owner first and the rest by
    /// handle.
    pub fn board_members(&self, board_id: &str) -> DbResult<Vec<BoardMember>> {
        let txn = self
            .db
            .begin_read()
            .context("Failed to begin a read transaction")?;
        let Some(board) =
            read_in::<BoardRow>(&txn, BOARDS, board_id).context("Failed to read the board row")?
        else {
            return Ok(Vec::new());
        };
        let mut members = Vec::new();
        if let Some(user) = read_in::<UserRow>(&txn, USERS, &board.owner_id)
            .context("Failed to read the owner row")?
        {
            members.push(BoardMember {
                user,
                role: BoardRole::Owner,
            });
        }
        let mut joined = Vec::new();
        for account in index_in(&txn, MEMBERS_BY_BOARD, board_id)
            .context("Failed to read the members of the board")?
        {
            let key = member_key(board_id, &account);
            let Some(row) = read_in::<BoardMemberRow>(&txn, BOARD_MEMBERS, &key)
                .context("Failed to read the board member row")?
            else {
                continue;
            };
            if let Some(user) = read_in::<UserRow>(&txn, USERS, &account)
                .context("Failed to read the member's account row")?
            {
                joined.push(BoardMember {
                    user,
                    role: row.role,
                });
            }
        }
        joined.sort_by(|a, b| a.user.username.cmp(&b.user.username));
        members.extend(joined);
        Ok(members)
    }

    /// Returns every board `account` joined without owning, with its role there, ordered by name
    /// (then id for stability).
    pub fn joined_boards(&self, account: &AccountId) -> DbResult<Vec<(BoardRow, BoardRole)>> {
        let txn = self
            .db
            .begin_read()
            .context("Failed to begin a read transaction")?;
        let mut out = Vec::new();
        for id in index_in(&txn, BOARDS_BY_MEMBER, account.as_str())
            .context("Failed to read the boards the account joined")?
        {
            let Some(board) =
                read_in::<BoardRow>(&txn, BOARDS, &id).context("Failed to read the board row")?
            else {
                continue;
            };
            let key = member_key(&id, account.as_str());
            if let Some(row) = read_in::<BoardMemberRow>(&txn, BOARD_MEMBERS, &key)
                .context("Failed to read the board member row")?
            {
                out.push((board, row.role));
            }
        }
        out.sort_by(|a, b| (&a.0.name, &a.0.id).cmp(&(&b.0.name, &b.0.id)));
        Ok(out)
    }

    /// Gives the active account with handle `handle` the role `role` on board `board_id`, keeping
    /// the time it first joined when it holds a role there already. A viewer cannot run a timer,
    /// so the account's timer on a task of the board stops. A fresh join drops the board from the
    /// tokens and device requests of the account, so an id left from an earlier stay reaches
    /// nothing. A role change of a current member prunes nothing.
    pub fn set_board_member(
        &self,
        board_id: &str,
        handle: &str,
        role: BoardRole,
    ) -> DbResult<MemberSet> {
        if role == BoardRole::Owner {
            return Ok(MemberSet::OwnerRole);
        }
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let Some(board) = txn_read_one::<BoardRow>(&txn, BOARDS, board_id)
            .context("Failed to read the board row")?
        else {
            return Ok(MemberSet::NoBoard);
        };
        let account = handle_owner_in(
            &txn.open_table(USERNAMES)
                .context("Failed to open the usernames table")?,
            handle,
        )
        .context("Failed to look up the account by handle")?;
        let user = match account {
            Some(id) => txn_read_one::<UserRow>(&txn, USERS, &id)
                .context("Failed to read the account row")?,
            None => None,
        };
        let Some(user) = user.filter(|user| user.status == AccountStatus::Active) else {
            return Ok(MemberSet::NoAccount);
        };
        if user.id == board.owner_id {
            return Ok(MemberSet::IsOwner);
        }
        let key = member_key(board_id, &user.id);
        let held = txn_read_one::<BoardMemberRow>(&txn, BOARD_MEMBERS, &key)
            .context("Failed to read the board member row")?;
        if held.is_none() {
            txn_prune_token_sets(&txn, &user.id, board_id)
                .context("Failed to prune the board from the token sets")?;
        }
        let added_at = held.map_or_else(|| Utc::now().timestamp(), |row| row.added_at);
        let row = BoardMemberRow {
            board_id: board_id.to_string(),
            account_id: user.id.clone(),
            role,
            added_at,
        };
        write_one(&txn, BOARD_MEMBERS, &key, &row)
            .context("Failed to write the board member row")?;
        mmap_insert(&txn, MEMBERS_BY_BOARD, board_id, &user.id)
            .context("Failed to add the member to the board index")?;
        mmap_insert(&txn, BOARDS_BY_MEMBER, &user.id, board_id)
            .context("Failed to add the board to the member index")?;
        if role == BoardRole::Viewer {
            txn_clear_timer_on_board(&txn, &user.id, board_id)
                .context("Failed to clear the active timer of the viewer")?;
        }
        txn.commit().context("Failed to commit the transaction")?;
        Ok(MemberSet::Set(BoardMember { user, role }))
    }

    /// Hands board `board_id`, owned by `from`, to its member with handle `handle`. The previous
    /// owner stays on the board as a member, and the board's bytes move from the previous
    /// owner's usage to the new owner's. A quota the board would break for the new owner refuses
    /// the change with [`QuotaExceeded`](super::QuotaExceeded).
    pub fn change_board_owner(
        &self,
        board_id: &str,
        from: &AccountId,
        handle: &str,
    ) -> DbResult<OwnerChange> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let board = txn_read_one::<BoardRow>(&txn, BOARDS, board_id)
            .context("Failed to read the board row")?;
        let Some(mut board) = board.filter(|board| board.owner_id == from.as_str()) else {
            return Ok(OwnerChange::NoBoard);
        };
        let account = handle_owner_in(
            &txn.open_table(USERNAMES)
                .context("Failed to open the usernames table")?,
            handle,
        )
        .context("Failed to look up the account by handle")?;
        let user = match account {
            Some(id) => txn_read_one::<UserRow>(&txn, USERS, &id)
                .context("Failed to read the account row")?,
            None => None,
        };
        let Some(user) = user.filter(|user| user.status == AccountStatus::Active) else {
            return Ok(OwnerChange::NoAccount);
        };
        if user.id == board.owner_id {
            return Ok(OwnerChange::IsOwner);
        }
        let key = member_key(board_id, &user.id);
        if txn_read_one::<BoardMemberRow>(&txn, BOARD_MEMBERS, &key)
            .context("Failed to read the board member row")?
            .is_none()
        {
            return Ok(OwnerChange::NotMember);
        }
        board.config_json = board.config_with_feeds(&[]);
        txn_store_board(&txn, &board, OverQuota::Allow).context("Failed to write the board row")?;
        let bytes =
            txn_board_bytes(&txn, board_id).context("Failed to measure the bytes of the board")?;
        let boards = txn_mmap_get(&txn, BOARDS_BY_OWNER, &user.id)
            .context("Failed to read the boards of the new owner")?
            .len();
        txn_refuse_over_quota(&txn, &user.id, Quota::BoardsPerAccount, boards + 1)
            .context_with_cause("Failed to check the board quota of the new owner")?;
        txn_refuse_over_bytes(&txn, &user.id, bytes, 0)
            .context_with_cause("Failed to check the stored bytes quota of the new owner")?;
        let previous = std::mem::replace(&mut board.owner_id, user.id.clone());
        write_one(&txn, BOARDS, board_id, &board).context("Failed to write the board row")?;
        mmap_remove(&txn, BOARDS_BY_OWNER, &previous, board_id)
            .context("Failed to remove the board from the previous owner index")?;
        mmap_insert(&txn, BOARDS_BY_OWNER, &user.id, board_id)
            .context("Failed to add the board to the new owner index")?;
        txn_count_usage(&txn, &previous, 0, bytes)
            .context("Failed to count the usage of the previous owner")?;
        txn_count_usage(&txn, &user.id, bytes, 0)
            .context("Failed to count the usage of the new owner")?;
        txn_drop_member_row(&txn, board_id, &user.id)
            .context("Failed to remove the board member row")?;
        txn_remove_grants_of_board(&txn, board_id)
            .context("Failed to remove the agent grants of the board")?;
        let row = BoardMemberRow {
            board_id: board_id.to_string(),
            account_id: previous.clone(),
            role: BoardRole::Member,
            added_at: Utc::now().timestamp(),
        };
        write_one(&txn, BOARD_MEMBERS, &member_key(board_id, &previous), &row)
            .context("Failed to write the board member row")?;
        mmap_insert(&txn, MEMBERS_BY_BOARD, board_id, &previous)
            .context("Failed to add the member to the board index")?;
        mmap_insert(&txn, BOARDS_BY_MEMBER, &previous, board_id)
            .context("Failed to add the board to the member index")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(OwnerChange::Changed(BoardMember {
            user,
            role: BoardRole::Owner,
        }))
    }

    /// Removes the member row of `account` on board `board_id`, with the account's active timer
    /// when it runs on a task of that board, and returns whether the account held one.
    pub fn remove_board_member(&self, board_id: &str, account: &AccountId) -> DbResult<bool> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let removed = txn_unjoin(&txn, board_id, account.as_str())
            .context("Failed to remove the member from the board")?;
        if removed {
            txn_clear_timer_on_board(&txn, account.as_str(), board_id)
                .context("Failed to clear the active timer of the member")?;
        }
        txn.commit().context("Failed to commit the transaction")?;
        Ok(removed)
    }
}

/// Refuses with [`RoleDenied`] when `account` holds less than the member role on the board of task
/// `task_id`, inside an open write transaction, so a timer never starts on a board the account
/// only reads. A task that is gone is left to the caller.
pub(crate) fn txn_refuse_timer_below_member(
    txn: &WriteTxn<'_>,
    account: &AccountId,
    task_id: &str,
) -> DbResult<()> {
    let Some(head) =
        read_in::<TaskHead>(txn, TASKS, task_id).context("Failed to read the task head")?
    else {
        return Ok(());
    };
    let Some(column) = read_in::<ColumnRow>(txn, COLUMNS, &head.column_id)
        .context("Failed to read the column row")?
    else {
        return Ok(());
    };
    match role_in(txn, account, &column.board_id)
        .context("Failed to read the account's role on the board")?
    {
        Some(role) if role >= BoardRole::Member => Ok(()),
        _ => Err(Box::new(RoleDenied {
            board_id: column.board_id,
            needs: BoardRole::Member,
        })),
    }
}

/// Drops `account`'s active timer when it runs on a task of board `board_id`, inside an open write
/// transaction.
fn txn_clear_timer_on_board(txn: &WriteTxn<'_>, account: &str, board_id: &str) -> DbResult<()> {
    let timer: Option<ActiveTimer> =
        txn_read_one(txn, ACTIVE_TIMER, account).context("Failed to read the active timer")?;
    let Some(task_id) = timer.and_then(|timer| timer.task_id) else {
        return Ok(());
    };
    let Some(head) =
        txn_read_one::<TaskHead>(txn, TASKS, &task_id).context("Failed to read the task head")?
    else {
        return Ok(());
    };
    let column = txn_read_one::<ColumnRow>(txn, COLUMNS, &head.column_id)
        .context("Failed to read the column row")?;
    if column.is_some_and(|column| column.board_id == board_id) {
        txn.open_table(ACTIVE_TIMER)
            .context("Failed to open the active timer table")?
            .remove(account)
            .context("Failed to remove the active timer row")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::slice;

    use redb::ReadableTableMetadata;

    use super::*;
    use crate::auth::new_api_token_record;
    use crate::db::{
        API_TOKENS, AccountDeleteOutcome, AdminActionOutcome, BookmarkPatch, DEVICE_AUTHS,
        DEVICES_BY_ACCOUNT, SUSPENDED_TOKENS, move_row_to,
    };
    use crate::models::{
        ApiTokenRecord, AuthScope, BoardAccess, DeviceAuthRow, DeviceAuthStatus, ExportTemplate,
        Issuance, ReportBookmark, TimerMode,
    };

    struct Fixture {
        _dir: tempfile::TempDir,
        db: Db,
        owner: AccountId,
        friend: AccountId,
        board: String,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("sharing.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let owner = db.create_user("alice").expect("alice");
        let friend = db.create_user("bob").expect("bob");
        let board = db.create_board(&owner, "Shared").expect("board");
        db.create_board(&owner, "Other").expect("board");
        Fixture {
            _dir: dir,
            db,
            owner,
            friend,
            board,
        }
    }

    fn rows_left(db: &Db) -> (u64, u64, u64) {
        let txn = db.db.begin_read().expect("read");
        let table = txn.open_table(BOARD_MEMBERS).expect("table");
        let by_board = txn.open_multimap_table(MEMBERS_BY_BOARD).expect("index");
        let by_member = txn.open_multimap_table(BOARDS_BY_MEMBER).expect("index");
        (
            ReadableTableMetadata::len(&table).expect("len"),
            ReadableTableMetadata::len(&by_board).expect("len"),
            ReadableTableMetadata::len(&by_member).expect("len"),
        )
    }

    fn row_of(fx: &Fixture) -> BoardMemberRow {
        let txn = fx.db.db.begin_read().expect("read");
        let key = member_key(&fx.board, fx.friend.as_str());
        read_in(&txn, BOARD_MEMBERS, &key)
            .expect("read")
            .expect("row")
    }

    #[test]
    fn set_board_member_should_store_the_role_and_list_the_board_as_joined() {
        let fx = fixture();
        let outcome = fx
            .db
            .set_board_member(&fx.board, "BOB", BoardRole::Member)
            .expect("set");
        assert!(matches!(outcome, MemberSet::Set(ref member) if member.role == BoardRole::Member));
        let joined = fx.db.joined_boards(&fx.friend).expect("joined");
        assert_eq!(joined.len(), 1);
        assert_eq!(
            (joined[0].0.id.as_str(), joined[0].1),
            (fx.board.as_str(), BoardRole::Member)
        );
        assert!(fx.db.joined_boards(&fx.owner).expect("joined").is_empty());
        let roles: Vec<_> = fx
            .db
            .board_members(&fx.board)
            .expect("members")
            .into_iter()
            .map(|member| (member.user.username, member.role))
            .collect();
        assert_eq!(
            roles,
            [
                ("alice".to_string(), BoardRole::Owner),
                ("bob".to_string(), BoardRole::Member)
            ]
        );
    }

    #[test]
    fn set_board_member_should_change_the_role_and_keep_the_join_time() {
        let fx = fixture();
        fx.db
            .set_board_member(&fx.board, "bob", BoardRole::Member)
            .expect("set");
        let aged = BoardMemberRow {
            added_at: 0,
            ..row_of(&fx)
        };
        let txn = fx.db.db.begin_write().expect("write");
        let key = member_key(&fx.board, fx.friend.as_str());
        write_one(&txn, BOARD_MEMBERS, &key, &aged).expect("write");
        txn.commit().expect("commit");
        fx.db
            .set_board_member(&fx.board, "bob", BoardRole::Viewer)
            .expect("set");
        let second = row_of(&fx);
        assert_eq!((second.role, second.added_at), (BoardRole::Viewer, 0));
        assert_eq!(rows_left(&fx.db), (1, 1, 1));
    }

    #[test]
    fn set_board_member_should_refuse_the_owner_an_unknown_handle_and_the_owner_role() {
        let fx = fixture();
        let set = |handle: &str, role| {
            fx.db
                .set_board_member(&fx.board, handle, role)
                .expect("set")
        };
        assert!(matches!(
            set("alice", BoardRole::Member),
            MemberSet::IsOwner
        ));
        assert!(matches!(
            set("nobody", BoardRole::Member),
            MemberSet::NoAccount
        ));
        assert!(matches!(set("bob", BoardRole::Owner), MemberSet::OwnerRole));
        let missing = fx
            .db
            .set_board_member("no-such-board", "bob", BoardRole::Member)
            .expect("set");
        assert!(matches!(missing, MemberSet::NoBoard));
        assert_eq!(rows_left(&fx.db), (0, 0, 0));
    }

    #[test]
    fn remove_board_member_should_drop_the_role_and_report_a_stranger() {
        let fx = fixture();
        fx.db
            .set_board_member(&fx.board, "bob", BoardRole::Viewer)
            .expect("set");
        assert!(
            fx.db
                .remove_board_member(&fx.board, &fx.friend)
                .expect("remove")
        );
        assert!(
            !fx.db
                .remove_board_member(&fx.board, &fx.friend)
                .expect("remove")
        );
        assert_eq!(rows_left(&fx.db), (0, 0, 0));
    }

    fn boards_of(ids: &[&str]) -> BoardAccess {
        BoardAccess::Only(
            ids.iter()
                .map(|id| (*id).to_string())
                .collect::<BTreeSet<_>>(),
        )
    }

    fn store_tokens_and_device(fx: &Fixture, boards: &BoardAccess) -> [String; 2] {
        let (mut token, _) = new_api_token_record(&fx.friend, "agent", AuthScope::Read, None);
        token.boards = boards.clone();
        fx.db.create_api_token(&token).expect("token");
        let (mut suspended, _) = new_api_token_record(&fx.friend, "away", AuthScope::Read, None);
        suspended.boards = boards.clone();
        fx.db.create_api_token(&suspended).expect("token");
        let now = Utc::now().timestamp();
        let request = DeviceAuthRow {
            device_code_hash: "pending-device".to_string(),
            issuance: Issuance::default(),
            user_code: "BCDFGHJK".to_string(),
            client_name: "agent".to_string(),
            scope: AuthScope::Read,
            permissions: AuthScope::Read.permissions(),
            boards: boards.clone(),
            status: DeviceAuthStatus::Pending,
            created_at: now,
            expires_at: now + Db::DEVICE_CODE_TTL_SECONDS,
            last_poll_at: None,
            token_expires_at: None,
            account_id: Some(fx.friend.as_str().to_string()),
            client_network: None,
            role_id: None,
            requested_role: None,
            requested_boards: Vec::new(),
            requested_hours: None,
            reason: None,
            preset: None,
            grants: Vec::new(),
        };
        let txn = fx.db.db.begin_write().expect("write");
        move_row_to(
            &txn,
            API_TOKENS,
            &suspended.id,
            SUSPENDED_TOKENS,
            &suspended.id,
        )
        .expect("suspend");
        write_one(&txn, DEVICE_AUTHS, "pending-device", &request).expect("device");
        mmap_insert(
            &txn,
            DEVICES_BY_ACCOUNT,
            fx.friend.as_str(),
            "pending-device",
        )
        .expect("index");
        txn.commit().expect("commit");
        [token.id, suspended.id]
    }

    fn boards_held(fx: &Fixture, ids: &[String; 2]) -> [BoardAccess; 3] {
        let txn = fx.db.db.begin_read().expect("read");
        let token = |table, id: &str| -> BoardAccess {
            read_in::<ApiTokenRecord>(&txn, table, id)
                .expect("read")
                .expect("token")
                .boards
        };
        let request = read_in::<DeviceAuthRow>(&txn, DEVICE_AUTHS, "pending-device")
            .expect("read")
            .expect("request");
        [
            token(API_TOKENS, &ids[0]),
            token(SUSPENDED_TOKENS, &ids[1]),
            request.boards,
        ]
    }

    #[test]
    fn leaving_a_board_should_drop_it_from_the_members_tokens() {
        let fx = fixture();

        // Join a second board and store tokens and a device request that hold both
        let own = fx.db.create_board(&fx.friend, "Mine").expect("board");
        fx.db
            .set_board_member(&fx.board, "bob", BoardRole::Member)
            .expect("set");
        let ids = store_tokens_and_device(&fx, &boards_of(&[&own, &fx.board]));

        // Leave the joined board and check that only the owned one stays
        fx.db
            .remove_board_member(&fx.board, &fx.friend)
            .expect("remove");
        let kept = boards_of(&[&own]);
        assert_eq!(
            boards_held(&fx, &ids),
            [kept.clone(), kept.clone(), kept.clone()]
        );

        // Rejoin and check that the board does not come back
        fx.db
            .set_board_member(&fx.board, "bob", BoardRole::Member)
            .expect("rejoin");
        assert_eq!(boards_held(&fx, &ids), [kept.clone(), kept.clone(), kept]);
    }

    #[test]
    fn re_adding_a_member_should_drop_the_board_from_its_old_tokens() {
        let fx = fixture();

        // Store tokens and a device request that name a board the friend holds no role on
        let own = fx.db.create_board(&fx.friend, "Mine").expect("board");
        let ids = store_tokens_and_device(&fx, &boards_of(&[&own, &fx.board]));

        // Add the friend and check that only the owned board stays
        fx.db
            .set_board_member(&fx.board, "bob", BoardRole::Member)
            .expect("set");
        let kept = boards_of(&[&own]);
        assert_eq!(boards_held(&fx, &ids), [kept.clone(), kept.clone(), kept]);
    }

    #[test]
    fn set_board_member_should_keep_the_board_in_the_tokens_of_an_account_that_holds_it() {
        let fx = fixture();

        // Change the role of a current member and check that its tokens keep the board
        fx.db
            .set_board_member(&fx.board, "bob", BoardRole::Member)
            .expect("set");
        let own = fx.db.create_board(&fx.friend, "Mine").expect("board");
        let both = boards_of(&[&own, &fx.board]);
        let ids = store_tokens_and_device(&fx, &both);
        fx.db
            .set_board_member(&fx.board, "bob", BoardRole::Viewer)
            .expect("set");
        assert_eq!(boards_held(&fx, &ids), [both.clone(), both.clone(), both]);

        // Ask to add the owner and check that its token keeps the board
        let (mut record, _) = new_api_token_record(&fx.owner, "agent", AuthScope::Read, None);
        record.boards = boards_of(&[&fx.board]);
        fx.db.create_api_token(&record).expect("token");
        let outcome = fx
            .db
            .set_board_member(&fx.board, "alice", BoardRole::Member)
            .expect("set");
        assert!(matches!(outcome, MemberSet::IsOwner));
        let held = {
            let txn = fx.db.db.begin_read().expect("read");
            read_in::<ApiTokenRecord>(&txn, API_TOKENS, &record.id)
                .expect("read")
                .expect("token")
                .boards
        };
        assert_eq!(held, boards_of(&[&fx.board]));
    }

    #[test]
    fn leaving_a_board_should_drop_the_members_role_grants() {
        let fx = fixture();

        // Grant a role on two boards and store a token of the role that holds both
        let kept_board = fx.db.create_board(&fx.owner, "Kept").expect("board");
        let permissions = AuthScope::Read.permissions();
        let role = fx
            .db
            .create_agent_role(fx.owner.as_str(), "night-shift", permissions, false)
            .expect("role");
        for board in [&fx.board, &kept_board] {
            assert!(
                fx.db
                    .grant_agent_role(fx.owner.as_str(), &role.id, board)
                    .expect("grant")
            );
        }
        fx.db
            .set_board_member(&fx.board, "bob", BoardRole::Member)
            .expect("set");
        let (mut record, _) = new_api_token_record(&fx.owner, "agent", AuthScope::Read, None);
        record.boards = boards_of(&[&fx.board, &kept_board]);
        let token = fx
            .db
            .create_owner_token_as_role(&role.id, record)
            .expect("token")
            .expect("role");

        // Hand the board to the member, then leave it as a member
        let outcome = fx
            .db
            .change_board_owner(&fx.board, &fx.owner, "bob")
            .expect("change");
        assert!(matches!(outcome, OwnerChange::Changed(_)));
        fx.db
            .remove_board_member(&fx.board, &fx.owner)
            .expect("leave");

        // Rejoin and check that no grant or token reach comes back
        fx.db
            .set_board_member(&fx.board, "alice", BoardRole::Member)
            .expect("rejoin");
        assert_eq!(
            fx.db.agent_role_boards(&role.id).expect("boards"),
            slice::from_ref(&kept_board)
        );
        assert!(
            !fx.db
                .grant_agent_role(fx.owner.as_str(), &role.id, &fx.board)
                .expect("grant")
        );
        let held = {
            let txn = fx.db.db.begin_read().expect("read");
            read_in::<ApiTokenRecord>(&txn, API_TOKENS, &token.id)
                .expect("read")
                .expect("token")
                .boards
        };
        assert!(!held.allows(&fx.board));
        assert!(held.allows(&kept_board));
    }

    #[test]
    fn change_board_owner_should_keep_the_board_in_the_new_owners_tokens() {
        let fx = fixture();

        // Store tokens and a device request that hold the board the member joined
        fx.db
            .set_board_member(&fx.board, "bob", BoardRole::Member)
            .expect("set");
        let ids = store_tokens_and_device(&fx, &boards_of(&[&fx.board]));

        // Hand the board to the member and check that its tokens keep it
        let outcome = fx
            .db
            .change_board_owner(&fx.board, &fx.owner, "bob")
            .expect("change");
        assert!(matches!(outcome, OwnerChange::Changed(_)));
        let kept = boards_of(&[&fx.board]);
        assert_eq!(boards_held(&fx, &ids), [kept.clone(), kept.clone(), kept]);
    }

    #[test]
    fn deleting_a_board_should_remove_its_member_rows() {
        let fx = fixture();
        fx.db
            .set_board_member(&fx.board, "bob", BoardRole::Member)
            .expect("set");
        fx.db.delete_board(&fx.board).expect("delete");
        assert_eq!(rows_left(&fx.db), (0, 0, 0));
        assert!(fx.db.joined_boards(&fx.friend).expect("joined").is_empty());
    }

    #[test]
    fn deleting_a_member_account_should_remove_its_member_rows() {
        let fx = fixture();
        fx.db
            .set_board_member(&fx.board, "bob", BoardRole::Member)
            .expect("set");
        let outcome = fx.db.delete_member(fx.friend.as_str()).expect("delete");
        assert!(matches!(outcome, AdminActionOutcome::Done(_)));
        assert_eq!(rows_left(&fx.db), (0, 0, 0));
        assert_eq!(fx.db.board_members(&fx.board).expect("members").len(), 1);
    }

    fn run_timer_on(fx: &Fixture, board: &str) {
        let column = fx.db.create_column(board, "Todo", None).expect("column");
        let task = fx
            .db
            .create_task(&column, None, "Timed", 1, None)
            .expect("task");
        let timer = ActiveTimer {
            task_id: Some(task),
            mode: TimerMode::Stopwatch,
            started_at: 0,
            duration_secs: None,
        };
        fx.db.set_active_timer(&fx.friend, &timer).expect("timer");
    }

    #[test]
    fn remove_board_member_should_stop_the_timer_running_on_that_board() {
        let fx = fixture();
        fx.db
            .set_board_member(&fx.board, "bob", BoardRole::Member)
            .expect("set");
        run_timer_on(&fx, &fx.board);
        fx.db
            .remove_board_member(&fx.board, &fx.friend)
            .expect("remove");
        assert!(fx.db.active_timer(&fx.friend).expect("timer").is_none());
    }

    #[test]
    fn remove_board_member_should_keep_a_timer_running_on_another_board() {
        let fx = fixture();
        fx.db
            .set_board_member(&fx.board, "bob", BoardRole::Member)
            .expect("set");
        let other = fx.db.create_board(&fx.friend, "Mine").expect("board");
        run_timer_on(&fx, &other);
        fx.db
            .remove_board_member(&fx.board, &fx.friend)
            .expect("remove");
        assert!(fx.db.active_timer(&fx.friend).expect("timer").is_some());
    }

    #[test]
    fn deleting_a_board_should_stop_the_timer_of_its_members() {
        let fx = fixture();
        fx.db
            .set_board_member(&fx.board, "bob", BoardRole::Member)
            .expect("set");
        run_timer_on(&fx, &fx.board);
        fx.db.delete_board(&fx.board).expect("delete");
        assert!(fx.db.active_timer(&fx.friend).expect("timer").is_none());
    }

    #[test]
    fn deleting_the_owner_account_should_remove_the_member_rows_of_its_boards() {
        let fx = fixture();
        let other = fx.db.create_user("carol").expect("carol");
        let board = fx.db.create_board(&other, "Carol").expect("board");
        fx.db.create_board(&other, "Spare").expect("board");
        fx.db
            .set_board_member(&board, "bob", BoardRole::Viewer)
            .expect("set");
        let outcome = fx.db.delete_member(other.as_str()).expect("delete");
        assert!(matches!(outcome, AdminActionOutcome::Done(_)));
        assert_eq!(rows_left(&fx.db), (0, 0, 0));
        assert!(fx.db.joined_boards(&fx.friend).expect("joined").is_empty());
    }

    fn saved_bookmark(owner: &AccountId, name: &str, shared: bool) -> ReportBookmark {
        ReportBookmark {
            id: format!("bookmark-{name}"),
            owner_id: owner.as_str().to_string(),
            report: "burndown".to_string(),
            name: name.to_string(),
            shared,
            shortcut: false,
            filters: "{}".to_string(),
        }
    }

    fn saved_template(owner: &AccountId, name: &str) -> ExportTemplate {
        ExportTemplate {
            id: format!("template-{name}"),
            owner_id: owner.as_str().to_string(),
            name: name.to_string(),
            choices: r#"{"columns":[],"filters":{},"fields":[]}"#.to_string(),
        }
    }

    fn save_views(fx: &Fixture, board: &str, account: &AccountId, tag: &str) {
        fx.db
            .add_export_template(board, saved_template(account, tag))
            .expect("template");
        for (shared, kind) in [(false, "private"), (true, "shared")] {
            let name = format!("{tag}-{kind}");
            fx.db
                .add_report_bookmark(board, saved_bookmark(account, &name, shared))
                .expect("bookmark");
        }
    }

    fn seed_saved_views(fx: &Fixture) -> AccountId {
        // Add two members and save views for them and for the board owner
        let carol = fx.db.create_user("carol").expect("carol");
        for handle in ["bob", "carol"] {
            fx.db
                .set_board_member(&fx.board, handle, BoardRole::Member)
                .expect("set");
        }
        for (account, tag) in [(&fx.owner, "alice"), (&fx.friend, "bob"), (&carol, "carol")] {
            save_views(fx, &fx.board, account, tag);
        }
        carol
    }

    fn saved_views(fx: &Fixture, board_id: &str) -> (Vec<String>, Vec<(String, String)>) {
        let board = fx.db.board(board_id).expect("board").expect("row");
        let mut templates: Vec<String> = board
            .export_templates
            .into_iter()
            .map(|template| format!("{}:{}", template.name, template.owner_id))
            .collect();
        templates.sort();
        let mut bookmarks: Vec<(String, String)> = board
            .report_bookmarks
            .into_iter()
            .map(|bookmark| (bookmark.name, bookmark.owner_id))
            .collect();
        bookmarks.sort();
        (templates, bookmarks)
    }

    fn lose_membership(fx: &Fixture, path: &str) {
        match path {
            "leave or removal" => {
                assert!(
                    fx.db
                        .remove_board_member(&fx.board, &fx.friend)
                        .expect("remove")
                );
            }
            "account deletion" => {
                assert_eq!(
                    fx.db.delete_account(&fx.friend).expect("delete"),
                    AccountDeleteOutcome::Deleted { remaining: 2 }
                );
            }
            other => panic!("unknown path {other}"),
        }
    }

    #[test]
    fn member_should_lose_saved_views() {
        for path in ["leave or removal", "account deletion"] {
            // Seed views for three accounts, drop the member, and read what the board keeps
            let fx = fixture();
            let carol = seed_saved_views(&fx);
            lose_membership(&fx, path);
            let (templates, bookmarks) = saved_views(&fx, &fx.board);

            // Check that only the leaving member's templates and private bookmarks went
            assert_eq!(
                templates,
                [
                    format!("alice:{}", fx.owner.as_str()),
                    format!("carol:{}", carol.as_str())
                ],
                "{path}"
            );
            let names: Vec<&str> = bookmarks.iter().map(|(name, _)| name.as_str()).collect();
            assert_eq!(
                names,
                [
                    "alice-private",
                    "alice-shared",
                    "bob-shared",
                    "carol-private",
                    "carol-shared"
                ],
                "{path}"
            );
        }
    }

    #[test]
    fn deleting_an_account_should_clear_its_saved_views_on_every_joined_board() {
        // Join a second board and save views on both boards
        let fx = fixture();
        seed_saved_views(&fx);
        let second = fx.db.create_board(&fx.owner, "Second").expect("board");
        fx.db
            .set_board_member(&second, "bob", BoardRole::Member)
            .expect("set");
        save_views(&fx, &second, &fx.friend, "bob");
        save_views(&fx, &second, &fx.owner, "alice");

        // Delete the account and check that the second board keeps only the owner's views
        fx.db.delete_account(&fx.friend).expect("delete");
        let (templates, bookmarks) = saved_views(&fx, &second);
        assert_eq!(templates, [format!("alice:{}", fx.owner.as_str())]);
        assert_eq!(
            bookmarks,
            [
                ("alice-private".to_string(), fx.owner.as_str().to_string()),
                ("alice-shared".to_string(), fx.owner.as_str().to_string()),
                ("bob-shared".to_string(), fx.owner.as_str().to_string()),
            ]
        );
    }

    #[test]
    fn shared_bookmark_should_pass_to_the_board_owner() {
        for path in ["leave or removal", "account deletion"] {
            // Seed views, drop the member, and look up who now holds each shared bookmark
            let fx = fixture();
            let carol = seed_saved_views(&fx);
            lose_membership(&fx, path);
            let (_, bookmarks) = saved_views(&fx, &fx.board);
            let owner = |name: &str| {
                bookmarks
                    .iter()
                    .find(|(held, _)| held == name)
                    .map(|(_, owner)| owner.clone())
            };
            assert_eq!(
                owner("bob-shared").as_deref(),
                Some(fx.owner.as_str()),
                "{path}"
            );
            assert_eq!(
                owner("carol-shared").as_deref(),
                Some(carol.as_str()),
                "{path}"
            );

            // Rename and delete the handed-over bookmark as the board owner
            let patch = BookmarkPatch {
                name: Some("Renamed".to_string()),
                ..BookmarkPatch::default()
            };
            let renamed = fx
                .db
                .update_report_bookmark(&fx.board, "bookmark-bob-shared", fx.owner.as_str(), patch)
                .expect("update")
                .expect("the owner changes it");
            assert_eq!(renamed.name, "Renamed", "{path}");
            assert!(
                fx.db
                    .remove_report_bookmark(&fx.board, "bookmark-bob-shared", fx.owner.as_str())
                    .expect("remove"),
                "{path}"
            );
        }
    }

    #[test]
    fn leaving_a_board_should_keep_the_views_of_a_board_the_member_owns() {
        // Save views on a board the member owns and leave another board
        let fx = fixture();
        fx.db
            .set_board_member(&fx.board, "bob", BoardRole::Member)
            .expect("set");
        let mine = fx.db.create_board(&fx.friend, "Mine").expect("board");
        save_views(&fx, &mine, &fx.friend, "kept");
        fx.db
            .remove_board_member(&fx.board, &fx.friend)
            .expect("remove");

        // Check that the owned board keeps every template and bookmark with its owner
        let (templates, bookmarks) = saved_views(&fx, &mine);
        assert_eq!(templates, [format!("kept:{}", fx.friend.as_str())]);
        let bob = fx.friend.as_str().to_string();
        assert_eq!(
            bookmarks,
            [
                ("kept-private".to_string(), bob.clone()),
                ("kept-shared".to_string(), bob)
            ]
        );
    }
}
