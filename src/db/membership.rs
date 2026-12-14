use chrono::Utc;
use redb::{ReadableTable, ReadableTableMetadata};
use serde::de::DeserializeOwned;

use super::activity::txn_mark_boards_used;
use super::agents::txn_remove_agent_roles_of;
use super::dashboards::txn_remove_dashboards_of;
use super::notifications::txn_remove_notifications;
use super::usage::OverQuota;
use super::{
    ACCOUNT_SETTINGS, ACCOUNT_USAGE, ACTIVE_TIMER, ACTIVITY, API_TOKENS, AVATARS, BOARDS_BY_OWNER,
    BUILT_IN_TEMPLATES, DEVICE_AUTHS, DEVICES_BY_ACCOUNT, DEVICES_BY_USER_CODE, Db, DbContext,
    DbResult, ENTRIES_BY_ACCOUNT, INSTANCE_SETTINGS_KEY, INVITES, PASSKEYS_BY_USER, RECOVERY_CODES,
    Rows, SETTINGS, STARTER_BOARD_NAME, SUSPENDED_TOKENS, TEMPLATES_BY_OWNER, TIME_ENTRIES,
    TOKENS_BY_ACCOUNT, USERNAMES, USERS, WriteTxn, index_in, mmap_remove, move_row_to, read_one,
    row_in, rows_in, txn_credential_registered, txn_end_sessions_of, txn_insert_passkey,
    txn_insert_user, txn_instance_settings, txn_mmap_get, txn_owner_boards, txn_read_one,
    txn_refuse_stranded, txn_remove_board, txn_remove_entry, txn_remove_memberships_of,
    txn_remove_passkeys_of, txn_remove_template, txn_remove_tokens_of, txn_store_passkey,
    txn_template_snapshot, txn_templates_of, txn_unindex_device_expiry, write_one,
};
use crate::models::{
    AccountId, AccountRole, AccountStatus, Actor, DeviceAuthRow, DeviceAuthStatus, InstanceMode,
    InstanceSettings, InviteRow, PasskeyRow, RecoveryCodeRow, RegistrationMode, SECONDS_PER_DAY,
    UserRow,
};

/// What [`Db::apply_mode`] did with the stored instance mode.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ModeSwitch {
    /// The stored mode already was the requested one.
    Kept,
    /// The stored mode was `from` and is now the requested one.
    Switched {
        /// The mode stored before.
        from: InstanceMode,
    },
    /// When single mode is asked to serve one account while `accounts` exist.
    Refused {
        /// How many accounts exist.
        accounts: u64,
    },
}

/// An account that registers through an invite or requests to join, with its first passkey and
/// recovery code.
#[derive(Copy, Clone, Debug)]
pub struct NewAccount<'a> {
    /// The member account, its handle already in canonical form. Its stored status follows from
    /// `invite_hash`.
    pub user: &'a UserRow,
    /// The account's first passkey.
    pub passkey: &'a PasskeyRow,
    /// The account's recovery code.
    pub recovery: &'a RecoveryCodeRow,
    /// The hash of the invite token the registration uses up, absent for a request to join.
    pub invite_hash: Option<&'a str>,
}

/// Typed outcome for [`Db::register_account`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RegisterOutcome {
    /// The account, its passkey and its recovery code are stored with this status, and the invite
    /// is used up: active through an invite, pending for a request.
    Registered(AccountStatus),
    /// When the invite is used, revoked, expired or unknown.
    InviteGone,
    /// When the instance takes no requests to join, only invites.
    RegistrationClosed,
    /// When as many accounts as the instance's cap already wait for approval.
    PendingFull,
    /// When another account has the handle.
    HandleTaken,
    /// When a passkey with this credential id is registered already.
    DuplicatePasskey,
}

/// What a recovery revoked from an account.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Revoked {
    /// API tokens deleted.
    pub tokens: u64,
    /// Passkeys deleted, not counting the one the recovery enrolled.
    pub passkeys: u64,
    /// Sessions ended.
    pub sessions: u64,
}

/// Typed outcome for [`Db::recover_account`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RecoverOutcome {
    /// The new passkey and code are stored, and the account's tokens, other passkeys and sessions
    /// are gone.
    Recovered(Revoked),
    /// When the recovery code changed since the ceremony started.
    StaleCode,
    /// When the admin suspended the account since the ceremony started.
    Suspended,
    /// When a passkey with this credential id is registered already.
    DuplicatePasskey,
}

/// Typed outcome for [`Db::delete_account`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AccountDeleteOutcome {
    /// Every row the account owned is gone, and `remaining` accounts are left.
    Deleted {
        /// How many accounts are left.
        remaining: u64,
    },
    /// When no account has that id.
    NotFound,
    /// When the admin's account is deleted while other accounts exist.
    AdminHasAccounts,
}

/// A change the admin makes to a member account's status.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AccountAction {
    /// Lets a pending account in.
    Approve,
    /// Stops an active account: its sessions end and its tokens stop working until it is lifted.
    Suspend,
    /// Lets a suspended account sign in again, and its tokens work again.
    Unsuspend,
}

impl AccountAction {
    /// Returns the status the action moves an account from, and the one it moves it to.
    #[must_use]
    pub fn transition(self) -> (AccountStatus, AccountStatus) {
        match self {
            Self::Approve => (AccountStatus::Pending, AccountStatus::Active),
            Self::Suspend => (AccountStatus::Active, AccountStatus::Suspended),
            Self::Unsuspend => (AccountStatus::Suspended, AccountStatus::Active),
        }
    }
}

