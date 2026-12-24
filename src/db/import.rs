use std::path::PathBuf;

use serde_json::{Map, Value};
use uuid::Uuid;

use super::usage::{
    OverQuota, refuse_row_past, txn_count_usage, txn_refuse_over_bytes, txn_store_entry,
    txn_store_owned, txn_store_task,
};
use super::{
    ACCOUNT_SETTINGS, BOARDS, Bound, COLORS_BY_BOARD, COLUMNS, COLUMNS_BY_BOARD, Db, DbContext,
    DbResult, ENTRIES_BY_TASK, FIELD_DEFS, FIELDS_BY_BOARD, LINKS_BY_TARGET,
    MAX_TEMPLATE_ROW_BYTES, SWIMLANES, SWIMLANES_BY_BOARD, TASK_COLORS, TASKS, TASKS_BY_COLUMN,
    TEMPLATES_BY_OWNER, WriteTxn, index_in, mmap_insert, settings_or_default,
    txn_ensure_board_colors, txn_ensure_single_default, txn_insert_board, txn_merge_board_config,
    txn_read_one, txn_refuse_board_over_bytes, txn_refuse_over_quota, txn_refuse_stranded,
    txn_store_board, txn_store_template, write_one,
};
use crate::models::{
    AccountId, Actor, BoardRow, BoardTemplateRow, ColorRow, ColumnRow, FieldDefRow, LimitGroup,
    Quota, Settings, SwimlaneRow, TaskRow, TextCap, TimeEntryRow,
};

/// One saved template of an account import.
#[derive(Clone, Debug)]
pub struct TemplateImport {
    /// The template's name, already validated.
    pub name: String,
    /// The template's description, already validated.
    pub description: String,
    /// The snapshot of the board, which names no account, or null.
    pub snapshot: Value,
}

/// Everything an account import restores, every id already fresh.
#[derive(Clone, Debug)]
pub struct AccountImport {
    /// The settings that replace the stored ones, except for the favorite boards and the avatar.
    pub settings: Settings,
    /// The templates to save as new ones.
    pub templates: Vec<TemplateImport>,
    /// The time entries to log on no task, which the account owns.
    pub entries: Vec<TimeEntryRow>,
}

/// The spooled bytes of one attachment's file.
#[derive(Clone, Debug)]
pub struct FileImport {
    /// The id of the attachment of the task row the bytes belong to.
    pub id: String,
    /// The file that holds the bytes.
    pub path: PathBuf,
    /// The file's size in bytes.
    pub size: u64,
}

/// One task of an import, with the files of its attachments and its time entries.
#[derive(Clone, Debug)]
pub struct TaskImport {
    /// The task row, whose column, swimlane, color and link targets are ids of the import.
    pub row: TaskRow,
    /// The file of each attachment of `row`.
    pub files: Vec<FileImport>,
    /// The time entries logged on the task.
    pub entries: Vec<TimeEntryRow>,
}

/// Everything a new board is made of, every id already fresh and every reference inside it
/// resolved to one, except the `board_id` of the rows of the layout, which the write fills in.
#[derive(Clone, Debug)]
pub struct BoardImport {
    /// The board's name, already validated.
    pub name: String,
    /// The board's settings bag, without any secret.
    pub settings: Map<String, Value>,
    /// The board's task colors.
    pub colors: Vec<ColorRow>,
    /// The board's columns.
    pub columns: Vec<ColumnRow>,
    /// The board's swimlanes.
    pub swimlanes: Vec<SwimlaneRow>,
    /// The board's custom field definitions.
    pub fields: Vec<FieldDefRow>,
    /// The board's limit groups, over the ids of `columns`.
    pub limit_groups: Vec<LimitGroup>,
    /// The board's tasks.
    pub tasks: Vec<TaskImport>,
}

