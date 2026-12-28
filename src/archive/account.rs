use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ArchiveError, TimeInfo, time_entry_info};
use crate::db::SavedTemplate;
use crate::models::{AccountRole, Settings, TimeEntryRow, UserRow};

/// Value of the `format` key of every account's `account.json`.
pub(crate) const ACCOUNT_FORMAT: &str = "pomb-account-archive";

/// Filter ids of a saved time spent report that name a row of a board, which mean nothing in
/// another instance.
pub(crate) const BOARD_FILTERS: [&str; 3] = ["spent-board", "spent-color", "spent-swimlane"];

/// The parts `account.json` is made from.
#[derive(Clone, Debug)]
pub struct AccountParts {
    /// The account's row.
    pub user: UserRow,
    /// The account's settings.
    pub settings: Settings,
    /// The templates the account saved.
    pub templates: Vec<SavedTemplate>,
    /// The time entries the account logged on no task, oldest first.
    pub entries: Vec<TimeEntryRow>,
}

/// A saved template as `account.json` describes it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TemplateInfo {
    /// The template's name.
    pub(crate) name: String,
    /// The template's description.
    pub(crate) description: String,
    /// The snapshot of the board, as stored, or null.
    pub(crate) snapshot: Option<Value>,
}

/// An account's `account.json`: its handle and role, its settings, its saved templates and the
/// time entries it logged on no task.
///
/// The settings leave out `favorite_boards` and `remembered_filters`, and each saved time spent
/// report drops its `spent-board`, `spent-color` and `spent-swimlane` filters, which name board
/// ids, colors and lanes that mean nothing after an import. Every other settings key stays as
/// stored. The file holds no token, passkey, session or recovery code, and no hash of one.
#[derive(Serialize)]
pub struct AccountDocument {
    /// Always [`ACCOUNT_FORMAT`].
    format: &'static str,
    /// The version of pomb that wrote the file.
    pomb_version: &'static str,
    /// When the file was written, as RFC 3339.
    exported_at: String,
    /// The account's handle.
    handle: String,
    /// The account's role, `admin` or `member`.
    role: AccountRole,
    /// The account's settings, as the settings page stores them, without the keys above.
    settings: Value,
    /// The templates the account saved.
    templates: Vec<TemplateInfo>,
    /// The time entries the account logged on no task, oldest first.
    time_entries: Vec<TimeInfo>,
}

/// Returns `settings` as JSON without the favorite boards and without the filters of each saved
/// report that name a board, a color or a lane.
fn portable_settings(mut settings: Settings) -> Result<Value, ArchiveError> {
    for bookmark in &mut settings.spent_bookmarks {
        bookmark
            .filters
            .retain(|id, _| !BOARD_FILTERS.contains(&id.as_str()));
    }
    let mut json = serde_json::to_value(&settings)
        .map_err(|error| ArchiveError::new(format!("settings: {error}")))?;
    if let Value::Object(map) = &mut json {
        map.remove("favorite_boards");
        map.remove("remembered_filters");
    }
    Ok(json)
}

impl AccountDocument {
    /// Returns the document of `parts`, written at `now`.
    ///
    /// # Errors
    ///
    /// Returns [`ArchiveError`] when the settings cannot be written as JSON.
    pub fn new(parts: AccountParts, now: DateTime<Utc>) -> Result<Self, ArchiveError> {
        // Settings go out without the ids that mean nothing elsewhere
        let AccountParts {
            user,
            settings,
            templates,
            entries,
        } = parts;
        let activities: Vec<(String, String)> = settings
            .break_activities
            .iter()
            .map(|activity| (activity.id.clone(), activity.name.clone()))
            .collect();
        let settings_json = portable_settings(settings)?;

        // Entries name their break activity, not its id
        let time_entries = entries
            .into_iter()
            .map(|entry| {
                let activity = entry.activity_id.as_ref().and_then(|id| {
                    activities
                        .iter()
                        .find(|(known, _)| known == id)
                        .map(|(_, name)| name.clone())
                });
                time_entry_info(entry, activity, &user.username)
            })
            .collect();

        // The document holds the account's handle and role, never its credentials
        Ok(Self {
            format: ACCOUNT_FORMAT,
            pomb_version: env!("CARGO_PKG_VERSION"),
            exported_at: now.to_rfc3339_opts(SecondsFormat::Secs, true),
            handle: user.username,
            role: user.role,
            settings: settings_json,
            templates: templates
                .into_iter()
                .map(|template| TemplateInfo {
                    name: template.row.name,
                    description: template.row.description,
                    snapshot: template.snapshot,
                })
                .collect(),
            time_entries,
        })
    }