/// Typed outcome for [`Db::apply_account_action`] and [`Db::delete_member`].
#[derive(Clone, Debug)]
pub enum AdminActionOutcome {
    /// The account changed, or was deleted with everything it owned.
    Done(UserRow),
    /// When no account has that id.
    NotFound,
    /// When the action targets the admin's own account.
    RefusedAdmin,
    /// When the action does not apply to an account with this status.
    WrongStatus(AccountStatus),
}

/// What the admin sees of an account: no board content, only its standing and its size.
#[derive(Clone, Debug)]
pub struct AccountSummary {
    /// The account.
    pub user: UserRow,
    /// Unix seconds the account was last seen, absent when it never was.
    pub last_seen_at: Option<i64>,
    /// How many boards the account owns.
    pub board_count: u64,
    /// Bytes the account stores in task rows, time entries, saved templates and attachment files.
    pub stored_bytes: u64,
}

/// Returns the id of the account whose handle is `handle` in any case, from an open usernames
/// table.
pub(crate) fn handle_owner_in<R>(tbl: &R, handle: &str) -> DbResult<Option<String>>
where
    R: ReadableTable<&'static str, &'static str>,
{
    let handle = handle.trim();
    for item in tbl
        .iter()
        .context("Failed to iterate the usernames table")?
    {
        let (name, id) = item.context("Failed to read the username")?;
        if name.value().eq_ignore_ascii_case(handle) {
            return Ok(Some(id.value().to_owned()));
        }
    }
    Ok(None)
}

