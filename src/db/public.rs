use std::convert::Infallible;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use chrono::Utc;
use webauthn_rs::prelude::Passkey;

use super::{
    AccountDb, AppState, Db, DbContext, DbResult, DeviceAuthCreateOutcome, DevicePoll,
    FirstPasskeyOutcome, NewAccount, RecoverOutcome, RegisterOutcome,
};
use crate::models::{
    AccountId, AccountStatus, ApiTokenRecord, BoardRow, ColumnRow, DeviceAuthRow, FeedTask,
    InboundAddressRow, InviteRow, PasskeyRow, RecoveryCodeRow, RegistrationMode, TimeFormat,
    UserRow,
};

/// Sign-in, setup, device pairing and the calendar feed, plus the lookups the auth layer makes.
/// It reads no board content except one board's feed, found by its secret token.
#[derive(Clone, Debug)]
pub struct PublicDb {
    /// The database the handle reads and writes.
    db: Db,
}

/// Proof that a calendar-feed token names a board whose owner is active, through which the
/// feed's columns and tasks are read.
#[derive(Debug)]
pub struct FeedGrant(BoardRow);

impl FeedGrant {
    /// Returns the account that owns the board.
    #[must_use]
    pub fn owner_id(&self) -> &str {
        &self.0.owner_id
    }
}

/// Proof that an inbound address names a board whose owner is active, through which mail becomes
/// a task of that owner.
#[derive(Debug)]
pub struct InboundGrant {
    /// The stored address row.
    row: InboundAddressRow,
    /// The account that owns the address's board.
    owner: AccountId,
}

impl InboundGrant {
    /// Returns the address row, which holds only the hash of the address.
    #[must_use]
    pub fn row(&self) -> &InboundAddressRow {
        &self.row
    }
}

/// What a calendar feed shows: one board's columns and tasks.
#[derive(Clone, Debug)]
pub struct FeedBoard {
    /// The board the feed token names.
    pub board: BoardRow,
    /// The board's columns, in board order.
    pub columns: Vec<ColumnRow>,
    /// The board's tasks, in board order, with only what the feed shows.
    pub tasks: Vec<FeedTask>,
}

#[axum::async_trait]
impl FromRequestParts<AppState> for PublicDb {
    type Rejection = Infallible;

    async fn from_request_parts(_: &mut Parts, state: &AppState) -> Result<Self, Infallible> {
        Ok(state.public())
    }
}

impl PublicDb {
    /// Seconds a device-pairing code stays valid.
    pub const DEVICE_CODE_TTL_SECONDS: i64 = Db::DEVICE_CODE_TTL_SECONDS;
    /// Minimum seconds between token polls for one device code.
    pub const DEVICE_POLL_INTERVAL_SECONDS: i64 = Db::DEVICE_POLL_INTERVAL_SECONDS;

    /// Returns the handle over `db`.
    pub(crate) fn new(db: Db) -> Self {
        Self { db }
    }

    /// Returns how many passkeys are registered.
    pub fn passkey_count(&self) -> DbResult<u64> {
        self.db.passkey_count()
    }

    /// Returns the instance's owner, its admin, if it exists yet.
    pub fn owner(&self) -> DbResult<Option<UserRow>> {
        self.db.owner()
    }

    /// Returns the instance's owner, creating it as the admin `username` when there is none.
    pub fn ensure_owner(&self, username: &str) -> DbResult<UserRow> {
        self.db.ensure_owner(username)
    }

    /// Returns `user`'s passkeys, oldest first, which a sign-in naming that user matches against.
    pub fn passkeys_of(&self, user: &AccountId) -> DbResult<Vec<PasskeyRow>> {
        self.db.passkeys_of(user)
    }

    /// Records a sign-in with passkey `id`, storing its updated `credential`.
    pub fn record_passkey_use(&self, id: &str, credential: &Passkey, now: i64) -> DbResult<bool> {
        self.db.record_passkey_use(id, credential, now)
    }

    /// Stores the instance's first passkey and the `recovery` code when one is given, refusing
    /// once any passkey exists.
    pub fn claim_first_passkey(
        &self,
        user: &UserRow,
        passkey: &PasskeyRow,
        recovery: Option<&RecoveryCodeRow>,
    ) -> DbResult<FirstPasskeyOutcome> {
        self.db.claim_first_passkey(user, passkey, recovery)
    }

