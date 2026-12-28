mod account;
mod import;
mod spool;
mod tar;

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::{fmt, vec};

pub use account::{AccountDocument, AccountParts};
use chrono::{DateTime, SecondsFormat, Utc};
use flate2::Compression;
use flate2::write::GzEncoder;
#[cfg(test)]
pub use import::MAX_ARCHIVE_BYTES;
pub use import::{
    AccountImportCounts, ImportCounts, ImportError, Importer, MAX_ACCOUNT_JSON_BYTES, import_caps,
    read_account, read_board,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
#[cfg(test)]
pub use spool::SPOOL_PREFIX;
pub use spool::Spool;

use crate::db::{BoardSnapshot, DbResult, OfflineDb};
use crate::models::{
    ActorKind, BoardRow, ColorRow, ColumnRow, ColumnStage, FieldColumn, FieldDefRow, FieldKind,
    FieldOwner, HistoryKind, LaneLimit, LimitGroup, LinkKind, OwnerHolder, ParentToken,
    RepeatSchedule, ReviewProposal, SwimlaneRow, TaskClaim, TaskKind, TaskLink, TaskRow,
    TimeEntryRow, repeat_or_legacy,
};
use crate::taskjson::TaskArray;
use crate::text::cut_to_bytes;

/// Value of the `format` key of every archive's `board.json`.
const FORMAT: &str = "pomb-board-archive";

/// Name of the JSON document inside an archive.
const BOARD_JSON: &str = "board.json";

/// Name of the account's JSON document beside its board archives.
const ACCOUNT_JSON: &str = "account.json";

/// Bytes of an attachment's file written to the archive at a time, 64 KiB.
const CHUNK_BYTES: usize = 65_536;

/// Longest attachment file name, in bytes, that the archive keeps.
const ATTACHMENT_NAME_BYTES: usize = 255;

/// Longest account or board name, in bytes, that a path or a download name keeps.
const NAME_BYTES: usize = 80;

/// Why an archive could not be built or written.
#[derive(Debug)]
pub struct ArchiveError(String);

impl ArchiveError {
    /// Returns the error that says `message`.
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for ArchiveError {}

impl From<io::Error> for ArchiveError {
    fn from(error: io::Error) -> Self {
        Self(error.to_string())
    }
}

impl From<Box<dyn Error>> for ArchiveError {
    fn from(error: Box<dyn Error>) -> Self {
        Self(error.to_string())
    }
}

/// The start of `board.json`, up to and including its list of tasks.
#[derive(Serialize)]
struct Document<'a> {
    /// Always [`FORMAT`].
    format: &'static str,
    /// The version of pomb that wrote the archive.
    pomb_version: &'static str,
    /// When the archive was written, as RFC 3339.
    exported_at: &'a str,
    /// The board and its settings.
    board: BoardInfo,
    /// The board's columns, in board order.
    columns: Vec<ColumnInfo>,
    /// The board's swimlanes, in board order.
    swimlanes: Vec<LaneInfo>,
    /// The board's task colors, in palette order.
    colors: Vec<ColorInfo>,
    /// The board's custom field definitions, in board order.
    custom_fields: Vec<FieldInfo>,
    /// The board's limit groups.
    limit_groups: Vec<LimitGroupInfo>,
    /// Every task of the board, grouped by column in board order, which the stream fills in.
    tasks: Vec<TaskInfo>,
}

/// The whole of `board.json` as an import reads it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BoardDocument {
    /// Always [`FORMAT`].
    format: String,
    /// The version of pomb that wrote the archive.
    pomb_version: String,
    /// When the archive was written, as RFC 3339.
    exported_at: String,
    /// The board and its settings.
    board: BoardInfo,
    /// The board's columns.
    columns: Vec<ColumnInfo>,
    /// The board's swimlanes.
    swimlanes: Vec<LaneInfo>,
    /// The board's task colors.
    colors: Vec<ColorInfo>,
    /// The board's custom field definitions.
    custom_fields: Vec<FieldInfo>,
    /// The board's limit groups. An archive with no key has none.
    #[serde(default)]
    limit_groups: Vec<LimitGroupInfo>,
    /// Every task of the board.
    tasks: Vec<TaskInfo>,
}

/// A limit group as `board.json` describes it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LimitGroupInfo {
    /// The group's id.
    id: String,
    /// The ids of the columns the group covers.
    column_ids: Vec<String>,
    /// The most cards the columns of the group hold together.
    limit: i64,
}

/// A board as `board.json` describes it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BoardInfo {
    /// The board's id.
    id: String,
    /// The board's name.
    name: String,
    /// The board's place among its owner's boards.
    position: i64,
    /// The handle of the account that owns the board.
    owner: Option<String>,
    /// The board's settings bag, without any secret.
    settings: Map<String, Value>,
}

/// A column as `board.json` describes it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is one column state the archive keeps"
)]
struct ColumnInfo {
    /// The column's id.
    id: String,
    /// The column's name.
    name: String,
    /// The column's place on the board.
    position: i64,
    /// The most tasks the column holds before the board flags it, or null for no limit.
    wip_limit: Option<i64>,
    /// Whether a task moved into the column counts as done.
    is_done: bool,
    /// The column's description.
    description: String,
    /// Whether the column hides its tasks.
    collapsed: bool,
    /// The names the column had before each rename, oldest first.
    former_names: Vec<String>,
    /// The step of the pull model the column stands in for, or null for none. An archive with no
    /// key gets the stage its name maps to on import.
    #[serde(default, deserialize_with = "present")]
    stage: Option<Option<ColumnStage>>,
    /// Whether a card in the column counts as met for the cards it blocks, as one in a Done column
    /// does. An archive with no key reads as false.
    #[serde(default)]
    clears_blockers: bool,
    /// Whether the column is the board's landed, trunk gate pending column. An archive with no key
    /// reads as false.
    #[serde(default)]
    gate_pending: bool,
    /// The column's settings bag.
    settings: Map<String, Value>,
}

/// A swimlane as `board.json` describes it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LaneInfo {
    /// The swimlane's id.
    id: String,
    /// The swimlane's name.
    name: String,
    /// The swimlane's place on the board.
    position: i64,
    /// The swimlane's description.
    description: String,
    /// The most tasks each column holds in this lane.
    limits: Vec<LaneLimit>,
    /// Whether the lane is folded.
    collapsed: bool,
    /// Whether the lane is archived.
    #[serde(default)]
    archived: bool,
    /// The lane's height in pixels, or null for the default.
    height: Option<i64>,
}

/// A task color as `board.json` describes it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ColorInfo {
    /// The color's id.
    id: String,
    /// The standard color the slot holds, such as `yellow`.
    value: String,
    /// The label the board gives the color.
    label: String,
    /// The legend tooltip text.
    description: String,
    /// The hex of the card background.
    background_hex: String,
    /// The hex of the card border.
    border_hex: String,
    /// The hex of the light variant.
    light_hex: String,
    /// Whether the task color picker offers the color.
    enabled: bool,
    /// Whether new tasks get the color.
    is_default: bool,
    /// The color's place in the palette.
    sort_order: i64,
}

/// A custom field definition as `board.json` describes it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FieldInfo {
    /// The field's id.
    id: String,
    /// The key that names the field's value on each task.
    key: String,
    /// The label people see.
    label: String,
    /// The kind of value the field holds.
    kind: FieldKind,
    /// The choices of a `select` or `multiselect` field.
    options: Vec<String>,
    /// The typed columns of a `table` field.
    columns: Vec<FieldColumn>,
    /// The value a new task gets, or null.
    default_value: Option<Value>,
    /// Whether the field must be filled in.
    required: bool,
    /// Whether people or only programs edit the field.
    owner: FieldOwner,
    /// The field's place among the board's fields.
    position: i64,
    /// When the field was created, as RFC 3339.
    created_at: String,
}

/// A task as `board.json` describes it, with its time entries.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag mirrors one flag of the stored task row"
)]
struct TaskInfo {
    /// The task's id.
    id: String,
    /// The task's name.
    name: String,
    /// The task's description, in Markdown.
    description: String,
    /// The id of the column the task sits in.
    column_id: String,
    /// The id of the swimlane the task sits in, or null.
    swimlane_id: Option<String>,
    /// The id of the task's color, or null.
    color_id: Option<String>,
    /// The task's place in its cell.
    position: f64,
    /// The task's legacy size in pomodori.
    size_pomodori: i64,
    /// When the task was created, as RFC 3339.
    created_at: String,
    /// When the task was last written, as RFC 3339, or null for an old row.
    updated_at: Option<String>,
    /// When the task reached a done column, as RFC 3339, or null.
    completed_at: Option<String>,
    /// When the task entered its column, as RFC 3339, or null for an old row.
    column_entered_at: Option<String>,
    /// The date that overrides the task's group in a date-grouped column, or null.
    grouping_date: Option<String>,
    /// The first day of the task's timeline as `YYYY-MM-DD`, or null.
    timeline_start: Option<String>,
    /// The last day of the task's timeline as `YYYY-MM-DD`, or null.
    timeline_end: Option<String>,
    /// The task's labels.
    labels: Vec<String>,
    /// The handles of the accounts an older export assigned the task to, which an import maps to
    /// the owner. An export no longer writes them.
    #[serde(default, skip_serializing)]
    assignees: Vec<String>,
    /// The responsible actor of an older export, which an import maps to the owner. An export no
    /// longer writes it.
    #[serde(default, skip_serializing)]
    responsible: Option<ResponsibleInfo>,
    /// The task's owner, or null when it has none. A missing key differs from null.
    #[serde(default, deserialize_with = "present")]
    owner: Option<Option<OwnerInfo>>,
    /// Whether the owner watches the task.
    watching: bool,
    /// The due date, as RFC 3339, or null.
    due_at: Option<String>,
    /// How the due date repeats, or null. An older archive holds text such as `every week`.
    #[serde(default, deserialize_with = "repeat_or_legacy")]
    due_repeat: Option<RepeatSchedule>,
    /// The due instant of the latest repeat copy made from the task, as RFC 3339, or null.
    #[serde(default)]
    repeat_last_at: Option<String>,
    /// Whether the due date was marked done.
    due_done: bool,
    /// The id of the column the task should reach by its due date, or null.
    due_target_column_id: Option<String>,
    /// Whether the task is a plain task or an epic.
    #[serde(default)]
    kind: TaskKind,
    /// Whether someone closed the epic.
    #[serde(default)]
    closed: bool,
    /// Whether forwarded mail made the task.
    #[serde(default)]
    by_mail: bool,
    /// The time estimate in hours, or null.
    estimate_hours: Option<f64>,
    /// The points estimate, or null.
    #[serde(default)]
    points: Option<f64>,
    /// The task's number such as "PS-1", or null.
    #[serde(default)]
    number: Option<String>,
    /// How many pomodori the task completed.
    pomodori_completed: u32,
    /// How many pomodori were stopped early.
    interruptions: u32,
    /// The task's checklist.
    subtasks: Vec<SubtaskInfo>,
    /// The task's comments, oldest first.
    comments: Vec<CommentInfo>,
    /// The task's attachments, with the archive path of each file.
    attachments: Vec<AttachmentInfo>,
    /// The id of the image attachment shown as the task's cover, or null.
    #[serde(default)]
    cover_id: Option<String>,
    /// The links the task holds.
    links: Vec<LinkInfo>,
    /// The task's history, oldest first.
    history: Vec<EventInfo>,
    /// The latest claim of an older export, which an import maps to the owner. An export no
    /// longer writes it.
    #[serde(default, skip_serializing)]
    claim: Option<TaskClaim>,
    /// Owner fence, which each new owner grab advances, and 0 until the first grab.
    claim_fence: u64,
    /// The caller-owned metadata object, or null.
    metadata: Option<Map<String, Value>>,
    /// The values of the custom fields, by field key.
    field_values: Map<String, Value>,
    /// The time logged on the task, oldest first.
    time_entries: Vec<TimeInfo>,
}

/// The actor a task is the responsibility of, as `board.json` describes it.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ResponsibleInfo {
    /// A member, by the handle of the account.
    Member {
        /// The member's handle.
        handle: String,
    },
    /// An agent session, by its name.
    Session {
        /// The session's name.
        name: String,
    },
}

/// Reads a key that is present, null or not, as `Some` and leaves a missing key `None`.
fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// The holder of a task and its lease, as `board.json` describes them.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerInfo {
    /// Who holds the task.
    holder: OwnerHolderInfo,
    /// The RFC 3339 time the lease ends, or null when it never ends.
    #[serde(default)]
    lease_expires_at: Option<String>,
    /// The role the holder plays, or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role: Option<String>,
    /// The RFC 3339 time the holder last changed, or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    since: Option<String>,
}