/// Deletes every row of `table` that `owned` picks, inside an open write transaction, and returns
/// how many it deleted. A row that does not parse stays.
fn remove_rows<T>(txn: &WriteTxn<'_>, table: Rows, owned: impl Fn(&T) -> bool) -> DbResult<u64>
where
    T: DeserializeOwned,
{
    let mut removed = 0;
    txn.open_table(table)
        .context("Failed to open the table")?
        .retain(|_, raw| {
            let keep = serde_json::from_slice::<T>(raw)
                .map(|row| !owned(&row))
                .unwrap_or(true);
            removed += u64::from(!keep);
            keep
        })
        .context("Failed to remove the rows")?;
    Ok(removed)
}

/// Deletes `user` and every row it owns inside an open write transaction: its boards with
/// everything in them, templates, time entries, tokens, device requests, sessions, passkeys,
/// recovery code, invites, settings, timer, notifications, activity and handle. Returns the ids of
/// its attachments, whose files the caller deletes once the transaction commits.
pub(crate) fn txn_delete_account(txn: &WriteTxn<'_>, user: &UserRow) -> DbResult<Vec<String>> {
    let id = user.id.as_str();
    let mut attachment_ids = Vec::new();
    for board in txn_owner_boards(txn, id).context("Failed to list the owner's boards")? {
        attachment_ids.extend(txn_remove_board(txn, &board).context("Failed to remove the board")?);
    }
    txn_remove_memberships_of(txn, id).context("Failed to remove the memberships")?;
    {
        let mut entries = txn
            .open_table(TIME_ENTRIES)
            .context("Failed to open the time entries table")?;
        for entry_id in index_in(txn, ENTRIES_BY_ACCOUNT, id)
            .context("Failed to read the time entries index")?
        {
            txn_remove_entry(txn, &mut entries, &entry_id)
                .context("Failed to remove the time entry")?;
        }
    }
    for template_id in
        index_in(txn, TEMPLATES_BY_OWNER, id).context("Failed to read the templates index")?
    {
        txn_remove_template(txn, &template_id).context("Failed to remove the template")?;
    }
    txn_remove_tokens_of(txn, id).context("Failed to remove the tokens")?;
    txn_remove_agent_roles_of(txn, id).context("Failed to remove the agent roles")?;
    txn_remove_dashboards_of(txn, id).context("Failed to remove the dashboards")?;
    for key in
        txn_mmap_get(txn, DEVICES_BY_ACCOUNT, id).context("Failed to read the device requests")?
    {
        let removed = txn
            .open_table(DEVICE_AUTHS)
            .context("Failed to open the device requests table")?
            .remove(key.as_str())
            .context("Failed to remove the device request")?
            .map(|guard| serde_json::from_slice::<DeviceAuthRow>(guard.value()))
            .transpose()
            .context("Failed to parse the device request")?;
        if let Some(request) = removed {
            mmap_remove(txn, DEVICES_BY_USER_CODE, &request.user_code, &key)
                .context("Failed to remove the device user code")?;
            txn_unindex_device_expiry(txn, request.expires_at, &key)
                .context("Failed to remove the device expiry")?;
        }
    }
    txn.open_multimap_table(DEVICES_BY_ACCOUNT)
        .context("Failed to open the account devices table")?
        .remove_all(id)
        .context("Failed to remove the account devices")?;
    txn_end_sessions_of(txn, id, None).context("Failed to end the sessions")?;
    txn_remove_passkeys_of(txn, id).context("Failed to remove the passkeys")?;
    remove_rows(txn, INVITES, |invite: &InviteRow| invite.created_by == id)
        .context("Failed to remove the invites")?;
    for table in [
        RECOVERY_CODES,
        ACCOUNT_SETTINGS,
        AVATARS,
        ACTIVE_TIMER,
        USERS,
    ] {
        txn.open_table(table)
            .context("Failed to open the account table")?
            .remove(id)
            .context("Failed to remove the account row")?;
    }
    txn.open_table(ACTIVITY)
        .context("Failed to open the activity table")?
        .remove(id)
        .context("Failed to remove the activity")?;
    txn.open_table(ACCOUNT_USAGE)
        .context("Failed to open the account usage table")?
        .remove(id)
        .context("Failed to remove the account usage")?;
    txn_remove_notifications(txn, id).context("Failed to remove the notifications")?;
    txn.open_table(USERNAMES)
        .context("Failed to open the usernames table")?
        .remove(user.username.as_str())
        .context("Failed to remove the handle")?;
    Ok(attachment_ids)
}

/// Builds `account`'s first board from the built-in template, inside an open write transaction.
fn txn_build_starter_board(txn: &WriteTxn<'_>, account: &AccountId) -> DbResult<()> {
    let starter = txn_templates_of(txn, BUILT_IN_TEMPLATES)
        .context("Failed to read the built-in templates")?
        .into_iter()
        .find(|template| template.name == Db::BUILTIN_TEMPLATE_NAME)
        .ok_or("the built-in board template is missing")
        .context("Failed to find the built-in board template")?;
    let snapshot = txn_template_snapshot(txn, &starter.id)
        .context("Failed to read the built-in template snapshot")?
        .ok_or("the built-in board template has no snapshot")
        .context("Failed to find the built-in template snapshot")?;
    Db::build_from_template(
        txn,
        account,
        &snapshot,
        STARTER_BOARD_NAME,
        "",
        OverQuota::Allow,
        Actor::SYSTEM,
    )
    .context("Failed to build the starter board")?;
    Ok(())
}

/// Marks every device request `account` approved but whose token is not minted yet as denied,
/// inside an open write transaction, so lifting a suspension never revives it.
fn txn_deny_approved_devices(txn: &WriteTxn<'_>, account: &str) -> DbResult<()> {
    let mut tbl = txn
        .open_table(DEVICE_AUTHS)
        .context("Failed to open the device requests table")?;
    for key in txn_mmap_get(txn, DEVICES_BY_ACCOUNT, account)
        .context("Failed to read the device requests")?
    {
        let Some(mut row) =
            row_in::<DeviceAuthRow, _>(&tbl, &key).context("Failed to read the device request")?
        else {
            continue;
        };
        if row.status == DeviceAuthStatus::Approved {
            row.status = DeviceAuthStatus::Denied;
            tbl.insert(
                key.as_str(),
                serde_json::to_vec(&row)
                    .context("Failed to serialize the device request")?
                    .as_slice(),
            )
            .context("Failed to store the device request")?;
        }
    }
    Ok(())
}

/// Returns how many accounts wait for approval, read inside an open write transaction.
fn txn_pending_count(txn: &WriteTxn<'_>) -> DbResult<u64> {
    let users: Vec<UserRow> = rows_in(
        &txn.open_table(USERS)
            .context("Failed to open the users table")?,
    )
    .context("Failed to read the users")?;
    Ok(users
        .iter()
        .filter(|user| user.status == AccountStatus::Pending)
        .count() as u64)
}

/// Stores `user` with the status `action` moves it to, inside an open write transaction. An
/// approval builds the account's starter board. A suspension ends the account's sessions, denies
/// its approved device requests and moves its tokens to the suspended ones, which never
/// authenticate. Lifting it moves those tokens back.
fn txn_apply_action(txn: &WriteTxn<'_>, user: &UserRow, action: AccountAction) -> DbResult<()> {
    let id = user.id.as_str();
    let (_, to) = action.transition();
    write_one(
        txn,
        USERS,
        id,
        &UserRow {
            status: to,
            ..user.clone()
        },
    )
    .context("Failed to store the user")?;
    match action {
        AccountAction::Approve => txn_build_starter_board(txn, &user.account_id())
            .context("Failed to build the starter board")?,
        AccountAction::Suspend => {
            txn_end_sessions_of(txn, id, None).context("Failed to end the sessions")?;
            txn_deny_approved_devices(txn, id).context("Failed to deny the device requests")?;
            for token in
                txn_mmap_get(txn, TOKENS_BY_ACCOUNT, id).context("Failed to read the tokens")?
            {
                move_row_to(txn, API_TOKENS, &token, SUSPENDED_TOKENS, &token)
                    .context("Failed to suspend the token")?;
            }
        }
        AccountAction::Unsuspend => {
            for token in
                txn_mmap_get(txn, TOKENS_BY_ACCOUNT, id).context("Failed to read the tokens")?
            {
                move_row_to(txn, SUSPENDED_TOKENS, &token, API_TOKENS, &token)
                    .context("Failed to restore the token")?;
            }
            txn_mark_boards_used(txn, id, Utc::now().timestamp())
                .context("Failed to mark the boards used")?;
        }
    }
    Ok(())
}

impl Db {
    /// Most expired requests one write transaction deletes, so expiry never holds the writer for
    /// long.
    const EXPIRY_BATCH_ACCOUNTS: usize = 50;
    /// Days a request to join waits for the admin before it and everything it owns are deleted.
    pub const PENDING_REQUEST_DAYS: i64 = 30;

    /// Stores `mode` as the instance's mode, refusing single mode while more than one account
    /// exists.
    pub fn apply_mode(&self, mode: InstanceMode) -> DbResult<ModeSwitch> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let mut settings =
            txn_instance_settings(&txn).context("Failed to read the instance settings")?;
        let from = settings.mode;
        if from == mode {
            return Ok(ModeSwitch::Kept);
        }
        let accounts = txn
            .open_table(USERS)
            .context("Failed to open the users table")?
            .len()
            .context("Failed to count the users")?;
        if mode == InstanceMode::Single && accounts > 1 {
            return Ok(ModeSwitch::Refused { accounts });
        }
        settings.mode = mode;
        write_one(&txn, SETTINGS, INSTANCE_SETTINGS_KEY, &settings)
            .context("Failed to store the instance settings")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(ModeSwitch::Switched { from })
    }

    /// Returns the stored instance settings, or those of a single-mode instance nobody has edited
    /// when none are stored.
    pub fn instance_settings(&self) -> DbResult<InstanceSettings> {
        let stored: Option<InstanceSettings> = read_one(&self.db, SETTINGS, INSTANCE_SETTINGS_KEY)
            .context("Failed to read the instance settings")?;
        Ok(stored.unwrap_or_default())
    }

    /// Changes the stored instance settings with `edit` in one transaction and returns them.
    pub fn update_instance_settings(
        &self,
        edit: impl FnOnce(&mut InstanceSettings),
    ) -> DbResult<InstanceSettings> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let mut settings =
            txn_instance_settings(&txn).context("Failed to read the instance settings")?;
        edit(&mut settings);
        write_one(&txn, SETTINGS, INSTANCE_SETTINGS_KEY, &settings)
            .context("Failed to store the instance settings")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(settings)
    }

    /// Returns how a person without an invite link gets an account.
    pub fn registration(&self) -> DbResult<RegistrationMode> {
        Ok(self
            .instance_settings()
            .context("Failed to read the instance settings")?
            .registration)
    }

    /// Returns whether as many accounts as the admin's `pending_cap` already wait for approval.
    pub fn pending_queue_full(&self) -> DbResult<bool> {
        let cap = u64::from(
            self.instance_settings()
                .context("Failed to read the instance settings")?
                .pending_cap,
        );
        let txn = self
            .db
            .begin_read()
            .context("Failed to begin a read transaction")?;
        let waiting = rows_in::<UserRow, _>(
            &txn.open_table(USERS)
                .context("Failed to open the users table")?,
        )
        .context("Failed to read the users")?
        .iter()
        .filter(|user| user.status == AccountStatus::Pending)
        .count() as u64;
        Ok(waiting >= cap)
    }

    /// Returns the account whose handle is `handle`, in any case.
    pub fn account_by_handle(&self, handle: &str) -> DbResult<Option<UserRow>> {
        let txn = self
            .db
            .begin_read()
            .context("Failed to begin a read transaction")?;
        let Some(id) = handle_owner_in(
            &txn.open_table(USERNAMES)
                .context("Failed to open the usernames table")?,
            handle,
        )
        .context("Failed to look up the handle")?
        else {
            return Ok(None);
        };
        let tbl = txn
            .open_table(USERS)
            .context("Failed to open the users table")?;
        tbl.get(id.as_str())
            .context("Failed to read the user")?
            .map(|guard| serde_json::from_slice(guard.value()))
            .transpose()
            .context("Failed to parse the user")
    }

    /// Returns the live invite whose token hashes to `hash`, absent once it is used, revoked or
    /// past its expiry at `now`.
    pub fn invite(&self, hash: &str, now: i64) -> DbResult<Option<InviteRow>> {
        let invite: Option<InviteRow> =
            read_one(&self.db, INVITES, hash).context("Failed to read the invite")?;
        Ok(invite.filter(|invite| !invite.is_expired(now)))
    }

    /// Stores an invite under the hash of its token, first deleting invites past their expiry at
    /// `now`.
    pub fn create_invite(&self, hash: &str, invite: &InviteRow, now: i64) -> DbResult<()> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        remove_rows(&txn, INVITES, |row: &InviteRow| row.is_expired(now))
            .context("Failed to remove the expired invites")?;
        write_one(&txn, INVITES, hash, invite).context("Failed to store the invite")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(())
    }

    /// Returns the unused invites, oldest first.
    pub fn list_invites(&self) -> DbResult<Vec<InviteRow>> {
        let txn = self
            .db
            .begin_read()
            .context("Failed to begin a read transaction")?;
        let mut invites: Vec<InviteRow> = rows_in(
            &txn.open_table(INVITES)
                .context("Failed to open the invites table")?,
        )
        .context("Failed to read the invites")?;
        invites.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
        Ok(invites)
    }

    /// Revokes the unused invite `id`. Returns `false` when no unused invite has that id.
    pub fn delete_invite(&self, id: &str) -> DbResult<bool> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let held = {
            let tbl = txn
                .open_table(INVITES)
                .context("Failed to open the invites table")?;
            let mut held = None;
            for item in tbl.iter().context("Failed to iterate the invites table")? {
                let (hash, raw) = item.context("Failed to read the invite")?;
                let invite: InviteRow =
                    serde_json::from_slice(raw.value()).context("Failed to parse the invite")?;
                if invite.id == id {
                    held = Some(hash.value().to_owned());
                    break;
                }
            }
            held
        };
        let Some(hash) = held else {
            return Ok(false);
        };
        txn.open_table(INVITES)
            .context("Failed to open the invites table")?
            .remove(hash.as_str())
            .context("Failed to remove the invite")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(true)
    }

    /// Stores a member account registered through an invite, with its starter board, using the
    /// invite up in the same transaction, so an invite registers one account.
    pub fn register_account(&self, new: &NewAccount<'_>, now: i64) -> DbResult<RegisterOutcome> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let status = match new.invite_hash {
            Some(hash) => {
                let invite: Option<InviteRow> =
                    txn_read_one(&txn, INVITES, hash).context("Failed to read the invite")?;
                if invite.is_none_or(|invite| invite.is_expired(now)) {
                    return Ok(RegisterOutcome::InviteGone);
                }
                AccountStatus::Active
            }
            None => {
                let settings =
                    txn_instance_settings(&txn).context("Failed to read the instance settings")?;
                if settings.registration != RegistrationMode::Request {
                    return Ok(RegisterOutcome::RegistrationClosed);
                }
                if txn_pending_count(&txn).context("Failed to count the pending accounts")?
                    >= u64::from(settings.pending_cap)
                {
                    return Ok(RegisterOutcome::PendingFull);
                }
                AccountStatus::Pending
            }
        };
        if handle_owner_in(
            &txn.open_table(USERNAMES)
                .context("Failed to open the usernames table")?,
            &new.user.username,
        )
        .context("Failed to look up the handle")?
        .is_some()
        {
            return Ok(RegisterOutcome::HandleTaken);
        }
        if txn_credential_registered(&txn, new.passkey).context("Failed to look up the passkey")? {
            return Ok(RegisterOutcome::DuplicatePasskey);
        }
        txn_insert_user(
            &txn,
            &UserRow {
                status,
                ..new.user.clone()
            },
        )
        .context("Failed to store the user")?;
        txn_store_passkey(&txn, new.passkey).context("Failed to store the passkey")?;
        write_one(&txn, RECOVERY_CODES, &new.user.id, new.recovery)
            .context("Failed to store the recovery code")?;
        if let Some(hash) = new.invite_hash {
            txn.open_table(INVITES)
                .context("Failed to open the invites table")?
                .remove(hash)
                .context("Failed to remove the invite")?;
        }
        if status == AccountStatus::Active {
            txn_build_starter_board(&txn, &new.user.account_id())
                .context("Failed to build the starter board")?;
        }
        txn.commit().context("Failed to commit the transaction")?;
        Ok(RegisterOutcome::Registered(status))
    }

    /// Returns whether an account has the handle `handle`, in any case.
    pub fn handle_taken(&self, handle: &str) -> DbResult<bool> {
        let txn = self
            .db
            .begin_read()
            .context("Failed to begin a read transaction")?;
        Ok(handle_owner_in(
            &txn.open_table(USERNAMES)
                .context("Failed to open the usernames table")?,
            handle,
        )
        .context("Failed to look up the handle")?
        .is_some())
    }

    /// Returns `account`'s recovery code row, absent until it gets one.
    pub fn recovery_code(&self, account: &AccountId) -> DbResult<Option<RecoveryCodeRow>> {
        read_one(&self.db, RECOVERY_CODES, account.as_str())
    }

    /// Replaces `account`'s recovery code.
    pub fn set_recovery_code(&self, account: &AccountId, row: &RecoveryCodeRow) -> DbResult<()> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        txn_refuse_stranded(&txn, account)
            .context("Failed to check that the account is not stranded")?;
        write_one(&txn, RECOVERY_CODES, account.as_str(), row)
            .context("Failed to store the recovery code")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(())
    }

    /// Recovers `account` in one transaction: adds `passkey`, replaces its recovery code with
    /// `recovery`, and revokes every API token, every other passkey and every session of the
    /// account, which the outcome counts. Refuses when the stored code is no longer the one hashed
    /// as `expected_hash`, or when the account is suspended.
    pub fn recover_account(
        &self,
        account: &AccountId,
        expected_hash: &str,
        passkey: &PasskeyRow,
        recovery: &RecoveryCodeRow,
    ) -> DbResult<RecoverOutcome> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let stored: Option<RecoveryCodeRow> = txn_read_one(&txn, RECOVERY_CODES, account.as_str())
            .context("Failed to read the recovery code")?;
        if stored.is_none_or(|stored| stored.hash != expected_hash) {
            return Ok(RecoverOutcome::StaleCode);
        }
        let user: Option<UserRow> =
            txn_read_one(&txn, USERS, account.as_str()).context("Failed to read the user")?;
        if user.is_some_and(|user| user.status == AccountStatus::Suspended) {
            return Ok(RecoverOutcome::Suspended);
        }
        if txn_credential_registered(&txn, passkey).context("Failed to look up the passkey")? {
            return Ok(RecoverOutcome::DuplicatePasskey);
        }
        let tokens =
            txn_remove_tokens_of(&txn, account.as_str()).context("Failed to remove the tokens")?;
        let passkeys = txn_mmap_get(&txn, PASSKEYS_BY_USER, account.as_str())
            .context("Failed to read the passkeys")?
            .len() as u64;
        txn_remove_passkeys_of(&txn, account.as_str()).context("Failed to remove the passkeys")?;
        txn_insert_passkey(&txn, passkey).context("Failed to store the passkey")?;
        txn_deny_approved_devices(&txn, account.as_str())
            .context("Failed to deny the device requests")?;
        write_one(&txn, RECOVERY_CODES, account.as_str(), recovery)
            .context("Failed to store the recovery code")?;
        let sessions = txn_end_sessions_of(&txn, account.as_str(), None)
            .context("Failed to end the sessions")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(RecoverOutcome::Recovered(Revoked {
            tokens,
            passkeys,
            sessions,
        }))
    }

    /// Deletes `account` and every row it owns in one transaction: its boards with everything in
    /// them, attachment data, templates, time entries, tokens, device requests, sessions,
    /// passkeys, recovery code, invites, settings, timer, last-seen time and handle. The admin's account is
    /// refused while other accounts exist.
    pub fn delete_account(&self, account: &AccountId) -> DbResult<AccountDeleteOutcome> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let Some(user) = txn_read_one::<UserRow>(&txn, USERS, account.as_str())
            .context("Failed to read the user")?
        else {
            return Ok(AccountDeleteOutcome::NotFound);
        };
        let accounts = txn
            .open_table(USERS)
            .context("Failed to open the users table")?
            .len()
            .context("Failed to count the users")?;
        if user.role == AccountRole::Admin && accounts > 1 {
            return Ok(AccountDeleteOutcome::AdminHasAccounts);
        }
        let attachment_ids =
            txn_delete_account(&txn, &user).context("Failed to delete the account")?;
        txn.commit().context("Failed to commit the transaction")?;
        self.files.remove(&attachment_ids);
        self.forget_activity(account);
        Ok(AccountDeleteOutcome::Deleted {
            remaining: accounts - 1,
        })
    }

    /// Returns every account with when it was last seen and how many boards it owns, oldest
    /// first.
    pub fn account_summaries(&self) -> DbResult<Vec<AccountSummary>> {
        let seen = self
            .last_seen()
            .context("Failed to read the last-seen times")?;
        let stored = self
            .stored_bytes_by_account()
            .context("Failed to read the stored sizes")?;
        let txn = self
            .db
            .begin_read()
            .context("Failed to begin a read transaction")?;
        let mut users: Vec<UserRow> = rows_in(
            &txn.open_table(USERS)
                .context("Failed to open the users table")?,
        )
        .context("Failed to read the users")?;
        users.sort_by(|a, b| (a.created_at, &a.username).cmp(&(b.created_at, &b.username)));
        let boards = txn
            .open_multimap_table(BOARDS_BY_OWNER)
            .context("Failed to open the boards by owner table")?;
        users
            .into_iter()
            .map(|user| {
                Ok(AccountSummary {
                    last_seen_at: seen.get(&user.id).copied(),
                    board_count: boards
                        .get(user.id.as_str())
                        .context("Failed to read the boards by owner")?
                        .len(),
                    stored_bytes: stored.get(&user.id).copied().unwrap_or_default(),
                    user,
                })
            })
            .collect()
    }

    /// Moves the member account `id` along `action` in one transaction. The admin's account and an
    /// account whose status `action` does not start from are refused.
    pub fn apply_account_action(
        &self,
        id: &str,
        action: AccountAction,
    ) -> DbResult<AdminActionOutcome> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let Some(user) =
            txn_read_one::<UserRow>(&txn, USERS, id).context("Failed to read the user")?
        else {
            return Ok(AdminActionOutcome::NotFound);
        };
        if user.role == AccountRole::Admin {
            return Ok(AdminActionOutcome::RefusedAdmin);
        }
        let (from, to) = action.transition();
        if user.status != from {
            return Ok(AdminActionOutcome::WrongStatus(user.status));
        }
        txn_apply_action(&txn, &user, action).context("Failed to apply the account action")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(AdminActionOutcome::Done(UserRow { status: to, ..user }))
    }

    /// Deletes the member account `id` and every row it owns in one transaction, whatever its
    /// status. The admin's account is refused.
    pub fn delete_member(&self, id: &str) -> DbResult<AdminActionOutcome> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let Some(user) =
            txn_read_one::<UserRow>(&txn, USERS, id).context("Failed to read the user")?
        else {
            return Ok(AdminActionOutcome::NotFound);
        };
        if user.role == AccountRole::Admin {
            return Ok(AdminActionOutcome::RefusedAdmin);
        }
        let attachment_ids =
            txn_delete_account(&txn, &user).context("Failed to delete the account")?;
        txn.commit().context("Failed to commit the transaction")?;
        self.files.remove(&attachment_ids);
        self.forget_activity(&user.account_id());
        Ok(AdminActionOutcome::Done(user))
    }

    /// Deletes every request to join older than [`Db::PENDING_REQUEST_DAYS`] at `now`, with
    /// everything it owns, handing each deleted handle to `expired` as soon as its batch commits,
    /// so a later batch that fails loses none of them.
    pub fn expire_pending_requests(&self, now: i64, mut expired: impl FnMut(&str)) -> DbResult<()> {
        let cutoff = now - Self::PENDING_REQUEST_DAYS * SECONDS_PER_DAY;
        let stale =
            |user: &UserRow| user.status == AccountStatus::Pending && user.created_at <= cutoff;
        loop {
            let any = {
                let txn = self
                    .db
                    .begin_read()
                    .context("Failed to begin a read transaction")?;
                rows_in::<UserRow, _>(
                    &txn.open_table(USERS)
                        .context("Failed to open the users table")?,
                )
                .context("Failed to read the users")?
                .iter()
                .any(stale)
            };
            if !any {
                return Ok(());
            }
            let txn = self
                .db
                .begin_write()
                .context("Failed to begin a write transaction")?;
            let batch: Vec<UserRow> = rows_in::<UserRow, _>(
                &txn.open_table(USERS)
                    .context("Failed to open the users table")?,
            )
            .context("Failed to read the users")?
            .into_iter()
            .filter(stale)
            .take(Self::EXPIRY_BATCH_ACCOUNTS)
            .collect();
            let mut attachment_ids = Vec::new();
            for user in &batch {
                attachment_ids.extend(
                    txn_delete_account(&txn, user).context("Failed to delete the account")?,
                );
            }
            txn.commit().context("Failed to commit the transaction")?;
            self.files.remove(&attachment_ids);
            for user in &batch {
                self.forget_activity(&user.account_id());
                expired(&user.username);
            }
        }
    }

    /// Returns whether `raw` is a token a suspension took from its account.
    pub fn is_suspended_token(&self, raw: &str) -> DbResult<bool> {
        Ok(self
            .find_token_in(SUSPENDED_TOKENS, raw)
            .context("Failed to look up the token")?
            .is_some())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::auth::{TokenGrant, new_api_token_record};
    use crate::db::support::attachment_data_count;
    use crate::db::{
        ACCOUNT_GONE, DEVICES_BY_ACCOUNT, DeviceGrant, SESSIONS, SESSIONS_BY_USER, Stranded,
        TOKENS_BY_ACCOUNT, in_chain, mmap_insert, read_in,
    };
    use crate::models::{
        ActiveTimer, Actor, ApiTokenRecord, AuthScope, BIN_RETENTION_DAYS, BoardAccess, Hours,
        Issuance, SessionRow, Settings, TimerMode,
    };

    /// An open database with its admin and a member, both with a board.
    struct Fixture {
        /// Keeps the database directory alive.
        _dir: tempfile::TempDir,
        /// The database.
        db: Db,
        /// The member.
        member: AccountId,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("membership.redb").to_str().expect("utf8"))
            .expect("connect");
        db.create_user("admin").expect("admin");
        let member = db.create_user("bob").expect("member");
        Fixture {
            _dir: dir,
            db,
            member,
        }
    }

    /// Adds a column, a task and an attachment to a fresh board of `account`, returning the
    /// board, the task and the attachment ids.
    fn attached(db: &Db, account: &AccountId, name: &str) -> (String, String, String) {
        let board = db.create_board(account, name).expect("board");
        let column = db.create_column(&board, "Todo", None).expect("column");
        let task = db
            .create_task(&column, None, "Task", 1, None)
            .expect("task");
        let attachment = db
            .add_attachment(&task, "a.txt", "text/plain", b"secret", Actor::SYSTEM)
            .expect("attach")
            .expect("task")
            .id;
        (board, task, attachment)
    }

    #[test]
    fn deleting_a_task_should_keep_its_attachment_bytes_until_the_bin_purges_it() {
        let fx = fixture();
        let (_, task, attachment) = attached(&fx.db, &fx.member, "Bob");
        assert!(
            fx.db
                .read_attachment_data(&attachment)
                .expect("read")
                .is_some()
        );
        assert!(fx.db.delete_task(&task, Actor::SYSTEM).expect("delete"));
        assert!(
            fx.db
                .read_attachment_data(&attachment)
                .expect("read")
                .is_some()
        );
        let after = Utc::now().timestamp() + (BIN_RETENTION_DAYS + 1) * SECONDS_PER_DAY;
        assert_eq!(fx.db.purge_bin(after).expect("purge"), Some(1));
        assert_eq!(fx.db.read_attachment_data(&attachment).expect("read"), None);
    }

    #[test]
    fn deleting_a_board_should_remove_its_attachment_bytes() {
        let fx = fixture();
        let (board, _, attachment) = attached(&fx.db, &fx.member, "Bob");
        fx.db.create_board(&fx.member, "Kept").expect("board");
        fx.db.delete_board(&board).expect("delete");
        assert_eq!(fx.db.read_attachment_data(&attachment).expect("read"), None);
    }

    #[test]
    fn deleting_a_task_then_the_account_should_leave_no_attachment_bytes() {
        let fx = fixture();
        let (_, deleted, early) = attached(&fx.db, &fx.member, "Bob");
        let (_, _, late) = attached(&fx.db, &fx.member, "Bob 2");
        assert!(fx.db.delete_task(&deleted, Actor::SYSTEM).expect("delete"));
        assert_eq!(
            fx.db.delete_account(&fx.member).expect("delete"),
            AccountDeleteOutcome::Deleted { remaining: 1 }
        );
        assert_eq!(attachment_data_count(&fx.db), 0);
        for id in [early, late] {
            assert_eq!(fx.db.read_attachment_data(&id).expect("read"), None);
        }
    }

    #[test]
    fn delete_board_should_prune_the_set_of_every_token_and_device_request() {
        let fx = fixture();
        let doomed = fx.db.create_board(&fx.member, "Doomed").expect("board");
        fx.db.create_board(&fx.member, "Spare").expect("board");
        let set = BoardAccess::Only(BTreeSet::from([doomed.clone()]));
        let (mut live, _) = new_api_token_record(&fx.member, "live", AuthScope::Read, None);
        live.boards = set.clone();
        fx.db.create_api_token(&live).expect("token");
        let (mut suspended, _) = new_api_token_record(&fx.member, "away", AuthScope::Read, None);
        suspended.boards = set.clone();
        fx.db.create_api_token(&suspended).expect("token");
        let now = Utc::now().timestamp();
        let device = DeviceAuthRow {
            device_code_hash: "scoped-device".to_string(),
            issuance: Issuance::default(),
            user_code: "BCDFGHJK".to_string(),
            client_name: "agent".to_string(),
            scope: AuthScope::Read,
            permissions: AuthScope::Read.permissions(),
            boards: set,
            status: DeviceAuthStatus::Approved,
            created_at: now,
            expires_at: now + Db::DEVICE_CODE_TTL_SECONDS,
            last_poll_at: None,
            token_expires_at: None,
            account_id: Some(fx.member.as_str().to_string()),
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
        write_one(&txn, DEVICE_AUTHS, "scoped-device", &device).expect("device");
        mmap_insert(
            &txn,
            DEVICES_BY_ACCOUNT,
            fx.member.as_str(),
            "scoped-device",
        )
        .expect("index");
        txn.commit().expect("commit");

        fx.db.delete_board(&doomed).expect("delete");

        let txn = fx.db.db.begin_read().expect("read");
        let empty = BoardAccess::Only(BTreeSet::new());
        let token = |table, id: &str| -> BoardAccess {
            read_in::<ApiTokenRecord>(&txn, table, id)
                .expect("read")
                .expect("token")
                .boards
        };
        assert_eq!(token(API_TOKENS, &live.id), empty);
        assert_eq!(token(SUSPENDED_TOKENS, &suspended.id), empty);
        let request = read_in::<DeviceAuthRow>(&txn, DEVICE_AUTHS, "scoped-device")
            .expect("read")
            .expect("request");
        assert_eq!(request.boards, empty);
    }

    #[test]
    fn delete_account_should_read_tokens_sessions_and_devices_through_their_indexes() {
        let fx = fixture();
        let member = fx.member.as_str();
        let now = Utc::now().timestamp();
        let (token, _) = new_api_token_record(&fx.member, "agent", AuthScope::Read, None);
        fx.db.create_api_token(&token).expect("token");
        fx.db.create_session(&fx.member, "").expect("session");
        let request = DeviceAuthRow {
            device_code_hash: "indexed-device".to_string(),
            issuance: Issuance::default(),
            user_code: "BCDFGHJK".to_string(),
            client_name: "agent".to_string(),
            scope: AuthScope::Read,
            permissions: AuthScope::Read.permissions(),
            boards: BoardAccess::All,
            status: DeviceAuthStatus::Pending,
            created_at: now,
            expires_at: now + Db::DEVICE_CODE_TTL_SECONDS,
            last_poll_at: None,
            token_expires_at: None,
            account_id: None,
            client_network: None,
            role_id: None,
            requested_role: None,
            requested_boards: Vec::new(),
            requested_hours: None,
            reason: None,
            preset: None,
            grants: Vec::new(),
        };
        fx.db.create_device_auth(&request, now).expect("request");
        let grant = DeviceGrant {
            scope: AuthScope::Read,
            permissions: AuthScope::Read.permissions(),
            boards: BoardAccess::All,
            expires_at: None,
            role_id: None,
            all: true,
            grants: Vec::new(),
            issuance: Issuance::default(),
        };
        assert!(
            fx.db
                .decide_device_auth(&fx.member, &request.user_code, Some(&grant), now)
                .expect("approve")
        );

        let (decoy_token, _) = new_api_token_record(&fx.member, "decoy", AuthScope::Read, None);
        let decoy_session = SessionRow {
            user_id: member.to_string(),
            created_at: Utc::now().to_rfc3339(),
            device: String::new(),
            verified_at: None,
        };
        let decoy_device = DeviceAuthRow {
            device_code_hash: "decoy-device".to_string(),
            account_id: Some(member.to_string()),
            ..request.clone()
        };
        let txn = fx.db.db.begin_write().expect("write");
        write_one(&txn, API_TOKENS, &decoy_token.id, &decoy_token).expect("decoy token");
        write_one(&txn, SESSIONS, "decoy-session", &decoy_session).expect("decoy session");
        write_one(&txn, DEVICE_AUTHS, "decoy-device", &decoy_device).expect("decoy device");
        txn.commit().expect("commit");

        assert_eq!(
            fx.db.delete_account(&fx.member).expect("delete"),
            AccountDeleteOutcome::Deleted { remaining: 1 }
        );
        let txn = fx.db.db.begin_read().expect("read");
        let keys = |table: Rows| -> Vec<String> {
            let tbl = txn.open_table(table).expect("table");
            tbl.iter()
                .expect("iter")
                .map(|item| item.expect("row").0.value().to_string())
                .collect()
        };
        assert_eq!(keys(API_TOKENS), [decoy_token.id]);
        assert_eq!(keys(SESSIONS), ["decoy-session"]);
        assert_eq!(keys(DEVICE_AUTHS), ["decoy-device"]);
        let index = |table| {
            txn.open_multimap_table(table)
                .expect("index")
                .is_empty()
                .expect("len")
        };
        assert!(index(TOKENS_BY_ACCOUNT));
        assert!(index(SESSIONS_BY_USER));
        assert!(index(DEVICES_BY_ACCOUNT));
    }

    #[test]
    fn writes_through_a_deleted_accounts_handle_should_be_refused() {
        let fx = fixture();
        let owned = fx.db.account(&fx.member);
        let board = fx.db.create_board(&fx.member, "Bob").expect("board");
        assert_eq!(
            fx.db.delete_account(&fx.member).expect("delete"),
            AccountDeleteOutcome::Deleted { remaining: 1 }
        );
        let refused = |result: DbResult<()>| {
            let error = result.expect_err("a write for a deleted account");
            assert_eq!(in_chain::<Stranded>(&*error), Some(&Stranded::AccountGone));
            assert!(error.to_string().contains(ACCOUNT_GONE));
        };
        refused(owned.create_board("Again").map(drop));
        refused(owned.update_settings(&Settings::default()));
        refused(owned.set_active_timer(&ActiveTimer {
            task_id: None,
            mode: TimerMode::Stopwatch,
            started_at: 0,
            duration_secs: None,
        }));
        refused(
            owned
                .create_api_token(
                    "agent",
                    TokenGrant {
                        scope: AuthScope::Read,
                        permissions: AuthScope::Read.permissions(),
                        boards: BoardAccess::All,
                        child_lifetime_hours: Hours::DEFAULT.get(),
                        preset: None,
                        all: false,
                        issues_roots: false,
                    },
                    None,
                )
                .map(drop),
        );
        refused(fx.db.create_board(&fx.member, "Direct").map(drop));
        assert!(fx.db.create_column(&board, "Todo", None).is_err());
        assert!(
            fx.db
                .list_boards()
                .expect("boards")
                .iter()
                .all(|row| row.owner_id != fx.member.as_str())
        );
    }
}