    /// Opens a session for `user` that came from `device`, and returns its token.
    pub fn create_session(&self, user: &AccountId, device: &str) -> DbResult<String> {
        self.db.create_session(user, device)
    }

    /// Ends the session with `token`.
    pub fn delete_session(&self, token: &str) -> DbResult<()> {
        self.db.delete_session(token)
    }

    /// Returns whether session `token` proved a passkey within the re-verification window before
    /// `now`.
    pub fn session_is_fresh(&self, token: &str, now: i64) -> DbResult<bool> {
        self.db.session_is_fresh(token, now)
    }

    /// Records that session `token` just proved a passkey, and returns whether the session
    /// exists.
    pub fn verify_session(&self, token: &str) -> DbResult<bool> {
        self.db.verify_session(token)
    }

    /// Returns the account a session token signs in. An expired session signs in nobody and is
    /// deleted.
    pub fn user_for_token(&self, token: &str) -> DbResult<Option<UserRow>> {
        self.db.user_for_token(token)
    }

    /// Returns the account with `id`.
    pub fn user(&self, id: &str) -> DbResult<Option<UserRow>> {
        self.db.user(id)
    }

    /// Returns the account whose handle is `handle`, in any case.
    pub fn account_by_handle(&self, handle: &str) -> DbResult<Option<UserRow>> {
        self.db.account_by_handle(handle)
    }

    /// Returns whether an account has the handle `handle`, in any case.
    pub fn handle_taken(&self, handle: &str) -> DbResult<bool> {
        self.db.handle_taken(handle)
    }

    /// Returns the live invite whose token hashes to `hash`.
    pub fn invite(&self, hash: &str, now: i64) -> DbResult<Option<InviteRow>> {
        self.db.invite(hash, now)
    }

    /// Returns how a person without an invite link gets an account.
    pub fn registration(&self) -> DbResult<RegistrationMode> {
        self.db.registration()
    }

    /// Returns whether as many accounts as the admin's `pending_cap` already wait for approval.
    pub fn pending_queue_full(&self) -> DbResult<bool> {
        self.db.pending_queue_full()
    }

    /// Stores a member account registered through an invite, using the invite up, or one that
    /// requests to join, which waits for the admin.
    pub fn register_account(&self, new: &NewAccount<'_>, now: i64) -> DbResult<RegisterOutcome> {
        self.db.register_account(new, now)
    }

    /// Returns `account`'s recovery code row, absent until it gets one.
    pub fn recovery_code(&self, account: &AccountId) -> DbResult<Option<RecoveryCodeRow>> {
        self.db.recovery_code(account)
    }

    /// Adds `passkey` to `account`, replaces its recovery code and revokes its tokens, other
    /// passkeys and sessions, unless its stored code is no longer the one hashed as
    /// `expected_hash`.
    pub fn recover_account(
        &self,
        account: &AccountId,
        expected_hash: &str,
        passkey: &PasskeyRow,
        recovery: &RecoveryCodeRow,
    ) -> DbResult<RecoverOutcome> {
        self.db
            .recover_account(account, expected_hash, passkey, recovery)
    }

    /// Finds the API token `raw` names.
    pub fn find_api_token(&self, raw: &str) -> DbResult<Option<ApiTokenRecord>> {
        self.db.find_api_token(raw)
    }

    /// Returns whether `raw` is a token a suspension took from its account.
    pub fn is_suspended_token(&self, raw: &str) -> DbResult<bool> {
        self.db.is_suspended_token(raw)
    }

    /// Returns the time format `account` chose, or the default when its settings cannot be read.
    pub fn time_format(&self, account: &AccountId) -> TimeFormat {
        self.db
            .settings(account)
            .map(|settings| settings.time_format)
            .unwrap_or_default()
    }

    /// Records that `account` made a request at `now`, at most once an hour and in memory only.
    pub fn touch_account(&self, account: &AccountId, now: i64) {
        self.db.touch_account(account, now);
    }