/// Who holds a task, as `board.json` describes it.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum OwnerHolderInfo {
    /// A member, by the handle of the account.
    Human {
        /// The member's handle.
        handle: String,
    },
    /// An agent, by the name it sent. Its token belongs to the exporting instance and is left out.
    Agent {
        /// The agent's name.
        name: String,
    },
}

/// A checklist item as `board.json` describes it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SubtaskInfo {
    /// The item's id.
    id: String,
    /// The item's text.
    name: String,
    /// Whether the item is ticked.
    done: bool,
    /// The item's due date, as RFC 3339, or null.
    due_at: Option<String>,
    /// Whether the server wrote the item, which only an import by the admin's browser session
    /// keeps.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    ai: bool,
}

/// The token that issued the child token behind a write, as `board.json` describes it. An older
/// binary refuses an archive that holds one, because it knows no such key.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ParentInfo {
    /// The parent token's id when the child token was issued.
    id: String,
    /// The parent token's name when the child token was issued.
    name: String,
}

impl From<ParentToken> for ParentInfo {
    fn from(parent: ParentToken) -> Self {
        Self {
            id: parent.id,
            name: parent.name,
        }
    }
}

impl From<ParentInfo> for ParentToken {
    fn from(parent: ParentInfo) -> Self {
        Self {
            id: parent.id,
            name: parent.name,
        }
    }
}

/// A comment as `board.json` describes it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommentInfo {
    /// The comment's id.
    id: String,
    /// Who wrote the comment.
    author: String,
    /// The comment's text, in Markdown.
    body: String,
    /// When the comment was written, as RFC 3339.
    created_at: String,
    /// How the author signed in.
    actor_kind: ActorKind,
    /// The name of the API token that wrote the comment, or null.
    token_name: Option<String>,
    /// The token that issued the child token that wrote the comment, or absent for a root token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent_token: Option<ParentInfo>,
    /// The id of the agent role the comment was written as, or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role_id: Option<String>,
    /// The name of that role when the token was issued, or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role_name: Option<String>,
    /// The `agent-N` label of the token's issue, or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    /// The comment's tag, such as `agent`, or null.
    kind: Option<String>,
    /// When the body was last edited, as RFC 3339, or null.
    edited_at: Option<String>,
    /// The AI review the comment proposes, or absent. Only an import by the admin's browser
    /// session keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proposal: Option<ReviewProposal>,
}

/// An attachment as `board.json` describes it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AttachmentInfo {
    /// The attachment's id.
    id: String,
    /// The file's name.
    name: String,
    /// The file's MIME type.
    mime: String,
    /// The file's size in bytes, as stored with the task.
    size: u64,
    /// Who uploaded the file.
    uploaded_by: String,
    /// The name of the API token that uploaded the file, or null.
    #[serde(default)]
    token_name: Option<String>,
    /// The token that issued the child token that uploaded the file, or absent for a root token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent_token: Option<ParentInfo>,
    /// The id of the agent role the file was uploaded as, or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role_id: Option<String>,
    /// The name of that role when the token was issued, or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role_name: Option<String>,
    /// The `agent-N` label of the token's issue, or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    /// When the file was uploaded, as RFC 3339.
    created_at: String,
    /// The address of a link attachment, or null for a file.
    #[serde(default)]
    url: Option<String>,
    /// When the current content of a text document was saved, as RFC 3339, or null.
    #[serde(default)]
    edited_at: Option<String>,
    /// The earlier contents of a text document, oldest first.
    #[serde(default)]
    versions: Vec<VersionInfo>,
    /// The path of the file inside the archive, or null when the file's bytes are gone.
    file: Option<String>,
}

/// An earlier content of a text document as `board.json` describes it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct VersionInfo {
    /// The version's id.
    id: String,
    /// The version's size in bytes.
    size: u64,
    /// When this content was saved, as RFC 3339.
    saved_at: String,
    /// The path of the version's file inside the archive.
    file: String,
}

/// A link between tasks as `board.json` describes it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkInfo {
    /// The link's id.
    id: String,
    /// How the tasks relate.
    kind: LinkKind,
    /// The id of the other task when it is on this board, or null.
    target_task_id: Option<String>,
    /// The name of the other task, or null when it is gone.
    target_task_name: Option<String>,
    /// The name of the board the other task is on, set only when it is not this one.
    target_board_name: Option<String>,
    /// When the link was made, as RFC 3339.
    created_at: String,
}

/// A history event as `board.json` describes it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EventInfo {
    /// The event's id.
    id: String,
    /// The machine-readable kind, such as `moved`.
    kind: HistoryKind,
    /// The one-line description.
    detail: String,
    /// Who caused the event.
    actor: String,
    /// When the event happened, as RFC 3339.
    created_at: String,
    /// The id of the column a `created` or `moved` event put the task in, or null.
    column_id: Option<String>,
    /// The name of the API token behind the event, or null.
    token_name: Option<String>,
    /// The token that issued the child token behind the event, or absent for a root token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent_token: Option<ParentInfo>,
    /// The id of the agent role behind the event, or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role_id: Option<String>,
    /// The name of that role when the token was issued, or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role_name: Option<String>,
    /// The `agent-N` label of the token's issue, or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    /// The value the event replaced, or null.
    from: Option<String>,
    /// The value the event set, or null.
    to: Option<String>,
    /// The whole description a description update replaced, or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_description: Option<String>,
}

/// A time entry as `board.json` describes it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TimeInfo {
    /// The entry's id.
    id: String,
    /// When the session started, as RFC 3339.
    started_at: String,
    /// The entry's length in whole minutes.
    minutes: i64,
    /// The entry's length in seconds, 0 for an old row.
    seconds: i64,
    /// The kind of session, such as `pomodoro` or `manual`.
    kind: String,
    /// The entry's note.
    note: String,
    /// Whether the session was stopped early.
    interrupted: bool,
    /// Why the session was stopped early, or null.
    interrupt_reason: Option<String>,
    /// The entry's labels.
    labels: Vec<String>,
    /// The handle of the account that logged the entry, or of the board owner for an older entry.
    created_by: String,
    /// The role the entry was logged in, or null.
    role: Option<String>,
    /// The name of the API token that logged the entry, or null.
    token_name: Option<String>,
    /// The token that issued the child token that logged the entry, or absent for a root token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent_token: Option<ParentInfo>,
    /// The id of the agent role the entry was logged as, or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role_id: Option<String>,
    /// The name of that role when the token was issued, or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role_name: Option<String>,
    /// What the session cost in millionths of a US dollar, or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cost_micros: Option<u64>,
    /// The input tokens the session used, or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    input_tokens: Option<u64>,
    /// The output tokens the session produced, or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output_tokens: Option<u64>,
    /// The name of the break activity the session was attributed to, or null.
    break_activity: Option<String>,
}

/// The ids and names `board.json` resolves its references against.
#[derive(Debug)]
struct Lookup {
    /// The ids of the tasks on the board.
    tasks: HashSet<String>,
    /// The ids of the board's columns.
    columns: HashSet<String>,
    /// The ids of the board's swimlanes.
    lanes: HashSet<String>,
    /// The ids of the board's colors.
    colors: HashSet<String>,
    /// The name of each break activity of the owner, by id.
    activities: HashMap<String, String>,
    /// The handle of each account read so far, by id, absent for one that no longer exists.
    handles: HashMap<String, Option<String>>,
    /// The handle of the board owner, whose account holds every entry on the board.
    owner: Option<String>,
    /// Whether each attachment had a file the first time it was looked up, so every pass over the
    /// tasks lists the same files.
    present: HashMap<String, bool>,
}

impl Lookup {
    /// Returns the handle of account `id`, or [`None`] when it no longer exists.
    fn handle(&mut self, snapshot: &BoardSnapshot, id: &str) -> DbResult<Option<String>> {
        if let Some(known) = self.handles.get(id) {
            return Ok(known.clone());
        }
        let handle = snapshot.user(id)?.map(|user| user.username);
        self.handles.insert(id.to_string(), handle.clone());
        Ok(handle)
    }

    /// Returns whether a file holds attachment `id`, as the first lookup found it.
    fn has_file(&mut self, snapshot: &BoardSnapshot, id: &str) -> DbResult<bool> {
        if let Some(known) = self.present.get(id) {
            return Ok(*known);
        }
        let present = snapshot.has_attachment(id)?;
        self.present.insert(id.to_string(), present);
        Ok(present)
    }

    /// Returns `id` when it names a column of the board.
    fn column(&self, id: Option<String>) -> Option<String> {
        id.filter(|id| self.columns.contains(id))
    }

    /// Returns `id` when it names a swimlane of the board.
    fn lane(&self, id: Option<String>) -> Option<String> {
        id.filter(|id| self.lanes.contains(id))
    }

    /// Returns `id` when it names a color of the board.
    fn color(&self, id: Option<String>) -> Option<String> {
        id.filter(|id| self.colors.contains(id))
    }
}

/// Returns a settings bag without the keys that hold a secret.
#[must_use]
fn readable_settings(config_json: &str) -> Map<String, Value> {
    let mut settings: Map<String, Value> = serde_json::from_str(config_json).unwrap_or_default();
    settings.retain(|key, _| !key.ends_with("_token") && !key.contains("secret"));
    settings
}

/// Returns the document's description of `board`, owned by the account with handle `owner`.
fn board_info(board: &BoardRow, owner: Option<String>) -> BoardInfo {
    BoardInfo {
        id: board.id.clone(),
        name: board.name.clone(),
        position: board.position,
        owner,
        settings: readable_settings(&board.config_json),
    }
}

/// Returns the document's description of `column`.
fn column_info(column: ColumnRow) -> ColumnInfo {
    ColumnInfo {
        settings: readable_settings(&column.config_json),
        id: column.id,
        name: column.name,
        position: column.position,
        wip_limit: column.wip_limit,
        is_done: column.is_done,
        description: column.description,
        collapsed: column.collapsed,
        former_names: column.former_names,
        stage: Some(column.stage),
        clears_blockers: column.clears_blockers,
        gate_pending: column.gate_pending,
    }
}

/// Returns the document's description of `group`.
#[must_use]
fn limit_group_info(group: &LimitGroup) -> LimitGroupInfo {
    LimitGroupInfo {
        id: group.id.clone(),
        column_ids: group.column_ids.clone(),
        limit: group.limit,
    }
}

/// Returns the document's description of `lane`.
fn lane_info(lane: SwimlaneRow) -> LaneInfo {
    LaneInfo {
        id: lane.id,
        name: lane.name,
        position: lane.position,
        description: lane.description,
        limits: lane.limits,
        collapsed: lane.collapsed,
        archived: lane.archived,
        height: lane.height,
    }
}

/// Returns the document's description of `color`.
fn color_info(color: ColorRow) -> ColorInfo {
    ColorInfo {
        id: color.id,
        value: color.value,
        label: color.label,
        description: color.description,
        background_hex: color.background_hex,
        border_hex: color.border_hex,
        light_hex: color.light_hex,
        enabled: color.enabled,
        is_default: color.is_default,
        sort_order: color.sort_order,
    }
}

/// Returns the document's description of `field`.
fn field_info(field: FieldDefRow) -> FieldInfo {
    FieldInfo {
        id: field.id,
        key: field.key,
        label: field.label,
        kind: field.kind,
        options: field.options,
        columns: field.columns,
        default_value: field.default,
        required: field.required,
        owner: field.owner,
        position: field.position,
        created_at: field.created_at,
    }
}

/// Returns the document's description of `entry`.
fn time_info(lookup: &Lookup, entry: TimeEntryRow) -> TimeInfo {
    let activity = entry
        .activity_id
        .as_ref()
        .and_then(|id| lookup.activities.get(id).cloned());
    time_entry_info(entry, activity, lookup.owner.as_deref().unwrap_or_default())
}

/// Returns the document's description of `entry`, which names break activity `activity` and
/// counts an entry with no author as `owner`'s.
#[must_use]
fn time_entry_info(entry: TimeEntryRow, activity: Option<String>, owner: &str) -> TimeInfo {
    TimeInfo {
        break_activity: activity,
        id: entry.id,
        started_at: entry.started_at,
        minutes: entry.minutes,
        seconds: entry.seconds,
        kind: entry.kind,
        note: entry.note,
        interrupted: entry.interrupted,
        interrupt_reason: entry.interrupt_reason,
        labels: entry.labels,
        created_by: if entry.created_by.is_empty() {
            owner.to_string()
        } else {
            entry.created_by
        },
        role: entry.role,
        token_name: entry.token_name,
        parent_token: entry.parent_token.map(ParentInfo::from),
        role_id: entry.role_id,
        role_name: entry.role_name,
        cost_micros: entry.cost_micros,
        input_tokens: entry.input_tokens,
        output_tokens: entry.output_tokens,
    }
}

