use std::collections::HashSet;
use std::fmt;
use std::fs::File;
use std::path::Path;

use redb::{ReadOnlyDatabase, ReadTransaction, ReadableDatabase};
use serde_json::Value;

use super::files::AttachmentFiles;
use super::{
    ACCOUNT_SETTINGS, BIN, BOARDS, BOARDS_BY_OWNER, COLORS_BY_BOARD, COLUMNS, COLUMNS_BY_BOARD,
    DbContext, DbResult, ENTRIES_BY_TASK, FIELD_DEFS, FIELDS_BY_BOARD, SCHEMA_VERSION, SWIMLANES,
    SWIMLANES_BY_BOARD, TASK_COLORS, TASKS, TASKS_BY_COLUMN, TIME_ENTRIES, USERS,
    has_legacy_attachment_table, index_in, link_event_target, named_in, owned_board_in, read_in,
    read_schema_version, redacted_history, refuse_newer, role_in, rows_in, settings_or_default,
    txn_saved_templates, txn_untied_entries,
};
use crate::models::{
    AccountId, BoardAccess, BoardRow, BoardTemplateRow, BreakActivity, ColorRow, ColumnRow,
    FieldDefRow, Settings, SwimlaneRow, TaskEvent, TaskHead, TaskRow, TimeEntryRow, UserRow,
};

/// A template an account saved, with the snapshot of the board it was made from.
#[derive(Clone, Debug)]
pub struct SavedTemplate {
    /// The template row.
    pub row: BoardTemplateRow,
    /// The stored snapshot, or [`None`] when the row has none.
    pub snapshot: Option<Value>,
}

/// A task a link names, as the board archive describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkTarget {
    /// The name of the task the link names.
    pub task_name: String,
    /// The name of the board that task sits on.
    pub board_name: String,
}

/// One board of one account, read through a single read transaction, so every read sees the
/// same committed state however long the archive takes to write.
pub struct BoardSnapshot {
    /// The read transaction every read goes through.
    txn: ReadTransaction,
    /// The files that hold the bytes of the board's attachments.
    files: AttachmentFiles,
    /// The account that owns the board.
    account: AccountId,
    /// The board as it was when the snapshot opened.
    board: BoardRow,
    /// The boards a link may name.
    boards: BoardAccess,
}

impl fmt::Debug for BoardSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoardSnapshot")
            .field("account", &self.account)
            .field("board", &self.board.id)
            .finish_non_exhaustive()
    }
}

impl BoardSnapshot {
    /// Returns the snapshot of board `board_id` read through `txn`, whose links name only `boards`,
    /// or [`None`] when `account` does not own it.
    pub(crate) fn open(
        txn: ReadTransaction,
        files: AttachmentFiles,
        account: &AccountId,
        boards: BoardAccess,
        board_id: &str,
    ) -> DbResult<Option<Self>> {
        if role_in(&txn, account, board_id)
            .context("Failed to read the board role")?
            .is_none()
        {
            return Ok(None);
        }
        let Some(board) =
            read_in::<BoardRow>(&txn, BOARDS, board_id).context("Failed to read the board row")?
        else {
            return Ok(None);
        };
        Ok(Some(Self {
            txn,
            files,
            account: account.clone(),
            board,
            boards,
        }))
    }

    /// Returns the board row.
    #[must_use]
    pub fn board(&self) -> &BoardRow {
        &self.board
    }

    /// Returns the account with `id`, if it still exists.
    pub fn user(&self, id: &str) -> DbResult<Option<UserRow>> {
        read_in::<UserRow>(&self.txn, USERS, id)
    }

    /// Returns the board's columns in board order.
    pub fn columns(&self) -> DbResult<Vec<ColumnRow>> {
        let mut columns = Vec::new();
        for id in index_in(&self.txn, COLUMNS_BY_BOARD, &self.board.id)
            .context("Failed to read the board's column index")?
        {
            columns.extend(
                read_in::<ColumnRow>(&self.txn, COLUMNS, &id)
                    .context("Failed to read the column row")?,
            );
        }
        columns.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
        Ok(columns)
    }