    /// Stores `now`, `network` and `agent` as the last use of token `id`.
    pub fn touch_api_token(
        &self,
        id: &str,
        now: i64,
        network: Option<String>,
        agent: Option<String>,
    ) -> DbResult<()> {
        self.db.touch_api_token(id, now, network, agent)
    }

    /// Stores a new device-pairing request, first deleting requests past their retention.
    pub fn create_device_auth(
        &self,
        row: &DeviceAuthRow,
        now: i64,
    ) -> DbResult<DeviceAuthCreateOutcome> {
        self.db.create_device_auth(row, now)
    }

    /// Answers one token poll, having `mint` build the tokens of an approved request.
    pub fn poll_device_auth<F>(
        &self,
        device_code_hash: &str,
        now: i64,
        mint: F,
    ) -> DbResult<DevicePoll>
    where
        F: FnOnce(&DeviceAuthRow) -> Vec<ApiTokenRecord>,
    {
        self.db.poll_device_auth(device_code_hash, now, mint)
    }

    /// Returns the grant to read the board whose calendar-feed token is `raw` when its owner is
    /// active, and records the read as a use of the board. Reads no task.
    pub fn calendar_feed_grant(&self, raw: &str) -> DbResult<Option<FeedGrant>> {
        let Some(board) = self
            .feed_board(raw)
            .context("Failed to read the calendar feed board")?
        else {
            return Ok(None);
        };
        self.db.touch_board(&board.id, Utc::now().timestamp());
        Ok(Some(FeedGrant(board)))
    }

    /// Returns the board `grant` names with its columns and tasks, when the token `raw` still
    /// names that board and its owner is still active.
    pub fn calendar_feed(&self, raw: &str, grant: FeedGrant) -> DbResult<Option<FeedBoard>> {
        let Some(board) = self
            .feed_board(raw)
            .context("Failed to read the calendar feed board")?
            .filter(|board| board.id == grant.0.id)
        else {
            return Ok(None);
        };
        let lanes = self
            .db
            .list_swimlanes(&board.id)
            .context("Failed to list the swimlanes of the feed board")?;
        let mut tasks = Vec::new();
        for id in self
            .db
            .board_task_ids(&board.id)
            .context("Failed to list the task ids of the feed board")?
        {
            tasks.extend(
                self.db
                    .task_as::<FeedTask>(&id)
                    .context("Failed to read a task of the feed board")?
                    .filter(|task| {
                        task.kind.is_work()
                            && !board
                                .lane_of(&lanes, task.swimlane_id.as_deref())
                                .is_some_and(|lane| lane.archived)
                    }),
            );
        }
        Ok(Some(FeedBoard {
            columns: self
                .db
                .list_columns(&board.id)
                .context("Failed to list the columns of the feed board")?,
            tasks,
            board,
        }))
    }

    /// Returns the grant of the inbound address `address` when its board's owner is active.
    pub fn inbound_grant(&self, address: &str) -> DbResult<Option<InboundGrant>> {
        let Some(row) = self
            .db
            .inbound_by_address(address)
            .context("Failed to read the inbound address")?
        else {
            return Ok(None);
        };
        let Some(board) = self
            .db
            .board(&row.board_id)
            .context("Failed to read the board of the inbound address")?
        else {
            return Ok(None);
        };
        let active = self
            .db
            .user(&board.owner_id)
            .context("Failed to read the owner of the board")?
            .is_some_and(|owner| owner.status == AccountStatus::Active);
        Ok(active.then(|| InboundGrant {
            row,
            owner: AccountId::new(board.owner_id),
        }))
    }

    /// Returns the handle bound to the account that owns the board of `grant`.
    #[must_use]
    pub fn inbound_account(&self, grant: &InboundGrant) -> AccountDb {
        self.db.account(&grant.owner)
    }

    /// Returns the board whose calendar-feed token is `raw` when its owner is active.
    fn feed_board(&self, raw: &str) -> DbResult<Option<BoardRow>> {
        let Some(board) = self
            .db
            .board_by_feed_token(raw)
            .context("Failed to read the board of the feed token")?
        else {
            return Ok(None);
        };
        let active = self
            .db
            .user(&board.owner_id)
            .context("Failed to read the owner of the board")?
            .is_some_and(|owner| owner.status == AccountStatus::Active);
        Ok(active.then_some(board))
    }
}