/// Returns the document's description of `link`.
fn link_info(snapshot: &BoardSnapshot, lookup: &Lookup, link: TaskLink) -> DbResult<LinkInfo> {
    let inside = lookup.tasks.contains(&link.target_id);
    let target = snapshot.link_target(&link.target_id)?;
    Ok(LinkInfo {
        id: link.id,
        kind: link.kind,
        target_task_id: inside.then_some(link.target_id),
        target_task_name: target.as_ref().map(|target| target.task_name.clone()),
        target_board_name: target.filter(|_| !inside).map(|target| target.board_name),
        created_at: link.created_at,
    })
}

/// Returns the path inside an archive of the file of attachment `id` named `name`.
#[must_use]
fn attachment_path(id: &str, name: &str) -> String {
    format!(
        "attachments/{id}/{}",
        safe_component(name, "file", ATTACHMENT_NAME_BYTES)
    )
}

/// Returns the path inside an archive of the file of version `version_id` of attachment `id`.
#[must_use]
fn version_path(id: &str, version_id: &str) -> String {
    format!("versions/{id}/{version_id}")
}

/// Returns the document's description of `row`, with its time entries.
fn task_info(snapshot: &BoardSnapshot, lookup: &mut Lookup, row: TaskRow) -> DbResult<TaskInfo> {
    let owner = match &row.owner {
        Some(owner) => {
            let holder = match &owner.holder {
                OwnerHolder::Human { id } => lookup
                    .handle(snapshot, id)?
                    .map(|handle| OwnerHolderInfo::Human { handle }),
                OwnerHolder::Agent { name, .. } => {
                    Some(OwnerHolderInfo::Agent { name: name.clone() })
                }
            };
            holder.map(|holder| OwnerInfo {
                holder,
                lease_expires_at: owner.lease_expires_at.clone(),
                role: owner.role.clone(),
                since: owner.since.clone(),
            })
        }
        None => None,
    };
    let owner = Some(owner);
    let mut attachments = Vec::with_capacity(row.attachments.len());
    for attachment in row.attachments {
        let file = lookup
            .has_file(snapshot, &attachment.id)?
            .then(|| attachment_path(&attachment.id, &attachment.name));
        let mut versions = Vec::with_capacity(attachment.versions.len());
        if file.is_some() {
            for version in attachment.versions {
                if lookup.has_file(snapshot, &version.id)? {
                    versions.push(VersionInfo {
                        file: version_path(&attachment.id, &version.id),
                        id: version.id,
                        size: version.size,
                        saved_at: version.saved_at,
                    });
                }
            }
        }
        attachments.push(AttachmentInfo {
            id: attachment.id,
            name: attachment.name,
            mime: attachment.mime,
            size: attachment.size,
            uploaded_by: attachment.uploaded_by,
            token_name: attachment.token_name,
            parent_token: attachment.parent_token.map(ParentInfo::from),
            role_id: attachment.stamp.role_id,
            role_name: attachment.stamp.role_name,
            label: attachment.stamp.label,
            created_at: attachment.created_at,
            url: attachment.url,
            edited_at: attachment.edited_at,
            versions,
            file,
        });
    }
    let mut links = Vec::with_capacity(row.links.len());
    for link in row.links {
        if snapshot.shows_link(&link.target_id)? {
            links.push(link_info(snapshot, lookup, link)?);
        }
    }
    let time_entries: Vec<TimeInfo> = snapshot
        .time_entries(&row.id)?
        .into_iter()
        .map(|entry| time_info(lookup, entry))
        .collect();
    let subtasks: Vec<SubtaskInfo> = row
        .subtasks
        .into_iter()
        .map(|subtask| SubtaskInfo {
            id: subtask.id,
            name: subtask.name,
            done: subtask.done,
            due_at: subtask.due_at,
            ai: subtask.ai,
        })
        .collect();
    let comments: Vec<CommentInfo> = row
        .comments
        .into_iter()
        .map(|comment| CommentInfo {
            id: comment.id,
            author: comment.author,
            body: comment.body,
            created_at: comment.created_at,
            actor_kind: comment.actor_kind,
            token_name: comment.token_name,
            parent_token: comment.parent_token.map(ParentInfo::from),
            role_id: comment.stamp.role_id,
            role_name: comment.stamp.role_name,
            label: comment.stamp.label,
            kind: comment.kind,
            edited_at: comment.edited_at,
            proposal: comment.proposal,
        })
        .collect();
    let mut history = Vec::new();
    for event in snapshot.visible_history(row.history)? {
        history.push(EventInfo {
            id: event.id,
            kind: event.kind,
            detail: event.detail,
            actor: event.actor,
            created_at: event.created_at,
            column_id: lookup.column(event.column_id),
            token_name: event.token_name,
            parent_token: event.parent_token.map(ParentInfo::from),
            role_id: event.stamp.role_id,
            role_name: event.stamp.role_name,
            label: event.stamp.label,
            from: event.from,
            to: event.to,
            previous_description: event.previous_description,
        });
    }
    Ok(TaskInfo {
        id: row.id,
        name: row.name,
        description: row.description,
        column_id: row.column_id,
        swimlane_id: lookup.lane(row.swimlane_id),
        color_id: lookup.color(row.color_id),
        position: row.position,
        size_pomodori: row.size,
        created_at: row.created_at,
        updated_at: row.updated_at,
        completed_at: row.completed_at,
        column_entered_at: row.column_entered_at,
        grouping_date: row.grouping_date,
        timeline_start: row.timeline_start,
        timeline_end: row.timeline_end,
        labels: row.labels,
        assignees: Vec::new(),
        responsible: None,
        owner,
        watching: row.watched,
        due_at: row.due_at,
        due_repeat: row.due_repeat.map(|repeat| RepeatSchedule {
            start_column_id: lookup.column(repeat.start_column_id.clone()),
            ..repeat
        }),
        repeat_last_at: row.repeat_last_at,
        due_done: row.due_done,
        kind: row.kind,
        closed: row.closed,
        by_mail: row.by_mail,
        due_target_column_id: lookup.column(row.due_target_column_id),
        estimate_hours: row.estimate_hours,
        points: row.points,
        number: row.number,
        pomodori_completed: row.pomodori_completed,
        interruptions: row.interruptions,
        subtasks,
        comments,
        attachments,
        cover_id: row.cover_id,
        links,
        history,
        claim: None,
        claim_fence: row.claim_fence,
        metadata: row.metadata,
        field_values: row.fields,
        time_entries,
    })
}

/// Reads task `id` and describes it, or returns [`None`] when it is gone.
fn read_task(
    snapshot: &BoardSnapshot,
    lookup: &mut Lookup,
    id: &str,
) -> DbResult<Option<TaskInfo>> {
    snapshot
        .task(id)?
        .map(|row| task_info(snapshot, lookup, row))
        .transpose()
}

/// An attachment file to write after `board.json`.
#[derive(Debug)]
struct AttachmentFile {
    /// The attachment's id, which names its bytes in the database.
    id: String,
    /// The path of the file inside the archive.
    path: String,
}

/// What the archive writes next.
#[derive(Debug)]
enum Stage {
    /// The header of `board.json`.
    Start,
    /// The pieces of `board.json`.
    Json,
    /// The header of the next attachment file, or the end of the archive.
    Files,
    /// The bytes of an attachment file not yet written.
    File {
        /// The attachment's id, which names it in an error.
        id: String,
        /// The open file, read from where the last chunk ended.
        file: File,
        /// The file's length when its header was written.
        len: u64,
        /// How many bytes are written.
        written: u64,
    },
    /// Every byte is out, or a step failed.
    Done,
}

/// A board's archive, a gzipped tar of `board.json` and the files of its attachments, produced
/// as chunks one at a time so neither the board nor its files are held whole.
#[derive(Debug)]
pub struct Archive {
    /// The one transaction every read goes through.
    snapshot: BoardSnapshot,
    /// What the document's references resolve against.
    lookup: Lookup,
    /// The pieces of `board.json` still to write.
    array: TaskArray,
    /// The attachment files still to write.
    files: vec::IntoIter<AttachmentFile>,
    /// The size of `board.json`, which the first pass measured.
    json_size: u64,
    /// How many bytes of `board.json` are written.
    json_written: u64,
    /// The modification time of every file, in Unix seconds.
    mtime: u64,
    /// Compresses the tar stream into a buffer that each chunk empties.
    encoder: GzEncoder<Vec<u8>>,
    /// The buffer every chunk of an attachment file is read into.
    buffer: Vec<u8>,
    /// What the archive writes next.
    stage: Stage,
}

impl Archive {
    /// Returns the archive of `snapshot`'s board, written at `now`.
    ///
    /// # Errors
    ///
    /// Returns [`ArchiveError`] when the board cannot be read.
    pub fn new(snapshot: BoardSnapshot, now: DateTime<Utc>) -> Result<Self, ArchiveError> {
        let columns = snapshot.columns()?;
        let lanes = snapshot.swimlanes()?;
        let colors = snapshot.colors()?;
        let fields = snapshot.fields()?;
        let ids = snapshot.task_ids()?;
        let mut lookup = Lookup {
            tasks: ids.iter().cloned().collect(),
            columns: columns.iter().map(|column| column.id.clone()).collect(),
            lanes: lanes.iter().map(|lane| lane.id.clone()).collect(),
            colors: colors.iter().map(|color| color.id.clone()).collect(),
            activities: snapshot
                .break_activities()?
                .into_iter()
                .map(|activity| (activity.id, activity.name))
                .collect(),
            handles: HashMap::new(),
            owner: None,
            present: HashMap::new(),
        };
        let owner = lookup.handle(&snapshot, &snapshot.board().owner_id)?;
        lookup.owner.clone_from(&owner);
        let exported_at = now.to_rfc3339_opts(SecondsFormat::Secs, true);
        let document = Document {
            format: FORMAT,
            pomb_version: env!("CARGO_PKG_VERSION"),
            exported_at: &exported_at,
            board: board_info(snapshot.board(), owner),
            columns: columns.into_iter().map(column_info).collect(),
            swimlanes: lanes.into_iter().map(lane_info).collect(),
            colors: colors.into_iter().map(color_info).collect(),
            custom_fields: fields.into_iter().map(field_info).collect(),
            limit_groups: snapshot
                .board()
                .limit_groups
                .iter()
                .map(limit_group_info)
                .collect(),
            tasks: Vec::new(),
        };
        let mut files = Vec::new();
        let mut json_size = 0u64;
        let mut sizing = TaskArray::new(&document, ids.clone())?;
        while let Some(piece) = sizing.next_piece(|id| {
            let task = read_task(&snapshot, &mut lookup, id)?;
            for attachment in task.iter().flat_map(|task| &task.attachments) {
                if let Some(path) = &attachment.file {
                    files.push(AttachmentFile {
                        id: attachment.id.clone(),
                        path: path.clone(),
                    });
                }
                for version in &attachment.versions {
                    files.push(AttachmentFile {
                        id: version.id.clone(),
                        path: version.file.clone(),
                    });
                }
            }
            Ok(task)
        })? {
            json_size += piece.len() as u64;
        }
        Ok(Self {
            array: TaskArray::new(&document, ids)?,
            files: files.into_iter(),
            json_size,
            json_written: 0,
            mtime: u64::try_from(now.timestamp()).unwrap_or(0),
            encoder: GzEncoder::new(Vec::new(), Compression::fast()),
            buffer: vec![0; CHUNK_BYTES],
            stage: Stage::Start,
            snapshot,
            lookup,
        })
    }

    /// Returns the next chunk of the gzipped archive, or [`None`] once the last is out.
    ///
    /// # Errors
    ///
    /// Returns [`ArchiveError`] when the board or an attachment cannot be read. The archive is
    /// over after that.
    pub fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, ArchiveError> {
        loop {
            if matches!(self.stage, Stage::Done) {
                return Ok(None);
            }
            self.step()?;
            let chunk = std::mem::take(self.encoder.get_mut());
            if !chunk.is_empty() {
                return Ok(Some(chunk));
            }
        }
    }