impl Db {
    /// Stores `import` as a new board of `owner`, which joins the set of the API token
    /// `joining_token`, or of none when the string is empty, and returns the board's id.
    ///
    /// Everything is written in one transaction, through the same checks as the writes that make
    /// each row one at a time. A quota, a text cap or a row cap that the import breaks refuses
    /// the whole board and writes nothing. The tasks are `actor`'s.
    pub(crate) fn import_board(
        &self,
        owner: &AccountId,
        import: BoardImport,
        joining_token: &str,
        actor: Actor<'_>,
    ) -> DbResult<String> {
        let file_ids: Vec<String> = import
            .tasks
            .iter()
            .flat_map(|task| task.files.iter().map(|file| file.id.clone()))
            .collect();
        let stored = self.write_board(owner, import, joining_token, actor);
        if stored.is_err() {
            self.files.remove(&file_ids);
        }
        stored
    }

    /// Restores `import` into `account` in one transaction.
    ///
    /// The settings replace the stored ones, which keep their favorite boards and their avatar.
    /// Each template is saved as a new one and each entry is logged as a new one. A quota or a
    /// text cap that the import breaks refuses all of it and writes nothing.
    pub(crate) fn import_account(
        &self,
        account: &AccountId,
        import: AccountImport,
    ) -> DbResult<()> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the account import")?;
        txn_refuse_stranded(&txn, account)
            .context_with_cause("Failed to check that the account is not stranded")?;
        let owner = account.as_str();

        // Settings never take a favorite board, a remembered filter or an avatar from the file
        let stored = txn_read_one::<Settings>(&txn, ACCOUNT_SETTINGS, owner)
            .context("Failed to read the stored settings")?;
        let held = settings_or_default(stored.clone());
        let mut settings = import.settings;
        settings.favorite_boards = held.favorite_boards;
        settings.remembered_filters = held.remembered_filters;
        settings.avatar = held.avatar;
        settings
            .check_caps(stored.as_ref())
            .context_with_cause("Failed to check the settings text caps")?;
        write_one(&txn, ACCOUNT_SETTINGS, owner, &settings)
            .context("Failed to write the imported settings")?;

        // Templates are new rows of the account, held to its quotas
        let saved = index_in(&txn, TEMPLATES_BY_OWNER, owner)
            .context("Failed to count the saved templates")?
            .len();
        txn_refuse_over_quota(
            &txn,
            owner,
            Quota::TemplatesPerAccount,
            saved + import.templates.len(),
        )
        .context_with_cause("Failed to check the template quota")?;
        for template in import.templates {
            let snapshot = serde_json::to_vec(&template.snapshot)
                .context("Failed to encode the template snapshot")?;
            refuse_row_past(
                Bound::TemplateRowBytes,
                MAX_TEMPLATE_ROW_BYTES,
                snapshot.len() as u64,
                0,
            )
            .context_with_cause("Failed to check the template size")?;
            let mut row = BoardTemplateRow {
                id: Uuid::new_v4().to_string(),
                name: template.name,
                description: template.description,
                built_in: false,
                owner_id: Some(owner.to_string()),
                snapshot_bytes: snapshot.len() as u64,
            };
            let bytes = serde_json::to_vec(&row)
                .context("Failed to encode the template row")?
                .len() as u64
                + row.snapshot_bytes;
            txn_refuse_over_bytes(&txn, owner, bytes, 0)
                .context_with_cause("Failed to check the stored bytes quota")?;
            txn_count_usage(&txn, owner, bytes, 0).context("Failed to count the stored bytes")?;
            txn_store_template(&txn, &mut row, &snapshot)
                .context("Failed to store the template")?;
        }