    /// Returns the board's swimlanes in board order.
    pub fn swimlanes(&self) -> DbResult<Vec<SwimlaneRow>> {
        let mut lanes = Vec::new();
        for id in index_in(&self.txn, SWIMLANES_BY_BOARD, &self.board.id)
            .context("Failed to read the board's swimlane index")?
        {
            lanes.extend(
                read_in::<SwimlaneRow>(&self.txn, SWIMLANES, &id)
                    .context("Failed to read the swimlane row")?,
            );
        }
        lanes.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
        Ok(lanes)
    }

    /// Returns the board's task colors in palette order.
    pub fn colors(&self) -> DbResult<Vec<ColorRow>> {
        let mut colors = Vec::new();
        for id in index_in(&self.txn, COLORS_BY_BOARD, &self.board.id)
            .context("Failed to read the board's color index")?
        {
            let color = read_in::<ColorRow>(&self.txn, TASK_COLORS, &id)
                .context("Failed to read the color row")?;
            colors.extend(color.map(ColorRow::with_palette_hexes));
        }
        colors.sort_by(|a, b| {
            a.sort_order
                .cmp(&b.sort_order)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(colors)
    }

    /// Returns the board's custom field definitions in board order.
    pub fn fields(&self) -> DbResult<Vec<FieldDefRow>> {
        let mut fields = Vec::new();
        for id in index_in(&self.txn, FIELDS_BY_BOARD, &self.board.id)
            .context("Failed to read the board's field index")?
        {
            fields.extend(
                read_in::<FieldDefRow>(&self.txn, FIELD_DEFS, &id)
                    .context("Failed to read the field row")?,
            );
        }
        fields.sort_by(|a, b| {
            a.position
                .cmp(&b.position)
                .then_with(|| a.created_at.cmp(&b.created_at))
        });
        Ok(fields)
    }

    /// Returns the break activities of the owning account, which time entries name by id.
    pub fn break_activities(&self) -> DbResult<Vec<BreakActivity>> {
        let settings = read_in::<Settings>(&self.txn, ACCOUNT_SETTINGS, self.account.as_str())
            .context("Failed to read the account's settings")?;
        Ok(settings.map(|row| row.break_activities).unwrap_or_default())
    }

    /// Returns the ids of every task on the board, column by column in board order.
    pub fn task_ids(&self) -> DbResult<Vec<String>> {
        let mut ids = Vec::new();
        for column in self
            .columns()
            .context("Failed to read the board's columns")?
        {
            ids.extend(
                index_in(&self.txn, TASKS_BY_COLUMN, &column.id)
                    .context("Failed to read the column's task index")?,
            );
        }
        Ok(ids)
    }

    /// Returns task `id` as stored, or [`None`] when it is gone.
    pub fn task(&self, id: &str) -> DbResult<Option<TaskRow>> {
        read_in::<TaskRow>(&self.txn, TASKS, id)
    }

    /// Returns the time entries logged on task `task_id`, oldest first: every entry for the
    /// board's owner, and the account's own for a member.
    pub fn time_entries(&self, task_id: &str) -> DbResult<Vec<TimeEntryRow>> {
        let owns = self.board.owner_id == self.account.as_str();
        let mut entries = Vec::new();
        for id in index_in(&self.txn, ENTRIES_BY_TASK, task_id)
            .context("Failed to read the task's time entry index")?
        {
            let entry = read_in::<TimeEntryRow>(&self.txn, TIME_ENTRIES, &id)
                .context("Failed to read the time entry row")?;
            entries.extend(entry.filter(|entry| owns || entry.account_id == self.account.as_str()));
        }
        entries.sort_by(|a, b| {
            a.started_at
                .cmp(&b.started_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(entries)
    }

    /// Returns the task and board names of task `id` when the account owns it and the snapshot may
    /// name its board.
    pub fn link_target(&self, id: &str) -> DbResult<Option<LinkTarget>> {
        let Some(head) =
            read_in::<TaskHead>(&self.txn, TASKS, id).context("Failed to read the task row")?
        else {
            return Ok(None);
        };
        let Some(column) = read_in::<ColumnRow>(&self.txn, COLUMNS, &head.column_id)
            .context("Failed to read the column row")?
        else {
            return Ok(None);
        };
        if role_in(&self.txn, &self.account, &column.board_id)
            .context("Failed to read the board role")?
            .is_none()
            || !self.boards.allows(&column.board_id)
        {
            return Ok(None);
        }
        let Some(board) = read_in::<BoardRow>(&self.txn, BOARDS, &column.board_id)
            .context("Failed to read the board row")?
        else {
            return Ok(None);
        };
        Ok(Some(LinkTarget {
            task_name: head.name,
            board_name: board.name,
        }))
    }

    /// Returns whether the archive may hold a link to task `id`: a task outside the token's set
    /// stays out.
    pub fn shows_link(&self, id: &str) -> DbResult<bool> {
        Ok(matches!(self.boards, BoardAccess::All)
            || self
                .link_target(id)
                .context("Failed to read the link target")?
                .is_some())
    }

    /// Returns whether the archive may hold `event`, under the rule of [`Self::shows_link`].
    pub fn shows_event(&self, event: &TaskEvent) -> DbResult<bool> {
        link_event_target(event).map_or(Ok(true), |target| self.shows_link(target))
    }

    /// Returns whether column `id` sits on a board of the account outside the token's set. A
    /// column that no longer exists counts as outside it.
    fn column_outside_set(&self, id: &str) -> DbResult<bool> {
        if matches!(self.boards, BoardAccess::All) {
            return Ok(false);
        }
        let Some(column) = read_in::<ColumnRow>(&self.txn, COLUMNS, id)
            .context("Failed to read the column row")?
        else {
            return Ok(true);
        };
        Ok(!self.boards.allows(&column.board_id)
            && owned_board_in(&self.txn, &self.account, &column.board_id)
                .context("Failed to read the owned board row")?
                .is_some())
    }

    /// Returns the events of `history` the archive may hold, with the names and ids of a board
    /// outside the token's set taken out of the moves from and to it.
    pub fn visible_history(&self, history: Vec<TaskEvent>) -> DbResult<Vec<TaskEvent>> {
        redacted_history(
            history,
            |event| self.shows_event(event),
            |column| self.column_outside_set(column),
        )
    }

    /// Returns whether bytes are stored for attachment `id`.
    pub fn has_attachment(&self, id: &str) -> DbResult<bool> {
        self.files.exists(id)
    }

    /// Opens attachment `id` for reading and returns it with its length, or [`None`] when none
    /// are stored.
    pub fn open_attachment(&self, id: &str) -> DbResult<Option<(File, u64)>> {
        self.files.open_file(id)
    }
}

/// A database file opened read-only for offline reading, which never writes to it, repairs it or
/// upgrades it.
pub struct OfflineDb {
    /// The file, which redb locks against a writer for as long as it is open.
    database: ReadOnlyDatabase,
    /// The files that hold the bytes of the attachments, beside the file.
    files: AttachmentFiles,
}

/// Returns the ids of the attachments the tasks of `database` name.
fn named_attachments(database: &ReadOnlyDatabase) -> DbResult<HashSet<String>> {
    let txn = database
        .begin_read()
        .context("Failed to begin a read transaction")?;
    named_in(
        &txn.open_table(TASKS)
            .context("Failed to open the tasks table")?,
        &txn.open_table(BIN)
            .context("Failed to open the bin table")?,
    )
}

impl fmt::Debug for OfflineDb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OfflineDb").finish_non_exhaustive()
    }
}

impl OfflineDb {
    /// Opens the database file at `path` for reading.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaTooNew`](super::SchemaTooNew) for a file from a newer binary, and an error
    /// naming the way out for a file that a server holds open, one that was not closed cleanly,
    /// or one at an older schema version than this binary reads.
    pub fn open(path: &str) -> DbResult<Self> {
        let database = match ReadOnlyDatabase::open(path) {
            Ok(database) => database,
            Err(redb::DatabaseError::DatabaseAlreadyOpen) => {
                return Err(format!(
                    "database {path} is held open by a running pomb; stop it first, or download \
                     the archive from the board menu"
                )
                .into());
            }
            Err(redb::DatabaseError::RepairAborted) => {
                return Err(format!(
                    "database {path} was not closed cleanly; start pomb on it once so redb can \
                     repair it, stop pomb, then archive"
                )
                .into());
            }
            Err(error) => return Err(format!("database {path}: {error}").into()),
        };
        let found =
            read_schema_version(&database).context("Failed to read the stored schema version")?;
        refuse_newer(path, found, false)
            .context_with_cause("Failed to check the schema version of the database")?;
        if found != Some(SCHEMA_VERSION) {
            let stamp = found.map_or_else(|| "none".to_string(), |version| version.to_string());
            return Err(format!(
                "database {path} has schema version {stamp}, but this pomb binary reads schema \
                 version {SCHEMA_VERSION}; start pomb on it once to upgrade it, stop pomb, then \
                 archive"
            )
            .into());
        }
        if has_legacy_attachment_table(
            database
                .begin_read()
                .context("Failed to begin a read transaction")?
                .list_tables()
                .context("Failed to list the tables")?,
        ) {
            return Err(format!(
                "database {path} still holds its attachments in the database; start pomb on it \
                 once to move them into files, stop pomb, then archive"
            )
            .into());
        }
        let files = AttachmentFiles::beside_or_backup(Path::new(path));
        let named = named_attachments(&database)
            .context("Failed to read the attachment names of the tasks")?;
        let missing = files
            .missing(&named)
            .context("Failed to check for missing attachment files")?;
        if let Some(first) = missing.first() {
            return Err(format!(
                "database {path} names {} attachments that have no file in {}, first {first}; \
                 restore the attachments directory beside the database, or archive from a copy \
                 that has it",
                missing.len(),
                files.dir().display()
            )
            .into());
        }
        Ok(Self { database, files })
    }

    /// Returns every account, ordered by handle.
    pub fn accounts(&self) -> DbResult<Vec<UserRow>> {
        let txn = self
            .database
            .begin_read()
            .context("Failed to begin a read transaction")?;
        let mut users: Vec<UserRow> = rows_in(
            &txn.open_table(USERS)
                .context("Failed to open the users table")?,
        )
        .context("Failed to read the users")?;
        users.sort_by(|a, b| a.username.cmp(&b.username).then_with(|| a.id.cmp(&b.id)));
        Ok(users)
    }

    /// Returns the boards `account` owns, in board order.
    pub fn boards(&self, account: &AccountId) -> DbResult<Vec<BoardRow>> {
        let txn = self
            .database
            .begin_read()
            .context("Failed to begin a read transaction")?;
        let mut boards = Vec::new();
        for id in index_in(&txn, BOARDS_BY_OWNER, account.as_str())
            .context("Failed to read the account's board index")?
        {
            boards.extend(
                owned_board_in(&txn, account, &id).context("Failed to read the owned board row")?,
            );
        }
        boards.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
        Ok(boards)
    }

    /// Returns the settings of `account`, or the defaults when it never saved any.
    ///
    /// # Errors
    ///
    /// Returns an error when the settings cannot be read.
    pub fn account_settings(&self, account: &AccountId) -> DbResult<Settings> {
        let txn = self
            .database
            .begin_read()
            .context("Failed to open a read transaction for the settings")?;
        let stored = read_in::<Settings>(&txn, ACCOUNT_SETTINGS, account.as_str())
            .context("Failed to read the account's settings")?;
        Ok(settings_or_default(stored))
    }

    /// Returns the templates `account` saved with their snapshots, ordered by name.
    ///
    /// # Errors
    ///
    /// Returns an error when a template or its snapshot cannot be read.
    pub fn account_templates(&self, account: &AccountId) -> DbResult<Vec<SavedTemplate>> {
        let txn = self
            .database
            .begin_read()
            .context("Failed to open a read transaction for the templates")?;
        txn_saved_templates(&txn, account)
    }

    /// Returns the time entries `account` logged on no task, oldest first.
    ///
    /// # Errors
    ///
    /// Returns an error when an entry cannot be read.
    pub fn untied_entries(&self, account: &AccountId) -> DbResult<Vec<TimeEntryRow>> {
        let txn = self
            .database
            .begin_read()
            .context("Failed to open a read transaction for the time entries")?;
        txn_untied_entries(&txn, account)
    }

    /// Returns the snapshot of board `board_id`, or [`None`] when `account` does not own it.
    pub fn snapshot(&self, account: &AccountId, board_id: &str) -> DbResult<Option<BoardSnapshot>> {
        BoardSnapshot::open(
            self.database
                .begin_read()
                .context("Failed to begin a read transaction")?,
            self.files.clone(),
            account,
            BoardAccess::All,
            board_id,
        )
    }
}