    /// Writes the next piece of the tar stream into the encoder.
    fn step(&mut self) -> Result<(), ArchiveError> {
        match std::mem::replace(&mut self.stage, Stage::Done) {
            Stage::Start => {
                let header = tar::entry_header(BOARD_JSON, self.json_size, self.mtime)?;
                self.encoder.write_all(&header)?;
                self.stage = Stage::Json;
            }
            Stage::Json => {
                let Self {
                    snapshot,
                    lookup,
                    array,
                    ..
                } = &mut *self;
                let piece = array.next_piece(|id| read_task(snapshot, lookup, id))?;
                match piece {
                    Some(piece) => {
                        self.json_written += piece.len() as u64;
                        self.encoder.write_all(&piece)?;
                        self.stage = Stage::Json;
                    }
                    None => {
                        if self.json_written != self.json_size {
                            return Err(ArchiveError::new("board.json changed size while written"));
                        }
                        self.pad(self.json_size)?;
                        self.stage = Stage::Files;
                    }
                }
            }
            Stage::Files => match self.files.next() {
                Some(file) => {
                    let (handle, len) = self.snapshot.open_attachment(&file.id)?.ok_or_else(|| {
                        ArchiveError::new(format!(
                            "attachment {} was removed while the archive was written; export the board again",
                            file.id
                        ))
                    })?;
                    let header = tar::entry_header(&file.path, len, self.mtime)?;
                    self.encoder.write_all(&header)?;
                    self.stage = Stage::File {
                        id: file.id,
                        file: handle,
                        len,
                        written: 0,
                    };
                }
                None => {
                    self.encoder.write_all(&tar::ZEROS)?;
                    self.encoder.try_finish()?;
                }
            },
            Stage::File {
                id,
                mut file,
                len,
                written,
            } => {
                let read = file.read(&mut self.buffer)?;
                let total = written + read as u64;
                if total > len || (read == 0 && written != len) {
                    return Err(ArchiveError::new(format!(
                        "attachment {id} changed size while the archive was written; export the board again"
                    )));
                }
                if read == 0 {
                    self.pad(len)?;
                    self.stage = Stage::Files;
                } else {
                    self.encoder.write_all(&self.buffer[..read])?;
                    self.stage = Stage::File {
                        id,
                        file,
                        len,
                        written: total,
                    };
                }
            }
            Stage::Done => {}
        }
        Ok(())
    }

    /// Writes the zero bytes that pad `size` bytes of file data to a whole block.
    fn pad(&mut self, size: u64) -> io::Result<()> {
        self.encoder.write_all(&tar::ZEROS[..tar::padding(size)])
    }
}

/// Returns `name` as one path component: path separators, control characters and the characters
/// Windows refuses become `_`, dots and spaces leave its ends, and it is cut to `max_bytes` on a
/// character boundary. A name that leaves nothing becomes `fallback`.
#[must_use]
fn safe_component(name: &str, fallback: &str, max_bytes: usize) -> String {
    let mapped: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let ends = |c: char| c == '.' || c.is_whitespace();
    let trimmed = mapped.trim_matches(ends);
    let cut = cut_to_bytes(trimmed, max_bytes).trim_end_matches(ends);
    if cut.is_empty() {
        fallback.to_string()
    } else {
        cut.to_string()
    }
}

/// Returns the file name a browser saves the archive of the board named `board_name` as.
#[must_use]
pub fn download_name(board_name: &str) -> String {
    format!("{}.tar.gz", safe_component(board_name, "board", NAME_BYTES))
}

/// Returns the file name a browser saves the `account.json` of the account `handle` as.
#[must_use]
pub fn account_download_name(handle: &str) -> String {
    format!(
        "pomb-account-{}.json",
        safe_component(handle, "account", NAME_BYTES)
    )
}

/// Returns the file name of `board`'s archive inside its owner's directory.
#[must_use]
fn board_file(board: &BoardRow) -> String {
    format!(
        "{}-{}.tar.gz",
        safe_component(&board.name, "board", NAME_BYTES),
        safe_component(&board.id, "board", NAME_BYTES)
    )
}

/// What [`archive_database`] wrote. The bytes count the board `.tar.gz` files only, not the
/// `account.json` files.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct ArchiveTotals {
    /// How many board archives were written.
    pub boards: usize,
    /// The size of those board archives together.
    pub bytes: u64,
}

/// Writes every board of every account in `db` to `out`, as
/// `<account handle>/<board name>-<board id>.tar.gz`, beside an `account.json` per account that
/// has boards or not, and returns how many board archives it wrote and their size.
///
/// # Errors
///
/// Returns [`ArchiveError`] when an account or a board cannot be read or a file cannot be
/// written. A file is written beside its final name and renamed, so a failure leaves no
/// half-written file behind under a final name.
pub fn archive_database(
    db: &OfflineDb,
    out: &Path,
    now: DateTime<Utc>,
) -> Result<ArchiveTotals, ArchiveError> {
    let mut totals = ArchiveTotals::default();
    let mut used = HashSet::new();
    for user in db.accounts()? {
        let account = user.account_id();
        let boards = db.boards(&account)?;
        let mut name = safe_component(&user.username, "account", NAME_BYTES);
        if used.contains(&name) {
            name = format!("{name}-{}", safe_component(&user.id, "account", NAME_BYTES));
        }
        used.insert(name.clone());
        let dir = out.join(&name);
        fs::create_dir_all(&dir)
            .map_err(|error| ArchiveError::new(format!("{}: {error}", dir.display())))?;
        let parts = AccountParts {
            settings: db.account_settings(&account)?,
            templates: db.account_templates(&account)?,
            entries: db.untied_entries(&account)?,
            user,
        };
        let document = AccountDocument::new(parts, now)?;
        write_file(&document.to_bytes()?, &dir.join(ACCOUNT_JSON))?;
        for board in boards {
            let Some(snapshot) = db.snapshot(&account, &board.id)? else {
                continue;
            };
            totals.bytes +=
                write_archive(Archive::new(snapshot, now)?, &dir.join(board_file(&board)))?;
            totals.boards += 1;
        }
    }
    Ok(totals)
}

/// Has `write` fill a `.part` file beside `path`, then renames it to `path`, and removes it when
/// either step fails.
fn write_part(
    path: &Path,
    write: impl FnOnce(&Path) -> Result<(), ArchiveError>,
) -> Result<(), ArchiveError> {
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    write(&part)
        .and_then(|()| fs::rename(&part, path).map_err(ArchiveError::from))
        .map_err(|error| {
            let _ = fs::remove_file(&part);
            ArchiveError::new(format!("{}: {error}", path.display()))
        })
}

/// Writes `bytes` to `path` through a `.part` file beside it.
fn write_file(bytes: &[u8], path: &Path) -> Result<(), ArchiveError> {
    write_part(path, |part| Ok(fs::write(part, bytes)?))
}

/// Writes `archive` to `path` through a `.part` file beside it and returns the bytes written.
fn write_archive(mut archive: Archive, path: &Path) -> Result<u64, ArchiveError> {
    let mut bytes = 0;
    write_part(path, |part| {
        bytes = copy_chunks(&mut archive, part)?;
        Ok(())
    })?;
    Ok(bytes)
}