        // Entries belong to no task, so they sit in no task index
        for entry in &import.entries {
            txn_store_entry(&txn, entry, OverQuota::Refuse)
                .context_with_cause("Failed to store the time entry")?;
        }
        txn.commit().context("Failed to commit the transaction")?;
        Ok(())
    }

    /// Writes the board and its tasks in one transaction.
    fn write_board(
        &self,
        owner: &AccountId,
        import: BoardImport,
        joining_token: &str,
        actor: Actor<'_>,
    ) -> DbResult<String> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let board_id =
            txn_insert_board(&txn, owner, &import.name, joining_token, OverQuota::Refuse)
                .context_with_cause("Failed to store the board")?;
        TextCap::CONFIG
            .check(&Value::Object(import.settings.clone()).to_string())
            .context_with_cause("Failed to check the board settings text cap")?;
        txn_merge_board_config(&txn, &board_id, import.settings)
            .context("Failed to write the imported board settings")?;

        for mut color in import.colors {
            color.board_id.clone_from(&board_id);
            txn_store_owned(&txn, TASK_COLORS, &color.id, &color, OverQuota::Refuse)
                .context_with_cause("Failed to store the color")?;
            mmap_insert(&txn, COLORS_BY_BOARD, &board_id, &color.id)
                .context("Failed to write the imported color index")?;
        }
        txn_ensure_board_colors(&txn, &board_id)
            .context("Failed to fill in the imported board colors")?;
        txn_ensure_single_default(&txn, &board_id)
            .context("Failed to settle the imported default color")?;

        txn_refuse_over_quota(
            &txn,
            owner.as_str(),
            Quota::ColumnsPerBoard,
            import.columns.len(),
        )
        .context_with_cause("Failed to check the column quota")?;
        for mut column in import.columns {
            column.board_id.clone_from(&board_id);
            txn_store_owned(&txn, COLUMNS, &column.id, &column, OverQuota::Refuse)
                .context_with_cause("Failed to store the column")?;
            mmap_insert(&txn, COLUMNS_BY_BOARD, &board_id, &column.id)
                .context("Failed to write the imported column index")?;
        }
        if !import.limit_groups.is_empty()
            && let Some(mut board) = txn_read_one::<BoardRow>(&txn, BOARDS, &board_id)
                .context("Failed to read the imported board row")?
        {
            board.limit_groups = import.limit_groups;
            txn_store_board(&txn, &board, OverQuota::Refuse)
                .context_with_cause("Failed to store the limit groups")?;
        }
        txn_refuse_over_quota(
            &txn,
            owner.as_str(),
            Quota::SwimlanesPerBoard,
            import.swimlanes.len(),
        )
        .context_with_cause("Failed to check the swimlane quota")?;
        for mut lane in import.swimlanes {
            lane.board_id.clone_from(&board_id);
            txn_store_owned(&txn, SWIMLANES, &lane.id, &lane, OverQuota::Refuse)
                .context_with_cause("Failed to store the swimlane")?;
            mmap_insert(&txn, SWIMLANES_BY_BOARD, &board_id, &lane.id)
                .context("Failed to write the imported swimlane index")?;
        }
        txn_refuse_over_quota(
            &txn,
            owner.as_str(),
            Quota::FieldsPerBoard,
            import.fields.len(),
        )
        .context_with_cause("Failed to check the field quota")?;
        for mut field in import.fields {
            field.board_id.clone_from(&board_id);
            txn_store_owned(&txn, FIELD_DEFS, &field.id, &field, OverQuota::Refuse)
                .context_with_cause("Failed to store the field")?;
            mmap_insert(&txn, FIELDS_BY_BOARD, &board_id, &field.id)
                .context("Failed to write the imported field index")?;
        }

        txn_refuse_over_quota(
            &txn,
            owner.as_str(),
            Quota::TasksPerBoard,
            import.tasks.len(),
        )
        .context_with_cause("Failed to check the task quota")?;
        for task in import.tasks {
            self.import_task(&txn, owner, task, actor)
                .context_with_cause("Failed to import a task")?;
        }
        txn_refuse_board_over_bytes(&txn, &board_id, 0)
            .context_with_cause("Failed to check the stored bytes quota of the board")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(board_id)
    }

    /// Stores one task of an import with its attachment files and time entries, inside an open
    /// write transaction.
    fn import_task(
        &self,
        txn: &WriteTxn<'_>,
        owner: &AccountId,
        task: TaskImport,
        actor: Actor<'_>,
    ) -> DbResult<()> {
        let TaskImport {
            row,
            files,
            entries,
        } = task;
        let account = owner.as_str();
        txn_refuse_over_quota(txn, account, Quota::CommentsPerTask, row.comments.len())
            .context_with_cause("Failed to check the comment quota")?;
        txn_refuse_over_quota(
            txn,
            account,
            Quota::AttachmentsPerTask,
            row.attachments.len(),
        )
        .context_with_cause("Failed to check the attachment quota")?;
        for file in &files {
            txn_refuse_over_bytes(txn, account, file.size, 0)
                .context_with_cause("Failed to check the stored bytes quota")?;
            txn_count_usage(txn, account, file.size, 0)
                .context("Failed to count the stored bytes")?;
            self.files
                .copy_from(&file.id, &file.path)
                .context("Failed to copy the attachment file")?;
        }
        txn_store_task(
            txn,
            &mut txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?,
            &row,
            OverQuota::Refuse,
            actor,
        )
        .context_with_cause("Failed to store the task")?;
        mmap_insert(txn, TASKS_BY_COLUMN, &row.column_id, &row.id)
            .context("Failed to write the task column index")?;
        for link in &row.links {
            mmap_insert(txn, LINKS_BY_TARGET, &link.target_id, &row.id)
                .context("Failed to write the task link index")?;
        }
        for entry in &entries {
            txn_store_entry(txn, entry, OverQuota::Refuse)
                .context_with_cause("Failed to store the time entry")?;
            mmap_insert(txn, ENTRIES_BY_TASK, &row.id, &entry.id)
                .context("Failed to write the time entry task index")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use chrono::Utc;

    use super::*;
    use crate::db::support::{count, db_with_member, leave_room, recounted};
    use crate::db::{MAX_FIELD_DEF_ROW_BYTES, QuotaExceeded, Stranded, in_chain};
    use crate::models::{Cap, FieldKind, FieldOwner, RoleStamp, TaskAttachment, TooLong};

    fn open_with_admin(dir: &tempfile::TempDir) -> (Db, AccountId) {
        let db = Db::connect(dir.path().join("import.redb").to_str().expect("utf8 path"))
            .expect("connect");
        let admin = db.create_user("admin").expect("admin");
        (db, admin)
    }

    fn account_import() -> AccountImport {
        AccountImport {
            settings: Settings::default(),
            templates: Vec::new(),
            entries: Vec::new(),
        }
    }

    fn template_import(snapshot: Value) -> TemplateImport {
        TemplateImport {
            name: "Mine".to_string(),
            description: String::new(),
            snapshot,
        }
    }

    fn entry_with_note(account: &AccountId, note: String) -> TimeEntryRow {
        TimeEntryRow {
            id: "entry".to_string(),
            task_id: String::new(),
            minutes: 5,
            seconds: 300,
            note,
            started_at: Utc::now().to_rfc3339(),
            kind: "manual".to_string(),
            interrupted: false,
            interrupt_reason: None,
            labels: Vec::new(),
            created_by: "chip".to_string(),
            activity_id: None,
            account_id: account.as_str().to_string(),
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

    fn board_import() -> BoardImport {
        BoardImport {
            name: "Imported".to_string(),
            settings: Map::new(),
            colors: Vec::new(),
            columns: Vec::new(),
            swimlanes: Vec::new(),
            fields: Vec::new(),
            limit_groups: Vec::new(),
            tasks: Vec::new(),
        }
    }

    fn open_with_room_for_a_board(dir: &tempfile::TempDir) -> (Db, AccountId) {
        let (db, member) = db_with_member(&dir.path().join("import.redb"));
        let board = BoardRow {
            id: Uuid::new_v4().to_string(),
            name: "Imported".to_string(),
            position: 0,
            owner_id: member.as_str().to_string(),
            config_json: "{}".to_string(),
            report_bookmarks: Vec::new(),
            export_templates: Vec::new(),
            seats: Vec::new(),
            limit_groups: Vec::new(),
        };
        let bytes = serde_json::to_vec(&board).expect("board row").len() as u64;
        leave_room(&db, &member, bytes);
        (db, member)
    }

    fn stored_bytes_refusal() -> QuotaExceeded {
        QuotaExceeded::of(Quota::StoredMibPerAccount, 1)
    }

    fn one_past(cap: Cap) -> usize {
        match cap {
            Cap::Chars(max) | Cap::Bytes(max) | Cap::Items(max) => max + 1,
        }
    }

    #[test]
    fn import_account_should_carry_the_account_gone_text_under_its_context() {
        // Open a database that holds only the admin account
        let dir = tempfile::tempdir().expect("tempdir");
        let (db, _admin) = open_with_admin(&dir);
        let ghost = AccountId::new("no-such-account");

        // Import into an account that does not exist
        let error = db
            .import_account(&ghost, account_import())
            .expect_err("a deleted account");

        // The message leads with its cause's text, and the cause stays in the chain
        assert_eq!(
            error.to_string(),
            format!(
                "Failed to check that the account is not stranded: {}",
                Stranded::AccountGone
            )
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<Stranded>(chain), Some(&Stranded::AccountGone));
    }

    #[test]
    fn import_account_should_carry_the_settings_cap_text_under_its_context() {
        // Describe settings whose full name is past its cap
        let dir = tempfile::tempdir().expect("tempdir");
        let (db, admin) = open_with_admin(&dir);
        let mut import = account_import();
        import.settings.full_name = "n".repeat(one_past(TextCap::FULL_NAME.cap));

        // Import them
        let error = db
            .import_account(&admin, import)
            .expect_err("a name past its cap");

        // The message leads with its cause's text, and the cause stays in the chain
        let cap = TooLong {
            field: TextCap::FULL_NAME.field,
            cap: TextCap::FULL_NAME.cap,
        };
        assert_eq!(
            error.to_string(),
            format!("Failed to check the settings text caps: {cap}")
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<TooLong>(chain), Some(&cap));
    }

    #[test]
    fn import_account_should_carry_the_template_quota_text_under_its_context() {
        // Allow a member one template and describe two
        let dir = tempfile::tempdir().expect("tempdir");
        let (db, member) = db_with_member(&dir.path().join("import.redb"));
        db.update_instance_settings(|settings| settings.quotas.templates_per_account = 1)
            .expect("quotas");
        let mut import = account_import();
        import.templates = vec![template_import(Value::Null), template_import(Value::Null)];

        // Import them
        let error = db
            .import_account(&member, import)
            .expect_err("a second template past the quota");

        // The message leads with its cause's text, and the cause stays in the chain
        let full = QuotaExceeded::of(Quota::TemplatesPerAccount, 1);
        assert_eq!(
            error.to_string(),
            format!("Failed to check the template quota: {full}")
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<QuotaExceeded>(chain), Some(&full));
    }

    #[test]
    fn import_account_should_carry_the_template_size_text_under_its_context() {
        // Describe a template whose snapshot is past the row cap
        let dir = tempfile::tempdir().expect("tempdir");
        let (db, admin) = open_with_admin(&dir);
        let mut import = account_import();
        import.templates = vec![template_import(Value::String(
            "x".repeat(MAX_TEMPLATE_ROW_BYTES),
        ))];

        // Import it
        let error = db
            .import_account(&admin, import)
            .expect_err("a snapshot past the row cap");

        // The message leads with its cause's text, and the cause stays in the chain
        let past = QuotaExceeded {
            bound: Bound::TemplateRowBytes,
            limit: MAX_TEMPLATE_ROW_BYTES as u64,
        };
        assert_eq!(
            error.to_string(),
            format!("Failed to check the template size: {past}")
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<QuotaExceeded>(chain), Some(&past));
    }

    #[test]
    fn import_account_should_carry_the_stored_bytes_text_under_its_context() {
        // Fill a member's storage and describe one template
        let dir = tempfile::tempdir().expect("tempdir");
        let (db, member) = db_with_member(&dir.path().join("import.redb"));
        leave_room(&db, &member, 0);
        let mut import = account_import();
        import.templates = vec![template_import(Value::Null)];

        // Import it
        let error = db
            .import_account(&member, import)
            .expect_err("a member with no room left");

        // The message leads with its cause's text, and the cause stays in the chain
        let full = stored_bytes_refusal();
        assert_eq!(
            error.to_string(),
            format!("Failed to check the stored bytes quota: {full}")
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<QuotaExceeded>(chain), Some(&full));
    }

    #[test]
    fn import_account_should_carry_the_time_entry_text_under_its_context() {
        // Describe a time entry whose note is past its cap
        let dir = tempfile::tempdir().expect("tempdir");
        let (db, admin) = open_with_admin(&dir);
        let mut import = account_import();
        import.entries = vec![entry_with_note(
            &admin,
            "n".repeat(one_past(TextCap::ENTRY_NOTE.cap)),
        )];

        // Import it
        let error = db
            .import_account(&admin, import)
            .expect_err("a note past its cap");

        // The message leads with its cause's text, and the cause stays in the chain
        let cap = TooLong {
            field: TextCap::ENTRY_NOTE.field,
            cap: TextCap::ENTRY_NOTE.cap,
        };
        assert_eq!(
            error.to_string(),
            format!("Failed to store the time entry: Failed to check the time entry sizes: {cap}")
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<TooLong>(chain), Some(&cap));
    }

    #[test]
    fn import_board_should_carry_the_settings_cap_text_under_its_context() {
        // Describe a board whose settings are past their cap
        let dir = tempfile::tempdir().expect("tempdir");
        let (db, admin) = open_with_admin(&dir);
        let mut import = board_import();
        import.settings.insert(
            "note".to_string(),
            Value::String("n".repeat(one_past(TextCap::CONFIG.cap))),
        );

        // Import it
        let error = db
            .import_board(&admin, import, "", Actor::SYSTEM)
            .expect_err("settings past the cap");

        // The message leads with its cause's text, and the cause stays in the chain
        let cap = TooLong {
            field: TextCap::CONFIG.field,
            cap: TextCap::CONFIG.cap,
        };
        assert_eq!(
            error.to_string(),
            format!("Failed to check the board settings text cap: {cap}")
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<TooLong>(chain), Some(&cap));
    }

    #[test]
    fn import_board_should_carry_the_color_store_text_under_its_context() {
        // Leave a member room for the board row alone and describe a board with a color
        let dir = tempfile::tempdir().expect("tempdir");
        let (db, member) = open_with_room_for_a_board(&dir);
        let mut import = board_import();
        import.colors = vec![ColorRow {
            id: "color".to_string(),
            board_id: String::new(),
            value: "yellow".to_string(),
            label: "Yellow".to_string(),
            description: String::new(),
            background_hex: "#fff9c4".to_string(),
            border_hex: "#fbc02d".to_string(),
            light_hex: "#fffde7".to_string(),
            enabled: true,
            is_default: true,
            sort_order: 0,
        }];

        // Import it
        let error = db
            .import_board(&member, import, "", Actor::SYSTEM)
            .expect_err("a color with no room left");

        // The message leads with its cause's text, and the cause stays in the chain
        let full = stored_bytes_refusal();
        assert_eq!(
            error.to_string(),
            format!("Failed to store the color: Failed to check the stored bytes quota: {full}")
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<QuotaExceeded>(chain), Some(&full));
    }

    #[test]
    fn import_board_should_carry_the_column_store_text_under_its_context() {
        // Leave a member room for the board row alone and describe a board with a column
        let dir = tempfile::tempdir().expect("tempdir");
        let (db, member) = open_with_room_for_a_board(&dir);
        let mut import = board_import();
        import.columns = vec![ColumnRow {
            id: "column".to_string(),
            board_id: String::new(),
            name: "Todo".to_string(),
            position: 0,
            wip_limit: None,
            is_done: false,
            description: String::new(),
            collapsed: false,
            config_json: "{}".to_string(),
            former_names: Vec::new(),
            watchers: Vec::new(),
            stage: None,
            clears_blockers: false,
            gate_pending: false,
        }];

        // Import it
        let error = db
            .import_board(&member, import, "", Actor::SYSTEM)
            .expect_err("a column with no room left");

        // The message leads with its cause's text, and the cause stays in the chain
        let full = stored_bytes_refusal();
        assert_eq!(
            error.to_string(),
            format!("Failed to store the column: Failed to check the stored bytes quota: {full}")
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<QuotaExceeded>(chain), Some(&full));
    }

    #[test]
    fn import_board_should_carry_the_limit_groups_store_text_under_its_context() {
        // Leave a member room for the board row alone and describe a board with a limit group
        let dir = tempfile::tempdir().expect("tempdir");
        let (db, member) = open_with_room_for_a_board(&dir);
        let mut import = board_import();
        import.limit_groups = vec![LimitGroup {
            id: "group".to_string(),
            column_ids: vec!["first".to_string(), "second".to_string()],
            limit: 3,
        }];

        // Import it
        let error = db
            .import_board(&member, import, "", Actor::SYSTEM)
            .expect_err("limit groups with no room left");

        // The message leads with its cause's text, and the cause stays in the chain
        let full = stored_bytes_refusal();
        assert_eq!(
            error.to_string(),
            format!(
                "Failed to store the limit groups: Failed to store the board: Failed to check the stored bytes quota: {full}"
            )
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<QuotaExceeded>(chain), Some(&full));
    }

    #[test]
    fn import_board_should_carry_the_swimlane_store_text_under_its_context() {
        // Leave a member room for the board row alone and describe a board with a swimlane
        let dir = tempfile::tempdir().expect("tempdir");
        let (db, member) = open_with_room_for_a_board(&dir);
        let mut import = board_import();
        import.swimlanes = vec![SwimlaneRow {
            id: "lane".to_string(),
            board_id: String::new(),
            name: "Lane".to_string(),
            position: 0,
            description: String::new(),
            limits: Vec::new(),
            collapsed: false,
            archived: false,
            height: None,
        }];

        // Import it
        let error = db
            .import_board(&member, import, "", Actor::SYSTEM)
            .expect_err("a swimlane with no room left");

        // The message leads with its cause's text, and the cause stays in the chain
        let full = stored_bytes_refusal();
        assert_eq!(
            error.to_string(),
            format!("Failed to store the swimlane: Failed to check the stored bytes quota: {full}")
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<QuotaExceeded>(chain), Some(&full));
    }

    #[test]
    fn import_board_should_carry_the_field_store_text_under_its_context() {
        // Describe a board with a field definition past its row cap
        let dir = tempfile::tempdir().expect("tempdir");
        let (db, admin) = open_with_admin(&dir);
        let mut import = board_import();
        import.fields = vec![FieldDefRow {
            id: "field".to_string(),
            board_id: String::new(),
            key: "choice".to_string(),
            label: "Choice".to_string(),
            kind: FieldKind::Select,
            options: vec!["o".repeat(MAX_FIELD_DEF_ROW_BYTES)],
            columns: Vec::new(),
            default: None,
            required: false,
            owner: FieldOwner::User,
            position: 0,
            created_at: String::new(),
        }];

        // Import it
        let error = db
            .import_board(&admin, import, "", Actor::SYSTEM)
            .expect_err("a definition past the row cap");

        // The message leads with its cause's text, and the cause stays in the chain
        let past = QuotaExceeded {
            bound: Bound::FieldDefRowBytes,
            limit: MAX_FIELD_DEF_ROW_BYTES as u64,
        };
        assert_eq!(
            error.to_string(),
            format!("Failed to store the field: Failed to check the row size: {past}")
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<QuotaExceeded>(chain), Some(&past));
    }

    #[test]
    fn import_board_should_count_everything_it_stores_against_its_owner() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("import.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let owner = db.create_user("chip").expect("user");
        let column = ColumnRow {
            id: "column".to_string(),
            board_id: String::new(),
            name: "Todo".to_string(),
            position: 0,
            wip_limit: None,
            is_done: false,
            description: String::new(),
            collapsed: false,
            config_json: "{}".to_string(),
            former_names: Vec::new(),
            watchers: Vec::new(),
            stage: None,
            clears_blockers: false,
            gate_pending: false,
        };
        let file_id = uuid::Uuid::new_v4().to_string();
        let mut row = Db::new_task_row("column", None, "Task", 1, None);
        row.attachments.push(TaskAttachment {
            id: file_id.clone(),
            name: "a.bin".to_string(),
            mime: "application/octet-stream".to_string(),
            size: 4096,
            uploaded_by: "chip".to_string(),
            token_name: None,
            parent_token: None,
            stamp: RoleStamp::default(),
            created_at: Utc::now().to_rfc3339(),
            sha256: None,
            url: None,
            edited_at: None,
            versions: Vec::new(),
        });
        let entry = TimeEntryRow {
            id: "entry".to_string(),
            task_id: row.id.clone(),
            minutes: 5,
            seconds: 300,
            note: "worked".to_string(),
            started_at: Utc::now().to_rfc3339(),
            kind: "manual".to_string(),
            interrupted: false,
            interrupt_reason: None,
            labels: Vec::new(),
            created_by: "chip".to_string(),
            activity_id: None,
            account_id: owner.as_str().to_string(),
            role: None,
            token_name: None,
            parent_token: None,
            role_id: None,
            role_name: None,
            cost_micros: None,
            input_tokens: None,
            output_tokens: None,
        };
        let file = dir.path().join("spooled");
        std::fs::write(&file, vec![7u8; 4096]).expect("spool");
        let import = BoardImport {
            name: "Imported".to_string(),
            settings: Map::new(),
            colors: Vec::new(),
            columns: vec![column],
            swimlanes: Vec::new(),
            fields: Vec::new(),
            limit_groups: Vec::new(),
            tasks: vec![TaskImport {
                row,
                files: vec![FileImport {
                    id: file_id.clone(),
                    path: file,
                    size: 4096,
                }],
                entries: vec![entry],
            }],
        };

        let board = db
            .import_board(&owner, import, "", Actor::SYSTEM)
            .expect("import");

        let kept = db.stored_bytes_by_account().expect("usage");
        assert!(kept[owner.as_str()] > 4096, "{kept:?}");
        assert_eq!(kept, recounted(&db));
        assert_eq!(db.board_tasks(&board).expect("tasks").len(), 1);
        assert_eq!(db.account_entries(&owner).expect("entries").len(), 1);
        let colors = db.list_colors(&board).expect("colors");
        assert_eq!(colors.iter().filter(|color| color.is_default).count(), 1);
        assert_eq!(
            db.read_attachment_data(&file_id)
                .expect("read")
                .expect("bytes"),
            vec![7u8; 4096]
        );
    }

    fn task_with_file(position: &str, id: &str, spooled: PathBuf) -> TaskImport {
        let mut row = Db::new_task_row("column", None, position, 1, None);
        row.attachments.push(TaskAttachment {
            id: id.to_string(),
            name: "a.bin".to_string(),
            mime: "application/octet-stream".to_string(),
            size: 16,
            uploaded_by: "chip".to_string(),
            token_name: None,
            parent_token: None,
            stamp: RoleStamp::default(),
            created_at: Utc::now().to_rfc3339(),
            sha256: None,
            url: None,
            edited_at: None,
            versions: Vec::new(),
        });
        TaskImport {
            row,
            files: vec![FileImport {
                id: id.to_string(),
                path: spooled,
                size: 16,
            }],
            entries: Vec::new(),
        }
    }

    #[test]
    fn import_board_should_leave_the_attachment_directory_empty_when_it_fails_after_a_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("import.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let owner = db.create_user("chip").expect("user");
        let spooled = dir.path().join("spooled");
        std::fs::write(&spooled, [7u8; 16]).expect("spool");
        let first = task_with_file("First", &uuid::Uuid::new_v4().to_string(), spooled);
        let second = task_with_file(
            "Second",
            &uuid::Uuid::new_v4().to_string(),
            dir.path().join("never-spooled"),
        );
        let import = BoardImport {
            name: "Imported".to_string(),
            settings: Map::new(),
            colors: Vec::new(),
            columns: vec![ColumnRow {
                id: "column".to_string(),
                board_id: String::new(),
                name: "Todo".to_string(),
                position: 0,
                wip_limit: None,
                is_done: false,
                description: String::new(),
                collapsed: false,
                config_json: "{}".to_string(),
                former_names: Vec::new(),
                watchers: Vec::new(),
                stage: None,
                clears_blockers: false,
                gate_pending: false,
            }],
            swimlanes: Vec::new(),
            fields: Vec::new(),
            limit_groups: Vec::new(),
            tasks: vec![first, second],
        };
        let before = db.stored_bytes_by_account().expect("usage");
        let boards = db.owner_boards(&owner).expect("boards").len();

        db.import_board(&owner, import, "", Actor::SYSTEM)
            .expect_err("the second file is missing");

        assert_eq!(count(&db.files), 0);
        assert_eq!(db.owner_boards(&owner).expect("boards").len(), boards);
        assert_eq!(db.stored_bytes_by_account().expect("usage"), before);
    }
}