    /// Returns the document as the bytes of `account.json`.
    ///
    /// # Errors
    ///
    /// Returns [`ArchiveError`] when the document cannot be written as JSON.
    pub fn to_bytes(&self) -> Result<Vec<u8>, ArchiveError> {
        serde_json::to_vec_pretty(self)
            .map_err(|error| ArchiveError::new(format!("account.json: {error}")))
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use serde_json::json;

    use super::*;
    use crate::db::{Db, NewTimeEntry};
    use crate::models::{AccountId, BreakActivity, EntryKind, SpentBookmark};

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 3, 9, 30, 0).unwrap()
    }

    fn parts_of(db: &Db, account: &AccountId) -> AccountParts {
        let user = db.account(account).user().expect("read").expect("account");
        AccountParts {
            user,
            settings: db.settings(account).expect("settings"),
            templates: Vec::new(),
            entries: db.account_entries(account).expect("entries"),
        }
    }

    #[test]
    fn account_document_should_hold_settings_templates_and_untied_time() {
        // Seed settings, a template and one entry with a task and one without
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("pomb.redb").to_str().expect("utf8")).expect("db");
        let account = db.create_user("chip").expect("user");
        let board = db.create_board(&account, "Plans").expect("board");
        let template = db
            .save_board_as_template(&account, &board, "Recipe", "A recipe")
            .expect("save")
            .expect("board exists");
        let filters = [
            ("spent-board", &board[..]),
            ("spent-color", "color-1"),
            ("spent-swimlane", "lane-1"),
            ("spent-period", "week"),
        ]
        .into_iter()
        .map(|(id, value)| (id.to_string(), value.to_string()))
        .collect();
        let mut settings = db.settings(&account).expect("settings");
        settings.full_name = "Chip".to_string();
        settings.dark = true;
        settings.favorite_boards = vec![board.clone()];
        settings
            .remembered_filters
            .insert(board.clone(), "{\"user\":\"all\"}".to_string());
        settings.break_activities = vec![BreakActivity {
            id: "walk".to_string(),
            name: "Walk".to_string(),
            description: String::new(),
            daily_goal: 1,
            daily_limit: None,
        }];
        settings.spent_bookmarks = vec![SpentBookmark {
            name: "Weekly".to_string(),
            filters,
        }];
        db.update_settings(&account, &settings).expect("update");

        // Make the untied entry and the tied one
        let started = "2026-12-01T08:00:00Z";
        let entry = NewTimeEntry {
            task_id: None,
            started_at: started,
            minutes: 5,
            seconds: 300,
            note: "untied",
            kind: EntryKind::ShortBreak,
            interrupted: false,
            interrupt_reason: None,
            labels: &[],
            created_by: "chip",
            activity_id: Some("walk"),
            role: None,
            token_name: None,
            parent_token: None,
            role_id: None,
            role_name: None,
            cost_micros: None,
            input_tokens: None,
            output_tokens: None,
        };
        db.account(&account)
            .create_entry_full(entry)
            .expect("entry");
        let task = db
            .create_task(
                &db.create_column(&board, "Todo", None).expect("column"),
                None,
                "Tied",
                1,
                None,
            )
            .expect("task");
        db.create_entry(&task, 25, "tied").expect("tied entry");

        // Build the document from the parts
        let mut parts = parts_of(&db, &account);
        parts.entries.retain(|entry| entry.task_id.is_empty());
        parts.templates = vec![SavedTemplate {
            row: db.template(&template).expect("read").expect("template"),
            snapshot: Some(json!({"columns": ["Todo"]})),
        }];

        let bytes = AccountDocument::new(parts, now())
            .expect("document")
            .to_bytes()
            .expect("bytes");

        // Read it back
        let doc: Value = serde_json::from_slice(&bytes).expect("parses");
        assert_eq!(doc["format"], "pomb-account-archive");
        assert_eq!(doc["pomb_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(doc["exported_at"], "2026-12-03T09:30:00Z");
        assert_eq!(doc["handle"], "chip");
        assert_eq!(doc["role"], "admin");
        assert_eq!(doc["settings"]["full_name"], "Chip");
        assert_eq!(doc["settings"]["dark"], true);
        assert!(doc["settings"].get("favorite_boards").is_none());
        assert!(doc["settings"].get("remembered_filters").is_none());
        let bookmark = &doc["settings"]["spent_bookmarks"][0];
        assert_eq!(bookmark["name"], "Weekly");
        assert_eq!(bookmark["filters"], json!({"spent-period": "week"}));
        assert_eq!(doc["templates"].as_array().expect("templates").len(), 1);
        assert_eq!(doc["templates"][0]["name"], "Recipe");
        assert_eq!(doc["templates"][0]["description"], "A recipe");
        assert_eq!(
            doc["templates"][0]["snapshot"],
            json!({"columns": ["Todo"]})
        );
        let entries = doc["time_entries"].as_array().expect("entries");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["note"], "untied");
        assert_eq!(entries[0]["break_activity"], "Walk");
        assert_eq!(entries[0]["created_by"], "chip");
    }
}