/// Writes every chunk of `archive` to the file `part` and returns the bytes written.
fn copy_chunks(archive: &mut Archive, part: &Path) -> Result<u64, ArchiveError> {
    let mut file = File::create(part)?;
    let mut bytes = 0;
    while let Some(chunk) = archive.next_chunk()? {
        file.write_all(&chunk)?;
        bytes += chunk.len() as u64;
    }
    file.flush()?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::Read;

    use chrono::TimeZone;
    use flate2::read::GzDecoder;
    use serde_json::json;

    use super::*;
    use crate::db::{
        AccountDb, ColumnKind, ColumnPatch, Db, NewComment, NewTimeEntry, SCHEMA_VERSION,
        SchemaTooNew, SwimlanePatch, in_chain, push_change_event,
    };
    use crate::models::{
        API_TOKEN_ACTOR, AccountId, Actor, EntryKind, EventChange, Owner, RepeatKind, RoleStamp,
        WriterKind,
    };

    fn untar(gzipped: &[u8]) -> BTreeMap<String, Vec<u8>> {
        let mut tar = Vec::new();
        GzDecoder::new(gzipped)
            .read_to_end(&mut tar)
            .expect("valid gzip");
        let mut files = BTreeMap::new();
        let mut at = 0;
        let mut long_path: Option<String> = None;
        while at + tar::BLOCK <= tar.len() {
            let header = &tar[at..at + tar::BLOCK];
            if header.iter().all(|byte| *byte == 0) {
                break;
            }
            let field = |from: usize, to: usize| {
                let text = std::str::from_utf8(&header[from..to]).expect("utf8");
                text.trim_end_matches(['\0', ' ']).to_string()
            };
            let size = usize::from_str_radix(&field(124, 135), 8).expect("octal size");
            let start = at + tar::BLOCK;
            let data = tar[start..start + size].to_vec();
            at = start + size + tar::padding(size as u64);
            if header[156] == b'x' {
                let record = String::from_utf8(data).expect("utf8 record");
                let (_, rest) = record.split_once("path=").expect("path record");
                long_path = Some(rest.trim_end_matches('\n').to_string());
                continue;
            }
            let path = long_path.take().unwrap_or_else(|| field(0, 100));
            files.insert(path, data);
        }
        files
    }

    struct Seeded {
        db: Db,
        account: AccountId,
        board: String,
        task: String,
        attachment: String,
    }

    fn seed(dir: &Path) -> Seeded {
        let path = dir.join("pomb.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let account = db.create_user("chip").expect("user");
        let board = db.create_board(&account, "Work / Plans").expect("board");
        let todo = db.create_column(&board, "Todo", Some(3)).expect("column");
        let done = db
            .create_column_as(&board, "Done", None, ColumnKind::Done)
            .expect("column");
        let lane = db.create_swimlane(&board, "Lane").expect("lane");
        let color = db.list_colors(&board).expect("colors")[1].id.clone();
        let task = db
            .create_task(&todo, Some(&lane), "Write archive", 2, Some(&color))
            .expect("task");
        let other = db
            .create_task(&done, None, "Ship archive", 1, None)
            .expect("task");
        db.add_subtask(&task, "Design").expect("subtask");
        db.create_entry(&task, 25, "first block").expect("entry");
        let field = FieldDefRow {
            id: String::new(),
            board_id: board.clone(),
            key: "stage".to_string(),
            label: "Stage".to_string(),
            kind: FieldKind::Text,
            options: Vec::new(),
            columns: Vec::new(),
            default: None,
            required: false,
            owner: FieldOwner::User,
            position: 0,
            created_at: String::new(),
        };
        db.create_field(field).expect("field");
        let comment = NewComment {
            author: "chip",
            body: "looks good",
            actor_kind: ActorKind::User,
            credential_kind: WriterKind::Agent,
            token_name: None,
            token_id: Some("tok-secret-id"),
            account_id: Some("acct-secret-id"),
            kind: None,
            proposal: None,
        };
        db.add_comment(&task, comment, Actor::SYSTEM, None)
            .expect("comment");
        db.add_task_link(&task, LinkKind::Related, &other, None, Actor::SYSTEM, None)
            .expect("link");
        let attachment = db
            .add_attachment(
                &task,
                "notes.txt",
                "text/plain",
                b"attached bytes",
                Actor {
                    name: API_TOKEN_ACTOR,
                    token_name: Some("worker"),
                    kind: ActorKind::ApiToken,
                    parent_token: None,
                    stamp: None,
                },
            )
            .expect("attachment")
            .expect("task")
            .id;
        db.apply_task_change(&task, Actor::SYSTEM, |row| {
            row.labels.push("urgent".to_string());
            row.fields.insert("stage".to_string(), json!("draft"));
            ((), true)
        })
        .expect("change");
        db.add_board_feed(&board, "Phone", "feed-secret-value")
            .expect("feed token");
        Seeded {
            db,
            account,
            board,
            task,
            attachment,
        }
    }

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 10, 29, 12, 0, 0).unwrap()
    }

    fn archive_bytes(seeded: &Seeded) -> Vec<u8> {
        let snapshot = seeded
            .db
            .account(&seeded.account)
            .board_snapshot(&seeded.board)
            .expect("snapshot")
            .expect("owned board");
        let mut archive = Archive::new(snapshot, now()).expect("archive");
        let mut gzipped = Vec::new();
        while let Some(chunk) = archive.next_chunk().expect("chunk") {
            gzipped.extend_from_slice(&chunk);
        }
        gzipped
    }

    fn archive_of(seeded: &Seeded) -> BTreeMap<String, Vec<u8>> {
        untar(&archive_bytes(seeded))
    }

    fn document(files: &BTreeMap<String, Vec<u8>>) -> Value {
        serde_json::from_slice(&files["board.json"]).expect("board.json parses")
    }

    #[test]
    fn archive_should_hold_board_json_and_every_attachment_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let files = archive_of(&seeded);
        let doc = document(&files);
        assert_eq!(doc["format"], "pomb-board-archive");
        assert_eq!(doc["pomb_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(doc["exported_at"], "2026-10-29T12:00:00Z");
        assert!(doc.get("schema_version").is_none());
        let path = format!("attachments/{}/notes.txt", seeded.attachment);
        assert_eq!(files[&path], b"attached bytes");
        assert_eq!(files.len(), 2);
        let task = doc["tasks"]
            .as_array()
            .expect("tasks")
            .iter()
            .find(|task| task["id"] == seeded.task)
            .expect("task");
        assert_eq!(task["attachments"][0]["file"], path);
        assert_eq!(task["attachments"][0]["token_name"], "worker");
    }

    #[test]
    fn board_json_should_describe_everything_stored_on_the_board() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let doc = document(&archive_of(&seeded));
        assert_eq!(doc["board"]["name"], "Work / Plans");
        assert_eq!(doc["board"]["owner"], "chip");
        assert_eq!(doc["columns"][0]["name"], "Todo");
        assert_eq!(doc["columns"][0]["wip_limit"], 3);
        assert_eq!(doc["columns"][1]["is_done"], true);
        assert_eq!(doc["swimlanes"][0]["name"], "Lane");
        assert!(!doc["colors"].as_array().expect("colors").is_empty());
        assert_eq!(doc["custom_fields"][0]["key"], "stage");
        let tasks = doc["tasks"].as_array().expect("tasks");
        assert_eq!(tasks.len(), 2);
        let task = &tasks[0];
        assert_eq!(task["name"], "Write archive");
        assert!(task.get("assignees").is_none());
        assert_eq!(task["labels"], json!(["urgent"]));
        assert_eq!(task["field_values"], json!({"stage": "draft"}));
        assert_eq!(task["subtasks"][0]["name"], "Design");
        assert_eq!(task["comments"][0]["body"], "looks good");
        assert_eq!(task["time_entries"][0]["note"], "first block");
        assert_eq!(task["time_entries"][0]["minutes"], 25);
        assert_eq!(task["links"][0]["kind"], "related");
        assert!(task["history"].is_array());
    }

    #[test]
    fn board_json_should_write_no_claim_on_a_task() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let doc = document(&archive_of(&seeded));
        let tasks = doc["tasks"].as_array().expect("tasks");
        assert!(!tasks.is_empty());
        for task in tasks {
            assert!(task.get("claim").is_none(), "{task}");
            assert!(task.get("claim_fence").is_some(), "{task}");
        }
    }

    #[test]
    fn board_json_should_write_no_responsible_on_a_task() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let doc = document(&archive_of(&seeded));
        let tasks = doc["tasks"].as_array().expect("tasks");
        assert!(!tasks.is_empty());
        for task in tasks {
            assert!(task.get("responsible").is_none(), "{task}");
        }
    }

    #[test]
    fn repeat_start_column_should_survive_an_export_and_import_round_trip() {
        // A seeded board and the column its task sits in
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let column = seeded
            .db
            .task(&seeded.task)
            .expect("read")
            .expect("task")
            .column_id;

        // The task repeats from its own column
        seeded
            .db
            .apply_task_change(&seeded.task, Actor::SYSTEM, |row| {
                row.due_at = Some("2026-10-30T09:00:00Z".to_string());
                row.due_repeat = Some(RepeatSchedule {
                    start_column_id: Some(column.clone()),
                    ..RepeatSchedule::every(RepeatKind::Weekly, 2)
                });
                ((), true)
            })
            .expect("repeat");
        assert_eq!(
            document(&archive_of(&seeded))["tasks"][0]["due_repeat"]["start_column_id"],
            column.as_str()
        );

        // The importer maps the start column to the copy's column
        let spool_dir = tempfile::tempdir().expect("tempdir");
        let spool = Spool::create(spool_dir.path()).expect("spool");
        let account = AccountId::new("acc");
        let importer = Importer {
            handle: "chip",
            account: &account,
            activities: &[],
            max_attachment_bytes: Db::MAX_ATTACHMENT_BYTES,
            keeps_ai: false,
        };
        let row = read_board(archive_bytes(&seeded).as_slice(), &importer, &spool)
            .expect("import")
            .0
            .tasks
            .remove(0)
            .row;
        let repeat = row.due_repeat.expect("repeat");
        assert_eq!(repeat.interval, 2);
        assert_ne!(repeat.start_column_id.as_deref(), Some(column.as_str()));
        assert_eq!(repeat.start_column_id, Some(row.column_id));
    }

    #[test]
    fn repeat_stamp_should_survive_an_export_and_import_round_trip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        seeded
            .db
            .apply_task_change(&seeded.task, Actor::SYSTEM, |row| {
                row.due_at = Some("2026-10-30T09:00:00Z".to_string());
                row.due_repeat = Some(RepeatSchedule::every(RepeatKind::Daily, 1));
                row.repeat_last_at = Some("2026-11-02T09:00:00Z".to_string());
                ((), true)
            })
            .expect("repeat");
        let spool_dir = tempfile::tempdir().expect("tempdir");
        let spool = Spool::create(spool_dir.path()).expect("spool");
        let account = AccountId::new("acc");
        let importer = Importer {
            handle: "chip",
            account: &account,
            activities: &[],
            max_attachment_bytes: Db::MAX_ATTACHMENT_BYTES,
            keeps_ai: false,
        };
        let row = read_board(archive_bytes(&seeded).as_slice(), &importer, &spool)
            .expect("import")
            .0
            .tasks
            .remove(0)
            .row;
        assert_eq!(row.repeat_last_at.as_deref(), Some("2026-11-02T09:00:00Z"));
    }

    #[test]
    fn export_should_write_an_owner_role_and_since() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        seeded
            .db
            .apply_task_change(&seeded.task, Actor::SYSTEM, |row| {
                row.owner = Some(Owner {
                    holder: OwnerHolder::Agent {
                        token_id: None,
                        name: "builder".to_string(),
                    },
                    lease_expires_at: Some("2026-10-01T11:00:00Z".to_string()),
                    role: Some("reviewer".to_string()),
                    since: Some("2026-10-01T10:00:00Z".to_string()),
                });
                ((), true)
            })
            .expect("agent owner");

        assert_eq!(
            document(&archive_of(&seeded))["tasks"][0]["owner"],
            json!({
                "holder": {"kind": "agent", "name": "builder"},
                "lease_expires_at": "2026-10-01T11:00:00Z",
                "role": "reviewer",
                "since": "2026-10-01T10:00:00Z"
            })
        );
    }

    #[test]
    fn owner_should_export_without_its_token() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        seeded
            .db
            .apply_task_change(&seeded.task, Actor::SYSTEM, |row| {
                row.owner = Some(Owner {
                    holder: OwnerHolder::Agent {
                        token_id: Some("tok".to_string()),
                        name: "builder".to_string(),
                    },
                    lease_expires_at: Some("2026-10-01T11:00:00Z".to_string()),
                    role: None,
                    since: None,
                });
                ((), true)
            })
            .expect("agent owner");

        assert_eq!(
            document(&archive_of(&seeded))["tasks"][0]["owner"],
            json!({
                "holder": {"kind": "agent", "name": "builder"},
                "lease_expires_at": "2026-10-01T11:00:00Z"
            })
        );
    }

    #[test]
    fn timeline_should_survive_an_export_and_import_round_trip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        seeded
            .db
            .apply_task_change(&seeded.task, Actor::SYSTEM, |row| {
                row.timeline_start = Some("2026-10-31".to_string());
                row.timeline_end = Some("2026-11-07".to_string());
                ((), true)
            })
            .expect("timeline");
        let exported = document(&archive_of(&seeded));
        assert_eq!(exported["tasks"][0]["timeline_start"], "2026-10-31");
        assert_eq!(exported["tasks"][0]["timeline_end"], "2026-11-07");

        let spool_dir = tempfile::tempdir().expect("tempdir");
        let spool = Spool::create(spool_dir.path()).expect("spool");
        let account = AccountId::new("acc");
        let importer = Importer {
            handle: "chip",
            account: &account,
            max_attachment_bytes: AccountDb::MAX_ATTACHMENT_BYTES,
            activities: &[],
            keeps_ai: false,
        };
        let row = read_board(archive_bytes(&seeded).as_slice(), &importer, &spool)
            .expect("import")
            .0
            .tasks
            .remove(0)
            .row;
        assert_eq!(row.timeline_start.as_deref(), Some("2026-10-31"));
        assert_eq!(row.timeline_end.as_deref(), Some("2026-11-07"));
    }

    #[test]
    fn kind_and_closed_should_survive_an_export_and_import_round_trip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        seeded
            .db
            .apply_task_change(&seeded.task, Actor::SYSTEM, |row| {
                row.kind = TaskKind::Epic;
                row.closed = true;
                ((), true)
            })
            .expect("epic");
        let exported = document(&archive_of(&seeded));
        assert_eq!(exported["tasks"][0]["kind"], "epic");
        assert_eq!(exported["tasks"][0]["closed"], true);

        let spool_dir = tempfile::tempdir().expect("tempdir");
        let spool = Spool::create(spool_dir.path()).expect("spool");
        let account = AccountId::new("acc");
        let importer = Importer {
            handle: "chip",
            account: &account,
            max_attachment_bytes: AccountDb::MAX_ATTACHMENT_BYTES,
            activities: &[],
            keeps_ai: false,
        };
        let row = read_board(archive_bytes(&seeded).as_slice(), &importer, &spool)
            .expect("import")
            .0
            .tasks
            .remove(0)
            .row;
        assert_eq!(row.kind, TaskKind::Epic);
        assert!(row.closed);
    }

    #[test]
    fn by_mail_should_survive_an_export_and_import_round_trip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        seeded
            .db
            .apply_task_change(&seeded.task, Actor::SYSTEM, |row| {
                row.by_mail = true;
                ((), true)
            })
            .expect("mailed");
        let exported = document(&archive_of(&seeded));
        assert_eq!(exported["tasks"][0]["by_mail"], true);

        let spool_dir = tempfile::tempdir().expect("tempdir");
        let spool = Spool::create(spool_dir.path()).expect("spool");
        let account = AccountId::new("acc");
        let importer = Importer {
            handle: "chip",
            account: &account,
            max_attachment_bytes: AccountDb::MAX_ATTACHMENT_BYTES,
            activities: &[],
            keeps_ai: false,
        };
        let row = read_board(archive_bytes(&seeded).as_slice(), &importer, &spool)
            .expect("import")
            .0
            .tasks
            .remove(0)
            .row;
        assert!(row.by_mail);
    }

    #[test]
    fn export_should_keep_the_limit_mode_through_import() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let updates = json!({"limit_mode": "refuse"})
            .as_object()
            .cloned()
            .expect("object");
        seeded
            .db
            .set_board_config(&seeded.board, &updates)
            .expect("limit mode");
        let exported = document(&archive_of(&seeded));
        assert_eq!(exported["board"]["settings"]["limit_mode"], "refuse");

        let spool_dir = tempfile::tempdir().expect("tempdir");
        let spool = Spool::create(spool_dir.path()).expect("spool");
        let account = AccountId::new("acc");
        let importer = Importer {
            handle: "chip",
            account: &account,
            max_attachment_bytes: AccountDb::MAX_ATTACHMENT_BYTES,
            activities: &[],
            keeps_ai: false,
        };
        let import = read_board(archive_bytes(&seeded).as_slice(), &importer, &spool)
            .expect("import")
            .0;
        assert_eq!(import.settings["limit_mode"], "refuse");
    }

    #[test]
    fn column_stage_should_survive_an_export_and_import_round_trip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let first = seeded.db.list_columns(&seeded.board).expect("columns")[0]
            .id
            .clone();
        let patch = ColumnPatch {
            stage: Some(Some(ColumnStage::Verify)),
            ..ColumnPatch::default()
        };
        seeded.db.update_column(&first, &patch).expect("stage");
        let exported = document(&archive_of(&seeded));
        assert_eq!(exported["columns"][0]["stage"], "verify");

        let spool_dir = tempfile::tempdir().expect("tempdir");
        let spool = Spool::create(spool_dir.path()).expect("spool");
        let account = AccountId::new("acc");
        let importer = Importer {
            handle: "chip",
            account: &account,
            max_attachment_bytes: AccountDb::MAX_ATTACHMENT_BYTES,
            activities: &[],
            keeps_ai: false,
        };
        let snapshot = read_board(archive_bytes(&seeded).as_slice(), &importer, &spool)
            .expect("import")
            .0;
        assert_eq!(snapshot.columns[0].stage, Some(ColumnStage::Verify));
    }

    #[test]
    fn archive_round_trip_should_keep_clears_blockers_on_every_column() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let columns = seeded.db.list_columns(&seeded.board).expect("columns");
        let patch = ColumnPatch {
            clears_blockers: Some(true),
            ..ColumnPatch::default()
        };
        for column in columns.iter().skip(1).step_by(2) {
            seeded.db.update_column(&column.id, &patch).expect("clears");
        }
        let expected: Vec<bool> = (0..columns.len()).map(|index| index % 2 == 1).collect();
        assert!(expected.contains(&true) && expected.contains(&false));

        let exported = document(&archive_of(&seeded));
        let exported_flags: Vec<bool> = exported["columns"]
            .as_array()
            .expect("columns")
            .iter()
            .map(|column| {
                column["clears_blockers"]
                    .as_bool()
                    .expect("clears_blockers")
            })
            .collect();
        assert_eq!(exported_flags, expected);

        let spool_dir = tempfile::tempdir().expect("tempdir");
        let spool = Spool::create(spool_dir.path()).expect("spool");
        let account = AccountId::new("acc");
        let importer = Importer {
            handle: "chip",
            account: &account,
            max_attachment_bytes: AccountDb::MAX_ATTACHMENT_BYTES,
            activities: &[],
            keeps_ai: false,
        };
        let snapshot = read_board(archive_bytes(&seeded).as_slice(), &importer, &spool)
            .expect("import")
            .0;
        let imported_flags: Vec<bool> = snapshot
            .columns
            .iter()
            .map(|column| column.clears_blockers)
            .collect();
        assert_eq!(imported_flags, expected);
    }

    #[test]
    fn gate_pending_should_survive_an_archive_round_trip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());

        // Mark the second column as the gate pending column
        let columns = seeded.db.list_columns(&seeded.board).expect("columns");
        let patch = ColumnPatch {
            gate_pending: Some(true),
            ..ColumnPatch::default()
        };
        seeded
            .db
            .update_column(&columns[1].id, &patch)
            .expect("gate");
        let expected: Vec<bool> = (0..columns.len()).map(|index| index == 1).collect();

        // Export it and read the flags back from board.json
        let exported = document(&archive_of(&seeded));
        let exported_flags: Vec<bool> = exported["columns"]
            .as_array()
            .expect("columns")
            .iter()
            .map(|column| column["gate_pending"].as_bool().expect("gate_pending"))
            .collect();
        assert_eq!(exported_flags, expected);

        // Import the archive and read the flags from the snapshot
        let spool_dir = tempfile::tempdir().expect("tempdir");
        let spool = Spool::create(spool_dir.path()).expect("spool");
        let account = AccountId::new("acc");
        let importer = Importer {
            handle: "chip",
            account: &account,
            max_attachment_bytes: AccountDb::MAX_ATTACHMENT_BYTES,
            activities: &[],
            keeps_ai: false,
        };
        let snapshot = read_board(archive_bytes(&seeded).as_slice(), &importer, &spool)
            .expect("import")
            .0;
        let imported_flags: Vec<bool> = snapshot
            .columns
            .iter()
            .map(|column| column.gate_pending)
            .collect();
        assert_eq!(imported_flags, expected);
    }

    #[test]
    fn archive_should_round_trip_role_stamps() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());

        // Seed a comment, an attachment and a time entry stamped with a role
        let stamp = RoleStamp {
            role_id: Some("role-1".to_string()),
            role_name: Some("reviewer".to_string()),
            label: Some("agent-3".to_string()),
        };
        let stamped = Actor {
            name: API_TOKEN_ACTOR,
            token_name: Some("worker"),
            kind: ActorKind::ApiToken,
            parent_token: None,
            stamp: Some(&stamp),
        };
        let comment = NewComment {
            author: "worker",
            body: "stamped note",
            actor_kind: ActorKind::ApiToken,
            credential_kind: WriterKind::Agent,
            token_name: Some("worker"),
            token_id: None,
            account_id: None,
            kind: None,
            proposal: None,
        };
        seeded
            .db
            .add_comment(&seeded.task, comment, stamped, None)
            .expect("comment");
        seeded
            .db
            .add_attachment(
                &seeded.task,
                "stamped.txt",
                "text/plain",
                b"stamped bytes",
                stamped,
            )
            .expect("attachment")
            .expect("task");
        seeded
            .db
            .log_task_time(
                &seeded.account,
                NewTimeEntry {
                    task_id: Some(&seeded.task),
                    started_at: "2026-10-29T10:00:00+00:00",
                    minutes: 10,
                    seconds: 600,
                    note: "stamped entry",
                    kind: EntryKind::Manual,
                    interrupted: false,
                    interrupt_reason: None,
                    labels: &[],
                    created_by: "worker",
                    activity_id: None,
                    role: None,
                    token_name: Some("worker"),
                    parent_token: None,
                    role_id: Some("role-1"),
                    role_name: Some("reviewer"),
                    cost_micros: None,
                    input_tokens: None,
                    output_tokens: None,
                },
                "Logged 10m",
                stamped,
            )
            .expect("entry");

        // Export, and check that unstamped rows omit the keys
        let exported = document(&archive_of(&seeded));
        let task = &exported["tasks"][0];
        let named = |rows: &Value, key: &str, value: &str| -> Value {
            rows.as_array()
                .expect("rows")
                .iter()
                .find(|row| row[key] == value)
                .cloned()
                .expect("row")
        };
        let plain = named(&task["comments"], "body", "looks good");
        for key in ["role_id", "role_name", "label"] {
            assert!(plain.get(key).is_none(), "{key}");
        }
        let plain_entry = named(&task["time_entries"], "note", "first block");
        for key in ["role_id", "role_name"] {
            assert!(plain_entry.get(key).is_none(), "{key}");
        }
        assert_eq!(
            named(&task["comments"], "body", "stamped note")["role_id"],
            "role-1"
        );

        // Import the archive and check that every stamp survives
        let spool_dir = tempfile::tempdir().expect("tempdir");
        let spool = Spool::create(spool_dir.path()).expect("spool");
        let account = AccountId::new("acc");
        let importer = Importer {
            handle: "chip",
            account: &account,
            max_attachment_bytes: AccountDb::MAX_ATTACHMENT_BYTES,
            activities: &[],
            keeps_ai: false,
        };
        let imported = read_board(archive_bytes(&seeded).as_slice(), &importer, &spool)
            .expect("import")
            .0
            .tasks
            .remove(0);
        let stamp = |role_id: &Option<String>, role_name: &Option<String>| {
            (role_id.clone(), role_name.clone())
        };
        let expected = (Some("role-1".to_string()), Some("reviewer".to_string()));
        let comment = imported
            .row
            .comments
            .iter()
            .find(|comment| comment.body == "stamped note")
            .expect("comment");
        assert_eq!(
            stamp(&comment.stamp.role_id, &comment.stamp.role_name),
            expected
        );
        assert_eq!(comment.stamp.label.as_deref(), Some("agent-3"));
        let attachment = imported
            .row
            .attachments
            .iter()
            .find(|attachment| attachment.name == "stamped.txt")
            .expect("attachment");
        assert_eq!(
            stamp(&attachment.stamp.role_id, &attachment.stamp.role_name),
            expected
        );
        assert_eq!(attachment.stamp.label.as_deref(), Some("agent-3"));
        let event = imported
            .row
            .history
            .iter()
            .find(|event| event.stamp.role_id.is_some())
            .expect("stamped event");
        assert_eq!(
            stamp(&event.stamp.role_id, &event.stamp.role_name),
            expected
        );
        assert_eq!(event.stamp.label.as_deref(), Some("agent-3"));
        let entry = imported
            .entries
            .iter()
            .find(|entry| entry.note == "stamped entry")
            .expect("entry");
        assert_eq!(stamp(&entry.role_id, &entry.role_name), expected);
        let first = imported
            .entries
            .iter()
            .find(|entry| entry.note == "first block")
            .expect("entry");
        assert_eq!(stamp(&first.role_id, &first.role_name), (None, None));
    }

    #[test]
    fn export_should_round_trip_entry_cost() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());

        // Log an entry that carries a cost and token counts
        seeded
            .db
            .log_task_time(
                &seeded.account,
                NewTimeEntry {
                    task_id: Some(&seeded.task),
                    started_at: "2026-10-29T10:00:00+00:00",
                    minutes: 10,
                    seconds: 600,
                    note: "priced entry",
                    kind: EntryKind::Manual,
                    interrupted: false,
                    interrupt_reason: None,
                    labels: &[],
                    created_by: "worker",
                    activity_id: None,
                    role: None,
                    token_name: Some("worker"),
                    parent_token: None,
                    role_id: None,
                    role_name: None,
                    cost_micros: Some(1_234_567),
                    input_tokens: Some(1_500),
                    output_tokens: Some(0),
                },
                "Logged 10m",
                Actor::SYSTEM,
            )
            .expect("entry");

        // Export the board and check that an unpriced entry omits the figures
        let exported = document(&archive_of(&seeded));
        let entries = exported["tasks"][0]["time_entries"]
            .as_array()
            .expect("entries");
        let plain = entries
            .iter()
            .find(|row| row["note"] == "first block")
            .expect("plain entry");
        for key in ["cost_micros", "input_tokens", "output_tokens"] {
            assert!(plain.get(key).is_none(), "{key}");
        }

        // Import the archive back
        let spool_dir = tempfile::tempdir().expect("tempdir");
        let spool = Spool::create(spool_dir.path()).expect("spool");
        let account = AccountId::new("acc");
        let importer = Importer {
            handle: "chip",
            account: &account,
            max_attachment_bytes: AccountDb::MAX_ATTACHMENT_BYTES,
            activities: &[],
            keeps_ai: false,
        };
        let imported = read_board(archive_bytes(&seeded).as_slice(), &importer, &spool)
            .expect("import")
            .0
            .tasks
            .remove(0);

        // Check that every figure survived
        let figures = |note: &str| {
            let entry = imported
                .entries
                .iter()
                .find(|entry| entry.note == note)
                .expect("entry");
            (entry.cost_micros, entry.input_tokens, entry.output_tokens)
        };
        assert_eq!(
            figures("priced entry"),
            (Some(1_234_567), Some(1_500), Some(0))
        );
        assert_eq!(figures("first block"), (None, None, None));
    }

    #[test]
    fn archived_lane_should_survive_an_export_and_import_round_trip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        seeded
            .db
            .create_swimlane(&seeded.board, "Two")
            .expect("lane");
        let first = seeded.db.list_swimlanes(&seeded.board).expect("lanes")[0]
            .id
            .clone();
        let patch = SwimlanePatch {
            archived: Some(true),
            ..SwimlanePatch::default()
        };
        seeded.db.update_swimlane(&first, &patch).expect("archive");

        // Export the board, then read it back
        let exported = document(&archive_of(&seeded));
        assert_eq!(exported["swimlanes"][0]["archived"], true);
        let spool_dir = tempfile::tempdir().expect("tempdir");
        let spool = Spool::create(spool_dir.path()).expect("spool");
        let account = AccountId::new("acc");
        let importer = Importer {
            handle: "chip",
            account: &account,
            max_attachment_bytes: AccountDb::MAX_ATTACHMENT_BYTES,
            activities: &[],
            keeps_ai: false,
        };
        let snapshot = read_board(archive_bytes(&seeded).as_slice(), &importer, &spool)
            .expect("import")
            .0;
        assert!(snapshot.swimlanes[0].archived);
        assert!(!snapshot.swimlanes[1].archived);
    }

    #[test]
    fn board_json_should_name_the_handle_that_logged_each_time_entry() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        seeded
            .db
            .log_task_time(
                &seeded.account,
                NewTimeEntry {
                    task_id: Some(&seeded.task),
                    started_at: "2026-10-29T10:00:00+00:00",
                    minutes: 10,
                    seconds: 600,
                    note: "by handle",
                    kind: EntryKind::Manual,
                    interrupted: false,
                    interrupt_reason: None,
                    labels: &[],
                    created_by: "alice",
                    activity_id: None,
                    role: Some("reviewer"),
                    token_name: Some("ci-bot"),
                    parent_token: None,
                    role_id: None,
                    role_name: None,
                    cost_micros: None,
                    input_tokens: None,
                    output_tokens: None,
                },
                "Logged 10m",
                Actor::SYSTEM,
            )
            .expect("entry");
        let doc = document(&archive_of(&seeded));
        let entries = doc["tasks"][0]["time_entries"].as_array().expect("entries");
        let created_by = |note: &str| {
            entries
                .iter()
                .find(|entry| entry["note"] == note)
                .map(|entry| entry["created_by"].clone())
        };
        assert_eq!(created_by("by handle"), Some(json!("alice")));
        assert_eq!(created_by("first block"), Some(json!("chip")));
        let by_handle = entries
            .iter()
            .find(|entry| entry["note"] == "by handle")
            .expect("entry");
        assert_eq!(by_handle["role"], "reviewer");
        assert_eq!(by_handle["token_name"], "ci-bot");
    }

    #[test]
    fn board_json_should_resolve_every_id_inside_the_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let doc = document(&archive_of(&seeded));
        let ids = |key: &str| -> HashSet<String> {
            doc[key]
                .as_array()
                .expect(key)
                .iter()
                .map(|row| row["id"].as_str().expect("id").to_string())
                .collect()
        };
        let (columns, lanes, colors, tasks) = (
            ids("columns"),
            ids("swimlanes"),
            ids("colors"),
            ids("tasks"),
        );
        let field_keys: HashSet<&str> = doc["custom_fields"]
            .as_array()
            .expect("fields")
            .iter()
            .map(|field| field["key"].as_str().expect("key"))
            .collect();
        let resolves = |set: &HashSet<String>, value: &Value| {
            value.is_null() || set.contains(value.as_str().expect("id"))
        };
        assert!(resolves(
            &lanes,
            &doc["board"]["settings"]["main_swimlane_id"]
        ));
        for task in doc["tasks"].as_array().expect("tasks") {
            assert!(resolves(&columns, &task["column_id"]));
            assert!(resolves(&lanes, &task["swimlane_id"]));
            assert!(resolves(&colors, &task["color_id"]));
            assert!(resolves(&columns, &task["due_target_column_id"]));
            for event in task["history"].as_array().expect("history") {
                assert!(resolves(&columns, &event["column_id"]));
            }
            for link in task["links"].as_array().expect("links") {
                assert!(resolves(&tasks, &link["target_task_id"]));
            }
            for key in task["field_values"].as_object().expect("values").keys() {
                assert!(field_keys.contains(key.as_str()), "{key}");
            }
        }
    }

    fn replace_description(seeded: &Seeded, from: &str, to: &str) {
        seeded
            .db
            .apply_task_change(&seeded.task, Actor::SYSTEM, |row| {
                row.description = to.to_string();
                push_change_event(
                    row,
                    HistoryKind::DescriptionUpdated,
                    "Description updated".to_string(),
                    Actor::SYSTEM,
                    EventChange {
                        from: Some(from.to_string()),
                        to: Some(to.to_string()),
                    },
                );
                ((), true)
            })
            .expect("change")
            .expect("task");
    }

    #[test]
    fn archive_should_export_the_previous_description() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let long = "w".repeat(500);
        replace_description(&seeded, &long, "short");
        let exported = document(&archive_of(&seeded));
        let task = exported["tasks"]
            .as_array()
            .expect("tasks")
            .iter()
            .find(|task| task["id"] == seeded.task)
            .expect("task");
        let events = task["history"].as_array().expect("history");
        let event = events
            .iter()
            .find(|event| event["kind"] == "description_updated")
            .expect("description event");
        assert_eq!(event["previous_description"], long);
        for other in events
            .iter()
            .filter(|event| event["kind"] != "description_updated")
        {
            assert!(other.get("previous_description").is_none(), "{other}");
        }
    }

    #[test]
    fn archive_should_round_trip_the_previous_description() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let long = "w".repeat(500);
        replace_description(&seeded, &long, "short");
        let spool_dir = tempfile::tempdir().expect("tempdir");
        let spool = Spool::create(spool_dir.path()).expect("spool");
        let account = AccountId::new("acc");
        let importer = Importer {
            handle: "chip",
            account: &account,
            max_attachment_bytes: AccountDb::MAX_ATTACHMENT_BYTES,
            activities: &[],
            keeps_ai: false,
        };
        let imported = read_board(archive_bytes(&seeded).as_slice(), &importer, &spool)
            .expect("import")
            .0
            .tasks
            .into_iter()
            .find(|task| task.row.name == "Write archive")
            .expect("task");
        let event = imported
            .row
            .history
            .iter()
            .find(|event| event.kind == HistoryKind::DescriptionUpdated)
            .expect("description event");
        assert_eq!(event.previous_description.as_deref(), Some(long.as_str()));
        assert!(
            imported
                .row
                .history
                .iter()
                .filter(|event| event.kind != HistoryKind::DescriptionUpdated)
                .all(|event| event.previous_description.is_none())
        );
    }

    #[test]
    fn archive_should_hold_no_token_or_secret() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let files = archive_of(&seeded);
        let json = String::from_utf8(files["board.json"].clone()).expect("utf8");
        for secret in [
            "feed-secret-value",
            "calendar_feed_secrets",
            "tok-secret-id",
            "acct-secret-id",
        ] {
            assert!(!json.contains(secret), "{secret} leaked into board.json");
        }
        for key in [
            "token_id",
            "account_id",
            "created_by_token",
            "password",
            "passkey",
            "session",
        ] {
            assert!(!json.contains(key), "{key} appears in board.json");
        }
    }

    #[test]
    fn archive_should_name_a_link_to_another_board_by_name() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let elsewhere = seeded
            .db
            .create_board(&seeded.account, "Elsewhere")
            .expect("board");
        let column = seeded
            .db
            .create_column(&elsewhere, "Inbox", None)
            .expect("column");
        let far = seeded
            .db
            .create_task(&column, None, "Far task", 1, None)
            .expect("task");
        seeded
            .db
            .add_task_link(
                &seeded.task,
                LinkKind::BlockedBy,
                &far,
                None,
                Actor::SYSTEM,
                None,
            )
            .expect("link");
        let doc = document(&archive_of(&seeded));
        let links = doc["tasks"][0]["links"].as_array().expect("links");
        let blocked = links
            .iter()
            .find(|link| link["kind"] == "blocked_by")
            .expect("blocked_by link");
        assert_eq!(blocked["target_task_id"], Value::Null);
        assert_eq!(blocked["target_task_name"], "Far task");
        assert_eq!(blocked["target_board_name"], "Elsewhere");
    }

    #[test]
    fn next_chunk_should_stream_a_large_attachment_in_chunks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let big: Vec<u8> = (0..3 * CHUNK_BYTES + 17)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 24) as u8
            })
            .collect();
        seeded
            .db
            .add_attachment(
                &seeded.task,
                "big.bin",
                "application/octet-stream",
                &big,
                Actor::SYSTEM,
            )
            .expect("attachment")
            .expect("task");
        let snapshot = seeded
            .db
            .account(&seeded.account)
            .board_snapshot(&seeded.board)
            .expect("snapshot")
            .expect("owned board");
        let mut archive = Archive::new(snapshot, now()).expect("archive");
        let mut chunks = 0;
        let mut gzipped = Vec::new();
        while let Some(chunk) = archive.next_chunk().expect("chunk") {
            chunks += 1;
            gzipped.extend_from_slice(&chunk);
        }
        assert!(chunks > 1, "one chunk held the whole archive");
        let files = untar(&gzipped);
        let stored = files
            .iter()
            .find(|(path, _)| path.ends_with("/big.bin"))
            .expect("big file");
        assert_eq!(stored.1, &big);
    }

    #[test]
    fn archive_should_stream_an_attachment_larger_than_one_chunk() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let big: Vec<u8> = (0..3 * CHUNK_BYTES + 5).map(|i| (i % 251) as u8).collect();

        // Store an attachment larger than one chunk
        let id = seeded
            .db
            .add_attachment(
                &seeded.task,
                "big.bin",
                "application/octet-stream",
                &big,
                Actor::SYSTEM,
            )
            .expect("attachment")
            .expect("task")
            .id;

        // Write the archive
        let files = archive_of(&seeded);

        // The file comes out whole
        assert_eq!(files[&format!("attachments/{id}/big.bin")], big);
    }

    #[test]
    fn archive_should_stream_an_attachment_that_fills_whole_chunks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let whole: Vec<u8> = (0..2 * CHUNK_BYTES).map(|i| (i % 251) as u8).collect();

        // Store an attachment that is a whole number of chunks
        let id = seeded
            .db
            .add_attachment(
                &seeded.task,
                "whole.bin",
                "application/octet-stream",
                &whole,
                Actor::SYSTEM,
            )
            .expect("attachment")
            .expect("task")
            .id;

        // Write the archive
        let files = archive_of(&seeded);

        // The file comes out whole
        assert_eq!(files[&format!("attachments/{id}/whole.bin")], whole);
    }

    fn failure_after_resizing_the_file(resize: impl FnOnce(u64) -> u64) -> (String, String) {
        let dir = tempfile::tempdir().expect("tempdir");
        let (seeded, mut archive) = seeded_archive(dir.path());

        // Stop with the attachment file open
        while !matches!(archive.stage, Stage::File { .. }) {
            archive.step().expect("step");
        }

        // Resize the stored file
        let stored = seeded.db.attachments_dir().join(&seeded.attachment);
        let file = fs::OpenOptions::new()
            .write(true)
            .open(stored)
            .expect("open");
        let len = file.metadata().expect("metadata").len();
        file.set_len(resize(len)).expect("resize");

        // Finish the archive
        let error = failure_of(&mut archive);
        (seeded.attachment, error)
    }

    #[test]
    fn archive_should_refuse_an_attachment_that_shrinks_while_written() {
        let (attachment, error) = failure_after_resizing_the_file(|len| len - 1);

        assert!(
            error.contains("changed size while the archive was written"),
            "{error}"
        );
        assert!(error.contains(&attachment), "{error}");
    }

    #[test]
    fn archive_should_refuse_an_attachment_that_grows_while_written() {
        let (attachment, error) = failure_after_resizing_the_file(|len| len + 1);

        assert!(
            error.contains("changed size while the archive was written"),
            "{error}"
        );
        assert!(error.contains(&attachment), "{error}");
    }

    #[test]
    fn archive_should_carry_a_long_attachment_name_whole() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let name = format!("{}.txt", "n".repeat(200));
        let attachment = seeded
            .db
            .add_attachment(&seeded.task, &name, "text/plain", b"long", Actor::SYSTEM)
            .expect("attachment")
            .expect("task")
            .id;
        let files = archive_of(&seeded);
        assert_eq!(files[&format!("attachments/{attachment}/{name}")], b"long");
    }

    #[test]
    fn board_json_should_keep_the_original_attachment_name_beside_the_archive_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let cases = [
            (".env", "env", b"dotfile".as_slice()),
            (
                "spa ce é日本 file.txt",
                "spa ce é日本 file.txt",
                b"unicode".as_slice(),
            ),
        ];
        let mut ids = Vec::new();
        for (name, _, bytes) in cases {
            let attachment = seeded
                .db
                .add_attachment(&seeded.task, name, "text/plain", bytes, Actor::SYSTEM)
                .expect("attachment")
                .expect("task");
            ids.push(attachment.id);
        }
        let files = archive_of(&seeded);
        let doc = document(&files);
        let attachments = doc["tasks"][0]["attachments"]
            .as_array()
            .expect("attachments");
        for ((name, sanitised, bytes), id) in cases.into_iter().zip(&ids) {
            let entry = attachments
                .iter()
                .find(|attachment| attachment["id"] == id.as_str())
                .expect("attachment entry");
            let path = format!("attachments/{id}/{sanitised}");
            assert_eq!(entry["name"], name);
            assert_eq!(entry["file"], path);
            assert_eq!(files[&path], bytes);
        }
    }

    #[test]
    fn attachment_path_should_keep_the_name_inside_its_directory() {
        assert_eq!(
            attachment_path("a1", "a/b\\c.txt"),
            "attachments/a1/a_b_c.txt"
        );
        assert_eq!(attachment_path("a1", ".."), "attachments/a1/file");
        assert_eq!(attachment_path("a1", ".env"), "attachments/a1/env");
    }

    #[test]
    fn safe_component_should_leave_one_plain_path_component() {
        assert_eq!(safe_component("Work / Plans", "x", 80), "Work _ Plans");
        assert_eq!(safe_component("..", "x", 80), "x");
        assert_eq!(safe_component(" . ", "x", 80), "x");
        assert_eq!(safe_component("a:b*c", "x", 80), "a_b_c");
        assert_eq!(safe_component(&"é".repeat(100), "x", 5), "éé");
    }

    #[test]
    fn download_name_should_end_in_tar_gz() {
        assert_eq!(download_name("My Board"), "My Board.tar.gz");
        assert_eq!(download_name("///"), "___.tar.gz");
        assert_eq!(download_name(""), "board.tar.gz");
    }

    #[test]
    fn archive_database_should_write_one_archive_per_board_of_every_account() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let second = seeded.db.create_user("Ann/Lee").expect("user");
        let board = seeded.db.create_board(&second, "Home").expect("board");
        let board_id = seeded.board.clone();
        let path = dir.path().join("pomb.redb");
        drop(seeded);
        let out = dir.path().join("out");

        let offline = OfflineDb::open(path.to_str().expect("utf8 path")).expect("open");
        let written = archive_database(&offline, &out, now()).expect("archive");

        let in_dir = |name: &str| {
            fs::read_dir(out.join(name))
                .expect("dir")
                .filter(|entry| {
                    let name = entry.as_ref().expect("entry").file_name();
                    name.to_string_lossy().ends_with(".tar.gz")
                })
                .count()
        };
        assert_eq!(written.boards, in_dir("chip") + in_dir("Ann_Lee"));
        let first = out
            .join("chip")
            .join(format!("Work _ Plans-{board_id}.tar.gz"));
        let files = untar(&fs::read(first).expect("first archive"));
        assert_eq!(document(&files)["board"]["id"], board_id);
        let second_file = out.join("Ann_Lee").join(format!("Home-{board}.tar.gz"));
        assert!(second_file.is_file());
        assert!(fs::read_dir(out.join("chip")).expect("dir").all(|entry| {
            let name = entry.expect("entry").file_name();
            !name.to_string_lossy().ends_with(".part")
        }));
    }

    #[test]
    fn archive_database_should_write_account_json_beside_each_accounts_archives() {
        // Seed a template for chip and two untied entries for an account with no boards
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let boardless = seeded.db.create_user("ann").expect("user");
        seeded
            .db
            .save_board_as_template(&seeded.account, &seeded.board, "Recipe", "")
            .expect("template")
            .expect("board");
        for (note, started_at) in [
            ("six utc", "2026-12-01T06:00:00+00:00"),
            ("five utc", "2026-12-01T10:00:00+05:00"),
        ] {
            let entry = NewTimeEntry {
                task_id: None,
                started_at,
                minutes: 10,
                seconds: 600,
                note,
                kind: EntryKind::Manual,
                interrupted: false,
                interrupt_reason: None,
                labels: &[],
                created_by: "ann",
                activity_id: None,
                role: None,
                token_name: None,
                parent_token: None,
                role_id: None,
                role_name: None,
                cost_micros: None,
                input_tokens: None,
                output_tokens: None,
            };
            seeded
                .db
                .account(&boardless)
                .create_entry_full(entry)
                .expect("entry");
        }
        let path = dir.path().join("pomb.redb");
        drop(seeded);
        let out = dir.path().join("out");

        // Archive the file offline
        let offline = OfflineDb::open(path.to_str().expect("utf8 path")).expect("open");
        archive_database(&offline, &out, now()).expect("archive");

        // Read each account.json back
        let read = |name: &str| -> Value {
            let bytes = fs::read(out.join(name).join("account.json")).expect("account.json");
            serde_json::from_slice(&bytes).expect("parses")
        };
        let chip = read("chip");
        assert_eq!(chip["format"], "pomb-account-archive");
        assert_eq!(chip["handle"], "chip");
        assert_eq!(chip["templates"][0]["name"], "Recipe");
        assert!(chip["templates"][0]["snapshot"].is_object());
        assert!(chip["time_entries"].as_array().expect("entries").is_empty());
        let ann = read("ann");
        assert_eq!(ann["handle"], "ann");
        assert_eq!(ann["time_entries"][0]["note"], "five utc");
        assert_eq!(ann["time_entries"][1]["note"], "six utc");
        assert!(ann["settings"]["pomodoro_minutes"].is_number());
        assert_eq!(fs::read_dir(out.join("ann")).expect("dir").count(), 1);
        assert!(fs::read_dir(out.join("chip")).expect("dir").all(|entry| {
            !entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .ends_with(".part")
        }));
    }

    #[test]
    fn write_file_should_leave_no_part_file_when_the_write_fails() {
        // Put a directory where the file would go
        let dir = tempfile::tempdir().expect("tempdir");
        let blocked = dir.path().join("blocked");
        fs::create_dir(&blocked).expect("dir");

        // Write over it
        let error = write_file(b"{}", &blocked).expect_err("a directory is not replaced");

        // Check the error and that nothing is left behind
        assert!(error.to_string().contains("blocked"), "{error}");
        assert!(!dir.path().join("blocked.part").exists());
        assert!(blocked.is_dir());
    }

    #[test]
    fn archive_database_should_leave_the_database_file_untouched() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let path = dir.path().join("pomb.redb");
        drop(seeded);
        let before = fs::read(&path).expect("read db");
        let offline = OfflineDb::open(path.to_str().expect("utf8 path")).expect("open");
        archive_database(&offline, &dir.path().join("out"), now()).expect("archive");
        drop(offline);
        assert!(fs::read(&path).expect("read db") == before);
    }

    #[test]
    fn open_should_refuse_a_file_a_server_holds_open() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let path = dir.path().join("pomb.redb");
        let error = OfflineDb::open(path.to_str().expect("utf8 path")).expect_err("held open");
        assert!(error.to_string().contains("held open"), "{error}");
        drop(seeded);
    }

    #[test]
    fn open_should_refuse_a_file_from_a_newer_schema() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("pomb.redb");
        let path = path.to_str().expect("utf8 path");
        drop(seed(dir.path()));
        {
            let raw = redb::Database::create(path).expect("raw open");
            let txn = raw.begin_write().expect("write");
            txn.open_table(redb::TableDefinition::<&str, u64>::new("meta"))
                .expect("meta")
                .insert("schema_version", SCHEMA_VERSION + 1)
                .expect("stamp");
            txn.commit().expect("commit");
        }
        let error = OfflineDb::open(path).expect_err("newer file");
        assert!(in_chain::<SchemaTooNew>(&*error).is_some(), "{error}");
    }

    fn board_files(out: &Path, board: &str) -> BTreeMap<String, Vec<u8>> {
        let archive = fs::read_dir(out.join("chip"))
            .expect("dir")
            .map(|entry| entry.expect("entry").path())
            .find(|path| path.to_string_lossy().contains(board))
            .expect("the board's archive");
        untar(&fs::read(archive).expect("archive"))
    }

    #[test]
    fn archive_should_include_the_files_of_a_pomb_backup() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let attachment = seeded.attachment.clone();
        let board = seeded.board.clone();
        let live = seeded.db.attachments_dir().to_path_buf();
        drop(seeded);
        let backup = dir.path().join("pomb-20261029T120000Z.redb");
        fs::copy(dir.path().join("pomb.redb"), &backup).expect("copy database");
        let copied = dir.path().join("pomb-20261029T120000Z.attachments");
        fs::create_dir(&copied).expect("dir");
        fs::copy(live.join(&attachment), copied.join(&attachment)).expect("copy file");
        let out = dir.path().join("out");

        let offline = OfflineDb::open(backup.to_str().expect("utf8 path")).expect("open");
        archive_database(&offline, &out, now()).expect("archive");

        let files = board_files(&out, &board);
        assert_eq!(
            files[&format!("attachments/{attachment}/notes.txt")],
            b"attached bytes"
        );
    }

    #[test]
    fn open_should_refuse_a_database_with_attachments_and_no_directory_and_name_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let files = seeded.db.attachments_dir().to_path_buf();
        drop(seeded);
        fs::remove_dir_all(&files).expect("remove");

        let error = OfflineDb::open(dir.path().join("pomb.redb").to_str().expect("utf8 path"))
            .expect_err("no directory");

        assert!(
            error.to_string().contains(&files.display().to_string()),
            "{error}"
        );
    }

    #[test]
    fn open_should_refuse_a_database_whose_directory_lacks_the_files_rows_name() {
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let files = seeded.db.attachments_dir().to_path_buf();
        let attachment = seeded.attachment.clone();
        drop(seeded);
        fs::remove_file(files.join(&attachment)).expect("remove");
        assert!(files.is_dir() && fs::read_dir(&files).expect("dir").next().is_none());

        let error = OfflineDb::open(dir.path().join("pomb.redb").to_str().expect("utf8 path"))
            .expect_err("empty directory");

        let message = error.to_string();
        assert!(message.contains(&attachment), "{message}");
        assert!(message.contains("names 1 attachments"), "{message}");
        assert!(message.contains(&files.display().to_string()), "{message}");
    }

    #[test]
    fn open_should_accept_a_database_with_no_attachments_and_no_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("pomb.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        db.create_user("chip").expect("user");
        let files = db.attachments_dir().to_path_buf();
        drop(db);
        fs::remove_dir_all(&files).expect("remove");

        let offline = OfflineDb::open(path.to_str().expect("utf8 path")).expect("open");

        let out = dir.path().join("out");
        let totals = archive_database(&offline, &out, now()).expect("archive");
        assert_eq!(totals.boards, 1);
    }

    #[test]
    fn archive_database_should_write_at_the_fast_gzip_level_and_import() {
        // Seed an account and write its boards with archive_database
        let dir = tempfile::tempdir().expect("tempdir");
        let seeded = seed(dir.path());
        let path = dir.path().join("pomb.redb");
        let board_id = seeded.board.clone();
        drop(seeded);
        let out = dir.path().join("out");
        let offline = OfflineDb::open(path.to_str().expect("utf8 path")).expect("open");
        let totals = archive_database(&offline, &out, now()).expect("archive");

        // The gzip header names the fastest level, and the totals match the file
        let file = out
            .join("chip")
            .join(format!("Work _ Plans-{board_id}.tar.gz"));
        let bytes = fs::read(&file).expect("archive file");
        assert_eq!(bytes[8], 4);
        let archives: Vec<_> = fs::read_dir(out.join("chip"))
            .expect("dir")
            .map(|entry| entry.expect("entry").path())
            .filter(|path| path.to_string_lossy().ends_with(".tar.gz"))
            .collect();
        assert_eq!(totals.boards, archives.len());
        let on_disk: u64 = archives
            .iter()
            .map(|path| fs::metadata(path).expect("metadata").len())
            .sum();
        assert_eq!(totals.bytes, on_disk);
        assert!(
            archives
                .iter()
                .all(|path| fs::read(path).expect("archive file")[8] == 4)
        );

        // The board reads back through read_board
        let spool_dir = tempfile::tempdir().expect("tempdir");
        let spool = Spool::create(spool_dir.path()).expect("spool");
        let account = AccountId::new("acc");
        let importer = Importer {
            handle: "chip",
            account: &account,
            activities: &[],
            max_attachment_bytes: Db::MAX_ATTACHMENT_BYTES,
            keeps_ai: false,
        };
        let import = read_board(bytes.as_slice(), &importer, &spool)
            .expect("import")
            .0;
        assert_eq!(import.name, "Work / Plans");
        assert_eq!(import.tasks.len(), 2);
    }

    fn seeded_archive(dir: &Path) -> (Seeded, Archive) {
        let seeded = seed(dir);
        let snapshot = seeded
            .db
            .account(&seeded.account)
            .board_snapshot(&seeded.board)
            .expect("snapshot")
            .expect("owned board");
        let archive = Archive::new(snapshot, now()).expect("archive");
        (seeded, archive)
    }

    fn remove_file_of(seeded: &Seeded) {
        fs::remove_file(seeded.db.attachments_dir().join(&seeded.attachment)).expect("remove");
    }

    fn failure_of(archive: &mut Archive) -> String {
        loop {
            match archive.next_chunk() {
                Ok(Some(_)) => {}
                Ok(None) => panic!("an archive that is short a file"),
                Err(error) => return error.to_string(),
            }
        }
    }

    #[test]
    fn archive_should_name_the_file_removed_after_its_listing_was_sized() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (seeded, mut archive) = seeded_archive(dir.path());
        remove_file_of(&seeded);

        let error = failure_of(&mut archive);

        assert!(
            error.contains("removed while the archive was written"),
            "{error}"
        );
        assert!(error.contains(&seeded.attachment), "{error}");
    }

    #[test]
    fn archive_should_name_the_file_removed_after_board_json_was_written() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (seeded, mut archive) = seeded_archive(dir.path());
        while !matches!(archive.stage, Stage::Files) {
            archive.step().expect("step");
        }
        remove_file_of(&seeded);

        let error = failure_of(&mut archive);

        assert!(
            error.contains("removed while the archive was written"),
            "{error}"
        );
        assert!(error.contains(&seeded.attachment), "{error}");
    }
}
