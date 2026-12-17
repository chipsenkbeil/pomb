//! redb-backed storage: table definitions, data-access methods, first-run seeding.
//!
//! Pure Rust, no C bindings: the whole database is a single `pomb.redb` file.
//! Records are JSON values keyed by id; parent -> child lookups use multimap
//! index tables maintained inside the same write transaction, so they stay
//! consistent.
//!
//! redb allows only one write transaction at a time (`begin_write` blocks while
//! another is open), so every method below opens its transaction, does its
//! work, and commits before returning -- no transaction is ever held across
//! `.await`, and callers can invoke these synchronously from async handlers.
//!
//! The HTTP layer never holds a [`Db`]. It reaches data through three capability handles:
//! [`AccountDb`], bound to one account, which only loads that account's rows; [`InstanceDb`],
//! for instance settings, with no board content at all; and [`PublicDb`], for the flows that run
//! before anyone is signed in.

mod account;
mod activity;
mod agents;
mod avatar;
mod bin;
mod dashboards;
mod dispatch;
mod entries;
mod events;
mod files;
mod import;
mod inbound;
mod instance;
mod limit_groups;
mod membership;
mod notifications;
mod outbox;
mod prune;
mod public;
mod repeat;
mod sharing;
mod snapshot;
mod store;
#[cfg(test)]
pub mod support;
mod usage;
mod webhooks;

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::error::Error;
use std::fs::File;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::{cmp, fmt};

use axum::http::StatusCode;
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use redb::{
    Database, MultimapTableDefinition, ReadTransaction, ReadableDatabase, ReadableMultimapTable,
    ReadableTable, ReadableTableMetadata, TableDefinition, TableHandle, UntypedTableHandle,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[cfg(test)]
pub(crate) use support::stamp_schema_version;
use tokio::sync::Semaphore;
use uuid::Uuid;
use webauthn_rs::prelude::Passkey;

pub use self::account::{
    AccountDb, BoardDenied, ChildRef, LinkReads, OwnedBoard, OwnedColumn, OwnedTask, RoleDenied,
    UmbrellaPart, UmbrellaRef,
};
use self::activity::Activity;
pub use self::agents::{AgentRoleNameTaken, StandardRoles};
use self::agents::{txn_remove_grants_of_board, txn_seed_standard_roles};
pub use self::bin::{PurgeOutcome, RestoreOutcome};
use self::bin::{
    txn_bin_labels, txn_remove_bin_label, txn_remove_board_bin, txn_rename_bin_labels,
};
pub use self::dashboards::{MAX_DASHBOARDS, NewWidget, WidgetAdded, WidgetEdit, WidgetsReordered};
pub use self::dispatch::Delivery;
#[cfg(test)]
pub use self::entries::MAX_ENTRIES_PER_DAY;
use self::entries::{started_instant, txn_reindex_entries};
use self::events::txn_remove_events;
pub use self::events::{EventRead, MAX_EVENTS_PER_BOARD};
pub use self::files::{AttachmentFiles, Incoming};
pub use self::import::{AccountImport, BoardImport, FileImport, TaskImport, TemplateImport};
pub use self::inbound::{
    InboundColorMissing, InboundColumnMissing, InboundPresets, IssuedInbound, MAX_PREFIX_CHARS,
    NewInbound,
};
use self::inbound::{txn_drop_inbound, txn_remove_inbound};
pub use self::instance::{InstanceDb, RootAdminDb, SettingsDb};
pub use self::limit_groups::{ColumnMove, GroupWrite};
use self::limit_groups::{
    txn_group_over_limit, txn_leave_limit_groups, txn_order_splits_group, txn_sort_groups,
};
pub use self::membership::{
    AccountAction, AccountDeleteOutcome, AccountSummary, AdminActionOutcome, ModeSwitch,
    NewAccount, RecoverOutcome, RegisterOutcome, Revoked,
};
pub use self::notifications::{Change, NotificationPage};
use self::outbox::{txn_index_outbox_by_due, txn_remove_webhook_outbox};
pub use self::public::PublicDb;
pub use self::sharing::{BoardMember, MemberSet, OwnerChange};
use self::sharing::{
    role_in, task_role_in, txn_board_accounts, txn_refuse_timer_below_member,
    txn_remove_members_of_board, txn_remove_memberships_of,
};
pub use self::snapshot::{BoardSnapshot, OfflineDb, SavedTemplate};
pub use self::store::{CloseWatch, Store, WriteTxn};
pub use self::usage::LargestUse;
use self::usage::{
    OverQuota, mutate_owned, read_refuse_over_bytes, refuse_row_past, txn_column_owner,
    txn_count_usage, txn_recount_board_usage, txn_recount_usage, txn_refuse_over_bytes,
    txn_remove_entry, txn_remove_owned, txn_rows_bytes, txn_store_entry, txn_store_owned,
    txn_store_task, txn_task_bytes,
};
pub use self::webhooks::{NewWebhook, WebhookColumnMissing, WebhookPatch};
use crate::ai::{AiClient, AiJobs};
use crate::api_error::{ErrorCode, coded_response};
use crate::auth::{
    REAUTH_WINDOW_SECS, SESSION_MAX_AGE_SECONDS, SignIn, api_token_digest, api_token_last4,
    constant_time_eq, hash_feed_token, hash_session_token, verify_api_token,
};
use crate::backup::Backups;
use crate::disk::{DiskGuard, MIB};
use crate::egress::Egress;
use crate::labels::{CONFIG_KEY, LabelSettings, MAX_ADDED};
use crate::layouts::{LAYOUTS, Layout};
use crate::limit::{Limits, TrustProxy};
use crate::models::{
    AccountId, AccountRole, AccountStatus, ActiveTimer, Actor, ActorKind, AgentRoleRow,
    ApiTokenRecord, AttachmentVersion, AuthScope, BLOCKED_COLUMN_KEY, BLOCKED_KIND, BackupSettings,
    BackupStatus, BinRow, BoardAccess, BoardFeed, BoardRole, BoardRow, BoardTemplateRow, ColorRow,
    ColumnRow, ColumnStage, ColumnTask, CommentQuestion, CommentReaction, CoverChange,
    DeviceAuthRow, DeviceAuthStatus, EMAIL_ACTOR, ESTIMATE_IN_POINTS_KEY, EntryKind,
    EscalationTier, EventChange, ExportTemplate, FieldDefRow, HistoryKind, Hours,
    InboundAddressRow, InstanceMode, InstanceSettings, LaneLimit, LimitMode, LinkKind,
    MAIN_SWIMLANE_KEY, MAX_BOARD_FEEDS, MAX_CUSTOM_COLORS, MAX_EXPORT_TEMPLATES,
    MAX_NUMBERING_NAME_CHARS, MAX_NUMBERING_NUMBER, MAX_NUMBERING_PREFIX_CHARS,
    MAX_REPORT_BOOKMARKS, MIN_TEXT_CONTRAST, NEEDS_HUMAN_LABEL, NUMBERING_KEY, Numbering, Owner,
    OwnerHolder, ParentToken, PasskeyRow, QUESTION_KIND, QuestionAnswer, Quota, Quotas, RateLimits,
    RecoveryCodeRow, RepeatSchedule, ReportBookmark, Responsible, ReviewProposal, RoleStamp,
    SECONDS_PER_HOUR, STANDARD_COLORS, Seat, SeatSlot, SessionRow, Settings, Subtask, SwimlaneRow,
    TaskAttachment, TaskClaim, TaskComment, TaskEvent, TaskHead, TaskKind, TaskLink, TaskRow,
    TextCap, TimeEntryRow, UnnamedFiles, UserRow, WebhookRow, column_work_tasks,
    custom_color_hexes, custom_color_value, format_minutes, is_custom_color, lighter_hex,
    normalize_hex, parse_due_time, repeat_or_legacy, standard_color, text_contrast,
};
use crate::permissions::{Permission, Preset, STANDARD_ROLES, StandardKey};
use crate::rules;
use crate::webhook::{Prober, is_public_address};

pub type DbResult<T> = Result<T, Box<dyn std::error::Error>>;

/// An error that names what failed and keeps the original as its source.
#[derive(Debug)]
pub struct Contextual {
    /// The "Failed to X" text this error displays.
    message: String,
    /// The error this one wraps.
    source: Box<dyn Error>,
}

impl fmt::Display for Contextual {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for Contextual {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&*self.source)
    }
}

/// Adds a "Failed to X" message to the error of a result without hiding the original, which
/// stays reachable through its source chain.
pub trait DbContext<T> {
    /// Wraps the error as `message` with the original as its source.
    fn context(self, message: impl Into<String>) -> DbResult<T>;
}

impl<T, E> DbContext<T> for Result<T, E>
where
    E: Into<Box<dyn Error>>,
{
    fn context(self, message: impl Into<String>) -> DbResult<T> {
        self.map_err(|error| {
            Contextual {
                message: message.into(),
                source: error.into(),
            }
            .into()
        })
    }
}

/// A table of JSON rows keyed by id.
type Rows = TableDefinition<'static, &'static str, &'static [u8]>;

/// A multimap index from a parent id to child ids.
type Index = MultimapTableDefinition<'static, &'static str, &'static str>;

/// Where a new task lands in its column x swimlane cell.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NewTaskPlacement {
    Top,
    Bottom,
}

/// Whether a new column counts as Done.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ColumnKind {
    Regular,
    Done,
}

/// Typed outcome for [`Db::delete_column`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ColumnDeleteOutcome {
    Deleted,
    /// When no column has this id.
    NotFound,
    /// When the delete would leave the board no column.
    RefusedLast,
    /// When this many tasks still sit in the column.
    RefusedHasTasks(usize),
}

/// Typed outcome for [`Db::delete_swimlane`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SwimlaneDeleteOutcome {
    /// Deleted, with its tasks moved into a neighboring lane.
    Deleted,
    /// When no swimlane has this id.
    NotFound,
    /// When the delete would leave the board no swimlane.
    RefusedLast,
}

/// Typed outcome for [`Db::update_swimlane`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SwimlaneUpdateOutcome {
    /// Updated, with every field set in the patch stored.
    Updated,
    /// When no swimlane has this id.
    NotFound,
    /// When a limit names a column that is not on the lane's board.
    UnknownColumn,
    /// When archiving the lane would leave the board no unarchived lane.
    LastUnarchived,
    /// When a timer runs on the named card of the lane being archived.
    TimerRunning(String),
}

/// Typed outcome for [`Db::merge_swimlanes`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SwimlaneMergeOutcome {
    /// Merged: `swimlanes` lanes deleted and `tasks` tasks moved into the main lane.
    Merged { swimlanes: usize, tasks: usize },
    /// When no board has this id.
    NotFound,
    /// When the board has one swimlane, so there is nothing to merge.
    RefusedSingle,
}

/// Typed outcome for [`Db::delete_color`] so handlers can map refusals
/// to 400 without parsing error strings.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ColorDeleteOutcome {
    Deleted,
    /// When no such color exists.
    NotFound,
    /// When the color is the board's default, which cannot be deleted.
    RefusedDefault,
    /// When this many tasks still use the color.
    RefusedInUse(usize),
    /// When the color is a custom one, which can be disabled but not deleted.
    RefusedCustom,
}

/// Typed outcome for [`Db::delete_template`]: built-in templates are
/// protected.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TemplateDeleteOutcome {
    Deleted,
    /// When no template has this id.
    NotFound,
    /// When the template is built in, which cannot be deleted.
    RefusedBuiltIn,
}

/// What a board copy takes of the source board's tasks.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CopyTasks {
    /// No tasks: the copy starts empty.
    None,
    /// The first [`BOARD_COPY_TASK_CAP`] tasks.
    Keep,
}

/// Most tasks a board copy takes from its source.
pub const BOARD_COPY_TASK_CAP: usize = 200;

/// Sort position of a task whose swimlane is missing, which puts it after every lane.
pub const NO_LANE_POSITION: i64 = 9999;

/// Where a task sits, which is all [`Db::board_task_ids`] reads of it.
#[derive(Deserialize)]
struct TaskPlace {
    id: String,
    column_id: String,
    swimlane_id: Option<String>,
    position: f64,
}

/// What a count of a board's tasks by color reads of a task.
#[derive(Deserialize)]
struct TaskColor {
    /// The task's color id, absent on rows written before colors existed.
    #[serde(default)]
    color_id: Option<String>,
}

/// What a check of a `blocked_by` link reads of the task it names.
#[derive(Deserialize)]
struct TaskColumn {
    /// The column the task sits in.
    column_id: String,
    /// What the task is.
    #[serde(default)]
    kind: TaskKind,
    /// Whether someone closed the epic.
    #[serde(default)]
    closed: bool,
}

/// What [`Db::board_labels`] reads of a task.
#[derive(Deserialize)]
struct TaskLabels {
    id: String,
    #[serde(default)]
    kind: TaskKind,
    #[serde(default)]
    labels: Vec<String>,
}

/// Where a task sorts within its column: by swimlane position, then position, then id.
#[derive(Clone, Debug)]
struct CellOrder {
    /// Position of the task's swimlane, [`NO_LANE_POSITION`] when it has none.
    lane: i64,
    /// The task's position within its cell.
    position: f64,
    /// The task's id, the final tie-break.
    id: String,
}

impl CellOrder {
    /// Returns where task `id` in `swimlane` at `position` sorts, given the swimlane positions
    /// `lanes` of its board.
    #[must_use]
    fn of(lanes: &HashMap<String, i64>, id: String, swimlane: Option<&str>, position: f64) -> Self {
        Self {
            lane: swimlane
                .and_then(|swimlane| lanes.get(swimlane))
                .copied()
                .unwrap_or(NO_LANE_POSITION),
            position,
            id,
        }
    }
}

impl Ord for CellOrder {
    fn cmp(&self, other: &Self) -> cmp::Ordering {
        self.lane
            .cmp(&other.lane)
            .then_with(|| self.position.total_cmp(&other.position))
            .then_with(|| self.id.cmp(&other.id))
    }
}

impl PartialOrd for CellOrder {
    fn partial_cmp(&self, other: &Self) -> Option<cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for CellOrder {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for CellOrder {}

/// Error text when a task names a color that no longer exists.
pub const UNKNOWN_COLOR: &str = "unknown color";

/// Refusal to delete the only board.
pub const LAST_BOARD: &str = "cannot delete the last board";

/// Refusal to delete the last unarchived board while archived ones remain.
pub const LAST_ACTIVE_BOARD: &str =
    "cannot delete the last active board; unarchive another board first";

/// Why deleting board `id` from `boards` is refused, if it is: it is the
/// only board, or the last unarchived one.
pub fn board_delete_refusal(boards: &[BoardRow], id: &str) -> Option<&'static str> {
    if boards.len() <= 1 {
        return Some(LAST_BOARD);
    }
    let active = |board: &&BoardRow| !board.config_bool("archived");
    let deleting_active = boards.iter().filter(active).any(|board| board.id == id);
    let other_active = boards.iter().filter(active).any(|board| board.id != id);
    (deleting_active && !other_active).then_some(LAST_ACTIVE_BOARD)
}

/// A stored grouping date in the strict zero-padded "YYYY-MM-DD" form: a valid unpadded date
/// ("2026-1-5") is padded, anything that is not a date gives None.
pub fn normalize_grouping_date(raw: &str) -> Option<String> {
    let parts: Vec<&str> = raw.trim().split('-').collect();
    let [year, month, day] = parts.as_slice() else {
        return None;
    };
    let digits = |part: &str, max_len: usize| {
        (1..=max_len).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_digit())
    };
    if year.len() != 4 || !digits(year, 4) || !digits(month, 2) || !digits(day, 2) {
        return None;
    }
    let date = chrono::NaiveDate::from_ymd_opt(
        year.parse().ok()?,
        month.parse().ok()?,
        day.parse().ok()?,
    )?;
    Some(date.format("%Y-%m-%d").to_string())
}

/// Display name for a time entry logged without a task.
pub const NO_TASK_NAME: &str = "No task";

/// Returns the calendar day ("YYYY-MM-DD") in `tz` on which the RFC3339 `started_at` falls.
pub fn day_in<Tz: chrono::TimeZone>(started_at: &str, tz: &Tz) -> Option<String> {
    chrono::DateTime::parse_from_rfc3339(started_at)
        .ok()
        .map(|dt| {
            dt.with_timezone(tz)
                .date_naive()
                .format("%Y-%m-%d")
                .to_string()
        })
}

/// Returns the server-local day a time entry started on; timer days, the
/// TODAY list and the long-break cycle all follow the server's zone.
pub fn local_day(started_at: &str) -> Option<String> {
    day_in(started_at, &chrono::Local)
}

/// Typed outcome for [`Db::add_task_link`].
#[derive(Clone, Debug)]
pub enum LinkAddOutcome {
    /// The new link, or the identical one that already existed, as seen
    /// from the requesting task.
    Added(TaskLink),
    /// When the task or the other task does not exist.
    NotFound,
    /// When a [`LinkRefusal`] rule refuses the link.
    Refused(LinkRefusal),
}

/// The link changes [`Db::change_links_logged`] makes on each task.
#[derive(Copy, Clone, Debug)]
pub struct LinkEdit<'a> {
    /// The relations to remove, each as the kind the task shows and the other task.
    pub remove: &'a [(LinkKind, String)],
    /// The relations to add, each as the kind the task shows and the other task.
    pub add: &'a [(LinkKind, String)],
    /// The API token an added link records, or none for the browser.
    pub token_id: Option<&'a str>,
    /// The API token a removal is limited to, or none to remove any link.
    pub owner: Option<&'a str>,
}

/// Why a link change was refused.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LinkRefusal {
    /// When the `blocked_by` chain would loop back to the task.
    Cycle,
    /// When the two tasks already have a relation of another type.
    Duplicate,
    /// When the child already has an umbrella.
    HasParent,
    /// When the umbrella sits under the child.
    ParentCycle,
    /// When the umbrella is not an epic.
    NotEpic,
    /// When a link to remove was not created by the API token the removal is limited to.
    NotOwner,
}

/// Typed outcome for [`Db::delete_task_link`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LinkDeleteOutcome {
    Deleted,
    /// When the task or the link does not exist.
    NotFound,
    /// When the link was not created by the API token the delete is limited to.
    NotOwner,
}

/// Typed outcome for [`Db::retype_task_link`].
#[derive(Clone, Debug)]
pub enum LinkRetypeOutcome {
    /// The link now held under its new type, as seen from the requesting task.
    Retyped(TaskLink),
    /// When the task or the link does not exist.
    NotFound,
    /// When the link was not created by the API token the retype is limited to.
    NotOwner,
    /// When the link or the new type is a `parent` or a `child`, which move through the umbrella.
    NotRelation,
    /// When a [`LinkRefusal`] rule refuses the new type.
    Refused(LinkRefusal),
}

/// Returns whether `link` may go for `owner`: always without one, and with one only when that
/// API token created it.
fn link_is_by(link: &TaskLink, owner: Option<&str>) -> bool {
    owner.is_none_or(|id| !id.is_empty() && link.token_id.as_deref() == Some(id))
}

/// Typed outcome for moving a task under another umbrella.
#[derive(Clone, Debug)]
pub enum UmbrellaChange {
    /// The task's `parent` link now names the target, or already did.
    Changed(TaskLink),
    /// When the task or the umbrella does not exist.
    NotFound,
    /// When the task has no umbrella to replace.
    NoUmbrella,
    /// When the new umbrella sits under the task, so the change would close a parent cycle.
    ParentCycle,
    /// When the new umbrella is not an epic.
    NotEpic,
}

/// Typed outcome for a change to one comment.
#[derive(Clone, Debug)]
pub enum CommentWrite<T> {
    /// The comment was changed, carrying the result.
    Done(T),
    /// When the task or the comment does not exist.
    NotFound,
    /// When the comment was not written by the API token the change is limited to.
    NotOwner,
}

/// Returns whether `comment` may change for `owner`: always without one, and with one only when
/// that API token wrote it.
fn comment_is_by(comment: &TaskComment, owner: Option<&str>) -> bool {
    owner.is_none_or(|id| {
        !id.is_empty()
            && comment.actor_kind == ActorKind::ApiToken
            && comment.token_id.as_deref() == Some(id)
    })
}

/// Typed outcome for a write guarded by an `If-Owner-Fence` value.
#[derive(Clone, Debug)]
pub enum FencedWrite<T> {
    Written(T),
    /// When the task does not exist.
    NotFound,
    /// When a live owner lease holds a different fence, so nothing is written.
    StaleFence,
}

/// Fields of an owner grab.
#[derive(Clone, Debug)]
pub struct GrabRequest {
    /// Who grabs the task.
    pub holder: OwnerHolder,
    /// Lease length in seconds, or none for a lease that never ends.
    pub ttl_seconds: Option<i64>,
    /// Whether a live lease of another holder is replaced.
    pub take_over: bool,
    /// The role label the owner shows, or none to keep the stored one on a renewal.
    pub role: Option<String>,
}

/// Typed outcome for the owner operations on [`Db`].
#[derive(Clone, Debug)]
pub enum OwnerOutcome {
    /// The owner as stored after the call, with the fence of its grab.
    Granted(Owner, u64),
    /// The lease ended, or had already ended.
    Released,
    /// When the task does not exist.
    NotFound,
    /// When another holder's live lease holds the task.
    Held(Owner),
    /// When the fence is not the task's latest, or the lease lapsed.
    StaleFence,
    /// When the task is an epic with this many children that are not done, so it cannot be grabbed.
    EpicOpen(usize),
}

/// Typed outcome of [`Db::set_epic_closed`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EpicCloseOutcome {
    /// The flag changed and the history event was written.
    Changed,
    /// The epic already had the requested state, so nothing was written.
    Unchanged,
    /// When the task is not an epic.
    NotEpic,
    /// When the task does not exist.
    NotFound,
}

/// The new values of an edited time entry. See [`Db::update_entry`].
#[derive(Copy, Clone, Debug)]
pub struct EntryEdit<'a> {
    /// The new length in seconds.
    pub seconds: i64,
    /// Free-text note.
    pub note: &'a str,
    /// RFC3339 start of the session.
    pub started_at: &'a str,
    /// Labels of the entry.
    pub labels: &'a [String],
}

/// The caller-supplied parts of a new time entry.
/// See [`Db::create_entry_full`].
#[derive(Copy, Clone, Debug)]
pub struct NewTimeEntry<'a> {
    /// `None` writes a task-less entry (an empty `task_id`).
    pub task_id: Option<&'a str>,
    /// RFC3339 start of the session.
    pub started_at: &'a str,
    /// Whole minutes logged.
    pub minutes: i64,
    /// Seconds logged.
    pub seconds: i64,
    /// Free-text note.
    pub note: &'a str,
    /// What kind of session the entry records.
    pub kind: EntryKind,
    /// Whether the session was stopped before finishing.
    pub interrupted: bool,
    /// Why the session was stopped early, if a reason was given.
    pub interrupt_reason: Option<&'a str>,
    /// Labels copied onto the entry.
    pub labels: &'a [String],
    /// Who logged the entry.
    pub created_by: &'a str,
    /// Break-activity id attributed to the session (breaks only).
    pub activity_id: Option<&'a str>,
    /// Role the author logged the time in.
    pub role: Option<&'a str>,
    /// Name of the API token that logged the entry.
    pub token_name: Option<&'a str>,
    /// The token that issued the child token that logged the entry.
    pub parent_token: Option<&'a ParentToken>,
    /// Id of the agent role of the token that logged the entry.
    pub role_id: Option<&'a str>,
    /// The role's name when the token was issued.
    pub role_name: Option<&'a str>,
    /// What the session cost in millionths of a US dollar, as the author reported it.
    pub cost_micros: Option<u64>,
    /// Input tokens the session used, as reported.
    pub input_tokens: Option<u64>,
    /// Output tokens the session produced, as reported.
    pub output_tokens: Option<u64>,
}

impl NewTimeEntry<'_> {
    /// Returns the stored row of this entry.
    fn into_row(self, id: String, task_id: &str, account_id: String) -> TimeEntryRow {
        TimeEntryRow {
            id,
            task_id: task_id.to_string(),
            minutes: self.minutes,
            seconds: self.seconds,
            note: self.note.to_string(),
            started_at: self.started_at.to_string(),
            kind: self.kind.as_str().to_string(),
            interrupted: self.interrupted,
            interrupt_reason: self.interrupt_reason.map(str::to_string),
            labels: self.labels.to_vec(),
            created_by: self.created_by.to_string(),
            activity_id: self.activity_id.map(str::to_string),
            account_id,
            role: self.role.map(str::to_string),
            token_name: self.token_name.map(str::to_string),
            parent_token: self.parent_token.cloned(),
            role_id: self.role_id.map(str::to_string),
            role_name: self.role_name.map(str::to_string),
            cost_micros: self.cost_micros,
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
        }
    }
}

/// The caller-supplied parts of a new comment; see [`Db::add_comment`].
#[derive(Copy, Clone, Debug)]
pub struct NewComment<'a> {
    pub author: &'a str,
    pub body: &'a str,
    pub actor_kind: ActorKind,
    pub token_name: Option<&'a str>,
    /// Id of the API token writing the comment, or none.
    pub token_id: Option<&'a str>,
    /// Id of the account posting the comment, or none for a comment the server writes.
    pub account_id: Option<&'a str>,
    pub kind: Option<&'a str>,
    /// The review proposal the comment carries, or none.
    pub proposal: Option<&'a ReviewProposal>,
}

/// Checks a move makes inside its write transaction.
#[derive(Copy, Clone, Debug, Default)]
pub struct MoveGuards<'a> {
    /// Detail of a `moved` history event to append.
    pub event: Option<&'a str>,
    /// An `If-Owner-Fence` value. A live owner lease holding another fence
    /// refuses the move.
    pub fence: Option<u64>,
    /// Refuses a move into another column that already holds its
    /// `wip_limit` of tasks.
    pub enforce_wip: bool,
    /// Tasks of the same batch still waiting to move, which the target cell does not count as siblings.
    pub batch: &'a [String],
    /// Whether to skip the refusal of an epic with an open child moving into a WIP-limited or
    /// Done column, and to leave the epic's closed flag alone.
    pub skip_epic_guard: bool,
    /// Whether the stored task may grow past its owner's quota, as it does when the move is a side
    /// effect of another write.
    pub allow_over_quota: bool,
}

/// Whether a write refuses a task into a column or limit group already at its WIP limit.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum WipCheck {
    /// Refuses with a [`WipRefused`] error and writes nothing.
    Enforce,
    /// Adds the task past the limit.
    Force,
}

impl WipCheck {
    /// Returns [`WipCheck::Force`] when `force` is set, else [`WipCheck::Enforce`].
    #[must_use]
    pub fn forcing(force: bool) -> Self {
        if force { Self::Force } else { Self::Enforce }
    }
}

/// What a board copy takes along and how it treats WIP limits.
#[derive(Copy, Clone, Debug)]
pub struct BoardCopy {
    /// The tasks the copy starts with.
    pub tasks: CopyTasks,
    /// Whether a column may end over its WIP limit.
    pub wip: WipCheck,
}

/// A board a copy made.
#[derive(Clone, Debug)]
pub struct CopiedBoard {
    /// The new board's id.
    pub id: String,
    /// How many tasks of the source the copy left out past [`BOARD_COPY_TASK_CAP`].
    pub left_out: usize,
}

/// How a bulk move runs.
#[derive(Copy, Clone, Debug)]
pub struct BulkMove {
    /// How the move commits and which fence each task must still allow.
    pub write: BulkWrite,
    /// Whether a task may enter a column or limit group at its WIP limit.
    pub wip: WipCheck,
}

/// How a bulk write runs.
#[derive(Copy, Clone, Debug)]
pub struct BulkWrite {
    /// What the write does with its transaction once every task changed.
    pub commit: Commit,
    /// The fence each task must still allow when the write runs.
    pub fence: Option<u64>,
}

/// What a bulk write does with its transaction once every task changed.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Commit {
    /// Commits the write.
    Write,
    /// Ends the transaction without a commit, so the run only checks.
    Discard,
}

impl Commit {
    /// Ends `txn` the way this mode says.
    fn finish(self, txn: WriteTxn<'_>) -> DbResult<()> {
        match self {
            Self::Write => txn.commit().context("Failed to commit the transaction")?,
            Self::Discard => txn.abort().context("Failed to abort the transaction")?,
        }
        Ok(())
    }
}

/// Typed outcome for [`Db::apply_tasks_change`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangeOutcome<E> {
    /// Every task changed and the write committed.
    Changed,
    /// When a check of the change returns this error for a task, and no task changed.
    Refused(E),
    /// When a task is missing, and no task changed.
    NotFound,
    /// When a task's claim or owner fence is no longer the one given, and no task changed.
    StaleFence,
}

/// Typed outcome for [`Db::delete_tasks_logged`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BulkDeleted {
    /// Every task went to the recycle bin and the write committed or, for a discarding write, ended.
    Deleted,
    /// When a task is missing, and no task was deleted.
    NotFound,
    /// When a task's claim or owner fence is no longer the one given, and no task was deleted.
    StaleFence,
}

/// What a WIP-limited column holds: tasks for a count limit, estimated minutes for an hours limit.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum WipHeld {
    /// Tasks held, against a limit of tasks.
    Tasks(usize),
    /// Estimated minutes held, against a limit of hours.
    Minutes(i64),
}

/// Typed outcome for [`Db::move_task_logged`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MoveOutcome {
    /// The task moved.
    Moved,
    /// The task moved past a limit the board only warns about, which [`WipRefused`] names.
    MovedOver(WipRefused),
    /// When the task does not exist.
    NotFound,
    /// When a live owner lease holds a different fence.
    StaleFence,
    /// When the epic holds `count` children that are not Done, and the target column has a WIP
    /// limit or is a Done column.
    OpenChildren { count: usize },
    /// When the target column holds `held` against `limit`.
    WipLimit { held: WipHeld, limit: i64 },
    /// When the limit group of the target column holds `count` tasks against `limit`.
    GroupLimit { count: usize, limit: i64 },
}

/// A task [`Db::insert_task_checked`] stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskCreated {
    /// The new task's id.
    pub id: String,
    /// The limit the task went over, on a board whose limit mode is `warn`.
    pub over: Option<WipRefused>,
}

/// What [`Db::move_tasks_logged`] did with a batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BulkMoved {
    /// [`MoveOutcome::Moved`] when every task moved, else the outcome that stopped the batch.
    pub outcome: MoveOutcome,
    /// The id of each task that moved past a limit the board only warns about, in batch order,
    /// with the limit it went over.
    pub over: Vec<(String, WipRefused)>,
}

/// Refusal of a write that would put a task into a column, or into a column's limit group, past
/// its WIP limit.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum WipRefused {
    /// When the column holds `held` against its limit.
    Column {
        /// What the column holds.
        held: WipHeld,
        /// The column's limit, in tasks or hours.
        limit: i64,
    },
    /// When the limit group holds `count` tasks against its limit.
    Group {
        /// What the group holds.
        count: usize,
        /// The group's limit.
        limit: i64,
    },
}

impl fmt::Display for WipRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Column {
                held: WipHeld::Tasks(count),
                limit,
            } => write!(f, "column WIP limit reached ({count}/{limit})"),
            Self::Column {
                held: WipHeld::Minutes(minutes),
                limit,
            } => write!(
                f,
                "column WIP limit reached ({}/{})",
                format_minutes(minutes),
                format_minutes(limit * 60)
            ),
            Self::Group { count, limit } => {
                write!(f, "limit group WIP limit reached ({count}/{limit})")
            }
        }
    }
}

impl Error for WipRefused {}

impl BulkMoved {
    /// Returns the result of a batch that `outcome` stopped, with nothing moved past a limit.
    #[must_use]
    fn stopped(outcome: MoveOutcome) -> Self {
        Self {
            outcome,
            over: Vec::new(),
        }
    }
}

impl MoveOutcome {
    /// Returns whether the task moved, past a limit or not.
    #[must_use]
    fn moved(self) -> bool {
        matches!(self, Self::Moved | Self::MovedOver(_))
    }
}

impl From<WipRefused> for MoveOutcome {
    fn from(refusal: WipRefused) -> Self {
        match refusal {
            WipRefused::Column { held, limit } => Self::WipLimit { held, limit },
            WipRefused::Group { count, limit } => Self::GroupLimit { count, limit },
        }
    }
}

/// Who a question addressee names on a board.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Addressee {
    /// The board's owner, which `owner` and the owner's username name.
    Owner,
    /// An agent role of the owner's account that holds the board.
    Role {
        /// The role's id, which a token issued as it carries.
        id: String,
        /// The role's name.
        name: String,
    },
    /// A board member who may write, named by the account's username.
    Member {
        /// The account's username.
        username: String,
    },
}

/// Who reads the open questions addressed to them.
#[derive(Clone, Debug, Default)]
pub struct QuestionReader {
    /// The agent role the credential was issued as, when it was.
    pub role_id: Option<String>,
    /// The username of the member signed in through the browser, when one is.
    pub member: Option<String>,
}

/// An unanswered question and where its card sits.
#[derive(Clone, Debug)]
pub struct OpenQuestion {
    /// The board the card is on.
    pub board_id: String,
    /// The name of that board.
    pub board_name: String,
    /// The column the card sits in.
    pub column_id: String,
    /// The name of that column.
    pub column_name: String,
    /// The card's id.
    pub task_id: String,
    /// The card's title.
    pub task_name: String,
    /// The comment that holds the question.
    pub comment: TaskComment,
}

/// Where a question's write moves the task.
#[derive(Copy, Clone, Debug)]
pub struct QuestionMove<'a> {
    /// Id of the destination column.
    pub column_id: &'a str,
    /// Index in the target cell.
    pub position: f64,
}

/// What [`Db::post_question`] rechecks inside its write.
#[derive(Copy, Clone, Debug, Default)]
pub struct QuestionGuard {
    /// An `If-Owner-Fence` value, where a live owner lease holding another fence refuses the
    /// write.
    pub fence: Option<u64>,
    /// Whether the write refuses with [`QuestionWrite::Locked`] unless the task's newest comment is
    /// the board owner's, as [`TaskComment::session_by_owner`] decides. A board with no owner
    /// refuses.
    pub owner_last: bool,
    /// Whether the instance runs single mode, where a session comment with no account is the
    /// owner's.
    pub single_mode: bool,
}

/// Typed outcome for [`Db::post_question`] and [`Db::answer_question`].
#[derive(Clone, Debug)]
pub enum QuestionWrite {
    /// Written, carrying the question comment as stored.
    Done(Box<TaskComment>),
    /// When the task or the comment does not exist.
    NotFound,
    /// When a live owner lease holds another fence.
    StaleFence,
    /// When the guard asked for the owner's comment to be the newest and it is not.
    Locked,
    /// When the epic holds `count` children that are not Done, and the target column has a WIP
    /// limit or is a Done column.
    OpenChildren {
        /// Children that are not Done.
        count: usize,
    },
    /// When the target column holds `held` against `limit`.
    WipLimit {
        /// What the column holds.
        held: WipHeld,
        /// The column's limit.
        limit: i64,
    },
    /// When the limit group of the target column holds `count` tasks against `limit`.
    GroupLimit {
        /// Tasks the group holds.
        count: usize,
        /// The group's limit.
        limit: i64,
    },
    /// When the comment is not a question.
    NoQuestion,
    /// When the question has its answer already.
    AlreadyAnswered,
    /// When the question has no choice with that number.
    BadChoice,
}

impl QuestionWrite {
    /// Commits `txn` and returns [`QuestionWrite::Done`] with `comment` when the move happened,
    /// and drops `txn` with the move's refusal otherwise.
    fn commit_if_moved(
        txn: WriteTxn<'_>,
        moved: MoveOutcome,
        comment: TaskComment,
    ) -> DbResult<Self> {
        let refusal = match moved {
            MoveOutcome::Moved | MoveOutcome::MovedOver(_) => {
                txn.commit()
                    .context("Failed to commit the question write")?;
                return Ok(Self::Done(Box::new(comment)));
            }
            MoveOutcome::NotFound => Self::NotFound,
            MoveOutcome::StaleFence => Self::StaleFence,
            MoveOutcome::OpenChildren { count } => Self::OpenChildren { count },
            MoveOutcome::WipLimit { held, limit } => Self::WipLimit { held, limit },
            MoveOutcome::GroupLimit { count, limit } => Self::GroupLimit { count, limit },
        };
        Ok(refusal)
    }
}

/// Returns the detail and the change of the labels event that takes a task from labels `before`
/// to labels `after`, the event a label update logs.
pub(crate) fn labels_event(before: &[String], after: &[String]) -> (String, EventChange) {
    let detail = if after.is_empty() {
        "Cleared the labels".to_string()
    } else {
        format!("Set labels: {}", after.join(", "))
    };
    let change = EventChange {
        from: (!before.is_empty()).then(|| before.join(", ")),
        to: (!after.is_empty()).then(|| after.join(", ")),
    };
    (detail, change)
}

/// Hands `task` to the owner by dropping the labels of both escalation tiers. It logs no labels
/// event, which the caller's own labels event covers.
pub(crate) fn release_for_owner(task: &mut TaskRow) {
    task.labels.retain(|label| {
        label != EscalationTier::Lead.label() && label != EscalationTier::Planner.label()
    });
}

/// Adds the [`NEEDS_HUMAN_LABEL`] label to `task` and hands it to the owner with
/// [`release_for_owner`], with one labels event, unless it has the label.
fn add_needs_human(task: &mut TaskRow, actor: Actor<'_>) {
    if task.labels.iter().any(|label| label == NEEDS_HUMAN_LABEL) {
        return;
    }
    let before = task.labels.clone();
    release_for_owner(task);
    task.labels.push(NEEDS_HUMAN_LABEL.to_string());
    let (detail, change) = labels_event(&before, &task.labels);
    push_change_event(task, HistoryKind::LabelsUpdated, detail, actor, change);
}

/// Removes the [`NEEDS_HUMAN_LABEL`] label from `task` with a labels event, if it has it.
fn remove_needs_human(task: &mut TaskRow, actor: Actor<'_>) {
    if !task.labels.iter().any(|label| label == NEEDS_HUMAN_LABEL) {
        return;
    }
    let before = task.labels.clone();
    task.labels.retain(|label| label != NEEDS_HUMAN_LABEL);
    let (detail, change) = labels_event(&before, &task.labels);
    push_change_event(task, HistoryKind::LabelsUpdated, detail, actor, change);
}

/// Adds the label of `tier` to `task` and removes the label of the other tier, with one labels
/// event, unless the labels already read that way.
fn set_tier_label(task: &mut TaskRow, tier: EscalationTier, actor: Actor<'_>) {
    let before = task.labels.clone();
    let dropped = tier.other().label();
    task.labels.retain(|label| label != dropped);
    if !task.labels.iter().any(|label| label == tier.label()) {
        task.labels.push(tier.label().to_string());
    }
    if task.labels == before {
        return;
    }
    let (detail, change) = labels_event(&before, &task.labels);
    push_change_event(task, HistoryKind::LabelsUpdated, detail, actor, change);
}

/// Typed outcome for [`Db::create_device_auth`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DeviceAuthCreateOutcome {
    Created,
    /// When too many requests are pending already.
    TooManyPending,
    /// When a live request already uses this user code.
    UserCodeTaken,
}

/// Typed outcome for [`Db::poll_device_auth`].
#[derive(Clone, Debug)]
pub enum DevicePoll {
    /// Approved: these token records, one per grant in grant order, were stored and the code is
    /// spent.
    Issued(Vec<ApiTokenRecord>),
    Pending,
    /// When the owner denied the pairing.
    Denied,
    /// When the device code expired.
    Expired,
    /// When the poll came sooner than the interval allows.
    SlowDown,
    /// When the request is approved but the approving account already holds its most API tokens,
    /// so no token was stored and the request stays approved for a later poll.
    TooManyTokens(QuotaExceeded),
    /// When the request is unknown, or already exchanged for a token.
    Invalid,
}

/// What the owner grants when approving a device request: permissions never above the requested
/// ones, the boards the token reaches and when it expires.
#[derive(Clone, Debug)]
pub struct DeviceGrant {
    /// The scope that labels the granted permissions.
    pub scope: AuthScope,
    /// The permissions the token gets.
    pub permissions: BTreeSet<Permission>,
    /// The boards the token reaches.
    pub boards: BoardAccess,
    /// Unix seconds, or [`None`] for a token that never expires.
    pub expires_at: Option<i64>,
    /// The agent role the token is issued as, or [`None`] for a token issued as no role.
    pub role_id: Option<String>,
    /// What the owner approved for each grant of a request that asks for several tokens, in
    /// request order. Empty for a request that asks for one token.
    pub grants: Vec<DeviceGrantApproval>,
}

/// What the owner approved for one grant of a device request.
#[derive(Clone, Debug)]
pub struct DeviceGrantApproval {
    /// The permissions the grant's token gets.
    pub permissions: BTreeSet<Permission>,
    /// The agent role the grant's token is issued as, or [`None`] for a token issued as no role.
    pub role_id: Option<String>,
}

/// Typed outcome for [`Db::claim_first_passkey`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FirstPasskeyOutcome {
    /// The passkey is stored, and the user was created if it did not exist.
    Claimed,
    /// When a passkey exists already, or another user owns the instance.
    Taken,
}

/// Typed outcome for [`Db::add_passkey`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PasskeyAddOutcome {
    /// The passkey is stored.
    Added,
    /// When a passkey with this credential id is registered already.
    Duplicate,
}

/// Typed outcome for [`Db::delete_passkey`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PasskeyDeleteOutcome {
    /// The passkey is gone.
    Deleted,
    /// When no passkey has that id.
    NotFound,
    /// When the delete would leave the owner no passkey.
    RefusedLast,
}

/// Typed outcome for [`Db::create_field`].
#[derive(Clone, Debug)]
pub enum FieldCreateOutcome {
    Created(Box<FieldDefRow>),
    /// When the board already has a field with this key.
    KeyExists,
}

// ---- Tables: id -> JSON row ----

const USERS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("users");
const USERNAMES: TableDefinition<'_, &str, &str> = TableDefinition::new("usernames");
const SESSIONS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("sessions");
const BOARDS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("boards");
const COLUMNS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("columns");
const SWIMLANES: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("swimlanes");
const TASKS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("tasks");
/// Task id -> JSON [`BinRow`], a deleted task whole with its time entries.
const BIN: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("recycle_bin");
const TIME_ENTRIES: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("time_entries");
/// Single-row table (`"app"` -> JSON [`Settings`]).
const SETTINGS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("settings");
/// The uploaded avatar image of each account, by account id.
const AVATARS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("avatars");
/// Single-row table (`"timer"` -> JSON [`ActiveTimer`]); absent when idle.
const ACTIVE_TIMER: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("active_timer");
const API_TOKENS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("api_tokens");
/// id -> JSON [`ColorRow`]; per-board task colors (KanbanFlow parity).
const TASK_COLORS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("task_colors");
/// id -> JSON [`BoardTemplateRow`]; reusable board recipes, without their snapshots.
const TEMPLATES: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("templates");
/// template id -> JSON snapshot of the template's board, read only when the template is applied.
const TEMPLATE_SNAPSHOTS: TableDefinition<'_, &str, &[u8]> =
    TableDefinition::new("template_snapshots");
/// Attachment bytes keyed by id, in a table that only versions before 32 write.
const LEGACY_ATTACHMENT_DATA: TableDefinition<'_, &str, &[u8]> =
    TableDefinition::new("attachment_data");
/// Name of the board every new account starts with, built from the built-in Pomodoro template.
const STARTER_BOARD_NAME: &str = "General";
/// Key of the [`BackupSettings`] row in [`SETTINGS`].
const BACKUP_SETTINGS_KEY: &str = "backups";
/// Key of the [`BackupStatus`] row in [`SETTINGS`].
const BACKUP_STATUS_KEY: &str = "backup_status";
/// Key of the [`InstanceSettings`] row in [`SETTINGS`].
const INSTANCE_SETTINGS_KEY: &str = "instance";
/// Key of the one [`Settings`] row in [`SETTINGS`] of a version 9 file.
const LEGACY_APP_SETTINGS_KEY: &str = "app";
/// Key of the one [`ActiveTimer`] in [`ACTIVE_TIMER`] of a version 9 file.
const LEGACY_TIMER_KEY: &str = "timer";
/// account id -> JSON [`Settings`]; absent until the account saves its settings.
const ACCOUNT_SETTINGS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("account_settings");
/// account id -> JSON [`RecoveryCodeRow`]; absent until the account gets a recovery code.
const RECOVERY_CODES: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("recovery_codes");
/// invite-token hash -> JSON [`InviteRow`]; the row goes when its invite is used or revoked.
const INVITES: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("invites");
/// account id -> Unix seconds the account was last seen; absent until its first flushed touch.
const ACTIVITY: TableDefinition<'_, &str, i64> = TableDefinition::new("activity");
/// board id -> Unix seconds the board was last used; written when the board is created.
const BOARD_ACTIVITY: TableDefinition<'_, &str, i64> = TableDefinition::new("board_activity");
/// Key of the `PruneStatus` row in [`SETTINGS`].
const PRUNE_STATUS_KEY: &str = "prune_status";
/// token id -> JSON [`ApiTokenRecord`] of a suspended account, which only names the account a
/// refused Bearer request belongs to and never authenticates.
const SUSPENDED_TOKENS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("suspended_tokens");
/// account id -> bytes of task rows, time entries, saved templates and attachment files the
/// account stores, kept in step by every write that changes them.
const ACCOUNT_USAGE: TableDefinition<'_, &str, u64> = TableDefinition::new("account_usage");
/// board id -> bytes of the board's task rows, attachment files and recycle bin, which is what
/// [`board_use_in`] counts as `bytes`.
const BOARD_USAGE: TableDefinition<'_, &str, u64> = TableDefinition::new("board_usage");
/// board id and sequence number -> JSON [`BoardEventRow`]; the board's oldest go past
/// [`MAX_EVENTS_PER_BOARD`], and all of them go with the board.
const BOARD_EVENTS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("board_events");
/// board id -> events written to it in the write transaction that is open, which its commit empties
/// and wakes the waiters of. No committed file holds a row.
const EVENT_WAKEUPS: TableDefinition<'_, &str, u64> = TableDefinition::new("event_wakeups");
/// Notifications keyed by account id and sequence number, each a JSON
/// [`crate::models::NotificationRow`]. The account's oldest go past
/// [`notifications::MAX_NOTIFICATIONS_PER_ACCOUNT`], and all of them go with the account.
const NOTIFICATIONS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("notifications");
/// Schema stamp table; never rename it, or older binaries read the file as unstamped.
const META: TableDefinition<'_, &str, u64> = TableDefinition::new("meta");
/// Key of the stamp in [`META`]; never rename it, or older binaries read the file as unstamped.
const SCHEMA_VERSION_KEY: &str = "schema_version";

/// Schema version this binary reads and writes. Bump it whenever a stored
/// struct or table gains a field or table, so older binaries refuse the
/// newer file instead of dropping the new data on their next save.
pub const SCHEMA_VERSION: u64 = 139;

/// Stored-schema fingerprint per version, oldest first; append one with each
/// bump and never edit a released entry. The schema fingerprint test fails until
/// a new entry is appended.
#[cfg(test)]
const SCHEMA_FINGERPRINTS: [&str; SCHEMA_VERSION as usize] = [
    "d9998454dc068986eed12c06c12d61ae715bac8ff7b5af745cc4ca4219b98ab7",
    "060770c2715c3136209d202e87d67a350eaf9287bdf41a8b76feeb17ffe994f1",
    "c2d6a2a8b3fb29dffb1695e7a5ac7d06541e7edebe8647077777bc7e08f2de78",
    "e11946eab5836edf41f3654e0e50fa920bc2727b5b2474f4fc1a4d3b6960b94e",
    "d719e02af9cafa00e1a908d97ebc652e5b40d7ec2005d75bdadac54276ba9b07",
    "ad1bf8d90656b521fa509f738a77405b0c3bc34df1fe84f88c510464a2b2203b",
    "f367d3069c76ca1bfafb68c18d5a3aa813d14e4f1e18240529ce1dbad7ceccbe",
    "e4d7a00eaf75c6361de746b7e6c2feaa6379088feb999ead65f8dd815352b66e",
    "01694a0326d3b3e140aecc6b2094fd28f078236e7ef915a0a02e1eacb45d429d",
    "eabcf33289e858e89131758230a6967850c2d29e0e20fbf807c13b2a2f36992c",
    "7be40c1ab7474df991632faa0d0785dea7d4ba0dd4b8213322cd0429379fad83",
    "782be9c82faec249c44282a9509aacffabdff8549a5fef3ff371d410e113c4e2",
    "4046c706868d928cf3fb4ec7ce17ee6c369d85e645620a86ab190850578aa435",
    "2a88e9514fb07500cd88c35828302680e45a59fb6631d812d07b70ba482155f6",
    "fe19b7bd59ec3a4cc715ca58876f88626c2a33ff7c3e5a3dc89dafdc5ee25a6b",
    "e44f723b5c0c160d8bc732fd8fee64bdea2c907cf7205f25e1eb796655cb025b",
    "efc976b0fd3a0e28b535f5eaab1a1e73221a7f3a298102611ccc86b193866264",
    "efc976b0fd3a0e28b535f5eaab1a1e73221a7f3a298102611ccc86b193866264",
    "59ef3740dc2610a8f370fe6311af7e100c11efaf95eac6391bb689f921a00fce",
    "1a0785c9ee3d458fffacd9a341aa2a65faa029879aa36305c728366df26aa836",
    "be37bb65b07e6b7fa103f23d56aa7fe635f41bf290c570c294a9fc08c0541997",
    "77cb1ab364361c38cf8ecc2a5ff252b369bcd49f3c7481e0dc54dccf8ad668f0",
    "5e1e939bf88dc6ab68db420648356f2a996be086d7f800fdc0fdeb14806a4634",
    "8c199cc5167624aa228c51abd45c752d25070a48e8755c2223f55318f82241db",
    "bba1a46e45b445b6886e6b52f04138c0af42fc456708f5f6a4665b029aef62cc",
    "2c24806bc2804c2a70523b32e6ce0184e2a00fd07609d1bfbbfd3ca19e23d54b",
    "d24ee0a3a5270e2bd0d35bc122b5cc8410ed3258da47375ee03509798292c92d",
    "8c8f6d4640a2561d2736d02e1bb11eb9f17afac94d732994c71a75b041f759e3",
    "27c6bb5bb24a9ab1990cee91cb195d87697407cc38d4432ec5bc591d732fa132",
    "ff42dc77168394e594bbb56be3a8b9f0866d45f96cc2df534aa2cc1a769bcaf2",
    "2406b717f11428346211c06fcb75193ebfe974ff849599a998d151a0c0a5571f",
    "6df26d15958012140f6aef71d712de0f708da23645f4f8c885b1c41e24002a5a",
    "6a95a4a237d206cccbd679c9ad4de55d4cb487f54196f25ebf09024f0c294931",
    "e7ed3099870242a84d93bbf8c643a80555aebc83b9ad4c1940f24086f3c75dcc",
    "b7f0e74fd81f7a0ab874d5612b13f96e6b44a869fcd97fac49fc1be0d7762569",
    "e365c169a7fff1afa3ef1a9912ded12fcfcb4b640a4766ef8b680fa24deb0e64",
    "009dcd092ac83416d6c1650cae5ea35befb7f8dadcc5661b4599653fc2b55f88",
    "170895c26321c6d9805d8292d04fed137c914e9041294693a70137d92ed0cd7f",
    "f75a9c9915d6d30c0b9c993ac692a4fda73791567e2f9aa5e6141148e0f0bf58",
    "4e1f16f2b36fd538dafa78b67abdd1d5c12604fe05197c96ab704aa012546e60",
    "84022fd6ae049ea9d06a5553e35138162da957d9f3bd8d9eced680b2b4fe8a43",
    "22060e6823907660475897626e746d3db173b03a1ae289189d0bac80dba7f518",
    "9d9039c7758077a04f2148449d03a240efc9e1e3d633d36616162e75d5bba321",
    "0b5be92bc9fe59e49d4d1ca853b70d0d0202facc703ccd2c1320cbabc8697ad8",
    "2ce540a842bd9249b7b1db25e17f46db4c5a5105727824f30ac420364e872b75",
    "757ce6aa7b7c347045a6218e97b4cbd8fd5249c56ddcd3c4cd1944eb33aead37",
    "8cba50eda37aff485e68c7212080d4b38b49bea36208334927f3fd9af718c036",
    "4e1a40189f58839e0e92f8a51bc0115a07240857c74b8bb5d9dffef5af426f49",
    "e2ad6d69293caa30bf33daed53023dc102e27126a581e713d256da0250ebdc22",
    "730d168836090d108d212985fb215b2a4b2db3e52aced650b3c6ff8914565d19",
    "9de708db88e49ffbb1da2c7b25f39f73c69f5c1401dd7604e73699f6b03c87d3",
    "2cb1661e822c7d059b59e6018ad072dee1e5b03236574714b1aa1bbdf7289133",
    "41ef38f21ae22ac033cebb5bdefa2240fd783b10c642a8d1187bcb53962d7937",
    "2e95a79f7700532bed2bf98ad082756690715b2aa950c21bf59c0e1f3520b8cd",
    "dfd39048866caf54730ca8c1bd13904d404f57314bd3cd4e4ac5d764a59bf2b1",
    "26879f4069c114a3dac70192954b9e787d42d63b504f1e1acdca47e1839868cf",
    "e7a53b9d817be858118e1204c0350d7ec3c1de04c6e251227c9f289704cdc4b2",
    "3e6c4600a02a4c61aa6e04a9f2eff3501e8ce6fe084b3560b780cfc87b5af6d7",
    "5a3e907a0bb7f4d27fe1fb58d297b01392e3ce684e5990b93072a616be4a4f97",
    "b7b02fe0140b962c9f01b8e8ee5638102ca0d36d573db17dd75638df5df87e71",
    "4bed9374b31b1c8fcac7f409b776c34eaf93b6757f6795c077ee05570d615f60",
    "36a870e0a7b7c046a30ee5a9b470d7b8bb0817173e2368a62d80711757e92abb",
    "e0b911ec0186f26f2948e7fa29bcadb8dc26cc3f5e190321ca1321f2c5947669",
    "043aa18d87c1fbed7a5e8a135ced106f018c97063e0c551c5aaf1b6b2036a922",
    "aaaf5ff2b9576404c34b111a8ae33bff2eba289b4f2734c014c791f71cfffe36",
    "4f54b1b8694a065153cb08819ff7a974a9090b5974807113d37f1e188d06255d",
    "bcb728397c770bad9fed1da00e67973b338a43e78744ffd93faf21828277eb5e",
    "a3b189a2e52ffed93957495b282579a2df966d0f356324742c99512c4c841158",
    "a3b189a2e52ffed93957495b282579a2df966d0f356324742c99512c4c841158",
    "a3b189a2e52ffed93957495b282579a2df966d0f356324742c99512c4c841158",
    "a3b189a2e52ffed93957495b282579a2df966d0f356324742c99512c4c841158",
    "a32b88150a45da953d15152e7fda8261d01b3d6acdde4fc865ea6e3f6dd7ee74",
    "a32b88150a45da953d15152e7fda8261d01b3d6acdde4fc865ea6e3f6dd7ee74",
    "2f1061ac24004e1c00ef04eff0c1d8fecf32cfbd9f9cd51c098e8a9f4b3d7c1d",
    "2f1061ac24004e1c00ef04eff0c1d8fecf32cfbd9f9cd51c098e8a9f4b3d7c1d",
    "332b9168cd35300e66a5e0a6bed3e8b755406698a9995661fcceaf615e746428",
    "2ede0a454c015ba8cb29d4d975460326645220f6c4751abfa01773ea7d97af62",
    "79781e79136dc13b6cbe973f282c2f0b95c0406748922d77a924bb29f7a41770",
    "e1da24113ea1128afeaace95b5d5cd2e4876bd2b5d04f387dd1119807f4330e5",
    "ddef6d5beb8718c6a99f0f42a1c37ba81b4eec45ec86ffd797cccfb89066835c",
    "8f0a76c629391994f2e71f44847877943e826288031ba9748875ef75810bba01",
    "735ee709d084a3663625557b7e7ba31e2bff2c9e72847f21a133ac4071b36fe8",
    "00c82eb31b386bf84813988f8daf4462e6d9ad3d8ded1250c8ea0a6b801c613b",
    "c4f0a082c10bab22b28d6094c470648980f407c4f5e66ac344589136f56b6856",
    "f3d7f7aed30f557c41f67dd66ed057aa03376248d236e76e6d9b5036812be920",
    "24ee231d8c67c647a37a4e24a3e2e07e91c7ba5c866650736f47709fbce7187d",
    "40c381ec575e90f7c7b249f90ffc5cd57df0a36a4074058d4a840fcaf69e01ed",
    "62fd2fa52d85a62be89a86e55f30d7376e60b169cf04f5b86ddfdd00d1d2030b",
    "fe82c030edb6636bdbb41d42b57bc159caa5110cf870a05b5669f1c15e9ef454",
    "fe82c030edb6636bdbb41d42b57bc159caa5110cf870a05b5669f1c15e9ef454",
    "85fcffcce6c320cfe75fa9430345995d95f36b96cae143314bb5c3d6501999c8",
    "b8ee38bfa29f6aec24252d7f8440cbfbdb8cfe2f26e1b3243f898d7c0eaed996",
    "b8ee38bfa29f6aec24252d7f8440cbfbdb8cfe2f26e1b3243f898d7c0eaed996",
    "35f8c1333a5e1f3d3d0cee103fc3eeddce808a8543a8dad43b60448ef926eccd",
    "79a5f8988a4826ad121f959dfd9ea54a6c916d2e61bbcaaaf950ae7a5056a1e8",
    "063a2fd6eedd4e0ed6668abad6b667fad127e276471373236394498472608931",
    "063a2fd6eedd4e0ed6668abad6b667fad127e276471373236394498472608931",
    "eaac544be40a5d410f1632174778e53117f2d14e4dca989f74f8c03c2a3725b1",
    "eaac544be40a5d410f1632174778e53117f2d14e4dca989f74f8c03c2a3725b1",
    "ad607eecc9bfd4378aa3275b34fecafbd70ca520cc3bad5c32b3ad930b9006d6",
    "33f036c3ff0c265822716200837fcc5a5b7be51ce19a93b65e7917944c7b02c7",
    "0dac7123577b4c73909eb74869e163d9295e65bf2a9605edab08ba5e998f6567",
    "0dac7123577b4c73909eb74869e163d9295e65bf2a9605edab08ba5e998f6567",
    "7e004966f9f194d6a57a423bf599de2009c88480e47e83ab9b4b5b95a42baee0",
    "df8f3a6bd89ff9b4e14c327593619a59018cae7f01e7c340a76df8abafef9136",
    "d0552de4baac93898bf137ad20f80d2b9944491958fd33d597a3192a34ef5054",
    "ca0a21c7cba93d0cfad5e4875aa60c1c4e67dfae585294b86551f13283634611",
    "75b46749080be5bf2e1be918dd52c99e4575a9d0db3e2937b5c0a72aceb1cfc2",
    "9cf5427c8ebec465dc93a6550aaa57fb6d356bdb7fe098f3e8947329b75556fc",
    "99d26b663a9550816bba126f857f8004360699092c490ce4f80ab8088f8da194",
    "dbf26c26240559393b0712ecea5716c093efa152f679f2deae7afb757555f3ce",
    "a27c836130bc236252cf51bcf2a475edb0b335c82925ee04392af8b6c81d0fd4",
    "fd6a6029708218793f7c60a32867ed911f31316b30237df3384db51fa9d929af",
    "e1bc759831a89cbf4724808ecab3a3fa29fb658e76a1ce2c94b0b14e36c03a11",
    "931d7a2fd92f1f57751c8696e24d02b9c554e497131e002f51913f1a21996a27",
    "f8ae44e8c54675967339107525f96aca76dae471ca1bb0a352376f36fc188a21",
    "37b980d5a737679a3561da268a2a3353011b08f8e902440170b87e9dfcb57c14",
    "c18d2925720744a1232af99c08129709dd5baef487e8cb52e29cef1450494997",
    "6578ce10eff738375d8525f7f8d506273e26baa905eaf154c9a157226d31afcf",
    "f7de77c3d7ac74afc996fe8f244110f694b668accbb2253f882b6e178062e3e1",
    "54fea42d1edaa0614474ddd752aa9917038a43777a193e02b1588dd8ca819a6f",
    "192a42681a385d77e68a5ec30d01cd992122d2da77a88ac5e1739d893d1d64f8",
    "a43db864950b614d9e90ff00c69cb813394fdffcd13f6f8c6756442cb713a758",
    "eac525e6afa3346a52a5b076ce246b15c0687992b61a85e092b239a480d03633",
    "653d861b1567a5cfc57148e5f7f68e21b2252729660ae0ee815267b48544ad68",
    "74d0c6fef35d4f0898d0c2661659f05b51ab9c5532d74500cfe439d761415c60",
    "12e08aa82ce7d926c63f395df55501312f95d8c39e51bee370686639d40469cf",
    "b944e88708292db6c55af3591136dcc57a04db92a7462e7192d390d9392a0d9a",
    "b944e88708292db6c55af3591136dcc57a04db92a7462e7192d390d9392a0d9a",
    "b0f70f6c4e5e883513b1a772242f23e401696935434d41ad4652f5bf06054eae",
    "b0f70f6c4e5e883513b1a772242f23e401696935434d41ad4652f5bf06054eae",
    "37140c9c521b8b10bc28a9d30fb2c21c3c3d26d7a68d38afbc44968b21b37a8d",
    "577b8a7a58d570f25aabec2a1365bac8e56f8dfdf2ac44d3d223334457a105cf",
    "3fcc2be4a3090d3f615a4b943a59e0b098a373124136247dbad4a3d869e68563",
    "551f049361290f07acee2f02186829a7d5eda0c3804dc000ff991a57330651b0",
    "551f049361290f07acee2f02186829a7d5eda0c3804dc000ff991a57330651b0",
    "187369e8cb865a68bb92bedb067b7aeaa38e157c2776809efb984340909499ec",
    "7543af5ea54d99f8dda819b8eeb65061e8a488608324bbec9adf43f136c49138",
    "3263e1cb6016b58296761346c06bb7b838e5dba1dce2fdc808bbf3a7c0264344",
];

/// Refusal to open a file stamped by a newer binary.
#[derive(Clone, Debug)]
pub struct SchemaTooNew {
    pub path: String,
    pub found: u64,
    pub supported: u64,
    /// The file was left by a crash, so redb ran its crash repair on it.
    pub repaired: bool,
}

impl std::fmt::Display for SchemaTooNew {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "database {} has schema version {}, but this pomb binary supports up to \
             schema version {}; refusing to open it so its newer data is not dropped. \
             Restore a backup taken before the upgrade, or upgrade pomb.",
            self.path, self.found, self.supported
        )?;
        if self.repaired {
            write!(
                f,
                " The file was not closed cleanly, so redb repaired its allocator state \
                 while opening it; no application data was written."
            )?;
        }
        Ok(())
    }
}

impl std::error::Error for SchemaTooNew {}

/// Reads the stamp; `None` for a file that predates the `meta` table.
fn read_schema_version(db: &impl ReadableDatabase) -> DbResult<Option<u64>> {
    read_stamp(
        &db.begin_read()
            .context("Failed to begin the read transaction")?,
    )
}

/// Reads the stamp through an open read transaction.
fn read_stamp(txn: &ReadTransaction) -> DbResult<Option<u64>> {
    let tbl = match txn.open_table(META) {
        Ok(tbl) => tbl,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    Ok(tbl
        .get(SCHEMA_VERSION_KEY)
        .context("Failed to read the schema version")?
        .map(|guard| guard.value()))
}

/// Fails with [`SchemaTooNew`] when `found` is newer than this binary.
fn refuse_newer(path: &str, found: Option<u64>, repaired: bool) -> DbResult<()> {
    match found {
        Some(found) if found > SCHEMA_VERSION => Err(Box::new(SchemaTooNew {
            path: path.to_string(),
            found,
            supported: SCHEMA_VERSION,
            repaired,
        })),
        _ => Ok(()),
    }
}

/// Returns the first `T` in the chain that starts at `error`, which a context wrapper leaves
/// reachable through its source.
#[must_use]
pub(crate) fn in_chain<'a, T: Error + 'static>(error: &'a (dyn Error + 'static)) -> Option<&'a T> {
    std::iter::successors(Some(error), |&link| link.source())
        .find_map(|link| link.downcast_ref::<T>())
}

/// Prefixes `err` with the database path, leaving a [`SchemaTooNew`] as it is since it names the
/// path already.
fn name_database(path: &str, err: Box<dyn Error>) -> Box<dyn Error> {
    let chain: &(dyn Error + 'static) = &*err;
    if let Some(refusal) = in_chain::<SchemaTooNew>(chain) {
        return Box::new(refusal.clone());
    }
    let detail = std::iter::successors(Some(chain), |&link| link.source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ");
    format!("database {path}: {detail}").into()
}

/// Refuses a cleanly closed newer file without opening it writable, so the
/// refusal leaves it byte-identical. Returns true when the file needs
/// redb's crash repair, which only a writable open performs.
fn preflight_schema_version(path: &str) -> DbResult<bool> {
    if !Path::new(path).exists() {
        return Ok(false);
    }
    match redb::ReadOnlyDatabase::open(path) {
        Ok(db) => refuse_newer(
            path,
            read_schema_version(&db).context("Failed to check the schema version")?,
            false,
        )
        .map(|()| false),
        Err(redb::DatabaseError::RepairAborted) => Ok(true),
        Err(_) => Ok(false),
    }
}

/// Gives the free pages of the database file at `path` back to the file system, so a file that
/// grew past the size limit shrinks once data is deleted, and logs its size before and after. A
/// failed compaction is logged and leaves the file as it was.
fn compact(db: &mut Store, path: &str) {
    let size = || std::fs::metadata(path).map_or(0, |meta| meta.len()) as f64 / MIB as f64;
    let before = size();
    match db.compact() {
        Ok(_) => println!(
            "pomb: compacted database {path} from {before:.1} MiB to {:.1} MiB",
            size()
        ),
        Err(error) => eprintln!("pomb: could not compact database {path}: {error}"),
    }
}

/// Brings a file stamped `from` (`None`: unstamped) up to [`SCHEMA_VERSION`].
/// The schema is additive with serde defaults, so most changes need no row rewritten;
/// a non-additive change transforms rows here.
fn upgrade_schema(txn: &WriteTxn<'_>, from: Option<u64>) -> DbResult<()> {
    if from.is_none_or(|version| version < 5) {
        rename_write_scope(txn).context("Failed to rename the write scope")?;
    }
    if from.is_none_or(|version| version < 8) {
        drop_password_hashes(txn).context("Failed to drop the stored password hashes")?;
    }
    if from.is_none_or(|version| version < 10) {
        assign_rows_to_owner(txn, Utc::now().timestamp())
            .context("Failed to assign the rows to the owner")?;
    }
    if from.is_none_or(|version| version < 14) {
        txn_mark_unrecorded_boards_used(txn, Utc::now().timestamp())
            .context("Failed to mark the unrecorded boards as used")?;
    }
    if from.is_none_or(|version| version < 15) {
        split_template_snapshots(txn).context("Failed to split the template snapshots")?;
        txn_recount_usage(txn).context("Failed to recount the usage")?;
    }
    if from.is_none_or(|version| version < 16) {
        txn_reindex_entries(txn).context("Failed to reindex the entries")?;
        txn_reindex_passkeys(txn).context("Failed to reindex the passkeys")?;
        txn_reindex_feed_tokens(txn).context("Failed to reindex the feed tokens")?;
    }
    if from.is_none_or(|version| version < 18) {
        txn.open_table(SESSIONS)
            .context("Failed to open the sessions table")?
            .retain(|_, _| false)
            .context("Failed to clear the sessions table")?;
    }
    if from.is_none_or(|version| version < 23) {
        rename_column_stamp(txn).context("Failed to rename the column stamp")?;
        txn_reindex_device_expiry(txn).context("Failed to reindex the device expiry")?;
    }
    if from.is_none_or(|version| version < 19) {
        stamp_column_entry(txn).context("Failed to stamp the column entry")?;
        txn_recount_usage(txn).context("Failed to recount the usage")?;
    }
    if from.is_none_or(|version| version < 20) {
        txn_reindex_credentials(txn).context("Failed to reindex the credentials")?;
        txn_reindex_tokens(txn).context("Failed to reindex the tokens")?;
        txn_reindex_sessions(txn).context("Failed to reindex the sessions")?;
        txn_reindex_devices(txn).context("Failed to reindex the devices")?;
    }
    if from.is_none_or(|version| version < 22) {
        txn_reindex_token_keys(txn).context("Failed to reindex the token keys")?;
        txn_reindex_device_codes(txn).context("Failed to reindex the device codes")?;
    }
    if from.is_none_or(|version| version < 27) {
        grant_scope_permissions(txn).context("Failed to grant the scope permissions")?;
    }
    if from.is_none_or(|version| version < 62) {
        split_write_permissions(txn).context("Failed to split the write permissions")?;
    }
    if from.is_none_or(|version| version < 88) {
        split_settings_reads(txn, &TOKEN_TABLES).context("Failed to split the settings reads")?;
    }
    let mut added = Vec::new();
    if from.is_none_or(|version| version < 41) {
        added.extend([
            Permission::TasksBin,
            Permission::LabelsManage,
            Permission::EpicsManage,
            Permission::InboundManage,
        ]);
    } else if from.is_some_and(|version| version < 51) {
        added.extend([
            Permission::LabelsManage,
            Permission::EpicsManage,
            Permission::InboundManage,
        ]);
    } else if from.is_some_and(|version| version < 58) {
        added.extend([Permission::EpicsManage, Permission::InboundManage]);
    } else if from.is_some_and(|version| version < 59) {
        added.push(Permission::InboundManage);
    }
    if from.is_none_or(|version| version < 70) {
        added.push(Permission::SubtasksDelete);
    }
    if from.is_none_or(|version| version < 78) {
        added.push(Permission::SeatsManage);
    }
    if from.is_none_or(|version| version < 80) {
        added.push(Permission::SeatsTake);
    }
    if from.is_none_or(|version| version < 86) {
        added.push(Permission::OutcomesEditLocked);
    }
    if !added.is_empty() {
        grant_added_permissions(txn, &added).context("Failed to grant the added permissions")?;
    }
    if from.is_none_or(|version| version < 58) {
        mark_parents_as_epics(txn).context("Failed to mark the parents as epics")?;
        txn_recount_usage(txn).context("Failed to recount the usage")?;
    }
    if from.is_none_or(|version| version < 67) {
        txn_reindex_role_tokens(txn).context("Failed to reindex the role tokens")?;
    }
    if from.is_none_or(|version| version < 69) {
        grant_standard_roles_boards_read(txn)
            .context("Failed to grant the boards read permission to the standard roles")?;
    }
    if from.is_none_or(|version| version < 71) {
        fit_lead_role(txn).context("Failed to fit the lead role")?;
    }
    if from.is_none_or(|version| version < 73) {
        widen_lead_role(txn).context("Failed to widen the lead role")?;
    }
    if from.is_none_or(|version| version < 74) {
        assign_task_owners(txn).context("Failed to assign the task owners")?;
    }
    if from.is_none_or(|version| version < 75) {
        seed_standard_roles(txn).context("Failed to seed the standard roles")?;
    }
    if from.is_none_or(|version| version < 78) {
        grant_lead_role_seats_manage(txn)
            .context("Failed to grant the seats manage permission to the lead role")?;
    }
    if from.is_none_or(|version| version < 79) {
        assign_column_stages(txn).context("Failed to assign the column stages")?;
        txn_recount_usage(txn).context("Failed to recount the usage")?;
    }
    if from.is_none_or(|version| version < 80) {
        grant_standard_roles_seats_take(txn)
            .context("Failed to grant the seats take permission to the standard roles")?;
    }
    if from.is_none_or(|version| version < 81) {
        assign_role_keys(txn).context("Failed to assign the role keys")?;
    }
    if from.is_none_or(|version| version < 88) {
        split_settings_reads(txn, &[AGENT_ROLES]).context("Failed to split the settings reads")?;
    }
    if from.is_none_or(|version| version < 90) {
        grant_webhooks_manage(txn).context("Failed to grant the webhooks manage permission")?;
    }
    if from.is_none_or(|version| version < 93) {
        grant_links_delete(txn).context("Failed to grant the links delete permission")?;
    }
    if from.is_none_or(|version| version < 97) {
        raise_default_rate_limits(txn).context("Failed to raise the default rate limits")?;
    }
    if from.is_none_or(|version| version < 99) {
        grant_lead_role_links_delete(txn)
            .context("Failed to grant the links delete permission to the lead role")?;
    }
    if from.is_none_or(|version| version < 103) {
        txn_reindex_entries(txn).context("Failed to reindex the entries")?;
    }
    if from.is_none_or(|version| version < 104) {
        txn_recount_board_usage(txn).context("Failed to recount the board usage")?;
    }
    if from.is_none_or(|version| version < 106) {
        grant_lead_decide_locked(txn)
            .context("Failed to grant the decide locked permission to the lead role")?;
    }
    if from.is_none_or(|version| version < 109) {
        txn_index_outbox_by_due(txn).context("Failed to index the outbox by due time")?;
    }
    if from.is_none_or(|version| version < 113) {
        txn_reindex_token_names(txn).context("Failed to reindex the token names")?;
    }
    if from.is_none_or(|version| version < 120) {
        txn_recount_usage(txn).context("Failed to recount the usage")?;
    }
    if from.is_none_or(|version| version < 129) {
        grant_lead_role_epics_manage(txn)
            .context("Failed to grant the epics manage permission to the lead role")?;
    }
    if from.is_none_or(|version| version < 131) {
        close_finished_epics_in_done(txn).context("Failed to close the finished epics")?;
        txn_recount_usage(txn).context("Failed to recount the usage")?;
    }
    if from.is_none_or(|version| version < 135) {
        watch_tasks_of_old_board_owner_members(txn)
            .context("Failed to watch the tasks of the old board owner members")?;
    }
    if from.is_none_or(|version| version < 136) {
        txn_recount_usage(txn).context("Failed to recount the usage")?;
    }
    if from.is_none_or(|version| version < 138) {
        mark_mailed_tasks(txn).context("Failed to mark the mailed tasks")?;
    }
    Ok(())
}

/// Marks each stored task, binned ones included, whose history still holds a `created` event by
/// the mail actor as made by mail. A task whose history lost that event stays unmarked.
fn mark_mailed_tasks(txn: &WriteTxn<'_>) -> DbResult<()> {
    rewrite_rows(txn, TASKS, mark_if_mailed).context("Failed to rewrite the tasks")?;
    rewrite_rows(txn, BIN, |_, bin| {
        bin.get_mut("task")
            .and_then(serde_json::Value::as_object_mut)
            .is_some_and(|task| mark_if_mailed("", task))
    })
    .context("Failed to rewrite the binned tasks")
}

/// Sets `by_mail` on `task` when its history holds a `created` event by the mail actor, and
/// reports whether it changed the row.
fn mark_if_mailed(_: &str, task: &mut JsonObject) -> bool {
    let mailed = task
        .get("history")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|events| {
            events.iter().any(|event| {
                event.get("kind").and_then(serde_json::Value::as_str)
                    == Some(HistoryKind::Created.as_str())
                    && event.get("actor").and_then(serde_json::Value::as_str) == Some(EMAIL_ACTOR)
            })
        });
    if !mailed || task.get("by_mail").and_then(serde_json::Value::as_bool) == Some(true) {
        return false;
    }
    task.insert("by_mail".to_string(), serde_json::Value::from(true));
    true
}

/// Replaces each stored rate limit that still holds its old default with the raised default, and
/// leaves `ip_per_minute` and any value the admin changed as it is.
fn raise_default_rate_limits(txn: &WriteTxn<'_>) -> DbResult<()> {
    let raised = [
        ("token_burst", 100, RateLimits::DEFAULT_TOKEN_BURST),
        ("token_per_second", 20, RateLimits::DEFAULT_TOKEN_PER_SECOND),
        ("account_burst", 500, RateLimits::DEFAULT_ACCOUNT_BURST),
        (
            "account_per_second",
            100,
            RateLimits::DEFAULT_ACCOUNT_PER_SECOND,
        ),
    ];
    rewrite_rows(txn, SETTINGS, |key, settings| {
        if key != INSTANCE_SETTINGS_KEY {
            return false;
        }
        let Some(limits) = settings
            .get_mut("limits")
            .and_then(serde_json::Value::as_object_mut)
        else {
            return false;
        };
        let mut changed = false;
        for (name, old, new) in raised {
            if limits.get(name).and_then(serde_json::Value::as_u64) == Some(old) {
                limits.insert(name.to_string(), serde_json::json!(new));
                changed = true;
            }
        }
        changed
    })
}

/// Gives `webhooks.manage` to every stored token and device request that holds every other
/// permission of the admin preset, so the admin tokens made before it joined the preset work
/// again. A token short of any other admin permission keeps its set.
fn grant_webhooks_manage(txn: &WriteTxn<'_>) -> DbResult<()> {
    let mut rest = Preset::Admin.permissions();
    rest.remove(&Permission::WebhooksManage);
    for table in TOKEN_TABLES {
        rewrite_rows(txn, table, |_, row| {
            let Some(mut held) = row
                .get("permissions")
                .cloned()
                .and_then(|value| serde_json::from_value::<BTreeSet<Permission>>(value).ok())
            else {
                return false;
            };
            if !rest.is_subset(&held) || !held.insert(Permission::WebhooksManage) {
                return false;
            }
            let Ok(granted) = serde_json::to_value(held) else {
                return false;
            };
            row.insert("permissions".to_string(), granted);
            true
        })
        .context("Failed to rewrite the token rows")?;
    }
    Ok(())
}

/// Gives `links.delete` to every stored token and device request issued as a lead role, and to
/// every one that holds exactly the lead preset without it, so the lead tokens made before it
/// joined the preset work again. A token with any other set keeps it.
fn grant_links_delete(txn: &WriteTxn<'_>) -> DbResult<()> {
    let mut old = Preset::Lead.permissions();
    old.remove(&Permission::LinksDelete);
    let lead_key = serde_json::json!(StandardKey::Lead);
    let mut lead_roles = BTreeSet::new();
    rewrite_rows(txn, AGENT_ROLES, |id, role| {
        if role.get("standard") == Some(&lead_key) {
            lead_roles.insert(id.to_owned());
        }
        false
    })
    .context("Failed to read the lead roles")?;
    for table in TOKEN_TABLES {
        rewrite_rows(txn, table, |_, row| {
            let Some(mut held) = row
                .get("permissions")
                .cloned()
                .and_then(|value| serde_json::from_value::<BTreeSet<Permission>>(value).ok())
            else {
                return false;
            };
            let lead_role = row
                .get("role_id")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|id| lead_roles.contains(id));
            if !(lead_role || held == old) || !held.insert(Permission::LinksDelete) {
                return false;
            }
            let Ok(granted) = serde_json::to_value(held) else {
                return false;
            };
            row.insert("permissions".to_string(), granted);
            true
        })
        .context("Failed to rewrite the token rows")?;
    }
    Ok(())
}

/// Adds `links.delete` to each stored role whose standard key is lead and whose permissions are
/// exactly the lead standard role without it, and leaves any other role as the owner set it.
fn grant_lead_role_links_delete(txn: &WriteTxn<'_>) -> DbResult<()> {
    let added = Permission::LinksDelete.name();
    let lead_key = serde_json::json!(StandardKey::Lead);
    let old: BTreeSet<&str> = STANDARD_ROLES
        .iter()
        .filter(|standard| standard.key == StandardKey::Lead)
        .flat_map(|standard| standard.permissions())
        .map(Permission::name)
        .filter(|name| {
            *name != added
                && *name != Permission::CommentsDecideLocked.name()
                && *name != Permission::EpicsManage.name()
        })
        .collect();
    rewrite_rows(txn, AGENT_ROLES, |_, role| {
        if role.get("standard") != Some(&lead_key) {
            return false;
        }
        let Some(held) = role
            .get_mut("permissions")
            .and_then(serde_json::Value::as_array_mut)
        else {
            return false;
        };
        let names: BTreeSet<&str> = held.iter().filter_map(serde_json::Value::as_str).collect();
        if names != old || names.len() != held.len() {
            return false;
        }
        held.push(serde_json::Value::from(added));
        true
    })
}

/// Adds `epics.manage` to each stored role whose standard key is lead and whose permissions are
/// exactly the lead standard role without it, and leaves any other role as the owner set it.
fn grant_lead_role_epics_manage(txn: &WriteTxn<'_>) -> DbResult<()> {
    let added = Permission::EpicsManage.name();
    let lead_key = serde_json::json!(StandardKey::Lead);
    let old: BTreeSet<&str> = STANDARD_ROLES
        .iter()
        .filter(|standard| standard.key == StandardKey::Lead)
        .flat_map(|standard| standard.permissions())
        .map(Permission::name)
        .filter(|name| *name != added)
        .collect();
    rewrite_rows(txn, AGENT_ROLES, |_, role| {
        if role.get("standard") != Some(&lead_key) {
            return false;
        }
        let Some(held) = role
            .get_mut("permissions")
            .and_then(serde_json::Value::as_array_mut)
        else {
            return false;
        };
        let names: BTreeSet<&str> = held.iter().filter_map(serde_json::Value::as_str).collect();
        if names != old || names.len() != held.len() {
            return false;
        }
        held.push(serde_json::Value::from(added));
        true
    })
}

/// Adds `comments.decide_locked` to each stored role whose standard key is lead and whose
/// permissions are exactly the lead standard role without it, and to every stored token and device
/// request issued as one of those roles. A role the owner edited and its tokens keep their sets.
fn grant_lead_decide_locked(txn: &WriteTxn<'_>) -> DbResult<()> {
    // Find the lead set as it stood before the new permission
    let added = Permission::CommentsDecideLocked.name();
    let lead_key = serde_json::json!(StandardKey::Lead);
    let old: BTreeSet<&str> = STANDARD_ROLES
        .iter()
        .filter(|standard| standard.key == StandardKey::Lead)
        .flat_map(|standard| standard.permissions())
        .map(Permission::name)
        .filter(|name| *name != added && *name != Permission::EpicsManage.name())
        .collect();

    // Grant it to each lead role that still holds exactly that set
    let mut granted_roles = BTreeSet::new();
    rewrite_rows(txn, AGENT_ROLES, |id, role| {
        if role.get("standard") != Some(&lead_key) {
            return false;
        }
        let Some(held) = role
            .get_mut("permissions")
            .and_then(serde_json::Value::as_array_mut)
        else {
            return false;
        };
        let names: BTreeSet<&str> = held.iter().filter_map(serde_json::Value::as_str).collect();
        if names != old || names.len() != held.len() {
            return false;
        }
        held.push(serde_json::Value::from(added));
        granted_roles.insert(id.to_owned());
        true
    })
    .context("Failed to rewrite the lead roles")?;

    // Grant it to the root tokens and device requests issued as those roles
    for table in TOKEN_TABLES {
        rewrite_rows(txn, table, |_, row| {
            let issued_as_granted_role =
                row.get("parent_id").is_none_or(serde_json::Value::is_null)
                    && row
                        .get("role_id")
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|id| granted_roles.contains(id));
            let Some(held) = row
                .get_mut("permissions")
                .and_then(serde_json::Value::as_array_mut)
            else {
                return false;
            };
            if !issued_as_granted_role || held.iter().any(|name| name == added) {
                return false;
            }
            held.push(serde_json::Value::from(added));
            true
        })
        .context("Failed to rewrite the token rows")?;
    }
    Ok(())
}

/// The tables whose rows hold a permission set a token acts with.
const TOKEN_TABLES: [Rows; 3] = [API_TOKENS, SUSPENDED_TOKENS, DEVICE_AUTHS];

/// The permissions split out of `settings.read` in version 88.
const SETTINGS_READ_SPLIT: [Permission; 2] = [Permission::RolesRead, Permission::NotificationsRead];

/// Gives every row of `tables` that holds `settings.read` the permissions split out of it, so
/// no stored token or role loses a read.
fn split_settings_reads(txn: &WriteTxn<'_>, tables: &[Rows]) -> DbResult<()> {
    for &table in tables {
        rewrite_rows(txn, table, |_, row| {
            let Some(held) = row
                .get_mut("permissions")
                .and_then(serde_json::Value::as_array_mut)
            else {
                return false;
            };
            if !held
                .iter()
                .any(|name| *name == Permission::SettingsRead.name())
            {
                return false;
            }
            let mut changed = false;
            for permission in SETTINGS_READ_SPLIT {
                let name = serde_json::Value::from(permission.name());
                if !held.contains(&name) {
                    held.push(name);
                    changed = true;
                }
            }
            changed
        })
        .context("Failed to rewrite the rows holding the settings read permission")?;
    }
    Ok(())
}

/// Sets the standard key of each stored role whose name is a standard role's and that was made in
/// one transaction with another standard-named role of its account, as the seeded roles are. A
/// lone standard-named role is a custom one and keeps no key.
fn assign_role_keys(txn: &WriteTxn<'_>) -> DbResult<()> {
    let mut named: BTreeMap<(String, i64), BTreeSet<String>> = BTreeMap::new();
    for role in rows_in::<AgentRoleRow, _>(
        &txn.open_table(AGENT_ROLES)
            .context("Failed to open the agent roles table")?,
    )
    .context("Failed to read the agent roles")?
    {
        if STANDARD_ROLES
            .iter()
            .any(|standard| standard.name == role.name)
        {
            named
                .entry((role.account_id, role.created_at))
                .or_default()
                .insert(role.name);
        }
    }
    let batches: BTreeSet<(String, i64)> = named
        .into_iter()
        .filter(|(_, names)| names.len() >= 2)
        .map(|(batch, _)| batch)
        .collect();
    rewrite_rows(txn, AGENT_ROLES, |_, role| {
        let account = role.get("account_id").and_then(serde_json::Value::as_str);
        let created = role.get("created_at").and_then(serde_json::Value::as_i64);
        let (Some(account), Some(created)) = (account, created) else {
            return false;
        };
        if !batches.contains(&(account.to_owned(), created)) {
            return false;
        }
        let key = role
            .get("name")
            .and_then(serde_json::Value::as_str)
            .and_then(|name| STANDARD_ROLES.iter().find(|standard| standard.name == name))
            .map(|standard| standard.key);
        let Some(key) = key else {
            return false;
        };
        role.insert("standard".to_string(), serde_json::json!(key));
        true
    })
}

/// Sets each stored column's stage from its current name.
fn assign_column_stages(txn: &WriteTxn<'_>) -> DbResult<()> {
    rewrite_rows(txn, COLUMNS, |_, column| {
        let stage = column
            .get("name")
            .and_then(serde_json::Value::as_str)
            .and_then(ColumnStage::from_legacy_name);
        let Some(stage) = stage else {
            return false;
        };
        column.insert("stage".to_string(), serde_json::json!(stage));
        true
    })
}

/// Adds `added` to each stored role whose name pairs with a set in `old` and whose permissions are
/// exactly that set, and leaves any other role as the owner set it.
fn grant_permission(
    txn: &WriteTxn<'_>,
    added: Permission,
    old: &[(&str, BTreeSet<&str>)],
) -> DbResult<()> {
    let added = added.name();
    rewrite_rows(txn, AGENT_ROLES, |_, role| {
        let Some(name) = role.get("name").and_then(serde_json::Value::as_str) else {
            return false;
        };
        let Some((_, expected)) = old.iter().find(|(standard, _)| *standard == name) else {
            return false;
        };
        let Some(held) = role
            .get_mut("permissions")
            .and_then(serde_json::Value::as_array_mut)
        else {
            return false;
        };
        let names: BTreeSet<&str> = held.iter().filter_map(serde_json::Value::as_str).collect();
        if names != *expected || names.len() != held.len() {
            return false;
        }
        held.push(serde_json::Value::from(added));
        true
    })
}

/// The five permissions every standard role held in version 79.
const STANDARD_ROLE_BASE_V79: [&str; 5] = [
    "boards.read",
    "tasks.read",
    "comments.read",
    "attachments.read",
    "comments.write",
];

/// The permissions the reviewer standard role held in version 79.
#[must_use]
fn reviewer_role_v79() -> BTreeSet<&'static str> {
    STANDARD_ROLE_BASE_V79
        .into_iter()
        .chain(["tasks.claim", "tasks.move"])
        .collect()
}

/// The permissions the verifier standard role held in version 79.
#[must_use]
fn verifier_role_v79() -> BTreeSet<&'static str> {
    let mut held = reviewer_role_v79();
    held.insert(Permission::SubtasksCheck.name());
    held
}

/// The permissions the lead standard role held in version 77.
#[must_use]
fn lead_role_v77() -> BTreeSet<&'static str> {
    LEAD_ROLE_V72
        .into_iter()
        .chain(LEAD_ROLE_V73_ADDED.map(Permission::name))
        .collect()
}

/// The permissions the lead standard role held in version 79.
#[must_use]
fn lead_role_v79() -> BTreeSet<&'static str> {
    let mut held = lead_role_v77();
    held.insert(Permission::SeatsManage.name());
    held
}

/// Adds `seats.manage` to each stored role named `lead` whose permissions are exactly the lead
/// standard role of version 77, and leaves any other lead role as the owner set it.
fn grant_lead_role_seats_manage(txn: &WriteTxn<'_>) -> DbResult<()> {
    grant_permission(txn, Permission::SeatsManage, &[("lead", lead_role_v77())])
}

/// Adds `seats.take` to each stored role named `reviewer`, `verifier` or `lead` whose permissions
/// are exactly that standard role of version 79, and leaves any other role as the owner set it.
fn grant_standard_roles_seats_take(txn: &WriteTxn<'_>) -> DbResult<()> {
    let old = [
        ("reviewer", reviewer_role_v79()),
        ("verifier", verifier_role_v79()),
        ("lead", lead_role_v79()),
    ];
    grant_permission(txn, Permission::SeatsTake, &old)
}

/// Gives each account that holds no agent role the standard roles.
fn seed_standard_roles(txn: &WriteTxn<'_>) -> DbResult<()> {
    let users: Vec<UserRow> = rows_in(
        &txn.open_table(USERS)
            .context("Failed to open the users table")?,
    )
    .context("Failed to read the users")?;
    for user in users {
        txn_seed_standard_roles(txn, &user.id).context("Failed to seed the standard roles")?;
    }
    Ok(())
}

/// The permissions the lead standard role held in version 72.
const LEAD_ROLE_V72: [&str; 17] = [
    "boards.read",
    "tasks.read",
    "comments.read",
    "attachments.read",
    "comments.write",
    "tasks.create",
    "tasks.edit",
    "tasks.move",
    "tasks.claim",
    "tasks.bin",
    "subtasks.edit",
    "subtasks.delete",
    "links.write",
    "columns.edit",
    "settings.read",
    "tokens.issue",
    "roles.grant",
];

/// The permissions the lead standard role gained in version 73.
const LEAD_ROLE_V73_ADDED: [Permission; 4] = [
    Permission::SubtasksCheck,
    Permission::LabelsManage,
    Permission::AttachmentsWrite,
    Permission::TimeWrite,
];

/// Adds [`LEAD_ROLE_V73_ADDED`] to each stored role named `lead` whose permissions are exactly
/// [`LEAD_ROLE_V72`], and leaves any other lead role as the owner set it.
fn widen_lead_role(txn: &WriteTxn<'_>) -> DbResult<()> {
    let old = BTreeSet::from(LEAD_ROLE_V72);
    rewrite_rows(txn, AGENT_ROLES, |_, role| {
        if role.get("name").and_then(serde_json::Value::as_str) != Some("lead") {
            return false;
        }
        let Some(held) = role
            .get_mut("permissions")
            .and_then(serde_json::Value::as_array_mut)
        else {
            return false;
        };
        let names: BTreeSet<&str> = held.iter().filter_map(serde_json::Value::as_str).collect();
        if names != old || names.len() != held.len() {
            return false;
        }
        held.extend(
            LEAD_ROLE_V73_ADDED
                .iter()
                .map(|permission| serde_json::Value::from(permission.name())),
        );
        true
    })
}

/// Sets the stored role named `lead` to exactly the permissions of the lead standard role.
fn fit_lead_role(txn: &WriteTxn<'_>) -> DbResult<()> {
    let fitted: Vec<serde_json::Value> = STANDARD_ROLES
        .iter()
        .filter(|standard| standard.name == "lead")
        .flat_map(|standard| standard.permissions())
        .map(|permission| serde_json::Value::from(permission.name()))
        .collect();
    rewrite_rows(txn, AGENT_ROLES, |_, role| {
        if role.get("name").and_then(serde_json::Value::as_str) != Some("lead") {
            return false;
        }
        let Some(held) = role.get_mut("permissions") else {
            return false;
        };
        let fitted = serde_json::Value::Array(fitted.clone());
        if *held == fitted {
            return false;
        }
        *held = fitted;
        true
    })
}

/// Gives every stored role that bears a standard name `boards.read`, which the base of the standard
/// roles gained.
fn grant_standard_roles_boards_read(txn: &WriteTxn<'_>) -> DbResult<()> {
    let added = serde_json::Value::from(Permission::BoardsRead.name());
    rewrite_rows(txn, AGENT_ROLES, |_, role| {
        let standard = role
            .get("name")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|name| STANDARD_ROLES.iter().any(|standard| standard.name == name));
        let Some(held) = role
            .get_mut("permissions")
            .and_then(serde_json::Value::as_array_mut)
        else {
            return false;
        };
        if !standard || held.contains(&added) {
            return false;
        }
        held.push(added.clone());
        true
    })
}

/// The permissions a stored `tasks.write` and `subtasks.write` split into.
const SPLIT_WRITES: [(&str, &[Permission]); 2] = [
    (
        "tasks.write",
        &[
            Permission::TasksCreate,
            Permission::TasksEdit,
            Permission::TasksMove,
            Permission::TasksClaim,
        ],
    ),
    (
        "subtasks.write",
        &[Permission::SubtasksEdit, Permission::SubtasksCheck],
    ),
];

/// Replaces `tasks.write` and `subtasks.write` in every token and device request with the
/// permissions they split into, which keeps every ability each had.
fn split_write_permissions(txn: &WriteTxn<'_>) -> DbResult<()> {
    for table in [API_TOKENS, SUSPENDED_TOKENS, DEVICE_AUTHS] {
        rewrite_rows(txn, table, |_, row| split_writes_in(row))
            .context("Failed to rewrite the token rows")?;
    }
    Ok(())
}

/// Swaps each split permission in `row` for its parts, and reports whether it changed the row.
fn split_writes_in(row: &mut JsonObject) -> bool {
    let Some(held) = row
        .get_mut("permissions")
        .and_then(serde_json::Value::as_array_mut)
    else {
        return false;
    };
    let mut changed = false;
    for (old, parts) in SPLIT_WRITES {
        let Some(at) = held.iter().position(|name| *name == old) else {
            continue;
        };
        held.remove(at);
        for part in parts {
            let name = serde_json::Value::from(part.name());
            if !held.contains(&name) {
                held.push(name);
            }
        }
        changed = true;
    }
    changed
}

/// Sets the kind of every task that is the target of a parent link to epic.
fn mark_parents_as_epics(txn: &WriteTxn<'_>) -> DbResult<()> {
    let mut parents = HashSet::new();
    rewrite_rows(txn, TASKS, |_, task| {
        let links = task.get("links").and_then(serde_json::Value::as_array);
        for link in links.into_iter().flatten() {
            if link.get("kind").and_then(serde_json::Value::as_str) == Some("parent")
                && let Some(target) = link.get("target_id").and_then(serde_json::Value::as_str)
            {
                parents.insert(target.to_string());
            }
        }
        false
    })
    .context("Failed to read the parent links")?;
    rewrite_rows(txn, TASKS, |id, task| {
        if !parents.contains(id) {
            return false;
        }
        task.insert("kind".to_string(), serde_json::Value::from("epic"));
        true
    })
}

/// Closes each stored epic that sits in a Done column and has no child outside a Done column, as
/// a move into Done closes it, and leaves an epic with an open child as it is.
fn close_finished_epics_in_done(txn: &WriteTxn<'_>) -> DbResult<()> {
    // Collect the columns flagged as Done
    let mut done_columns = HashSet::new();
    rewrite_rows(txn, COLUMNS, |id, column| {
        if column.get("is_done").and_then(serde_json::Value::as_bool) == Some(true) {
            done_columns.insert(id.to_string());
        }
        false
    })
    .context("Failed to read the done columns")?;
    let in_done = |task: &JsonObject| {
        task.get("column_id")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|column| done_columns.contains(column))
    };

    // Collect each parent that has a child outside a Done column
    let mut with_open_child = HashSet::new();
    rewrite_rows(txn, TASKS, |_, task| {
        if in_done(task) {
            return false;
        }
        let links = task.get("links").and_then(serde_json::Value::as_array);
        for link in links.into_iter().flatten() {
            if link.get("kind").and_then(serde_json::Value::as_str) == Some("parent")
                && let Some(target) = link.get("target_id").and_then(serde_json::Value::as_str)
            {
                with_open_child.insert(target.to_string());
            }
        }
        false
    })
    .context("Failed to read the parents with an open child")?;

    // Close each open epic in Done that has no open child
    rewrite_rows(txn, TASKS, |id, task| {
        let epic = task.get("kind").and_then(serde_json::Value::as_str) == Some("epic");
        let open = task.get("closed").and_then(serde_json::Value::as_bool) != Some(true);
        if !epic || !open || !in_done(task) || with_open_child.contains(id) {
            return false;
        }
        task.insert("closed".to_string(), serde_json::Value::from(true));
        true
    })
}

/// Gives each stored task, binned ones included, the owner its live claim, responsible actor or
/// first member names.
fn assign_task_owners(txn: &WriteTxn<'_>) -> DbResult<()> {
    let now = Utc::now();
    rewrite_rows(txn, TASKS, |_, task| set_owner_of(task, now))
        .context("Failed to rewrite the task owners")?;
    rewrite_rows(txn, BIN, |_, bin| {
        bin.get_mut("task")
            .and_then(serde_json::Value::as_object_mut)
            .is_some_and(|task| set_owner_of(task, now))
    })
}

/// Watches each stored task, binned ones included, whose old member list held the account that
/// owns its board, so the notifications that membership gave carry on once `member_ids` is gone.
fn watch_tasks_of_old_board_owner_members(txn: &WriteTxn<'_>) -> DbResult<()> {
    // Collect the owning account of each board
    let mut board_owners = HashMap::new();
    rewrite_rows(txn, BOARDS, |id, board| {
        if let Some(owner) = board
            .get(OWNER_ID_FIELD)
            .and_then(serde_json::Value::as_str)
        {
            board_owners.insert(id.to_string(), owner.to_string());
        }
        false
    })
    .context("Failed to read the board owners")?;

    // Collect the owning account of each column's board
    let mut column_owners = HashMap::new();
    rewrite_rows(txn, COLUMNS, |id, column| {
        let owner = column
            .get("board_id")
            .and_then(serde_json::Value::as_str)
            .and_then(|board| board_owners.get(board));
        if let Some(owner) = owner {
            column_owners.insert(id.to_string(), owner.clone());
        }
        false
    })
    .context("Failed to read the column owners")?;

    // Watch each task, live and binned, whose old members held its board's owner
    rewrite_rows(txn, TASKS, |_, task| {
        let owner = task
            .get("column_id")
            .and_then(serde_json::Value::as_str)
            .and_then(|column| column_owners.get(column));
        owner.is_some_and(|owner| watch_if_member(task, owner))
    })
    .context("Failed to watch the tasks")?;
    rewrite_rows(txn, BIN, |_, bin| {
        let Some(owner) = bin
            .get("board_id")
            .and_then(serde_json::Value::as_str)
            .and_then(|board| board_owners.get(board))
            .cloned()
        else {
            return false;
        };
        bin.get_mut("task")
            .and_then(serde_json::Value::as_object_mut)
            .is_some_and(|task| watch_if_member(task, &owner))
    })
}

/// Sets `watched` on a stored task whose member list holds `account`, and returns whether it
/// changed the row.
fn watch_if_member(task: &mut JsonObject, account: &str) -> bool {
    let watched = task.get("watched").and_then(serde_json::Value::as_bool);
    let members: Vec<String> = task
        .get("member_ids")
        .cloned()
        .and_then(|members| serde_json::from_value(members).ok())
        .unwrap_or_default();
    if watched == Some(true) || !members.iter().any(|member| member == account) {
        return false;
    }
    task.insert("watched".to_string(), serde_json::Value::from(true));
    true
}

/// Sets `owner` on a stored task from its claim, responsible actor and members, and returns
/// whether it changed the row.
fn set_owner_of(task: &mut JsonObject, now: DateTime<Utc>) -> bool {
    let field = |name: &str| task.get(name).cloned().unwrap_or_default();
    let claim: Option<TaskClaim> = serde_json::from_value(field("claim")).ok().flatten();
    let responsible: Option<Responsible> =
        serde_json::from_value(field("responsible")).ok().flatten();
    let members: Vec<String> = serde_json::from_value(field("member_ids")).unwrap_or_default();
    let Some(owner) = Owner::from_holders(claim.as_ref(), responsible.as_ref(), &members, now)
    else {
        return false;
    };
    let Ok(owner) = serde_json::to_value(owner) else {
        return false;
    };
    task.insert("owner".to_string(), owner);
    true
}

/// Moves each task's `column_added_at` to `column_entered_at`, keeping a value the new name
/// already holds.
fn rename_column_stamp(txn: &WriteTxn<'_>) -> DbResult<()> {
    rewrite_rows(txn, TASKS, |_, task| {
        let Some(stamp) = task.remove("column_added_at") else {
            return false;
        };
        if task
            .get("column_entered_at")
            .is_none_or(serde_json::Value::is_null)
        {
            task.insert("column_entered_at".to_string(), stamp);
        }
        true
    })
}

/// Gives every task without a `column_entered_at` the time of its latest `moved` history event, or
/// its creation time when it has none.
fn stamp_column_entry(txn: &WriteTxn<'_>) -> DbResult<()> {
    rewrite_rows(txn, TASKS, |_, task| {
        if task
            .get("column_entered_at")
            .is_some_and(|stamp| !stamp.is_null())
        {
            return false;
        }
        let moved = task
            .get("history")
            .and_then(serde_json::Value::as_array)
            .and_then(|events| {
                events.iter().rfind(|event| {
                    event.get("kind").and_then(serde_json::Value::as_str) == Some("moved")
                })
            })
            .and_then(|event| event.get("created_at"));
        let Some(stamp) = moved.or_else(|| task.get("created_at")).cloned() else {
            return false;
        };
        task.insert("column_entered_at".to_string(), stamp);
        true
    })
}

/// Records every board without a recorded use as used at `now`.
fn txn_mark_unrecorded_boards_used(txn: &WriteTxn<'_>, now: i64) -> DbResult<()> {
    let boards = txn
        .open_table(BOARDS)
        .context("Failed to open the boards table")?;
    let mut used = txn
        .open_table(BOARD_ACTIVITY)
        .context("Failed to open the board activity table")?;
    for item in boards.iter().context("Failed to iterate the boards")? {
        let (id, _) = item.context("Failed to read the board")?;
        if used
            .get(id.value())
            .context("Failed to read the board activity")?
            .is_none()
        {
            used.insert(id.value(), now)
                .context("Failed to store the board activity")?;
        }
    }
    Ok(())
}

/// Rewrites every row of `table` that holds an object through `edit`, which reports whether it
/// changed the row.
fn rewrite_rows(
    txn: &WriteTxn<'_>,
    table: Rows,
    mut edit: impl FnMut(&str, &mut JsonObject) -> bool,
) -> DbResult<()> {
    let mut tbl = txn.open_table(table).context("Failed to open the table")?;
    let mut rewritten = Vec::new();
    for item in tbl.iter().context("Failed to iterate the table")? {
        let (key, value) = item.context("Failed to read the row")?;
        let mut row: serde_json::Value =
            serde_json::from_slice(value.value()).context("Failed to decode the row")?;
        if let Some(object) = row.as_object_mut()
            && edit(key.value(), object)
        {
            rewritten.push((
                key.value().to_owned(),
                serde_json::to_vec(&row).context("Failed to encode the row")?,
            ));
        }
    }
    for (key, raw) in rewritten {
        tbl.insert(key.as_str(), raw.as_slice())
            .context("Failed to store the row")?;
    }
    Ok(())
}

/// A stored row as a JSON object.
type JsonObject = serde_json::Map<String, serde_json::Value>;

/// Field naming the owning account on token and device rows and on time entries.
const ACCOUNT_ID_FIELD: &str = "account_id";

/// Field naming the owning account on boards and templates.
const OWNER_ID_FIELD: &str = "owner_id";

/// Sets `field` to `owner` on every row of `table`.
fn set_owner_field(
    txn: &WriteTxn<'_>,
    table: Rows,
    field: &str,
    owner: &AccountId,
) -> DbResult<()> {
    rewrite_rows(txn, table, |_, row| {
        row.insert(field.to_string(), owner.as_str().into());
        true
    })
}

/// Moves the row `from` of `table` to the key `to`, when it exists.
fn move_row(txn: &WriteTxn<'_>, table: Rows, from: &str, to: &str) -> DbResult<()> {
    let mut tbl = txn.open_table(table).context("Failed to open the table")?;
    let row = tbl
        .remove(from)
        .context("Failed to remove the row")?
        .map(|guard| guard.value().to_vec());
    if let Some(raw) = row {
        tbl.insert(to, raw.as_slice())
            .context("Failed to store the row")?;
    }
    Ok(())
}

/// Moves the row `from` of `from_table` to the key `to` of `to_table`, when it exists.
fn move_row_to(
    txn: &WriteTxn<'_>,
    from_table: Rows,
    from: &str,
    to_table: Rows,
    to: &str,
) -> DbResult<()> {
    let row = txn
        .open_table(from_table)
        .context("Failed to open the source table")?
        .remove(from)
        .context("Failed to remove the row")?
        .map(|guard| guard.value().to_vec());
    if let Some(raw) = row {
        txn.open_table(to_table)
            .context("Failed to open the target table")?
            .insert(to, raw.as_slice())
            .context("Failed to store the row")?;
    }
    Ok(())
}

/// Runs the version 10 upgrade: gives every board, token, approved device request, saved template,
/// time entry, the settings and the active timer to the instance's one user, who becomes its
/// admin, and stores single mode. Without a user the rows stay ownerless.
fn assign_rows_to_owner(txn: &WriteTxn<'_>, now: i64) -> DbResult<()> {
    let owner = txn
        .open_table(USERS)
        .context("Failed to open the users table")?
        .first()
        .context("Failed to read the first user")?
        .map_or_else(AccountId::ownerless, |(key, _)| AccountId::new(key.value()));
    make_users_admins(txn, now).context("Failed to make the users admins")?;
    assign_boards(txn, &owner).context("Failed to assign the boards")?;
    set_owner_field(txn, API_TOKENS, ACCOUNT_ID_FIELD, &owner)
        .context("Failed to set the token owners")?;
    assign_decided_devices(txn, &owner).context("Failed to assign the decided devices")?;
    assign_saved_templates(txn, &owner).context("Failed to assign the saved templates")?;
    set_owner_field(txn, TIME_ENTRIES, ACCOUNT_ID_FIELD, &owner)
        .context("Failed to set the time entry owners")?;
    move_row_to(
        txn,
        SETTINGS,
        LEGACY_APP_SETTINGS_KEY,
        ACCOUNT_SETTINGS,
        owner.as_str(),
    )
    .context("Failed to move the legacy settings")?;
    move_row(txn, ACTIVE_TIMER, LEGACY_TIMER_KEY, owner.as_str())
        .context("Failed to move the active timer")?;
    write_one(
        txn,
        SETTINGS,
        INSTANCE_SETTINGS_KEY,
        &InstanceSettings::default(),
    )
}

/// Makes every stored user an active admin created at `now`, keeping a stored creation time.
fn make_users_admins(txn: &WriteTxn<'_>, now: i64) -> DbResult<()> {
    let role =
        serde_json::to_value(AccountRole::Admin).context("Failed to encode the admin role")?;
    let status = serde_json::to_value(AccountStatus::Active)
        .context("Failed to encode the active status")?;
    rewrite_rows(txn, USERS, |_, user| {
        user.insert("role".to_string(), role.clone());
        user.insert("status".to_string(), status.clone());
        user.entry("created_at").or_insert(now.into());
        true
    })
}

/// Gives every board to `owner` and indexes it under that owner.
fn assign_boards(txn: &WriteTxn<'_>, owner: &AccountId) -> DbResult<()> {
    let mut boards = Vec::new();
    rewrite_rows(txn, BOARDS, |id, board| {
        boards.push(id.to_owned());
        board.insert(OWNER_ID_FIELD.to_string(), owner.as_str().into());
        true
    })
    .context("Failed to rewrite the boards")?;
    let mut by_owner = txn
        .open_multimap_table(BOARDS_BY_OWNER)
        .context("Failed to open the boards by owner table")?;
    for id in &boards {
        by_owner
            .insert(owner.as_str(), id.as_str())
            .context("Failed to index the board by owner")?;
    }
    Ok(())
}

/// Gives every approved or issued device request to `owner`, whose token it mints.
fn assign_decided_devices(txn: &WriteTxn<'_>, owner: &AccountId) -> DbResult<()> {
    let decided = [DeviceAuthStatus::Approved, DeviceAuthStatus::Issued]
        .map(serde_json::to_value)
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .context("Failed to encode the decided statuses")?;
    rewrite_rows(txn, DEVICE_AUTHS, |_, request| {
        let assign = request
            .get("status")
            .is_some_and(|status| decided.contains(status));
        if assign {
            request.insert(ACCOUNT_ID_FIELD.to_string(), owner.as_str().into());
        }
        assign
    })
}

/// Gives every saved template to `owner` and marks every built-in one as owned by none.
fn assign_saved_templates(txn: &WriteTxn<'_>, owner: &AccountId) -> DbResult<()> {
    rewrite_rows(txn, TEMPLATES, |_, template| {
        let built_in = template.get("built_in") == Some(&serde_json::Value::Bool(true));
        let owner_id = if built_in {
            serde_json::Value::Null
        } else {
            owner.as_str().into()
        };
        template.insert(OWNER_ID_FIELD.to_string(), owner_id);
        true
    })
}

/// Gives every ownerless row to `account`, inside the transaction that stores the instance's
/// first user.
fn claim_ownerless_rows(txn: &WriteTxn<'_>, account: &AccountId) -> DbResult<()> {
    let ownerless = AccountId::ownerless();
    claim_ownerless_boards(txn, account).context("Failed to claim the ownerless boards")?;
    for (table, field) in [
        (API_TOKENS, ACCOUNT_ID_FIELD),
        (TEMPLATES, OWNER_ID_FIELD),
        (TIME_ENTRIES, ACCOUNT_ID_FIELD),
    ] {
        rewrite_rows(txn, table, |_, row| {
            let claim =
                row.get(field).and_then(serde_json::Value::as_str) == Some(ownerless.as_str());
            if claim {
                row.insert(field.to_string(), account.as_str().into());
            }
            claim
        })
        .context("Failed to claim the ownerless rows")?;
    }
    for table in [ACCOUNT_SETTINGS, ACTIVE_TIMER] {
        move_row(txn, table, ownerless.as_str(), account.as_str())
            .context("Failed to move the ownerless row")?;
    }
    txn_reindex_templates(txn).context("Failed to reindex the templates")?;
    txn_reindex_entries(txn).context("Failed to reindex the entries")?;
    txn_reindex_tokens(txn).context("Failed to reindex the tokens")?;
    txn_reindex_token_names(txn).context("Failed to reindex the token names")?;
    txn_recount_usage(txn)
}

/// Moves the snapshot of every template row that still holds one to [`TEMPLATE_SNAPSHOTS`], one
/// row at a time, and rebuilds [`TEMPLATES_BY_OWNER`].
fn split_template_snapshots(txn: &WriteTxn<'_>) -> DbResult<()> {
    let ids: Vec<String> = {
        let tbl = txn
            .open_table(TEMPLATES)
            .context("Failed to open the templates table")?;
        let mut ids = Vec::new();
        for item in tbl.iter().context("Failed to iterate the templates")? {
            ids.push(
                item.context("Failed to read the template")?
                    .0
                    .value()
                    .to_string(),
            );
        }
        ids
    };
    for id in ids {
        let raw = txn
            .open_table(TEMPLATES)
            .context("Failed to open the templates table")?
            .get(id.as_str())
            .context("Failed to read the template")?
            .map(|guard| guard.value().to_vec());
        let Some(raw) = raw else {
            continue;
        };
        let mut row: JsonObject =
            serde_json::from_slice(&raw).context("Failed to decode the template")?;
        let Some(snapshot) = row.remove("snapshot") else {
            continue;
        };
        let snapshot = serde_json::to_vec(&snapshot).context("Failed to encode the snapshot")?;
        row.insert("snapshot_bytes".to_string(), snapshot.len().into());
        txn.open_table(TEMPLATE_SNAPSHOTS)
            .context("Failed to open the template snapshots table")?
            .insert(id.as_str(), snapshot.as_slice())
            .context("Failed to store the snapshot")?;
        txn.open_table(TEMPLATES)
            .context("Failed to open the templates table")?
            .insert(
                id.as_str(),
                serde_json::to_vec(&row)
                    .context("Failed to encode the template")?
                    .as_slice(),
            )
            .context("Failed to store the template")?;
    }
    txn_reindex_templates(txn)
}

/// Returns the key `template` sits under in [`TEMPLATES_BY_OWNER`].
#[must_use]
fn template_owner_key(template: &BoardTemplateRow) -> &str {
    template.owner_id.as_deref().unwrap_or(BUILT_IN_TEMPLATES)
}

/// Rebuilds [`TEMPLATES_BY_OWNER`] from the template rows, inside an open write transaction.
fn txn_reindex_templates(txn: &WriteTxn<'_>) -> DbResult<()> {
    txn.delete_multimap_table(TEMPLATES_BY_OWNER)
        .context("Failed to delete the templates by owner table")?;
    let mut index = txn
        .open_multimap_table(TEMPLATES_BY_OWNER)
        .context("Failed to open the templates by owner table")?;
    for item in txn
        .open_table(TEMPLATES)
        .context("Failed to open the templates table")?
        .iter()
        .context("Failed to iterate the templates")?
    {
        let (id, raw) = item.context("Failed to read the template")?;
        let template: BoardTemplateRow =
            serde_json::from_slice(raw.value()).context("Failed to decode the template")?;
        index
            .insert(template_owner_key(&template), id.value())
            .context("Failed to index the template by owner")?;
    }
    Ok(())
}

/// Stores `template` with its `snapshot`, inside an open write transaction, and returns the bytes
/// both take. The row's `snapshot_bytes` is set from `snapshot`.
fn txn_store_template(
    txn: &WriteTxn<'_>,
    template: &mut BoardTemplateRow,
    snapshot: &[u8],
) -> DbResult<u64> {
    template.snapshot_bytes = snapshot.len() as u64;
    let raw = serde_json::to_vec(&*template).context("Failed to encode the template")?;
    txn.open_table(TEMPLATES)
        .context("Failed to open the templates table")?
        .insert(template.id.as_str(), raw.as_slice())
        .context("Failed to store the template")?;
    txn.open_table(TEMPLATE_SNAPSHOTS)
        .context("Failed to open the template snapshots table")?
        .insert(template.id.as_str(), snapshot)
        .context("Failed to store the snapshot")?;
    mmap_insert(
        txn,
        TEMPLATES_BY_OWNER,
        template_owner_key(template),
        &template.id,
    )
    .context("Failed to index the template by owner")?;
    Ok(raw.len() as u64 + template.snapshot_bytes)
}

/// Removes template `id` with its snapshot, inside an open write transaction, and returns it
/// with the bytes both took.
fn txn_remove_template(txn: &WriteTxn<'_>, id: &str) -> DbResult<Option<(BoardTemplateRow, u64)>> {
    let raw = txn
        .open_table(TEMPLATES)
        .context("Failed to open the templates table")?
        .remove(id)
        .context("Failed to remove the template")?
        .map(|guard| guard.value().to_vec());
    let Some(raw) = raw else {
        return Ok(None);
    };
    let template: BoardTemplateRow =
        serde_json::from_slice(&raw).context("Failed to decode the template")?;
    txn.open_table(TEMPLATE_SNAPSHOTS)
        .context("Failed to open the template snapshots table")?
        .remove(id)
        .context("Failed to remove the snapshot")?;
    mmap_remove(txn, TEMPLATES_BY_OWNER, template_owner_key(&template), id)
        .context("Failed to remove the template from the owner index")?;
    let freed = raw.len() as u64 + template.snapshot_bytes;
    Ok(Some((template, freed)))
}

/// Returns the templates indexed under `owner` in [`TEMPLATES_BY_OWNER`], read inside `txn`.
fn txn_templates_of(txn: &impl Reads, owner: &str) -> DbResult<Vec<BoardTemplateRow>> {
    let mut out = Vec::new();
    for id in
        index_in(txn, TEMPLATES_BY_OWNER, owner).context("Failed to read the template index")?
    {
        if let Some(template) = read_in::<BoardTemplateRow>(txn, TEMPLATES, &id)
            .context("Failed to read the template")?
        {
            out.push(template);
        }
    }
    Ok(out)
}

/// Returns the templates `owner` saved with their snapshots, ordered by name then id.
fn txn_saved_templates(txn: &impl Reads, owner: &AccountId) -> DbResult<Vec<SavedTemplate>> {
    let mut templates = Vec::new();
    let rows =
        txn_templates_of(txn, owner.as_str()).context("Failed to list the account's templates")?;
    for row in rows {
        let snapshot =
            txn_template_snapshot(txn, &row.id).context("Failed to read a template's snapshot")?;
        templates.push(SavedTemplate { row, snapshot });
    }
    templates.sort_by(|a, b| {
        a.row
            .name
            .cmp(&b.row.name)
            .then_with(|| a.row.id.cmp(&b.row.id))
    });
    Ok(templates)
}

/// Returns the time entries `account` logged on no task, oldest first then by id.
fn txn_untied_entries(txn: &impl Reads, account: &AccountId) -> DbResult<Vec<TimeEntryRow>> {
    let mut entries = Vec::new();
    for id in index_in(txn, ENTRIES_BY_ACCOUNT, account.as_str())
        .context("Failed to list the account's time entries")?
    {
        let entry = read_in::<TimeEntryRow>(txn, TIME_ENTRIES, &id)
            .context("Failed to read a time entry")?;
        entries.extend(
            entry.filter(|entry| entry.task_id.is_empty() && entry.account_id == account.as_str()),
        );
    }
    entries.sort_by(|a, b| {
        started_instant(a)
            .cmp(&started_instant(b))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(entries)
}

/// Returns the snapshot of template `id`, read inside `txn`.
fn txn_template_snapshot(txn: &impl Reads, id: &str) -> DbResult<Option<serde_json::Value>> {
    read_in(txn, TEMPLATE_SNAPSHOTS, id)
}

/// Gives every ownerless board to `account` and moves it to that account's index.
fn claim_ownerless_boards(txn: &WriteTxn<'_>, account: &AccountId) -> DbResult<()> {
    let ownerless = AccountId::ownerless();
    let boards = txn_mmap_get(txn, BOARDS_BY_OWNER, ownerless.as_str())
        .context("Failed to read the ownerless boards")?;
    let mut tbl = txn
        .open_table(BOARDS)
        .context("Failed to open the boards table")?;
    let mut by_owner = txn
        .open_multimap_table(BOARDS_BY_OWNER)
        .context("Failed to open the boards by owner table")?;
    for id in &boards {
        if let Some(mut board) =
            row_in::<BoardRow, _>(&tbl, id).context("Failed to read the board")?
        {
            board.owner_id = account.as_str().to_string();
            tbl.insert(
                id.as_str(),
                serde_json::to_vec(&board)
                    .context("Failed to encode the board")?
                    .as_slice(),
            )
            .context("Failed to store the board")?;
            by_owner
                .insert(account.as_str(), id.as_str())
                .context("Failed to index the board by owner")?;
        }
    }
    by_owner
        .remove_all(ownerless.as_str())
        .context("Failed to clear the ownerless index")?;
    Ok(())
}

/// Key of the argon2 hash a user row held before sign-in moved to passkeys.
const LEGACY_PASSWORD_HASH: &str = "password_hash";

/// Removes the stored password hash from every user row that still holds one.
fn drop_password_hashes(txn: &WriteTxn<'_>) -> DbResult<()> {
    let mut tbl = txn
        .open_table(USERS)
        .context("Failed to open the users table")?;
    let mut rewritten = Vec::new();
    for item in tbl.iter().context("Failed to iterate the users")? {
        let (key, value) = item.context("Failed to read the user")?;
        let mut row: serde_json::Value =
            serde_json::from_slice(value.value()).context("Failed to decode the user")?;
        let removed = row
            .as_object_mut()
            .and_then(|object| object.remove(LEGACY_PASSWORD_HASH));
        if removed.is_some() {
            rewritten.push((
                key.value().to_owned(),
                serde_json::to_vec(&row).context("Failed to encode the user")?,
            ));
        }
    }
    for (key, raw) in rewritten {
        tbl.insert(key.as_str(), raw.as_slice())
            .context("Failed to store the user")?;
    }
    Ok(())
}

/// Scope name a stored `scopes` list used for what `admin` now grants.
const LEGACY_WRITE_SCOPE: &str = "write";

/// Rewrites each stored `scopes` list in token and device rows to the single `scope` its highest
/// entry names. A stored `write` scope becomes `admin`, which has the same power.
fn rename_write_scope(txn: &WriteTxn<'_>) -> DbResult<()> {
    rewrite_scopes_in(txn, API_TOKENS).context("Failed to rewrite the token scopes")?;
    rewrite_scopes_in(txn, DEVICE_AUTHS)
}

/// Replaces `scopes` with `scope` in every row of `table` that still holds the list.
fn rewrite_scopes_in(txn: &WriteTxn<'_>, table: TableDefinition<'_, &str, &[u8]>) -> DbResult<()> {
    let mut tbl = txn.open_table(table).context("Failed to open the table")?;
    let mut rewritten = Vec::new();
    for item in tbl.iter().context("Failed to iterate the table")? {
        let (key, value) = item.context("Failed to read the row")?;
        let mut row: serde_json::Value =
            serde_json::from_slice(value.value()).context("Failed to decode the row")?;
        let Some(object) = row.as_object_mut() else {
            continue;
        };
        let Some(scopes) = object.remove("scopes") else {
            continue;
        };
        let listed = |name: &str| {
            scopes
                .as_array()
                .is_some_and(|list| list.iter().any(|scope| scope == name))
        };
        let scope = if listed(LEGACY_WRITE_SCOPE) || listed(AuthScope::Admin.as_str()) {
            AuthScope::Admin
        } else if listed(AuthScope::Work.as_str()) {
            AuthScope::Work
        } else {
            AuthScope::Read
        };
        object.insert(
            "scope".to_string(),
            serde_json::to_value(scope).context("Failed to encode the scope")?,
        );
        rewritten.push((
            key.value().to_owned(),
            serde_json::to_vec(&row).context("Failed to encode the row")?,
        ));
    }
    for (key, raw) in rewritten {
        tbl.insert(key.as_str(), raw.as_slice())
            .context("Failed to store the row")?;
    }
    Ok(())
}

/// Gives every token and device request all boards and the permissions of the preset its scope
/// stands for, except the ungranted permissions.
fn grant_scope_permissions(txn: &WriteTxn<'_>) -> DbResult<()> {
    grant_permissions_in(txn, API_TOKENS, "api_tokens")
        .context("Failed to grant the permissions to the tokens")?;
    grant_permissions_in(txn, SUSPENDED_TOKENS, "suspended_tokens")
        .context("Failed to grant the permissions to the suspended tokens")?;
    grant_permissions_in(txn, DEVICE_AUTHS, "device_auths")
}

/// The permissions of a preset that no upgrade grants to a stored row: `tokens.issue`,
/// `roles.grant` and `webhooks.manage`.
const UNGRANTED: [Permission; 3] = [
    Permission::TokensIssue,
    Permission::RolesGrant,
    Permission::WebhooksManage,
];

/// Gives `added` to every token and device request that holds the whole lead or admin preset of
/// its scope as it stood before they existed, less the ungranted permissions.
fn grant_added_permissions(txn: &WriteTxn<'_>, added: &[Permission]) -> DbResult<()> {
    for table in [API_TOKENS, SUSPENDED_TOKENS, DEVICE_AUTHS] {
        rewrite_rows(txn, table, |_, row| grant_to_preset(row, added))
            .context("Failed to rewrite the token rows")?;
    }
    Ok(())
}

/// Gives `row` the permissions in `added` that the preset of its scope holds, and reports whether
/// it did. Only a row short of its preset by nothing but `added` and the ungranted permissions
/// gains them, so a custom set and a full preset stay as they are.
fn grant_to_preset(row: &mut JsonObject, added: &[Permission]) -> bool {
    let Some(scope) = row
        .get("scope")
        .and_then(serde_json::Value::as_str)
        .and_then(AuthScope::parse)
    else {
        return false;
    };
    let preset = scope.permissions();
    let Some(held) = row
        .get("permissions")
        .cloned()
        .and_then(|value| serde_json::from_value::<BTreeSet<Permission>>(value).ok())
    else {
        return false;
    };
    let short_only_of_added = preset
        .difference(&held)
        .all(|permission| added.contains(permission) || UNGRANTED.contains(permission));
    if !held.is_subset(&preset) || !short_only_of_added {
        return false;
    }
    let granted: BTreeSet<Permission> = held
        .iter()
        .chain(
            added
                .iter()
                .filter(|permission| preset.contains(permission)),
        )
        .copied()
        .collect();
    if granted == held {
        return false;
    }
    let Ok(granted) = serde_json::to_value(granted) else {
        return false;
    };
    row.insert("permissions".to_string(), granted);
    true
}

/// Sets `permissions` and `boards` on every row of `table` from its scope, and fails on a row whose
/// scope is not one of the four, so no row is granted by guesswork.
fn grant_permissions_in(txn: &WriteTxn<'_>, table: Rows, name: &str) -> DbResult<()> {
    let mut tbl = txn.open_table(table).context("Failed to open the table")?;
    let mut rewritten = Vec::new();
    for item in tbl.iter().context("Failed to iterate the table")? {
        let (key, value) = item.context("Failed to read the row")?;
        let mut row: serde_json::Value =
            serde_json::from_slice(value.value()).context("Failed to decode the row")?;
        let Some(object) = row.as_object_mut() else {
            continue;
        };
        let Some(scope) = object
            .get("scope")
            .and_then(serde_json::Value::as_str)
            .and_then(AuthScope::parse)
        else {
            return Err(format!("a row in {name} holds no valid scope").into());
        };
        let mut granted = scope.permissions();
        for permission in UNGRANTED {
            granted.remove(&permission);
        }
        object.insert(
            "permissions".to_string(),
            serde_json::to_value(granted).context("Failed to encode the permissions")?,
        );
        object.insert(
            "boards".to_string(),
            serde_json::to_value(BoardAccess::All).context("Failed to encode the board access")?,
        );
        rewritten.push((
            key.value().to_owned(),
            serde_json::to_vec(&row).context("Failed to encode the row")?,
        ));
    }
    for (key, raw) in rewritten {
        tbl.insert(key.as_str(), raw.as_slice())
            .context("Failed to store the row")?;
    }
    Ok(())
}

/// Returns whether `tables` includes the legacy `attachment_data` table.
fn has_legacy_attachment_table(mut tables: impl Iterator<Item = UntypedTableHandle>) -> bool {
    tables.any(|table| table.name() == LEGACY_ATTACHMENT_DATA.name())
}

/// What [`ensure_schema_version`] did to a file.
#[derive(Debug, PartialEq, Eq)]
enum SchemaChange {
    /// The stamp already matched this binary.
    Current,
    /// The file was at this older version and now is at [`SCHEMA_VERSION`].
    Upgraded(u64),
    /// The file had no stamp and now has one.
    Stamped,
}

impl SchemaChange {
    /// Returns the start-up log line for a change to the file at `path`.
    fn log_line(&self, path: &str) -> String {
        match self {
            Self::Current => format!("pomb: database {path} is at schema version {SCHEMA_VERSION}"),
            Self::Upgraded(old) => format!(
                "pomb: upgraded database {path} from schema version {old} to {SCHEMA_VERSION}"
            ),
            Self::Stamped => {
                format!("pomb: stamped database {path} with schema version {SCHEMA_VERSION}")
            }
        }
    }

    /// Returns the `pomb upgrade-check` line for the file at `path`.
    fn check_line(&self, path: &str) -> String {
        match self {
            Self::Current => format!("pomb: {path} is at schema version {SCHEMA_VERSION}"),
            Self::Upgraded(old) => {
                format!("pomb: {path} upgrades from schema version {old} to {SCHEMA_VERSION}")
            }
            Self::Stamped => {
                format!("pomb: {path} upgrades from schema version none to {SCHEMA_VERSION}")
            }
        }
    }
}

/// Refuses a newer file before any write transaction, stamps an older or
/// unstamped one, and leaves an equal one untouched.
fn ensure_schema_version(db: &Store, path: &str, repaired: bool) -> DbResult<SchemaChange> {
    let found = read_stamp(
        &db.begin_read()
            .context("Failed to begin the read transaction")?,
    )
    .context("Failed to read the schema stamp")?;
    refuse_newer(path, found, repaired).context("Failed to check the schema stamp")?;
    if found == Some(SCHEMA_VERSION) {
        return Ok(SchemaChange::Current);
    }
    let txn = db
        .begin_write()
        .context("Failed to begin the write transaction")?;
    upgrade_schema(&txn, found).context("Failed to upgrade the schema")?;
    txn.open_table(META)
        .context("Failed to open the meta table")?
        .insert(SCHEMA_VERSION_KEY, SCHEMA_VERSION)
        .context("Failed to store the schema version")?;
    txn.commit()
        .context("Failed to commit the schema version")?;
    Ok(found.map_or(SchemaChange::Stamped, SchemaChange::Upgraded))
}

/// device-code hash -> [`DeviceAuthRow`].
const DEVICE_AUTHS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("device_auths");
/// field id -> [`FieldDefRow`].
const FIELD_DEFS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("field_defs");
/// webhook id -> `WebhookRow`.
const WEBHOOKS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("webhooks");
/// inbound address id -> `InboundAddressRow`.
const INBOUND_ADDRESSES: TableDefinition<'_, &str, &[u8]> =
    TableDefinition::new("inbound_addresses");
/// SHA-256 of each inbound address -> its id.
const INBOUND_BY_HASH: TableDefinition<'_, &str, &str> = TableDefinition::new("inbound_by_hash");
/// delivery key -> [`OutboxRow`].
const WEBHOOK_OUTBOX: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("webhook_outbox");
/// passkey id -> [`PasskeyRow`].
const PASSKEYS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("passkeys");

// ---- Multimap indexes: parent id -> child id ----

const COLUMNS_BY_BOARD: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("columns_by_board");
const SWIMLANES_BY_BOARD: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("swimlanes_by_board");
const TASKS_BY_COLUMN: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("tasks_by_column");
const ENTRIES_BY_TASK: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("entries_by_task");
/// board id -> color id for [`ColorRow`] rows.
const COLORS_BY_BOARD: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("colors_by_board");
/// board id -> field id for [`FieldDefRow`] rows.
const FIELDS_BY_BOARD: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("fields_by_board");
/// board id -> webhook id for `WebhookRow` rows.
const WEBHOOKS_BY_BOARD: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("webhooks_by_board");
/// board id -> inbound address id for `InboundAddressRow` rows.
const INBOUND_BY_BOARD: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("inbound_by_board");
/// webhook id -> delivery key for [`OutboxRow`] rows.
const WEBHOOK_OUTBOX_BY_HOOK: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("webhook_outbox_by_hook");
/// due stamp (empty for a row with no attempt time) -> delivery key for [`OutboxRow`] rows.
const WEBHOOK_OUTBOX_BY_DUE: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("webhook_outbox_by_due");
/// board id -> id of each deleted task in its recycle bin.
const BIN_BY_BOARD: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("recycle_bin_by_board");
/// task id -> id of each task holding a [`TaskLink`] that targets it.
const LINKS_BY_TARGET: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("task_links_by_target");
/// account id -> id of each board it owns, with ownerless boards under the empty id.
const BOARDS_BY_OWNER: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("boards_by_owner");
/// `<board id>|<account id>` -> [`BoardMemberRow`] for each account that joined a board it does
/// not own.
const BOARD_MEMBERS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("board_members");
/// board id -> id of each account that joined it.
const MEMBERS_BY_BOARD: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("members_by_board");
/// account id -> id of each board it joined.
const BOARDS_BY_MEMBER: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("boards_by_member");
/// account id -> id of each template it saved, with built-in templates under
/// [`BUILT_IN_TEMPLATES`] and ownerless ones under the empty id.
const TEMPLATES_BY_OWNER: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("templates_by_owner");
/// Key of the built-in templates in [`TEMPLATES_BY_OWNER`], which no account id can equal.
const BUILT_IN_TEMPLATES: &str = "built-in";
/// account id -> id of each time entry it logged.
const ENTRIES_BY_ACCOUNT: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("entries_by_account");
/// `<account id>|<UTC day YYYY-MM-DD>` -> id of each time entry the account started that day.
const ENTRIES_BY_DAY: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("entries_by_day");
/// account id -> id of each passkey it signs in with.
const PASSKEYS_BY_USER: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("passkeys_by_user");
/// hex SHA-256 of a calendar-feed token -> id of the board it names.
const FEED_TOKENS: TableDefinition<'_, &str, &str> = TableDefinition::new("feed_tokens");

/// What adding a calendar feed to a board did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeedAdd {
    /// The board holds the feed now.
    Added(BoardFeed),
    /// When the board already holds [`MAX_BOARD_FEEDS`].
    Full,
    /// When no board has that id.
    NoBoard,
}

/// What saving a report bookmark on a board did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BookmarkAdd {
    /// The board holds the bookmark now.
    Added(ReportBookmark),
    /// When the board already holds [`MAX_REPORT_BOOKMARKS`].
    Full,
    /// When no board has that id.
    NoBoard,
}

/// The fields of a report bookmark a change replaces, where a field left `None` stays.
#[derive(Clone, Debug, Default)]
pub struct BookmarkPatch {
    /// The new name.
    pub name: Option<String>,
    /// Whether every member of the board sees it.
    pub shared: Option<bool>,
    /// Whether the Reports menu lists it.
    pub shortcut: Option<bool>,
    /// The new filter values, a JSON object.
    pub filters: Option<String>,
}

/// What saving an export template on a board did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportTemplateAdd {
    /// The board holds the template now.
    Added(ExportTemplate),
    /// When the board already holds [`MAX_EXPORT_TEMPLATES`].
    Full,
    /// When no board has that id.
    NoBoard,
}

/// The fields of an export template a change replaces, where a field left `None` stays.
#[derive(Clone, Debug, Default)]
pub struct ExportTemplatePatch {
    /// The new name.
    pub name: Option<String>,
    /// The new choices, a JSON object.
    pub choices: Option<String>,
}

/// base64url credential id -> id of the passkey that holds it.
const PASSKEYS_BY_CREDENTIAL: TableDefinition<'_, &str, &str> =
    TableDefinition::new("passkeys_by_credential");
/// account id -> id of each API token it holds, in [`API_TOKENS`] or [`SUSPENDED_TOKENS`].
const TOKENS_BY_ACCOUNT: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("tokens_by_account");
/// `role id/board id` -> id of each token issued as that role that reaches that board, in
/// [`API_TOKENS`] or [`SUSPENDED_TOKENS`]. A token that reaches every board sits under `role id/`.
const TOKENS_BY_ROLE_BOARD: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("tokens_by_role_board");
/// Agent roles by id.
const AGENT_ROLES: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("agent_roles");
/// account id -> id of each agent role it holds.
const AGENT_ROLES_BY_ACCOUNT: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("agent_roles_by_account");
/// Dashboards by id.
const DASHBOARDS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("dashboards");
/// account id -> id of each dashboard it holds.
const DASHBOARDS_BY_ACCOUNT: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("dashboards_by_account");
/// `role id/board id` -> the grant of that role on that board.
const AGENT_ROLE_GRANTS: TableDefinition<'_, &str, &[u8]> =
    TableDefinition::new("agent_role_grants");
/// board id -> id of each agent role granted on it.
const GRANTS_BY_BOARD: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("agent_role_grants_by_board");
/// agent role id -> id of each board it is granted on.
const GRANTS_BY_ROLE: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("agent_role_grants_by_role");
/// account id -> key in [`SESSIONS`] of each session it has.
const SESSIONS_BY_USER: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("sessions_by_user");
/// account id -> key in [`DEVICE_AUTHS`] of each device request it approved.
const DEVICES_BY_ACCOUNT: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("devices_by_account");
/// hex SHA-256 of an API token -> id of the token, in [`API_TOKENS`] or [`SUSPENDED_TOKENS`].
const TOKEN_IDS_BY_HASH: TableDefinition<'_, &str, &str> =
    TableDefinition::new("token_ids_by_hash");
/// `account id|lowercased token name` -> id of each token that holds the name, in [`API_TOKENS`] or
/// [`SUSPENDED_TOKENS`]. Tokens a device approval made can share a name, so a name can have several.
const TOKEN_IDS_BY_NAME: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("token_ids_by_name");
/// Last four characters of an API token still under a salted hash -> id of each such token. A
/// token leaves it for [`TOKEN_IDS_BY_HASH`] the first time it authenticates.
const SALTED_TOKENS_BY_LAST4: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("salted_tokens_by_last4");
/// canonical user code -> key in [`DEVICE_AUTHS`] of each device request that carries it.
const DEVICES_BY_USER_CODE: MultimapTableDefinition<'_, &str, &str> =
    MultimapTableDefinition::new("devices_by_user_code");
/// Unix second a device request expires -> key in [`DEVICE_AUTHS`] of each request that expires
/// then, whatever its status.
const DEVICES_BY_EXPIRY: MultimapTableDefinition<'_, i64, &str> =
    MultimapTableDefinition::new("devices_by_expiry");

/// First session id of a process: microseconds since the epoch, so ids stay
/// unique across restarts and below 2^53 (JavaScript's integer limit).
fn session_seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_micros() as u64)
}

/// Thin wrapper around the redb database handle.
#[derive(Clone, Debug)]
pub struct Db {
    db: Arc<Store>,
    /// Where the database file lives, which a backup copies.
    path: Arc<Path>,
    /// Where the attachment bytes live, beside the database file.
    files: AttachmentFiles,
    /// Source of in-memory timer session ids.
    session_seq: Arc<AtomicU64>,
    /// Id of each account's running timer session, absent after a restart.
    sessions: Arc<Mutex<HashMap<AccountId, u64>>>,
    /// Per account, serializes every read-modify-write of its active timer and session id.
    timer_gates: Arc<Mutex<HashMap<AccountId, Arc<Mutex<()>>>>>,
    /// When accounts were last seen, waiting for [`Db::flush_activity`].
    activity: Arc<Mutex<Activity>>,
    /// When boards were last used, recorded in memory until they are written in a batch.
    board_activity: Arc<Mutex<Activity>>,
}

/// Shared application state, used by the HTTP layer. Its database is reachable only through the
/// capability handles.
#[derive(Clone, Debug)]
pub struct AppState {
    db: Db,
    /// Wrong device-pairing codes typed on this server instance.
    pub device_lockout: DeviceCodeLockout,
    /// Headless bootstrap token from `POMB_BOOTSTRAP_TOKEN`, read once at
    /// startup.
    pub bootstrap_token: Option<BootstrapToken>,
    /// Externally visible base URL from `--public-url`, without a trailing slash.
    pub public_url: Option<String>,
    /// When each API token's `last_used_at` was last written.
    pub token_touch: TokenTouchThrottle,
    /// Per-credential and per-IP request limits.
    pub limits: Limits,
    /// Which proxy in front of the server names the client.
    pub trust_proxy: TrustProxy,
    /// How browsers sign in.
    pub sign_in: SignIn,
    /// How many accounts the instance serves.
    pub mode: InstanceMode,
    /// Where database backups are written and whether one is running.
    pub backups: Backups,
    /// When writes stop because the database or its disk is full.
    pub disk: DiskGuard,
    /// Requests and response bytes of each route.
    pub egress: Egress,
    /// One permit per attachment upload that may run at once.
    pub uploads: Arc<Semaphore>,
    /// One permit per attachment download that may run at once.
    pub downloads: Arc<Semaphore>,
    /// One permit per request that may hold a whole board's tasks in memory at once.
    pub boards: Arc<Semaphore>,
    /// The permits of each account that asked for one, by kind and account id.
    account_slots: Arc<Mutex<AccountSlots>>,
    /// Held while settings are stored and applied, so saves run one at a time.
    settings_gate: Arc<Mutex<()>>,
    /// The stored send floor in KiB a second, which each send reads as it starts.
    send_floor_kib: Arc<AtomicU32>,
    /// The OpenAPI document as JSON, with the public URL as its server, built on its first
    /// request.
    pub openapi: Arc<OnceLock<String>>,
    /// Runs the host lookups and test requests of the webhook settings.
    pub prober: Prober,
    /// The client for the AI endpoint, which `--ai-url` turns on.
    pub ai: Option<AiClient>,
    /// The limits and the live review of the AI review jobs.
    pub ai_jobs: AiJobs,
}

/// The permits of each account that asked for one, by kind and account id.
type AccountSlots = HashMap<(AccountSlot, String), Arc<Semaphore>>;

/// The kinds of request each account may run only a few of at once, besides the server's limit.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum AccountSlot {
    /// An attachment upload to one of the account's tasks.
    Upload,
    /// An attachment download from one of the account's tasks.
    Download,
    /// A whole-board read the account makes, such as its board page.
    Board,
    /// A calendar feed of one of the account's boards, which anyone holding its token reads.
    Feed,
    /// An open wait for board events by the account, whatever credential it uses.
    Wait,
    /// An open wait for board events by one API token, counted under the token's id where the
    /// other kinds count under an account id.
    TokenWait,
    /// A webhook check of the settings screen, a host lookup or a test request.
    Probe,
}

impl AccountSlot {
    /// Returns how many requests of this kind one account may run at once.
    #[must_use]
    pub fn per_account(self) -> usize {
        match self {
            Self::Upload => AppState::UPLOADS_PER_ACCOUNT_AT_ONCE,
            Self::Download => AppState::DOWNLOADS_PER_ACCOUNT_AT_ONCE,
            Self::Board => AppState::BOARDS_PER_ACCOUNT_AT_ONCE,
            Self::Feed => AppState::FEEDS_PER_ACCOUNT_AT_ONCE,
            Self::Wait => AppState::WAITS_PER_ACCOUNT_AT_ONCE,
            Self::TokenWait => AppState::WAITS_PER_TOKEN_AT_ONCE,
            Self::Probe => AppState::PROBES_PER_ACCOUNT_AT_ONCE,
        }
    }
}

impl AppState {
    /// Requests that may hold a whole board's tasks in memory at once, each up to an account's
    /// stored bytes.
    pub const BOARDS_AT_ONCE: usize = 3;
    /// Requests of one account that may hold a whole board's tasks in memory at once.
    pub const BOARDS_PER_ACCOUNT_AT_ONCE: usize = 1;
    /// Attachment downloads that may run at once, each holding its file in memory.
    pub const DOWNLOADS_AT_ONCE: usize = 8;
    /// Attachment downloads from one account's tasks that may run at once.
    pub const DOWNLOADS_PER_ACCOUNT_AT_ONCE: usize = 2;
    /// Calendar feeds of one account's boards that may be built at once, apart from its own
    /// whole-board reads.
    pub const FEEDS_PER_ACCOUNT_AT_ONCE: usize = 1;
    /// Webhook checks of one account that may run at once.
    pub const PROBES_PER_ACCOUNT_AT_ONCE: usize = 1;
    /// Attachment uploads that may run at once, each streaming its file to disk.
    pub const UPLOADS_AT_ONCE: usize = 8;
    /// Attachment uploads to one account's tasks that may run at once.
    pub const UPLOADS_PER_ACCOUNT_AT_ONCE: usize = 4;
    /// Waits for board events one account may hold open at once, holding no thread and no
    /// transaction.
    pub const WAITS_PER_ACCOUNT_AT_ONCE: usize = 32;
    /// Waits for board events one API token may hold open at once.
    pub const WAITS_PER_TOKEN_AT_ONCE: usize = 16;

    /// Builds the state around a database, an optional bootstrap token and the sign-in mode.
    pub fn new(db: Db, bootstrap_token: Option<BootstrapToken>, sign_in: SignIn) -> Self {
        let settings = db.instance_settings().unwrap_or_else(|error| {
            eprintln!("pomb: could not read the instance settings, so defaults apply: {error}");
            InstanceSettings::default()
        });
        let limits = Limits::new();
        limits.apply(&settings.limits);
        let disk = DiskGuard::beside(&db);
        disk.apply(&settings.disk);
        Self {
            backups: Backups::beside(db.path()).with_disk(disk.clone()),
            disk,
            egress: Egress::default(),
            db,
            sign_in,
            mode: InstanceMode::Single,
            device_lockout: DeviceCodeLockout::default(),
            bootstrap_token,
            public_url: None,
            token_touch: TokenTouchThrottle::default(),
            limits,
            trust_proxy: TrustProxy::None,
            uploads: Arc::new(Semaphore::new(Self::UPLOADS_AT_ONCE)),
            downloads: Arc::new(Semaphore::new(Self::DOWNLOADS_AT_ONCE)),
            boards: Arc::new(Semaphore::new(Self::BOARDS_AT_ONCE)),
            account_slots: Arc::default(),
            settings_gate: Arc::new(Mutex::new(())),
            send_floor_kib: Arc::new(AtomicU32::new(settings.send_floor_kib)),
            openapi: Arc::default(),
            prober: Prober::new(is_public_address),
            ai: None,
            ai_jobs: AiJobs::new(),
        }
    }

    /// Returns the permits `account` has of `kind`, which hold [`AccountSlot::per_account`].
    #[must_use]
    pub fn account_slot(&self, kind: AccountSlot, account: &str) -> Arc<Semaphore> {
        let mut held = self
            .account_slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            held.entry((kind, account.to_string()))
                .or_insert_with(|| Arc::new(Semaphore::new(kind.per_account()))),
        )
    }

    /// Changes the stored instance settings with `edit` through `instance`, then makes the live
    /// rate and disk limits follow them. Saves run one at a time, so the live limits always match
    /// the last stored ones.
    pub fn save_settings(
        &self,
        instance: &InstanceDb,
        edit: impl FnOnce(&mut InstanceSettings),
    ) -> DbResult<InstanceSettings> {
        let _held = self
            .settings_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stored = instance
            .update_settings(edit)
            .context("Failed to update the instance settings")?;
        self.limits.apply(&stored.limits);
        self.disk.apply(&stored.disk);
        self.send_floor_kib
            .store(stored.send_floor_kib, Ordering::Relaxed);
        Ok(stored)
    }

    /// Returns the KiB a second a send that starts now must average once its first seconds have
    /// passed, as the admin last saved it.
    #[must_use]
    pub fn send_floor_kib(&self) -> u32 {
        self.send_floor_kib.load(Ordering::Relaxed).clamp(
            InstanceSettings::MIN_SEND_FLOOR_KIB,
            InstanceSettings::MAX_SEND_FLOOR_KIB,
        )
    }

    /// Writes backups to `dir` instead of the `backups` directory beside the database file.
    #[must_use]
    pub fn with_backup_dir(mut self, dir: PathBuf) -> Self {
        self.backups = Backups::new(dir).with_disk(self.disk.clone());
        self
    }

    /// Serves the instance in `mode`, which the caller has stored and checked against the sign-in.
    #[must_use]
    pub fn with_mode(mut self, mode: InstanceMode) -> Self {
        self.mode = mode;
        self
    }

    /// Returns whether the instance serves the admin plus invited members.
    #[must_use]
    pub fn is_multi(&self) -> bool {
        self.mode == InstanceMode::Multi
    }

    /// Returns the most bytes the admin lets one attachment file hold.
    #[must_use]
    pub fn max_attachment_bytes(&self) -> u64 {
        self.disk.limits().max_attachment_bytes()
    }

    /// Trusts `trust_proxy` to name the client of each request.
    #[must_use]
    pub fn with_trust_proxy(mut self, trust_proxy: TrustProxy) -> Self {
        self.trust_proxy = trust_proxy;
        self
    }

    /// Serves with `ai` as the AI client, or none when AI is off.
    #[must_use]
    pub fn with_ai(mut self, ai: Option<AiClient>) -> Self {
        self.ai = ai;
        self
    }

    /// Sets the externally visible base URL, already normalized by the caller.
    #[must_use]
    pub fn with_public_url(mut self, url: Option<String>) -> Self {
        self.public_url = url;
        self.openapi = Arc::default();
        self
    }

    /// Returns the handle for the flows that run before anyone is signed in.
    #[must_use]
    pub fn public(&self) -> PublicDb {
        PublicDb::new(self.db.clone())
    }
}

/// Returns the 500 a handle extractor answers when the request carries no signed-in account.
fn no_signed_in_account() -> Response {
    coded_response(
        StatusCode::INTERNAL_SERVER_ERROR,
        ErrorCode::InternalError,
        "no signed-in account",
    )
}

/// The trimmed, non-empty `POMB_BOOTSTRAP_TOKEN` value.
/// Its `Debug` output never shows the secret.
#[derive(Clone)]
pub struct BootstrapToken(String);

impl BootstrapToken {
    /// Wraps a raw value, or returns `None` when it is empty or whitespace.
    pub fn new(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        (!trimmed.is_empty()).then(|| Self(trimmed.to_string()))
    }

    /// Reads `POMB_BOOTSTRAP_TOKEN`, or returns `None` when it is unset or blank.
    pub fn from_env() -> Option<Self> {
        std::env::var("POMB_BOOTSTRAP_TOKEN")
            .ok()
            .and_then(|raw| Self::new(&raw))
    }

    /// Compares a presented value with the token in constant time.
    pub fn matches(&self, raw: &[u8]) -> bool {
        constant_time_eq(raw, self.0.as_bytes())
    }
}

impl std::fmt::Debug for BootstrapToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BootstrapToken(..)")
    }
}

/// Recent wrong device-pairing user codes per client network, kept in memory per server
/// instance; past the cap, code entry and approval from that network refuse until the window
/// moves on.
#[derive(Clone, Debug, Default)]
pub struct DeviceCodeLockout {
    failures: Arc<Mutex<HashMap<IpAddr, Vec<i64>>>>,
}

impl DeviceCodeLockout {
    /// Wrong codes allowed from one client network within the window.
    pub const MAX_FAILURES: usize = 10;
    /// Seconds a wrong code counts against the cap.
    pub const WINDOW_SECONDS: i64 = 600;

    /// True while the window holds the maximum number of wrong codes from `network`.
    pub fn locked(&self, network: IpAddr, now: i64) -> bool {
        self.recent(now)
            .get(&network)
            .is_some_and(|failures| failures.len() >= Self::MAX_FAILURES)
    }

    /// Counts a wrong code from `network` at `now`.
    pub fn record_failure(&self, network: IpAddr, now: i64) {
        self.recent(now).entry(network).or_default().push(now);
    }

    /// Locks the failures after dropping those outside the window.
    fn recent(&self, now: i64) -> std::sync::MutexGuard<'_, HashMap<IpAddr, Vec<i64>>> {
        let mut failures = self
            .failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        failures.retain(|_, at| {
            at.retain(|at| now - at < Self::WINDOW_SECONDS);
            !at.is_empty()
        });
        failures
    }
}

/// Remembers, per API token, when `last_used_at` was last written, so a busy token causes one
/// token-table write per interval instead of one per request. In memory, so a restart allows one
/// extra write per token.
#[derive(Clone, Debug, Default)]
pub struct TokenTouchThrottle {
    written: Arc<Mutex<HashMap<String, i64>>>,
}

impl TokenTouchThrottle {
    /// Seconds between `last_used_at` writes for one token.
    pub const INTERVAL_SECONDS: i64 = 60;

    /// Claims the token's next `last_used_at` write: true (and the write is recorded at `now`)
    /// when none happened in the last interval, false when the caller should skip the write.
    pub fn claim_write(&self, token_id: &str, now: i64) -> bool {
        let mut written = self
            .written
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match written.get(token_id) {
            Some(last) if now - last < Self::INTERVAL_SECONDS => false,
            _ => {
                written.insert(token_id.to_string(), now);
                true
            }
        }
    }
}

/// Reads one JSON row by id.
fn read_one<T: DeserializeOwned>(
    db: &Store,
    table: TableDefinition<'_, &str, &[u8]>,
    key: &str,
) -> DbResult<Option<T>> {
    let txn = db
        .begin_read()
        .context("Failed to begin the read transaction")?;
    let tbl = txn.open_table(table).context("Failed to open the table")?;
    match tbl.get(key).context("Failed to read the row")? {
        Some(guard) => Ok(Some(
            serde_json::from_slice(guard.value()).context("Failed to decode the row")?,
        )),
        None => Ok(None),
    }
}

/// Returns the stored settings, or the defaults when none were saved.
fn settings_or_default(stored: Option<Settings>) -> Settings {
    let mut settings = stored.unwrap_or_default();

    // An empty reasons list renders an empty "Why did you stop?" menu, so restore the defaults
    if settings.interrupt_reasons.is_empty() {
        settings.interrupt_reasons = Settings::default().interrupt_reasons;
    }
    settings
}

/// Writes one JSON row inside an open write transaction.
fn write_one<T: Serialize>(
    txn: &WriteTxn<'_>,
    table: TableDefinition<'_, &str, &[u8]>,
    key: &str,
    value: &T,
) -> DbResult<()> {
    let bytes = serde_json::to_vec(value).context("Failed to encode the row")?;
    let mut tbl = txn.open_table(table).context("Failed to open the table")?;
    tbl.insert(key, bytes.as_slice())
        .context("Failed to store the row")?;
    Ok(())
}

/// Loads a row, applies `f`, and stores it back. Returns false when the id is unknown.
fn mutate<T, F>(
    db: &Store,
    table: TableDefinition<'_, &str, &[u8]>,
    key: &str,
    f: F,
) -> DbResult<bool>
where
    T: Serialize + DeserializeOwned,
    F: FnOnce(&mut T),
{
    let txn = db
        .begin_write()
        .context("Failed to begin the write transaction")?;
    let found = {
        let mut tbl = txn.open_table(table).context("Failed to open the table")?;
        let current: Option<T> = tbl
            .get(key)
            .context("Failed to read the row")?
            .map(|guard| serde_json::from_slice(guard.value()))
            .transpose()
            .context("Failed to decode the row")?;
        match current {
            Some(mut value) => {
                f(&mut value);
                let bytes = serde_json::to_vec(&value).context("Failed to encode the row")?;
                tbl.insert(key, bytes.as_slice())
                    .context("Failed to store the row")?;
                true
            }
            None => false,
        }
    };
    txn.commit().context("Failed to commit the row")?;
    Ok(found)
}

/// Loads a task, applies `f`, stamps `updated_at`, and stores it back. Returns
/// false when the id is unknown. The change is the server's own and leaves the column, name,
/// size, labels and comments as they are.
fn mutate_task<F>(db: &Store, key: &str, f: F) -> DbResult<bool>
where
    F: FnOnce(&mut TaskRow),
{
    mutate_task_by(db, key, Actor::SYSTEM, f)
}

/// [`mutate_task`] for a change `actor` makes, whatever it touches.
fn mutate_task_by<F>(db: &Store, key: &str, actor: Actor<'_>, f: F) -> DbResult<bool>
where
    F: FnOnce(&mut TaskRow),
{
    mutate_task_as(db, key, OverQuota::Refuse, actor, f)
}

/// [`mutate_task_by`] for a change that `over` says whether a quota refuses.
fn mutate_task_as<F>(
    db: &Store,
    key: &str,
    over: OverQuota,
    actor: Actor<'_>,
    f: F,
) -> DbResult<bool>
where
    F: FnOnce(&mut TaskRow),
{
    let txn = db
        .begin_write()
        .context("Failed to begin the write transaction")?;
    {
        let mut tasks = txn
            .open_table(TASKS)
            .context("Failed to open the tasks table")?;
        let Some(mut task) = task_in(&tasks, key).context("Failed to read the task")? else {
            return Ok(false);
        };
        f(&mut task);
        task.updated_at = Some(Utc::now().to_rfc3339());
        txn_store_task(&txn, &mut tasks, &task, over, actor)?;
    }
    txn.commit().context("Failed to commit the task")?;
    Ok(true)
}

/// Reads one task row through an open table.
fn task_in<T>(tbl: &T, id: &str) -> DbResult<Option<TaskRow>>
where
    T: ReadableTable<&'static str, &'static [u8]>,
{
    tbl.get(id)
        .context("Failed to read the task")?
        .map(|guard| serde_json::from_slice(guard.value()))
        .transpose()
        .context("Failed to decode the task")
}

/// Reads one JSON row through an open table.
fn row_in<T, R>(tbl: &R, id: &str) -> DbResult<Option<T>>
where
    T: DeserializeOwned,
    R: ReadableTable<&'static str, &'static [u8]>,
{
    tbl.get(id)
        .context("Failed to read the row")?
        .map(|guard| serde_json::from_slice(guard.value()))
        .transpose()
        .context("Failed to decode the row")
}

/// A transaction that reads tables: a read transaction, or a write transaction before it commits.
trait Reads {
    /// Opens a table of JSON rows.
    fn rows(&self, table: Rows) -> DbResult<impl ReadableTable<&'static str, &'static [u8]> + '_>;

    /// Opens a multimap index.
    fn index(
        &self,
        index: Index,
    ) -> DbResult<impl ReadableMultimapTable<&'static str, &'static str> + '_>;

    /// Returns the bytes board `board_id` holds as kept, or 0 for a board with no count.
    fn board_bytes(&self, board_id: &str) -> DbResult<u64>;
}

impl Reads for ReadTransaction {
    fn rows(&self, table: Rows) -> DbResult<impl ReadableTable<&'static str, &'static [u8]> + '_> {
        self.open_table(table)
            .context("Failed to open the rows table")
    }

    fn index(
        &self,
        index: Index,
    ) -> DbResult<impl ReadableMultimapTable<&'static str, &'static str> + '_> {
        self.open_multimap_table(index)
            .context("Failed to open the index table")
    }

    fn board_bytes(&self, board_id: &str) -> DbResult<u64> {
        let table = self
            .open_table(BOARD_USAGE)
            .context("Failed to open the board usage table")?;
        let bytes = table
            .get(board_id)
            .context("Failed to read the board usage")?
            .map_or(0, |bytes| bytes.value());
        Ok(bytes)
    }
}

impl Reads for WriteTxn<'_> {
    fn rows(&self, table: Rows) -> DbResult<impl ReadableTable<&'static str, &'static [u8]> + '_> {
        self.open_table(table)
            .context("Failed to open the rows table")
    }

    fn index(
        &self,
        index: Index,
    ) -> DbResult<impl ReadableMultimapTable<&'static str, &'static str> + '_> {
        self.open_multimap_table(index)
            .context("Failed to open the index table")
    }

    fn board_bytes(&self, board_id: &str) -> DbResult<u64> {
        let table = self
            .open_table(BOARD_USAGE)
            .context("Failed to open the board usage table")?;
        let bytes = table
            .get(board_id)
            .context("Failed to read the board usage")?
            .map_or(0, |bytes| bytes.value());
        Ok(bytes)
    }
}

/// Reads one JSON row by id inside an open transaction.
fn read_in<T: DeserializeOwned>(txn: &impl Reads, table: Rows, id: &str) -> DbResult<Option<T>> {
    row_in(
        &txn.rows(table).context("Failed to open the rows table")?,
        id,
    )
}

/// Values stored under `key` in a multimap, read inside an open transaction.
fn index_in(txn: &impl Reads, index: Index, key: &str) -> DbResult<Vec<String>> {
    let tbl = txn.index(index).context("Failed to open the index table")?;
    let mut out = Vec::new();
    for guard in tbl.get(key).context("Failed to read the index")? {
        out.push(
            guard
                .context("Failed to read the index entry")?
                .value()
                .to_owned(),
        );
    }
    Ok(out)
}

/// Returns the board `id` when `account` owns it, read inside an open transaction.
fn owned_board_in(txn: &impl Reads, account: &AccountId, id: &str) -> DbResult<Option<BoardRow>> {
    Ok(read_in::<BoardRow>(txn, BOARDS, id)
        .context("Failed to read the board")?
        .filter(|board| board.owner_id == account.as_str()))
}

/// Returns the account that owns the board task `id` sits on, read inside an open transaction.
fn task_owner_in(txn: &impl Reads, id: &str) -> DbResult<Option<String>> {
    let Some(task) = read_in::<TaskRow>(txn, TASKS, id).context("Failed to read the task")? else {
        return Ok(None);
    };
    let Some(column) =
        read_in::<ColumnRow>(txn, COLUMNS, &task.column_id).context("Failed to read the column")?
    else {
        return Ok(None);
    };
    Ok(read_in::<BoardRow>(txn, BOARDS, &column.board_id)
        .context("Failed to read the board")?
        .map(|board| board.owner_id))
}

/// Returns the id of the board the task `id` sits on, read inside an open transaction.
fn task_board_in(txn: &impl Reads, id: &str) -> DbResult<Option<String>> {
    let Some(task) = read_in::<TaskRow>(txn, TASKS, id).context("Failed to read the task")? else {
        return Ok(None);
    };
    Ok(read_in::<ColumnRow>(txn, COLUMNS, &task.column_id)
        .context("Failed to read the column")?
        .map(|column| column.board_id))
}

/// What one board holds in task rows and attachment files, its recycle bin included.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardUse {
    /// Bytes of the board's task rows and their attachment files.
    pub bytes: u64,
    /// The part of `bytes` that the board's recycle bin holds.
    pub binned: u64,
    /// Bytes of the board's largest attachment file.
    pub largest_file: u64,
}

impl BoardUse {
    /// Adds the bytes of `task` and its attachment files.
    fn add_task(&mut self, task: &TaskRow) -> DbResult<()> {
        let row_len = serde_json::to_vec(task)
            .context("Failed to encode the task")?
            .len() as u64;
        self.bytes += row_board_bytes(row_len, &task.attachments);
        for attachment in &task.attachments {
            self.largest_file = self.largest_file.max(attachment.size);
        }
        Ok(())
    }
}

/// Returns the bytes a task row of `row_len` serialized bytes with `attachments` adds to its
/// board: the row plus each attachment file.
fn row_board_bytes(row_len: u64, attachments: &[TaskAttachment]) -> u64 {
    row_len
        + attachments
            .iter()
            .map(TaskAttachment::stored_bytes)
            .sum::<u64>()
}

/// Returns what board `board_id` holds in task rows, attachment files and its recycle bin, read
/// inside an open transaction.
///
/// Each file counts at the size its row records.
fn board_use_in(txn: &impl Reads, board_id: &str) -> DbResult<BoardUse> {
    let mut held = BoardUse::default();
    for column_id in
        index_in(txn, COLUMNS_BY_BOARD, board_id).context("Failed to list the columns")?
    {
        for task_id in
            index_in(txn, TASKS_BY_COLUMN, &column_id).context("Failed to list the tasks")?
        {
            if let Some(task) =
                read_in::<TaskRow>(txn, TASKS, &task_id).context("Failed to read the task")?
            {
                held.add_task(&task).context("Failed to measure the task")?;
            }
        }
    }
    for task_id in
        index_in(txn, BIN_BY_BOARD, board_id).context("Failed to list the binned tasks")?
    {
        if let Some(binned) =
            read_in::<BinRow>(txn, BIN, &task_id).context("Failed to read the binned task")?
        {
            let before = held.bytes;
            held.add_task(&binned.task)
                .context("Failed to measure the binned task")?;
            held.binned += held.bytes - before;
        }
    }
    Ok(held)
}

/// Refuses, with [`QuotaExceeded`], a write that adds `added` bytes to board `board_id` when that
/// leaves it past its owner's stored-bytes quota for one board, inside that transaction. Single
/// mode, the admin and the ownerless id have no quotas.
fn txn_refuse_board_over_bytes(txn: &impl Reads, board_id: &str, added: u64) -> DbResult<()> {
    let Some(board) =
        read_in::<BoardRow>(txn, BOARDS, board_id).context("Failed to read the board")?
    else {
        return Ok(());
    };
    let Some(quotas) =
        txn_member_quotas(txn, &board.owner_id).context("Failed to read the member quotas")?
    else {
        return Ok(());
    };
    let limit = quotas.limit(Quota::StoredMibPerBoard);
    let kept = txn
        .board_bytes(board_id)
        .context("Failed to read the kept board bytes")?;
    if kept.saturating_add(added) > u64::from(limit) * MIB {
        let held = board_use_in(txn, board_id).context("Failed to measure the board")?;
        let bound = if held.binned > 0 {
            Bound::BoardBytesWithBin
        } else {
            Bound::Quota(Quota::StoredMibPerBoard)
        };
        return Err(Box::new(QuotaExceeded {
            bound,
            limit: u64::from(limit),
        }));
    }
    Ok(())
}

/// What a count of a board's tasks by number reads of a task.
#[derive(Deserialize)]
struct TaskNumber {
    /// The task's number, absent on a task created without numbering.
    #[serde(default)]
    number: Option<String>,
}

/// Returns the highest number under `prefix` that a task of board `board_id` holds, in the board or
/// in its recycle bin, so a restored task never meets a number handed out again.
fn highest_number_in(txn: &impl Reads, board_id: &str, prefix: &str) -> DbResult<u64> {
    let highest = Cell::new(0);
    let note = |label: Option<&str>| {
        if let Some(number) = label.and_then(|label| Numbering::number_of(label, prefix)) {
            highest.set(highest.get().max(number));
        }
    };
    board_task_count_in(txn, board_id, |task: &TaskNumber| {
        note(task.number.as_deref());
        false
    })
    .context("Failed to count the tasks")?;
    for task_id in
        index_in(txn, BIN_BY_BOARD, board_id).context("Failed to list the binned tasks")?
    {
        if let Some(binned) =
            read_in::<BinRow>(txn, BIN, &task_id).context("Failed to read the binned task")?
        {
            note(binned.task.number.as_deref());
        }
    }
    Ok(highest.get())
}

/// Stores `numbering` in the config bag of `board`, or removes it with none.
fn txn_store_numbering(
    txn: &WriteTxn<'_>,
    board: &mut BoardRow,
    numbering: Option<&Numbering>,
) -> DbResult<()> {
    let mut config: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&board.config_json).unwrap_or_default();
    match numbering {
        Some(numbering) => {
            config.insert(
                NUMBERING_KEY.to_string(),
                serde_json::to_value(numbering).context("Failed to encode the numbering")?,
            );
        }
        None => {
            config.remove(NUMBERING_KEY);
        }
    }
    board.config_json =
        serde_json::to_string(&config).context("Failed to encode the board config")?;
    txn_store_board(txn, board, OverQuota::Allow)
}

/// Takes the next number of board `board_id`'s numbering inside an open write transaction and
/// returns its label, or none when the board has no numbering.
fn txn_take_task_number(txn: &WriteTxn<'_>, board_id: &str) -> DbResult<Option<String>> {
    let Some(mut board) =
        txn_read_one::<BoardRow>(txn, BOARDS, board_id).context("Failed to read the board")?
    else {
        return Ok(None);
    };
    let Some(mut numbering) = board.numbering() else {
        return Ok(None);
    };
    if numbering.next > MAX_NUMBERING_NUMBER {
        return Err(Box::new(NumberingExhausted));
    }
    let label = Numbering::label(&numbering.prefix, numbering.next);
    numbering.next += 1;
    txn_store_numbering(txn, &mut board, Some(&numbering))
        .context("Failed to store the board numbering")?;
    Ok(Some(label))
}

/// Counts the tasks of board `board_id` that `counts` picks, each read as `T`, inside an open
/// transaction.
fn board_task_count_in<T: DeserializeOwned>(
    txn: &impl Reads,
    board_id: &str,
    counts: impl Fn(&T) -> bool,
) -> DbResult<usize> {
    let mut count = 0;
    for column_id in
        index_in(txn, COLUMNS_BY_BOARD, board_id).context("Failed to list the columns")?
    {
        for task_id in
            index_in(txn, TASKS_BY_COLUMN, &column_id).context("Failed to list the tasks")?
        {
            if read_in::<T>(txn, TASKS, &task_id)
                .context("Failed to read the task")?
                .is_some_and(|task| counts(&task))
            {
                count += 1;
            }
        }
    }
    Ok(count)
}

/// Counts the tasks of board `board_id` that carry color `color_id`, read inside an open
/// transaction.
fn board_color_uses_in(txn: &impl Reads, board_id: &str, color_id: &str) -> DbResult<usize> {
    board_task_count_in(txn, board_id, |task: &TaskColor| {
        task.color_id.as_deref() == Some(color_id)
    })
}

/// The board a column belongs to, read inside a write transaction.
fn column_board_in(txn: &WriteTxn<'_>, column_id: &str) -> DbResult<Option<String>> {
    let columns = txn
        .open_table(COLUMNS)
        .context("Failed to open the columns table")?;
    let column: Option<ColumnRow> = columns
        .get(column_id)
        .context("Failed to read the column")?
        .map(|guard| serde_json::from_slice(guard.value()))
        .transpose()
        .context("Failed to decode the column")?;
    Ok(column.map(|column| column.board_id))
}

/// A board's field definitions by position, read inside a write
/// transaction.
fn board_fields_in(txn: &WriteTxn<'_>, board_id: &str) -> DbResult<Vec<FieldDefRow>> {
    let ids = txn_mmap_get(txn, FIELDS_BY_BOARD, board_id).context("Failed to list the fields")?;
    let defs = txn
        .open_table(FIELD_DEFS)
        .context("Failed to open the field definitions table")?;
    let mut fields = Vec::new();
    for id in ids {
        if let Some(guard) = defs
            .get(id.as_str())
            .context("Failed to read the field definition")?
        {
            fields.push(
                serde_json::from_slice::<FieldDefRow>(guard.value())
                    .context("Failed to decode the field definition")?,
            );
        }
    }
    fields.sort_by(|a, b| {
        a.position
            .cmp(&b.position)
            .then_with(|| a.created_at.cmp(&b.created_at))
    });
    Ok(fields)
}

/// What a task change reads besides the row, from the same write
/// transaction: the task's board, its field definitions and colors, and the
/// configured pomodoro length.
#[derive(Clone, Debug, Default)]
pub struct TaskContext {
    pub board_id: Option<String>,
    pub fields: Vec<FieldDefRow>,
    /// The board's colors as stored when the change runs.
    pub colors: Vec<ColorRow>,
    pub pomodoro_minutes: u32,
    /// The ids of the tasks that hold a parent link to this one, read for an epic and empty for
    /// any other task.
    pub child_ids: Vec<String>,
    /// How many of `child_ids` sit in a column that is not a Done column.
    pub open_children: usize,
}

/// Whether a task change also removes the parent link of each child of the task.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ChildLinks {
    /// Leaves the children linked.
    Keep,
    /// Deletes each child's parent link to the task in the same write.
    Remove,
}

/// Returns the ids of the tasks that hold a parent link to `epic_id`.
fn child_ids_in(
    txn: &WriteTxn<'_>,
    tasks: &impl ReadableTable<&'static str, &'static [u8]>,
    epic_id: &str,
) -> DbResult<Vec<String>> {
    let mut children = Vec::new();
    for holder_id in
        txn_mmap_get(txn, LINKS_BY_TARGET, epic_id).context("Failed to list the linked tasks")?
    {
        let Some(holder) = task_in(tasks, &holder_id).context("Failed to read the task")? else {
            continue;
        };
        if holder
            .links
            .iter()
            .any(|link| link.kind == LinkKind::Parent && link.target_id == epic_id)
        {
            children.push(holder_id);
        }
    }
    Ok(children)
}

/// Returns how many of `child_ids` sit in a column that is not a Done column, reading the task
/// rows from `tasks`, which the caller already holds open.
fn open_among(
    txn: &WriteTxn<'_>,
    tasks: &impl ReadableTable<&'static str, &'static [u8]>,
    child_ids: &[String],
) -> DbResult<usize> {
    let mut open = 0;
    for child_id in child_ids {
        let Some(child) = task_in(tasks, child_id).context("Failed to read the child task")? else {
            continue;
        };
        let column: Option<ColumnRow> =
            read_in(txn, COLUMNS, &child.column_id).context("Failed to read the child column")?;
        if !column.is_some_and(|column| column.is_done) {
            open += 1;
        }
    }
    Ok(open)
}

/// Returns how many children of `epic_id` sit in a column that is not a Done column, leaving out
/// the children in `finishing`, which are about to move into a Done column.
fn txn_open_children(txn: &impl Reads, epic_id: &str, finishing: &[String]) -> DbResult<usize> {
    let mut open = 0;
    for child_id in
        index_in(txn, LINKS_BY_TARGET, epic_id).context("Failed to list the linked tasks")?
    {
        if finishing.contains(&child_id) {
            continue;
        }
        let Some(child) =
            read_in::<TaskHead>(txn, TASKS, &child_id).context("Failed to read the child task")?
        else {
            continue;
        };
        if !child
            .links
            .iter()
            .any(|link| link.kind == LinkKind::Parent && link.target_id == epic_id)
        {
            continue;
        }
        let column: Option<ColumnRow> =
            read_in(txn, COLUMNS, &child.column_id).context("Failed to read the child column")?;
        if !column.is_some_and(|column| column.is_done) {
            open += 1;
        }
    }
    Ok(open)
}

/// Removes each child's parent link to `epic_id` and records a `link_removed` event on the child.
fn txn_unlink_children(
    txn: &WriteTxn<'_>,
    tasks: &mut redb::Table<'_, &'static str, &'static [u8]>,
    epic_id: &str,
    actor: Actor<'_>,
) -> DbResult<()> {
    let children = child_ids_in(txn, tasks, epic_id).context("Failed to list the child tasks")?;
    let epic_name = task_in(tasks, epic_id)
        .context("Failed to read the epic")?
        .map(|epic| epic.name);
    let mut by_target = txn
        .open_multimap_table(LINKS_BY_TARGET)
        .context("Failed to open the task links index")?;
    for child_id in children {
        let Some(mut child) = task_in(tasks, &child_id).context("Failed to read the child task")?
        else {
            continue;
        };
        let (removed, kept): (Vec<_>, Vec<_>) = child
            .links
            .into_iter()
            .partition(|link| link.kind == LinkKind::Parent && link.target_id == epic_id);
        child.links = kept;
        for link in &removed {
            let detail = link_event_detail(link, epic_name.as_deref(), |detail| {
                format!("Removed link {detail}")
            });
            push_event(&mut child, HistoryKind::LinkRemoved, detail, actor);
        }
        child.updated_at = Some(Utc::now().to_rfc3339());
        txn_store_task(txn, tasks, &child, OverQuota::Allow, actor)
            .context("Failed to store the unlinked child")?;
        if !child.links.iter().any(|link| link.target_id == epic_id) {
            by_target
                .remove(epic_id, child_id.as_str())
                .context("Failed to remove the child link")?;
        }
    }
    Ok(())
}

/// Points each open question choice of `task` at the column of the same name on `board_id`, and
/// clears a choice whose column the board lacks. A choice already on `board_id` stays.
fn remap_question_choices(txn: &WriteTxn<'_>, task: &mut TaskRow, board_id: &str) -> DbResult<()> {
    let target: Vec<ColumnRow> = txn_indexed_rows(txn, COLUMNS_BY_BOARD, board_id, COLUMNS)
        .context("Failed to read the board columns")?;
    for comment in &mut task.comments {
        let Some(question) = comment
            .question
            .as_mut()
            .filter(|question| question.answer.is_none())
        else {
            continue;
        };
        for choice in &mut question.choices {
            let Some(column_id) = choice.column_id.as_deref() else {
                continue;
            };
            if target.iter().any(|column| column.id == column_id) {
                continue;
            }
            let name = txn_read_one::<ColumnRow>(txn, COLUMNS, column_id)
                .context("Failed to read the column")?
                .map(|column| column.name);
            choice.column_id = name.and_then(|name| {
                target
                    .iter()
                    .find(|column| column.name == name)
                    .map(|column| column.id.clone())
            });
        }
    }
    Ok(())
}

fn task_context_in(txn: &WriteTxn<'_>, task: &TaskRow) -> DbResult<TaskContext> {
    let board_id =
        column_board_in(txn, &task.column_id).context("Failed to read the task's board")?;
    let fields = match &board_id {
        Some(board_id) => {
            board_fields_in(txn, board_id).context("Failed to read the board fields")?
        }
        None => Vec::new(),
    };
    let colors = match &board_id {
        Some(board_id) => txn_indexed_rows::<ColorRow>(txn, COLORS_BY_BOARD, board_id, TASK_COLORS)
            .context("Failed to read the board colors")?
            .into_iter()
            .map(ColorRow::with_palette_hexes)
            .collect(),
        None => Vec::new(),
    };
    let owner = match &board_id {
        Some(board_id) => read_in::<BoardRow>(txn, BOARDS, board_id)
            .context("Failed to read the board")?
            .map(|board| board.owner_id),
        None => None,
    };
    let settings: Option<Settings> = match owner {
        Some(owner) => txn_read_one(txn, ACCOUNT_SETTINGS, &owner)
            .context("Failed to read the account settings")?,
        None => None,
    };
    Ok(TaskContext {
        board_id,
        fields,
        colors,
        pomodoro_minutes: settings.unwrap_or_default().pomodoro_minutes,
        child_ids: Vec::new(),
        open_children: 0,
    })
}

/// How a task change ends.
enum RowWrite {
    /// Nothing changed; nothing is written.
    Skip,
    /// Stores the row with `updated_at` stamped.
    Stamp,
    /// Stores the row as is: a heartbeat changes only the lease.
    Keep,
}

impl RowWrite {
    /// Returns [`RowWrite::Stamp`] when the task changed and [`RowWrite::Skip`] otherwise.
    fn stamp_if(changed: bool) -> Self {
        if changed { Self::Stamp } else { Self::Skip }
    }
}

/// Removes every link to a task in `deleted` from the tasks that hold one,
/// and drops the deleted tasks' own index entries. Runs before the rows go.
fn unlink_deleted_tasks(txn: &WriteTxn<'_>, deleted: &[String]) -> DbResult<()> {
    let epics: Vec<String> = parent_epics(txn, deleted)
        .context("Failed to read the parent epics")?
        .into_iter()
        .filter(|epic| !deleted.contains(epic))
        .collect();
    let mut before =
        blocked_before(txn, &epics).context("Failed to read the blocked states of the epics")?;
    before.extend(
        blocked_before(txn, deleted)
            .context("Failed to read the blocked states of the deleted tasks")?,
    );
    before.retain(|id, _| !deleted.contains(id));
    unlink_deleted_rows(txn, deleted).context("Failed to unlink the deleted tasks")?;
    bump_flipped(txn, &before, deleted)
}

/// Removes every link to a task in `deleted` and drops those tasks' own index entries.
fn unlink_deleted_rows(txn: &WriteTxn<'_>, deleted: &[String]) -> DbResult<()> {
    let mut tasks = txn
        .open_table(TASKS)
        .context("Failed to open the tasks table")?;
    let mut by_target = txn
        .open_multimap_table(LINKS_BY_TARGET)
        .context("Failed to open the task links index")?;
    for id in deleted {
        let mut deleted_name = None;
        if let Some(task) = task_in(&tasks, id).context("Failed to read the deleted task")? {
            for link in &task.links {
                by_target
                    .remove(link.target_id.as_str(), id.as_str())
                    .context("Failed to remove the task link")?;
            }
            deleted_name = Some(task.name);
        }
        let mut holders = Vec::new();
        for guard in by_target
            .get(id.as_str())
            .context("Failed to read the linking tasks")?
        {
            holders.push(
                guard
                    .context("Failed to read the linking task")?
                    .value()
                    .to_owned(),
            );
        }
        for holder_id in holders.iter().filter(|h| !deleted.contains(h)) {
            if let Some(mut holder) =
                task_in(&tasks, holder_id).context("Failed to read the linking task")?
            {
                let (gone, kept) = std::mem::take(&mut holder.links)
                    .into_iter()
                    .partition(|link| link.target_id == *id);
                holder.links = kept;
                for link in gone {
                    let detail = link_event_detail(&link, deleted_name.as_deref(), |detail| {
                        format!("Removed link {detail} (task deleted)")
                    });
                    push_event(&mut holder, HistoryKind::LinkRemoved, detail, Actor::SYSTEM);
                }
                holder.updated_at = Some(Utc::now().to_rfc3339());
                txn_store_task(txn, &mut tasks, &holder, OverQuota::Allow, Actor::SYSTEM)
                    .context("Failed to store the unlinked task")?;
            }
        }
        by_target
            .remove_all(id.as_str())
            .context("Failed to remove the task links")?;
    }
    Ok(())
}

/// Tasks holding a `blocked_by` link to any of `targets`, read inside a
/// write transaction.
fn blocked_dependents(txn: &WriteTxn<'_>, targets: &[String]) -> DbResult<Vec<String>> {
    let mut holder_ids: Vec<String> = Vec::new();
    for target in targets {
        for holder_id in
            txn_mmap_get(txn, LINKS_BY_TARGET, target).context("Failed to list the linked tasks")?
        {
            if !holder_ids.contains(&holder_id) {
                holder_ids.push(holder_id);
            }
        }
    }
    let mut dependents = Vec::new();
    for holder_id in holder_ids {
        let Some(holder) = read_in::<TaskHead>(txn, TASKS, &holder_id)
            .context("Failed to read the holder task")?
        else {
            continue;
        };
        let blocked_by_target = holder
            .links
            .iter()
            .any(|link| link.kind.blocks_holder() && targets.contains(&link.target_id));
        if blocked_by_target {
            dependents.push(holder_id);
        }
    }
    Ok(dependents)
}

/// Each task's `blocked` value, read inside a write transaction.
fn blocked_states(txn: &WriteTxn<'_>, ids: &[String]) -> DbResult<HashMap<String, bool>> {
    let mut open = HashMap::new();
    let mut states = HashMap::new();
    for id in ids {
        let Some(task) = read_in::<TaskHead>(txn, TASKS, id).context("Failed to read the task")?
        else {
            continue;
        };
        states.insert(
            id.clone(),
            links_blocked_in(txn, &task.links, &mut open)
                .context("Failed to check the task's blockers")?,
        );
    }
    Ok(states)
}

/// Returns the `blocked` value of each task that depends on one of `targets`.
fn blocked_before(txn: &WriteTxn<'_>, targets: &[String]) -> DbResult<HashMap<String, bool>> {
    blocked_states(
        txn,
        &blocked_dependents(txn, targets).context("Failed to list the dependent tasks")?,
    )
}

/// Returns the epics that hold a `parent` link from any of `ids`, read inside a write
/// transaction.
fn parent_epics(txn: &WriteTxn<'_>, ids: &[String]) -> DbResult<Vec<String>> {
    let mut epics = Vec::new();
    for id in ids {
        let Some(task) = read_in::<TaskHead>(txn, TASKS, id).context("Failed to read the task")?
        else {
            continue;
        };
        for link in task
            .links
            .iter()
            .filter(|link| link.kind == LinkKind::Parent)
        {
            if !epics.contains(&link.target_id) {
                epics.push(link.target_id.clone());
            }
        }
    }
    Ok(epics)
}

/// Returns the `blocked` value of each task that depends on one of `ids` or on an epic one of
/// them is a child of, to catch a done epic's dependents flipping when a child opens or closes.
fn blocked_around(txn: &WriteTxn<'_>, ids: &[String]) -> DbResult<HashMap<String, bool>> {
    let mut targets = ids.to_vec();
    for epic in parent_epics(txn, ids).context("Failed to read the parent epics")? {
        if !targets.contains(&epic) {
            targets.push(epic);
        }
    }
    blocked_before(txn, &targets)
}

/// Returns true when a `blocked_by` link among `links` names a task that is still open, read inside
/// an open transaction. A task is open when it sits in a column that is neither done nor flagged
/// `clears_blockers`, or is an epic in such a column with an open child, unless it is a closed
/// epic. `open` remembers, by task id, whether a named task is open, so each is read once.
fn links_blocked_in(
    txn: &impl Reads,
    links: &[TaskLink],
    open: &mut HashMap<String, bool>,
) -> DbResult<bool> {
    for link in links.iter().filter(|link| link.kind.blocks_holder()) {
        let is_open = match open.get(&link.target_id) {
            Some(is_open) => *is_open,
            None => {
                let is_open = match read_in::<TaskColumn>(txn, TASKS, &link.target_id)
                    .context("Failed to read the blocking task")?
                {
                    Some(target) if target.kind == TaskKind::Epic && target.closed => false,
                    Some(target) => match read_in::<ColumnRow>(txn, COLUMNS, &target.column_id)
                        .context("Failed to read the blocking task's column")?
                    {
                        Some(column) if !column.is_done && !column.clears_blockers => true,
                        Some(_) => {
                            target.kind == TaskKind::Epic
                                && txn_open_children(txn, &link.target_id, &[])
                                    .context("Failed to count the open children")?
                                    > 0
                        }
                        None => false,
                    },
                    None => false,
                };
                open.insert(link.target_id.clone(), is_open);
                is_open
            }
        };
        if is_open {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Stamps `updated_at` on each task whose `blocked` value differs from `before`, inside the same
/// write transaction as the change, promotes each task that waits in a Waiting-stage column and is
/// no longer blocked, and demotes each task that sits in a Ready-stage column and is newly blocked.
/// `cleared` holds the ids of the tasks whose change freed them.
fn bump_flipped(
    txn: &WriteTxn<'_>,
    before: &HashMap<String, bool>,
    cleared: &[String],
) -> DbResult<()> {
    let flipped = stamp_flipped(txn, before).context("Failed to stamp the flipped tasks")?;
    for id in &flipped.freed {
        promote_waiting(txn, id, cleared).context("Failed to promote a waiting task")?;
    }
    for id in &flipped.blocked {
        demote_to_waiting(txn, id, None).context("Failed to demote a blocked task")?;
    }
    Ok(())
}

/// The tasks whose `blocked` value flipped, each list in id order.
#[derive(Debug, Default)]
struct Flipped {
    /// The tasks that were blocked and no longer are.
    freed: Vec<String>,
    /// The tasks that were not blocked and now are.
    blocked: Vec<String>,
}

/// Stamps `updated_at` on each task whose `blocked` value differs from `before` and returns the
/// ids of the ones that were freed and the ones that became blocked.
fn stamp_flipped(txn: &WriteTxn<'_>, before: &HashMap<String, bool>) -> DbResult<Flipped> {
    // Stamp every task whose blocked value flipped and note which way it went
    let ids: Vec<String> = before.keys().cloned().collect();
    let after = blocked_states(txn, &ids).context("Failed to read the blocked states")?;
    let mut flipped = Flipped::default();
    {
        let mut tasks = txn
            .open_table(TASKS)
            .context("Failed to open the task table")?;
        for (id, was_blocked) in before {
            if after.get(id) == Some(was_blocked) {
                continue;
            }
            if let Some(mut task) = task_in(&tasks, id).context("Failed to read a flipped task")? {
                task.updated_at = Some(Utc::now().to_rfc3339());
                txn_store_task(txn, &mut tasks, &task, OverQuota::Allow, Actor::SYSTEM)
                    .context("Failed to stamp a flipped task")?;
                if *was_blocked {
                    flipped.freed.push(id.clone());
                } else {
                    flipped.blocked.push(id.clone());
                }
            }
        }
    }

    // Sort the ids so moving them in order gives the same board on a rerun
    flipped.freed.sort();
    flipped.blocked.sort();
    Ok(flipped)
}

/// Tasks a link edit freed, each with the blockers its removal cleared, whose promotion waits
/// until the edit has added its links.
#[derive(Debug, Default)]
struct Deferred {
    freed: Vec<(String, Vec<String>)>,
}

impl Deferred {
    /// Promotes each freed task that no blocker holds after the whole edit.
    fn promote(&self, txn: &WriteTxn<'_>) -> DbResult<()> {
        let ids: Vec<String> = self.freed.iter().map(|(id, _)| id.clone()).collect();
        let still = blocked_states(txn, &ids).context("Failed to read the blocked states")?;
        for (id, cleared) in &self.freed {
            if still.get(id) == Some(&false) {
                promote_waiting(txn, id, cleared).context("Failed to promote a waiting task")?;
            }
        }
        Ok(())
    }
}

/// Returns the first column of `board_id`, in board order, whose stage is `stage`.
fn first_stage_column(
    txn: &WriteTxn<'_>,
    board_id: &str,
    stage: ColumnStage,
) -> DbResult<Option<ColumnRow>> {
    let mut columns: Vec<ColumnRow> = txn_indexed_rows(txn, COLUMNS_BY_BOARD, board_id, COLUMNS)
        .context("Failed to read the board's columns")?;
    columns.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
    Ok(columns
        .into_iter()
        .find(|column| column.stage == Some(stage)))
}

/// Returns the names of the blockers a holder with `links` lost: the tasks it still links to as a
/// blocker that are `cleared` or an epic of a `cleared` task. A link the change removed is gone
/// from `links`, so a single `cleared` task then names itself and several name nothing.
fn blocker_names(txn: &WriteTxn<'_>, links: &[TaskLink], cleared: &[String]) -> DbResult<String> {
    let epics = parent_epics(txn, cleared).context("Failed to read the cleared tasks' epics")?;
    let mut named: Vec<&String> = links
        .iter()
        .filter(|link| link.kind.blocks_holder())
        .map(|link| &link.target_id)
        .filter(|id| cleared.contains(*id) || epics.contains(*id))
        .collect();
    if named.is_empty() && cleared.len() == 1 {
        named.extend(cleared);
    }
    let mut names = Vec::new();
    for id in named {
        if let Some(task) =
            read_in::<TaskHead>(txn, TASKS, id).context("Failed to read a cleared blocker")?
        {
            names.push(task.name);
        }
    }
    Ok(names.join(", "))
}

/// Moves `task` to the bottom of `target` as the system, with a `moved` event that says why.
fn move_as_system(
    txn: &WriteTxn<'_>,
    task: &TaskRow,
    from: &ColumnRow,
    target: &ColumnRow,
    reason: &str,
) -> DbResult<()> {
    let detail = format!("Moved from {} to {}: {reason}", from.name, target.name);
    let guards = MoveGuards {
        event: Some(&detail),
        allow_over_quota: true,
        ..MoveGuards::default()
    };
    Db::move_in(
        txn,
        &task.id,
        &target.id,
        None,
        f64::MAX,
        guards,
        Actor::SYSTEM,
    )
    .context("Failed to move the task as the system")?;
    Ok(())
}

/// Moves a task that waits in a Waiting-stage column and is no longer blocked to the bottom of the
/// board's first Ready-stage column. A task with a locking label, a task Ready's entry rule
/// refuses and a board with no Ready-stage column leave it where it is, and WIP limits are
/// ignored.
fn promote_waiting(txn: &WriteTxn<'_>, task_id: &str, cleared: &[String]) -> DbResult<()> {
    let Some(task) =
        txn_read_one::<TaskRow>(txn, TASKS, task_id).context("Failed to read the task")?
    else {
        return Ok(());
    };
    let Some(column) = txn_read_one::<ColumnRow>(txn, COLUMNS, &task.column_id)
        .context("Failed to read the task's column")?
    else {
        return Ok(());
    };
    if column.stage != Some(ColumnStage::Waiting) {
        return Ok(());
    }
    let Some(ready) = first_stage_column(txn, &column.board_id, ColumnStage::Ready)
        .context("Failed to find the Ready column")?
    else {
        return Ok(());
    };
    let rules = txn_read_one::<BoardRow>(txn, BOARDS, &column.board_id)
        .context("Failed to read the board")?
        .map(|board| rules::ColumnRules::from_config(&board.config_json))
        .unwrap_or_default();
    if rules.locks(&task.labels) {
        return Ok(());
    }
    if let Some(rule) = rules.rule_for(&ready.id)
        && !rules::violations(rule, &task.description, task.subtasks.len(), &task.fields).is_empty()
    {
        return Ok(());
    }
    let names =
        blocker_names(txn, &task.links, cleared).context("Failed to name the cleared blockers")?;
    let reason = if names.is_empty() {
        "its last blocker cleared".to_string()
    } else {
        format!("blocker {names} cleared")
    };
    move_as_system(txn, &task, &column, &ready, &reason)
}

/// Returns whether `holder` is stacked on `blocker_id` by the board's stacking field: the field's
/// trimmed text on the holder is a non-empty start of the blocker's id. A key the board no longer
/// defines marks nothing.
fn stacked_on(
    txn: &WriteTxn<'_>,
    board: &BoardRow,
    holder: &TaskRow,
    blocker_id: &str,
) -> DbResult<bool> {
    let Some(key) = board.stacking_field() else {
        return Ok(false);
    };
    if !board_fields_in(txn, &board.id)
        .context("Failed to read the board's fields")?
        .iter()
        .any(|field| field.key == key)
    {
        return Ok(false);
    }
    let text = holder
        .fields
        .get(&key)
        .and_then(serde_json::Value::as_str)
        .map_or("", str::trim);
    Ok(!text.is_empty() && blocker_id.starts_with(text))
}

/// Moves a task that sits in a Ready-stage column and has an open blocker to the bottom of the
/// board's first Waiting-stage column, unless the board's stacking field marks it as stacked on
/// that blocker. `only` names the one link to judge, and `None` judges every `blocked_by` link the
/// task stores and moves it for the first open one it is not stacked on. A locked task, a board
/// with no Waiting-stage column and a board whose first Waiting-stage column is a done column
/// leave it where it is.
fn demote_to_waiting(txn: &WriteTxn<'_>, holder_id: &str, only: Option<&TaskLink>) -> DbResult<()> {
    let Some(holder) =
        txn_read_one::<TaskRow>(txn, TASKS, holder_id).context("Failed to read the holder")?
    else {
        return Ok(());
    };
    let Some(column) = txn_read_one::<ColumnRow>(txn, COLUMNS, &holder.column_id)
        .context("Failed to read the holder's column")?
    else {
        return Ok(());
    };
    if column.stage != Some(ColumnStage::Ready) {
        return Ok(());
    }

    // Collect the links that hold the task on an open blocker
    let links = only.map_or(holder.links.as_slice(), std::slice::from_ref);
    let mut open = HashMap::new();
    let mut blocking = Vec::new();
    for link in links.iter().filter(|link| link.kind.blocks_holder()) {
        if links_blocked_in(txn, std::slice::from_ref(link), &mut open)
            .context("Failed to check whether the blocker is open")?
        {
            blocking.push(link);
        }
    }
    if blocking.is_empty() {
        return Ok(());
    }
    let Some(waiting) = first_stage_column(txn, &column.board_id, ColumnStage::Waiting)
        .context("Failed to find the Waiting column")?
    else {
        return Ok(());
    };
    if waiting.is_done {
        return Ok(());
    }
    let Some(board) = txn_read_one::<BoardRow>(txn, BOARDS, &column.board_id)
        .context("Failed to read the board")?
    else {
        return Ok(());
    };
    if rules::ColumnRules::from_config(&board.config_json).locks(&holder.labels) {
        return Ok(());
    }

    // Pick the first blocker the task is not stacked on
    let mut unstacked = None;
    for link in blocking {
        if !stacked_on(txn, &board, &holder, &link.target_id)
            .context("Failed to check the stacking field")?
        {
            unstacked = Some(link);
            break;
        }
    }
    let Some(link) = unstacked else {
        return Ok(());
    };
    let name = read_in::<TaskHead>(txn, TASKS, &link.target_id)
        .context("Failed to read the blocker")?
        .map_or_else(|| link.target_id.clone(), |blocker| blocker.name);
    move_as_system(
        txn,
        &holder,
        &column,
        &waiting,
        &format!("blocked by {name}"),
    )
}

/// Makes `completed_at` agree with the column's done flag for every task in it: stamp those without
/// one when the column is done, clear it when the column is not. `updated_at` is left alone so the
/// ready feed still lists only blocked dependents.
fn restamp_column_tasks(txn: &WriteTxn<'_>, column_id: &str, is_done: bool) -> DbResult<()> {
    let ids = txn_mmap_get(txn, TASKS_BY_COLUMN, column_id)
        .context("Failed to read the column's tasks")?;
    let mut tasks = txn
        .open_table(TASKS)
        .context("Failed to open the tasks table")?;
    for id in ids {
        let Some(mut task) = task_in(&tasks, &id).context("Failed to read the task")? else {
            continue;
        };
        if !task.is_work() || task.completed_at.is_some() == is_done {
            continue;
        }
        task.completed_at = is_done.then(|| Utc::now().to_rfc3339());
        txn_store_task(txn, &mut tasks, &task, OverQuota::Allow, Actor::SYSTEM)
            .context("Failed to store the restamped task")?;
    }
    Ok(())
}

/// True when following `blocked_by` links from `from` reaches `to`.
fn blocked_by_reaches<T>(tbl: &T, from: &str, to: &str) -> DbResult<bool>
where
    T: ReadableTable<&'static str, &'static [u8]>,
{
    let mut pending = vec![from.to_string()];
    let mut seen = std::collections::HashSet::new();
    while let Some(id) = pending.pop() {
        if id == to {
            return Ok(true);
        }
        if !seen.insert(id.clone()) {
            continue;
        }
        if let Some(task) = task_in(tbl, &id).context("Failed to read the task")? {
            pending.extend(
                task.links
                    .iter()
                    .filter(|link| link.kind.blocks_holder())
                    .map(|link| link.target_id.clone()),
            );
        }
    }
    Ok(false)
}

/// Returns whether `to` is `from` or one of the umbrellas above it, following `parent` links.
fn parent_chain_reaches<T>(tbl: &T, from: &str, to: &str) -> DbResult<bool>
where
    T: ReadableTable<&'static str, &'static [u8]>,
{
    let mut seen = std::collections::HashSet::new();
    let mut current = Some(from.to_string());
    while let Some(id) = current {
        if id == to {
            return Ok(true);
        }
        if !seen.insert(id.clone()) {
            break;
        }
        current = task_in(tbl, &id)
            .context("Failed to read the task")?
            .and_then(|task| {
                task.links
                    .iter()
                    .find(|link| link.kind == LinkKind::Parent)
                    .map(|link| link.target_id.clone())
            });
    }
    Ok(false)
}

/// Most characters of each text a history event stores: its detail, its actor and its token name.
pub const MAX_HISTORY_TEXT_CHARS: usize = 200;

/// Returns `text` as a history event stores it: whole when it holds at most
/// [`MAX_HISTORY_TEXT_CHARS`] characters, else cut to that many with an ellipsis as the last.
#[must_use]
fn history_text(text: &str) -> String {
    cut_text(text, MAX_HISTORY_TEXT_CHARS)
}

/// Returns `text` whole when it holds at most `max` characters, else cut to that many with an
/// ellipsis as the last. A `max` of zero leaves only the ellipsis.
#[must_use]
fn cut_text(text: &str, max: usize) -> String {
    if text.char_indices().nth(max).is_none() {
        return text.to_string();
    }
    let kept: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{kept}…")
}

/// Returns the minutes `account` logged on a task inside `txn`.
fn txn_account_minutes(txn: &WriteTxn<'_>, account: &str, task_id: &str) -> DbResult<i64> {
    let mut total = 0;
    for entry_id in
        txn_mmap_get(txn, ENTRIES_BY_TASK, task_id).context("Failed to read the task's entries")?
    {
        if let Some(held) = txn_read_one::<TimeEntryRow>(txn, TIME_ENTRIES, &entry_id)
            .context("Failed to read the time entry")?
            && held.account_id == account
        {
            total += held.minutes;
        }
    }
    Ok(total)
}

/// Who pays for a history event and whether a quota refuses the write that stores it.
#[derive(Copy, Clone)]
struct EventCharge<'a> {
    /// The account that pays for the event, or [`None`] for the board owner.
    paid_by: Option<&'a str>,
    /// Whether a quota refuses the write.
    over: OverQuota,
}

/// Appends a history event that changed a value to the task `task_id` inside `txn`, storing the
/// task under `charge`. Returns false, writing nothing, when the task does not exist.
fn txn_push_task_event(
    txn: &WriteTxn<'_>,
    task_id: &str,
    kind: HistoryKind,
    detail: &str,
    actor: Actor<'_>,
    change: EventChange,
    charge: EventCharge<'_>,
) -> DbResult<bool> {
    let EventCharge { paid_by, over } = charge;
    let mut tasks = txn
        .open_table(TASKS)
        .context("Failed to open the tasks table")?;
    let Some(mut task) = task_in(&tasks, task_id).context("Failed to read the task")? else {
        return Ok(false);
    };
    push_change_event(&mut task, kind, detail.to_string(), actor, change);
    if let Some(event) = task.history.last_mut() {
        event.paid_by = paid_by
            .filter(|payer| !payer.is_empty())
            .map(str::to_string);
    }
    task.updated_at = Some(Utc::now().to_rfc3339());
    txn_store_task(txn, &mut tasks, &task, over, actor)?;
    Ok(true)
}

/// [`push_event`] for an event that changed a value, recording `change` on it.
pub fn push_change_event(
    task: &mut TaskRow,
    kind: HistoryKind,
    detail: String,
    actor: Actor<'_>,
    change: EventChange,
) {
    push_event(task, kind, detail, actor);
    record_change(task, change);
}

/// Records `change` on the newest history event of `task`, if it has one.
fn record_change(task: &mut TaskRow, change: EventChange) {
    if let Some(event) = task.history.last_mut() {
        event.from = change.from.as_deref().map(history_text);
        event.to = change.to.as_deref().map(history_text);
    }
    if let Some(previous) = change.from {
        record_description(task, previous);
    }
}

/// Keeps `previous` whole on the newest history event of `task` when it is a description update.
fn record_description(task: &mut TaskRow, previous: String) {
    if let Some(event) = task
        .history
        .last_mut()
        .filter(|event| event.kind == HistoryKind::DescriptionUpdated)
    {
        event.previous_description = Some(previous);
    }
}

/// Appends a history event, dropping the oldest past the cap.
pub fn push_event(task: &mut TaskRow, kind: HistoryKind, detail: String, actor: Actor<'_>) {
    push_column_event(task, kind, detail, actor, None);
}

/// [`push_event`] for an event that puts the task in `column_id`, so reports follow the column
/// through renames. Every text the event records is cut to [`MAX_HISTORY_TEXT_CHARS`].
pub fn push_column_event(
    task: &mut TaskRow,
    kind: HistoryKind,
    detail: String,
    actor: Actor<'_>,
    column_id: Option<&str>,
) {
    task.history.push(TaskEvent {
        id: Uuid::new_v4().to_string(),
        kind,
        detail: history_text(&detail),
        actor: history_text(actor.name),
        created_at: Utc::now().to_rfc3339(),
        column_id: column_id.map(str::to_string),
        token_name: actor.token_name.map(history_text),
        from: None,
        to: None,
        parent_token: actor.parent_token.cloned(),
        stamp: actor
            .stamp
            .map_or_else(RoleStamp::default, |stamp| RoleStamp {
                role_id: stamp.role_id.as_deref().map(history_text),
                role_name: stamp.role_name.as_deref().map(history_text),
                label: stamp.label.as_deref().map(history_text),
            }),
        paid_by: None,
        previous_description: None,
    });
    let len = task.history.len();
    if len > Db::MAX_HISTORY_EVENTS {
        task.history.drain(..len - Db::MAX_HISTORY_EVENTS);
    }
}

/// Labels trimmed, with empties and duplicates dropped, order kept.
pub fn clean_labels(labels: &[String]) -> Vec<String> {
    let mut clean: Vec<String> = Vec::new();
    for label in labels {
        let label = label.trim().to_string();
        if !label.is_empty() && !clean.contains(&label) {
            clean.push(label);
        }
    }
    clean
}

/// Replaces the label `old` by `new` in `labels`, keeping the order and dropping a repeat of
/// `new`, and returns whether `labels` held `old`.
fn rename_label(labels: &mut Vec<String>, old: &str, new: &str) -> bool {
    if !labels.iter().any(|label| label == old) {
        return false;
    }
    let mut renamed: Vec<String> = Vec::with_capacity(labels.len());
    for label in labels.drain(..) {
        let label = if label == old { new.to_string() } else { label };
        if !renamed.contains(&label) {
            renamed.push(label);
        }
    }
    *labels = renamed;
    true
}

/// Drops every copy of `label` from `labels` and returns whether `labels` held it.
fn remove_label(labels: &mut Vec<String>, label: &str) -> bool {
    let before = labels.len();
    labels.retain(|held| held != label);
    labels.len() != before
}

/// The rows of one board that store a label name, read for a rename or a delete.
struct LabelHolders {
    /// Every task of the board.
    tasks: Vec<TaskRow>,
    /// The time entries of those tasks.
    entries: Vec<TimeEntryRow>,
    /// The labels on the board's binned tasks and their time entries.
    bin: Vec<String>,
}

impl LabelHolders {
    /// Returns every label the rows hold.
    fn labels(&self) -> impl Iterator<Item = &str> {
        let tasks = self.tasks.iter().flat_map(|task| &task.labels);
        let entries = self.entries.iter().flat_map(|entry| &entry.labels);
        tasks.chain(entries).chain(&self.bin).map(String::as_str)
    }

    /// Reports whether a row or the board's label settings hold `label`.
    fn carries(&self, settings: &LabelSettings, label: &str) -> bool {
        settings.holds(label) || self.labels().any(|held| held == label)
    }

    /// Reports whether a row holds a spelling of `label` that differs only in case or space.
    fn spells_otherwise(&self, label: &str) -> bool {
        let key = label.trim().to_lowercase();
        self.labels()
            .any(|held| held != label && held.trim().to_lowercase() == key)
    }
}

/// Reads the rows of board `board_id` that store a label name inside an open write transaction.
fn txn_label_holders(txn: &WriteTxn<'_>, board_id: &str) -> DbResult<LabelHolders> {
    let mut task_ids = Vec::new();
    let column_ids =
        txn_mmap_get(txn, COLUMNS_BY_BOARD, board_id).context("Failed to list the columns")?;
    for column_id in column_ids {
        task_ids.extend(
            txn_mmap_get(txn, TASKS_BY_COLUMN, &column_id).context("Failed to list the tasks")?,
        );
    }
    let mut tasks = Vec::new();
    {
        let table = txn
            .open_table(TASKS)
            .context("Failed to open the tasks table")?;
        for task_id in &task_ids {
            tasks.extend(task_in(&table, task_id).context("Failed to read a task")?);
        }
    }
    let mut entries = Vec::new();
    for task_id in &task_ids {
        let ids = txn_mmap_get(txn, ENTRIES_BY_TASK, task_id)
            .context("Failed to list the time entries")?;
        for entry_id in ids {
            entries.extend(
                txn_read_one::<TimeEntryRow>(txn, TIME_ENTRIES, &entry_id)
                    .context("Failed to read a time entry")?,
            );
        }
    }
    let bin = txn_bin_labels(txn, board_id).context("Failed to read the board's binned labels")?;
    Ok(LabelHolders {
        tasks,
        entries,
        bin,
    })
}

/// What renaming a board label did.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LabelRename {
    Renamed,
    Missing,
    Taken,
}

/// What adding a board label did.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LabelAdd {
    Added,
    Missing,
    Taken,
    Full,
}

/// An hour estimate rounded to two decimals to avoid float noise.
pub fn round_estimate(hours: f64) -> f64 {
    (hours * 100.0).round() / 100.0
}

/// Merges `patch` into a task's metadata by top-level key: each key
/// replaces the stored one, a null value deletes it, and a None `patch`
/// clears everything; an empty result is stored as None. Returns false,
/// leaving the task untouched, when the merged object would exceed
/// [`Db::MAX_METADATA_BYTES`].
pub fn merge_metadata(
    task: &mut TaskRow,
    patch: Option<&serde_json::Map<String, serde_json::Value>>,
) -> bool {
    let merged = patch.and_then(|patch| {
        let mut merged = task.metadata.clone().unwrap_or_default();
        for (key, value) in patch {
            if value.is_null() {
                merged.remove(key);
            } else {
                merged.insert(key.clone(), value.clone());
            }
        }
        Some(merged).filter(|merged| !merged.is_empty())
    });
    let size = merged.as_ref().map_or(0, |merged| {
        serde_json::to_vec(merged).map_or(usize::MAX, |raw| raw.len())
    });
    if size > Db::MAX_METADATA_BYTES {
        return false;
    }
    task.metadata = merged;
    true
}

/// Keeps each field value whose key `defs` defines and whose value is valid
/// there, normalized; removes and returns the rest.
pub(crate) fn carry_fields(
    fields: &mut serde_json::Map<String, serde_json::Value>,
    defs: &[FieldDefRow],
) -> serde_json::Map<String, serde_json::Value> {
    let mut dropped = serde_json::Map::new();
    for (key, value) in std::mem::take(fields) {
        let carried = defs
            .iter()
            .find(|def| def.key == key)
            .and_then(|def| def.check_value(&value).ok());
        match carried {
            Some(value) => {
                fields.insert(key, value);
            }
            None => {
                dropped.insert(key, value);
            }
        }
    }
    dropped
}

/// Returns the history detail of a link event, `wrap` applied to the link's own detail such as
/// `blocked_by "Write docs" (<target id>)`. The target's name is cut so the whole detail fits in
/// [`MAX_HISTORY_TEXT_CHARS`] with its id intact.
fn link_event_detail(
    link: &TaskLink,
    target_name: Option<&str>,
    wrap: impl Fn(&str) -> String,
) -> String {
    let kind = match link.kind {
        LinkKind::BlockedBy => "blocked_by",
        LinkKind::Blocks => "blocks",
        LinkKind::Related => "related",
        LinkKind::Parent => "parent",
        LinkKind::Child => "child",
    };
    let id = &link.target_id;
    let Some(name) = target_name else {
        return wrap(&format!("{kind} {id}"));
    };
    let frame = wrap(&format!("{kind} \"\" ({id})")).chars().count();
    let name = cut_text(name, MAX_HISTORY_TEXT_CHARS.saturating_sub(frame));
    wrap(&format!("{kind} \"{name}\" ({id})"))
}

/// Records `kind` on the task `link` targets, worded as that task sees the link held by
/// `holder`, and stores it. A target that is gone is skipped.
fn txn_log_link_on_target(
    txn: &WriteTxn<'_>,
    tasks: &mut redb::Table<'_, &'static str, &'static [u8]>,
    holder: &TaskRow,
    link: &TaskLink,
    kind: HistoryKind,
    verb: &str,
    actor: Actor<'_>,
) -> DbResult<()> {
    let Some(mut target) =
        task_in(tasks, &link.target_id).context("Failed to read the linked task")?
    else {
        return Ok(());
    };
    let seen = TaskLink {
        kind: link.kind.seen_by_target(),
        target_id: holder.id.clone(),
        ..link.clone()
    };
    let detail = link_event_detail(&seen, Some(&holder.name), |detail| {
        format!("{verb} link {detail}")
    });
    push_event(&mut target, kind, detail, actor);
    target.updated_at = Some(Utc::now().to_rfc3339());
    txn_store_task(txn, tasks, &target, OverQuota::Allow, actor)
}

/// Returns whether an event of `kind` puts the task in a column.
fn puts_in_column(kind: HistoryKind) -> bool {
    matches!(
        kind,
        HistoryKind::Created | HistoryKind::Moved | HistoryKind::Restored
    )
}

/// Returns `event`, which put the task in a column on a board outside the token's set, without
/// the names and ids of that board.
fn redact_placed_outside(mut event: TaskEvent) -> TaskEvent {
    event.detail = match event.kind {
        HistoryKind::Created => "Created on another board",
        HistoryKind::Restored => "Restored on another board",
        _ => "Moved to another board",
    }
    .to_string();
    event.column_id = None;
    event.from = None;
    event.to = None;
    event
}

/// Returns the `moved` event `event`, which took the task from a board outside the token's set,
/// without the names of that board.
fn redact_left_outside(mut event: TaskEvent) -> TaskEvent {
    event.detail = "Moved from another board".to_string();
    event.from = None;
    event
}

/// Returns the `deleted` event `event`, which took the task off a board outside the token's set,
/// without the names of that board.
fn redact_deleted_outside(mut event: TaskEvent) -> TaskEvent {
    event.detail = "Deleted from another board".to_string();
    event
}

/// Returns the events of `history` that `shows` lets through, with the names and ids of a board
/// outside the token's set taken out of the events that put the task in a column on it or took it
/// from it. `outside` tells whether a column sits on such a board.
fn redacted_history(
    history: impl IntoIterator<Item = TaskEvent>,
    mut shows: impl FnMut(&TaskEvent) -> DbResult<bool>,
    mut outside: impl FnMut(&str) -> DbResult<bool>,
) -> DbResult<Vec<TaskEvent>> {
    let mut visible = Vec::new();
    let mut left_outside = false;
    for event in history {
        if !shows(&event).context("Failed to check whether the event shows")? {
            continue;
        }
        let column = event
            .column_id
            .clone()
            .filter(|_| puts_in_column(event.kind));
        let Some(column) = column else {
            visible.push(if left_outside && event.kind == HistoryKind::Deleted {
                redact_deleted_outside(event)
            } else {
                event
            });
            continue;
        };
        let here = outside(&column).context("Failed to check the column's board")?;
        visible.push(if here {
            redact_placed_outside(event)
        } else if left_outside && event.kind == HistoryKind::Moved {
            redact_left_outside(event)
        } else {
            event
        });
        left_outside = here;
    }
    Ok(visible)
}

/// Returns the last word of a link event's detail: the id of the task it names, or a word no id
/// matches when the other task is gone. Any other event names none.
fn link_event_target(event: &TaskEvent) -> Option<&str> {
    matches!(
        event.kind,
        HistoryKind::LinkAdded | HistoryKind::LinkRemoved
    )
    .then(|| {
        event
            .detail
            .rsplit([' ', '(', ')'])
            .find(|word| !word.is_empty())
    })
    .flatten()
}

/// Ends the owner's lease at `now`, which keeps its name.
fn end_lease(task: &mut TaskRow, now: chrono::DateTime<Utc>) {
    if let Some(owner) = task.owner.as_mut() {
        owner.lease_expires_at = Some(now.to_rfc3339());
    }
}

fn lease_end(now: chrono::DateTime<Utc>, ttl_seconds: i64) -> String {
    (now + chrono::Duration::seconds(ttl_seconds)).to_rfc3339()
}

/// Renews the live lease of the holder who already owns the task. The fence and `since` stay, and
/// the lease end and, when the request sends one, the role change.
fn renew_own_lease(
    task: &mut TaskRow,
    request: &GrabRequest,
    live: Owner,
    lease: Option<String>,
) -> OwnerOutcome {
    let renewed = Owner {
        holder: request.holder.clone(),
        lease_expires_at: lease,
        role: request.role.clone().or(live.role),
        since: live.since,
    };
    task.owner = Some(renewed.clone());
    OwnerOutcome::Granted(renewed, task.claim_fence)
}

fn mmap_insert(
    txn: &WriteTxn<'_>,
    table: MultimapTableDefinition<'_, &str, &str>,
    key: &str,
    value: &str,
) -> DbResult<()> {
    let mut tbl = txn
        .open_multimap_table(table)
        .context("Failed to open the index table")?;
    tbl.insert(key, value)
        .context("Failed to add the index entry")?;
    Ok(())
}

fn mmap_remove(
    txn: &WriteTxn<'_>,
    table: MultimapTableDefinition<'_, &str, &str>,
    key: &str,
    value: &str,
) -> DbResult<()> {
    let mut tbl = txn
        .open_multimap_table(table)
        .context("Failed to open the index table")?;
    tbl.remove(key, value)
        .context("Failed to remove the index entry")?;
    Ok(())
}

fn mmap_get(
    db: &Store,
    table: MultimapTableDefinition<'_, &str, &str>,
    key: &str,
) -> DbResult<Vec<String>> {
    let txn = db
        .begin_read()
        .context("Failed to begin the read transaction")?;
    let tbl = txn
        .open_multimap_table(table)
        .context("Failed to open the index table")?;
    let mut out = Vec::new();
    for guard in tbl.get(key).context("Failed to read the index entries")? {
        out.push(
            guard
                .context("Failed to read an index entry")?
                .value()
                .to_owned(),
        );
    }
    Ok(out)
}

// Read-modify-write paths read through their own write transaction, so no write committed by
// another caller in between is overwritten.

/// Returns whether `owner` has an unarchived board other than `except`, read inside an open write
/// transaction.
fn other_active_board_exists(txn: &WriteTxn<'_>, owner: &str, except: &str) -> DbResult<bool> {
    for board in txn_owner_boards(txn, owner).context("Failed to read the owner's boards")? {
        if board.id != except && !board.config_bool("archived") {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Removes `board` and everything in it inside an open write transaction: columns, swimlanes,
/// tasks, time entries, task colors, fields and webhooks with their queued events, and its
/// owner's active timer when it runs on one of its tasks. Returns the ids of its attachments,
/// whose files the caller deletes once the transaction commits.
fn txn_remove_board(txn: &WriteTxn<'_>, board: &BoardRow) -> DbResult<Vec<String>> {
    let id = board.id.as_str();
    let column_ids =
        txn_mmap_get(txn, COLUMNS_BY_BOARD, id).context("Failed to list the board's columns")?;
    let swimlane_ids = txn_mmap_get(txn, SWIMLANES_BY_BOARD, id)
        .context("Failed to list the board's swimlanes")?;
    let color_ids =
        txn_mmap_get(txn, COLORS_BY_BOARD, id).context("Failed to list the board's colors")?;
    let field_ids =
        txn_mmap_get(txn, FIELDS_BY_BOARD, id).context("Failed to list the board's fields")?;
    let webhook_ids =
        txn_mmap_get(txn, WEBHOOKS_BY_BOARD, id).context("Failed to list the board's webhooks")?;
    let inbound_ids = txn_mmap_get(txn, INBOUND_BY_BOARD, id)
        .context("Failed to list the board's inbound addresses")?;
    for webhook_id in &webhook_ids {
        txn_remove_webhook_outbox(txn, webhook_id)
            .context("Failed to remove the webhook's outbox")?;
    }
    let mut task_ids: Vec<String> = Vec::new();
    let mut entry_ids: Vec<String> = Vec::new();
    for column_id in &column_ids {
        for task_id in txn_mmap_get(txn, TASKS_BY_COLUMN, column_id)
            .context("Failed to list the column's tasks")?
        {
            entry_ids.extend(
                txn_mmap_get(txn, ENTRIES_BY_TASK, &task_id)
                    .context("Failed to list the task's entries")?,
            );
            task_ids.push(task_id);
        }
    }
    let tasks_freed =
        txn_task_bytes(txn, &task_ids).context("Failed to measure the board's tasks")?;
    tasks_freed
        .release_payers(txn)
        .context("Failed to release the task payers")?;
    let freed = tasks_freed.owner
        + txn_rows_bytes(txn, BOARDS, &[id.to_string()]).context("Failed to measure the board")?
        + txn_rows_bytes(txn, COLUMNS, &column_ids).context("Failed to measure the columns")?
        + txn_rows_bytes(txn, SWIMLANES, &swimlane_ids)
            .context("Failed to measure the swimlanes")?
        + txn_rows_bytes(txn, TASK_COLORS, &color_ids).context("Failed to measure the colors")?
        + txn_rows_bytes(txn, FIELD_DEFS, &field_ids).context("Failed to measure the fields")?
        + txn_rows_bytes(txn, WEBHOOKS, &webhook_ids).context("Failed to measure the webhooks")?
        + txn_rows_bytes(txn, INBOUND_ADDRESSES, &inbound_ids)
            .context("Failed to measure the inbound addresses")?;
    let mut attachment_ids =
        txn_attachment_ids(txn, &task_ids).context("Failed to list the attachments")?;
    unlink_deleted_tasks(txn, &task_ids)
        .context("Failed to unlink the tasks of the removed board")?;
    txn_prune_token_sets(txn, &board.owner_id, id).context("Failed to prune the token sets")?;
    let (binned_ids, binned_bytes) =
        txn_remove_board_bin(txn, id).context("Failed to remove the board's bin")?;
    attachment_ids.extend(binned_ids);
    txn_count_usage(txn, &board.owner_id, 0, freed + binned_bytes)
        .context("Failed to count the freed usage")?;
    {
        let mut boards = txn
            .open_table(BOARDS)
            .context("Failed to open the boards table")?;
        boards.remove(id).context("Failed to remove the board")?;
        mmap_remove(txn, BOARDS_BY_OWNER, &board.owner_id, id)
            .context("Failed to unindex the board")?;
        txn.open_table(BOARD_ACTIVITY)
            .context("Failed to open the board activity table")?
            .remove(id)
            .context("Failed to remove the board activity")?;
        txn.open_table(BOARD_USAGE)
            .context("Failed to open the board usage table")?
            .remove(id)
            .context("Failed to remove the board usage")?;
        let mut feed_tokens = txn
            .open_table(FEED_TOKENS)
            .context("Failed to open the feed tokens table")?;
        for feed in board.feeds() {
            feed_tokens
                .remove(feed_token_key(&feed.token).as_str())
                .context("Failed to remove the feed token")?;
        }
        let mut columns = txn
            .open_table(COLUMNS)
            .context("Failed to open the columns table")?;
        for column_id in &column_ids {
            columns
                .remove(column_id.as_str())
                .context("Failed to remove the column")?;
            mmap_remove(txn, COLUMNS_BY_BOARD, id, column_id)
                .context("Failed to unindex the column")?;
        }
        let mut swimlanes = txn
            .open_table(SWIMLANES)
            .context("Failed to open the swimlanes table")?;
        for swimlane_id in &swimlane_ids {
            swimlanes
                .remove(swimlane_id.as_str())
                .context("Failed to remove the swimlane")?;
            mmap_remove(txn, SWIMLANES_BY_BOARD, id, swimlane_id)
                .context("Failed to unindex the swimlane")?;
        }
        let mut colors = txn
            .open_table(TASK_COLORS)
            .context("Failed to open the task colors table")?;
        for color_id in &color_ids {
            colors
                .remove(color_id.as_str())
                .context("Failed to remove the task color")?;
            mmap_remove(txn, COLORS_BY_BOARD, id, color_id)
                .context("Failed to unindex the task color")?;
        }
        let mut fields = txn
            .open_table(FIELD_DEFS)
            .context("Failed to open the field definitions table")?;
        for field_id in &field_ids {
            fields
                .remove(field_id.as_str())
                .context("Failed to remove the field definition")?;
            mmap_remove(txn, FIELDS_BY_BOARD, id, field_id)
                .context("Failed to unindex the field definition")?;
        }
        let mut webhooks = txn
            .open_table(WEBHOOKS)
            .context("Failed to open the webhooks table")?;
        for webhook_id in &webhook_ids {
            webhooks
                .remove(webhook_id.as_str())
                .context("Failed to remove the webhook")?;
            mmap_remove(txn, WEBHOOKS_BY_BOARD, id, webhook_id)
                .context("Failed to unindex the webhook")?;
        }
        for inbound_id in &inbound_ids {
            txn_drop_inbound(txn, inbound_id).context("Failed to drop the inbound address")?;
            mmap_remove(txn, INBOUND_BY_BOARD, id, inbound_id)
                .context("Failed to unindex the inbound address")?;
        }
        let mut tasks = txn
            .open_table(TASKS)
            .context("Failed to open the tasks table")?;
        let mut entries = txn
            .open_table(TIME_ENTRIES)
            .context("Failed to open the time entries table")?;
        for task_id in &task_ids {
            tasks
                .remove(task_id.as_str())
                .context("Failed to remove the task")?;
        }
        for entry_id in &entry_ids {
            txn_remove_entry(txn, &mut entries, entry_id)
                .context("Failed to remove the time entry")?;
        }

        // Drop the multimap index entries for tasks/entries
        for column_id in &column_ids {
            let mut idx = txn
                .open_multimap_table(TASKS_BY_COLUMN)
                .context("Failed to open the column tasks index")?;
            idx.remove_all(column_id.as_str())
                .context("Failed to clear the column tasks index")?;
        }
        for task_id in &task_ids {
            let mut idx = txn
                .open_multimap_table(ENTRIES_BY_TASK)
                .context("Failed to open the task entries index")?;
            idx.remove_all(task_id.as_str())
                .context("Failed to clear the task entries index")?;
        }
    }
    txn_remove_events(txn, id).context("Failed to remove the board's events")?;
    txn_remove_grants_of_board(txn, id).context("Failed to remove the board's grants")?;
    txn_remove_members_of_board(txn, id, &task_ids)
        .context("Failed to remove the board's members")?;
    txn_clear_timer_if(txn, &board.owner_id, |task_id| {
        task_ids.iter().any(|id| id == task_id)
    })
    .context("Failed to clear the owner's timer")?;
    Ok(attachment_ids)
}

/// Returns the ids of the attachments on the tasks `task_ids`, read inside an open write
/// transaction.
fn txn_attachment_ids(txn: &WriteTxn<'_>, task_ids: &[String]) -> DbResult<Vec<String>> {
    let mut attachment_ids = Vec::new();
    for task_id in task_ids {
        if let Some(task) =
            txn_read_one::<TaskRow>(txn, TASKS, task_id).context("Failed to read the task")?
        {
            attachment_ids.extend(
                task.attachments
                    .iter()
                    .flat_map(|attachment| attachment.file_ids().map(str::to_string)),
            );
        }
    }
    Ok(attachment_ids)
}

/// Returns every board `owner` owns, read inside an open write transaction.
fn txn_owner_boards(txn: &WriteTxn<'_>, owner: &str) -> DbResult<Vec<BoardRow>> {
    txn_indexed_rows(txn, BOARDS_BY_OWNER, owner, BOARDS)
}

/// Reads one JSON row by id inside an open write transaction.
fn txn_read_one<T: DeserializeOwned>(
    txn: &WriteTxn<'_>,
    table: TableDefinition<'_, &str, &[u8]>,
    key: &str,
) -> DbResult<Option<T>> {
    let tbl = txn.open_table(table).context("Failed to open the table")?;
    let row = tbl
        .get(key)
        .context("Failed to read the row")?
        .map(|guard| serde_json::from_slice(guard.value()))
        .transpose()
        .context("Failed to parse the row")?;
    Ok(row)
}

/// Returns the ids of the attachments the task rows of an open table and the deleted tasks of
/// an open recycle bin name.
fn named_in(
    tasks: &impl ReadableTable<&'static str, &'static [u8]>,
    bin: &impl ReadableTable<&'static str, &'static [u8]>,
) -> DbResult<HashSet<String>> {
    let mut named = HashSet::new();
    for task in rows_in::<TaskRow, _>(tasks).context("Failed to read the tasks")? {
        named.extend(
            task.attachments
                .iter()
                .flat_map(|attachment| attachment.file_ids().map(str::to_string)),
        );
    }
    for row in rows_in::<BinRow, _>(bin).context("Failed to read the binned tasks")? {
        named.extend(
            row.task
                .attachments
                .iter()
                .flat_map(|attachment| attachment.file_ids().map(str::to_string)),
        );
    }
    Ok(named)
}

/// Returns every row of an open table, in key order.
fn rows_in<T, R>(tbl: &R) -> DbResult<Vec<T>>
where
    T: DeserializeOwned,
    R: ReadableTable<&'static str, &'static [u8]>,
{
    let mut rows = Vec::new();
    for item in tbl.iter().context("Failed to iterate the table")? {
        let (_, guard) = item.context("Failed to read a row")?;
        rows.push(serde_json::from_slice(guard.value()).context("Failed to parse a row")?);
    }
    Ok(rows)
}

/// Returns the instance's owner from an open users table: its admin, or its first user when no
/// user is an admin.
fn owner_in<R>(tbl: &R) -> DbResult<Option<UserRow>>
where
    R: ReadableTable<&'static str, &'static [u8]>,
{
    let users: Vec<UserRow> = rows_in(tbl).context("Failed to read the users")?;
    Ok(users
        .iter()
        .find(|user| user.role == AccountRole::Admin)
        .or(users.first())
        .cloned())
}

/// Stores a user row and its username index entry. The instance's first user claims every
/// ownerless row in the same transaction.
fn txn_insert_user(txn: &WriteTxn<'_>, user: &UserRow) -> DbResult<()> {
    let first = txn
        .open_table(USERS)
        .context("Failed to open the users table")?
        .is_empty()
        .context("Failed to check the users table")?;
    write_one(txn, USERS, &user.id, user).context("Failed to store the user")?;
    txn.open_table(USERNAMES)
        .context("Failed to open the usernames table")?
        .insert(user.username.as_str(), user.id.as_str())
        .context("Failed to index the username")?;
    if first {
        claim_ownerless_rows(txn, &user.account_id())
            .context("Failed to claim the ownerless rows")?;
    }
    txn_seed_standard_roles(txn, &user.id).context("Failed to seed the standard roles")?;
    Ok(())
}

/// Returns whether a stored passkey already holds the credential of `passkey`, read inside an
/// open write transaction.
fn txn_credential_registered(txn: &WriteTxn<'_>, passkey: &PasskeyRow) -> DbResult<bool> {
    let key = credential_key(&passkey.passkey().context("Failed to parse the passkey")?);
    Ok(txn
        .open_table(PASSKEYS_BY_CREDENTIAL)
        .context("Failed to open the passkey credentials table")?
        .get(key.as_str())
        .context("Failed to read the passkey credential")?
        .is_some())
}

/// Returns the key of [`PASSKEYS_BY_CREDENTIAL`] that `credential` sits under.
fn credential_key(credential: &Passkey) -> String {
    URL_SAFE_NO_PAD.encode(credential.cred_id().as_slice())
}

/// Stores `passkey` and indexes it under its user, inside an open write transaction. Refuses, with
/// [`QuotaExceeded`], a passkey past [`MAX_PASSKEYS_PER_ACCOUNT`].
fn txn_store_passkey(txn: &WriteTxn<'_>, passkey: &PasskeyRow) -> DbResult<()> {
    let held = txn
        .open_multimap_table(PASSKEYS_BY_USER)
        .context("Failed to open the user passkeys index")?
        .get(passkey.user_id.as_str())
        .context("Failed to read the user's passkeys")?
        .len();
    if held as usize >= MAX_PASSKEYS_PER_ACCOUNT {
        return Err(Box::new(QuotaExceeded {
            bound: Bound::Passkeys,
            limit: MAX_PASSKEYS_PER_ACCOUNT as u64,
        }));
    }
    txn_insert_passkey(txn, passkey)
}

/// Stores `passkey` and indexes it under its user, inside an open write transaction, past
/// [`MAX_PASSKEYS_PER_ACCOUNT`], for a recovery that replaces lost passkeys.
fn txn_insert_passkey(txn: &WriteTxn<'_>, passkey: &PasskeyRow) -> DbResult<()> {
    write_one(txn, PASSKEYS, &passkey.id, passkey).context("Failed to store the passkey")?;
    txn.open_table(PASSKEYS_BY_CREDENTIAL)
        .context("Failed to open the passkey credentials table")?
        .insert(
            credential_key(&passkey.passkey().context("Failed to parse the passkey")?).as_str(),
            passkey.id.as_str(),
        )
        .context("Failed to index the passkey credential")?;
    mmap_insert(txn, PASSKEYS_BY_USER, &passkey.user_id, &passkey.id)
}

/// Removes the passkey `id` from [`PASSKEYS`] and [`PASSKEYS_BY_CREDENTIAL`], inside an open write
/// transaction. A row whose credential does not parse has no credential entry to remove.
fn txn_remove_passkey(txn: &WriteTxn<'_>, id: &str) -> DbResult<()> {
    let credential = txn
        .open_table(PASSKEYS)
        .context("Failed to open the passkeys table")?
        .remove(id)
        .context("Failed to remove the passkey")?
        .and_then(|guard| serde_json::from_slice::<PasskeyRow>(guard.value()).ok())
        .and_then(|row| row.passkey().ok());
    if let Some(credential) = credential {
        txn.open_table(PASSKEYS_BY_CREDENTIAL)
            .context("Failed to open the passkey credentials table")?
            .remove(credential_key(&credential).as_str())
            .context("Failed to remove the passkey credential")?;
    }
    Ok(())
}

/// Removes every passkey of `user`, inside an open write transaction.
fn txn_remove_passkeys_of(txn: &WriteTxn<'_>, user: &str) -> DbResult<()> {
    for id in
        txn_mmap_get(txn, PASSKEYS_BY_USER, user).context("Failed to list the user's passkeys")?
    {
        txn_remove_passkey(txn, &id).context("Failed to remove the passkey")?;
    }
    txn.open_multimap_table(PASSKEYS_BY_USER)
        .context("Failed to open the user passkeys index")?
        .remove_all(user)
        .context("Failed to clear the user passkeys index")?;
    Ok(())
}

/// Rebuilds [`PASSKEYS_BY_USER`] from the passkey rows, inside an open write transaction.
fn txn_reindex_passkeys(txn: &WriteTxn<'_>) -> DbResult<()> {
    txn.delete_multimap_table(PASSKEYS_BY_USER)
        .context("Failed to clear the user passkeys index")?;
    let rows: Vec<PasskeyRow> = rows_in(
        &txn.open_table(PASSKEYS)
            .context("Failed to open the passkeys table")?,
    )
    .context("Failed to read the passkeys")?;
    let mut index = txn
        .open_multimap_table(PASSKEYS_BY_USER)
        .context("Failed to open the user passkeys index")?;
    for row in &rows {
        index
            .insert(row.user_id.as_str(), row.id.as_str())
            .context("Failed to index the passkey")?;
    }
    Ok(())
}

/// Rebuilds [`PASSKEYS_BY_CREDENTIAL`] from the passkey rows, inside an open write transaction. A
/// row whose credential does not parse gets no entry.
fn txn_reindex_credentials(txn: &WriteTxn<'_>) -> DbResult<()> {
    let rows: Vec<PasskeyRow> = rows_in(
        &txn.open_table(PASSKEYS)
            .context("Failed to open the passkeys table")?,
    )
    .context("Failed to read the passkeys")?;
    let mut index = txn
        .open_table(PASSKEYS_BY_CREDENTIAL)
        .context("Failed to open the passkey credentials table")?;
    index
        .retain(|_, _| false)
        .context("Failed to clear the passkey credentials")?;
    for row in &rows {
        if let Ok(credential) = row.passkey() {
            index
                .insert(credential_key(&credential).as_str(), row.id.as_str())
                .context("Failed to index the passkey credential")?;
        }
    }
    Ok(())
}

/// Rebuilds [`TOKENS_BY_ACCOUNT`] from the live and suspended tokens, inside an open write
/// transaction.
fn txn_reindex_tokens(txn: &WriteTxn<'_>) -> DbResult<()> {
    txn.delete_multimap_table(TOKENS_BY_ACCOUNT)
        .context("Failed to clear the account tokens index")?;
    let mut index = txn
        .open_multimap_table(TOKENS_BY_ACCOUNT)
        .context("Failed to open the account tokens index")?;
    for table in [API_TOKENS, SUSPENDED_TOKENS] {
        for token in rows_in::<ApiTokenRecord, _>(
            &txn.open_table(table)
                .context("Failed to open a token table")?,
        )
        .context("Failed to read the tokens")?
        {
            index
                .insert(token.account_id.as_str(), token.id.as_str())
                .context("Failed to index the token")?;
        }
    }
    Ok(())
}

/// Rebuilds [`TOKEN_IDS_BY_HASH`] and [`SALTED_TOKENS_BY_LAST4`] from the live and suspended
/// tokens, inside an open write transaction.
fn txn_reindex_token_keys(txn: &WriteTxn<'_>) -> DbResult<()> {
    txn.open_table(TOKEN_IDS_BY_HASH)
        .context("Failed to open the token hash index")?
        .retain(|_, _| false)
        .context("Failed to clear the token hash index")?;
    txn.delete_multimap_table(SALTED_TOKENS_BY_LAST4)
        .context("Failed to clear the salted tokens index")?;
    for table in [API_TOKENS, SUSPENDED_TOKENS] {
        for token in rows_in::<ApiTokenRecord, _>(
            &txn.open_table(table)
                .context("Failed to open a token table")?,
        )
        .context("Failed to read the tokens")?
        {
            txn_index_token_key(txn, &token).context("Failed to index the token key")?;
        }
    }
    Ok(())
}

/// Rebuilds [`TOKEN_IDS_BY_NAME`] from the live and suspended tokens, inside an open write
/// transaction.
fn txn_reindex_token_names(txn: &WriteTxn<'_>) -> DbResult<()> {
    txn.delete_multimap_table(TOKEN_IDS_BY_NAME)
        .context("Failed to clear the token name index")?;
    txn.open_multimap_table(TOKEN_IDS_BY_NAME)
        .context("Failed to create the token name index")?;
    for table in [API_TOKENS, SUSPENDED_TOKENS] {
        let tbl = txn
            .open_table(table)
            .context("Failed to open a token table")?;
        for token in rows_in::<ApiTokenRecord, _>(&tbl).context("Failed to read the tokens")? {
            txn_index_token_name(txn, &token).context("Failed to index a token name")?;
        }
    }
    Ok(())
}

/// Rebuilds [`DEVICES_BY_USER_CODE`] from the device requests, inside an open write transaction.
fn txn_reindex_device_codes(txn: &WriteTxn<'_>) -> DbResult<()> {
    txn.delete_multimap_table(DEVICES_BY_USER_CODE)
        .context("Failed to clear the device codes index")?;
    let mut index = txn
        .open_multimap_table(DEVICES_BY_USER_CODE)
        .context("Failed to open the device codes index")?;
    let tbl = txn
        .open_table(DEVICE_AUTHS)
        .context("Failed to open the device requests table")?;
    for item in tbl
        .iter()
        .context("Failed to iterate the device requests")?
    {
        let (key, raw) = item.context("Failed to read a device request")?;
        let request: DeviceAuthRow =
            serde_json::from_slice(raw.value()).context("Failed to parse a device request")?;
        index
            .insert(request.user_code.as_str(), key.value())
            .context("Failed to index the device code")?;
    }
    Ok(())
}

/// Rebuilds [`DEVICES_BY_EXPIRY`] from the device requests, inside an open write transaction.
fn txn_reindex_device_expiry(txn: &WriteTxn<'_>) -> DbResult<()> {
    txn.delete_multimap_table(DEVICES_BY_EXPIRY)
        .context("Failed to clear the device expiry index")?;
    let mut index = txn
        .open_multimap_table(DEVICES_BY_EXPIRY)
        .context("Failed to open the device expiry index")?;
    let tbl = txn
        .open_table(DEVICE_AUTHS)
        .context("Failed to open the device requests table")?;
    for item in tbl
        .iter()
        .context("Failed to iterate the device requests")?
    {
        let (key, raw) = item.context("Failed to read a device request")?;
        let request: DeviceAuthRow =
            serde_json::from_slice(raw.value()).context("Failed to parse a device request")?;
        index
            .insert(request.expires_at, key.value())
            .context("Failed to index the device expiry")?;
    }
    Ok(())
}

/// Rebuilds [`SESSIONS_BY_USER`] from the sessions, inside an open write transaction. A session
/// that does not parse is deleted.
fn txn_reindex_sessions(txn: &WriteTxn<'_>) -> DbResult<()> {
    txn.delete_multimap_table(SESSIONS_BY_USER)
        .context("Failed to clear the user sessions index")?;
    let mut index = txn
        .open_multimap_table(SESSIONS_BY_USER)
        .context("Failed to open the user sessions index")?;
    txn.open_table(SESSIONS)
        .context("Failed to open the sessions table")?
        .retain(|key, raw| {
            let Ok(session) = serde_json::from_slice::<SessionRow>(raw) else {
                return false;
            };
            index.insert(session.user_id.as_str(), key).is_ok()
        })
        .context("Failed to prune the sessions")?;
    Ok(())
}

/// Rebuilds [`DEVICES_BY_ACCOUNT`] from the device requests that name an account, inside an open
/// write transaction.
fn txn_reindex_devices(txn: &WriteTxn<'_>) -> DbResult<()> {
    txn.delete_multimap_table(DEVICES_BY_ACCOUNT)
        .context("Failed to clear the account devices index")?;
    let mut index = txn
        .open_multimap_table(DEVICES_BY_ACCOUNT)
        .context("Failed to open the account devices index")?;
    let tbl = txn
        .open_table(DEVICE_AUTHS)
        .context("Failed to open the device requests table")?;
    for item in tbl
        .iter()
        .context("Failed to iterate the device requests")?
    {
        let (key, raw) = item.context("Failed to read a device request")?;
        let request: DeviceAuthRow =
            serde_json::from_slice(raw.value()).context("Failed to parse a device request")?;
        if let Some(account) = request.account_id {
            index
                .insert(account.as_str(), key.value())
                .context("Failed to index the device")?;
        }
    }
    Ok(())
}

/// Rebuilds [`TOKENS_BY_ROLE_BOARD`] from the live and suspended tokens that name a role, inside an
/// open write transaction.
fn txn_reindex_role_tokens(txn: &WriteTxn<'_>) -> DbResult<()> {
    txn.delete_multimap_table(TOKENS_BY_ROLE_BOARD)
        .context("Failed to clear the role tokens index")?;
    for table in [API_TOKENS, SUSPENDED_TOKENS] {
        for token in rows_in::<ApiTokenRecord, _>(
            &txn.open_table(table)
                .context("Failed to open a token table")?,
        )
        .context("Failed to read the tokens")?
        {
            txn_index_role_token(txn, &token).context("Failed to index the role token")?;
        }
    }
    Ok(())
}

/// Returns the key of [`TOKENS_BY_ROLE_BOARD`] for `role_id` on `board_id`.
fn role_board_key(role_id: &str, board_id: &str) -> String {
    format!("{role_id}/{board_id}")
}

/// Returns the keys of [`TOKENS_BY_ROLE_BOARD`] that `token` sits under, none for a token issued
/// as no role.
fn role_board_keys(token: &ApiTokenRecord) -> Vec<String> {
    let Some(role_id) = token.stamp.role_id.as_deref() else {
        return Vec::new();
    };
    match &token.boards {
        BoardAccess::All => vec![format!("{role_id}/")],
        BoardAccess::Only(ids) => ids.iter().map(|id| role_board_key(role_id, id)).collect(),
    }
}

/// Adds `token` under every key [`role_board_keys`] lists, inside an open write transaction.
fn txn_index_role_token(txn: &WriteTxn<'_>, token: &ApiTokenRecord) -> DbResult<()> {
    for key in role_board_keys(token) {
        mmap_insert(txn, TOKENS_BY_ROLE_BOARD, &key, &token.id)
            .context("Failed to index the role token")?;
    }
    Ok(())
}

/// Removes `token` from every key [`role_board_keys`] lists, inside an open write transaction.
fn txn_unindex_role_token(txn: &WriteTxn<'_>, token: &ApiTokenRecord) -> DbResult<()> {
    for key in role_board_keys(token) {
        mmap_remove(txn, TOKENS_BY_ROLE_BOARD, &key, &token.id)
            .context("Failed to unindex the role token")?;
    }
    Ok(())
}

/// Returns the ids of the tokens issued as `role_id` that reach `board_id`, or every token issued
/// as it when `board_id` is [`None`], read inside an open write transaction.
fn txn_role_token_ids(
    txn: &WriteTxn<'_>,
    role_id: &str,
    board_id: Option<&str>,
) -> DbResult<BTreeSet<String>> {
    let tbl = txn
        .open_multimap_table(TOKENS_BY_ROLE_BOARD)
        .context("Failed to open the role tokens index")?;
    let every = format!("{role_id}/");
    let mut keys = Vec::new();
    let mut ids = BTreeSet::new();
    match board_id {
        Some(board_id) => keys.extend([every.clone(), role_board_key(role_id, board_id)]),
        None => {
            let end = format!("{role_id}0");
            for entry in tbl
                .range(every.as_str()..end.as_str())
                .context("Failed to scan the role tokens index")?
            {
                for guard in entry.context("Failed to read a role tokens entry")?.1 {
                    ids.insert(
                        guard
                            .context("Failed to read a role token")?
                            .value()
                            .to_owned(),
                    );
                }
            }
        }
    }
    for key in keys {
        for guard in tbl
            .get(key.as_str())
            .context("Failed to read the role tokens")?
        {
            ids.insert(
                guard
                    .context("Failed to read a role token")?
                    .value()
                    .to_owned(),
            );
        }
    }
    Ok(ids)
}

/// Stamps `record` as issued as agent `role`, with the role's name and the next `agent-N` label,
/// and counts the issue on `role`.
fn issue_as_role(record: &mut ApiTokenRecord, role: &mut AgentRoleRow) {
    role.issued += 1;
    record.stamp = RoleStamp {
        role_id: Some(role.id.clone()),
        role_name: Some(role.name.clone()),
        label: Some(format!("agent-{}", role.issued)),
    };
    record.preset = None;
}

/// Stores the `records` an approved device request minted, in grant order, inside an open write
/// transaction. Answers [`DevicePoll::TooManyTokens`] when they would pass the per-account token
/// cap and [`DevicePoll::Denied`] when any grant's role is gone, writing nothing in either case.
fn txn_issue_device_tokens(
    txn: &WriteTxn<'_>,
    row: &DeviceAuthRow,
    account: &AccountId,
    mut records: Vec<ApiTokenRecord>,
) -> DbResult<DevicePoll> {
    // Refuse past the cap and list each token's role
    if let Some(refusal) = txn_token_cap_reached(txn, account.as_str(), records.len())
        .context("Failed to check the token cap")?
    {
        return Ok(DevicePoll::TooManyTokens(refusal));
    }
    let role_ids: Vec<Option<&str>> = if row.grants.is_empty() {
        vec![row.role_id.as_deref()]
    } else {
        row.grants
            .iter()
            .map(|grant| grant.role_id.as_deref())
            .collect()
    };

    // Resolve every role before any write
    let mut roles = BTreeMap::new();
    for role_id in role_ids.iter().flatten().copied() {
        let role = txn_read_one::<AgentRoleRow>(txn, AGENT_ROLES, role_id)
            .context("Failed to read the agent role")?
            .filter(|role| role.account_id == account.as_str());
        let Some(role) = role else {
            return Ok(DevicePoll::Denied);
        };
        roles.insert(role_id, role);
    }

    // Stamp each token with its role, then store the roles and the tokens
    for (record, role_id) in records.iter_mut().zip(role_ids) {
        if let Some(role) = role_id.and_then(|id| roles.get_mut(id)) {
            issue_as_role(record, role);
        }
    }
    for role in roles.values() {
        write_one(txn, AGENT_ROLES, &role.id, role).context("Failed to store the agent role")?;
    }
    for record in &records {
        txn_store_token(txn, record).context("Failed to store the device token")?;
    }
    Ok(DevicePoll::Issued(records))
}

/// Stores a new `token` when its account is active, below the per-account token cap and holds no
/// other live or suspended token of the same name, whatever its letter case, inside an open write
/// transaction.
fn txn_create_token(txn: &WriteTxn<'_>, token: &ApiTokenRecord) -> DbResult<()> {
    let account = AccountId::new(token.account_id.as_str());
    txn_refuse_stranded(txn, &account)?;
    if !txn_account_active(txn, &account).context("Failed to check the account is active")? {
        return Err(ACCOUNT_NOT_ACTIVE.into());
    }
    if token.parent_id.is_none()
        && let Some(refusal) = txn_token_cap_reached(txn, &token.account_id, 1)
            .context("Failed to check the token cap")?
    {
        return Err(Box::new(refusal));
    }
    let holders = txn_token_name_holders(txn, &token.account_id, &token.name)
        .context("Failed to look up the holders of the token name")?;
    if !holders.is_empty() {
        return Err(Box::new(TokenNameTaken));
    }
    txn_store_token(txn, token)
}

/// Runs the checks every child token passes inside an open write transaction, and sets the expiry
/// of `record`, which names its parent. Returns the refusal, with nothing written beyond the
/// deletion of an expired issued token that holds the name, when the parent is gone, is itself
/// issued and the child would hold `tokens.issue`, allows its children fewer than `hours`, or
/// another live token of the account has the name.
fn txn_check_child_token(
    txn: &WriteTxn<'_>,
    record: &mut ApiTokenRecord,
    hours: Hours,
    now: i64,
) -> DbResult<Result<(), ChildTokenRefusal>> {
    let Some(parent_id) = record.parent_id.as_deref() else {
        return Err("a child token must name its parent".into());
    };
    let parent = txn_read_one::<ApiTokenRecord>(txn, API_TOKENS, parent_id)
        .context("Failed to read the parent token")?;
    let Some(parent) = parent.filter(|parent| parent.account_id == record.account_id) else {
        return Ok(Err(ChildTokenRefusal::ParentGone));
    };
    if parent.is_expired(now) {
        return Ok(Err(ChildTokenRefusal::ParentExpired));
    }
    if parent.parent_id.is_some() && record.permissions.contains(&Permission::TokensIssue) {
        return Ok(Err(ChildTokenRefusal::IssuerIsIssued));
    }
    if hours.get() > parent.child_lifetime_hours {
        return Ok(Err(ChildTokenRefusal::LifetimeTooLong {
            allowed_hours: Hours::new(parent.child_lifetime_hours).unwrap_or(Hours::DEFAULT),
        }));
    }
    record.expires_at =
        Some((now + hours.get() * SECONDS_PER_HOUR).min(parent.expires_at.unwrap_or(i64::MAX)));
    let holders = txn_token_name_holders(txn, &record.account_id, &record.name)
        .context("Failed to look up the holders of the token name")?;
    let mut expired = Vec::new();
    for holder_id in holders {
        for table in [API_TOKENS, SUSPENDED_TOKENS] {
            let holder = txn_read_one::<ApiTokenRecord>(txn, table, &holder_id)
                .context("Failed to read a holder of the token name")?;
            let Some(holder) = holder else {
                continue;
            };
            if holder.parent_id.is_none() || !holder.is_expired(now) {
                return Ok(Err(ChildTokenRefusal::NameTaken));
            }
            expired.push(holder_id.clone());
        }
    }
    for holder_id in expired {
        txn_remove_token(txn, &record.account_id, &holder_id)
            .context("Failed to remove an expired holder of the token name")?;
    }
    Ok(Ok(()))
}

/// Returns the key of [`TOKEN_IDS_BY_NAME`] for the token name `name` of `account`, whatever the
/// letter case of the name.
#[must_use]
fn token_name_key(account: &str, name: &str) -> String {
    format!("{account}|{}", name.to_lowercase())
}

/// Returns the ids of the tokens of `account` that hold `name`, whatever its letter case, inside
/// an open write transaction.
fn txn_token_name_holders(txn: &WriteTxn<'_>, account: &str, name: &str) -> DbResult<Vec<String>> {
    txn_mmap_get(txn, TOKEN_IDS_BY_NAME, &token_name_key(account, name))
}

/// Adds `token` to the holders of its name in [`TOKEN_IDS_BY_NAME`], inside an open write
/// transaction.
fn txn_index_token_name(txn: &WriteTxn<'_>, token: &ApiTokenRecord) -> DbResult<()> {
    let key = token_name_key(&token.account_id, &token.name);
    mmap_insert(txn, TOKEN_IDS_BY_NAME, &key, &token.id)
}

/// Removes the entry [`txn_index_token_name`] made for `token`, inside an open write transaction.
fn txn_unindex_token_name(txn: &WriteTxn<'_>, token: &ApiTokenRecord) -> DbResult<()> {
    let key = token_name_key(&token.account_id, &token.name);
    mmap_remove(txn, TOKEN_IDS_BY_NAME, &key, &token.id)
}

/// Returns the tokens of `account`, live and suspended, inside an open write transaction.
fn txn_account_tokens(txn: &WriteTxn<'_>, account: &str) -> DbResult<Vec<ApiTokenRecord>> {
    let mut tokens = Vec::new();
    for id in txn_mmap_get(txn, TOKENS_BY_ACCOUNT, account)
        .context("Failed to list the account's tokens")?
    {
        for table in [API_TOKENS, SUSPENDED_TOKENS] {
            tokens.extend(
                txn_read_one::<ApiTokenRecord>(txn, table, &id)
                    .context("Failed to read the token")?,
            );
        }
    }
    Ok(tokens)
}

/// Deletes the expired issued tokens among `tokens`, the tokens of `account` read inside an open
/// write transaction, with the tokens they issued, and drops them from `tokens`. Returns how many
/// live ones it deleted.
fn txn_remove_expired_issued_tokens(
    txn: &WriteTxn<'_>,
    account: &str,
    tokens: &mut Vec<ApiTokenRecord>,
    now: i64,
) -> DbResult<u64> {
    let expired: Vec<String> = tokens
        .iter()
        .filter(|token| token.parent_id.is_some() && token.is_expired(now))
        .map(|token| token.id.clone())
        .collect();
    let mut removed = 0;
    for id in expired {
        removed += txn_remove_token_from(txn, account, tokens, &id)
            .context("Failed to remove the expired token")?;
        let gone = token_subtree_ids(tokens, &id);
        tokens.retain(|token| !gone.contains(&token.id));
    }
    Ok(removed)
}

/// Stores `token` and indexes it under its account and its key, inside an open write
/// transaction.
fn txn_store_token(txn: &WriteTxn<'_>, token: &ApiTokenRecord) -> DbResult<()> {
    write_one(txn, API_TOKENS, &token.id, token).context("Failed to store the token")?;
    mmap_insert(txn, TOKENS_BY_ACCOUNT, &token.account_id, &token.id)
        .context("Failed to index the token by account")?;
    txn_index_role_token(txn, token).context("Failed to index the token by role")?;
    txn_index_token_name(txn, token).context("Failed to index the token name")?;
    txn_index_token_key(txn, token)
}

/// Indexes `token` by its SHA-256, or by its last four characters while it is under a salted
/// hash, inside an open write transaction.
fn txn_index_token_key(txn: &WriteTxn<'_>, token: &ApiTokenRecord) -> DbResult<()> {
    if token.salt.is_empty() {
        txn.open_table(TOKEN_IDS_BY_HASH)
            .context("Failed to open the token hash index")?
            .insert(token.token_hash.as_str(), token.id.as_str())
            .context("Failed to index the token hash")?;
        Ok(())
    } else {
        mmap_insert(txn, SALTED_TOKENS_BY_LAST4, &token.last4, &token.id)
    }
}

/// Removes the index entry [`txn_index_token_key`] made for `token`, inside an open write
/// transaction.
fn txn_unindex_token_key(txn: &WriteTxn<'_>, token: &ApiTokenRecord) -> DbResult<()> {
    if token.salt.is_empty() {
        txn.open_table(TOKEN_IDS_BY_HASH)
            .context("Failed to open the token hash index")?
            .remove(token.token_hash.as_str())
            .context("Failed to remove the token hash")?;
        Ok(())
    } else {
        mmap_remove(txn, SALTED_TOKENS_BY_LAST4, &token.last4, &token.id)
    }
}

/// Deletes the token `id` of `account` and the children it issued, reading the account's tokens
/// once, inside an open write transaction, and returns how many live tokens it deleted.
fn txn_remove_token(txn: &WriteTxn<'_>, account: &str, id: &str) -> DbResult<u64> {
    let tokens = txn_account_tokens(txn, account).context("Failed to read the account's tokens")?;
    txn_remove_token_from(txn, account, &tokens, id)
}

/// Deletes the token `id` of `account` and every token `tokens` holds beneath it, inside an open
/// write transaction, and returns how many live tokens it deleted. It does not recurse.
fn txn_remove_token_from(
    txn: &WriteTxn<'_>,
    account: &str,
    tokens: &[ApiTokenRecord],
    id: &str,
) -> DbResult<u64> {
    let mut removed = 0;
    for gone in token_subtree_ids(tokens, id) {
        removed += txn_delete_token_rows(txn, account, &gone)
            .context("Failed to delete the token rows")?;
    }
    Ok(removed)
}

/// Returns `id` and the ids of every token `tokens` holds beneath it, found in one pass over the
/// list.
#[must_use]
fn token_subtree_ids(tokens: &[ApiTokenRecord], id: &str) -> Vec<String> {
    let mut ids = vec![id.to_string()];
    let mut next = 0;
    while let Some(parent) = ids.get(next) {
        let children: Vec<String> = tokens
            .iter()
            .filter(|token| token.parent_id.as_deref() == Some(parent.as_str()))
            .map(|token| token.id.clone())
            .collect();
        ids.extend(children);
        next += 1;
    }
    ids
}

/// Deletes the token `id` of `account` from [`API_TOKENS`] and [`SUSPENDED_TOKENS`] and its index
/// entries, inside an open write transaction, and returns 1 when it deleted a live token, else 0.
fn txn_delete_token_rows(txn: &WriteTxn<'_>, account: &str, id: &str) -> DbResult<u64> {
    let live = txn
        .open_table(API_TOKENS)
        .context("Failed to open the tokens table")?
        .remove(id)
        .context("Failed to remove the token")?
        .map(|guard| serde_json::from_slice::<ApiTokenRecord>(guard.value()))
        .transpose()
        .context("Failed to parse the token")?;
    let suspended = txn
        .open_table(SUSPENDED_TOKENS)
        .context("Failed to open the suspended tokens table")?
        .remove(id)
        .context("Failed to remove the suspended token")?
        .map(|guard| serde_json::from_slice::<ApiTokenRecord>(guard.value()))
        .transpose()
        .context("Failed to parse the suspended token")?;
    if let Some(token) = live.as_ref().or(suspended.as_ref()) {
        txn_unindex_token_key(txn, token).context("Failed to unindex the token key")?;
        txn_unindex_role_token(txn, token).context("Failed to unindex the role token")?;
        txn_unindex_token_name(txn, token).context("Failed to drop the token name")?;
    }
    mmap_remove(txn, TOKENS_BY_ACCOUNT, account, id)
        .context("Failed to unindex the token by account")?;
    Ok(u64::from(live.is_some()))
}

/// Deletes each token of `ids` and the tokens `tokens` holds beneath it, inside an open write
/// transaction, skipping an id an earlier subtree already deleted, and returns how many live
/// tokens it deleted.
fn txn_remove_subtrees(
    txn: &WriteTxn<'_>,
    account: &str,
    tokens: &[ApiTokenRecord],
    ids: &[String],
) -> DbResult<u64> {
    let mut gone: HashSet<String> = HashSet::new();
    let mut removed = 0;
    for id in ids {
        if gone.contains(id) {
            continue;
        }
        removed += txn_remove_token_from(txn, account, tokens, id)
            .context("Failed to remove the token")?;
        gone.extend(token_subtree_ids(tokens, id));
    }
    Ok(removed)
}

/// Deletes every token of `account`, live or suspended, from [`API_TOKENS`], [`SUSPENDED_TOKENS`]
/// and the index, inside an open write transaction, and returns how many live ones it deleted.
fn txn_remove_tokens_of(txn: &WriteTxn<'_>, account: &str) -> DbResult<u64> {
    let tokens = txn_account_tokens(txn, account).context("Failed to read the account's tokens")?;
    let ids = txn_mmap_get(txn, TOKENS_BY_ACCOUNT, account)
        .context("Failed to list the account's tokens")?;
    txn_remove_subtrees(txn, account, &tokens, &ids)
}

/// Ends every session of `user` except the one under the key `keep`, inside an open write
/// transaction, and returns how many it ended.
fn txn_end_sessions_of(txn: &WriteTxn<'_>, user: &str, keep: Option<&str>) -> DbResult<u64> {
    let mut ended = 0;
    for key in
        txn_mmap_get(txn, SESSIONS_BY_USER, user).context("Failed to list the user's sessions")?
    {
        if Some(key.as_str()) == keep {
            continue;
        }
        txn.open_table(SESSIONS)
            .context("Failed to open the sessions table")?
            .remove(key.as_str())
            .context("Failed to remove the session")?;
        mmap_remove(txn, SESSIONS_BY_USER, user, &key).context("Failed to unindex the session")?;
        ended += 1;
    }
    Ok(ended)
}

/// Returns `user`'s passkeys, oldest first, read inside an open transaction.
fn passkeys_of_in(txn: &impl Reads, user: &str) -> DbResult<Vec<PasskeyRow>> {
    let mut rows = Vec::new();
    for id in index_in(txn, PASSKEYS_BY_USER, user).context("Failed to list the user's passkeys")? {
        rows.extend(
            read_in::<PasskeyRow>(txn, PASSKEYS, &id).context("Failed to read the passkey")?,
        );
    }
    rows.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
    Ok(rows)
}

/// Returns the key of [`FEED_TOKENS`] that the calendar-feed token `raw` sits under.
#[must_use]
fn feed_token_key(raw: &str) -> String {
    hash_feed_token(raw)
}

/// Stores `board` under its id, inside an open write transaction, keeping [`FEED_TOKENS`] in step
/// with its calendar-feed tokens, and counts the change in its size against its owner.
fn txn_store_board(txn: &WriteTxn<'_>, board: &BoardRow, over: OverQuota) -> DbResult<()> {
    let held: Vec<String> = read_in::<BoardRow>(txn, BOARDS, &board.id)?
        .map(|held| held.feeds().into_iter().map(|feed| feed.token).collect())
        .unwrap_or_default();
    txn_store_owned(txn, BOARDS, &board.id, board, over)?;
    let tokens: Vec<String> = board.feeds().into_iter().map(|feed| feed.token).collect();
    if held == tokens {
        return Ok(());
    }
    let mut index = txn.open_table(FEED_TOKENS)?;
    for token in held.iter().filter(|token| !tokens.contains(token)) {
        index.remove(feed_token_key(token).as_str())?;
    }
    for token in tokens.iter().filter(|token| !held.contains(token)) {
        index.insert(feed_token_key(token).as_str(), board.id.as_str())?;
    }
    Ok(())
}

/// Rebuilds [`FEED_TOKENS`] from the boards, inside an open write transaction.
fn txn_reindex_feed_tokens(txn: &WriteTxn<'_>) -> DbResult<()> {
    let boards: Vec<BoardRow> = rows_in(&txn.open_table(BOARDS)?)?;
    let mut tokens = txn.open_table(FEED_TOKENS)?;
    tokens.retain(|_, _| false)?;
    for board in &boards {
        for feed in board.feeds() {
            tokens.insert(feed_token_key(&feed.token).as_str(), board.id.as_str())?;
        }
    }
    Ok(())
}

/// Returns whether `session` is older than [`SESSION_MAX_AGE_SECONDS`] at `now`. A session whose
/// start does not parse counts as expired.
fn session_expired(session: &SessionRow, now: i64) -> bool {
    DateTime::parse_from_rfc3339(&session.created_at)
        .ok()
        .is_none_or(|created| now - created.timestamp() >= i64::from(SESSION_MAX_AGE_SECONDS))
}

/// Deletes every session older than [`SESSION_MAX_AGE_SECONDS`] at `now`, inside an open write
/// transaction, and returns how many it deleted. A row that does not parse is deleted too.
fn txn_sweep_sessions(txn: &WriteTxn<'_>, now: i64) -> DbResult<u64> {
    let mut ended = Vec::new();
    txn.open_table(SESSIONS)?.retain(|token, raw| {
        let user = match serde_json::from_slice::<SessionRow>(raw) {
            Ok(row) if session_expired(&row, now) => Some(row.user_id),
            Ok(_) => return true,
            Err(_) => None,
        };
        ended.push((token.to_owned(), user));
        false
    })?;
    for (token, user) in &ended {
        if let Some(user) = user {
            mmap_remove(txn, SESSIONS_BY_USER, user, token)?;
        }
    }
    Ok(ended.len() as u64)
}

/// What the stored device-pairing requests say about a new one at some moment.
struct PendingCount {
    /// Keys of the requests past their retention, each with its row.
    stale: Vec<(String, DeviceAuthRow)>,
    /// Live requests that wait for approval.
    total: usize,
    /// Live requests that wait for approval from the new one's client network.
    here: usize,
    /// Whether a live request already holds the new one's user code.
    code_taken: bool,
}

/// Counts the requests in the open device table `tbl` that bear on storing `row` at `now`, finding
/// them through [`DEVICES_BY_EXPIRY`] instead of reading the whole table.
fn count_pending<T>(
    txn: &WriteTxn<'_>,
    tbl: &T,
    row: &DeviceAuthRow,
    now: i64,
) -> DbResult<PendingCount>
where
    T: ReadableTable<&'static str, &'static [u8]>,
{
    let mut count = PendingCount {
        stale: Vec::new(),
        total: 0,
        here: 0,
        code_taken: false,
    };
    let expiry = txn.open_multimap_table(DEVICES_BY_EXPIRY)?;
    for item in expiry.range(..now - Db::DEVICE_AUTH_RETENTION_SECONDS)? {
        for key in item?.1 {
            let key = key?.value().to_owned();
            if let Some(existing) = row_in::<DeviceAuthRow, _>(tbl, &key)? {
                count.stale.push((key, existing));
            }
        }
    }
    for item in expiry.range(now..)? {
        for key in item?.1 {
            let Some(existing) = row_in::<DeviceAuthRow, _>(tbl, key?.value())? else {
                continue;
            };
            count.code_taken |= existing.user_code == row.user_code;
            if existing.status == DeviceAuthStatus::Pending {
                count.total += 1;
                if existing.client_network.is_some()
                    && existing.client_network == row.client_network
                {
                    count.here += 1;
                }
            }
        }
    }
    Ok(count)
}

/// Adds the device request under `key` to [`DEVICES_BY_EXPIRY`] at `expires_at`, inside an open
/// write transaction.
fn txn_index_device_expiry(txn: &WriteTxn<'_>, expires_at: i64, key: &str) -> DbResult<()> {
    txn.open_multimap_table(DEVICES_BY_EXPIRY)?
        .insert(expires_at, key)?;
    Ok(())
}

/// Removes the device request under `key` from [`DEVICES_BY_EXPIRY`], inside an open write
/// transaction.
fn txn_unindex_device_expiry(txn: &WriteTxn<'_>, expires_at: i64, key: &str) -> DbResult<()> {
    txn.open_multimap_table(DEVICES_BY_EXPIRY)?
        .remove(expires_at, key)?;
    Ok(())
}

/// Error text when a write for the ownerless id arrives after the instance's first account
/// claimed every ownerless row.
pub const OWNER_EXISTS: &str = "this instance has an owner now; sign in as that account";

/// Error text when a write arrives for an account deleted since the request began.
pub const ACCOUNT_GONE: &str = "this account no longer exists";

/// Refuses a write that would store a row for the ownerless id once a user exists, or for an
/// account that no longer exists, inside that write's transaction, so no row is ever stranded.
fn txn_refuse_stranded(txn: &WriteTxn<'_>, owner: &AccountId) -> DbResult<()> {
    let users = txn.open_table(USERS)?;
    if owner.is_ownerless() {
        if !users.is_empty()? {
            return Err(OWNER_EXISTS.into());
        }
    } else if users.get(owner.as_str())?.is_none() {
        return Err(ACCOUNT_GONE.into());
    }
    Ok(())
}

/// Error text when a token would be minted for a pending or suspended account.
const ACCOUNT_NOT_ACTIVE: &str = "this account is pending or suspended, so it holds no tokens";

/// Returns whether `account` exists and is active, read inside an open write transaction. The
/// ownerless id counts as active until the first account claims its rows.
fn txn_account_active(txn: &WriteTxn<'_>, account: &AccountId) -> DbResult<bool> {
    if account.is_ownerless() {
        return Ok(txn.open_table(USERS)?.is_empty()?);
    }
    Ok(txn_read_one::<UserRow>(txn, USERS, account.as_str())?
        .is_some_and(|user| user.status == AccountStatus::Active))
}

/// Returns the stored instance settings, or those of a single-mode instance nobody has edited when
/// none are stored, read inside an open transaction.
fn txn_instance_settings(txn: &impl Reads) -> DbResult<InstanceSettings> {
    let stored: Option<InstanceSettings> = read_in(txn, SETTINGS, INSTANCE_SETTINGS_KEY)?;
    Ok(stored.unwrap_or_default())
}

/// A limit a write may run into: one of the admin's [`Quota`]s or a fixed bound.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Bound {
    /// A quota the admin sets.
    Quota(Quota),
    /// The API tokens one account may hold, [`MAX_API_TOKENS_PER_ACCOUNT`].
    ApiTokens,
    /// The bytes one task's stored row may take, [`MAX_TASK_ROW_BYTES`]. A task in a done column
    /// may exceed it by 16 KiB, to let a task at the cap be closed.
    TaskRowBytes,
    /// The bytes one field definition's stored row may take, [`MAX_FIELD_DEF_ROW_BYTES`].
    FieldDefRowBytes,
    /// The bytes one saved template's stored row may take, [`MAX_TEMPLATE_ROW_BYTES`].
    TemplateRowBytes,
    /// The bytes one board copy's snapshot may take, [`MAX_BOARD_COPY_BYTES`].
    BoardCopyBytes,
    /// The time entries one account's people may start on one UTC day,
    /// [`entries::MAX_ENTRIES_PER_DAY`].
    EntriesPerDay,
    /// The time entries one account's API tokens may start on one UTC day,
    /// [`entries::MAX_AGENT_ENTRIES_PER_DAY`].
    AgentEntriesPerDay,
    /// The passkeys one account may hold, [`MAX_PASSKEYS_PER_ACCOUNT`].
    Passkeys,
    /// The webhooks one board may hold, [`MAX_WEBHOOKS_PER_BOARD`].
    WebhooksPerBoard,
    /// The inbound addresses one board may hold, [`MAX_INBOUND_PER_BOARD`].
    InboundPerBoard,
    /// The agent roles one account may hold, [`MAX_AGENT_ROLES_PER_ACCOUNT`].
    AgentRoles,
    /// The MiB one board may store when its recycle bin holds some of them.
    BoardBytesWithBin,
    /// The dashboards one account may hold, [`MAX_DASHBOARDS`].
    Dashboards,
}

impl Bound {
    /// Returns what the limit counts, as a refusal words it after the number.
    #[must_use]
    pub fn describe(self) -> &'static str {
        match self {
            Self::Quota(Quota::BoardsPerAccount) => "boards per account",
            Self::Quota(Quota::TasksPerBoard) => "tasks per board",
            Self::Quota(Quota::CommentsPerTask) => "comments per task",
            Self::Quota(Quota::AttachmentsPerTask) => "attachments per task",
            Self::Quota(Quota::SubtasksPerTask) => "subtasks per task",
            Self::Quota(Quota::TemplatesPerAccount) => "saved templates per account",
            Self::Quota(Quota::StoredMibPerAccount) => "MiB stored per account",
            Self::Quota(Quota::StoredMibPerBoard) => "MiB stored per board",
            Self::Quota(Quota::ColumnsPerBoard) => "columns per board",
            Self::Quota(Quota::SwimlanesPerBoard) => "swimlanes per board",
            Self::Quota(Quota::FieldsPerBoard) => "custom fields per board",
            Self::Quota(Quota::TimeEntriesPerAccount) => "time entries per account",
            Self::ApiTokens => "API tokens per account",
            Self::TaskRowBytes => "bytes in one task",
            Self::FieldDefRowBytes => "bytes in one field definition",
            Self::TemplateRowBytes => "bytes in one saved template",
            Self::BoardCopyBytes => "bytes in one board copy",
            Self::EntriesPerDay => "time entries started per day, apart from those of API tokens",
            Self::AgentEntriesPerDay => "time entries started per day by API tokens",
            Self::Passkeys => "passkeys per account",
            Self::WebhooksPerBoard => "webhooks per board",
            Self::InboundPerBoard => "inbound addresses per board",
            Self::AgentRoles => "agent roles per account",
            Self::Dashboards => "dashboards per account",
            Self::BoardBytesWithBin => {
                "MiB stored per board, and the deleted tasks in its recycle bin keep their files until it is emptied"
            }
        }
    }
}

/// A file placed in the attachment store whose row is not yet written.
struct StoredFile {
    id: String,
    size: u64,
    sha256: Option<String>,
    url: Option<String>,
    edited_at: Option<String>,
}

/// Refusal of an upload to a task that already holds an attachment with the same name or the same
/// bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DuplicateAttachment {
    /// The id of the attachment the task already holds.
    pub existing_id: String,
    /// The name of the attachment the task already holds.
    pub name: String,
}

impl DuplicateAttachment {
    /// Returns the refusal of a file called `name` whose bytes hash to `sha256`, when `held`, the
    /// attachments of its task, has one with that name or that hash. An attachment stored before
    /// hashes has none, and matches by name alone.
    fn among(held: &[TaskAttachment], name: &str, sha256: Option<&str>) -> Option<Self> {
        held.iter()
            .find(|held| {
                held.name == name || (sha256.is_some() && held.sha256.as_deref() == sha256)
            })
            .map(|held| Self {
                existing_id: held.id.clone(),
                name: held.name.clone(),
            })
    }
}

impl fmt::Display for DuplicateAttachment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the task already holds this file as attachment {} named {}",
            self.existing_id, self.name
        )
    }
}

impl Error for DuplicateAttachment {}

/// Refusal of a palette copy that would strand or recolor a task of the target board.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteStrandsColor {
    /// The internal id of the custom color a task of the target board uses, such as `custom1`.
    pub value: String,
}

impl fmt::Display for PaletteStrandsColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "a task of this board uses its custom color {}, and the source board has no custom color {} with the same hex",
            self.value, self.value
        )
    }
}

impl Error for PaletteStrandsColor {}

/// Refusal of a task create or cross-board move into a board whose numbering has no number left.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct NumberingExhausted;

impl fmt::Display for NumberingExhausted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the board's numbering has no number left; remove the numbering and activate one under another prefix"
        )
    }
}

impl Error for NumberingExhausted {}

/// Refusal of a token name that another token of the account holds, whatever its letter case.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TokenNameTaken;

impl fmt::Display for TokenNameTaken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("another token of the account has that name")
    }
}

impl Error for TokenNameTaken {}

/// The field of a token an edit may change. A name left as [`None`] stays as it is.
#[derive(Debug)]
pub struct TokenEdit {
    /// The new name.
    pub name: Option<String>,
}

/// Why a child token was not stored.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ChildTokenRefusal {
    /// When the issuing token was revoked or never existed on the account.
    ParentGone,
    /// When the issuing token has passed its expiry.
    ParentExpired,
    /// When another token of the account has the name, whatever its letter case.
    NameTaken,
    /// When the issuing token was itself issued, so its child may not hold `tokens.issue`.
    IssuerIsIssued,
    /// When the child would live longer than the issuing token allows its children.
    LifetimeTooLong {
        /// Most hours a child of the issuing token may live.
        allowed_hours: Hours,
    },
}

/// Why a token was not stored as a child issued as an agent role.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RoleTokenRefusal {
    /// When the account holds no such role.
    UnknownRole,
    /// When a check every child token passes refused it.
    Child(ChildTokenRefusal),
}

/// Refusal of a write that would take an account past one of its quotas or a fixed bound.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct QuotaExceeded {
    /// The limit the write would break.
    pub bound: Bound,
    /// What the limit allows.
    pub limit: u64,
}

impl QuotaExceeded {
    /// Returns the refusal of a write past `quota`, which allows `limit`.
    #[must_use]
    pub fn of(quota: Quota, limit: u32) -> Self {
        Self {
            bound: Bound::Quota(quota),
            limit: u64::from(limit),
        }
    }
}

impl fmt::Display for QuotaExceeded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.bound {
            Bound::Quota(Quota::StoredMibPerAccount) => {
                write!(f, "this account has used its {} MiB of storage", self.limit)
            }
            bound => write!(
                f,
                "limit reached: at most {} {}",
                self.limit,
                bound.describe()
            ),
        }
    }
}

impl Error for QuotaExceeded {}

/// Refusal to open a session for an account the admin suspended.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SessionRefused;

impl fmt::Display for SessionRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the admin suspended this account")
    }
}

impl Error for SessionRefused {}

/// A session cookie value, which hashes to the key its session is stored under.
#[derive(Copy, Clone)]
pub struct SessionToken<'a>(&'a str);

impl<'a> SessionToken<'a> {
    /// Wraps the cookie value `raw`.
    pub fn new(raw: &'a str) -> Self {
        Self(raw)
    }

    /// Returns the key the session is stored under.
    fn key(self) -> String {
        hash_session_token(self.0)
    }
}

impl fmt::Debug for SessionToken<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionToken(..)")
    }
}

/// Longest device label a session keeps, in characters.
const MAX_SESSION_DEVICE_CHARS: usize = 100;

/// Characters of a session's key that name it in the sessions list.
const SESSION_PUBLIC_ID_CHARS: usize = 16;

/// One session in the sessions list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionListing {
    /// The name that ends this session, a prefix of the session's key.
    pub id: String,
    /// The browser and system the sign-in came from, empty when unknown.
    pub device: String,
    /// RFC 3339 time of the sign-in.
    pub created_at: String,
    /// Whether the request asking is this session.
    pub current: bool,
}

/// What ending one listed session did.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SessionEndOutcome {
    /// The session ended.
    Ended,
    /// When the account has no such session.
    NotFound,
    /// When it is the session asking, which stays.
    Current,
}

/// Returns the part of a session's key that names it in the sessions list.
fn session_public_id(key: &str) -> &str {
    key.get(..SESSION_PUBLIC_ID_CHARS).unwrap_or(key)
}

/// Most API tokens one account may hold, the admin's included.
pub const MAX_API_TOKENS_PER_ACCOUNT: usize = 50;

/// Most passkeys one account may hold, the admin's included.
pub const MAX_PASSKEYS_PER_ACCOUNT: usize = 10;

/// Most webhooks one board may hold.
pub const MAX_WEBHOOKS_PER_BOARD: usize = 20;

/// Most inbound addresses one board may hold.
pub const MAX_INBOUND_PER_BOARD: usize = 20;

/// Most agent roles one account may hold.
pub const MAX_AGENT_ROLES_PER_ACCOUNT: usize = 50;

/// Most bytes one task's stored row may take, so reading or rewriting a task stays cheap.
pub const MAX_TASK_ROW_BYTES: usize = 1_048_576;

/// Most bytes one field definition's stored row may take, 256 KiB.
pub const MAX_FIELD_DEF_ROW_BYTES: usize = 262_144;

/// Most bytes one saved template's stored row may take, 8 MiB.
pub const MAX_TEMPLATE_ROW_BYTES: usize = 8_388_608;

/// Most bytes the snapshot of one board copy may take, 64 MiB.
pub const MAX_BOARD_COPY_BYTES: usize = 67_108_864;

/// Returns the refusal of `adding` more tokens for `account` when they would take it past
/// [`MAX_API_TOKENS_PER_ACCOUNT`] tokens made by hand, read inside that write's transaction. A
/// token another token issued does not count.
fn txn_token_cap_reached(
    txn: &WriteTxn<'_>,
    account: &str,
    adding: usize,
) -> DbResult<Option<QuotaExceeded>> {
    Ok(token_cap_refusal(
        &txn_account_tokens(txn, account)?,
        adding,
    ))
}

/// Returns the refusal of `adding` more tokens made by hand when `tokens`, those of one account,
/// would then pass [`MAX_API_TOKENS_PER_ACCOUNT`] of them. A token another token issued does not
/// count.
#[must_use]
fn token_cap_refusal(tokens: &[ApiTokenRecord], adding: usize) -> Option<QuotaExceeded> {
    let held = tokens
        .iter()
        .filter(|token| token.parent_id.is_none())
        .count();
    (held + adding > MAX_API_TOKENS_PER_ACCOUNT).then_some(QuotaExceeded {
        bound: Bound::ApiTokens,
        limit: MAX_API_TOKENS_PER_ACCOUNT as u64,
    })
}

/// Returns the quotas `owner` is held to, read inside an open transaction. Single mode, the
/// admin and the ownerless id have none.
fn txn_member_quotas(txn: &impl Reads, owner: &str) -> DbResult<Option<Quotas>> {
    let settings = txn_instance_settings(txn)?;
    if settings.mode != InstanceMode::Multi {
        return Ok(None);
    }
    let member =
        read_in::<UserRow>(txn, USERS, owner)?.is_some_and(|user| user.role != AccountRole::Admin);
    Ok(member.then_some(settings.quotas))
}

/// Refuses, with [`QuotaExceeded`], a write that leaves `owner` holding `after` items of `quota`,
/// inside that transaction. Single mode, the admin and the ownerless id have no quotas.
fn txn_refuse_over_quota(
    txn: &impl Reads,
    owner: &str,
    quota: Quota,
    after: usize,
) -> DbResult<()> {
    let Some(quotas) = txn_member_quotas(txn, owner)? else {
        return Ok(());
    };
    let limit = quotas.limit(quota);
    if after > limit as usize {
        return Err(Box::new(QuotaExceeded::of(quota, limit)));
    }
    Ok(())
}

/// Refuses, with [`QuotaExceeded`], a write that leaves board `board_id` holding `after` items of
/// the per-board `quota`.
fn txn_refuse_board_over_quota(
    txn: &WriteTxn<'_>,
    board_id: &str,
    quota: Quota,
    after: usize,
) -> DbResult<()> {
    let Some(board) = txn_read_one::<BoardRow>(txn, BOARDS, board_id)? else {
        return Ok(());
    };
    txn_refuse_over_quota(txn, &board.owner_id, quota, after)
}

/// Returns whether swimlane `lane_id` is archived, read inside an open write transaction.
fn txn_lane_archived(txn: &WriteTxn<'_>, lane_id: Option<&str>) -> DbResult<bool> {
    let Some(lane_id) = lane_id else {
        return Ok(false);
    };
    let lane: Option<SwimlaneRow> = txn_read_one(txn, SWIMLANES, lane_id)?;
    Ok(lane.is_some_and(|lane| lane.archived))
}

/// Returns the work tasks of column `column_id` that count toward its limits, which leaves out
/// those in an archived swimlane, read inside an open write transaction.
pub(crate) fn txn_wip_cards(txn: &WriteTxn<'_>, column_id: &str) -> DbResult<Vec<TaskRow>> {
    let held: Vec<TaskRow> = txn_indexed_rows(txn, TASKS_BY_COLUMN, column_id, TASKS)?;
    let mut cards = Vec::new();
    for task in column_work_tasks(&held, column_id) {
        if !txn_lane_archived(txn, task.swimlane_id.as_deref())? {
            cards.push(task.clone());
        }
    }
    Ok(cards)
}

/// Returns the refusal of putting work task `task` into `target` when that would pass the column's
/// limit or its limit group's, read inside an open write transaction. `from` is the column the
/// task leaves, none for a task that is new to the board. A task that stays in its column, and a
/// task that holds no work, never add to it.
fn txn_wip_refusal(
    txn: &WriteTxn<'_>,
    task: &TaskRow,
    target: &ColumnRow,
    from: Option<&str>,
) -> DbResult<Option<WipRefused>> {
    if !task.is_work() || from == Some(target.id.as_str()) {
        return Ok(None);
    }
    let points_board = txn_points_board(txn, &target.board_id)
        .context("Failed to read the board's estimate mode")?;
    if let Some(limit) = target.wip_limit
        && target.wip_limit_applies(points_board)
    {
        if target.wip_limit_in_hours() {
            let held: i64 = txn_wip_cards(txn, &target.id)?
                .iter()
                .filter(|other| other.id != task.id)
                .map(ColumnTask::estimate_minutes)
                .sum();
            let added = task.estimate_minutes();
            if added > 0 && held + added > limit * 60 {
                return Ok(Some(WipRefused::Column {
                    held: WipHeld::Minutes(held),
                    limit,
                }));
            }
        } else {
            let count = txn_wip_cards(txn, &target.id)?
                .iter()
                .filter(|other| other.id != task.id)
                .count();
            if count as i64 >= limit {
                return Ok(Some(WipRefused::Column {
                    held: WipHeld::Tasks(count),
                    limit,
                }));
            }
        }
    }
    let group = txn_group_over_limit(
        txn,
        &target.board_id,
        &task.id,
        from.unwrap_or_default(),
        &target.id,
    )?;
    Ok(group.map(|(count, limit)| WipRefused::Group { count, limit }))
}

/// Returns whether board `board_id` estimates in points, read inside an open write transaction.
/// A board that is gone counts as not estimating in points.
fn txn_points_board(txn: &WriteTxn<'_>, board_id: &str) -> DbResult<bool> {
    let board =
        txn_read_one::<BoardRow>(txn, BOARDS, board_id).context("Failed to read the board")?;
    Ok(board.is_some_and(|board| board.config_bool(ESTIMATE_IN_POINTS_KEY)))
}

/// Returns how board `board_id` enforces its limits, read inside an open write transaction.
fn txn_limit_mode(txn: &WriteTxn<'_>, board_id: &str) -> DbResult<LimitMode> {
    let board = txn_read_one::<BoardRow>(txn, BOARDS, board_id)?;
    Ok(board.map_or_else(LimitMode::default, |board| board.limit_mode()))
}

/// Returns the refusal for the first column of board `board_id` that holds more work than its
/// limit, read inside an open write transaction.
fn txn_board_over_wip(txn: &WriteTxn<'_>, board_id: &str) -> DbResult<Option<WipRefused>> {
    let columns: Vec<ColumnRow> = txn_indexed_rows(txn, COLUMNS_BY_BOARD, board_id, COLUMNS)?;
    let points_board =
        txn_points_board(txn, board_id).context("Failed to read the board's estimate mode")?;
    for column in columns {
        let Some(limit) = column.wip_limit else {
            continue;
        };
        if !column.wip_limit_applies(points_board) {
            continue;
        }
        let held = txn_wip_cards(txn, &column.id)?;
        if column.wip_limit_in_hours() {
            let minutes: i64 = held.iter().map(ColumnTask::estimate_minutes).sum();
            if minutes > limit * 60 {
                let held = WipHeld::Minutes(minutes);
                return Ok(Some(WipRefused::Column { held, limit }));
            }
        } else {
            let count = held.len();
            if count as i64 > limit {
                let held = WipHeld::Tasks(count);
                return Ok(Some(WipRefused::Column { held, limit }));
            }
        }
    }
    Ok(None)
}

/// Returns how many tasks board `board_id` holds, read inside an open write transaction.
fn txn_board_task_count(txn: &WriteTxn<'_>, board_id: &str) -> DbResult<usize> {
    let mut count = 0;
    for column in txn_mmap_get(txn, COLUMNS_BY_BOARD, board_id)? {
        count += txn_mmap_get(txn, TASKS_BY_COLUMN, &column)?.len();
    }
    Ok(count)
}

/// Refuses a write into board `board_id` when the board is gone or its owner may not write, inside
/// that write's transaction.
fn txn_refuse_stranded_board(txn: &WriteTxn<'_>, board_id: &str) -> DbResult<()> {
    let board: BoardRow = txn_read_one(txn, BOARDS, board_id)?
        .ok_or_else(|| format!("board {board_id} not found"))?;
    txn_refuse_stranded(txn, &AccountId::new(board.owner_id))
}

/// Returns a new active account named `username`.
fn new_user(username: &str, role: AccountRole) -> UserRow {
    UserRow {
        id: Uuid::new_v4().to_string(),
        username: username.to_string(),
        role,
        status: AccountStatus::Active,
        created_at: Utc::now().timestamp(),
    }
}

/// Values stored under `key` in a multimap, read inside an open write
/// transaction.
fn txn_mmap_get(
    txn: &WriteTxn<'_>,
    table: MultimapTableDefinition<'_, &str, &str>,
    key: &str,
) -> DbResult<Vec<String>> {
    let tbl = txn.open_multimap_table(table)?;
    let mut out = Vec::new();
    for guard in tbl.get(key)? {
        out.push(guard?.value().to_owned());
    }
    Ok(out)
}

/// Rows that `index[key]` points at in `table`, read inside an open write
/// transaction. Dangling index entries are skipped.
fn txn_indexed_rows<T: DeserializeOwned>(
    txn: &WriteTxn<'_>,
    index: MultimapTableDefinition<'_, &str, &str>,
    key: &str,
    table: TableDefinition<'_, &str, &[u8]>,
) -> DbResult<Vec<T>> {
    let mut rows = Vec::new();
    for id in txn_mmap_get(txn, index, key)? {
        if let Some(row) = txn_read_one(txn, table, &id)? {
            rows.push(row);
        }
    }
    Ok(rows)
}

/// Drops `account`'s active timer when it runs on a task `is_removed` says is being deleted,
/// inside that deletion's write transaction.
fn txn_clear_timer_if(
    txn: &WriteTxn<'_>,
    account: &str,
    is_removed: impl Fn(&str) -> bool,
) -> DbResult<()> {
    let timer: Option<ActiveTimer> = txn_read_one(txn, ACTIVE_TIMER, account)?;
    if timer
        .and_then(|timer| timer.task_id)
        .is_some_and(|id| is_removed(&id))
    {
        txn.open_table(ACTIVE_TIMER)?.remove(account)?;
    }
    Ok(())
}

/// Returns the name of a card in swimlane `lane_id` that any account's timer runs on, inside an
/// open write transaction.
fn txn_timer_card_in_lane(txn: &WriteTxn<'_>, lane_id: &str) -> DbResult<Option<String>> {
    let timers: Vec<ActiveTimer> = rows_in(&txn.open_table(ACTIVE_TIMER)?)?;
    for task_id in timers.into_iter().filter_map(|timer| timer.task_id) {
        let task = txn_read_one::<TaskRow>(txn, TASKS, &task_id)?;
        if let Some(task) = task.filter(|task| task.swimlane_id.as_deref() == Some(lane_id)) {
            return Ok(Some(task.name));
        }
    }
    Ok(None)
}

/// One column x swimlane cell's tasks in position order (id breaks ties),
/// read inside an open write transaction.
fn txn_cell_tasks(
    txn: &WriteTxn<'_>,
    column_id: &str,
    swimlane_id: Option<&str>,
) -> DbResult<Vec<TaskRow>> {
    let mut tasks: Vec<TaskRow> = txn_indexed_rows(txn, TASKS_BY_COLUMN, column_id, TASKS)?;
    tasks.retain(|task| task.swimlane_id.as_deref() == swimlane_id);
    tasks.sort_by(|a, b| {
        a.position
            .total_cmp(&b.position)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(tasks)
}

/// Rewrites one cell's positions as dense 0..n inside an open write
/// transaction. Tasks whose position changes get `updated_at` stamped.
fn txn_renumber_cell(
    txn: &WriteTxn<'_>,
    column_id: &str,
    swimlane_id: Option<&str>,
) -> DbResult<()> {
    let tasks = txn_cell_tasks(txn, column_id, swimlane_id)?;
    let mut tbl = txn.open_table(TASKS)?;
    for (index, mut task) in tasks.into_iter().enumerate() {
        if task.position == index as f64 {
            continue;
        }
        task.position = index as f64;
        task.updated_at = Some(Utc::now().to_rfc3339());
        txn_store_task(txn, &mut tbl, &task, OverQuota::Allow, Actor::SYSTEM)?;
    }
    Ok(())
}

/// Next free position after `positions`, or 0 when there are none.
fn next_position(positions: impl Iterator<Item = i64>) -> i64 {
    positions.max().map(|max| max + 1).unwrap_or(0)
}

/// Inserts a color row for a standard value inside an open write
/// transaction; returns its id.
fn txn_insert_color(
    txn: &WriteTxn<'_>,
    board_id: &str,
    color: NewColor<'_>,
    over: OverQuota,
) -> DbResult<String> {
    txn_refuse_stranded_board(txn, board_id)?;
    AccountDb::validate_color_label(color.label)
        .map_err(|message| -> Box<dyn Error> { message.into() })?;
    TextCap::COLOR_DESCRIPTION.check(color.description)?;
    let (background_hex, border_hex, light_hex) = match color.hex {
        Some(hex) if is_custom_color(color.value) => {
            custom_color_hexes(hex).ok_or_else(|| format!("not a hex color: {hex}"))?
        }
        _ => {
            let (background, border, light, _) = standard_color(color.value)
                .ok_or_else(|| format!("unknown color value: {}", color.value))?;
            (
                background.to_string(),
                border.to_string(),
                light.to_string(),
            )
        }
    };
    let id = Uuid::new_v4().to_string();
    let row = ColorRow {
        id: id.clone(),
        board_id: board_id.to_string(),
        value: color.value.to_string(),
        label: color.label.to_string(),
        description: color.description.to_string(),
        background_hex,
        border_hex,
        light_hex,
        enabled: color.enabled,
        is_default: color.is_default,
        sort_order: color.sort_order,
    };
    txn_store_owned(txn, TASK_COLORS, &id, &row, over)?;
    mmap_insert(txn, COLORS_BY_BOARD, board_id, &id)?;
    Ok(id)
}

/// A board's colors in sort order, read inside an open write transaction.
fn txn_board_colors(txn: &WriteTxn<'_>, board_id: &str) -> DbResult<Vec<ColorRow>> {
    let mut colors: Vec<ColorRow> = txn_indexed_rows(txn, COLORS_BY_BOARD, board_id, TASK_COLORS)?;
    colors.sort_by(|a, b| {
        a.sort_order
            .cmp(&b.sort_order)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(colors)
}

/// Gives an existing board without colors the standard palette inside an
/// open write transaction. Returns true when it wrote rows.
fn txn_ensure_board_colors(txn: &WriteTxn<'_>, board_id: &str) -> DbResult<bool> {
    if !txn_mmap_get(txn, COLORS_BY_BOARD, board_id)?.is_empty()
        || txn_read_one::<BoardRow>(txn, BOARDS, board_id)?.is_none()
    {
        return Ok(false);
    }
    txn_insert_color_specs(txn, board_id, standard_color_specs())?;
    Ok(true)
}

/// Inserts one color row per spec into a board inside an open write transaction.
fn txn_insert_color_specs(
    txn: &WriteTxn<'_>,
    board_id: &str,
    specs: Vec<(&'static str, &'static str, bool, bool, i64)>,
) -> DbResult<()> {
    for (value, label, enabled, is_default, sort_order) in specs {
        txn_insert_color(
            txn,
            board_id,
            NewColor {
                value,
                hex: None,
                label,
                description: "",
                enabled,
                is_default,
                sort_order,
            },
            OverQuota::Allow,
        )?;
    }
    Ok(())
}

/// Promotes the first enabled color (else the first color) to default when
/// a board has none, inside an open write transaction.
fn txn_ensure_single_default(txn: &WriteTxn<'_>, board_id: &str) -> DbResult<()> {
    let colors = txn_board_colors(txn, board_id)?;
    if colors.iter().any(|color| color.is_default) {
        return Ok(());
    }
    if let Some(first) = colors
        .iter()
        .find(|color| color.enabled)
        .or_else(|| colors.first())
    {
        let promoted = ColorRow {
            is_default: true,
            ..first.clone()
        };
        txn_store_owned(txn, TASK_COLORS, &promoted.id, &promoted, OverQuota::Allow)?;
    }
    Ok(())
}

/// Appends a column to a board inside an open write transaction; returns
/// its id.
fn txn_insert_column(
    txn: &WriteTxn<'_>,
    board_id: &str,
    name: &str,
    wip_limit: Option<i64>,
    is_done: bool,
    stage: Option<ColumnStage>,
    over: OverQuota,
) -> DbResult<String> {
    TextCap::COLUMN_NAME.check(name)?;
    txn_refuse_stranded_board(txn, board_id)?;
    let columns: Vec<ColumnRow> = txn_indexed_rows(txn, COLUMNS_BY_BOARD, board_id, COLUMNS)?;
    txn_refuse_board_over_quota(txn, board_id, Quota::ColumnsPerBoard, columns.len() + 1)?;
    let id = Uuid::new_v4().to_string();
    let row = ColumnRow {
        id: id.clone(),
        board_id: board_id.to_string(),
        name: name.to_string(),
        position: next_position(columns.iter().map(|column| column.position)),
        wip_limit,
        is_done,
        description: String::new(),
        collapsed: false,
        config_json: "{}".to_string(),
        former_names: Vec::new(),
        watchers: Vec::new(),
        stage,
        clears_blockers: false,
    };
    txn_store_owned(txn, COLUMNS, &id, &row, over)?;
    mmap_insert(txn, COLUMNS_BY_BOARD, board_id, &id)?;
    Ok(id)
}

/// Appends a swimlane to a board inside an open write transaction and returns its id. A board's
/// first lane becomes its main lane.
fn txn_insert_swimlane(
    txn: &WriteTxn<'_>,
    board_id: &str,
    name: &str,
    over: OverQuota,
) -> DbResult<String> {
    TextCap::SWIMLANE_NAME.check(name)?;
    txn_refuse_stranded_board(txn, board_id)?;
    let lanes: Vec<SwimlaneRow> = txn_indexed_rows(txn, SWIMLANES_BY_BOARD, board_id, SWIMLANES)?;
    txn_refuse_board_over_quota(txn, board_id, Quota::SwimlanesPerBoard, lanes.len() + 1)?;
    let id = Uuid::new_v4().to_string();
    let row = SwimlaneRow {
        id: id.clone(),
        board_id: board_id.to_string(),
        name: name.to_string(),
        position: next_position(lanes.iter().map(|lane| lane.position)),
        description: String::new(),
        limits: Vec::new(),
        collapsed: false,
        archived: false,
        height: None,
    };
    txn_store_owned(txn, SWIMLANES, &id, &row, over)?;
    mmap_insert(txn, SWIMLANES_BY_BOARD, board_id, &id)?;
    if lanes.is_empty() {
        txn_merge_board_config(txn, board_id, main_swimlane_entry(&id))?;
    }
    Ok(id)
}

/// Moves swimlane `id` to `position` in its board's order inside an open write transaction.
/// Positions are renumbered densely. Returns false when the swimlane is unknown.
fn txn_move_swimlane(txn: &WriteTxn<'_>, id: &str, position: i64) -> DbResult<bool> {
    let Some(lane) = txn_read_one::<SwimlaneRow>(txn, SWIMLANES, id)? else {
        return Ok(false);
    };
    let mut lanes: Vec<SwimlaneRow> =
        txn_indexed_rows(txn, SWIMLANES_BY_BOARD, &lane.board_id, SWIMLANES)?;
    lanes.retain(|lane| lane.id != id);
    lanes.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
    let at = position.clamp(0, lanes.len() as i64) as usize;
    lanes.insert(at, lane);
    for (index, mut row) in lanes.into_iter().enumerate() {
        row.position = index as i64;
        txn_store_owned(txn, SWIMLANES, &row.id, &row, OverQuota::Allow)?;
    }
    Ok(true)
}

/// Points a board's `blocked_column_id` at `column_id`, or removes the key when `blocked` is false
/// and it names `column_id`, inside an open write transaction.
fn txn_set_blocked_column(
    txn: &WriteTxn<'_>,
    board_id: &str,
    column_id: &str,
    blocked: bool,
) -> DbResult<()> {
    let Some(mut board) = txn_read_one::<BoardRow>(txn, BOARDS, board_id)? else {
        return Ok(());
    };
    let mut cfg: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&board.config_json).unwrap_or_default();
    if blocked {
        cfg.insert(BLOCKED_COLUMN_KEY.to_string(), column_id.into());
    } else if board.is_blocked_column(column_id) {
        cfg.remove(BLOCKED_COLUMN_KEY);
    } else {
        return Ok(());
    }
    board.config_json = serde_json::to_string(&cfg)?;
    txn_store_board(txn, &board, OverQuota::Allow)
}

/// Merges `updates` into a board's config bag inside an open write
/// transaction; an unknown board is left alone.
fn txn_merge_board_config(
    txn: &WriteTxn<'_>,
    board_id: &str,
    updates: serde_json::Map<String, serde_json::Value>,
) -> DbResult<()> {
    let Some(mut board) = txn_read_one::<BoardRow>(txn, BOARDS, board_id)? else {
        return Ok(());
    };
    let mut cfg: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&board.config_json).unwrap_or_default();
    cfg.extend(updates);
    board.config_json = serde_json::to_string(&cfg)?;
    txn_store_board(txn, &board, OverQuota::Allow)
}

/// Returns the id of the first unarchived board of `boards`, or of the first when every board is
/// archived.
fn first_board(boards: &[BoardRow]) -> Option<String> {
    let first = boards
        .iter()
        .find(|board| !board.config_bool("archived"))
        .or_else(|| boards.first());
    first.map(|board| board.id.clone())
}

/// Returns the id of the first unarchived lane of `lanes`, which arrive in board order, or none
/// when every lane is archived.
pub(crate) fn first_unarchived_lane_id(lanes: &[SwimlaneRow]) -> Option<String> {
    lanes
        .iter()
        .find(|lane| !lane.archived)
        .map(|lane| lane.id.clone())
}

/// Inserts a bare board row for `owner` inside an open write transaction, joining the set of the
/// API token `joining_token`, and returns its id.
fn txn_insert_board(
    txn: &WriteTxn<'_>,
    owner: &AccountId,
    name: &str,
    joining_token: &str,
    over: OverQuota,
) -> DbResult<String> {
    txn_refuse_stranded(txn, owner)?;
    let held = txn_mmap_get(txn, BOARDS_BY_OWNER, owner.as_str())?.len();
    txn_refuse_over_quota(txn, owner.as_str(), Quota::BoardsPerAccount, held + 1)?;
    let id = Uuid::new_v4().to_string();
    let row = BoardRow {
        id: id.clone(),
        name: name.to_string(),
        position: 0,
        owner_id: owner.as_str().to_string(),
        config_json: "{}".to_string(),
        report_bookmarks: Vec::new(),
        export_templates: Vec::new(),
        seats: Vec::new(),
        limit_groups: Vec::new(),
    };
    txn_store_owned(txn, BOARDS, &id, &row, over)?;
    mmap_insert(txn, BOARDS_BY_OWNER, owner.as_str(), &id)?;
    txn.open_table(BOARD_ACTIVITY)?
        .insert(id.as_str(), Utc::now().timestamp())?;
    txn_join_token_set(txn, joining_token, &id)?;
    Ok(id)
}

/// Adds board `board_id` to the set of API token `token_id`, when that token has one.
fn txn_join_token_set(txn: &WriteTxn<'_>, token_id: &str, board_id: &str) -> DbResult<()> {
    let Some(mut token) = txn_read_one::<ApiTokenRecord>(txn, API_TOKENS, token_id)? else {
        return Ok(());
    };
    if let BoardAccess::Only(ids) = &mut token.boards
        && ids.insert(board_id.to_string())
    {
        write_one(txn, API_TOKENS, token_id, &token)?;
        if let Some(role_id) = token.stamp.role_id.as_deref() {
            mmap_insert(
                txn,
                TOKENS_BY_ROLE_BOARD,
                &role_board_key(role_id, board_id),
                token_id,
            )?;
        }
    }
    Ok(())
}

/// Removes board `board_id` from the set of every token and device request of `owner`.
pub(crate) fn txn_prune_token_sets(
    txn: &WriteTxn<'_>,
    owner: &str,
    board_id: &str,
) -> DbResult<()> {
    for token_id in txn_mmap_get(txn, TOKENS_BY_ACCOUNT, owner)? {
        for table in [API_TOKENS, SUSPENDED_TOKENS] {
            let Some(mut token) = txn_read_one::<ApiTokenRecord>(txn, table, &token_id)? else {
                continue;
            };
            if token.boards.forget(board_id) {
                write_one(txn, table, &token_id, &token)?;
                if let Some(role_id) = token.stamp.role_id.as_deref() {
                    mmap_remove(
                        txn,
                        TOKENS_BY_ROLE_BOARD,
                        &role_board_key(role_id, board_id),
                        &token_id,
                    )?;
                }
            }
        }
    }
    for key in txn_mmap_get(txn, DEVICES_BY_ACCOUNT, owner)? {
        let Some(mut request) = txn_read_one::<DeviceAuthRow>(txn, DEVICE_AUTHS, &key)? else {
            continue;
        };
        if request.boards.forget(board_id) {
            write_one(txn, DEVICE_AUTHS, &key, &request)?;
        }
    }
    Ok(())
}

// ---- Per-board color defaults (KanbanFlow parity) ----

/// Per-color defaults for a new board's standard palette:
/// (value, label, enabled, is_default, sort_order). Hex values are fixed
/// per standard color (see `STANDARD_COLORS` in models.rs).
fn standard_color_specs() -> Vec<(&'static str, &'static str, bool, bool, i64)> {
    let mut specs = vec![
        ("yellow", "Yellow", true, true, 1),
        ("green", "Green", true, false, 2),
        ("blue", "Blue", true, false, 3),
        ("red", "Red", true, false, 4),
    ];

    // KanbanFlow enables its whole standard palette on a new board
    specs.extend([
        ("orange", "Orange", true, false, 5),
        ("purple", "Purple", true, false, 6),
        ("magenta", "Magenta", true, false, 7),
        ("cyan", "Cyan", true, false, 8),
        ("brown", "Brown", true, false, 9),
        ("white", "White", true, false, 10),
    ]);
    specs
}

/// Per-color defaults for the Pomodoro board template, in the same tuple shape as
/// [`standard_color_specs`]. The four pomodoro-count colors are renamed and enabled, the other six
/// disabled (KanbanFlow reference: kf331-kanbanflow-settings-colors-recovered-20261016.png).
fn pomodoro_color_specs() -> Vec<(&'static str, &'static str, bool, bool, i64)> {
    vec![
        ("yellow", "1 Pomodoro", true, true, 1),
        ("green", "2 Pomodori", true, false, 2),
        ("blue", "3 Pomodori", true, false, 3),
        ("red", ">3 Pomodori", true, false, 4),
        ("orange", "Orange", false, false, 5),
        ("purple", "Purple", false, false, 6),
        ("magenta", "Magenta", false, false, 7),
        ("cyan", "Cyan", false, false, 8),
        ("brown", "Brown", false, false, 9),
        ("white", "White", false, false, 10),
    ]
}

/// The built-in "Pomodoro board" template snapshot: the 10-color palette
/// with the Pomodoro scheme, four columns, and the lone main lane.
fn pomodoro_template_snapshot() -> serde_json::Value {
    let colors: Vec<serde_json::Value> = pomodoro_color_specs()
        .iter()
        .map(|(value, label, enabled, is_default, sort_order)| {
            let (bg, border, light, _) = standard_color(value).expect("known standard color");
            serde_json::json!({
                "value": value,
                "label": label,
                "description": "",
                "background_hex": bg,
                "border_hex": border,
                "light_hex": light,
                "enabled": enabled,
                "is_default": is_default,
                "sort_order": sort_order,
            })
        })
        .collect();
    serde_json::json!({
        "colors": colors,
        "columns": [
            {"name": "To-do", "wip_limit": null, "is_done": false, "position": 0},
            {"name": "Do today", "wip_limit": null, "is_done": false, "position": 1},
            {"name": "In progress", "wip_limit": 3, "is_done": false, "position": 2},
            {"name": "Done", "wip_limit": null, "is_done": true, "position": 3},
        ],
        "swimlanes": [
            {"name": "Default", "position": 0},
        ],

        // Starter tasks demonstrating the pomodoro color scheme, e.g. "Pomodoro 1"
        "tasks": [
            {
                "name": "Pomodoro 1",
                "description": "",
                "size": 1,
                "color_value": "yellow",
                "column": "To-do",
                "swimlane": "Default",
                "position": 0.0,
                "due_at": null,
                "due_repeat": null,
                "estimate_hours": null,
                "subtasks": [],
                "labels": []
            },
            {
                "name": "Pomodoro 2",
                "description": "",
                "size": 2,
                "color_value": "green",
                "column": "Do today",
                "swimlane": "Default",
                "position": 0.0,
                "due_at": null,
                "due_repeat": null,
                "estimate_hours": null,
                "subtasks": [],
                "labels": []
            },
            {
                "name": "Pomodoro 3",
                "description": "",
                "size": 3,
                "color_value": "blue",
                "column": "In progress",
                "swimlane": "Default",
                "position": 0.0,
                "due_at": null,
                "due_repeat": null,
                "estimate_hours": null,
                "subtasks": [],
                "labels": []
            },
        ],
    })
}

/// The built-in "Kanban basics" template snapshot: the standard 10-color
/// palette with standard labels, the classic To-do / In progress / Done
/// column layout, and a single "Default" swimlane.
fn kanban_basics_template_snapshot() -> serde_json::Value {
    let colors: Vec<serde_json::Value> = STANDARD_COLORS
        .iter()
        .enumerate()
        .map(|(i, (value, _, _, _, standard_label))| {
            let (bg, border, light, _) = standard_color(value).expect("known standard color");
            serde_json::json!({
                "value": value,
                "label": standard_label,
                "description": "",
                "background_hex": bg,
                "border_hex": border,
                "light_hex": light,
                "enabled": true,
                "is_default": *value == "yellow",
                "sort_order": (i as i64) + 1,
            })
        })
        .collect();
    serde_json::json!({
        "colors": colors,
        "columns": [
            {"name": "To-do", "wip_limit": null, "is_done": false, "position": 0},
            {"name": "In progress", "wip_limit": null, "is_done": false, "position": 1},
            {"name": "Done", "wip_limit": null, "is_done": true, "position": 2},
        ],
        "swimlanes": [
            {"name": "Default", "position": 0},
        ],
    })
}

const SIMPLE_BOARD_OFF_COLORS: [&str; 2] = ["brown", "white"];

/// The palette of a board made without a template: [`standard_color_specs`] with
/// [`SIMPLE_BOARD_OFF_COLORS`] disabled.
fn simple_board_color_specs() -> Vec<(&'static str, &'static str, bool, bool, i64)> {
    standard_color_specs()
        .into_iter()
        .map(|(value, label, enabled, is_default, sort_order)| {
            let enabled = enabled && !SIMPLE_BOARD_OFF_COLORS.contains(&value);
            (value, label, enabled, is_default, sort_order)
        })
        .collect()
}

/// The snapshot a board gets when a person creates one without picking a template, matching
/// KanbanFlow's "Simple task board": To-do, Doing and Done with no WIP limits, the standard palette
/// with Brown and White off, and the lone main lane the board page renders without a label.
fn simple_task_board_snapshot() -> serde_json::Value {
    let colors: Vec<serde_json::Value> = simple_board_color_specs()
        .iter()
        .map(|(value, label, enabled, is_default, sort_order)| {
            let (bg, border, light, _) = standard_color(value).expect("known standard color");
            serde_json::json!({
                "value": value,
                "label": label,
                "description": "",
                "background_hex": bg,
                "border_hex": border,
                "light_hex": light,
                "enabled": enabled,
                "is_default": is_default,
                "sort_order": sort_order,
            })
        })
        .collect();
    serde_json::json!({
        "colors": colors,
        "columns": [
            {"name": "To-do", "wip_limit": null, "is_done": false, "position": 0},
            {"name": "Doing", "wip_limit": null, "is_done": false, "position": 1},
            {"name": "Done", "wip_limit": null, "is_done": true, "position": 2},
        ],
        "swimlanes": [
            {"name": "Default", "position": 0},
        ],
    })
}

/// Returns the snapshot of a built-in layout: the simple board's palette and lane with the columns
/// of `layout`.
fn layout_snapshot(layout: &Layout) -> serde_json::Value {
    let last = layout.columns.len() - 1;
    let columns: Vec<serde_json::Value> = layout
        .columns
        .iter()
        .enumerate()
        .map(|(position, name)| {
            serde_json::json!({
                "name": name,
                "wip_limit": null,
                "is_done": position == last,
                "position": position,
            })
        })
        .collect();
    let mut snapshot = simple_task_board_snapshot();
    snapshot["columns"] = serde_json::Value::Array(columns);
    snapshot
}

/// Returns the unarchived lane of `lanes` nearest to the one at index `at`, which it skips, and
/// the earlier of two lanes equally near.
fn nearest_unarchived_lane(lanes: &[SwimlaneRow], at: usize) -> Option<&SwimlaneRow> {
    lanes
        .iter()
        .enumerate()
        .filter(|(index, other)| *index != at && !other.archived)
        .min_by_key(|(index, _)| index.abs_diff(at))
        .map(|(_, other)| other)
}

/// Config-bag update that names `lane_id` as a board's main swimlane.
fn main_swimlane_entry(lane_id: &str) -> serde_json::Map<String, serde_json::Value> {
    let mut entry = serde_json::Map::new();
    entry.insert(
        MAIN_SWIMLANE_KEY.to_string(),
        serde_json::Value::String(lane_id.to_string()),
    );
    entry
}

/// Column fields one update may change; `None` leaves a field alone.
#[derive(Debug, Default)]
pub struct ColumnPatch<'a> {
    pub name: Option<&'a str>,
    /// Starts or stops one account's watch of the column.
    pub watch: Option<ColumnWatch<'a>>,
    /// `Some(None)` clears the WIP limit.
    pub wip_limit: Option<Option<i64>>,
    pub is_done: Option<bool>,
    /// Whether a card in the column counts as met for the cards it blocks.
    pub clears_blockers: Option<bool>,
    /// `Some(None)` clears the stage.
    pub stage: Option<Option<ColumnStage>>,
    /// Whether the column is its board's Blocked column, where `false` clears the board's Blocked
    /// column only when it is this one.
    pub is_blocked: Option<bool>,
    pub description: Option<&'a str>,
    pub collapsed: Option<bool>,
    pub config_json: Option<&'a str>,
}

/// A change to whether one account watches a column.
#[derive(Copy, Clone, Debug)]
pub struct ColumnWatch<'a> {
    /// The id of the account.
    pub account: &'a str,
    /// Whether the account watches the column afterwards.
    pub watched: bool,
}

/// Swimlane fields one update may change. `None` leaves a field alone.
#[derive(Debug, Default)]
pub struct SwimlanePatch<'a> {
    /// Renames the lane.
    pub name: Option<&'a str>,
    pub description: Option<&'a str>,
    /// Replaces every limit of the lane.
    pub limits: Option<&'a [LaneLimit]>,
    /// Folds or unfolds the lane.
    pub collapsed: Option<bool>,
    /// Whether the lane is archived.
    pub archived: Option<bool>,
    /// `Some(None)` returns the lane to its default height.
    pub height: Option<Option<i64>>,
}

/// One built-in board template: (name, description, snapshot).
type BuiltinTemplateSpec = (&'static str, &'static str, serde_json::Value);

/// Parameters for inserting a [`ColorRow`] (keeps `txn_insert_color`
/// under clippy's argument-count lint).
struct NewColor<'a> {
    value: &'a str,
    /// The background of a custom color, which has no fixed palette entry.
    hex: Option<&'a str>,
    label: &'a str,
    description: &'a str,
    enabled: bool,
    is_default: bool,
    sort_order: i64,
}

impl Db {
    /// The name of the shipped built-in board template used for the starter
    /// "General" board.
    pub const BUILTIN_TEMPLATE_NAME: &'static str = "Pomodoro board";
    /// Bytes of the database file redb may cache in memory.
    const CACHE_BYTES: usize = 64 * 1024 * 1024;
    /// Seconds an expired or spent request is kept, so late polls still
    /// get a definite answer, before cleanup deletes it.
    const DEVICE_AUTH_RETENTION_SECONDS: i64 = 86_400;
    /// Seconds a device-pairing code stays valid.
    pub const DEVICE_CODE_TTL_SECONDS: i64 = 600;
    /// Minimum seconds between token polls for one device code.
    pub const DEVICE_POLL_INTERVAL_SECONDS: i64 = 5;
    /// The name of the shipped built-in "Kanban basics" board template.
    pub const KANBAN_BASICS_TEMPLATE_NAME: &'static str = "Kanban basics";
    /// Maximum stored attachment size: 50 MiB.
    pub const MAX_ATTACHMENT_BYTES: u64 = 50 * 1024 * 1024;
    /// Maximum allowed color label length (KanbanFlow renames cap at 50).
    pub const MAX_COLOR_LABEL_LEN: usize = 50;
    /// Maximum history events kept per task; older ones are dropped from
    /// the front so the trail stays bounded (KanbanFlow parity: History).
    pub const MAX_HISTORY_EVENTS: usize = 500;
    /// Maximum attachment size sent as base64 in a JSON body: 5 MiB.
    pub const MAX_JSON_ATTACHMENT_BYTES: u64 = 5 * 1024 * 1024;
    /// Maximum serialized size of a task's metadata object: 64 KiB.
    pub const MAX_METADATA_BYTES: usize = 64 * 1024;
    /// Most device-pairing requests that may be pending at once, across every client network.
    pub const MAX_PENDING_DEVICE_AUTHS: usize = 1000;
    /// Most device-pairing requests one client network may have pending at once.
    pub const MAX_PENDING_DEVICE_AUTHS_PER_NETWORK: usize = 5;

    /// Opens (creating when needed) the database file at `path`, checks its
    /// [`SCHEMA_VERSION`] stamp, creates tables on first run, then seeds the
    /// starter board. Fails with [`SchemaTooNew`] on a file from a newer
    /// binary. The owner is NOT created here: the /setup page
    /// handles first-run account creation.
    pub fn connect(path: &str) -> DbResult<Self> {
        Self::open(path).map_err(|err| name_database(path, err))
    }

    /// Opens the existing database file at `path` writable as a start does, so redb repairs a file
    /// that was not closed cleanly, runs the schema upgrade on it and closes it, and returns the
    /// line `pomb upgrade-check` prints. It is for a scratch copy and changes the file.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaTooNew`] for a file from a newer binary, which stays byte-identical when it
    /// was closed cleanly, and an error naming `path` for a missing file, a file that a running
    /// pomb holds open, or one that cannot be repaired or upgraded.
    pub fn upgrade_check(path: &str) -> DbResult<String> {
        let checked = || -> DbResult<SchemaChange> {
            if !Path::new(path).is_file() {
                return Err("does not exist".into());
            }
            let (store, repaired) = Self::open_store(path)?;
            ensure_schema_version(&store, path, repaired)
        };
        checked()
            .map(|change| change.check_line(path))
            .map_err(|err| name_database(path, err))
    }

    /// Opens the file at `path`, creating it when missing, and tells whether redb repaired it.
    fn open_store(path: &str) -> DbResult<(Store, bool)> {
        let repaired = preflight_schema_version(path)?;
        match Database::builder()
            .set_cache_size(Self::CACHE_BYTES)
            .create(path)
        {
            Ok(db) => Ok((Store::new(db), repaired)),
            Err(redb::DatabaseError::DatabaseAlreadyOpen) => {
                Err("is held open by a running pomb".into())
            }
            Err(err) if repaired => Err(format!(
                "was not closed cleanly and needs redb's crash repair, which failed: {err}"
            )
            .into()),
            Err(err) => Err(err.into()),
        }
    }

    fn open(path: &str) -> DbResult<Self> {
        // redb won't create missing parent directories itself
        if let Some(parent) = Path::new(&path).parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).context("Failed to create the database directory")?;
        }

        let (mut db, repaired) = Self::open_store(path)?;
        if repaired {
            println!("pomb: Database {path} was not closed cleanly. Redb repaired it.");
        }
        println!(
            "{}",
            ensure_schema_version(&db, path, repaired)?.log_line(path)
        );
        let txn = db.begin_write()?;
        {
            txn.open_table(USERS)?;
            txn.open_table(USERNAMES)?;
            txn.open_table(SESSIONS)?;
            txn.open_table(API_TOKENS)?;
            txn.open_table(BOARDS)?;
            txn.open_table(COLUMNS)?;
            txn.open_table(SWIMLANES)?;
            txn.open_table(TASKS)?;
            txn.open_table(TIME_ENTRIES)?;
            txn.open_table(SETTINGS)?;
            txn.open_table(ACTIVE_TIMER)?;
            txn.open_multimap_table(COLUMNS_BY_BOARD)?;
            txn.open_multimap_table(SWIMLANES_BY_BOARD)?;
            txn.open_multimap_table(TASKS_BY_COLUMN)?;
            txn.open_multimap_table(ENTRIES_BY_TASK)?;
            txn.open_table(TASK_COLORS)?;
            txn.open_table(TEMPLATES)?;
            txn.open_table(TEMPLATE_SNAPSHOTS)?;
            txn.open_multimap_table(TEMPLATES_BY_OWNER)?;
            txn.open_multimap_table(COLORS_BY_BOARD)?;
            txn.open_multimap_table(LINKS_BY_TARGET)?;
            txn.open_table(BIN)?;
            txn.open_multimap_table(BIN_BY_BOARD)?;
            txn.open_table(FIELD_DEFS)?;
            txn.open_table(DEVICE_AUTHS)?;
            txn.open_table(PASSKEYS)?;
            txn.open_multimap_table(FIELDS_BY_BOARD)?;
            txn.open_table(WEBHOOKS)?;
            txn.open_multimap_table(WEBHOOKS_BY_BOARD)?;
            txn.open_table(INBOUND_ADDRESSES)?;
            txn.open_table(INBOUND_BY_HASH)?;
            txn.open_multimap_table(INBOUND_BY_BOARD)?;
            txn.open_table(AGENT_ROLES)?;
            txn.open_multimap_table(AGENT_ROLES_BY_ACCOUNT)?;
            txn.open_table(DASHBOARDS)?;
            txn.open_multimap_table(DASHBOARDS_BY_ACCOUNT)?;
            txn.open_table(AGENT_ROLE_GRANTS)?;
            txn.open_multimap_table(GRANTS_BY_BOARD)?;
            txn.open_multimap_table(GRANTS_BY_ROLE)?;
            txn.open_table(WEBHOOK_OUTBOX)?;
            txn.open_multimap_table(WEBHOOK_OUTBOX_BY_HOOK)?;
            txn.open_multimap_table(WEBHOOK_OUTBOX_BY_DUE)?;
            txn.open_multimap_table(BOARDS_BY_OWNER)?;
            txn.open_table(ACCOUNT_SETTINGS)?;
            txn.open_table(AVATARS)?;
            txn.open_table(RECOVERY_CODES)?;
            txn.open_table(INVITES)?;
            txn.open_table(ACTIVITY)?;
            txn.open_table(SUSPENDED_TOKENS)?;
            txn.open_table(BOARD_ACTIVITY)?;
            txn.open_table(ACCOUNT_USAGE)?;
            txn.open_table(BOARD_USAGE)?;
            txn.open_multimap_table(ENTRIES_BY_ACCOUNT)?;
            txn.open_multimap_table(ENTRIES_BY_DAY)?;
            txn.open_multimap_table(PASSKEYS_BY_USER)?;
            txn.open_table(FEED_TOKENS)?;
            txn.open_table(PASSKEYS_BY_CREDENTIAL)?;
            txn.open_multimap_table(TOKENS_BY_ACCOUNT)?;
            txn.open_multimap_table(TOKENS_BY_ROLE_BOARD)?;
            txn.open_multimap_table(SESSIONS_BY_USER)?;
            txn.open_multimap_table(DEVICES_BY_ACCOUNT)?;
            txn.open_table(TOKEN_IDS_BY_HASH)?;
            txn.open_multimap_table(TOKEN_IDS_BY_NAME)?;
            txn.open_multimap_table(SALTED_TOKENS_BY_LAST4)?;
            txn.open_multimap_table(DEVICES_BY_USER_CODE)?;
            txn.open_multimap_table(DEVICES_BY_EXPIRY)?;
            txn.open_table(BOARD_EVENTS)?;
            txn.open_table(EVENT_WAKEUPS)?;
            txn.open_table(BOARD_MEMBERS)?;
            txn.open_multimap_table(MEMBERS_BY_BOARD)?;
            txn.open_multimap_table(BOARDS_BY_MEMBER)?;
            txn.open_table(NOTIFICATIONS)?;
        }
        txn.commit()?;
        compact(&mut db, path);

        let this = Self {
            db: Arc::new(db),
            path: Arc::from(Path::new(path)),
            files: AttachmentFiles::open(Path::new(path))?,
            session_seq: Arc::new(AtomicU64::new(session_seed())),
            sessions: Arc::new(Mutex::new(HashMap::new())),
            timer_gates: Arc::new(Mutex::new(HashMap::new())),
            activity: Arc::new(Mutex::new(Activity::default())),
            board_activity: Arc::new(Mutex::new(Activity::default())),
        };

        // Backfill before seed() so existing boards keep their current rendering (legend ON) while
        // a fresh install's starter board defaults to OFF (KanbanFlow parity).
        this.migrate_legend_default()?;
        this.restore_pomodori_labels()?;
        this.backfill_board_colors()?;
        this.assign_main_swimlanes()?;
        this.normalize_grouping_dates()?;
        this.clear_orphan_repeats()?;
        this.seed()?;
        this.move_legacy_attachments()?;
        this.check_attachment_files()?;
        Ok(this)
    }

    /// One-time backfill for the per-board "Color legend" toggle. Boards that predate the toggle
    /// keep their current rendering by defaulting `legend_visible` to true, and boards created
    /// afterwards read the key as absent and default to false (KanbanFlow shows no legend by
    /// default). Only fills the key where absent, so an explicit user choice, including false, is
    /// never overwritten. The `legend_backfill_done` marker makes the pass run exactly once,
    /// because a fresh install's second boot must not backfill the starter board that `seed()`
    /// created. Like `ensure_board_colors`, this is a lazy backfill and not a schema migration.
    fn migrate_legend_default(&self) -> DbResult<()> {
        let done: bool = read_one(&self.db, SETTINGS, "legend_backfill_done")?.unwrap_or(false);
        if done {
            return Ok(());
        }
        let ids: Vec<String> = {
            let txn = self.db.begin_read()?;
            let tbl = txn.open_table(BOARDS)?;
            let mut ids = Vec::new();
            for item in tbl.iter()? {
                let (key, _) = item?;
                ids.push(key.value().to_string());
            }
            ids
        };
        for id in ids {
            let missing = self
                .board(&id)?
                .map(|board| {
                    serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(
                        &board.config_json,
                    )
                    .map(|cfg| !cfg.contains_key("legend_visible"))
                    .unwrap_or(true)
                })
                .unwrap_or(false);
            if missing {
                let mut updates = serde_json::Map::new();
                updates.insert("legend_visible".to_string(), serde_json::Value::Bool(true));
                self.merge_board_config(&id, updates)?;
            }
        }
        let txn = self.db.begin_write()?;
        write_one(&txn, SETTINGS, "legend_backfill_done", &true)?;
        txn.commit()?;
        Ok(())
    }

    /// Rewrites grouping dates stored before the strict YYYY-MM-DD rule into that form, clearing
    /// ones that are not dates, and print each change so the admin sees what moved between Done
    /// groups.
    fn normalize_grouping_dates(&self) -> DbResult<()> {
        let txn = self.db.begin_write()?;
        let changed: Vec<TaskRow> = {
            let tbl = txn.open_table(TASKS)?;
            let mut changed = Vec::new();
            for item in tbl.iter()? {
                let (_, value) = item?;
                let mut task: TaskRow = serde_json::from_slice(value.value())?;
                let Some(raw) = task.grouping_date.clone() else {
                    continue;
                };
                let normalized = normalize_grouping_date(&raw);
                if normalized.as_deref() == Some(raw.as_str()) {
                    continue;
                }
                match &normalized {
                    Some(date) => println!(
                        "pomb: task {}: grouping date \"{raw}\" rewritten as \"{date}\"",
                        task.id
                    ),
                    None => println!(
                        "pomb: task {}: grouping date \"{raw}\" is not a date. Cleared it.",
                        task.id
                    ),
                }
                task.grouping_date = normalized;
                changed.push(task);
            }
            changed
        };
        if changed.is_empty() {
            return Ok(());
        }
        {
            let mut tasks = txn.open_table(TASKS)?;
            for task in &changed {
                txn_store_task(&txn, &mut tasks, task, OverQuota::Allow, Actor::SYSTEM)?;
            }
        }
        txn.commit()?;
        Ok(())
    }

    /// Clears the repeat on tasks without a due date, which older binaries left behind, and prints
    /// each change. Running it again changes nothing, and the rows keep their `updated_at`.
    fn clear_orphan_repeats(&self) -> DbResult<()> {
        let txn = self.db.begin_write()?;
        let changed: Vec<TaskRow> = {
            let tbl = txn.open_table(TASKS)?;
            let mut changed = Vec::new();
            for item in tbl.iter()? {
                let (_, value) = item?;
                let mut task: TaskRow = serde_json::from_slice(value.value())?;
                if task.due_at.is_none() && task.due_repeat.is_some() {
                    println!(
                        "pomb: task {}: cleared a repeat that has no due date",
                        task.id
                    );
                    task.due_repeat = None;
                    changed.push(task);
                }
            }
            changed
        };
        if changed.is_empty() {
            return Ok(());
        }
        {
            let mut tasks = txn.open_table(TASKS)?;
            for task in &changed {
                txn_store_task(&txn, &mut tasks, task, OverQuota::Allow, Actor::SYSTEM)?;
            }
        }
        txn.commit()?;
        Ok(())
    }

    /// Gives every board without colors the standard palette, so boards from
    /// database files that predate colors need no backfill on a read.
    fn backfill_board_colors(&self) -> DbResult<()> {
        for board in self.list_boards()? {
            self.ensure_board_colors(&board.id)?;
        }
        Ok(())
    }

    /// One-time backfill restoring KanbanFlow's "Pomodori" in stored pomodoro-count color labels.
    /// An earlier release renamed "2 Pomodori" to "2 Pomodoros" (and 3, >3), and live KanbanFlow
    /// spells them "Pomodori". Only those exact strings are rewritten, so a user-customized label
    /// is never touched. The `pomodori_restore_done` marker makes the pass run exactly once. Like
    /// `migrate_legend_default`, this is a lazy backfill and not a schema migration.
    fn restore_pomodori_labels(&self) -> DbResult<()> {
        let done: bool = read_one(&self.db, SETTINGS, "pomodori_restore_done")?.unwrap_or(false);
        if done {
            return Ok(());
        }
        const RENAMES: [(&str, &str); 3] = [
            ("2 Pomodoros", "2 Pomodori"),
            ("3 Pomodoros", "3 Pomodori"),
            (">3 Pomodoros", ">3 Pomodori"),
        ];
        let txn = self.db.begin_write()?;
        let updates: Vec<(String, ColorRow)> = {
            let tbl = txn.open_table(TASK_COLORS)?;
            let mut updates = Vec::new();
            for item in tbl.iter()? {
                let (key, guard) = item?;
                let mut row: ColorRow = serde_json::from_slice(guard.value())?;
                if let Some(&(_, new_label)) = RENAMES.iter().find(|(old, _)| row.label == *old) {
                    row.label = new_label.to_string();
                    updates.push((key.value().to_string(), row));
                }
            }
            updates
        };
        for (id, row) in &updates {
            txn_store_owned(&txn, TASK_COLORS, id.as_str(), row, OverQuota::Allow)?;
        }
        write_one(&txn, SETTINGS, "pomodori_restore_done", &true)?;
        txn.commit()?;
        Ok(())
    }

    /// First-run seeding: the built-in board templates (inserted exactly
    /// once each), then the starter "General" board built by applying the
    /// "Pomodoro board" template — only when no boards exist, so restarting
    /// never duplicates anything. The board goes to the instance's owner, or
    /// stays ownerless for the first account to claim.
    fn seed(&self) -> DbResult<()> {
        let template_id = self.ensure_builtin_templates(Self::BUILTIN_TEMPLATE_NAME)?;
        if self.table_len(BOARDS)? == 0 {
            let owner = self
                .owner()?
                .map_or_else(AccountId::ownerless, |owner| owner.account_id());
            self.apply_template(&owner, &template_id, STARTER_BOARD_NAME)?;
        }
        Ok(())
    }

    /// Inserts every built-in board template that has no built-in row with
    /// its name yet, and rewrites a stored built-in whose snapshot differs
    /// from the shipped one, refreshing its description too; returns the id of the requested template
    /// (idempotent).
    fn ensure_builtin_templates(&self, want: &str) -> DbResult<String> {
        let builtins: Vec<BuiltinTemplateSpec> = vec![
            (
                Self::BUILTIN_TEMPLATE_NAME,
                "Pomodoro board: task colors for 1/2/3/>3 pomodori plus a ready-to-use column layout.",
                pomodoro_template_snapshot(),
            ),
            (
                Self::KANBAN_BASICS_TEMPLATE_NAME,
                "Kanban basics: the standard color palette with the classic To-do / In progress / Done column layout.",
                kanban_basics_template_snapshot(),
            ),
        ]
        .into_iter()
        .chain(LAYOUTS.iter().map(|layout| {
            (
                layout.name,
                layout.description,
                layout_snapshot(layout),
            )
        }))
        .collect();
        let mut wanted_id = None;
        for (name, description, snapshot) in &builtins {
            let snapshot = serde_json::to_vec(snapshot)?;
            let (existing, current) = {
                let txn = self.read()?;
                let existing = txn_templates_of(&txn, BUILT_IN_TEMPLATES)?
                    .into_iter()
                    .find(|template| template.name == *name);
                let current = match &existing {
                    Some(row) => txn
                        .open_table(TEMPLATE_SNAPSHOTS)?
                        .get(row.id.as_str())?
                        .is_some_and(|stored| stored.value() == snapshot.as_slice()),
                    None => false,
                };
                (existing, current)
            };
            let mut row = existing.unwrap_or_else(|| BoardTemplateRow {
                id: Uuid::new_v4().to_string(),
                name: name.to_string(),
                description: description.to_string(),
                built_in: true,
                owner_id: None,
                snapshot_bytes: 0,
            });
            if !current {
                row.description = description.to_string();
                let txn = self.db.begin_write()?;
                txn_store_template(&txn, &mut row, &snapshot)?;
                txn.commit()?;
            }
            let id = row.id;
            if *name == want {
                wanted_id = Some(id);
            }
        }
        wanted_id.ok_or_else(|| format!("unknown built-in template: {want}").into())
    }

    /// Opens a read transaction.
    fn read(&self) -> DbResult<ReadTransaction> {
        Ok(self.db.begin_read()?)
    }

    fn table_len(&self, table: TableDefinition<'_, &str, &[u8]>) -> DbResult<u64> {
        let txn = self.db.begin_read()?;
        Ok(txn.open_table(table)?.len()?)
    }

    // ---- Users & sessions ----

    /// Creates an account named `username` and returns its id. The instance's first account is
    /// its admin and claims every ownerless row, and any later one is a member.
    pub fn create_user(&self, username: &str) -> DbResult<AccountId> {
        let txn = self.db.begin_write()?;
        let role = if txn.open_table(USERS)?.is_empty()? {
            AccountRole::Admin
        } else {
            AccountRole::Member
        };
        let row = new_user(username, role);
        txn_insert_user(&txn, &row)?;
        txn.commit()?;
        Ok(row.account_id())
    }

    /// Returns the account with `id`.
    pub fn user(&self, id: &str) -> DbResult<Option<UserRow>> {
        read_one(&self.db, USERS, id)
    }

    /// Returns the instance's owner, its admin, if it exists yet.
    pub fn owner(&self) -> DbResult<Option<UserRow>> {
        let txn = self.db.begin_read()?;
        owner_in(&txn.open_table(USERS)?)
    }

    /// Returns the instance's owner, creating it as the admin `username` when there is none.
    pub fn ensure_owner(&self, username: &str) -> DbResult<UserRow> {
        if let Some(owner) = self.owner()? {
            return Ok(owner);
        }
        let txn = self.db.begin_write()?;
        let existing = owner_in(&txn.open_table(USERS)?)?;
        let owner = match existing {
            Some(owner) => owner,
            None => {
                let row = new_user(username, AccountRole::Admin);
                txn_insert_user(&txn, &row)?;
                row
            }
        };
        txn.commit()?;
        Ok(owner)
    }

    /// Returns `user`'s passkeys, oldest first.
    pub fn passkeys_of(&self, user: &AccountId) -> DbResult<Vec<PasskeyRow>> {
        passkeys_of_in(&self.read()?, user.as_str())
    }

    /// Stores the instance's first passkey for `user`, creating that user when no user exists,
    /// and its `recovery` code when one is given.
    ///
    /// Refuses when any passkey exists, or when a different user owns the instance, so the
    /// first-run claim succeeds once.
    pub fn claim_first_passkey(
        &self,
        user: &UserRow,
        passkey: &PasskeyRow,
        recovery: Option<&RecoveryCodeRow>,
    ) -> DbResult<FirstPasskeyOutcome> {
        let txn = self.db.begin_write()?;
        if txn.open_table(PASSKEYS)?.len()? > 0 {
            return Ok(FirstPasskeyOutcome::Taken);
        }
        let owner = owner_in(&txn.open_table(USERS)?)?;
        match owner {
            Some(owner) if owner.id != user.id => return Ok(FirstPasskeyOutcome::Taken),
            Some(_) => {}
            None => txn_insert_user(&txn, user)?,
        }
        txn_store_passkey(&txn, passkey)?;
        if let Some(recovery) = recovery {
            write_one(&txn, RECOVERY_CODES, &user.id, recovery)?;
        }
        txn.commit()?;
        Ok(FirstPasskeyOutcome::Claimed)
    }

    /// Stores another passkey, unless its credential is registered already. Refuses, with
    /// [`QuotaExceeded`], a passkey past [`MAX_PASSKEYS_PER_ACCOUNT`].
    pub fn add_passkey(&self, passkey: &PasskeyRow) -> DbResult<PasskeyAddOutcome> {
        let txn = self.db.begin_write()?;
        if txn_credential_registered(&txn, passkey)? {
            return Ok(PasskeyAddOutcome::Duplicate);
        }
        txn_store_passkey(&txn, passkey)?;
        txn.commit()?;
        Ok(PasskeyAddOutcome::Added)
    }

    /// Records a sign-in with passkey `id`, storing its updated `credential`.
    pub fn record_passkey_use(&self, id: &str, credential: &Passkey, now: i64) -> DbResult<bool> {
        let credential = serde_json::to_value(credential)?;
        mutate(&self.db, PASSKEYS, id, |row: &mut PasskeyRow| {
            row.credential = credential;
            row.last_used_at = Some(now);
        })
    }

    /// Removes `user`'s passkey `id`, refusing to remove that user's last one, and ends every
    /// session of the user except `keep` in the same transaction.
    pub fn delete_passkey(
        &self,
        user: &AccountId,
        id: &str,
        keep: Option<&str>,
    ) -> DbResult<PasskeyDeleteOutcome> {
        let txn = self.db.begin_write()?;
        let held = txn_mmap_get(&txn, PASSKEYS_BY_USER, user.as_str())?;
        if !held.iter().any(|held| held == id) {
            return Ok(PasskeyDeleteOutcome::NotFound);
        }
        if held.len() <= 1 {
            return Ok(PasskeyDeleteOutcome::RefusedLast);
        }
        txn_remove_passkey(&txn, id)?;
        mmap_remove(&txn, PASSKEYS_BY_USER, user.as_str(), id)?;
        let keep = keep.map(hash_session_token);
        txn_end_sessions_of(&txn, user.as_str(), keep.as_deref())?;
        txn.commit()?;
        Ok(PasskeyDeleteOutcome::Deleted)
    }

    /// Ends every session of `user` except `keep`, and returns how many it ended.
    pub fn end_other_sessions(&self, user: &AccountId, keep: Option<&str>) -> DbResult<u64> {
        let keep = keep.map(hash_session_token);
        let txn = self.db.begin_write()?;
        let ended = txn_end_sessions_of(&txn, user.as_str(), keep.as_deref())?;
        txn.commit()?;
        Ok(ended)
    }

    /// Lists the sessions of `user`, newest first, marking the one of the cookie `current`.
    pub fn list_sessions(
        &self,
        user: &AccountId,
        current: Option<SessionToken<'_>>,
    ) -> DbResult<Vec<SessionListing>> {
        let current = current.map(SessionToken::key);
        let mut listing = Vec::new();
        for key in mmap_get(&self.db, SESSIONS_BY_USER, user.as_str())? {
            if let Some(row) = read_one::<SessionRow>(&self.db, SESSIONS, &key)? {
                listing.push(SessionListing {
                    id: session_public_id(&key).to_string(),
                    device: row.device,
                    created_at: row.created_at,
                    current: current.as_deref() == Some(key.as_str()),
                });
            }
        }
        listing.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        Ok(listing)
    }

    /// Ends the session of `user` that the listing names `id`, unless it is the one of the cookie
    /// `current`.
    pub fn end_session(
        &self,
        user: &AccountId,
        id: &str,
        current: Option<SessionToken<'_>>,
    ) -> DbResult<SessionEndOutcome> {
        let current = current.map(SessionToken::key);
        let txn = self.db.begin_write()?;
        let found = txn_mmap_get(&txn, SESSIONS_BY_USER, user.as_str())?
            .into_iter()
            .find(|key| session_public_id(key) == id);
        let outcome = match found {
            None => SessionEndOutcome::NotFound,
            Some(key) if current.as_deref() == Some(key.as_str()) => SessionEndOutcome::Current,
            Some(key) => {
                txn.open_table(SESSIONS)?.remove(key.as_str())?;
                mmap_remove(&txn, SESSIONS_BY_USER, user.as_str(), &key)?;
                SessionEndOutcome::Ended
            }
        };
        txn.commit()?;
        Ok(outcome)
    }

    /// Ends every session older than [`SESSION_MAX_AGE_SECONDS`] at `now`, and returns how many
    /// it ended.
    pub fn prune_sessions(&self, now: i64) -> DbResult<u64> {
        let txn = self.db.begin_write()?;
        let ended = txn_sweep_sessions(&txn, now)?;
        txn.commit()?;
        Ok(ended)
    }

    /// Opens a session for `user` that has just proved a passkey, and returns its token. The
    /// session is stored under the hash of the token.
    ///
    /// Refuses, with [`SessionRefused`], an account that is absent or suspended when the write
    /// begins.
    pub fn create_session(&self, user: &AccountId, device: &str) -> DbResult<String> {
        let token = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        let row = SessionRow {
            user_id: user.as_str().to_string(),
            created_at: now.clone(),
            verified_at: Some(now),
            device: device.chars().take(MAX_SESSION_DEVICE_CHARS).collect(),
        };
        let txn = self.db.begin_write()?;
        let refused = txn_read_one::<UserRow>(&txn, USERS, user.as_str())?
            .is_none_or(|account| account.status == AccountStatus::Suspended);
        if refused {
            return Err(Box::new(SessionRefused));
        }
        let key = hash_session_token(&token);
        write_one(&txn, SESSIONS, &key, &row)?;
        mmap_insert(&txn, SESSIONS_BY_USER, user.as_str(), &key)?;
        txn.commit()?;
        Ok(token)
    }

    /// Returns whether session `token` proved a passkey less than [`REAUTH_WINDOW_SECS`] before
    /// `now`.
    pub fn session_is_fresh(&self, token: &str, now: i64) -> DbResult<bool> {
        let Some(session) = read_one::<SessionRow>(&self.db, SESSIONS, &hash_session_token(token))?
        else {
            return Ok(false);
        };
        Ok(session
            .verified_at
            .and_then(|verified| DateTime::parse_from_rfc3339(&verified).ok())
            .is_some_and(|verified| now - verified.timestamp() < REAUTH_WINDOW_SECS))
    }

    /// Records that session `token` just proved a passkey, and returns whether the session
    /// exists.
    pub fn verify_session(&self, token: &str) -> DbResult<bool> {
        let verified = Utc::now().to_rfc3339();
        mutate(
            &self.db,
            SESSIONS,
            &hash_session_token(token),
            |row: &mut SessionRow| {
                row.verified_at = Some(verified);
            },
        )
    }

    /// Returns the account a session token signs in. A session older than
    /// [`SESSION_MAX_AGE_SECONDS`] signs in nobody and is deleted.
    pub fn user_for_token(&self, token: &str) -> DbResult<Option<UserRow>> {
        let user = {
            let txn = self.db.begin_read()?;
            let Some(session) = read_in::<SessionRow>(&txn, SESSIONS, &hash_session_token(token))?
            else {
                return Ok(None);
            };
            if !session_expired(&session, Utc::now().timestamp()) {
                return read_in(&txn, USERS, &session.user_id);
            }
            None
        };
        self.delete_session(token)?;
        Ok(user)
    }

    // ---- API tokens (agent access) ----

    pub fn create_api_token(&self, record: &ApiTokenRecord) -> DbResult<()> {
        let txn = self.db.begin_write()?;
        txn_create_token(&txn, record)?;
        txn.commit()?;
        Ok(())
    }

    /// Stores `record` as a child of the token it names in `parent_id`, living `hours` from `now`
    /// and never past that token, and returns the stored record. Returns the refusal, storing
    /// nothing, when that token no longer exists on the same account, is itself issued and the
    /// child would hold `tokens.issue`, allows its children fewer than `hours`, or another token of
    /// the account has the same name. It deletes an expired issued token that holds the name, so
    /// an expired token holds no name. A revoke cannot leave an orphan.
    pub fn create_child_api_token(
        &self,
        mut record: ApiTokenRecord,
        hours: Hours,
        now: i64,
    ) -> DbResult<Result<ApiTokenRecord, ChildTokenRefusal>> {
        let txn = self.db.begin_write()?;
        if let Err(refusal) = txn_check_child_token(&txn, &mut record, hours, now)? {
            return Ok(Err(refusal));
        }
        txn_create_token(&txn, &record)?;
        txn.commit()?;
        Ok(Ok(record))
    }

    /// Deletes every issued token that expired by `now`, on every account, and returns how many
    /// live ones it deleted.
    pub fn prune_expired_issued_tokens(&self, now: i64) -> DbResult<u64> {
        let txn = self.db.begin_write()?;
        let mut accounts: BTreeMap<String, Vec<ApiTokenRecord>> = BTreeMap::new();
        let mut expired = BTreeSet::new();
        for table in [API_TOKENS, SUSPENDED_TOKENS] {
            for item in txn.open_table(table)?.iter()? {
                let (_, raw) = item?;
                let token: ApiTokenRecord = serde_json::from_slice(raw.value())?;
                if token.parent_id.is_some() && token.is_expired(now) {
                    expired.insert(token.account_id.clone());
                }
                accounts
                    .entry(token.account_id.clone())
                    .or_default()
                    .push(token);
            }
        }
        let mut removed = 0;
        for (account, mut tokens) in accounts {
            if expired.contains(&account) {
                removed += txn_remove_expired_issued_tokens(&txn, &account, &mut tokens, now)?;
            }
        }
        txn.commit()?;
        Ok(removed)
    }

    /// Returns the live API tokens of `account`, oldest first, reading only that account's.
    pub fn list_account_api_tokens(&self, account: &AccountId) -> DbResult<Vec<ApiTokenRecord>> {
        let txn = self.db.begin_read()?;
        let tbl = txn.open_table(API_TOKENS)?;
        let mut out = Vec::new();
        for id in index_in(&txn, TOKENS_BY_ACCOUNT, account.as_str())? {
            out.extend(row_in::<ApiTokenRecord, _>(&tbl, &id)?);
        }
        out.sort_by_key(|t| t.created_at);
        Ok(out)
    }

    /// Finds the live token `raw` is through the index of token SHA-256s. A token still under a
    /// salted hash is found among those that end in the same four characters, and keyed by its
    /// SHA-256 from then on.
    pub fn find_api_token(&self, raw: &str) -> DbResult<Option<ApiTokenRecord>> {
        self.find_token_in(API_TOKENS, raw)
    }

    /// Finds the token `raw` is in `table`, which holds live or suspended tokens.
    fn find_token_in(&self, table: Rows, raw: &str) -> DbResult<Option<ApiTokenRecord>> {
        let digest = api_token_digest(raw);
        let found = {
            let txn = self.db.begin_read()?;
            let rows = txn.open_table(table)?;
            let keyed = txn
                .open_table(TOKEN_IDS_BY_HASH)?
                .get(digest.as_str())?
                .map(|id| id.value().to_owned());
            if let Some(id) = keyed {
                let record = row_in::<ApiTokenRecord, _>(&rows, &id)?;
                return Ok(record.filter(|record| verify_api_token(record, raw)));
            }
            let mut found = None;
            for id in index_in(&txn, SALTED_TOKENS_BY_LAST4, &api_token_last4(raw))? {
                let record = row_in::<ApiTokenRecord, _>(&rows, &id)?;
                if let Some(record) = record.filter(|record| verify_api_token(record, raw)) {
                    found = Some(record);
                    break;
                }
            }
            found
        };
        let Some(record) = found else {
            return Ok(None);
        };
        Ok(self.key_salted_token(table, record, &digest))
    }

    /// Moves a token found under its salted hash to its SHA-256 key, returning the record as
    /// stored, or `None` when the token was deleted in the meantime. A failed write leaves the
    /// token under its salted hash.
    fn key_salted_token(
        &self,
        table: Rows,
        record: ApiTokenRecord,
        digest: &str,
    ) -> Option<ApiTokenRecord> {
        let keyed = ApiTokenRecord {
            token_hash: digest.to_owned(),
            salt: String::new(),
            ..record.clone()
        };
        let moved = (|| -> DbResult<bool> {
            let txn = self.db.begin_write()?;
            let current = row_in::<ApiTokenRecord, _>(&txn.open_table(table)?, &record.id)?;
            let Some(current) = current else {
                return Ok(false);
            };
            if !current.salt.is_empty() {
                txn_unindex_token_key(&txn, &record)?;
                write_one(&txn, table, &record.id, &keyed)?;
                txn_index_token_key(&txn, &keyed)?;
            }
            txn.commit()?;
            Ok(true)
        })();
        match moved {
            Ok(true) => Some(keyed),
            Ok(false) => None,
            Err(_) => Some(record),
        }
    }

    /// Deletes `account`'s token `id`. Returns false when that account holds no such token.
    pub fn delete_api_token(&self, account: &AccountId, id: &str) -> DbResult<bool> {
        let txn = self.db.begin_write()?;
        let held = txn_mmap_get(&txn, TOKENS_BY_ACCOUNT, account.as_str())?
            .iter()
            .any(|token| token == id);
        let removed = held && txn_remove_token(&txn, account.as_str(), id)? > 0;
        txn.commit()?;
        Ok(removed)
    }

    /// Deletes the tokens that token `parent` of `account` issued, or only the one named by `only`
    /// when it is one of them, and returns how many live tokens it deleted.
    pub fn delete_child_api_tokens(
        &self,
        account: &AccountId,
        parent: &str,
        only: Option<&str>,
    ) -> DbResult<u64> {
        let txn = self.db.begin_write()?;
        let tokens = txn_account_tokens(&txn, account.as_str())?;
        let wanted: Vec<String> = tokens
            .iter()
            .filter(|token| token.parent_id.as_deref() == Some(parent))
            .map(|token| token.id.clone())
            .filter(|child| only.is_none_or(|id| id == child))
            .collect();
        let removed = txn_remove_subtrees(&txn, account.as_str(), &tokens, &wanted)?;
        txn.commit()?;
        Ok(removed)
    }

    /// Applies `edit` to `account`'s token `id`, keeping its secret, permissions, boards and
    /// expiry. Returns the stored token, or [`None`] when that account holds no such token. A name
    /// another token of the account holds is refused with [`TokenNameTaken`].
    pub fn edit_api_token(
        &self,
        account: &AccountId,
        id: &str,
        edit: TokenEdit,
    ) -> DbResult<Option<ApiTokenRecord>> {
        let txn = self.db.begin_write()?;
        let held = txn_mmap_get(&txn, TOKENS_BY_ACCOUNT, account.as_str())?
            .iter()
            .any(|token| token == id);
        let stored = if held {
            row_in::<ApiTokenRecord, _>(&txn.open_table(API_TOKENS)?, id)?
        } else {
            None
        };
        let Some(mut record) = stored else {
            return Ok(None);
        };
        if let Some(name) = edit.name.filter(|name| *name != record.name) {
            let holders = txn_token_name_holders(&txn, account.as_str(), &name)
                .context("Failed to look up the holders of the token name")?;
            if holders.iter().any(|holder| holder != id) {
                return Err(Box::new(TokenNameTaken));
            }
            txn_unindex_token_name(&txn, &record)
                .context("Failed to drop the old token name from the index")?;
            record.name = name;
            txn_index_token_name(&txn, &record).context("Failed to index the new token name")?;
        }
        write_one(&txn, API_TOKENS, id, &record)?;
        txn.commit()?;
        Ok(Some(record))
    }

    pub fn touch_api_token(
        &self,
        id: &str,
        now: i64,
        network: Option<String>,
        agent: Option<String>,
    ) -> DbResult<()> {
        let _ = mutate(&self.db, API_TOKENS, id, |record: &mut ApiTokenRecord| {
            record.last_used_at = Some(now);
            record.last_used_network = network;
            record.last_used_agent = agent;
        });
        Ok(())
    }

    pub fn delete_session(&self, token: &str) -> DbResult<()> {
        let txn = self.db.begin_write()?;
        let key = hash_session_token(token);
        let removed = txn
            .open_table(SESSIONS)?
            .remove(key.as_str())?
            .map(|guard| serde_json::from_slice::<SessionRow>(guard.value()))
            .transpose()?;
        if let Some(session) = removed {
            mmap_remove(&txn, SESSIONS_BY_USER, &session.user_id, &key)?;
        }
        txn.commit()?;
        Ok(())
    }

    /// Returns the bytes of keys, values and metadata the tables hold plus the bytes of the
    /// attachment files, which deletes reduce even when the file keeps its size. It reads, so it
    /// never waits for a writer.
    ///
    /// The count leaves out the trees that index the tables and redb's own system trees, so it
    /// stays a little under the file's live bytes.
    pub fn stored_bytes(&self) -> DbResult<u64> {
        let txn = self.db.begin_read()?;
        let mut bytes = self.files.bytes()?;
        for handle in txn.list_tables()? {
            let stats = txn.open_untyped_table(handle)?.stats()?;
            bytes += stats.stored_bytes() + stats.metadata_bytes();
        }
        for handle in txn.list_multimap_tables()? {
            let stats = txn.open_untyped_multimap_table(handle)?.stats()?;
            bytes += stats.stored_bytes() + stats.metadata_bytes();
        }
        Ok(bytes)
    }

    // ---- Boards ----

    /// Creates a board for `owner` with the standard color palette, Brown and White off.
    pub fn create_board(&self, owner: &AccountId, name: &str) -> DbResult<String> {
        self.create_board_by(owner, name, "")
    }

    /// Creates a board for `owner` with the standard color palette, Brown and White off, which
    /// joins the set of the API token `joining_token`, or of none when the string is empty.
    pub fn create_board_by(
        &self,
        owner: &AccountId,
        name: &str,
        joining_token: &str,
    ) -> DbResult<String> {
        let txn = self.db.begin_write()?;
        let id = txn_insert_board(&txn, owner, name, joining_token, OverQuota::Refuse)?;
        txn_insert_color_specs(&txn, &id, simple_board_color_specs())?;
        txn.commit()?;
        Ok(id)
    }

    /// Creates a board for `owner` as a person gets one without picking a template, shaped by
    /// [`simple_task_board_snapshot`], which joins the set of the API token `joining_token`, or of
    /// none when the string is empty.
    pub fn create_simple_board_by(
        &self,
        owner: &AccountId,
        name: &str,
        joining_token: &str,
        actor: Actor<'_>,
    ) -> DbResult<String> {
        let txn = self.db.begin_write()?;
        let id = Self::build_from_template(
            &txn,
            owner,
            &simple_task_board_snapshot(),
            name,
            joining_token,
            OverQuota::Refuse,
            actor,
        )?;
        txn.commit()?;
        Ok(id)
    }

    pub fn board(&self, id: &str) -> DbResult<Option<BoardRow>> {
        read_one(&self.db, BOARDS, id)
    }

    /// Finds the board one of whose calendar feeds has the bearer token `raw`. The tokens live in
    /// the board's opaque config bag, which is never serialized to clients.
    pub fn board_by_feed_token(&self, raw: &str) -> DbResult<Option<BoardRow>> {
        let txn = self.read()?;
        let Some(id) = txn
            .open_table(FEED_TOKENS)?
            .get(feed_token_key(raw).as_str())?
            .map(|guard| guard.value().to_string())
        else {
            return Ok(None);
        };
        let board = read_in::<BoardRow>(&txn, BOARDS, &id)?;
        Ok(board.filter(|board| {
            board
                .feeds()
                .iter()
                .any(|feed| constant_time_eq(feed.token.as_bytes(), raw.as_bytes()))
        }))
    }

    pub fn board_exists(&self, id: &str) -> DbResult<bool> {
        Ok(self.board(id)?.is_some())
    }

    /// Trims a board name and checks it is 1-100 characters long.
    pub fn validate_board_name(name: &str) -> Result<&str, &'static str> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 100 {
            return Err("Board name must be 1-100 characters.");
        }
        Ok(name)
    }

    /// Renames a board. Errors on a blank or over-long name; returns false
    /// when the board is unknown.
    pub fn rename_board(&self, id: &str, name: &str) -> DbResult<bool> {
        let name = Self::validate_board_name(name)?;
        let txn = self.db.begin_write()?;
        let updated = {
            let current: Option<BoardRow> = txn
                .open_table(BOARDS)?
                .get(id)?
                .map(|guard| serde_json::from_slice(guard.value()))
                .transpose()?;
            match current {
                None => false,
                Some(mut row) => {
                    row.name = name.to_string();
                    txn_store_board(&txn, &row, OverQuota::Refuse)?;
                    true
                }
            }
        };
        txn.commit()?;
        Ok(updated)
    }

    /// Merges key/value pairs into a board's opaque config bag (e.g. `legend_visible`). Returns
    /// false when the board is unknown. Errors with "cannot archive the last active board" when
    /// `archived: true` would leave no unarchived board.
    pub fn set_board_config(
        &self,
        id: &str,
        updates: &serde_json::Map<String, serde_json::Value>,
    ) -> DbResult<bool> {
        let txn = self.db.begin_write()?;
        let updated = {
            let current: Option<BoardRow> = txn
                .open_table(BOARDS)?
                .get(id)?
                .map(|guard| serde_json::from_slice(guard.value()))
                .transpose()?;
            match current {
                None => false,
                Some(mut row) => {
                    let mut cfg: serde_json::Map<String, serde_json::Value> =
                        serde_json::from_str(&row.config_json).unwrap_or_default();
                    let archives = updates.get("archived") == Some(&serde_json::Value::Bool(true))
                        && !row.config_bool("archived");
                    if archives && !other_active_board_exists(&txn, &row.owner_id, id)? {
                        return Err("cannot archive the last active board".into());
                    }
                    for (k, v) in updates {
                        cfg.insert(k.clone(), v.clone());
                    }
                    let config_json = serde_json::to_string(&cfg)?;
                    if config_json.len() > row.config_json.len() {
                        TextCap::CONFIG.check(&config_json)?;
                    }
                    row.config_json = config_json;
                    txn_store_board(&txn, &row, OverQuota::Refuse)?;
                    true
                }
            }
        };
        txn.commit()?;
        Ok(updated)
    }

    /// Merges `updates` into a board's config bag for the server, past any quota, in one
    /// transaction. An unknown board is left alone.
    fn merge_board_config(
        &self,
        id: &str,
        updates: serde_json::Map<String, serde_json::Value>,
    ) -> DbResult<()> {
        let txn = self.db.begin_write()?;
        txn_merge_board_config(&txn, id, updates)?;
        txn.commit()?;
        Ok(())
    }

    /// Adds a calendar feed with `label` and the bearer token `token` to a board, in one
    /// transaction, unless the board already holds [`MAX_BOARD_FEEDS`].
    pub fn add_board_feed(&self, id: &str, label: &str, token: &str) -> DbResult<FeedAdd> {
        TextCap::FEED_LABEL.check(label)?;
        let txn = self.db.begin_write()?;
        let Some(mut row) = txn_read_one::<BoardRow>(&txn, BOARDS, id)? else {
            return Ok(FeedAdd::NoBoard);
        };
        let mut feeds = row.feeds();
        if feeds.len() >= MAX_BOARD_FEEDS {
            return Ok(FeedAdd::Full);
        }
        let feed = BoardFeed {
            id: uuid::Uuid::new_v4().to_string(),
            label: label.to_string(),
            token: token.to_string(),
        };
        feeds.push(feed.clone());
        row.config_json = row.config_with_feeds(&feeds);
        txn_store_board(&txn, &row, OverQuota::Allow)?;
        txn.commit()?;
        Ok(FeedAdd::Added(feed))
    }

    /// Replaces the seats a board offers, which tasks created later copy, in one transaction.
    /// Returns `false` when the board is unknown.
    pub fn set_board_seats(&self, id: &str, seats: Vec<SeatSlot>) -> DbResult<bool> {
        let txn = self.db.begin_write()?;
        let Some(mut row) = txn_read_one::<BoardRow>(&txn, BOARDS, id)? else {
            return Ok(false);
        };
        row.seats = seats;
        txn_store_board(&txn, &row, OverQuota::Allow)?;
        txn.commit()?;
        Ok(true)
    }

    /// Checks a numbering name and prefix and returns both trimmed.
    pub fn validate_numbering(name: &str, prefix: &str) -> Result<(String, String), String> {
        let (name, prefix) = (name.trim(), prefix.trim());
        if name.is_empty() || name.chars().count() > MAX_NUMBERING_NAME_CHARS {
            return Err(format!(
                "the numbering name must be 1 to {MAX_NUMBERING_NAME_CHARS} characters"
            ));
        }
        if prefix.is_empty()
            || prefix.chars().count() > MAX_NUMBERING_PREFIX_CHARS
            || !prefix.chars().all(|c| c.is_ascii_alphanumeric())
        {
            return Err(format!(
                "the numbering prefix must be 1 to {MAX_NUMBERING_PREFIX_CHARS} letters or digits"
            ));
        }
        Ok((name.to_string(), prefix.to_string()))
    }

    /// Gives board `board_id` a task numbering that starts at `start`, or at the number after the
    /// highest one the board's tasks already hold under `prefix`, whichever is later, so a number
    /// is never reused. Returns none when the board is unknown, and an error when it is numbered.
    pub fn activate_numbering(
        &self,
        board_id: &str,
        name: &str,
        prefix: &str,
        start: u64,
    ) -> DbResult<Option<Numbering>> {
        let (name, prefix) = Self::validate_numbering(name, prefix)?;
        let txn = self.db.begin_write()?;
        let Some(mut board) = txn_read_one::<BoardRow>(&txn, BOARDS, board_id)? else {
            return Ok(None);
        };
        if board.numbering().is_some() {
            return Err("the board is numbered already".into());
        }
        let highest = highest_number_in(&txn, board_id, &prefix)?;
        let numbering = Numbering {
            name,
            prefix,
            next: Numbering::resume_at(start, highest)?,
        };
        txn_store_numbering(&txn, &mut board, Some(&numbering))?;
        txn.commit()?;
        Ok(Some(numbering))
    }

    /// Renames the numbering of board `board_id` or changes its prefix, which only new numbers
    /// follow and which never reuse a number the new prefix holds. Returns none when the board has
    /// no numbering.
    pub fn update_numbering(
        &self,
        board_id: &str,
        name: Option<&str>,
        prefix: Option<&str>,
    ) -> DbResult<Option<Numbering>> {
        let txn = self.db.begin_write()?;
        let Some(mut board) = txn_read_one::<BoardRow>(&txn, BOARDS, board_id)? else {
            return Ok(None);
        };
        let Some(mut numbering) = board.numbering() else {
            return Ok(None);
        };
        let (name, prefix) = Self::validate_numbering(
            name.unwrap_or(&numbering.name),
            prefix.unwrap_or(&numbering.prefix),
        )?;
        if prefix != numbering.prefix {
            let highest = highest_number_in(&txn, board_id, &prefix)?;
            numbering.next = Numbering::resume_after_prefix_change(numbering.next, highest)?;
        }
        numbering.name = name;
        numbering.prefix = prefix;
        txn_store_numbering(&txn, &mut board, Some(&numbering))?;
        txn.commit()?;
        Ok(Some(numbering))
    }

    /// Returns the highest number under `prefix` that a task of board `board_id` holds, in the
    /// board or in its recycle bin, and 0 when it holds none.
    pub fn highest_task_number(&self, board_id: &str, prefix: &str) -> DbResult<u64> {
        highest_number_in(&self.read()?, board_id, prefix)
    }

    /// Removes the numbering of board `board_id` and leaves the numbers its tasks hold. Returns
    /// false when the board has none.
    pub fn delete_numbering(&self, board_id: &str) -> DbResult<bool> {
        let txn = self.db.begin_write()?;
        let Some(mut board) = txn_read_one::<BoardRow>(&txn, BOARDS, board_id)? else {
            return Ok(false);
        };
        if board.numbering().is_none() {
            return Ok(false);
        }
        txn_store_numbering(&txn, &mut board, None)?;
        txn.commit()?;
        Ok(true)
    }

    /// Removes the calendar feed `feed_id` from a board, so its URL stops serving at once, in one
    /// transaction. Returns false when the board has no such feed.
    pub fn remove_board_feed(&self, id: &str, feed_id: &str) -> DbResult<bool> {
        let txn = self.db.begin_write()?;
        let Some(mut row) = txn_read_one::<BoardRow>(&txn, BOARDS, id)? else {
            return Ok(false);
        };
        let mut feeds = row.feeds();
        let before = feeds.len();
        feeds.retain(|feed| feed.id != feed_id);
        if feeds.len() == before {
            return Ok(false);
        }
        row.config_json = row.config_with_feeds(&feeds);
        txn_store_board(&txn, &row, OverQuota::Allow)?;
        txn.commit()?;
        Ok(true)
    }

    /// Adds a report bookmark to a board in one transaction, unless the board already holds
    /// [`MAX_REPORT_BOOKMARKS`].
    pub fn add_report_bookmark(&self, id: &str, bookmark: ReportBookmark) -> DbResult<BookmarkAdd> {
        let txn = self.db.begin_write()?;
        let Some(mut row) = txn_read_one::<BoardRow>(&txn, BOARDS, id)? else {
            return Ok(BookmarkAdd::NoBoard);
        };
        if row.report_bookmarks.len() >= MAX_REPORT_BOOKMARKS {
            return Ok(BookmarkAdd::Full);
        }
        row.report_bookmarks.push(bookmark.clone());
        txn_store_board(&txn, &row, OverQuota::Allow)?;
        txn.commit()?;
        Ok(BookmarkAdd::Added(bookmark))
    }

    /// Changes the bookmark `bookmark_id` of a board, which `account` saved, in one transaction.
    /// Returns none when the board has no such bookmark of that account.
    pub fn update_report_bookmark(
        &self,
        id: &str,
        bookmark_id: &str,
        account: &str,
        patch: BookmarkPatch,
    ) -> DbResult<Option<ReportBookmark>> {
        let txn = self.db.begin_write()?;
        let Some(mut row) = txn_read_one::<BoardRow>(&txn, BOARDS, id)? else {
            return Ok(None);
        };
        let Some(held) = row
            .report_bookmarks
            .iter_mut()
            .find(|held| held.id == bookmark_id && held.owner_id == account)
        else {
            return Ok(None);
        };
        if let Some(name) = patch.name {
            held.name = name;
        }
        if let Some(shared) = patch.shared {
            held.shared = shared;
        }
        if let Some(shortcut) = patch.shortcut {
            held.shortcut = shortcut;
        }
        if let Some(filters) = patch.filters {
            held.filters = filters;
        }
        let updated = held.clone();
        txn_store_board(&txn, &row, OverQuota::Allow)?;
        txn.commit()?;
        Ok(Some(updated))
    }

    /// Removes the bookmark `bookmark_id` of a board, which `account` saved, in one transaction.
    /// Returns false when the board has no such bookmark of that account.
    pub fn remove_report_bookmark(
        &self,
        id: &str,
        bookmark_id: &str,
        account: &str,
    ) -> DbResult<bool> {
        let txn = self.db.begin_write()?;
        let Some(mut row) = txn_read_one::<BoardRow>(&txn, BOARDS, id)? else {
            return Ok(false);
        };
        let before = row.report_bookmarks.len();
        row.report_bookmarks
            .retain(|held| !(held.id == bookmark_id && held.owner_id == account));
        if row.report_bookmarks.len() == before {
            return Ok(false);
        }
        txn_store_board(&txn, &row, OverQuota::Allow)?;
        txn.commit()?;
        Ok(true)
    }

    /// Adds an export template to a board in one transaction, unless the board already holds
    /// [`MAX_EXPORT_TEMPLATES`].
    pub fn add_export_template(
        &self,
        id: &str,
        template: ExportTemplate,
    ) -> DbResult<ExportTemplateAdd> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the export template add")?;
        let Some(mut row) =
            txn_read_one::<BoardRow>(&txn, BOARDS, id).context("Failed to read the board")?
        else {
            return Ok(ExportTemplateAdd::NoBoard);
        };
        if row.export_templates.len() >= MAX_EXPORT_TEMPLATES {
            return Ok(ExportTemplateAdd::Full);
        }
        row.export_templates.push(template.clone());
        txn_store_board(&txn, &row, OverQuota::Allow).context("Failed to store the board")?;
        txn.commit()
            .context("Failed to commit the export template add")?;
        Ok(ExportTemplateAdd::Added(template))
    }

    /// Changes the export template `template_id` of a board, which `account` saved, in one
    /// transaction. Returns none when the board has no such template of that account.
    pub fn update_export_template(
        &self,
        id: &str,
        template_id: &str,
        account: &str,
        patch: ExportTemplatePatch,
    ) -> DbResult<Option<ExportTemplate>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the export template change")?;
        let Some(mut row) =
            txn_read_one::<BoardRow>(&txn, BOARDS, id).context("Failed to read the board")?
        else {
            return Ok(None);
        };
        let Some(held) = row
            .export_templates
            .iter_mut()
            .find(|held| held.id == template_id && held.owner_id == account)
        else {
            return Ok(None);
        };
        if let Some(name) = patch.name {
            held.name = name;
        }
        if let Some(choices) = patch.choices {
            held.choices = choices;
        }
        let updated = held.clone();
        txn_store_board(&txn, &row, OverQuota::Allow).context("Failed to store the board")?;
        txn.commit()
            .context("Failed to commit the export template change")?;
        Ok(Some(updated))
    }

    /// Removes the export template `template_id` of a board, which `account` saved, in one
    /// transaction. Returns false when the board has no such template of that account.
    pub fn delete_export_template(
        &self,
        id: &str,
        template_id: &str,
        account: &str,
    ) -> DbResult<bool> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the export template delete")?;
        let Some(mut row) =
            txn_read_one::<BoardRow>(&txn, BOARDS, id).context("Failed to read the board")?
        else {
            return Ok(false);
        };
        let before = row.export_templates.len();
        row.export_templates
            .retain(|held| !(held.id == template_id && held.owner_id == account));
        if row.export_templates.len() == before {
            return Ok(false);
        }
        txn_store_board(&txn, &row, OverQuota::Allow).context("Failed to store the board")?;
        txn.commit()
            .context("Failed to commit the export template delete")?;
        Ok(true)
    }

    /// All boards, ordered by position (then id for stability).
    pub fn list_boards(&self) -> DbResult<Vec<BoardRow>> {
        let txn = self.db.begin_read()?;
        let tbl = txn.open_table(BOARDS)?;
        let mut out: Vec<BoardRow> = Vec::new();
        for item in tbl.iter()? {
            let (_, value) = item?;
            out.push(serde_json::from_slice(value.value())?);
        }
        out.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
        Ok(out)
    }

    /// Returns every board `owner` owns, ordered by position (then id for stability).
    pub fn owner_boards(&self, owner: &AccountId) -> DbResult<Vec<BoardRow>> {
        let txn = self.db.begin_read()?;
        let mut out = Vec::new();
        for id in index_in(&txn, BOARDS_BY_OWNER, owner.as_str())? {
            out.extend(read_in::<BoardRow>(&txn, BOARDS, &id)?);
        }
        out.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
        Ok(out)
    }

    /// Returns the id of `owner`'s lowest-position unarchived board, or of its lowest-position
    /// archived one when every board is archived, or [`None`] when it has no board.
    pub fn first_board_id(&self, owner: &AccountId) -> DbResult<Option<String>> {
        Ok(first_board(&self.owner_boards(owner)?))
    }

    /// Deletes a board and everything in it: columns, swimlanes, tasks with their attachments,
    /// time entries, task colors, and its owner's active timer when it runs on one
    /// of its tasks. Errors when the board id is unknown, and when it is its owner's only board or
    /// last unarchived one.
    pub fn delete_board(&self, id: &str) -> DbResult<()> {
        let txn = self.db.begin_write()?;
        let Some(board) = txn_read_one::<BoardRow>(&txn, BOARDS, id)? else {
            return Err("board not found".into());
        };
        let boards = txn_owner_boards(&txn, &board.owner_id)?;
        if let Some(refusal) = board_delete_refusal(&boards, id) {
            return Err(refusal.into());
        }
        let attachment_ids = txn_remove_board(&txn, &board)?;
        txn.commit()?;
        self.files.remove(&attachment_ids);
        Ok(())
    }

    // ---- Columns ----

    pub fn column(&self, id: &str) -> DbResult<Option<ColumnRow>> {
        read_one(&self.db, COLUMNS, id)
    }

    /// Columns of a board, ordered by position (then id for stability).
    pub fn list_columns(&self, board_id: &str) -> DbResult<Vec<ColumnRow>> {
        let mut columns = Vec::new();
        for id in mmap_get(&self.db, COLUMNS_BY_BOARD, board_id)? {
            if let Some(column) = self.column(&id)? {
                columns.push(column);
            }
        }
        columns.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
        Ok(columns)
    }

    pub fn create_column(
        &self,
        board_id: &str,
        name: &str,
        wip_limit: Option<i64>,
    ) -> DbResult<String> {
        self.create_column_as(board_id, name, wip_limit, ColumnKind::Regular)
    }

    pub fn create_column_as(
        &self,
        board_id: &str,
        name: &str,
        wip_limit: Option<i64>,
        kind: ColumnKind,
    ) -> DbResult<String> {
        let txn = self.db.begin_write()?;
        let is_done = kind == ColumnKind::Done;
        let id = txn_insert_column(
            &txn,
            board_id,
            name,
            wip_limit,
            is_done,
            None,
            OverQuota::Refuse,
        )?;
        txn.commit()?;
        Ok(id)
    }

    /// Applies every field of `patch` in one transaction. Toggling `is_done` or `clears_blockers`
    /// stamps `updated_at`, in the same transaction, on every task whose `blocked` value flips, and
    /// re-stamps `completed_at` on the column's tasks to match. Returns false when the column is
    /// unknown.
    pub fn update_column(&self, id: &str, patch: &ColumnPatch<'_>) -> DbResult<bool> {
        let txn = self.db.begin_write()?;
        let before = if patch.is_done.is_some() || patch.clears_blockers.is_some() {
            let in_column = txn_mmap_get(&txn, TASKS_BY_COLUMN, id)?;
            blocked_around(&txn, &in_column)?
        } else {
            HashMap::new()
        };
        let mut restamp = None;
        {
            let Some(mut column) = txn_read_one::<ColumnRow>(&txn, COLUMNS, id)? else {
                return Ok(false);
            };

            // A rename remembers the old name in `former_names`
            if let Some(name) = patch.name.filter(|name| *name != column.name) {
                TextCap::COLUMN_NAME.check(name)?;
                column.rename(name);
            }
            if let Some(wip_limit) = patch.wip_limit {
                column.wip_limit = wip_limit;
            }
            if let Some(is_done) = patch.is_done {
                column.is_done = is_done;
                restamp = Some(is_done);
            }
            if let Some(clears_blockers) = patch.clears_blockers {
                column.clears_blockers = clears_blockers;
            }
            if let Some(stage) = patch.stage {
                column.stage = stage;
            }
            if let Some(description) = patch.description {
                TextCap::DESCRIPTION.check(description)?;
                column.description = description.to_string();
            }
            if let Some(collapsed) = patch.collapsed {
                column.collapsed = collapsed;
            }
            if let Some(watch) = patch.watch {
                column.watchers.retain(|watcher| watcher != watch.account);
                if watch.watched {
                    column.watchers.push(watch.account.to_string());
                    TextCap::COLUMN_WATCHERS.check_count(&column.watchers)?;
                }
            }
            if let Some(config_json) = patch.config_json {
                TextCap::CONFIG.check(config_json)?;
                column.config_json = config_json.to_string();
            }
            txn_store_owned(&txn, COLUMNS, id, &column, OverQuota::Refuse)?;
            if let Some(is_blocked) = patch.is_blocked {
                txn_set_blocked_column(&txn, &column.board_id, id, is_blocked)?;
            }
        }
        if let Some(is_done) = restamp {
            restamp_column_tasks(&txn, id, is_done)?;
        }
        let cleared = txn_mmap_get(&txn, TASKS_BY_COLUMN, id)?;
        bump_flipped(&txn, &before, &cleared)?;
        txn.commit()?;
        Ok(true)
    }

    /// Renames a column, remembering the old name in `former_names`.
    pub fn rename_column(&self, id: &str, name: &str) -> DbResult<bool> {
        TextCap::COLUMN_NAME.check(name)?;
        mutate_owned(&self.db, COLUMNS, id, |column: &mut ColumnRow| {
            if column.name != name {
                column.rename(name);
            }
        })
    }

    pub fn set_column_wip(&self, id: &str, wip_limit: Option<i64>) -> DbResult<bool> {
        mutate_owned(&self.db, COLUMNS, id, |column: &mut ColumnRow| {
            column.wip_limit = wip_limit;
        })
    }

    /// Sets a column's done flag and re-stamp `completed_at` on its tasks. Tasks blocked by a task
    /// in the column whose `blocked` value flips get `updated_at` stamped in the same transaction.
    pub fn set_column_done(&self, id: &str, is_done: bool) -> DbResult<bool> {
        let patch = ColumnPatch {
            is_done: Some(is_done),
            ..ColumnPatch::default()
        };
        self.update_column(id, &patch)
    }

    /// Reorders a column within its board and renumbers the positions densely. A move that would
    /// split a limit group's columns apart is refused.
    pub fn move_column(&self, id: &str, position: i64) -> DbResult<ColumnMove> {
        let txn = self.db.begin_write()?;
        let Some(column) = txn_read_one::<ColumnRow>(&txn, COLUMNS, id)? else {
            return Ok(ColumnMove::NotFound);
        };
        let mut columns: Vec<ColumnRow> =
            txn_indexed_rows(&txn, COLUMNS_BY_BOARD, &column.board_id, COLUMNS)?;
        columns.retain(|column| column.id != id);
        columns.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
        let at = position.clamp(0, columns.len() as i64) as usize;
        columns.insert(at, column);
        let order: Vec<&str> = columns.iter().map(|column| column.id.as_str()).collect();
        if txn_order_splits_group(&txn, &columns[at].board_id, &order)? {
            return Ok(ColumnMove::BreaksGroup);
        }
        txn_sort_groups(&txn, &columns[at].board_id, &order)?;
        for (index, mut row) in columns.into_iter().enumerate() {
            row.position = index as i64;
            txn_store_owned(&txn, COLUMNS, &row.id, &row, OverQuota::Allow)?;
        }
        txn.commit()?;
        Ok(ColumnMove::Moved)
    }

    /// Replaces a board's whole color palette with a copy of another board's
    /// (KanbanFlow parity: Colors tab "Copy from board"). Old rows are
    /// removed and re-inserted under new ids, preserving each source row's
    /// value, label, description, enabled flag, default flag, and order.
    /// Tasks on the target board keep their color by value (old color id -> new color id for the
    /// same value). The copy is refused with [`PaletteStrandsColor`] while a task uses a custom
    /// color the source lacks by value and hex, so no task is stranded or recolored.
    /// Returns the number of colors copied.
    pub fn copy_colors(&self, target_board_id: &str, source_board_id: &str) -> DbResult<usize> {
        let txn = self.db.begin_write()?;
        if txn_read_one::<BoardRow>(&txn, BOARDS, source_board_id)?.is_none() {
            return Err(format!("unknown source board: {source_board_id}").into());
        }
        let source = txn_board_colors(&txn, source_board_id)?;
        let mut new_id_by_value: HashMap<String, String> = HashMap::new();
        let mut copies: Vec<ColorRow> = Vec::with_capacity(source.len());
        for color in &source {
            let (background_hex, border_hex, light_hex) = if is_custom_color(&color.value) {
                (
                    color.background_hex.clone(),
                    color.border_hex.clone(),
                    color.light_hex.clone(),
                )
            } else {
                let (background, border, light, _) = standard_color(&color.value)
                    .ok_or_else(|| format!("unknown color value: {}", color.value))?;
                (
                    background.to_string(),
                    border.to_string(),
                    light.to_string(),
                )
            };
            let id = Uuid::new_v4().to_string();
            new_id_by_value.insert(color.value.clone(), id.clone());
            copies.push(ColorRow {
                id,
                board_id: target_board_id.to_string(),
                value: color.value.clone(),
                label: color.label.clone(),
                description: color.description.clone(),
                background_hex,
                border_hex,
                light_hex,
                enabled: color.enabled,
                is_default: color.is_default,
                sort_order: color.sort_order,
            });
        }

        let old_target: Vec<ColorRow> =
            txn_indexed_rows(&txn, COLORS_BY_BOARD, target_board_id, TASK_COLORS)?;
        let old_value_by_id: HashMap<String, String> = old_target
            .iter()
            .map(|color| (color.id.clone(), color.value.clone()))
            .collect();
        let mut tasks: Vec<TaskRow> = Vec::new();
        for column_id in txn_mmap_get(&txn, COLUMNS_BY_BOARD, target_board_id)? {
            tasks.extend(txn_indexed_rows::<TaskRow>(
                &txn,
                TASKS_BY_COLUMN,
                &column_id,
                TASKS,
            )?);
        }
        for task in &tasks {
            let used = task
                .color_id
                .as_deref()
                .and_then(|color_id| old_target.iter().find(|color| color.id == color_id))
                .filter(|color| is_custom_color(&color.value));
            if let Some(used) = used
                && !copies.iter().any(|copy| {
                    copy.value == used.value && copy.background_hex == used.background_hex
                })
            {
                return Err(Box::new(PaletteStrandsColor {
                    value: used.value.clone(),
                }));
            }
        }
        {
            for color in &old_target {
                txn_remove_owned::<ColorRow>(&txn, TASK_COLORS, &color.id)?;
                mmap_remove(&txn, COLORS_BY_BOARD, target_board_id, &color.id)?;
            }
            for color in &copies {
                txn_store_owned(&txn, TASK_COLORS, &color.id, color, OverQuota::Refuse)?;
                mmap_insert(&txn, COLORS_BY_BOARD, target_board_id, &color.id)?;
            }
            let mut tasks_tbl = txn.open_table(TASKS)?;
            for mut task in tasks {
                let new_id = task
                    .color_id
                    .as_deref()
                    .and_then(|color_id| old_value_by_id.get(color_id))
                    .and_then(|value| new_id_by_value.get(value));
                if let Some(new_id) = new_id {
                    task.color_id = Some(new_id.clone());
                    task.updated_at = Some(Utc::now().to_rfc3339());
                    txn_store_task(&txn, &mut tasks_tbl, &task, OverQuota::Allow, Actor::SYSTEM)?;
                }
            }
            for inbound_id in txn_mmap_get(&txn, INBOUND_BY_BOARD, target_board_id)
                .context("Failed to list the board's inbound addresses")?
            {
                let Some(mut address) =
                    txn_read_one::<InboundAddressRow>(&txn, INBOUND_ADDRESSES, &inbound_id)
                        .context("Failed to read an inbound address")?
                else {
                    continue;
                };
                let Some(color_id) = address.color_id.as_deref() else {
                    continue;
                };
                address.color_id = old_value_by_id
                    .get(color_id)
                    .and_then(|value| new_id_by_value.get(value))
                    .cloned();
                txn_store_owned(
                    &txn,
                    INBOUND_ADDRESSES,
                    &inbound_id,
                    &address,
                    OverQuota::Allow,
                )
                .context("Failed to move the preset color")?;
            }
        }
        txn.commit()?;
        Ok(copies.len())
    }

    /// Deletes a column unless it is the board's last or still holds tasks. Both checks and the
    /// delete share one write transaction.
    pub fn delete_column(&self, id: &str) -> DbResult<ColumnDeleteOutcome> {
        let txn = self.db.begin_write()?;
        let Some(column) = txn_read_one::<ColumnRow>(&txn, COLUMNS, id)? else {
            return Ok(ColumnDeleteOutcome::NotFound);
        };
        if txn_mmap_get(&txn, COLUMNS_BY_BOARD, &column.board_id)?.len() <= 1 {
            return Ok(ColumnDeleteOutcome::RefusedLast);
        }
        let held: Vec<TaskRow> = txn_indexed_rows(&txn, TASKS_BY_COLUMN, id, TASKS)?;
        let work = column_work_tasks(&held, id).count();
        if work > 0 {
            return Ok(ColumnDeleteOutcome::RefusedHasTasks(work));
        }
        if !held.is_empty() {
            let mut siblings: Vec<ColumnRow> =
                txn_indexed_rows(&txn, COLUMNS_BY_BOARD, &column.board_id, COLUMNS)?;
            siblings.retain(|sibling| sibling.id != id);
            siblings.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
            let first = siblings
                .first()
                .ok_or_else(|| format!("no column left beside: {id}"))?;
            let detail = format!("Moved from {} to {}", column.name, first.name);
            for epic in &held {
                let guards = MoveGuards {
                    event: Some(&detail),
                    skip_epic_guard: true,
                    ..MoveGuards::default()
                };
                let outcome = Self::move_in(
                    &txn,
                    &epic.id,
                    &first.id,
                    epic.swimlane_id.as_deref(),
                    f64::MAX,
                    guards,
                    Actor::SYSTEM,
                )?;
                if !outcome.moved() {
                    return Err(format!("epic did not move: {}", epic.id).into());
                }
            }
        }

        // No task keeps a due target or repeat start column that no longer exists
        for sibling in
            txn_indexed_rows::<ColumnRow>(&txn, COLUMNS_BY_BOARD, &column.board_id, COLUMNS)?
        {
            let tasks: Vec<TaskRow> = txn_indexed_rows(&txn, TASKS_BY_COLUMN, &sibling.id, TASKS)?;
            let mut tbl = txn.open_table(TASKS)?;
            for mut task in tasks {
                let target_gone = task.due_target_column_id.as_deref() == Some(id);
                let start_gone = task
                    .due_repeat
                    .as_ref()
                    .is_some_and(|repeat| repeat.start_column_id.as_deref() == Some(id));
                if target_gone || start_gone {
                    if target_gone {
                        task.due_target_column_id = None;
                    }
                    if let Some(repeat) = task.due_repeat.as_mut().filter(|_| start_gone) {
                        repeat.start_column_id = None;
                    }
                    task.updated_at = Some(Utc::now().to_rfc3339());
                    txn_store_task(&txn, &mut tbl, &task, OverQuota::Allow, Actor::SYSTEM)?;
                }
            }
        }

        for mut lane in
            txn_indexed_rows::<SwimlaneRow>(&txn, SWIMLANES_BY_BOARD, &column.board_id, SWIMLANES)?
        {
            if lane.limits.iter().any(|limit| limit.column_id == id) {
                lane.limits.retain(|limit| limit.column_id != id);
                txn_store_owned(&txn, SWIMLANES, &lane.id, &lane, OverQuota::Allow)?;
            }
        }
        for mut hook in
            txn_indexed_rows::<WebhookRow>(&txn, WEBHOOKS_BY_BOARD, &column.board_id, WEBHOOKS)?
        {
            if hook.column_id.as_deref() == Some(id) {
                hook.column_id = None;
                hook.enabled = false;
                txn_store_owned(&txn, WEBHOOKS, &hook.id, &hook, OverQuota::Allow)?;
            }
        }
        for address in txn_indexed_rows::<InboundAddressRow>(
            &txn,
            INBOUND_BY_BOARD,
            &column.board_id,
            INBOUND_ADDRESSES,
        )? {
            if address.column_id == id {
                txn_remove_inbound(&txn, &address.id)?;
                mmap_remove(&txn, INBOUND_BY_BOARD, &column.board_id, &address.id)?;
            }
        }
        txn_set_blocked_column(&txn, &column.board_id, id, false)?;
        txn_leave_limit_groups(&txn, &column.board_id, id)?;
        txn_remove_owned::<ColumnRow>(&txn, COLUMNS, id)?;
        mmap_remove(&txn, COLUMNS_BY_BOARD, &column.board_id, id)?;
        txn.commit()?;
        Ok(ColumnDeleteOutcome::Deleted)
    }

    pub fn count_tasks_in_column(&self, column_id: &str) -> DbResult<usize> {
        let mut held: Vec<TaskRow> = Vec::new();
        for id in mmap_get(&self.db, TASKS_BY_COLUMN, column_id)? {
            held.extend(read_one::<TaskRow>(&self.db, TASKS, &id)?);
        }
        let mut work = 0;
        for task in column_work_tasks(&held, column_id) {
            let frozen = match task.swimlane_id.as_deref() {
                Some(lane) => self.swimlane(lane)?.is_some_and(|lane| lane.archived),
                None => false,
            };
            work += usize::from(!frozen);
        }
        Ok(work)
    }

    // ---- Swimlanes ----

    pub fn swimlane(&self, id: &str) -> DbResult<Option<SwimlaneRow>> {
        read_one(&self.db, SWIMLANES, id)
    }

    /// Swimlanes of a board, ordered by position (then id for stability).
    pub fn list_swimlanes(&self, board_id: &str) -> DbResult<Vec<SwimlaneRow>> {
        let mut lanes = Vec::new();
        for id in mmap_get(&self.db, SWIMLANES_BY_BOARD, board_id)? {
            if let Some(lane) = self.swimlane(&id)? {
                lanes.push(lane);
            }
        }
        lanes.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
        Ok(lanes)
    }

    /// Creates a swimlane, and the first lane of a board becomes its main lane.
    pub fn create_swimlane(&self, board_id: &str, name: &str) -> DbResult<String> {
        self.create_swimlane_at(board_id, name, None)
    }

    /// Creates a swimlane at `position`, or at the end when none.
    pub fn create_swimlane_at(
        &self,
        board_id: &str,
        name: &str,
        position: Option<i64>,
    ) -> DbResult<String> {
        let txn = self.db.begin_write()?;
        let id = txn_insert_swimlane(&txn, board_id, name, OverQuota::Refuse)?;
        if let Some(position) = position {
            txn_move_swimlane(&txn, &id, position)?;
        }
        txn.commit()?;
        Ok(id)
    }

    /// Stores a main swimlane on every board that has none.
    ///
    /// Runs at startup and is idempotent, so reads never write.
    fn assign_main_swimlanes(&self) -> DbResult<()> {
        for board in self.list_boards()? {
            if board.main_swimlane_id().is_some() {
                continue;
            }
            let lanes = self.list_swimlanes(&board.id)?;
            if let Some(id) = board.main_swimlane(&lanes) {
                self.merge_board_config(&board.id, main_swimlane_entry(&id))?;
                println!("pomb: board {} got main swimlane {id}", board.id);
            }
        }
        Ok(())
    }

    /// Applies the fields set in `patch` to a swimlane, all in one write transaction. A limit
    /// that names a column of another board refuses the whole patch.
    pub fn update_swimlane(
        &self,
        id: &str,
        patch: &SwimlanePatch<'_>,
    ) -> DbResult<SwimlaneUpdateOutcome> {
        let txn = self.db.begin_write()?;
        let Some(mut lane) = txn_read_one::<SwimlaneRow>(&txn, SWIMLANES, id)? else {
            return Ok(SwimlaneUpdateOutcome::NotFound);
        };
        if let Some(name) = patch.name {
            TextCap::SWIMLANE_NAME.check(name)?;
            lane.name = name.to_string();
        }
        if let Some(description) = patch.description {
            TextCap::SWIMLANE_DESCRIPTION.check(description)?;
            lane.description = description.to_string();
        }
        if let Some(limits) = patch.limits {
            let columns = txn_mmap_get(&txn, COLUMNS_BY_BOARD, &lane.board_id)?;
            if limits
                .iter()
                .any(|limit| !columns.contains(&limit.column_id))
            {
                return Ok(SwimlaneUpdateOutcome::UnknownColumn);
            }
            lane.limits = limits.to_vec();
        }
        if let Some(collapsed) = patch.collapsed {
            lane.collapsed = collapsed;
        }
        if let Some(archived) = patch.archived {
            // Refuse an archive that leaves no visible lane or strands a running timer
            if archived && !lane.archived {
                let mut lanes: Vec<SwimlaneRow> =
                    txn_indexed_rows(&txn, SWIMLANES_BY_BOARD, &lane.board_id, SWIMLANES)?;
                lanes.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
                if lanes.iter().all(|other| other.id == id || other.archived) {
                    return Ok(SwimlaneUpdateOutcome::LastUnarchived);
                }
                if let Some(name) = txn_timer_card_in_lane(&txn, id)? {
                    return Ok(SwimlaneUpdateOutcome::TimerRunning(name));
                }

                // Archiving the main lane hands the role to the nearest unarchived lane
                let board = txn_read_one::<BoardRow>(&txn, BOARDS, &lane.board_id)
                    .context("Failed to read the board of the swimlane")?;
                let at = lanes.iter().position(|row| row.id == id);
                if let (Some(board), Some(at)) = (board, at)
                    && board.main_swimlane(&lanes).as_deref() == Some(id)
                    && let Some(heir) = nearest_unarchived_lane(&lanes, at)
                {
                    txn_merge_board_config(&txn, &lane.board_id, main_swimlane_entry(&heir.id))
                        .context("Failed to hand the main swimlane on")?;
                }
            }
            lane.archived = archived;
        }
        if let Some(height) = patch.height {
            lane.height = height;
        }
        txn_store_owned(&txn, SWIMLANES, id, &lane, OverQuota::Refuse)?;
        txn.commit()?;
        Ok(SwimlaneUpdateOutcome::Updated)
    }

    /// Reorders a swimlane within its board; positions are renumbered densely.
    /// Returns false when the swimlane is unknown.
    pub fn move_swimlane(&self, id: &str, position: i64) -> DbResult<bool> {
        let txn = self.db.begin_write()?;
        let moved = txn_move_swimlane(&txn, id, position)?;
        txn.commit()?;
        Ok(moved)
    }

    /// Merges every swimlane of a board into its main lane and deletes the others. Each moved
    /// task keeps its column, lands after the tasks already in that cell and gets a
    /// `swimlane_merged` history event. A board with one lane is left alone.
    pub fn merge_swimlanes(
        &self,
        board_id: &str,
        actor: Actor<'_>,
    ) -> DbResult<SwimlaneMergeOutcome> {
        let txn = self.db.begin_write()?;
        let Some(board) = txn_read_one::<BoardRow>(&txn, BOARDS, board_id)? else {
            return Ok(SwimlaneMergeOutcome::NotFound);
        };
        let mut lanes: Vec<SwimlaneRow> =
            txn_indexed_rows(&txn, SWIMLANES_BY_BOARD, board_id, SWIMLANES)?;
        lanes.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
        if lanes.len() < 2 {
            return Ok(SwimlaneMergeOutcome::RefusedSingle);
        }
        let Some(main_id) = board
            .main_swimlane(&lanes)
            .or_else(|| lanes.first().map(|lane| lane.id.clone()))
        else {
            return Ok(SwimlaneMergeOutcome::NotFound);
        };
        let Some(main) = lanes.iter().find(|lane| lane.id == main_id).cloned() else {
            return Ok(SwimlaneMergeOutcome::NotFound);
        };
        let detail = format!("Merged into swimlane {}", main.name);

        let mut moved = 0;
        for column_id in txn_mmap_get(&txn, COLUMNS_BY_BOARD, board_id)? {
            let mut arriving = Vec::new();
            for lane in lanes.iter().filter(|lane| lane.id != main_id) {
                arriving.extend(txn_cell_tasks(&txn, &column_id, Some(lane.id.as_str()))?);
            }
            if arriving.is_empty() {
                continue;
            }
            let next = txn_cell_tasks(&txn, &column_id, Some(main_id.as_str()))?
                .iter()
                .map(|task| task.position)
                .fold(-1.0, f64::max)
                + 1.0;
            let mut tbl = txn.open_table(TASKS)?;
            for (index, mut task) in arriving.into_iter().enumerate() {
                task.swimlane_id = Some(main_id.clone());
                task.position = next + index as f64;
                task.updated_at = Some(Utc::now().to_rfc3339());
                push_event(
                    &mut task,
                    HistoryKind::SwimlaneMerged,
                    detail.clone(),
                    actor,
                );
                txn_store_task(&txn, &mut tbl, &task, OverQuota::Allow, actor)?;
                moved += 1;
            }
            drop(tbl);
            txn_renumber_cell(&txn, &column_id, Some(main_id.as_str()))?;
        }
        let removed = lanes.len() - 1;
        for lane in lanes.iter().filter(|lane| lane.id != main_id) {
            txn_remove_owned::<SwimlaneRow>(&txn, SWIMLANES, &lane.id)?;
            mmap_remove(&txn, SWIMLANES_BY_BOARD, board_id, &lane.id)?;
        }
        let mut main = main;
        main.collapsed = false;
        main.archived = false;
        txn_store_owned(&txn, SWIMLANES, &main_id, &main, OverQuota::Allow)?;
        txn.commit()?;
        Ok(SwimlaneMergeOutcome::Merged {
            swimlanes: removed,
            tasks: moved,
        })
    }

    /// Deletes a swimlane unless it is the board's last, and moves its tasks into the lane above
    /// it, or into the next lane when it is the first. Each task keeps its column and lands after
    /// the tasks already in that cell. The refusal, the move and the delete share one write
    /// transaction.
    pub fn delete_swimlane(&self, id: &str) -> DbResult<SwimlaneDeleteOutcome> {
        let txn = self.db.begin_write()?;
        let Some(lane) = txn_read_one::<SwimlaneRow>(&txn, SWIMLANES, id)? else {
            return Ok(SwimlaneDeleteOutcome::NotFound);
        };
        let mut lanes: Vec<SwimlaneRow> =
            txn_indexed_rows(&txn, SWIMLANES_BY_BOARD, &lane.board_id, SWIMLANES)?;
        lanes.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
        let Some(at) = lanes.iter().position(|row| row.id == id) else {
            return Ok(SwimlaneDeleteOutcome::NotFound);
        };
        let neighbor = if at > 0 { at - 1 } else { at + 1 };
        let target = lanes
            .get(neighbor)
            .filter(|next| lane.archived || !next.archived)
            .or_else(|| nearest_unarchived_lane(&lanes, at));
        let Some(target) = target else {
            return Ok(SwimlaneDeleteOutcome::RefusedLast);
        };

        for column_id in txn_mmap_get(&txn, COLUMNS_BY_BOARD, &lane.board_id)? {
            let leaving = txn_cell_tasks(&txn, &column_id, Some(id))?;
            if leaving.is_empty() {
                continue;
            }
            let next = txn_cell_tasks(&txn, &column_id, Some(target.id.as_str()))?
                .iter()
                .map(|task| task.position)
                .fold(-1.0, f64::max)
                + 1.0;
            let mut tbl = txn.open_table(TASKS)?;
            for (index, mut task) in leaving.into_iter().enumerate() {
                task.swimlane_id = Some(target.id.clone());
                task.position = next + index as f64;
                task.updated_at = Some(Utc::now().to_rfc3339());
                txn_store_task(&txn, &mut tbl, &task, OverQuota::Allow, Actor::SYSTEM)?;
            }
            drop(tbl);
            txn_renumber_cell(&txn, &column_id, Some(target.id.as_str()))?;
        }
        txn_remove_owned::<SwimlaneRow>(&txn, SWIMLANES, id)?;
        mmap_remove(&txn, SWIMLANES_BY_BOARD, &lane.board_id, id)?;

        // Deleting the main lane hands the role to the nearest unarchived lane
        let board = txn_read_one::<BoardRow>(&txn, BOARDS, &lane.board_id)?;
        if board.is_some_and(|board| board.main_swimlane_id().as_deref() == Some(id)) {
            let heir = nearest_unarchived_lane(&lanes, at).unwrap_or(target);
            txn_merge_board_config(&txn, &lane.board_id, main_swimlane_entry(&heir.id))?;
        }
        txn.commit()?;
        Ok(SwimlaneDeleteOutcome::Deleted)
    }

    /// Column description (shown in the column settings dialog).
    pub fn set_column_description(&self, id: &str, description: &str) -> DbResult<bool> {
        TextCap::DESCRIPTION.check(description)?;
        mutate_owned(&self.db, COLUMNS, id, |column: &mut ColumnRow| {
            column.description = description.to_string();
        })
    }

    /// Collapses or expands a column on the board.
    pub fn set_column_collapsed(&self, id: &str, collapsed: bool) -> DbResult<bool> {
        mutate_owned(&self.db, COLUMNS, id, |column: &mut ColumnRow| {
            column.collapsed = collapsed;
        })
    }

    /// Opaque settings bag for the column dialog (column sums, sorting,
    /// group-by-date, display options). Callers validate it is JSON.
    pub fn set_column_config(&self, id: &str, config_json: &str) -> DbResult<bool> {
        TextCap::CONFIG.check(config_json)?;
        mutate_owned(&self.db, COLUMNS, id, |column: &mut ColumnRow| {
            column.config_json = config_json.to_string();
        })
    }

    /// Validates a color label for create/update: non-empty, at most 50
    /// chars. Handlers map the error to 400.
    pub fn validate_color_label(label: &str) -> Result<(), String> {
        let label = label.trim();
        if label.is_empty() {
            return Err("color label is required".to_string());
        }
        if label.chars().count() > Self::MAX_COLOR_LABEL_LEN {
            return Err(format!(
                "color label must be at most {} characters",
                Self::MAX_COLOR_LABEL_LEN
            ));
        }
        Ok(())
    }

    /// Reads one color by id.
    ///
    /// A standard color reads back with the palette's current hex values, so rows stored before a
    /// palette correction render correctly.
    pub fn color(&self, id: &str) -> DbResult<Option<ColorRow>> {
        let color: Option<ColorRow> = read_one(&self.db, TASK_COLORS, id)?;
        Ok(color.map(ColorRow::with_palette_hexes))
    }

    /// Colors of a board, ordered by sort_order (then id for stability). Read-only: boards that
    /// predate colors are backfilled at startup instead.
    pub fn list_colors(&self, board_id: &str) -> DbResult<Vec<ColorRow>> {
        let mut colors = Vec::new();
        for id in mmap_get(&self.db, COLORS_BY_BOARD, board_id)? {
            if let Some(color) = self.color(&id)? {
                colors.push(color);
            }
        }
        colors.sort_by(|a, b| {
            a.sort_order
                .cmp(&b.sort_order)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(colors)
    }

    /// The board's default color (used for new tasks), if one is set.
    pub fn default_color(&self, board_id: &str) -> DbResult<Option<ColorRow>> {
        for color in self.list_colors(board_id)? {
            if color.is_default {
                return Ok(Some(color));
            }
        }
        Ok(None)
    }

    /// Idempotent: when a board has zero color rows, insert the 10 standard
    /// colors (all enabled, standard names, yellow default).
    /// A board that doesn't exist (e.g. after deletion) gets none, so
    /// list_colors on a deleted board stays empty.
    pub fn ensure_board_colors(&self, board_id: &str) -> DbResult<()> {
        let txn = self.db.begin_write()?;
        if txn_ensure_board_colors(&txn, board_id)? {
            txn.commit()?;
        }
        Ok(())
    }

    /// Every board needs at least one swimlane. The board's add-task form clones into the first
    /// swimlane row's cell, so a board with zero swimlanes (e.g. created without a template before
    /// this fix) leaves the column "+" buttons silently dead. Backfills a "Default" lane when the
    /// board has none. A board that doesn't exist (e.g. after deletion) gets none, so
    /// list_swimlanes on a deleted board stays empty.
    pub fn ensure_default_swimlane(&self, board_id: &str) -> DbResult<()> {
        let txn = self.db.begin_write()?;
        let lanes: Vec<SwimlaneRow> =
            txn_indexed_rows(&txn, SWIMLANES_BY_BOARD, board_id, SWIMLANES)?;
        if !lanes.is_empty() || txn_read_one::<BoardRow>(&txn, BOARDS, board_id)?.is_none() {
            return Ok(());
        }
        txn_insert_swimlane(&txn, board_id, "Default", OverQuota::Allow)?;
        txn.commit()?;
        Ok(())
    }

    /// Creates a color slot for a standard value on a board. Hex values are
    /// fixed per standard color; the caller picks label/description.
    /// Errors when the value is unknown or already has a slot on the board.
    pub fn create_color(
        &self,
        board_id: &str,
        value: &str,
        label: Option<&str>,
        description: Option<&str>,
    ) -> DbResult<String> {
        let default_label = STANDARD_COLORS
            .iter()
            .find(|(value_name, _, _, _, _)| *value_name == value)
            .map(|(_, _, _, _, label)| *label)
            .ok_or_else(|| format!("unknown color value: {value}"))?;
        let label = label
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .unwrap_or(default_label);
        Self::validate_color_label(label)
            .map_err(|message| -> Box<dyn Error> { message.into() })?;
        TextCap::COLOR_DESCRIPTION.check(description.unwrap_or_default())?;
        let txn = self.db.begin_write()?;
        let colors = txn_board_colors(&txn, board_id)?;
        if colors.iter().any(|color| color.value == value) {
            return Err(format!("color '{value}' already exists on this board").into());
        }
        let id = txn_insert_color(
            &txn,
            board_id,
            NewColor {
                value,
                hex: None,
                label,
                description: description.unwrap_or_default(),
                enabled: true,
                is_default: false,
                sort_order: next_position(colors.iter().map(|color| color.sort_order)),
            },
            OverQuota::Refuse,
        )?;
        txn.commit()?;
        Ok(id)
    }

    /// Checks the hex of a custom color and returns it as lowercase `#rrggbb`.
    ///
    /// A hex with a low contrast to black and gray text is refused with the message the board shows,
    /// which ends with a lighter hex to use instead.
    pub fn validate_custom_hex(hex: &str) -> Result<String, String> {
        let hex = normalize_hex(hex).ok_or_else(|| format!("not a hex color: {hex}"))?;
        let contrast = text_contrast(&hex).unwrap_or(f64::MAX);
        if contrast >= MIN_TEXT_CONTRAST {
            return Ok(hex);
        }
        let lighter = lighter_hex(&hex).unwrap_or_default();
        Err(format!(
            "The color {} has a low contrast to black and gray text. Use the lighter {lighter}",
            hex.to_uppercase()
        ))
    }

    /// Adds a custom color with background `hex` to a board under the lowest free internal id from
    /// `custom1` to `custom10`, and returns its id.
    ///
    /// A custom color is never deleted, so its internal id is never free again and the tenth
    /// color is the last.
    pub fn create_custom_color(
        &self,
        board_id: &str,
        hex: &str,
        label: &str,
        description: Option<&str>,
    ) -> DbResult<String> {
        let hex = Self::validate_custom_hex(hex)?;
        Self::validate_color_label(label)
            .map_err(|message| -> Box<dyn Error> { message.into() })?;
        TextCap::COLOR_DESCRIPTION.check(description.unwrap_or_default())?;
        let txn = self.db.begin_write()?;
        let colors = txn_board_colors(&txn, board_id)?;
        let value = (1..=MAX_CUSTOM_COLORS)
            .map(custom_color_value)
            .find(|value| colors.iter().all(|color| &color.value != value))
            .ok_or_else(|| format!("a board holds at most {MAX_CUSTOM_COLORS} custom colors"))?;
        let id = txn_insert_color(
            &txn,
            board_id,
            NewColor {
                value: &value,
                hex: Some(&hex),
                label: label.trim(),
                description: description.unwrap_or_default(),
                enabled: true,
                is_default: false,
                sort_order: next_position(colors.iter().map(|color| color.sort_order)),
            },
            OverQuota::Refuse,
        )?;
        txn.commit()?;
        Ok(id)
    }

    /// Changes the background of custom color `id` to `hex`. Returns false when the color is
    /// unknown or is not a custom one.
    pub fn set_custom_color_hex(&self, id: &str, hex: &str) -> DbResult<bool> {
        let hex = Self::validate_custom_hex(hex)?;
        let txn = self.db.begin_write()?;
        let Some(mut row) = txn_read_one::<ColorRow>(&txn, TASK_COLORS, id)? else {
            return Ok(false);
        };
        if !is_custom_color(&row.value) {
            return Ok(false);
        }
        let (background, border, light) =
            custom_color_hexes(&hex).ok_or_else(|| format!("not a hex color: {hex}"))?;
        row.background_hex = background;
        row.border_hex = border;
        row.light_hex = light;
        txn_store_owned(&txn, TASK_COLORS, id, &row, OverQuota::Refuse)?;
        txn.commit()?;
        Ok(true)
    }

    /// Renames, describes or enables a color and/or makes it the board default.
    /// A given label must be 1..=50 chars after trimming; violations are an
    /// error. All requested changes apply atomically in one transaction.
    /// Returns false when the color is unknown.
    pub fn update_color(
        &self,
        id: &str,
        label: Option<&str>,
        description: Option<&str>,
        enabled: Option<bool>,
        is_default: Option<bool>,
    ) -> DbResult<bool> {
        if let Some(label) = label {
            Self::validate_color_label(label)
                .map_err(|message| -> Box<dyn Error> { message.into() })?;
        }
        if let Some(description) = description {
            TextCap::COLOR_DESCRIPTION.check(description)?;
        }
        let txn = self.db.begin_write()?;
        let Some(mut row) = txn_read_one::<ColorRow>(&txn, TASK_COLORS, id)? else {
            return Ok(false);
        };
        if is_default == Some(true) {
            // Clear the default flag on the board's other colors first
            for mut other in txn_board_colors(&txn, &row.board_id)? {
                if other.id != id && other.is_default {
                    other.is_default = false;
                    txn_store_owned(&txn, TASK_COLORS, &other.id, &other, OverQuota::Allow)?;
                }
            }
        }
        if let Some(label) = label {
            row.label = label.trim().to_string();
        }
        if let Some(description) = description {
            row.description = description.to_string();
        }
        if let Some(enabled) = enabled {
            row.enabled = enabled;
        }
        if let Some(is_default) = is_default {
            row.is_default = is_default;
        }
        txn_store_owned(&txn, TASK_COLORS, id, &row, OverQuota::Refuse)?;
        txn.commit()?;
        Ok(true)
    }

    /// Makes `color_id` the board's default color, clearing the flag on the
    /// board's other colors. Returns false when the color is unknown or on
    /// a different board.
    pub fn set_board_default_color(&self, board_id: &str, color_id: &str) -> DbResult<bool> {
        let txn = self.db.begin_write()?;
        match txn_read_one::<ColorRow>(&txn, TASK_COLORS, color_id)? {
            Some(color) if color.board_id == board_id => {}
            _ => return Ok(false),
        }
        for mut row in txn_board_colors(&txn, board_id)? {
            row.is_default = row.id == color_id;
            txn_store_owned(&txn, TASK_COLORS, &row.id, &row, OverQuota::Allow)?;
        }
        txn.commit()?;
        Ok(true)
    }

    /// Reorders a color within its board; positions are renumbered densely.
    /// Returns false when the color is unknown.
    pub fn move_color(&self, id: &str, position: i64) -> DbResult<bool> {
        let txn = self.db.begin_write()?;
        let Some(color) = txn_read_one::<ColorRow>(&txn, TASK_COLORS, id)? else {
            return Ok(false);
        };
        let mut colors: Vec<ColorRow> =
            txn_indexed_rows(&txn, COLORS_BY_BOARD, &color.board_id, TASK_COLORS)?;
        colors.retain(|color| color.id != id);
        colors.sort_by(|a, b| {
            a.sort_order
                .cmp(&b.sort_order)
                .then_with(|| a.id.cmp(&b.id))
        });
        let at = position.clamp(0, colors.len() as i64) as usize;
        colors.insert(at, color);
        for (index, mut row) in colors.into_iter().enumerate() {
            row.sort_order = index as i64;
            txn_store_owned(&txn, TASK_COLORS, &row.id, &row, OverQuota::Allow)?;
        }
        txn.commit()?;
        Ok(true)
    }

    /// Typed outcome for color deletion so handlers can map refusals to 400.
    pub fn delete_color(&self, id: &str) -> DbResult<ColorDeleteOutcome> {
        // The checks and the removal share one write transaction, so a task cannot take the color
        // in between.
        let txn = self.db.begin_write()?;
        let color = match txn_read_one::<ColorRow>(&txn, TASK_COLORS, id)? {
            Some(color) => color,
            None => return Ok(ColorDeleteOutcome::NotFound),
        };
        if is_custom_color(&color.value) {
            return Ok(ColorDeleteOutcome::RefusedCustom);
        }
        if color.is_default {
            return Ok(ColorDeleteOutcome::RefusedDefault);
        }
        let in_use = board_color_uses_in(&txn, &color.board_id, id)?;
        if in_use > 0 {
            return Ok(ColorDeleteOutcome::RefusedInUse(in_use));
        }
        for inbound_id in txn_mmap_get(&txn, INBOUND_BY_BOARD, &color.board_id)
            .context("Failed to list the board's inbound addresses")?
        {
            let Some(mut address) =
                txn_read_one::<InboundAddressRow>(&txn, INBOUND_ADDRESSES, &inbound_id)
                    .context("Failed to read an inbound address")?
            else {
                continue;
            };
            if address.color_id.as_deref() == Some(id) {
                address.color_id = None;
                txn_store_owned(
                    &txn,
                    INBOUND_ADDRESSES,
                    &inbound_id,
                    &address,
                    OverQuota::Allow,
                )
                .context("Failed to clear the preset color")?;
            }
        }
        txn_remove_owned::<ColorRow>(&txn, TASK_COLORS, id)?;
        mmap_remove(&txn, COLORS_BY_BOARD, &color.board_id, id)?;
        txn.commit()?;
        Ok(ColorDeleteOutcome::Deleted)
    }

    // ---- Board templates ----

    /// Returns the built-in templates and those `owner` saved, built-ins first, then by name,
    /// without reading a snapshot.
    pub fn list_templates(&self, owner: &AccountId) -> DbResult<Vec<BoardTemplateRow>> {
        let txn = self.read()?;
        let mut out = txn_templates_of(&txn, BUILT_IN_TEMPLATES)?;
        out.extend(txn_templates_of(&txn, owner.as_str())?);
        out.sort_by(|a, b| {
            b.built_in
                .cmp(&a.built_in)
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(out)
    }

    /// Returns the templates `owner` saved with their snapshots, ordered by name.
    pub fn owned_templates(&self, owner: &AccountId) -> DbResult<Vec<SavedTemplate>> {
        let txn = self
            .read()
            .context("Failed to open a read for the templates")?;
        txn_saved_templates(&txn, owner)
    }

    /// Returns the time entries `account` logged on no task, oldest first.
    pub fn untied_entries(&self, account: &AccountId) -> DbResult<Vec<TimeEntryRow>> {
        let txn = self
            .read()
            .context("Failed to open a read for the time entries")?;
        txn_untied_entries(&txn, account)
    }

    pub fn template(&self, id: &str) -> DbResult<Option<BoardTemplateRow>> {
        read_one(&self.db, TEMPLATES, id)
    }

    /// Returns the column names of the snapshot of template `id`, left to right.
    pub fn template_columns(&self, id: &str) -> DbResult<Vec<String>> {
        let txn = self.read()?;
        let snapshot = txn_template_snapshot(&txn, id)?;
        let mut columns: Vec<(i64, String)> = snapshot
            .as_ref()
            .and_then(|snapshot| snapshot["columns"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|column| {
                let name = column["name"].as_str()?;
                Some((column["position"].as_i64().unwrap_or(0), name.to_owned()))
            })
            .collect();
        columns.sort_by_key(|(position, _)| *position);
        Ok(columns.into_iter().map(|(_, name)| name).collect())
    }

    /// Typed outcome: built-in templates cannot be deleted.
    pub fn delete_template(&self, id: &str) -> DbResult<TemplateDeleteOutcome> {
        let template = match self.template(id)? {
            Some(template) => template,
            None => return Ok(TemplateDeleteOutcome::NotFound),
        };
        if template.built_in {
            return Ok(TemplateDeleteOutcome::RefusedBuiltIn);
        }
        let txn = self.db.begin_write()?;
        if let Some((removed, freed)) = txn_remove_template(&txn, id)?
            && let Some(owner) = &removed.owner_id
        {
            txn_count_usage(&txn, owner, 0, freed)?;
        }
        txn.commit()?;
        Ok(TemplateDeleteOutcome::Deleted)
    }

    /// Captures a board's colors (all, with their config), columns,
    /// swimlanes, and tasks as a reusable template. Returns None when the
    /// board is unknown.
    pub fn save_board_as_template(
        &self,
        owner: &AccountId,
        board_id: &str,
        name: &str,
        description: &str,
    ) -> DbResult<Option<String>> {
        TextCap::TEMPLATE_NAME.check(name)?;
        TextCap::DESCRIPTION.check(description)?;
        if !self.board_exists(board_id)? {
            return Ok(None);
        }
        let snapshot = self.write_template_snapshot(
            board_id,
            &self.board_task_ids(board_id)?,
            (Bound::TemplateRowBytes, MAX_TEMPLATE_ROW_BYTES),
        )?;
        let mut row = BoardTemplateRow {
            id: Uuid::new_v4().to_string(),
            name: name.to_string(),
            description: description.to_string(),
            built_in: false,
            owner_id: Some(owner.as_str().to_string()),
            snapshot_bytes: snapshot.len() as u64,
        };
        let bytes = serde_json::to_vec(&row)?.len() as u64 + row.snapshot_bytes;
        let txn = self.db.begin_write()?;
        txn_refuse_stranded(&txn, owner)?;
        let held = index_in(&txn, TEMPLATES_BY_OWNER, owner.as_str())?.len();
        txn_refuse_over_quota(&txn, owner.as_str(), Quota::TemplatesPerAccount, held + 1)?;
        txn_refuse_over_bytes(&txn, owner.as_str(), bytes, 0)?;
        txn_count_usage(&txn, owner.as_str(), bytes, 0)?;
        txn_store_template(&txn, &mut row, &snapshot)?;
        txn.commit()?;
        Ok(Some(row.id))
    }

    /// Returns the template snapshot of board `board_id` with the tasks `task_ids` names, in that
    /// order, skipping any that are gone. The snapshot is written one task at a time and refused
    /// with [`QuotaExceeded`] once it passes the `limit` bytes of its bound.
    fn write_template_snapshot(
        &self,
        board_id: &str,
        task_ids: &[String],
        limit: (Bound, usize),
    ) -> DbResult<Vec<u8>> {
        let (bound, max) = limit;
        let colors: Vec<serde_json::Value> = self
            .list_colors(board_id)?
            .iter()
            .map(|color| {
                serde_json::json!({
                    "value": color.value,
                    "label": color.label,
                    "description": color.description,
                    "background_hex": color.background_hex,
                    "border_hex": color.border_hex,
                    "light_hex": color.light_hex,
                    "enabled": color.enabled,
                    "is_default": color.is_default,
                    "sort_order": color.sort_order,
                })
            })
            .collect();
        let columns: Vec<serde_json::Value> = self
            .list_columns(board_id)?
            .iter()
            .map(|column| {
                serde_json::json!({
                    "name": column.name,
                    "wip_limit": column.wip_limit,
                    "is_done": column.is_done,
                    "stage": column.stage,
                    "position": column.position,
                })
            })
            .collect();
        let swimlanes: Vec<serde_json::Value> = self
            .list_swimlanes(board_id)?
            .iter()
            .map(|lane| {
                serde_json::json!({
                    "name": lane.name,
                    "position": lane.position,
                })
            })
            .collect();

        // A template keeps task content and layout (columns and swimlanes by name and position), never per-instance state like history or comments
        // Columns are also captured by position, since names can repeat
        let column_order: Vec<ColumnRow> = self.list_columns(board_id)?;
        let column_indexes: HashMap<&str, usize> = column_order
            .iter()
            .enumerate()
            .map(|(index, column)| (column.id.as_str(), index))
            .collect();
        let column_names: HashMap<String, String> = column_order
            .iter()
            .map(|column| (column.id.clone(), column.name.clone()))
            .collect();
        let lane_names: HashMap<String, String> = self
            .list_swimlanes(board_id)?
            .into_iter()
            .map(|lane| (lane.id, lane.name))
            .collect();
        let color_values: HashMap<String, String> = self
            .list_colors(board_id)?
            .into_iter()
            .map(|color| (color.id, color.value))
            .collect();
        let board = self.board(board_id)?;
        let due_time = board
            .as_ref()
            .map(|board| board.due_time().format("%H:%M").to_string());
        let label_settings = board
            .as_ref()
            .map(|board| LabelSettings::from_config(&board.config_json).to_config_value());
        let seats = board
            .as_ref()
            .map(|board| board.seats.clone())
            .unwrap_or_default();

        // The snapshot is written one task at a time and refused once it passes the cap
        let mut snapshot = Vec::new();
        snapshot.extend_from_slice(b"{\"due_time\":");
        serde_json::to_writer(&mut snapshot, &due_time)?;
        snapshot.extend_from_slice(format!(",\"{}\":", CONFIG_KEY).as_bytes());
        serde_json::to_writer(&mut snapshot, &label_settings)?;
        for (key, value) in [
            ("colors", colors),
            ("columns", columns),
            ("swimlanes", swimlanes),
        ] {
            snapshot.extend_from_slice(format!(",\"{key}\":").as_bytes());
            serde_json::to_writer(&mut snapshot, &value)?;
        }
        snapshot.extend_from_slice(b",\"seats\":");
        serde_json::to_writer(&mut snapshot, &seats)?;
        snapshot.extend_from_slice(b",\"tasks\":[");
        let mut wrote_task = false;
        for task_id in task_ids {
            let Some(task) = self.task(task_id)? else {
                continue;
            };
            let subtasks = &task.subtasks;

            // The start column is written by name and position, like the due target column
            let repeat_start = task
                .due_repeat
                .as_ref()
                .and_then(|repeat| repeat.start_column_id.as_deref());
            let repeat = task
                .due_repeat
                .clone()
                .filter(|_| task.due_at.is_some())
                .map(|repeat| RepeatSchedule {
                    start_column_id: None,
                    ..repeat
                });
            let entry = serde_json::json!({
                "name": task.name,
                "description": task.description,
                "size": task.size,
                "color_value": task
                    .color_id
                    .as_deref()
                    .and_then(|id| color_values.get(id)),
                "column": column_names.get(&task.column_id),
                "column_index": column_indexes.get(task.column_id.as_str()),
                "swimlane": task
                    .swimlane_id
                    .as_deref()
                    .and_then(|id| lane_names.get(id)),
                "position": task.position,
                "due_at": task.due_at,
                "due_repeat": repeat,
                "repeat_last_at": task.repeat_last_at,
                "repeat_start": repeat_start
                    .and_then(|id| column_names.get(id)),
                "repeat_start_index": repeat_start
                    .and_then(|id| column_indexes.get(id)),
                "due_target": task
                    .due_target_column_id
                    .as_deref()
                    .and_then(|id| column_names.get(id)),
                "due_target_index": task
                    .due_target_column_id
                    .as_deref()
                    .and_then(|id| column_indexes.get(id)),
                "estimate_hours": task.estimate_hours,
                "subtasks": subtasks,
                "labels": task.labels,
                "kind": task.kind,
                "closed": task.closed,
            });
            if wrote_task {
                snapshot.push(b',');
            }
            serde_json::to_writer(&mut snapshot, &entry)?;
            wrote_task = true;
            refuse_row_past(bound, max, snapshot.len() as u64, 0)?;
        }
        snapshot.extend_from_slice(b"]}");
        refuse_row_past(bound, max, snapshot.len() as u64, 0)?;
        Ok(snapshot)
    }

    /// Builds a new board named `name` for `owner` that copies board `source_id`: its colors,
    /// columns with their limits, swimlanes and due time, and the tasks `tasks` names, all in one
    /// write transaction. Returns `None` when the source is unknown. With `WipCheck::Enforce`
    /// a copy that puts a column over its limit is refused with a [`WipRefused`] error and
    /// writes nothing.
    pub fn copy_board_by(
        &self,
        owner: &AccountId,
        source_id: &str,
        name: &str,
        copy: BoardCopy,
        joining_token: &str,
        actor: Actor<'_>,
    ) -> DbResult<Option<CopiedBoard>> {
        let BoardCopy { tasks, wip } = copy;
        let txn = self.db.begin_write()?;
        if !self.board_exists(source_id)? {
            return Ok(None);
        }
        let mut task_ids = match tasks {
            CopyTasks::None => Vec::new(),
            CopyTasks::Keep => self.board_task_ids(source_id)?,
        };
        let left_out = task_ids.len().saturating_sub(BOARD_COPY_TASK_CAP);
        task_ids.truncate(BOARD_COPY_TASK_CAP);
        let snapshot = self.write_template_snapshot(
            source_id,
            &task_ids,
            (Bound::BoardCopyBytes, MAX_BOARD_COPY_BYTES),
        )?;
        let snapshot: serde_json::Value = serde_json::from_slice(&snapshot)?;
        let board_id = Self::build_from_template(
            &txn,
            owner,
            &snapshot,
            name,
            joining_token,
            OverQuota::Refuse,
            actor,
        )?;
        let held = txn_board_task_count(&txn, &board_id)?;
        txn_refuse_board_over_quota(&txn, &board_id, Quota::TasksPerBoard, held)?;
        if wip == WipCheck::Enforce
            && let Some(refusal) = txn_board_over_wip(&txn, &board_id)?
        {
            return Err(refusal.into());
        }
        txn.commit()?;
        Ok(Some(CopiedBoard {
            id: board_id,
            left_out,
        }))
    }

    /// Builds a new board for `owner` from a template snapshot: board row, its colors,
    /// columns, swimlanes, and captured tasks, all in one write transaction.
    /// Returns the new board id, or None when the template is unknown.
    pub fn apply_template(
        &self,
        owner: &AccountId,
        template_id: &str,
        new_board_name: &str,
    ) -> DbResult<Option<String>> {
        self.apply_template_by(
            owner,
            template_id,
            new_board_name,
            "",
            WipCheck::Force,
            Actor::SYSTEM,
        )
    }

    /// [`Db::apply_template`], with the new board joining the set of the API token
    /// `joining_token`, or of none when the string is empty. With `WipCheck::Enforce` a
    /// template whose tasks leave a column over its limit is refused with a [`WipRefused`]
    /// error and writes nothing.
    pub fn apply_template_by(
        &self,
        owner: &AccountId,
        template_id: &str,
        new_board_name: &str,
        joining_token: &str,
        wip: WipCheck,
        actor: Actor<'_>,
    ) -> DbResult<Option<String>> {
        let txn = self.db.begin_write()?;
        let Some(snapshot) = txn_template_snapshot(&txn, template_id)? else {
            return Ok(None);
        };
        let board_id = Self::build_from_template(
            &txn,
            owner,
            &snapshot,
            new_board_name,
            joining_token,
            OverQuota::Refuse,
            actor,
        )?;
        let held = txn_board_task_count(&txn, &board_id)?;
        txn_refuse_board_over_quota(&txn, &board_id, Quota::TasksPerBoard, held)?;
        if wip == WipCheck::Enforce
            && let Some(refusal) = txn_board_over_wip(&txn, &board_id)?
        {
            return Err(refusal.into());
        }
        txn.commit()?;
        Ok(Some(board_id))
    }

    /// Builds a board named `name` for `owner` from a template's `snapshot` inside an open write
    /// transaction, and returns its id.
    fn build_from_template(
        txn: &WriteTxn<'_>,
        owner: &AccountId,
        snapshot: &serde_json::Value,
        name: &str,
        joining_token: &str,
        over: OverQuota,
        actor: Actor<'_>,
    ) -> DbResult<String> {
        let board_id = txn_insert_board(txn, owner, name, joining_token, over)?;

        // The board's "Due date time" travels with the template
        if let Some(due_time) = snapshot
            .get("due_time")
            .and_then(|value| value.as_str())
            .filter(|raw| parse_due_time(raw).is_some())
        {
            let mut updates = serde_json::Map::new();
            updates.insert("due_time".to_string(), due_time.into());
            txn_merge_board_config(txn, &board_id, updates)?;
        }

        if let Some(settings) = snapshot
            .get(CONFIG_KEY)
            .and_then(|value| serde_json::from_value::<LabelSettings>(value.clone()).ok())
        {
            let mut updates = serde_json::Map::new();
            updates.insert(CONFIG_KEY.to_string(), settings.to_config_value());
            txn_merge_board_config(txn, &board_id, updates)?;
        }

        if let Some(seats) = snapshot
            .get("seats")
            .and_then(|value| serde_json::from_value::<Vec<SeatSlot>>(value.clone()).ok())
            .and_then(|seats| SeatSlot::normalize_all(seats).ok())
            && let Some(mut board) = txn_read_one::<BoardRow>(txn, BOARDS, &board_id)?
        {
            board.seats = seats;
            txn_store_board(txn, &board, over)?;
        }

        if let Some(colors) = snapshot.get("colors").and_then(|value| value.as_array()) {
            let mut colors: Vec<&serde_json::Value> = colors.iter().collect();
            colors.sort_by_key(|color| {
                color
                    .get("sort_order")
                    .and_then(|value| value.as_i64())
                    .unwrap_or(0)
            });
            for color in colors {
                let value = color
                    .get("value")
                    .and_then(|value| value.as_str())
                    .unwrap_or("yellow");
                let hex = color
                    .get("background_hex")
                    .and_then(|value| value.as_str())
                    .filter(|hex| is_custom_color(value) && normalize_hex(hex).is_some());
                if hex.is_none() && standard_color(value).is_none() {
                    continue;
                }
                txn_insert_color(
                    txn,
                    &board_id,
                    NewColor {
                        value,
                        hex,
                        label: color
                            .get("label")
                            .and_then(|value| value.as_str())
                            .unwrap_or(value),
                        description: color
                            .get("description")
                            .and_then(|value| value.as_str())
                            .unwrap_or(""),
                        enabled: color
                            .get("enabled")
                            .and_then(|value| value.as_bool())
                            .unwrap_or(true),
                        is_default: color
                            .get("is_default")
                            .and_then(|value| value.as_bool())
                            .unwrap_or(false),
                        sort_order: color
                            .get("sort_order")
                            .and_then(|value| value.as_i64())
                            .unwrap_or(0),
                    },
                    over,
                )?;
            }
        }
        if let Some(columns) = snapshot.get("columns").and_then(|value| value.as_array()) {
            let mut columns: Vec<&serde_json::Value> = columns.iter().collect();
            columns.sort_by_key(|column| {
                column
                    .get("position")
                    .and_then(|value| value.as_i64())
                    .unwrap_or(0)
            });
            for column in columns {
                let name = column
                    .get("name")
                    .and_then(|value| value.as_str())
                    .unwrap_or("To-do");
                let stage = match column.get("stage") {
                    Some(stored) => serde_json::from_value(stored.clone()).ok().flatten(),
                    None => ColumnStage::from_legacy_name(name),
                };
                txn_insert_column(
                    txn,
                    &board_id,
                    name,
                    column.get("wip_limit").and_then(|value| value.as_i64()),
                    column
                        .get("is_done")
                        .and_then(|value| value.as_bool())
                        .unwrap_or(false),
                    stage,
                    over,
                )?;
            }
        }
        if let Some(lanes) = snapshot.get("swimlanes").and_then(|value| value.as_array()) {
            let mut lanes: Vec<&serde_json::Value> = lanes.iter().collect();
            lanes.sort_by_key(|lane| {
                lane.get("position")
                    .and_then(|value| value.as_i64())
                    .unwrap_or(0)
            });
            for lane in lanes {
                txn_insert_swimlane(
                    txn,
                    &board_id,
                    lane.get("name")
                        .and_then(|value| value.as_str())
                        .unwrap_or("Swimlane"),
                    over,
                )?;
            }
        }

        // Snapshots that carry no colors (hand-edited templates) still get
        // the standard palette, and every board keeps exactly one default.
        txn_ensure_board_colors(txn, &board_id)?;
        txn_ensure_single_default(txn, &board_id)?;
        Self::apply_template_tasks(txn, &board_id, snapshot, over, actor)?;
        Ok(board_id)
    }

    /// Restores tasks captured in a template snapshot onto a freshly built board. Columns,
    /// swimlanes, and colors are resolved by name/value (ids differ per board), and unmapped values
    /// fall back gracefully. Timer stats are not part of a template, so new tasks start fresh and
    /// those in a done column are complete as of now.
    fn apply_template_tasks(
        txn: &WriteTxn<'_>,
        board_id: &str,
        snapshot: &serde_json::Value,
        over: OverQuota,
        actor: Actor<'_>,
    ) -> DbResult<()> {
        let tasks = match snapshot.get("tasks").and_then(|value| value.as_array()) {
            Some(tasks) if !tasks.is_empty() => tasks,
            _ => return Ok(()),
        };
        let mut columns: Vec<ColumnRow> =
            txn_indexed_rows(txn, COLUMNS_BY_BOARD, board_id, COLUMNS)?;
        columns.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
        let fallback_column: Option<String> = columns.first().map(|column| column.id.clone());
        let done_columns: Vec<String> = columns
            .iter()
            .filter(|column| column.is_done)
            .map(|column| column.id.clone())
            .collect();

        // The snapshot's column order is the new board's order. A template without indexes resolves
        // by name, first column winning.
        let ordered_ids: Vec<String> = columns.iter().map(|column| column.id.clone()).collect();
        let mut column_ids: HashMap<String, String> = HashMap::new();
        for column in columns {
            column_ids.entry(column.name).or_insert(column.id);
        }
        let resolve_column = |task: &serde_json::Value, name_key: &str, index_key: &str| {
            let by_index = task
                .get(index_key)
                .and_then(|value| value.as_u64())
                .and_then(|index| ordered_ids.get(index as usize));
            by_index.cloned().or_else(|| {
                task.get(name_key)
                    .and_then(|value| value.as_str())
                    .and_then(|name| column_ids.get(name).cloned())
            })
        };
        let mut lanes: Vec<SwimlaneRow> =
            txn_indexed_rows(txn, SWIMLANES_BY_BOARD, board_id, SWIMLANES)?;
        lanes.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
        let lane_ids: HashMap<String, String> =
            lanes.into_iter().map(|lane| (lane.name, lane.id)).collect();
        let color_ids: HashMap<String, String> = txn_board_colors(txn, board_id)?
            .into_iter()
            .map(|color| (color.value, color.id))
            .collect();
        let seats: Vec<Seat> = txn_read_one::<BoardRow>(txn, BOARDS, board_id)?
            .map(|board| board.seats.iter().map(Seat::open).collect())
            .unwrap_or_default();
        for task in tasks {
            let column_id =
                resolve_column(task, "column", "column_index").or_else(|| fallback_column.clone());
            let column_id = match column_id {
                Some(id) => id,
                None => continue,
            };
            let swimlane_id = task
                .get("swimlane")
                .and_then(|value| value.as_str())
                .and_then(|name| lane_ids.get(name).cloned());
            let color_id = task
                .get("color_value")
                .and_then(|value| value.as_str())
                .and_then(|value| color_ids.get(value).cloned());
            let due_at = task
                .get("due_at")
                .and_then(|value| value.as_str())
                .map(str::to_string);

            // The target column is resolved by name on the new board
            let due_target =
                resolve_column(task, "due_target", "due_target_index").filter(|_| due_at.is_some());

            // A repeat needs a due date and older snapshots may lack one
            let due_repeat = task
                .get("due_repeat")
                .and_then(|value| repeat_or_legacy(value).ok().flatten())
                .and_then(|repeat| repeat.checked().ok())
                .filter(|_| due_at.is_some())
                .map(|repeat| RepeatSchedule {
                    start_column_id: resolve_column(task, "repeat_start", "repeat_start_index"),
                    ..repeat
                });
            let repeat_last_at = task
                .get("repeat_last_at")
                .and_then(|value| value.as_str())
                .map(str::to_string)
                .filter(|_| due_repeat.is_some());
            let id = Uuid::new_v4().to_string();
            let now = Utc::now().to_rfc3339();
            let row = TaskRow {
                id: id.clone(),
                column_id: column_id.clone(),
                swimlane_id,
                name: task
                    .get("name")
                    .and_then(|value| value.as_str())
                    .unwrap_or("Task")
                    .to_string(),
                description: task
                    .get("description")
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .to_string(),
                size: task
                    .get("size")
                    .and_then(|value| value.as_i64())
                    .unwrap_or(1),
                position: task
                    .get("position")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(0.0),
                created_at: now.clone(),
                completed_at: done_columns.contains(&column_id).then(|| now.clone()),
                total_minutes: 0,
                pomodori_completed: 0,
                interruptions: 0,
                color_id,
                subtasks: task
                    .get("subtasks")
                    .and_then(|value| serde_json::from_value::<Vec<Subtask>>(value.clone()).ok())
                    .unwrap_or_default(),
                grouping_date: None,
                timeline_start: None,
                timeline_end: None,
                watched: false,
                labels: task
                    .get("labels")
                    .and_then(|value| serde_json::from_value::<Vec<String>>(value.clone()).ok())
                    .unwrap_or_default(),
                due_at,
                due_repeat,
                due_done: false,
                due_target_column_id: due_target,
                estimate_hours: task.get("estimate_hours").and_then(|v| v.as_f64()),
                points: None,
                number: None,
                column_entered_at: Some(now.clone()),
                comments: Vec::new(),
                attachments: Vec::new(),
                cover_id: None,
                kind: task
                    .get("kind")
                    .and_then(|value| serde_json::from_value(value.clone()).ok())
                    .unwrap_or_default(),
                closed: task
                    .get("closed")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or_default(),
                history: Vec::new(),
                updated_at: Some(now),
                metadata: None,
                links: Vec::new(),
                claim_fence: 0,
                owner: None,
                seats: seats.clone(),
                fields: serde_json::Map::new(),
                repeat_last_at,
                by_mail: false,
            };
            txn_store_task(txn, &mut txn.open_table(TASKS)?, &row, over, actor)?;
            mmap_insert(txn, TASKS_BY_COLUMN, &column_id, &id)?;
        }
        Ok(())
    }

    // ---- Tasks ----

    pub fn task(&self, id: &str) -> DbResult<Option<TaskRow>> {
        read_one(&self.db, TASKS, id)
    }

    /// All tasks (id + name), for the time-dialog task autocomplete.
    pub fn all_tasks(&self) -> DbResult<Vec<TaskRow>> {
        let txn = self.db.begin_read()?;
        let tbl = txn.open_table(TASKS)?;
        let mut out: Vec<TaskRow> = Vec::new();
        for item in tbl.iter()? {
            let (_, value) = item?;
            out.push(serde_json::from_slice(value.value())?);
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    pub fn entry(&self, id: &str) -> DbResult<Option<TimeEntryRow>> {
        read_one(&self.db, TIME_ENTRIES, id)
    }

    pub fn task_total_minutes(&self, task_id: &str) -> DbResult<i64> {
        let mut total = 0;
        for entry_id in mmap_get(&self.db, ENTRIES_BY_TASK, task_id)? {
            if let Some(entry) = self.entry(&entry_id)? {
                total += entry.minutes;
            }
        }
        Ok(total)
    }

    /// Returns the minutes `account` logged on a task.
    pub fn task_minutes_of(&self, account: &AccountId, task_id: &str) -> DbResult<i64> {
        let mut total = 0;
        for entry_id in mmap_get(&self.db, ENTRIES_BY_TASK, task_id)? {
            if let Some(entry) = self.entry(&entry_id)?
                && entry.account_id == account.as_str()
            {
                total += entry.minutes;
            }
        }
        Ok(total)
    }

    /// One task with its total logged minutes filled in.
    pub fn task_with_minutes(&self, id: &str) -> DbResult<Option<TaskRow>> {
        match self.task(id)? {
            Some(mut task) => {
                task.total_minutes = self.task_total_minutes(id)?;
                Ok(Some(task))
            }
            None => Ok(None),
        }
    }

    /// Creates a task appended at the end of its cell; returns its id.
    /// `color_id` selects the task's color (validated by the caller; one
    /// deleted since fails with [`UNKNOWN_COLOR`]); None keeps the legacy
    /// size-based coloring. Also backfills the board's color palette for
    /// boards created before colors existed.
    pub fn create_task(
        &self,
        column_id: &str,
        swimlane_id: Option<&str>,
        name: &str,
        size: i64,
        color_id: Option<&str>,
    ) -> DbResult<String> {
        self.create_task_placed(
            column_id,
            swimlane_id,
            name,
            size,
            color_id,
            NewTaskPlacement::Bottom,
        )
    }

    /// Creates a task at the top or bottom of its cell; returns its id.
    ///
    /// Otherwise the same as [`Db::create_task`].
    pub fn create_task_placed(
        &self,
        column_id: &str,
        swimlane_id: Option<&str>,
        name: &str,
        size: i64,
        color_id: Option<&str>,
        placement: NewTaskPlacement,
    ) -> DbResult<String> {
        self.insert_task(
            Self::new_task_row(column_id, swimlane_id, name, size, color_id),
            placement,
        )
    }

    /// Returns a new, unsaved task row for [`Db::insert_task`], stamped now.
    #[must_use]
    pub fn new_task_row(
        column_id: &str,
        swimlane_id: Option<&str>,
        name: &str,
        size: i64,
        color_id: Option<&str>,
    ) -> TaskRow {
        let now = Utc::now().to_rfc3339();
        TaskRow {
            id: Uuid::new_v4().to_string(),
            column_id: column_id.to_string(),
            swimlane_id: swimlane_id.map(str::to_string),
            name: name.to_string(),
            description: String::new(),
            size,
            position: 0.0,
            created_at: now.clone(),
            completed_at: None,
            total_minutes: 0,
            pomodori_completed: 0,
            interruptions: 0,
            color_id: color_id.map(str::to_string),
            subtasks: Vec::new(),
            grouping_date: None,
            timeline_start: None,
            timeline_end: None,
            watched: false,
            labels: Vec::new(),
            due_at: None,
            due_repeat: None,
            due_done: false,
            due_target_column_id: None,
            estimate_hours: None,
            points: None,
            number: None,
            column_entered_at: Some(now.clone()),
            comments: Vec::new(),
            attachments: Vec::new(),
            cover_id: None,
            kind: TaskKind::Task,
            closed: false,
            history: Vec::new(),
            updated_at: Some(now),
            metadata: None,
            links: Vec::new(),
            claim_fence: 0,
            owner: None,
            seats: Vec::new(),
            fields: serde_json::Map::new(),
            repeat_last_at: None,
            by_mail: false,
        }
    }

    /// Stores a prepared task row at the top or bottom of its cell in one
    /// write, as the server's own change; returns its id. A `color_id` deleted since fails with
    /// [`UNKNOWN_COLOR`]. Also backfills the board's color palette for
    /// boards created before colors existed.
    pub fn insert_task(&self, row: TaskRow, placement: NewTaskPlacement) -> DbResult<String> {
        Ok(self
            .insert_task_checked(row, placement, Actor::SYSTEM, WipCheck::Force)?
            .unwrap_or_else(|_| unreachable!("a row without fields always passes"))
            .id)
    }

    /// [`Db::insert_task`], checking the row's field values against the
    /// board's field definitions as stored in the same transaction.
    /// Returns `Err` with a message naming the key, writing nothing, when
    /// one no longer fits.
    /// With `WipCheck::Enforce` a task into a column or limit group already at its limit fails
    /// with a [`WipRefused`] error and writes nothing, unless the board's limit mode is `warn`:
    /// then it is stored and [`TaskCreated::over`] names the limit.
    pub fn insert_task_checked(
        &self,
        row: TaskRow,
        placement: NewTaskPlacement,
        actor: Actor<'_>,
        wip: WipCheck,
    ) -> DbResult<Result<TaskCreated, String>> {
        let txn = self.db.begin_write()?;
        let created = Self::txn_insert_task(&txn, row, placement, actor, wip)?;
        if created.is_ok() {
            txn.commit()?;
        }
        Ok(created)
    }

    /// Stores every row of `rows` in one write transaction, each as [`Db::insert_task_checked`]
    /// does with [`WipCheck::Force`], and returns the new tasks in the order of `rows`. A refusal,
    /// such as the board's task quota, or an `Err` for one row writes none of them.
    pub fn insert_tasks_checked(
        &self,
        rows: Vec<TaskRow>,
        placement: NewTaskPlacement,
        actor: Actor<'_>,
    ) -> DbResult<Result<Vec<TaskCreated>, String>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to start the import write")?;
        let mut created = Vec::with_capacity(rows.len());
        for row in rows {
            match Self::txn_insert_task(&txn, row, placement, actor, WipCheck::Force)
                .context("Failed to store an imported task")?
            {
                Ok(task) => created.push(task),
                Err(message) => return Ok(Err(message)),
            }
        }
        txn.commit().context("Failed to commit the import")?;
        Ok(Ok(created))
    }

    /// Stores a new task in `txn` as [`Db::insert_task_checked`] does, leaving the commit to the
    /// caller. Nothing is stored when the result is `Err`.
    fn txn_insert_task(
        txn: &WriteTxn<'_>,
        mut row: TaskRow,
        placement: NewTaskPlacement,
        actor: Actor<'_>,
        wip: WipCheck,
    ) -> DbResult<Result<TaskCreated, String>> {
        let mut over = None;
        if let Some(column) = txn_read_one::<ColumnRow>(txn, COLUMNS, &row.column_id)? {
            let held = txn_board_task_count(txn, &column.board_id)?;
            txn_refuse_board_over_quota(txn, &column.board_id, Quota::TasksPerBoard, held + 1)?;
            if wip == WipCheck::Enforce
                && let Some(refusal) = txn_wip_refusal(txn, &row, &column, None)?
            {
                if txn_limit_mode(txn, &column.board_id)? == LimitMode::Refuse {
                    return Err(refusal.into());
                }
                over = Some(refusal);
            }
            txn_ensure_board_colors(txn, &column.board_id)?;
            if row.seats.is_empty()
                && let Some(board) = txn_read_one::<BoardRow>(txn, BOARDS, &column.board_id)?
            {
                row.seats = board.seats.iter().map(Seat::open).collect();
            }
            if row.number.is_none() {
                row.number = txn_take_task_number(txn, &column.board_id)?;
            }

            // A task created in a done column is complete from the start
            if column.is_done && row.is_work() && row.completed_at.is_none() {
                let added = row.column_entered_at.clone();
                row.completed_at = Some(added.unwrap_or_else(|| Utc::now().to_rfc3339()));
            }
        }
        if let Some(color_id) = &row.color_id
            && txn_read_one::<ColorRow>(txn, TASK_COLORS, color_id)?.is_none()
        {
            return Err(UNKNOWN_COLOR.into());
        }
        {
            if !row.fields.is_empty() {
                let board_id = column_board_in(txn, &row.column_id)?;
                let defs = match &board_id {
                    Some(board_id) => board_fields_in(txn, board_id)?,
                    None => Vec::new(),
                };
                for (key, value) in &row.fields {
                    let Some(def) = defs.iter().find(|def| def.key == *key) else {
                        return Ok(Err(format!("unknown field \"{key}\"")));
                    };
                    if let Err(why) = def.check_value(value) {
                        return Ok(Err(format!("field \"{key}\": {why}")));
                    }
                }
            }

            // The cell is read inside the transaction so two creates
            // cannot take the same position.
            let cell = txn_mmap_get(txn, TASKS_BY_COLUMN, &row.column_id)?;
            let tasks = txn.open_table(TASKS)?;
            let mut bounds: Option<(f64, f64)> = None;
            for task_id in &cell {
                if let Some(task) = task_in(&tasks, task_id)?
                    && task.swimlane_id == row.swimlane_id
                {
                    let p = task.position;
                    bounds = Some(bounds.map_or((p, p), |(lo, hi)| (lo.min(p), hi.max(p))));
                }
            }
            row.position = match (bounds, placement) {
                (None, _) => 0.0,
                (Some((lo, _)), NewTaskPlacement::Top) => lo - 1.0,
                (Some((_, hi)), NewTaskPlacement::Bottom) => hi + 1.0,
            };
        }
        txn_store_task(
            txn,
            &mut txn.open_table(TASKS)?,
            &row,
            OverQuota::Refuse,
            actor,
        )?;
        mmap_insert(txn, TASKS_BY_COLUMN, &row.column_id, &row.id)?;
        Ok(Ok(TaskCreated { id: row.id, over }))
    }

    /// Patches a task's name/description/size/color. `color_id` is
    /// double-optional: None leaves it alone, Some(None) clears it,
    /// Some(Some(id)) assigns it. Returns false when unknown.
    pub fn update_task(
        &self,
        id: &str,
        name: Option<&str>,
        description: Option<&str>,
        size: Option<i64>,
        color_id: Option<Option<&str>>,
    ) -> DbResult<bool> {
        mutate_task_by(&self.db, id, Actor::SYSTEM, |task| {
            if let Some(name) = name {
                task.name = name.to_string();
            }
            if let Some(description) = description {
                task.description = description.to_string();
            }
            if let Some(size) = size {
                task.size = size;
            }
            match color_id {
                Some(Some(color_id)) => task.color_id = Some(color_id.to_string()),
                Some(None) => task.color_id = None,
                None => {}
            }
        })
    }

    /// All registered users, ordered by username. In the single-admin
    /// model this is the board-member roster (KanbanFlow parity).
    pub fn list_users(&self) -> DbResult<Vec<UserRow>> {
        let txn = self.db.begin_read()?;
        let tbl = txn.open_table(USERS)?;
        let mut out: Vec<UserRow> = Vec::new();
        for item in tbl.iter()? {
            let (_, value) = item?;
            out.push(serde_json::from_slice(value.value())?);
        }
        out.sort_by(|a, b| a.username.cmp(&b.username));
        Ok(out)
    }

    /// Appends a subtask to a task. Returns the new subtask, or None when
    /// the task does not exist.
    pub fn add_subtask(&self, task_id: &str, name: &str) -> DbResult<Option<Subtask>> {
        let sub = Subtask {
            id: Uuid::new_v4().to_string(),
            name: name.to_string(),
            done: false,
            due_at: None,
            ai: false,
        };
        let added = sub.clone();
        let found = mutate_task(&self.db, task_id, |task| {
            task.subtasks.push(sub.clone());
        })?;
        Ok(found.then_some(added))
    }

    /// Updates a subtask's name and/or done flag. Returns false when the
    /// task or subtask does not exist.
    pub fn update_subtask(
        &self,
        task_id: &str,
        sub_id: &str,
        name: Option<&str>,
        done: Option<bool>,
    ) -> DbResult<bool> {
        // An unknown subtask writes nothing
        let touched = self.apply_task_change(task_id, Actor::SYSTEM, |task| {
            let Some(sub) = task.subtasks.iter_mut().find(|s| s.id == sub_id) else {
                return (false, false);
            };
            if let Some(name) = name {
                sub.name = name.to_string();
            }
            if let Some(done) = done {
                sub.done = done;
            }
            (true, true)
        })?;
        Ok(touched == Some(true))
    }

    /// Removes a subtask. Returns false when the task or subtask does not exist.
    pub fn remove_subtask(&self, task_id: &str, sub_id: &str) -> DbResult<bool> {
        // An unknown subtask writes nothing
        let removed = self.apply_task_change(task_id, Actor::SYSTEM, |task| {
            let before = task.subtasks.len();
            task.subtasks.retain(|s| s.id != sub_id);
            let removed = task.subtasks.len() != before;
            (removed, removed)
        })?;
        Ok(removed == Some(true))
    }

    /// Reorders a task's subtasks to the given id sequence. Ids in `order`
    /// that exist take the given positions; any current subtasks not
    /// mentioned are appended in their original relative order so a partial
    /// list can never silently drop subtasks. Returns false when the task
    /// does not exist.
    pub fn reorder_subtasks(&self, task_id: &str, order: &[String]) -> DbResult<bool> {
        mutate_task(&self.db, task_id, |task| {
            let mut ordered: Vec<Subtask> = Vec::with_capacity(task.subtasks.len());
            for id in order {
                if let Some(pos) = task.subtasks.iter().position(|s| &s.id == id) {
                    ordered.push(task.subtasks[pos].clone());
                }
            }
            for sub in task.subtasks.iter() {
                if !ordered.iter().any(|s| s.id == sub.id) {
                    ordered.push(sub.clone());
                }
            }
            task.subtasks = ordered;
        })
    }

    /// Sets (Some) or clears (None) a task's grouping-date override.
    pub fn set_grouping_date(&self, task_id: &str, date: Option<&str>) -> DbResult<bool> {
        let date = date.map(str::to_string);
        mutate_task(&self.db, task_id, |task| {
            task.grouping_date = date.clone();
        })
    }

    /// Sets a task's watch flag (KanbanFlow parity: "Watch" in the task
    /// More menu). Returns false when the task does not exist.
    pub fn set_task_watched(&self, task_id: &str, watched: bool) -> DbResult<bool> {
        mutate_task(&self.db, task_id, |task| {
            task.watched = watched;
        })
    }

    /// Replaces a task's labels (KanbanFlow parity). Labels are trimmed,
    /// empties dropped, duplicates removed, order kept. Returns false when
    /// the task does not exist. Labels that add [`NEEDS_HUMAN_LABEL`] to a task without it hand the
    /// task to the owner as [`post_question`](Self::post_question) does, in the same write, with
    /// one labels event. Labels that keep an existing one leave the claim alone.
    pub fn set_task_labels(&self, task_id: &str, labels: &[String]) -> DbResult<bool> {
        let clean = clean_labels(labels);
        mutate_task_by(&self.db, task_id, Actor::SYSTEM, |task| {
            let before = task.labels.clone();
            let adds_needs_human = !before.iter().any(|label| label == NEEDS_HUMAN_LABEL)
                && clean.iter().any(|label| label == NEEDS_HUMAN_LABEL);
            task.labels = clean.clone();
            if adds_needs_human {
                release_for_owner(task);
                let (detail, change) = labels_event(&before, &task.labels);
                push_change_event(
                    task,
                    HistoryKind::LabelsUpdated,
                    detail,
                    Actor::SYSTEM,
                    change,
                );
            }
        })
    }

    /// Sets (or clears, with None) a task's hour-based time estimate. Hours must already be
    /// validated by the caller (`normalize_estimate_hours`), and values are rounded to two decimals
    /// to avoid float noise.
    pub fn set_task_estimate(&self, task_id: &str, hours: Option<f64>) -> DbResult<bool> {
        let hours = hours.map(round_estimate);
        mutate_task(&self.db, task_id, |task| {
            task.estimate_hours = hours;
        })
    }

    /// Appends a comment and its history event in one write. With a
    /// `fence`, a live owner lease holding another fence refuses the write.
    pub fn add_comment(
        &self,
        task_id: &str,
        new: NewComment<'_>,
        actor: Actor<'_>,
        fence: Option<u64>,
    ) -> DbResult<FencedWrite<TaskComment>> {
        let comment = TaskComment {
            id: Uuid::new_v4().to_string(),
            author: new.author.to_string(),
            body: new.body.to_string(),
            created_at: Utc::now().to_rfc3339(),
            actor_kind: new.actor_kind,
            token_name: new.token_name.map(str::to_string),
            token_id: new.token_id.filter(|id| !id.is_empty()).map(str::to_string),
            account_id: new.account_id.map(str::to_string),
            edited_at: None,
            kind: new.kind.map(str::to_string),
            reactions: Vec::new(),
            question: None,
            proposal: new.proposal.cloned(),
            parent_token: actor.parent_token.cloned(),
            stamp: actor.role_stamp(),
        };
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the comment write")?;
        let owner = task_owner_in(&txn, task_id).context("Failed to read the task owner")?;
        {
            let mut tbl = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            let Some(mut task) = task_in(&tbl, task_id).context("Failed to read the task")? else {
                return Ok(FencedWrite::NotFound);
            };
            if !task.fence_allows(fence) {
                return Ok(FencedWrite::StaleFence);
            }
            if let Some(owner) = &owner {
                let after = task.comments.len() + 1;
                txn_refuse_over_quota(&txn, owner, Quota::CommentsPerTask, after)?;
            }
            task.comments.push(comment.clone());
            if new.actor_kind == ActorKind::User {
                task.watched = true;
            }
            let detail = format!("{} added a comment", new.author);
            push_event(&mut task, HistoryKind::CommentAdded, detail, actor);
            task.updated_at = Some(Utc::now().to_rfc3339());
            txn_store_task(&txn, &mut tbl, &task, OverQuota::Refuse, actor)?;
        }
        txn.commit().context("Failed to commit the comment")?;
        Ok(FencedWrite::Written(comment))
    }

    /// Appends a question comment and, when the question asks the owner, adds the
    /// [`NEEDS_HUMAN_LABEL`] label, and with `to` moves the task to the `blocked` column, with
    /// the comment, label and move events, in one write. A question for anyone else adds no
    /// label and ignores `to`. A write with no `to` keeps the task in its column and position.
    /// The move applies the open-children refusal for an epic and the target's WIP limit as any
    /// move does, and a refusal writes nothing. A live owner lease holding another fence than
    /// `guard.fence` refuses the write, and `guard.owner_last` refuses it unless the newest
    /// comment is the owner's.
    pub fn post_question(
        &self,
        task_id: &str,
        new: NewComment<'_>,
        question: CommentQuestion,
        to: Option<QuestionMove<'_>>,
        guard: QuestionGuard,
        actor: Actor<'_>,
    ) -> DbResult<QuestionWrite> {
        let for_owner = question.for_owner();
        let to = to.filter(|_| for_owner);
        let comment = TaskComment {
            id: Uuid::new_v4().to_string(),
            author: new.author.to_string(),
            body: new.body.to_string(),
            created_at: Utc::now().to_rfc3339(),
            actor_kind: new.actor_kind,
            token_name: new.token_name.map(str::to_string),
            token_id: new.token_id.filter(|id| !id.is_empty()).map(str::to_string),
            account_id: new.account_id.map(str::to_string),
            edited_at: None,
            kind: Some(QUESTION_KIND.to_string()),
            reactions: Vec::new(),
            parent_token: actor.parent_token.cloned(),
            stamp: actor.role_stamp(),
            question: Some(question),
            proposal: None,
        };
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the question write")?;
        let owner = task_owner_in(&txn, task_id).context("Failed to read the task owner")?;
        {
            let mut tbl = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            let Some(mut task) = task_in(&tbl, task_id).context("Failed to read the task")? else {
                return Ok(QuestionWrite::NotFound);
            };
            if !task.fence_allows(guard.fence) {
                return Ok(QuestionWrite::StaleFence);
            }
            if guard.owner_last
                && !task
                    .comments
                    .last()
                    .zip(owner.as_deref())
                    .is_some_and(|(newest, owner_id)| {
                        newest.session_by_owner(guard.single_mode, owner_id)
                    })
            {
                return Ok(QuestionWrite::Locked);
            }
            if let Some(owner) = &owner {
                let after = task.comments.len() + 1;
                txn_refuse_over_quota(&txn, owner, Quota::CommentsPerTask, after)?;
            }
            task.comments.push(comment.clone());
            if new.actor_kind == ActorKind::User {
                task.watched = true;
            }
            let detail = format!("{} asked a question", new.author);
            push_event(&mut task, HistoryKind::CommentAdded, detail, actor);
            if for_owner {
                add_needs_human(&mut task, actor);
            }
            task.updated_at = Some(Utc::now().to_rfc3339());
            txn_store_task(&txn, &mut tbl, &task, OverQuota::Refuse, actor)?;
        }
        let Some(to) = to else {
            txn.commit().context("Failed to commit the question")?;
            return Ok(QuestionWrite::Done(Box::new(comment)));
        };
        let moved = Self::move_for_question(&txn, task_id, to, actor)?;
        if moved.moved()
            && let Some(mut task) = txn_read_one::<TaskRow>(&txn, TASKS, task_id)
                .context("Failed to read the moved task")?
            && !task.labels.iter().any(|label| label == NEEDS_HUMAN_LABEL)
        {
            add_needs_human(&mut task, actor);
            let mut tbl = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            txn_store_task(&txn, &mut tbl, &task, OverQuota::Allow, actor)
                .context("Failed to store the needs-human label")?;
        }
        QuestionWrite::commit_if_moved(txn, moved, comment)
    }

    /// Appends a `blocked` comment holding the reason, adds the label of `tier` and removes the
    /// label of the other tier, with the comment and label events, in one write. The task's
    /// column stays. With a `fence`, a live owner lease holding another fence refuses the write.
    pub fn escalate_task(
        &self,
        task_id: &str,
        new: NewComment<'_>,
        tier: EscalationTier,
        actor: Actor<'_>,
        fence: Option<u64>,
    ) -> DbResult<FencedWrite<TaskComment>> {
        let comment = TaskComment {
            id: Uuid::new_v4().to_string(),
            author: new.author.to_string(),
            body: new.body.to_string(),
            created_at: Utc::now().to_rfc3339(),
            actor_kind: new.actor_kind,
            token_name: new.token_name.map(str::to_string),
            token_id: new.token_id.filter(|id| !id.is_empty()).map(str::to_string),
            account_id: new.account_id.map(str::to_string),
            edited_at: None,
            kind: Some(BLOCKED_KIND.to_string()),
            reactions: Vec::new(),
            question: None,
            proposal: None,
            parent_token: actor.parent_token.cloned(),
            stamp: actor.role_stamp(),
        };
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the escalation write")?;
        let owner = task_owner_in(&txn, task_id).context("Failed to read the task owner")?;
        {
            let mut tbl = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            let Some(mut task) = task_in(&tbl, task_id).context("Failed to read the task")? else {
                return Ok(FencedWrite::NotFound);
            };
            if !task.fence_allows(fence) {
                return Ok(FencedWrite::StaleFence);
            }
            if let Some(owner) = &owner {
                let after = task.comments.len() + 1;
                txn_refuse_over_quota(&txn, owner, Quota::CommentsPerTask, after)?;
            }
            task.comments.push(comment.clone());
            let detail = format!("{} escalated the card", new.author);
            push_event(&mut task, HistoryKind::CommentAdded, detail, actor);
            set_tier_label(&mut task, tier, actor);
            task.updated_at = Some(Utc::now().to_rfc3339());
            txn_store_task(&txn, &mut tbl, &task, OverQuota::Refuse, actor)?;
        }
        txn.commit().context("Failed to commit the escalation")?;
        Ok(FencedWrite::Written(comment))
    }

    /// Records the answer to question comment `comment_id`, removes the [`NEEDS_HUMAN_LABEL`]
    /// label when `for_owner` says the answer closes a question for the owner and moves the task
    /// to the column of the choice `answer` names, if it names one, with the answer, label and
    /// move events, in one write. While another question for the owner on the task is still
    /// open, the answer is recorded and the label and the task's column stay as they are. Only an
    /// open question takes an answer, and a refused move writes nothing.
    pub fn answer_question(
        &self,
        task_id: &str,
        comment_id: &str,
        answer: QuestionAnswer,
        position: f64,
        for_owner: bool,
        actor: Actor<'_>,
    ) -> DbResult<QuestionWrite> {
        let choice = answer.choice;
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the answer write")?;
        let destination;
        let answered;
        {
            let mut tbl = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            let Some(mut task) = task_in(&tbl, task_id).context("Failed to read the task")? else {
                return Ok(QuestionWrite::NotFound);
            };
            let Some(comment) = task.comments.iter_mut().find(|c| c.id == comment_id) else {
                return Ok(QuestionWrite::NotFound);
            };
            let Some(question) = comment.question.as_mut() else {
                return Ok(QuestionWrite::NoQuestion);
            };
            if question.answer.is_some() {
                return Ok(QuestionWrite::AlreadyAnswered);
            }
            let picked = match choice {
                Some(number) => {
                    let Some(picked) = question.choice(number) else {
                        return Ok(QuestionWrite::BadChoice);
                    };
                    picked.column_id.clone()
                }
                None => None,
            };
            let detail = match choice {
                Some(number) => format!("{} answered choice {number}", answer.answered_by),
                None => format!("{} answered Other", answer.answered_by),
            };
            question.answer = Some(answer);
            answered = comment.clone();
            let others_open = task.comments.iter().any(|c| {
                c.question
                    .as_ref()
                    .is_some_and(|q| q.answer.is_none() && q.for_owner())
            });
            destination = if others_open { None } else { picked };
            push_event(&mut task, HistoryKind::CommentAdded, detail, actor);
            if for_owner && !others_open {
                remove_needs_human(&mut task, actor);
            }
            task.updated_at = Some(Utc::now().to_rfc3339());
            txn_store_task(&txn, &mut tbl, &task, OverQuota::Refuse, actor)?;
        }
        let Some(column_id) = destination else {
            txn.commit().context("Failed to commit the answer")?;
            return Ok(QuestionWrite::Done(Box::new(answered)));
        };
        let to = QuestionMove {
            column_id: &column_id,
            position,
        };
        let moved = Self::move_for_question(&txn, task_id, to, actor)?;
        QuestionWrite::commit_if_moved(txn, moved, answered)
    }

    /// Moves a task into `column_id` inside the caller's transaction with the history event a
    /// move logs and the target's WIP limit enforced.
    fn move_for_question(
        txn: &WriteTxn<'_>,
        task_id: &str,
        to: QuestionMove<'_>,
        actor: Actor<'_>,
    ) -> DbResult<MoveOutcome> {
        let QuestionMove {
            column_id,
            position,
        } = to;
        let Some(task) =
            txn_read_one::<TaskRow>(txn, TASKS, task_id).context("Failed to read the task")?
        else {
            return Ok(MoveOutcome::NotFound);
        };
        let target: ColumnRow = txn_read_one(txn, COLUMNS, column_id)
            .context("Failed to read the target column")?
            .ok_or_else(|| format!("unknown column: {column_id}"))
            .context("Failed to find the target column")?;
        let source: Option<ColumnRow> = txn_read_one(txn, COLUMNS, &task.column_id)
            .context("Failed to read the source column")?;
        let from = source
            .as_ref()
            .map_or("a column", |column| column.name.as_str());
        let detail = format!("Moved from {from} to {}", target.name);
        let guards = MoveGuards {
            event: (task.column_id != column_id).then_some(detail.as_str()),
            fence: None,
            enforce_wip: true,
            batch: &[],
            skip_epic_guard: false,
            allow_over_quota: false,
        };
        Self::move_in(txn, task_id, column_id, None, position, guards, actor)
    }

    /// Deletes a comment from a task, logging the deletion in the same
    /// write. With an `owner`, only a comment that API token wrote may go.
    pub fn delete_comment(
        &self,
        task_id: &str,
        comment_id: &str,
        owner: Option<&str>,
        actor: Actor<'_>,
    ) -> DbResult<CommentWrite<()>> {
        let outcome = self.apply_task_change(task_id, actor, |task| {
            let Some(comment) = task.comments.iter().find(|c| c.id == comment_id) else {
                return (CommentWrite::NotFound, false);
            };
            if !comment_is_by(comment, owner) {
                return (CommentWrite::NotOwner, false);
            }
            task.comments.retain(|c| c.id != comment_id);
            push_event(
                task,
                HistoryKind::CommentDeleted,
                "Deleted a comment".into(),
                actor,
            );
            (CommentWrite::Done(()), true)
        })?;
        Ok(outcome.unwrap_or(CommentWrite::NotFound))
    }

    /// Replaces the body of a comment and stamps `edited_at`, logging the edit in
    /// the same write. Every other field of the comment stays as written, except that the
    /// account the comment records is dropped when `editor` is another account or the edit comes
    /// from an API token, whose words the comment now holds. With an `owner`, only a comment that API token wrote may change.
    pub fn edit_comment(
        &self,
        task_id: &str,
        comment_id: &str,
        body: &str,
        owner: Option<&str>,
        editor: &str,
        actor: Actor<'_>,
    ) -> DbResult<CommentWrite<TaskComment>> {
        let outcome = self.apply_task_change(task_id, actor, |task| {
            let Some(comment) = task.comments.iter_mut().find(|c| c.id == comment_id) else {
                return (CommentWrite::NotFound, false);
            };
            if !comment_is_by(comment, owner) {
                return (CommentWrite::NotOwner, false);
            }
            comment.body = body.to_string();
            comment.edited_at = Some(Utc::now().to_rfc3339());
            let by_token = actor.kind == ActorKind::ApiToken;
            if by_token || comment.account_id.as_deref().is_some_and(|id| id != editor) {
                comment.account_id = None;
            }
            let edited = comment.clone();
            push_event(
                task,
                HistoryKind::CommentEdited,
                "Edited a comment".into(),
                actor,
            );
            (CommentWrite::Done(edited), true)
        })?;
        Ok(outcome.unwrap_or(CommentWrite::NotFound))
    }

    /// Adds the `handle` account's `emoji` reaction to a comment, or takes it back when the
    /// account already gave it, and returns the comment.
    pub fn toggle_comment_reaction(
        &self,
        task_id: &str,
        comment_id: &str,
        emoji: &str,
        handle: &str,
        actor: Actor<'_>,
    ) -> DbResult<CommentWrite<TaskComment>> {
        let outcome = self.apply_task_change(task_id, actor, |task| {
            let Some(comment) = task.comments.iter_mut().find(|c| c.id == comment_id) else {
                return (CommentWrite::NotFound, false);
            };
            let before = comment.reactions.len();
            comment
                .reactions
                .retain(|r| !(r.emoji == emoji && r.handle == handle));
            if comment.reactions.len() == before {
                comment.reactions.push(CommentReaction {
                    emoji: emoji.to_string(),
                    handle: handle.to_string(),
                });
            }
            (CommentWrite::Done(comment.clone()), true)
        })?;
        Ok(outcome.unwrap_or(CommentWrite::NotFound))
    }

    /// Links `task_id` to `target_id` in one transaction. A `blocks` link is stored as `blocked_by`
    /// on the target, and a `child` link as `parent` on the target; asking for a link that already
    /// exists returns it unchanged. A new link records the API `token_id` that created it.
    pub fn add_task_link(
        &self,
        task_id: &str,
        kind: LinkKind,
        target_id: &str,
        token_id: Option<&str>,
        actor: Actor<'_>,
    ) -> DbResult<LinkAddOutcome> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the link write")?;
        let outcome = Self::add_link_in(&txn, task_id, kind, target_id, token_id, actor)?;
        if matches!(outcome, LinkAddOutcome::Added(_)) {
            txn.commit().context("Failed to commit the link")?;
        }
        Ok(outcome)
    }

    /// Links `task_id` to `target_id` inside the caller's write transaction, which the caller
    /// commits when the outcome is [`LinkAddOutcome::Added`] and drops otherwise.
    fn add_link_in(
        txn: &WriteTxn<'_>,
        task_id: &str,
        kind: LinkKind,
        target_id: &str,
        token_id: Option<&str>,
        actor: Actor<'_>,
    ) -> DbResult<LinkAddOutcome> {
        let (holder_id, stored_kind, stored_target) = match kind {
            LinkKind::Blocks => (target_id, LinkKind::BlockedBy, task_id),
            LinkKind::Child => (target_id, LinkKind::Parent, task_id),
            other => (task_id, other, target_id),
        };
        let before = if stored_kind == LinkKind::Parent {
            blocked_before(txn, &[stored_target.to_string()])
                .context("Failed to read the blocked states")?
        } else {
            HashMap::new()
        };
        let as_requested = |link: &TaskLink| TaskLink {
            kind,
            target_id: target_id.to_string(),
            ..link.clone()
        };
        let link = {
            let mut tbl = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            let (Some(mut holder), Some(other)) = (
                task_in(&tbl, holder_id).context("Failed to read the linking task")?,
                task_in(&tbl, stored_target).context("Failed to read the linked task")?,
            ) else {
                return Ok(LinkAddOutcome::NotFound);
            };
            let same = |link: &&TaskLink, target: &str| {
                link.kind == stored_kind && link.target_id == target
            };
            let existing = holder
                .links
                .iter()
                .find(|link| same(link, stored_target))
                .or_else(|| match stored_kind {
                    LinkKind::Related => other.links.iter().find(|link| same(link, holder_id)),
                    _ => None,
                });
            if let Some(existing) = existing {
                return Ok(LinkAddOutcome::Added(as_requested(existing)));
            }
            let relates = |task: &TaskRow, target: &str| {
                task.links
                    .iter()
                    .any(|link| link.kind.is_relation() && link.target_id == target)
            };
            if stored_kind.is_relation()
                && (relates(&holder, stored_target) || relates(&other, holder_id))
            {
                return Ok(LinkAddOutcome::Refused(LinkRefusal::Duplicate));
            }
            if stored_kind.blocks_holder()
                && blocked_by_reaches(&tbl, stored_target, holder_id)
                    .context("Failed to check for a blocking cycle")?
            {
                return Ok(LinkAddOutcome::Refused(LinkRefusal::Cycle));
            }
            if stored_kind == LinkKind::Parent {
                let has_parent =
                    |task: &TaskRow| task.links.iter().any(|link| link.kind == LinkKind::Parent);
                if has_parent(&holder) {
                    return Ok(LinkAddOutcome::Refused(LinkRefusal::HasParent));
                }
                if parent_chain_reaches(&tbl, stored_target, holder_id)
                    .context("Failed to check for a parent cycle")?
                {
                    return Ok(LinkAddOutcome::Refused(LinkRefusal::ParentCycle));
                }
                if other.kind != TaskKind::Epic {
                    return Ok(LinkAddOutcome::Refused(LinkRefusal::NotEpic));
                }
            }
            let now = Utc::now().to_rfc3339();
            let link = TaskLink {
                id: Uuid::new_v4().to_string(),
                kind: stored_kind,
                target_id: stored_target.to_string(),
                created_at: now.clone(),
                board_id: None,
                token_id: token_id.map(str::to_string),
            };
            holder.links.push(link.clone());
            let detail = link_event_detail(&link, Some(&other.name), |detail| {
                format!("Added link {detail}")
            });
            push_event(&mut holder, HistoryKind::LinkAdded, detail, actor);
            holder.updated_at = Some(now);
            txn_store_task(txn, &mut tbl, &holder, OverQuota::Refuse, actor)?;
            txn_log_link_on_target(
                txn,
                &mut tbl,
                &holder,
                &link,
                HistoryKind::LinkAdded,
                "Added",
                actor,
            )
            .context("Failed to log the link on the target")?;
            link
        };
        mmap_insert(txn, LINKS_BY_TARGET, stored_target, holder_id)
            .context("Failed to index the link by its target")?;
        bump_flipped(txn, &before, &[stored_target.to_string()])
            .context("Failed to update the tasks the link changed")?;
        if stored_kind == LinkKind::BlockedBy {
            demote_to_waiting(txn, holder_id, Some(&link))
                .context("Failed to move the blocked task to Waiting")?;
        }
        Ok(LinkAddOutcome::Added(as_requested(&link)))
    }

    /// Replaces the `parent` link of `task_id` with one to `umbrella_id` in one transaction, so a
    /// failure leaves the old umbrella in place. Naming the current umbrella returns its link
    /// unchanged.
    pub fn change_umbrella(
        &self,
        task_id: &str,
        umbrella_id: &str,
        actor: Actor<'_>,
    ) -> DbResult<UmbrellaChange> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the umbrella change")?;
        let mut epics = parent_epics(&txn, &[task_id.to_string()])
            .context("Failed to read the task's umbrellas")?;
        epics.push(umbrella_id.to_string());
        let before = blocked_before(&txn, &epics).context("Failed to read the blocked states")?;
        let link = {
            let mut tbl = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            let (Some(mut task), Some(umbrella)) = (
                task_in(&tbl, task_id).context("Failed to read the task")?,
                task_in(&tbl, umbrella_id).context("Failed to read the new umbrella")?,
            ) else {
                return Ok(UmbrellaChange::NotFound);
            };
            let Some(index) = task
                .links
                .iter()
                .position(|link| link.kind == LinkKind::Parent)
            else {
                return Ok(UmbrellaChange::NoUmbrella);
            };
            if task.links[index].target_id == umbrella_id {
                return Ok(UmbrellaChange::Changed(task.links[index].clone()));
            }
            if parent_chain_reaches(&tbl, umbrella_id, task_id)
                .context("Failed to check for a parent cycle")?
            {
                return Ok(UmbrellaChange::ParentCycle);
            }
            if umbrella.kind != TaskKind::Epic {
                return Ok(UmbrellaChange::NotEpic);
            }
            let old = task.links.remove(index);
            let old_name = task_in(&tbl, &old.target_id)
                .context("Failed to read the old umbrella")?
                .map(|old_umbrella| old_umbrella.name);
            let removed = link_event_detail(&old, old_name.as_deref(), |detail| {
                format!("Removed link {detail}")
            });
            push_event(&mut task, HistoryKind::LinkRemoved, removed, actor);
            let now = Utc::now().to_rfc3339();
            let link = TaskLink {
                id: Uuid::new_v4().to_string(),
                kind: LinkKind::Parent,
                target_id: umbrella_id.to_string(),
                created_at: now.clone(),
                board_id: None,
                token_id: None,
            };
            task.links.push(link.clone());
            let added = link_event_detail(&link, Some(&umbrella.name), |detail| {
                format!("Added link {detail}")
            });
            push_event(&mut task, HistoryKind::LinkAdded, added, actor);
            task.updated_at = Some(now);
            txn_store_task(&txn, &mut tbl, &task, OverQuota::Refuse, actor)?;
            if !task
                .links
                .iter()
                .any(|other| other.target_id == old.target_id)
            {
                mmap_remove(&txn, LINKS_BY_TARGET, &old.target_id, task_id)
                    .context("Failed to unindex the old umbrella link")?;
            }
            link
        };
        mmap_insert(&txn, LINKS_BY_TARGET, umbrella_id, task_id)
            .context("Failed to index the new umbrella link")?;
        bump_flipped(&txn, &before, &epics)
            .context("Failed to update the tasks the umbrella change touched")?;
        txn.commit()
            .context("Failed to commit the umbrella change")?;
        Ok(UmbrellaChange::Changed(link))
    }

    /// A task's links as seen from that task: the ones it holds, plus a
    /// `blocks`, `related` or `child` entry for each link another task holds on it.
    /// Oldest first; None when the task does not exist.
    pub fn list_task_links(&self, task_id: &str) -> DbResult<Option<Vec<TaskLink>>> {
        let Some(task) = self.task_head(task_id).context("Failed to read the task")? else {
            return Ok(None);
        };
        let mut links = task.links;
        for holder_id in mmap_get(&self.db, LINKS_BY_TARGET, task_id)
            .context("Failed to list the tasks linking here")?
        {
            let Some(holder) = self
                .task_head(&holder_id)
                .context("Failed to read a linking task")?
            else {
                continue;
            };
            for link in holder.links.iter().filter(|link| link.target_id == task_id) {
                links.push(TaskLink {
                    kind: link.kind.seen_by_target(),
                    target_id: holder.id.clone(),
                    ..link.clone()
                });
            }
        }
        links.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        for link in &mut links {
            link.board_id = self
                .task_board_id(&link.target_id)
                .context("Failed to find the board of a linked task")?;
        }
        Ok(Some(links))
    }

    /// The board a task sits on, through its column.
    pub fn task_board_id(&self, task_id: &str) -> DbResult<Option<String>> {
        let Some(task) = self.task_head(task_id).context("Failed to read the task")? else {
            return Ok(None);
        };
        Ok(self
            .column(&task.column_id)
            .context("Failed to read the task's column")?
            .map(|column| column.board_id))
    }

    /// Deletes a link listed on `task_id`, whichever task holds it. With an `owner`, only a link
    /// that API token created may go.
    pub fn delete_task_link(
        &self,
        task_id: &str,
        link_id: &str,
        owner: Option<&str>,
        actor: Actor<'_>,
    ) -> DbResult<LinkDeleteOutcome> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the link deletion")?;
        let outcome = Self::delete_link_in(&txn, task_id, link_id, owner, actor, None)
            .context("Failed to delete the link")?;
        if outcome == LinkDeleteOutcome::Deleted {
            txn.commit().context("Failed to commit the link deletion")?;
        }
        Ok(outcome)
    }

    /// Changes the type of a link listed on `task_id` to `kind` in one write transaction, as a
    /// delete of the link and an add of the same relation under the new type. The new link gets a
    /// new id and records `token_id`, and a refusal leaves the old link in place. With an
    /// `owner`, only a link that API token created may change.
    pub fn retype_task_link(
        &self,
        task_id: &str,
        link_id: &str,
        kind: LinkKind,
        token_id: Option<&str>,
        owner: Option<&str>,
        actor: Actor<'_>,
    ) -> DbResult<LinkRetypeOutcome> {
        // Find the link and refuse what may not change
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the link retype")?;
        let Some(old) =
            Self::seen_link_in(&txn, task_id, link_id).context("Failed to read the link")?
        else {
            return Ok(LinkRetypeOutcome::NotFound);
        };
        let is_relation = |kind: LinkKind| kind.is_relation() || kind == LinkKind::Blocks;
        if !is_relation(old.kind) || !is_relation(kind) {
            return Ok(LinkRetypeOutcome::NotRelation);
        }
        if !link_is_by(&old, owner) {
            return Ok(LinkRetypeOutcome::NotOwner);
        }
        if old.kind == kind {
            return Ok(LinkRetypeOutcome::Retyped(old));
        }

        // Delete the old link
        match Self::delete_link_in(&txn, task_id, link_id, owner, actor, None)
            .context("Failed to delete the old link")?
        {
            LinkDeleteOutcome::Deleted => {}
            LinkDeleteOutcome::NotFound => return Ok(LinkRetypeOutcome::NotFound),
            LinkDeleteOutcome::NotOwner => return Ok(LinkRetypeOutcome::NotOwner),
        }

        // Add the same relation under the new type, and commit only when it is added
        match Self::add_link_in(&txn, task_id, kind, &old.target_id, token_id, actor)? {
            LinkAddOutcome::Added(link) => {
                txn.commit().context("Failed to commit the link retype")?;
                Ok(LinkRetypeOutcome::Retyped(link))
            }
            LinkAddOutcome::NotFound => Ok(LinkRetypeOutcome::NotFound),
            LinkAddOutcome::Refused(refusal) => Ok(LinkRetypeOutcome::Refused(refusal)),
        }
    }

    /// Returns the link `task_id` shows under `link_id`, held by the task itself or by a task that
    /// targets it, as `task_id` sees it.
    fn seen_link_in(
        txn: &WriteTxn<'_>,
        task_id: &str,
        link_id: &str,
    ) -> DbResult<Option<TaskLink>> {
        let mut holders = vec![task_id.to_string()];
        holders.extend(
            txn_mmap_get(txn, LINKS_BY_TARGET, task_id)
                .context("Failed to list the tasks linking here")?,
        );
        for holder_id in holders {
            let Some(holder) = txn_read_one::<TaskRow>(txn, TASKS, &holder_id)
                .context("Failed to read a linking task")?
            else {
                continue;
            };
            let own = holder_id == task_id;
            let Some(link) = holder
                .links
                .iter()
                .find(|link| link.id == link_id && (own || link.target_id == task_id))
            else {
                continue;
            };
            return Ok(Some(if own {
                link.clone()
            } else {
                TaskLink {
                    kind: link.kind.seen_by_target(),
                    target_id: holder.id.clone(),
                    ..link.clone()
                }
            }));
        }
        Ok(None)
    }

    /// Edits the links of each of `ids` in one write transaction: first it removes the link each
    /// `remove` pair names where the task holds it, then it adds each `add` pair, as
    /// [`Db::add_task_link`] does. A refused change or a missing task leaves every task unchanged,
    /// and [`Commit::Discard`] ends the run without a commit. With an `owner`, only a link that API
    /// token created may go.
    pub fn change_links_logged(
        &self,
        ids: &[String],
        edit: &LinkEdit<'_>,
        write: BulkWrite,
        actor: Actor<'_>,
    ) -> DbResult<ChangeOutcome<LinkRefusal>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the link change")?;
        for id in ids {
            let Some(task) = txn_read_one::<TaskRow>(&txn, TASKS, id)
                .context("Failed to read the task for a link change")?
            else {
                return Ok(ChangeOutcome::NotFound);
            };
            if !task.fence_allows(write.fence) {
                return Ok(ChangeOutcome::StaleFence);
            }
            let mut deferred = Deferred::default();
            for (kind, target_id) in edit.remove {
                let Some(link_id) = Self::held_link_in(&txn, id, *kind, target_id)
                    .context("Failed to find the link to remove")?
                else {
                    continue;
                };
                let removal = Self::delete_link_in(
                    &txn,
                    id,
                    &link_id,
                    edit.owner,
                    actor,
                    Some(&mut deferred),
                )
                .context("Failed to delete the link")?;
                match removal {
                    LinkDeleteOutcome::Deleted => {}
                    LinkDeleteOutcome::NotFound => return Ok(ChangeOutcome::NotFound),
                    LinkDeleteOutcome::NotOwner => {
                        return Ok(ChangeOutcome::Refused(LinkRefusal::NotOwner));
                    }
                }
            }
            for (kind, target_id) in edit.add {
                match Self::add_link_in(&txn, id, *kind, target_id, edit.token_id, actor)? {
                    LinkAddOutcome::Added(_) => {}
                    LinkAddOutcome::NotFound => return Ok(ChangeOutcome::NotFound),
                    LinkAddOutcome::Refused(refusal) => {
                        return Ok(ChangeOutcome::Refused(refusal));
                    }
                }
            }
            deferred
                .promote(&txn)
                .context("Failed to promote the deferred tasks")?;
        }
        write.commit.finish(txn)?;
        Ok(ChangeOutcome::Changed)
    }

    /// Returns the id of the link `task_id` shows with `target_id` as `kind`, held by either end.
    fn held_link_in(
        txn: &WriteTxn<'_>,
        task_id: &str,
        kind: LinkKind,
        target_id: &str,
    ) -> DbResult<Option<String>> {
        let (holder_id, stored_kind, stored_target) = match kind {
            LinkKind::Blocks => (target_id, LinkKind::BlockedBy, task_id),
            LinkKind::Child => (target_id, LinkKind::Parent, task_id),
            other => (task_id, other, target_id),
        };
        let mut holders = vec![(holder_id, stored_target)];
        if kind == LinkKind::Related {
            holders.push((target_id, task_id));
        }
        for (holder_id, target) in holders {
            let Some(holder) = txn_read_one::<TaskRow>(txn, TASKS, holder_id)
                .context("Failed to read the task holding the link")?
            else {
                continue;
            };
            if let Some(link) = holder
                .links
                .iter()
                .find(|link| link.kind == stored_kind && link.target_id == target)
            {
                return Ok(Some(link.id.clone()));
            }
        }
        Ok(None)
    }

    /// Deletes a link listed on `task_id` inside the caller's write transaction, which the caller
    /// commits when the outcome is [`LinkDeleteOutcome::Deleted`] and drops otherwise. With a
    /// `defer`, the tasks the removal freed are left for the caller to promote.
    fn delete_link_in(
        txn: &WriteTxn<'_>,
        task_id: &str,
        link_id: &str,
        owner: Option<&str>,
        actor: Actor<'_>,
        defer: Option<&mut Deferred>,
    ) -> DbResult<LinkDeleteOutcome> {
        let mut holders = vec![task_id.to_string()];
        holders.extend(
            txn_mmap_get(txn, LINKS_BY_TARGET, task_id)
                .context("Failed to read the tasks linking to the task")?,
        );
        let mut before = blocked_around(txn, &[task_id.to_string()])
            .context("Failed to read the blocked states around the task")?;
        before.extend(
            blocked_states(txn, &holders)
                .context("Failed to read the blocked states of the holders")?,
        );
        let mut cleared = Vec::new();
        let mut found = false;
        {
            let mut tbl = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            let mut by_target = txn
                .open_multimap_table(LINKS_BY_TARGET)
                .context("Failed to open the link targets table")?;
            for holder_id in &holders {
                let Some(mut holder) =
                    task_in(&tbl, holder_id).context("Failed to read the link holder")?
                else {
                    continue;
                };
                let Some(index) = holder.links.iter().position(|link| {
                    link.id == link_id && (holder_id == task_id || link.target_id == task_id)
                }) else {
                    continue;
                };
                if !link_is_by(&holder.links[index], owner) {
                    return Ok(LinkDeleteOutcome::NotOwner);
                }
                let link = holder.links.remove(index);
                cleared.push(link.target_id.clone());
                let target_name = task_in(&tbl, &link.target_id)
                    .context("Failed to read the link target")?
                    .map(|target| target.name);
                let detail = link_event_detail(&link, target_name.as_deref(), |detail| {
                    format!("Removed link {detail}")
                });
                push_event(&mut holder, HistoryKind::LinkRemoved, detail, actor);
                let still_linked = holder
                    .links
                    .iter()
                    .any(|other| other.target_id == link.target_id);
                holder.updated_at = Some(Utc::now().to_rfc3339());
                txn_store_task(txn, &mut tbl, &holder, OverQuota::Allow, actor)
                    .context("Failed to store the task without the link")?;
                txn_log_link_on_target(
                    txn,
                    &mut tbl,
                    &holder,
                    &link,
                    HistoryKind::LinkRemoved,
                    "Removed",
                    actor,
                )
                .context("Failed to log the link removal on the target")?;
                if !still_linked {
                    by_target
                        .remove(link.target_id.as_str(), holder_id.as_str())
                        .context("Failed to unindex the link")?;
                }
                found = true;
                break;
            }
        }
        if !found {
            return Ok(LinkDeleteOutcome::NotFound);
        }
        match defer {
            Some(deferred) => {
                let flipped =
                    stamp_flipped(txn, &before).context("Failed to stamp the flipped tasks")?;
                deferred
                    .freed
                    .extend(flipped.freed.into_iter().map(|id| (id, cleared.clone())));
            }
            None => {
                bump_flipped(txn, &before, &cleared).context("Failed to bump the flipped tasks")?
            }
        }
        Ok(LinkDeleteOutcome::Deleted)
    }

    pub fn field(&self, id: &str) -> DbResult<Option<FieldDefRow>> {
        read_one(&self.db, FIELD_DEFS, id)
    }

    /// A board's custom fields, ordered by position, then creation time.
    pub fn list_fields(&self, board_id: &str) -> DbResult<Vec<FieldDefRow>> {
        let mut fields = Vec::new();
        for id in mmap_get(&self.db, FIELDS_BY_BOARD, board_id)
            .context("Failed to list the fields of the board")?
        {
            if let Some(field) = self.field(&id).context("Failed to read the field")? {
                fields.push(field);
            }
        }
        fields.sort_by(|a, b| {
            a.position
                .cmp(&b.position)
                .then_with(|| a.created_at.cmp(&b.created_at))
        });
        Ok(fields)
    }

    /// Stores a new field at the end of its board's list, refusing a key the
    /// board already has. The caller fills every field except `id`,
    /// `position` and `created_at`.
    pub fn create_field(&self, mut field: FieldDefRow) -> DbResult<FieldCreateOutcome> {
        field.check_caps()?;
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the field creation")?;
        {
            let defs = txn
                .open_table(FIELD_DEFS)
                .context("Failed to open the field definitions table")?;
            let mut last = -1;
            for id in txn_mmap_get(&txn, FIELDS_BY_BOARD, &field.board_id)
                .context("Failed to list the fields of the board")?
            {
                let Some(guard) = defs
                    .get(id.as_str())
                    .context("Failed to read a field definition")?
                else {
                    continue;
                };
                let existing: FieldDefRow = serde_json::from_slice(guard.value())
                    .context("Failed to decode a field definition")?;
                if existing.key == field.key {
                    return Ok(FieldCreateOutcome::KeyExists);
                }
                last = last.max(existing.position);
            }
            field.id = Uuid::new_v4().to_string();
            field.position = last + 1;
            field.created_at = Utc::now().to_rfc3339();
        }
        let held = txn_mmap_get(&txn, FIELDS_BY_BOARD, &field.board_id)
            .context("Failed to count the fields of the board")?
            .len();
        txn_refuse_board_over_quota(&txn, &field.board_id, Quota::FieldsPerBoard, held + 1)?;
        txn_store_owned(&txn, FIELD_DEFS, &field.id, &field, OverQuota::Refuse)?;
        mmap_insert(&txn, FIELDS_BY_BOARD, &field.board_id, &field.id)
            .context("Failed to index the new field")?;
        txn.commit()
            .context("Failed to commit the field creation")?;
        Ok(FieldCreateOutcome::Created(Box::new(field)))
    }

    /// Runs `f` on a stored field definition inside one write transaction,
    /// storing it when `f` reports a change. Returns [`None`] when the field is unknown.
    pub fn apply_field_change<R, F>(&self, id: &str, f: F) -> DbResult<Option<R>>
    where
        F: FnOnce(&mut FieldDefRow) -> (R, bool),
    {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the field change")?;
        let result = {
            let Some(mut field) = txn_read_one::<FieldDefRow>(&txn, FIELD_DEFS, id)
                .context("Failed to read the field")?
            else {
                return Ok(None);
            };
            let (result, changed) = f(&mut field);
            if changed {
                field.check_caps()?;
                txn_store_owned(&txn, FIELD_DEFS, id, &field, OverQuota::Refuse)?;
            }
            (result, changed)
        };
        match result {
            (result, true) => {
                txn.commit().context("Failed to commit the field change")?;
                Ok(Some(result))
            }
            (result, false) => {
                txn.abort().context("Failed to abort the field change")?;
                Ok(Some(result))
            }
        }
    }

    /// Runs `f` on a stored field definition and on every task of its board inside one write
    /// transaction. When `f` returns the new definition, it stores it together with each task
    /// whose `fields` it changed; an error from `f` writes nothing. The tasks come in board order,
    /// by column position and then task position. Returns None when unknown.
    pub fn convert_field<E, F>(&self, id: &str, f: F) -> DbResult<Option<Result<FieldDefRow, E>>>
    where
        F: FnOnce(&FieldDefRow, &mut [TaskRow]) -> Result<FieldDefRow, E>,
    {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the field conversion")?;
        let stored: Option<FieldDefRow> = txn
            .open_table(FIELD_DEFS)
            .context("Failed to open the field definitions table")?
            .get(id)
            .context("Failed to read the field definition")?
            .map(|guard| serde_json::from_slice(guard.value()))
            .transpose()
            .context("Failed to decode the field definition")?;
        let Some(field) = stored else {
            return Ok(None);
        };
        let mut columns = Vec::new();
        {
            let table = txn
                .open_table(COLUMNS)
                .context("Failed to open the columns table")?;
            for column_id in txn_mmap_get(&txn, COLUMNS_BY_BOARD, &field.board_id)
                .context("Failed to list the columns of the board")?
            {
                let column: Option<ColumnRow> = table
                    .get(column_id.as_str())
                    .context("Failed to read a column")?
                    .map(|guard| serde_json::from_slice(guard.value()))
                    .transpose()
                    .context("Failed to decode a column")?;
                columns.extend(column);
            }
        }
        columns.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
        let mut tasks = Vec::new();
        {
            let table = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            for column in &columns {
                let mut in_column = Vec::new();
                for task_id in txn_mmap_get(&txn, TASKS_BY_COLUMN, &column.id)
                    .context("Failed to list the tasks of the column")?
                {
                    in_column.extend(task_in(&table, &task_id).context("Failed to read a task")?);
                }
                in_column.sort_by(|a, b| {
                    a.position
                        .total_cmp(&b.position)
                        .then_with(|| a.id.cmp(&b.id))
                });
                tasks.extend(in_column);
            }
        }
        let before: Vec<_> = tasks.iter().map(|task| task.fields.clone()).collect();
        let next = match f(&field, &mut tasks) {
            Ok(next) => next,
            Err(error) => {
                txn.abort()
                    .context("Failed to abort the field conversion")?;
                return Ok(Some(Err(error)));
            }
        };
        next.check_caps()?;
        txn_store_owned(&txn, FIELD_DEFS, id, &next, OverQuota::Refuse)?;
        {
            let mut table = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            let now = Utc::now().to_rfc3339();
            for (task, before) in tasks.iter_mut().zip(before) {
                if task.fields != before {
                    task.updated_at = Some(now.clone());
                    txn_store_task(&txn, &mut table, task, OverQuota::Refuse, Actor::SYSTEM)?;
                }
            }
        }
        txn.commit()
            .context("Failed to commit the field conversion")?;
        Ok(Some(Ok(next)))
    }

    /// Deletes a field and, in the same transaction, its value on every task
    /// of the board. Returns false when unknown.
    pub fn delete_field(&self, id: &str) -> DbResult<bool> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the field deletion")?;
        let Some(field) = txn_remove_owned::<FieldDefRow>(&txn, FIELD_DEFS, id)
            .context("Failed to remove the field definition")?
        else {
            return Ok(false);
        };
        let mut task_ids = Vec::new();
        for column_id in txn_mmap_get(&txn, COLUMNS_BY_BOARD, &field.board_id)
            .context("Failed to list the columns of the board")?
        {
            task_ids.extend(
                txn_mmap_get(&txn, TASKS_BY_COLUMN, &column_id)
                    .context("Failed to list the tasks of the column")?,
            );
        }
        {
            let mut tasks = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            for task_id in &task_ids {
                let Some(mut task) = task_in(&tasks, task_id).context("Failed to read a task")?
                else {
                    continue;
                };
                if task.fields.remove(&field.key).is_some() {
                    task.updated_at = Some(Utc::now().to_rfc3339());
                    txn_store_task(&txn, &mut tasks, &task, OverQuota::Allow, Actor::SYSTEM)
                        .context("Failed to store a task without the field")?;
                }
            }
        }
        mmap_remove(&txn, FIELDS_BY_BOARD, &field.board_id, id)
            .context("Failed to unindex the field")?;
        let board: Option<BoardRow> = txn
            .open_table(BOARDS)
            .context("Failed to open the boards table")?
            .get(field.board_id.as_str())
            .context("Failed to read the board")?
            .map(|guard| serde_json::from_slice(guard.value()))
            .transpose()
            .context("Failed to decode the board")?;
        if let Some(mut board) = board
            && let Some(config) = rules::config_without_field(&board.config_json, &field.key)
        {
            board.config_json = config;
            txn_store_board(&txn, &board, OverQuota::Allow)
                .context("Failed to store the board without the field")?;
        }
        txn.commit()
            .context("Failed to commit the field deletion")?;
        Ok(true)
    }

    /// Stores a new device-pairing request, first deleting requests past their retention. All in
    /// one transaction. The request is refused while its client network has
    /// [`Db::MAX_PENDING_DEVICE_AUTHS_PER_NETWORK`] requests pending, or every network together
    /// [`Db::MAX_PENDING_DEVICE_AUTHS`].
    pub fn create_device_auth(
        &self,
        row: &DeviceAuthRow,
        now: i64,
    ) -> DbResult<DeviceAuthCreateOutcome> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the device authorization")?;
        let outcome = {
            let mut tbl = txn
                .open_table(DEVICE_AUTHS)
                .context("Failed to open the device authorizations table")?;
            let count = count_pending(&txn, &tbl, row, now)
                .context("Failed to count the pending device authorizations")?;
            if count.code_taken {
                return Ok(DeviceAuthCreateOutcome::UserCodeTaken);
            }
            for (key, stale) in &count.stale {
                tbl.remove(key.as_str())
                    .context("Failed to remove an expired device authorization")?;
                if let Some(account) = &stale.account_id {
                    mmap_remove(&txn, DEVICES_BY_ACCOUNT, account, key)
                        .context("Failed to unindex an expired device authorization")?;
                }
                mmap_remove(&txn, DEVICES_BY_USER_CODE, &stale.user_code, key)
                    .context("Failed to unindex an expired device code")?;
                txn_unindex_device_expiry(&txn, stale.expires_at, key)
                    .context("Failed to unindex the device expiry")?;
            }
            if count.total >= Self::MAX_PENDING_DEVICE_AUTHS
                || count.here >= Self::MAX_PENDING_DEVICE_AUTHS_PER_NETWORK
            {
                DeviceAuthCreateOutcome::TooManyPending
            } else {
                let raw =
                    serde_json::to_vec(row).context("Failed to encode the device authorization")?;
                tbl.insert(row.device_code_hash.as_str(), raw.as_slice())
                    .context("Failed to store the device authorization")?;
                mmap_insert(
                    &txn,
                    DEVICES_BY_USER_CODE,
                    &row.user_code,
                    &row.device_code_hash,
                )
                .context("Failed to index the device code")?;
                txn_index_device_expiry(&txn, row.expires_at, &row.device_code_hash)
                    .context("Failed to index the device expiry")?;
                DeviceAuthCreateOutcome::Created
            }
        };
        txn.commit()
            .context("Failed to commit the device authorization")?;
        Ok(outcome)
    }

    /// The live, pending request with this canonical user code.
    pub fn pending_device_auth(
        &self,
        user_code: &str,
        now: i64,
    ) -> DbResult<Option<DeviceAuthRow>> {
        let txn = self
            .db
            .begin_read()
            .context("Failed to begin the device code read")?;
        let tbl = txn
            .open_table(DEVICE_AUTHS)
            .context("Failed to open the device authorizations table")?;
        for key in index_in(&txn, DEVICES_BY_USER_CODE, user_code)
            .context("Failed to look up the device code")?
        {
            if let Some(row) = row_in::<DeviceAuthRow, _>(&tbl, &key)
                .context("Failed to read the device authorization")?
                && row.status == DeviceAuthStatus::Pending
                && row.expires_at >= now
            {
                return Ok(Some(row));
            }
        }
        Ok(None)
    }

    /// True when this canonical user code belongs to a request that has not
    /// expired, decided or not. Only codes that never existed, or expired,
    /// count toward the wrong-code lockout.
    pub fn device_code_known(&self, user_code: &str, now: i64) -> DbResult<bool> {
        let txn = self
            .db
            .begin_read()
            .context("Failed to begin the device code read")?;
        let tbl = txn
            .open_table(DEVICE_AUTHS)
            .context("Failed to open the device authorizations table")?;
        for key in index_in(&txn, DEVICES_BY_USER_CODE, user_code)
            .context("Failed to look up the device code")?
        {
            if let Some(row) = row_in::<DeviceAuthRow, _>(&tbl, &key)
                .context("Failed to read the device authorization")?
                && row.expires_at >= now
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Approves the live, pending request with this user code for `account` on the terms of
    /// `grant`, or denies it when `grant` is [`None`]. Returns false when there is none.
    pub fn decide_device_auth(
        &self,
        account: &AccountId,
        user_code: &str,
        grant: Option<&DeviceGrant>,
        now: i64,
    ) -> DbResult<bool> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the device decision")?;
        let decided = {
            let mut tbl = txn
                .open_table(DEVICE_AUTHS)
                .context("Failed to open the device authorizations table")?;
            let mut found = None;
            for key in txn_mmap_get(&txn, DEVICES_BY_USER_CODE, user_code)
                .context("Failed to look up the device code")?
            {
                if let Some(row) = row_in::<DeviceAuthRow, _>(&tbl, &key)
                    .context("Failed to read the device authorization")?
                    && row.status == DeviceAuthStatus::Pending
                    && row.expires_at >= now
                {
                    found = Some((key, row));
                    break;
                }
            }
            match found {
                Some((key, mut row)) => {
                    row.status = match grant {
                        Some(grant) => {
                            if grant.grants.len() != row.grants.len() {
                                return Err(format!(
                                    "the approval holds {} grants for a request of {}",
                                    grant.grants.len(),
                                    row.grants.len()
                                )
                                .into());
                            }
                            for (stored, approved) in row.grants.iter_mut().zip(&grant.grants) {
                                stored.scope = AuthScope::label_of(&approved.permissions);
                                stored.permissions.clone_from(&approved.permissions);
                                stored.role_id.clone_from(&approved.role_id);
                            }
                            row.scope = grant.scope;
                            row.permissions = grant.permissions.clone();
                            row.boards = grant.boards.clone();
                            row.token_expires_at = grant.expires_at;
                            row.role_id = grant.role_id.clone();
                            row.account_id = Some(account.as_str().to_string());
                            mmap_insert(&txn, DEVICES_BY_ACCOUNT, account.as_str(), &key)
                                .context("Failed to index the approved device")?;
                            DeviceAuthStatus::Approved
                        }
                        None => DeviceAuthStatus::Denied,
                    };
                    let raw = serde_json::to_vec(&row)
                        .context("Failed to encode the device authorization")?;
                    tbl.insert(key.as_str(), raw.as_slice())
                        .context("Failed to store the device authorization")?;
                    true
                }
                None => false,
            }
        };
        if decided {
            txn.commit()
                .context("Failed to commit the device decision")?;
        } else {
            txn.abort().context("Failed to abort the device decision")?;
        }
        Ok(decided)
    }

    /// Answers one token poll in one transaction. An approved request has
    /// `mint` build one token per grant, or one token for a request without
    /// grants, which are stored while the request is marked spent; every poll
    /// records its time for the interval check.
    pub fn poll_device_auth<F>(
        &self,
        device_code_hash: &str,
        now: i64,
        mint: F,
    ) -> DbResult<DevicePoll>
    where
        F: FnOnce(&DeviceAuthRow) -> Vec<ApiTokenRecord>,
    {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the device poll")?;
        let poll = {
            let mut tbl = txn
                .open_table(DEVICE_AUTHS)
                .context("Failed to open the device authorizations table")?;
            let row: Option<DeviceAuthRow> = tbl
                .get(device_code_hash)
                .context("Failed to read the device authorization")?
                .map(|guard| serde_json::from_slice(guard.value()))
                .transpose()
                .context("Failed to decode the device authorization")?;
            let Some(mut row) = row else {
                return Ok(DevicePoll::Invalid);
            };
            let too_soon = row
                .last_poll_at
                .is_some_and(|last| now - last < Self::DEVICE_POLL_INTERVAL_SECONDS);
            row.last_poll_at = Some(now);
            let poll = if row.status == DeviceAuthStatus::Issued {
                DevicePoll::Invalid
            } else if row.expires_at < now {
                DevicePoll::Expired
            } else if too_soon {
                DevicePoll::SlowDown
            } else {
                let approver = AccountId::new(row.account_id.clone().unwrap_or_default());
                match row.status {
                    DeviceAuthStatus::Pending => DevicePoll::Pending,
                    DeviceAuthStatus::Denied => DevicePoll::Denied,
                    DeviceAuthStatus::Approved
                        if !txn_account_active(&txn, &approver)
                            .context("Failed to check the approving account")? =>
                    {
                        row.status = DeviceAuthStatus::Denied;
                        DevicePoll::Denied
                    }
                    DeviceAuthStatus::Approved => {
                        let records = mint(&row);
                        let poll = txn_issue_device_tokens(&txn, &row, &approver, records)
                            .context("Failed to issue the device tokens")?;
                        match poll {
                            DevicePoll::Issued(_) => row.status = DeviceAuthStatus::Issued,
                            DevicePoll::Denied => row.status = DeviceAuthStatus::Denied,
                            _ => {}
                        }
                        poll
                    }
                    DeviceAuthStatus::Issued => DevicePoll::Invalid,
                }
            };
            let raw =
                serde_json::to_vec(&row).context("Failed to encode the device authorization")?;
            tbl.insert(device_code_hash, raw.as_slice())
                .context("Failed to store the device authorization")?;
            poll
        };
        txn.commit().context("Failed to commit the device poll")?;
        Ok(poll)
    }

    /// Attaches a file's bytes to a task. Returns [`None`] when the task does not exist.
    pub fn add_attachment(
        &self,
        task_id: &str,
        name: &str,
        mime: &str,
        bytes: &[u8],
        uploaded_by: Actor<'_>,
    ) -> DbResult<Option<TaskAttachment>> {
        TextCap::ATTACHMENT_MIME.check(mime)?;
        let id = Uuid::new_v4().to_string();
        let _held = self.files.hold(&id);
        self.files
            .write(&id, bytes)
            .context("Failed to write the attachment file")?;
        let sha256 = format!("{:x}", Sha256::digest(bytes));
        let file = StoredFile {
            id,
            size: bytes.len() as u64,
            sha256: Some(sha256),
            url: None,
            edited_at: None,
        };
        self.attach_stored(task_id, file, name, mime, uploaded_by)
    }

    /// Attaches the link `url` called `name` to a task. Returns [`None`] when the task does not
    /// exist.
    pub fn add_link(
        &self,
        task_id: &str,
        name: &str,
        url: &str,
        uploaded_by: Actor<'_>,
    ) -> DbResult<Option<TaskAttachment>> {
        let id = Uuid::new_v4().to_string();
        let _held = self.files.hold(&id);
        self.files
            .write(&id, url.as_bytes())
            .context("Failed to write the link file")?;
        let file = StoredFile {
            id,
            size: url.len() as u64,
            sha256: Some(format!("{:x}", Sha256::digest(url.as_bytes()))),
            url: Some(url.to_string()),
            edited_at: None,
        };
        self.attach_stored(task_id, file, name, TaskAttachment::LINK_MIME, uploaded_by)
    }

    /// Attaches a received file to a task and places it, which a task that does not exist or a
    /// refusal undoes. Returns [`None`] when the task does not exist.
    pub fn add_attachment_file(
        &self,
        task_id: &str,
        name: &str,
        mime: &str,
        upload: &Incoming,
        uploaded_by: Actor<'_>,
    ) -> DbResult<Option<TaskAttachment>> {
        TextCap::ATTACHMENT_MIME.check(mime)?;
        let _held = self.files.hold(upload.id());
        self.files
            .place_incoming(upload)
            .context("Failed to place the uploaded attachment")?;
        let file = StoredFile {
            id: upload.id().to_string(),
            size: upload.size(),
            sha256: Some(upload.sha256()),
            url: None,
            edited_at: None,
        };
        self.attach_stored(task_id, file, name, mime, uploaded_by)
    }

    /// Attaches a text document called `name` holding `text`, with `.txt` appended to the name
    /// unless it ends with it. Returns [`None`] when the task does not exist.
    pub fn add_document(
        &self,
        task_id: &str,
        name: &str,
        text: &str,
        uploaded_by: Actor<'_>,
    ) -> DbResult<Option<TaskAttachment>> {
        let name = if name.ends_with(".txt") {
            name.to_string()
        } else {
            format!("{name}.txt")
        };
        TextCap::ATTACHMENT_NAME.check(&name)?;
        let id = Uuid::new_v4().to_string();
        let _held = self.files.hold(&id);
        self.files
            .write(&id, text.as_bytes())
            .context("Failed to write the document file")?;
        let file = StoredFile {
            id,
            size: text.len() as u64,
            sha256: None,
            url: None,
            edited_at: Some(Utc::now().to_rfc3339()),
        };
        self.attach_stored(
            task_id,
            file,
            &name,
            TaskAttachment::DOCUMENT_MIME,
            uploaded_by,
        )
    }

    /// Saves `text` as the content of a task's text document, keeping the earlier content as a
    /// version and renaming the document to `name` when one is given. Returns [`None`] and writes
    /// nothing when the task holds no such document.
    pub fn save_document(
        &self,
        task_id: &str,
        attachment_id: &str,
        name: Option<&str>,
        text: &str,
        actor: Actor<'_>,
    ) -> DbResult<Option<TaskAttachment>> {
        let size = text.len() as u64;
        let version_id = Uuid::new_v4().to_string();
        let _held = self.files.hold(&version_id);
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the document save")?;
        let owner = task_owner_in(&txn, task_id).context("Failed to read the task owner")?;
        let board = task_board_in(&txn, task_id).context("Failed to read the task board")?;
        let Some(mut task) =
            read_in::<TaskRow>(&txn, TASKS, task_id).context("Failed to read the task")?
        else {
            return Ok(None);
        };
        let held = serde_json::to_vec(&task)
            .context("Failed to encode the task")?
            .len() as u64;
        let Some(current_name) = task
            .attachments
            .iter()
            .find(|a| a.id == attachment_id && a.is_document())
            .map(|a| a.name.clone())
        else {
            return Ok(None);
        };
        let renamed = name
            .map(|name| TaskAttachment::keep_extension(&current_name, name))
            .filter(|renamed| *renamed != current_name);
        if let Some(renamed) = &renamed {
            let others: Vec<TaskAttachment> = task
                .attachments
                .iter()
                .filter(|a| a.id != attachment_id)
                .cloned()
                .collect();
            if let Some(duplicate) = DuplicateAttachment::among(&others, renamed, None) {
                return Err(Box::new(duplicate));
            }
        }
        let Some(document) = task.attachments.iter_mut().find(|a| a.id == attachment_id) else {
            return Ok(None);
        };
        if let Some(board) = &board {
            txn_refuse_board_over_bytes(&txn, board, size)?;
        }
        if let Some(owner) = &owner {
            txn_refuse_over_bytes(&txn, owner, size, 0)?;
        }
        let old = self
            .files
            .read(attachment_id)
            .context("Failed to read the earlier document content")?
            .unwrap_or_default();
        let now = Utc::now().to_rfc3339();
        document.versions.push(AttachmentVersion {
            id: version_id.clone(),
            size: old.len() as u64,
            saved_at: document
                .edited_at
                .clone()
                .unwrap_or_else(|| document.created_at.clone()),
        });
        let excess = document
            .versions
            .len()
            .saturating_sub(TaskAttachment::MAX_VERSIONS);
        let dropped: Vec<AttachmentVersion> = document.versions.drain(..excess).collect();
        let freed: u64 = dropped.iter().map(|version| version.size).sum();
        document.size = size;
        document.sha256 = None;
        document.edited_at = Some(now.clone());
        let mut details = vec![format!("Saved \"{}\"", document.name)];
        if let Some(renamed) = renamed {
            TextCap::ATTACHMENT_NAME.check(&renamed)?;
            details.push(format!("Renamed \"{}\" to \"{renamed}\"", document.name));
            document.name = renamed;
        }
        let saved = document.clone();
        push_event(
            &mut task,
            HistoryKind::AttachmentEdited,
            details.remove(0),
            actor,
        );
        for detail in details {
            push_event(&mut task, HistoryKind::AttachmentRenamed, detail, actor);
        }
        task.updated_at = Some(now);
        let bytes = serde_json::to_vec(&task)
            .context("Failed to encode the task")?
            .len() as u64;
        refuse_row_past(Bound::TaskRowBytes, MAX_TASK_ROW_BYTES, bytes, held)?;
        {
            let mut table = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            txn_store_task(&txn, &mut table, &task, OverQuota::Allow, actor)
                .context("Failed to store the saved document")?;
        }
        if let Some(owner) = &owner {
            txn_count_usage(&txn, owner, size, freed)
                .context("Failed to count the document bytes")?;
        }
        self.files
            .write(&version_id, &old)
            .context("Failed to write the earlier document version")?;
        if let Err(error) = self.files.write(attachment_id, text.as_bytes()) {
            let _ = self.files.write(attachment_id, &old);
            self.files.remove(&[version_id]);
            return Err(error);
        }
        if let Err(error) = txn.commit() {
            let _ = self.files.write(attachment_id, &old);
            self.files.remove(&[version_id]);
            return Err(error);
        }
        let gone: Vec<String> = dropped.into_iter().map(|version| version.id).collect();
        self.files.remove(&gone);
        Ok(Some(saved))
    }

    /// Replaces the file of a task's file attachment with a received `upload` of type `mime`,
    /// keeping its id and name and dropping the old bytes in the same write, with no version
    /// kept. Returns [`None`] and writes nothing when the task holds no such file attachment: a
    /// link and a text document are not replaced here.
    pub fn replace_attachment_file(
        &self,
        task_id: &str,
        attachment_id: &str,
        mime: &str,
        upload: &Incoming,
        actor: Actor<'_>,
    ) -> DbResult<Option<TaskAttachment>> {
        TextCap::ATTACHMENT_MIME.check(mime)?;
        let _held = self.files.hold(upload.id());
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the attachment replacement")?;
        let owner = task_owner_in(&txn, task_id).context("Failed to read the task owner")?;
        let board = task_board_in(&txn, task_id).context("Failed to read the task board")?;
        let Some(mut task) =
            read_in::<TaskRow>(&txn, TASKS, task_id).context("Failed to read the task")?
        else {
            return Ok(None);
        };
        let held = serde_json::to_vec(&task)
            .context("Failed to encode the task")?
            .len() as u64;
        let Some(index) = task
            .attachments
            .iter()
            .position(|a| a.id == attachment_id && a.url.is_none() && !a.is_document())
        else {
            return Ok(None);
        };
        let size = upload.size();
        let sha256 = upload.sha256();
        let freed = task.attachments[index].stored_bytes();
        let others: Vec<TaskAttachment> = task
            .attachments
            .iter()
            .filter(|a| a.id != attachment_id)
            .cloned()
            .collect();
        if let Some(duplicate) = DuplicateAttachment::among(&others, "", Some(&sha256)) {
            return Err(Box::new(duplicate));
        }
        if let Some(board) = &board {
            txn_refuse_board_over_bytes(&txn, board, size.saturating_sub(freed))?;
        }
        if let Some(owner) = &owner {
            txn_refuse_over_bytes(&txn, owner, size, freed)?;
        }
        let attachment = &mut task.attachments[index];
        attachment.mime = mime.to_string();
        attachment.size = size;
        attachment.sha256 = Some(sha256);
        let replaced = attachment.clone();
        let detail = format!("Replaced \"{}\"", replaced.name);
        push_event(&mut task, HistoryKind::AttachmentReplaced, detail, actor);
        if task.cover_id.as_deref() == Some(attachment_id) && !replaced.is_image() {
            task.cover_id = None;
            let detail = format!("Removed \"{}\" as the cover image", replaced.name);
            push_event(&mut task, HistoryKind::CoverRemoved, detail, actor);
        }
        task.updated_at = Some(Utc::now().to_rfc3339());
        let bytes = serde_json::to_vec(&task)
            .context("Failed to encode the task")?
            .len() as u64;
        refuse_row_past(Bound::TaskRowBytes, MAX_TASK_ROW_BYTES, bytes, held)?;
        {
            let mut table = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            txn_store_task(&txn, &mut table, &task, OverQuota::Allow, actor)
                .context("Failed to store the replaced attachment")?;
        }
        if let Some(owner) = &owner {
            txn_count_usage(&txn, owner, size, freed)
                .context("Failed to count the replaced attachment bytes")?;
        }
        let swapped = self
            .files
            .replace_with_incoming(attachment_id, upload)
            .context("Failed to replace the attachment file")?;
        txn.commit()
            .context("Failed to commit the attachment replacement")?;
        swapped.keep();
        Ok(Some(replaced))
    }

    /// Refuses, with [`QuotaExceeded`], a replacement of attachment `attachment_id` of task
    /// `task_id` by a file of `declared` bytes that would leave the board or the owner past the
    /// stored-bytes quota, counting the old file as freed, before any byte is received. It reads
    /// only, so a concurrent write can still be refused after the upload.
    pub fn check_replace_room(
        &self,
        task_id: &str,
        attachment_id: &str,
        declared: u64,
    ) -> DbResult<()> {
        let txn = self
            .db
            .begin_read()
            .context("Failed to begin the attachment room check")?;

        // Find the owner whose quota applies
        let Some(owner) = task_owner_in(&txn, task_id).context("Failed to read the task owner")?
        else {
            return Ok(());
        };

        // Count the old file's bytes as freed
        let freed = read_in::<TaskRow>(&txn, TASKS, task_id)
            .context("Failed to read the task")?
            .and_then(|task| {
                task.attachments
                    .iter()
                    .find(|a| a.id == attachment_id)
                    .map(TaskAttachment::stored_bytes)
            })
            .unwrap_or(0);
        let added = declared.saturating_sub(freed);

        // Check the board quota, then the owner's
        if let Some(board) =
            task_board_in(&txn, task_id).context("Failed to read the task board")?
        {
            txn_refuse_board_over_bytes(&txn, &board, added)?;
        }
        read_refuse_over_bytes(&txn, &owner, added)
    }

    /// Refuses, with [`QuotaExceeded`], an upload of `bytes` to task `task_id` that would leave
    /// the task past its attachment count or its owner past the stored-bytes quota, before any
    /// byte is received. It reads only, so a concurrent write can still be refused after the upload.
    pub fn check_attachment_room(&self, task_id: &str, name: &str, bytes: u64) -> DbResult<()> {
        let txn = self
            .db
            .begin_read()
            .context("Failed to begin the attachment room check")?;
        let Some(owner) = task_owner_in(&txn, task_id).context("Failed to read the task owner")?
        else {
            return Ok(());
        };
        let held = read_in::<TaskRow>(&txn, TASKS, task_id)
            .context("Failed to read the task")?
            .map(|task| task.attachments)
            .unwrap_or_default();
        if let Some(duplicate) = DuplicateAttachment::among(&held, name, None) {
            return Err(Box::new(duplicate));
        }
        txn_refuse_over_quota(&txn, &owner, Quota::AttachmentsPerTask, held.len() + 1)?;
        if let Some(board) =
            task_board_in(&txn, task_id).context("Failed to read the task board")?
        {
            txn_refuse_board_over_bytes(&txn, &board, bytes)?;
        }
        read_refuse_over_bytes(&txn, &owner, bytes)
    }

    /// Starts receiving an attachment's bytes into a file beside the database.
    pub fn receive_attachment(&self) -> DbResult<Incoming> {
        self.files.receive()
    }

    /// Opens the file of an attachment and returns it with its length, or [`None`] when no file holds
    /// it. Returns an error for an id the server did not generate.
    pub fn open_attachment(&self, attachment_id: &str) -> DbResult<Option<(File, u64)>> {
        self.files.open_file(attachment_id)
    }

    /// Stores the row of the attachment whose file `id` is in place, and removes the file when the
    /// task does not exist or the row is refused.
    fn attach_stored(
        &self,
        task_id: &str,
        file: StoredFile,
        name: &str,
        mime: &str,
        uploaded_by: Actor<'_>,
    ) -> DbResult<Option<TaskAttachment>> {
        let StoredFile {
            id,
            size,
            sha256,
            url,
            edited_at,
        } = file;
        let meta = TaskAttachment {
            id,
            name: name.to_string(),
            mime: mime.to_string(),
            size,
            uploaded_by: uploaded_by.name.to_string(),
            token_name: uploaded_by.token_name.map(str::to_string),
            parent_token: uploaded_by.parent_token.cloned(),
            stamp: uploaded_by.role_stamp(),
            created_at: Utc::now().to_rfc3339(),
            sha256,
            url,
            edited_at,
            versions: Vec::new(),
        };
        let added = meta.clone();
        let stored = self.store_attachment(task_id, meta, name, size, uploaded_by);
        if !matches!(stored, Ok(true)) {
            self.files.remove(std::slice::from_ref(&added.id));
        }
        Ok(stored?.then_some(added))
    }

    /// Appends `meta` to the row of `task_id` and logs the upload, returning whether the task
    /// exists.
    fn store_attachment(
        &self,
        task_id: &str,
        meta: TaskAttachment,
        name: &str,
        file_bytes: u64,
        uploaded_by: Actor<'_>,
    ) -> DbResult<bool> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the attachment write")?;
        let owner = task_owner_in(&txn, task_id).context("Failed to read the task owner")?;
        let current =
            read_in::<TaskRow>(&txn, TASKS, task_id).context("Failed to read the task")?;
        if let Some(task) = &current {
            let sha256 = meta.sha256.as_deref();
            if let Some(duplicate) = DuplicateAttachment::among(&task.attachments, name, sha256) {
                return Err(Box::new(duplicate));
            }
        }
        if let Some(board) =
            task_board_in(&txn, task_id).context("Failed to read the task board")?
        {
            txn_refuse_board_over_bytes(&txn, &board, file_bytes)?;
        }
        let found = {
            let mut tbl = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            match current {
                Some(mut task) => {
                    if let Some(owner) = &owner {
                        let after = task.attachments.len() + 1;
                        txn_refuse_over_quota(&txn, owner, Quota::AttachmentsPerTask, after)?;
                        txn_refuse_over_bytes(&txn, owner, file_bytes, 0)?;
                        txn_count_usage(&txn, owner, file_bytes, 0)
                            .context("Failed to count the attachment bytes")?;
                    }
                    let held = serde_json::to_vec(&task)
                        .context("Failed to encode the task")?
                        .len() as u64;
                    task.attachments.push(meta);
                    let detail = format!("Attached \"{name}\"");
                    push_event(&mut task, HistoryKind::AttachmentAdded, detail, uploaded_by);
                    task.updated_at = Some(Utc::now().to_rfc3339());
                    let bytes = serde_json::to_vec(&task)
                        .context("Failed to encode the task")?
                        .len() as u64;
                    refuse_row_past(Bound::TaskRowBytes, MAX_TASK_ROW_BYTES, bytes, held)?;
                    txn_store_task(&txn, &mut tbl, &task, OverQuota::Refuse, uploaded_by)?;
                    true
                }
                None => false,
            }
        };
        txn.commit()
            .context("Failed to commit the attachment write")?;
        Ok(found)
    }

    /// Moves the rows of the legacy `attachment_data` table into attachment files and drops it.
    fn move_legacy_attachments(&self) -> DbResult<()> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the legacy attachment move")?;
        if !has_legacy_attachment_table(
            txn.list_tables()
                .context("Failed to list the tables for the legacy attachment move")?,
        ) {
            return Ok(());
        }
        let mut named = HashSet::new();
        for task in rows_in::<TaskRow, _>(
            &txn.open_table(TASKS)
                .context("Failed to open the tasks table")?,
        )
        .context("Failed to read the tasks for the legacy attachment move")?
        {
            named.extend(task.attachments.into_iter().map(|attachment| attachment.id));
        }
        let (mut moved, mut dropped) = (0_usize, 0_usize);
        {
            let table = txn
                .open_table(LEGACY_ATTACHMENT_DATA)
                .context("Failed to open the legacy attachment table")?;
            for row in table
                .iter()
                .context("Failed to iterate the legacy attachment table")?
            {
                let (id, bytes) = row.context("Failed to read a legacy attachment row")?;
                let id = id.value();
                self.files
                    .check_id(id)
                    .context("Failed to check a legacy attachment id")?;
                if named.contains(id) {
                    self.files
                        .write(id, bytes.value())
                        .context("Failed to write a legacy attachment file")?;
                    moved += 1;
                } else {
                    dropped += 1;
                }
            }
        }
        txn.delete_table(LEGACY_ATTACHMENT_DATA)
            .context("Failed to drop the legacy attachment table")?;
        txn.commit()
            .context("Failed to commit the legacy attachment move")?;
        println!(
            "pomb: Moved {moved} attachments from the database into files. Dropped {dropped} \
             that no task names."
        );
        Ok(())
    }

    /// Deletes the `.part` files a crash left, which happens before the first write of a run, then
    /// reports the complete files no task row names, which it keeps because a restore of an older
    /// backup leaves the files of newer attachments there, and the attachments whose file is
    /// missing.
    fn check_attachment_files(&self) -> DbResult<()> {
        let named = self
            .named_attachments()
            .context("Failed to list the named attachments")?;
        let swept = self
            .files
            .sweep_parts()
            .context("Failed to sweep the unfinished attachment files")?;
        if swept > 0 {
            println!("pomb: removed {swept} unfinished attachment files");
        }
        let unnamed = self
            .files
            .unnamed(&named)
            .context("Failed to list the unnamed attachment files")?;
        if !unnamed.is_empty() {
            println!(
                "pomb: {} attachment files in {} belong to no task and were kept. Remove them \
                 from the Backups section of the settings page once you have checked them",
                unnamed.len(),
                self.files.dir().display()
            );
        }
        let missing = self
            .missing_attachment_files()
            .context("Failed to list the missing attachment files")?;
        if let Some(first) = missing.first() {
            eprintln!(
                "pomb: {} of {} attachments have no file in {}, first {first}. Restore the \
                 attachments directory that belongs to this database, for example from the \
                 backup copy beside the backup that was restored",
                missing.len(),
                named.len(),
                self.files.dir().display()
            );
        }
        Ok(())
    }

    /// Returns the ids of the attachments the task rows name.
    fn named_attachments(&self) -> DbResult<HashSet<String>> {
        let txn = self
            .db
            .begin_read()
            .context("Failed to begin the named attachment read")?;
        named_in(
            &txn.open_table(TASKS)
                .context("Failed to open the tasks table")?,
            &txn.open_table(BIN)
                .context("Failed to open the bin table")?,
        )
    }

    /// Returns how many attachment files no task names and their bytes.
    pub fn unnamed_attachment_files(&self) -> DbResult<UnnamedFiles> {
        let files = self
            .files
            .unnamed(
                &self
                    .named_attachments()
                    .context("Failed to list the named attachments")?,
            )
            .context("Failed to list the unnamed attachment files")?;
        Ok(UnnamedFiles {
            count: files.len(),
            bytes: files.iter().map(|(_, size)| size).sum(),
        })
    }

    /// Deletes the attachment files no task names and returns how many it deleted and their
    /// bytes. A file an upload stores meanwhile is never deleted.
    pub fn remove_unnamed_attachment_files(&self) -> DbResult<UnnamedFiles> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the unnamed attachment removal")?;
        let named = named_in(
            &txn.open_table(TASKS)
                .context("Failed to open the tasks table")?,
            &txn.open_table(BIN)
                .context("Failed to open the bin table")?,
        )
        .context("Failed to list the named attachments")?;
        self.files.remove_unnamed(&named)
    }

    /// Returns the ids of the attachments whose file is missing.
    pub fn missing_attachment_files(&self) -> DbResult<Vec<String>> {
        self.files.missing(
            &self
                .named_attachments()
                .context("Failed to list the named attachments")?,
        )
    }

    /// Returns the bytes of an attachment, [`None`] when no file holds them, and an error for an
    /// id the server did not generate.
    pub fn read_attachment_data(&self, attachment_id: &str) -> DbResult<Option<Vec<u8>>> {
        self.files.read(attachment_id)
    }

    /// Renames an attachment, keeping the extension of its current name, and logs the rename.
    /// Returns [`None`] and writes nothing if the task or the attachment does not exist.
    pub fn rename_attachment(
        &self,
        task_id: &str,
        attachment_id: &str,
        name: &str,
        actor: Actor<'_>,
    ) -> DbResult<Option<TaskAttachment>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the attachment rename")?;
        let renamed = {
            let mut tbl = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            let current: Option<(TaskRow, u64)> = tbl
                .get(task_id)
                .context("Failed to read the task")?
                .map(|guard| {
                    let raw = guard.value();
                    serde_json::from_slice(raw).map(|row| (row, raw.len() as u64))
                })
                .transpose()
                .context("Failed to decode the task")?;
            let Some((mut task, held)) = current else {
                return Ok(None);
            };
            let Some(index) = task.attachments.iter().position(|a| a.id == attachment_id) else {
                return Ok(None);
            };
            let renamed = if task.attachments[index].url.is_some() {
                name.to_string()
            } else {
                TaskAttachment::keep_extension(&task.attachments[index].name, name)
            };
            TextCap::ATTACHMENT_NAME.check(&renamed)?;
            let others: Vec<TaskAttachment> = task
                .attachments
                .iter()
                .filter(|a| a.id != attachment_id)
                .cloned()
                .collect();
            if let Some(duplicate) = DuplicateAttachment::among(&others, &renamed, None) {
                return Err(Box::new(duplicate));
            }
            let attachment = &mut task.attachments[index];
            let detail = format!("Renamed \"{}\" to \"{renamed}\"", attachment.name);
            attachment.name = renamed;
            let updated = attachment.clone();
            push_event(&mut task, HistoryKind::AttachmentRenamed, detail, actor);
            task.updated_at = Some(Utc::now().to_rfc3339());
            let bytes = serde_json::to_vec(&task)
                .context("Failed to encode the task")?
                .len() as u64;
            refuse_row_past(Bound::TaskRowBytes, MAX_TASK_ROW_BYTES, bytes, held)?;
            txn_store_task(&txn, &mut tbl, &task, OverQuota::Allow, actor)
                .context("Failed to store the renamed attachment")?;
            updated
        };
        txn.commit()
            .context("Failed to commit the attachment rename")?;
        Ok(Some(renamed))
    }

    /// Deletes an attachment's row, logs it and removes its file once that write commits. Returns
    /// false, writing nothing, when the task or the attachment does not exist.
    pub fn delete_attachment(
        &self,
        task_id: &str,
        attachment_id: &str,
        actor: Actor<'_>,
    ) -> DbResult<bool> {
        let mut removed = Vec::new();
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the attachment delete")?;
        {
            let mut tbl = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            let current: Option<TaskRow> = tbl
                .get(task_id)
                .context("Failed to read the task")?
                .map(|guard| serde_json::from_slice(guard.value()))
                .transpose()
                .context("Failed to decode the task")?;
            if let Some(mut task) = current {
                let found = task
                    .attachments
                    .iter()
                    .find(|a| a.id == attachment_id)
                    .map(|a| {
                        let files: Vec<String> = a.file_ids().map(str::to_string).collect();
                        (a.name.clone(), a.stored_bytes(), files)
                    });
                if let Some((name, freed, files)) = found {
                    task.attachments.retain(|a| a.id != attachment_id);
                    removed = files;
                    let detail = format!("Deleted \"{name}\"");
                    push_event(&mut task, HistoryKind::AttachmentDeleted, detail, actor);
                    if task.cover_id.as_deref() == Some(attachment_id) {
                        task.cover_id = None;
                        let detail = format!("Removed \"{name}\" as the cover image");
                        push_event(&mut task, HistoryKind::CoverRemoved, detail, actor);
                    }
                    task.updated_at = Some(Utc::now().to_rfc3339());
                    txn_store_task(&txn, &mut tbl, &task, OverQuota::Allow, actor)
                        .context("Failed to store the task")?;
                    if let Some(owner) = txn_column_owner(&txn, &task.column_id)
                        .context("Failed to find the column owner")?
                    {
                        txn_count_usage(&txn, &owner, 0, freed)
                            .context("Failed to count the freed attachment bytes")?;
                    }
                }
            }
        }
        txn.commit()
            .context("Failed to commit the attachment delete")?;
        self.files.remove(&removed);
        Ok(!removed.is_empty())
    }

    /// Makes an image attachment the task's cover, or stops it being the cover, and logs the
    /// change. Returns [`None`] when the task does not exist and `false` when it holds no such
    /// image attachment.
    pub fn set_cover(
        &self,
        task_id: &str,
        attachment_id: &str,
        cover: CoverChange,
        actor: Actor<'_>,
    ) -> DbResult<Option<bool>> {
        self.apply_task_change(task_id, actor, |task| {
            let Some(name) = task
                .attachments
                .iter()
                .find(|a| a.id == attachment_id && a.is_image())
                .map(|a| a.name.clone())
            else {
                return (false, false);
            };
            if (task.cover_id.as_deref() == Some(attachment_id)) == (cover == CoverChange::Set) {
                return (true, false);
            }
            if cover == CoverChange::Set {
                task.cover_id = Some(attachment_id.to_string());
                let detail = format!("Set \"{name}\" as the cover image");
                push_event(task, HistoryKind::CoverSet, detail, actor);
            } else {
                task.cover_id = None;
                let detail = format!("Removed \"{name}\" as the cover image");
                push_event(task, HistoryKind::CoverRemoved, detail, actor);
            }
            (true, true)
        })
    }

    /// Runs `f` on one task inside a single write transaction, storing the
    /// row (with `updated_at` stamped) when `f` reports a change. When it
    /// reports none, nothing is written. Returns None when the task does
    /// not exist.
    pub fn apply_task_change<R, F>(
        &self,
        task_id: &str,
        actor: Actor<'_>,
        f: F,
    ) -> DbResult<Option<R>>
    where
        F: FnOnce(&mut TaskRow) -> (R, bool),
    {
        self.change_task(task_id, false, ChildLinks::Keep, actor, |task, _| {
            let (result, changed) = f(task);
            (result, RowWrite::stamp_if(changed))
        })
    }

    /// [`Db::apply_task_change`] for changes that depend on the task's
    /// board: `f` also gets the [`TaskContext`], read in the same
    /// transaction.
    pub fn apply_task_change_in_board<R, F>(
        &self,
        task_id: &str,
        children: ChildLinks,
        actor: Actor<'_>,
        f: F,
    ) -> DbResult<Option<R>>
    where
        F: FnOnce(&mut TaskRow, &TaskContext) -> (R, bool),
    {
        self.change_task(task_id, true, children, actor, |task, context| {
            let (result, changed) = f(task, context);
            (result, RowWrite::stamp_if(changed))
        })
    }

    /// Runs `f` on each of `ids` in one write transaction and stores every row with `updated_at`
    /// stamped. The first task `f` refuses ends the run with its error and writes nothing, and a
    /// missing task does the same. With `Commit::Discard` the run ends without a commit even when every
    /// task changed, so it checks and writes nothing.
    pub fn apply_tasks_change<E, F>(
        &self,
        ids: &[String],
        write: BulkWrite,
        actor: Actor<'_>,
        mut f: F,
    ) -> DbResult<ChangeOutcome<E>>
    where
        F: FnMut(&mut TaskRow, &TaskContext) -> Result<(), E>,
    {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the bulk task change")?;
        for id in ids {
            let mut tbl = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            let Some(mut task) = task_in(&tbl, id).context("Failed to read the task")? else {
                return Ok(ChangeOutcome::NotFound);
            };
            if !task.fence_allows(write.fence) {
                return Ok(ChangeOutcome::StaleFence);
            }
            let context =
                task_context_in(&txn, &task).context("Failed to read the task context")?;
            if let Err(error) = f(&mut task, &context) {
                return Ok(ChangeOutcome::Refused(error));
            }
            task.updated_at = Some(Utc::now().to_rfc3339());
            txn_store_task(&txn, &mut tbl, &task, OverQuota::Refuse, actor)?;
        }
        write.commit.finish(txn)?;
        Ok(ChangeOutcome::Changed)
    }

    fn change_task<R, F>(
        &self,
        task_id: &str,
        with_context: bool,
        children: ChildLinks,
        actor: Actor<'_>,
        f: F,
    ) -> DbResult<Option<R>>
    where
        F: FnOnce(&mut TaskRow, &TaskContext) -> (R, RowWrite),
    {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the task change")?;
        let before =
            match read_in::<TaskColumn>(&txn, TASKS, task_id).context("Failed to read the task")? {
                Some(task) if task.kind == TaskKind::Epic && task.closed => Some(
                    blocked_before(&txn, &[task_id.to_string()])
                        .context("Failed to read the blocked states")?,
                ),
                _ => None,
            };
        let result = {
            let mut tbl = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            let Some(mut task) = task_in(&tbl, task_id).context("Failed to read the task")? else {
                return Ok(None);
            };
            let mut context = if with_context {
                task_context_in(&txn, &task).context("Failed to read the task context")?
            } else {
                TaskContext::default()
            };
            if with_context && task.kind == TaskKind::Epic {
                context.child_ids =
                    child_ids_in(&txn, &tbl, task_id).context("Failed to list the child tasks")?;
                context.open_children = open_among(&txn, &tbl, &context.child_ids)
                    .context("Failed to count the open child tasks")?;
            }
            let (result, write) = f(&mut task, &context);
            if matches!(write, RowWrite::Stamp) {
                task.updated_at = Some(Utc::now().to_rfc3339());
            }
            if !matches!(write, RowWrite::Skip) {
                txn_store_task(&txn, &mut tbl, &task, OverQuota::Refuse, actor)?;
                if children == ChildLinks::Remove {
                    txn_unlink_children(&txn, &mut tbl, task_id, actor)
                        .context("Failed to unlink the child tasks")?;
                }
            }
            (result, write)
        };

        // A change that writes nothing commits nothing, so a rejected request leaves the database
        // file untouched.
        match result {
            (result, RowWrite::Skip) => {
                txn.abort()
                    .context("Failed to abort the unchanged task write")?;
                Ok(Some(result))
            }
            (result, _) => {
                if let Some(before) = before {
                    bump_flipped(&txn, &before, &[task_id.to_string()])
                        .context("Failed to update the blocked tasks")?;
                }
                txn.commit().context("Failed to commit the task change")?;
                Ok(Some(result))
            }
        }
    }

    /// Sets whether an epic is closed, with a `closed` or `reopened` history event, in one write
    /// transaction. It leaves the column, `completed_at` and the children alone, and stamps
    /// `updated_at` on every dependent whose `blocked` value flips.
    pub fn set_epic_closed(
        &self,
        task_id: &str,
        closed: bool,
        actor: Actor<'_>,
    ) -> DbResult<EpicCloseOutcome> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the epic close")?;
        let before = blocked_before(&txn, &[task_id.to_string()])
            .context("Failed to read the blocked states")?;
        let outcome = {
            let mut tasks = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            let Some(mut task) = task_in(&tasks, task_id).context("Failed to read the task")?
            else {
                return Ok(EpicCloseOutcome::NotFound);
            };
            if task.kind != TaskKind::Epic {
                return Ok(EpicCloseOutcome::NotEpic);
            }
            if task.closed == closed {
                return Ok(EpicCloseOutcome::Unchanged);
            }
            task.closed = closed;
            let (kind, detail) = if closed {
                (HistoryKind::Closed, "Closed the epic")
            } else {
                (HistoryKind::Reopened, "Reopened the epic")
            };
            push_event(&mut task, kind, detail.to_string(), actor);
            task.updated_at = Some(Utc::now().to_rfc3339());
            txn_store_task(&txn, &mut tasks, &task, OverQuota::Refuse, actor)?;
            EpicCloseOutcome::Changed
        };
        bump_flipped(&txn, &before, &[task_id.to_string()])
            .context("Failed to update the blocked tasks")?;
        txn.commit().context("Failed to commit the epic close")?;
        Ok(outcome)
    }

    /// Makes `request.holder` the owner of a task in one write transaction. A task with no live
    /// lease, or with the holder's own, is granted. A live lease of another holder is returned as
    /// [`OwnerOutcome::Held`] unless `request.take_over` is set. A new owner gets the next fence
    /// and starts `since` now. The holder's own live lease keeps its fence and its `since`, and
    /// changes its end and, when one is sent, its role. An epic with a child that is not done is
    /// [`OwnerOutcome::EpicOpen`], counted in the same write.
    pub fn grab_owner(
        &self,
        task_id: &str,
        request: &GrabRequest,
        actor: Actor<'_>,
    ) -> DbResult<OwnerOutcome> {
        let outcome =
            self.change_task(task_id, true, ChildLinks::Keep, actor, |task, context| {
                if !task.is_work() && context.open_children > 0 {
                    return (
                        OwnerOutcome::EpicOpen(context.open_children),
                        RowWrite::Skip,
                    );
                }
                let now = Utc::now();
                let lease = request.ttl_seconds.map(|ttl| lease_end(now, ttl));
                if let Some(live) = task.live_owner(now).cloned() {
                    if live.holder.is_same_as(&request.holder) {
                        return (renew_own_lease(task, request, live, lease), RowWrite::Keep);
                    }
                    if !request.take_over {
                        return (OwnerOutcome::Held(live), RowWrite::Skip);
                    }
                }
                task.claim_fence += 1;
                let owner = Owner {
                    holder: request.holder.clone(),
                    lease_expires_at: lease,
                    role: request.role.clone(),
                    since: Some(now.to_rfc3339()),
                };
                let detail = format!(
                    "Owner grabbed by {} (fence {}){}",
                    owner.holder.label(),
                    task.claim_fence,
                    owner.until_suffix()
                );
                push_event(task, HistoryKind::OwnerGrabbed, detail, actor);
                task.owner = Some(owner.clone());
                (
                    OwnerOutcome::Granted(owner, task.claim_fence),
                    RowWrite::Stamp,
                )
            })?;
        Ok(outcome.unwrap_or(OwnerOutcome::NotFound))
    }

    /// Extends the live lease of `holder` to `ttl_seconds` from now, when `fence` is the task's
    /// latest. A lapsed lease is [`OwnerOutcome::StaleFence`], and the lease of another holder is
    /// [`OwnerOutcome::Held`].
    pub fn renew_owner(
        &self,
        task_id: &str,
        holder: &OwnerHolder,
        fence: u64,
        ttl_seconds: i64,
        role: Option<&str>,
    ) -> DbResult<OwnerOutcome> {
        let outcome = self.change_task(
            task_id,
            false,
            ChildLinks::Keep,
            Actor::SYSTEM,
            |task, _| {
                let now = Utc::now();
                let Some(owner) = task.owner.as_mut().filter(|owner| owner.is_live(now)) else {
                    return (OwnerOutcome::StaleFence, RowWrite::Skip);
                };
                if fence != task.claim_fence {
                    return (OwnerOutcome::StaleFence, RowWrite::Skip);
                }
                if owner.holder != *holder {
                    return (OwnerOutcome::Held(owner.clone()), RowWrite::Skip);
                }
                owner.lease_expires_at = Some(lease_end(now, ttl_seconds));
                if let Some(role) = role {
                    owner.role = Some(role.to_string());
                }
                let renewed = owner.clone();
                (OwnerOutcome::Granted(renewed, fence), RowWrite::Keep)
            },
        )?;
        Ok(outcome.unwrap_or(OwnerOutcome::NotFound))
    }

    /// Ends the live lease of `holder`, which keeps the name, when `fence` is the task's latest.
    /// With no live lease, any fence the task has issued counts as already released.
    pub fn release_owner(
        &self,
        task_id: &str,
        holder: &OwnerHolder,
        fence: u64,
        actor: Actor<'_>,
    ) -> DbResult<OwnerOutcome> {
        let outcome = self.apply_task_change(task_id, actor, |task| {
            let now = Utc::now();
            let Some(live) = task.owner.clone().filter(|owner| owner.is_live(now)) else {
                let outcome = if (1..=task.claim_fence).contains(&fence) {
                    OwnerOutcome::Released
                } else {
                    OwnerOutcome::StaleFence
                };
                return (outcome, false);
            };
            if fence != task.claim_fence {
                return (OwnerOutcome::StaleFence, false);
            }
            if live.holder != *holder {
                return (OwnerOutcome::Held(live), false);
            }
            end_lease(task, now);
            let detail = format!("Owner {} (fence {fence}) released", live.holder.label());
            push_event(task, HistoryKind::OwnerReleased, detail, actor);
            (OwnerOutcome::Released, true)
        })?;
        Ok(outcome.unwrap_or(OwnerOutcome::NotFound))
    }

    /// Distinct labels of a board: task labels, time entry labels, and the labels its settings
    /// highlight or keep, sorted. Powers the "Add labels..." suggestions (KanbanFlow parity) and
    /// the filter.
    pub fn board_labels(&self, board_id: &str) -> DbResult<Vec<String>> {
        let mut labels: BTreeSet<String> = self
            .board_label_counts(board_id)
            .context("Failed to count the board labels")?
            .into_keys()
            .collect();
        self.visit_board_tasks(board_id, |task: TaskLabels| {
            if !task.kind.is_work() {
                return Ok(());
            }
            for entry in self
                .list_entries(&task.id)
                .context("Failed to list the time entries")?
            {
                labels.extend(entry.labels);
            }
            Ok(())
        })
        .context("Failed to visit the board tasks")?;
        Ok(labels.into_iter().collect())
    }

    /// Returns each label of board `board_id` with the number of tasks carrying it: the labels on
    /// its tasks, plus the ones its settings highlight or keep, which may count 0.
    pub fn board_label_counts(&self, board_id: &str) -> DbResult<BTreeMap<String, usize>> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        self.visit_board_tasks(board_id, |task: TaskLabels| {
            if !task.kind.is_work() {
                return Ok(());
            }
            for label in task.labels {
                *counts.entry(label).or_default() += 1;
            }
            Ok(())
        })
        .context("Failed to visit the board tasks")?;
        if let Some(board) = self.board(board_id).context("Failed to read the board")? {
            let settings = LabelSettings::from_config(&board.config_json);
            let kept = settings
                .highlights
                .into_iter()
                .map(|highlight| highlight.label)
                .chain(settings.added);
            for label in kept {
                counts.entry(label).or_default();
            }
        }
        Ok(counts)
    }

    /// Renames the label `old` to `new` on board `board_id` in one write transaction: on every
    /// task of the board, in the recycle bin and on the time entries of both, in the board's
    /// highlights and added labels, and in the locked labels and label move rules of its column
    /// rules. A task that holds both labels keeps one.
    ///
    /// Nothing is written when the board does not carry `old` ([`LabelRename::Missing`]) or
    /// already carries `new` ([`LabelRename::Taken`]). The recycle bin counts as carrying a label.
    ///
    /// # Errors
    ///
    /// Returns an error when a read or the write fails.
    pub fn rename_board_label(
        &self,
        board_id: &str,
        old: &str,
        new: &str,
        actor: Actor<'_>,
    ) -> DbResult<LabelRename> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the label rename")?;
        let Some(mut board) =
            txn_read_one::<BoardRow>(&txn, BOARDS, board_id).context("Failed to read the board")?
        else {
            return Ok(LabelRename::Missing);
        };

        // Refuse a label the board lacks and a name it already has
        let mut holders =
            txn_label_holders(&txn, board_id).context("Failed to read the label holders")?;
        let mut settings = LabelSettings::from_config(&board.config_json);
        if !holders.carries(&settings, old) {
            return Ok(LabelRename::Missing);
        }
        if holders.carries(&settings, new) {
            return Ok(LabelRename::Taken);
        }

        // Rename the label on the board's tasks and time entries
        let fold_case = !holders.spells_otherwise(old);
        let now = Utc::now().to_rfc3339();
        {
            let mut table = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            for task in &mut holders.tasks {
                if rename_label(&mut task.labels, old, new) {
                    task.updated_at = Some(now.clone());
                    txn_store_task(&txn, &mut table, task, OverQuota::Allow, actor)
                        .context("Failed to store a renamed task")?;
                }
            }
        }
        for entry in &mut holders.entries {
            if rename_label(&mut entry.labels, old, new) {
                txn_store_entry(&txn, entry, OverQuota::Allow)
                    .context("Failed to store a renamed time entry")?;
            }
        }
        txn_rename_bin_labels(&txn, board_id, old, new)
            .context("Failed to rename the label in the bin")?;

        // Rename it in the board's label settings and column rules
        let mut bag: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&board.config_json).unwrap_or_default();
        if settings.rename(old, new) {
            bag.insert(CONFIG_KEY.to_string(), settings.to_config_value());
        }
        let mut column_rules = rules::ColumnRules::from_config(&board.config_json);
        if column_rules.rename_label(old, new, fold_case) {
            bag.insert(
                rules::CONFIG_KEY.to_string(),
                column_rules.to_config_value(),
            );
        }
        board.config_json =
            serde_json::to_string(&bag).context("Failed to write the board config")?;
        txn_store_board(&txn, &board, OverQuota::Allow).context("Failed to store the board")?;
        txn.commit().context("Failed to commit the label rename")?;
        Ok(LabelRename::Renamed)
    }

    /// Adds the label `label` to the added labels of board `board_id` in one write transaction.
    ///
    /// Nothing is written when the board already carries the label ([`LabelAdd::Taken`]) or keeps
    /// [`MAX_ADDED`] added labels ([`LabelAdd::Full`]).
    ///
    /// # Errors
    ///
    /// Returns an error when a read or the write fails.
    pub fn add_board_label(&self, board_id: &str, label: &str) -> DbResult<LabelAdd> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the label add")?;
        let Some(mut board) =
            txn_read_one::<BoardRow>(&txn, BOARDS, board_id).context("Failed to read the board")?
        else {
            return Ok(LabelAdd::Missing);
        };
        let holders =
            txn_label_holders(&txn, board_id).context("Failed to read the label holders")?;
        let mut settings = LabelSettings::from_config(&board.config_json);
        if holders.carries(&settings, label) {
            return Ok(LabelAdd::Taken);
        }
        if settings.added.len() >= MAX_ADDED {
            return Ok(LabelAdd::Full);
        }
        settings.added.push(label.to_string());
        let mut bag: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&board.config_json).unwrap_or_default();
        bag.insert(CONFIG_KEY.to_string(), settings.to_config_value());
        board.config_json =
            serde_json::to_string(&bag).context("Failed to write the board config")?;
        txn_store_board(&txn, &board, OverQuota::Allow).context("Failed to store the board")?;
        txn.commit().context("Failed to commit the label add")?;
        Ok(LabelAdd::Added)
    }

    /// Deletes the label `label` from board `board_id` in one write transaction: from every task
    /// of the board, from the recycle bin and the time entries of both, from the board's
    /// highlights and added labels, and from the locked labels and label move rules of its column
    /// rules. Returns false, writing nothing, when the board does not carry the label.
    ///
    /// # Errors
    ///
    /// Returns an error when a read or the write fails.
    pub fn delete_board_label(
        &self,
        board_id: &str,
        label: &str,
        actor: Actor<'_>,
    ) -> DbResult<bool> {
        // Open the write and read the board
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the label delete")?;
        let Some(mut board) =
            txn_read_one::<BoardRow>(&txn, BOARDS, board_id).context("Failed to read the board")?
        else {
            return Ok(false);
        };

        // Refuse a label the board lacks
        let mut holders =
            txn_label_holders(&txn, board_id).context("Failed to read the label holders")?;
        let mut settings = LabelSettings::from_config(&board.config_json);
        if !holders.carries(&settings, label) {
            return Ok(false);
        }

        // Drop the label from the board's tasks and time entries
        let fold_case = !holders.spells_otherwise(label);
        let now = Utc::now().to_rfc3339();
        {
            let mut table = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            for task in &mut holders.tasks {
                if remove_label(&mut task.labels, label) {
                    task.updated_at = Some(now.clone());
                    txn_store_task(&txn, &mut table, task, OverQuota::Allow, actor)
                        .context("Failed to store a relabelled task")?;
                }
            }
        }
        for entry in &mut holders.entries {
            if remove_label(&mut entry.labels, label) {
                txn_store_entry(&txn, entry, OverQuota::Allow)
                    .context("Failed to store a relabelled time entry")?;
            }
        }
        txn_remove_bin_label(&txn, board_id, label)
            .context("Failed to drop the label from the bin")?;

        // Drop it from the board's label settings and column rules
        let mut bag: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&board.config_json).unwrap_or_default();
        if settings.remove(label) {
            bag.insert(CONFIG_KEY.to_string(), settings.to_config_value());
        }
        let mut column_rules = rules::ColumnRules::from_config(&board.config_json);
        if column_rules.remove_label(label, fold_case) {
            bag.insert(
                rules::CONFIG_KEY.to_string(),
                column_rules.to_config_value(),
            );
        }
        board.config_json =
            serde_json::to_string(&bag).context("Failed to write the board config")?;
        txn_store_board(&txn, &board, OverQuota::Allow).context("Failed to store the board")?;
        txn.commit().context("Failed to commit the label delete")?;
        Ok(true)
    }

    /// Deletes a time entry and writes a `time_deleted` event on its task, if the task exists, in
    /// one write, past the stored-bytes quota so a full account can still free space. Returns false
    /// when the entry does not exist.
    pub fn delete_entry(&self, entry_id: &str, actor: Actor<'_>) -> DbResult<bool> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the time entry delete")?;
        if !Self::delete_entry_in(&txn, entry_id, actor)
            .context("Failed to delete the time entry")?
        {
            return Ok(false);
        }
        txn.commit()
            .context("Failed to commit the time entry delete")?;
        Ok(true)
    }

    /// Deletes every time entry of the task `task_id` that `account` logged and whose `kind` is
    /// `kind`, each with its own `time_deleted` event, in one write transaction. Returns how many
    /// entries went.
    pub fn delete_task_entries_of_kind(
        &self,
        account: &AccountId,
        task_id: &str,
        kind: EntryKind,
        actor: Actor<'_>,
    ) -> DbResult<usize> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the time entry delete")?;
        let mut ids = Vec::new();
        for entry_id in txn_mmap_get(&txn, ENTRIES_BY_TASK, task_id)
            .context("Failed to list the time entries")?
        {
            if let Some(entry) = txn_read_one::<TimeEntryRow>(&txn, TIME_ENTRIES, &entry_id)
                .context("Failed to read the time entry")?
                && entry.account_id == account.as_str()
                && entry.kind == kind.as_str()
            {
                ids.push(entry_id);
            }
        }
        for entry_id in &ids {
            Self::delete_entry_in(&txn, entry_id, actor)
                .context("Failed to delete the time entry")?;
        }
        txn.commit()
            .context("Failed to commit the time entry delete")?;
        Ok(ids.len())
    }

    /// Deletes the time entry `entry_id` inside `txn` and writes its `time_deleted` event, and
    /// returns false when the entry does not exist.
    fn delete_entry_in(txn: &WriteTxn<'_>, entry_id: &str, actor: Actor<'_>) -> DbResult<bool> {
        let Some(entry) = txn_read_one::<TimeEntryRow>(txn, TIME_ENTRIES, entry_id)
            .context("Failed to read the time entry")?
        else {
            return Ok(false);
        };
        let before = txn_account_minutes(txn, &entry.account_id, &entry.task_id)
            .context("Failed to total the account minutes")?;
        {
            let mut tbl = txn
                .open_table(TIME_ENTRIES)
                .context("Failed to open the time entries table")?;
            txn_remove_entry(txn, &mut tbl, entry_id).context("Failed to remove a time entry")?;
        }
        mmap_remove(txn, ENTRIES_BY_TASK, &entry.task_id, entry_id)
            .context("Failed to unindex the time entry")?;
        if !entry.task_id.is_empty() {
            let change = EventChange {
                from: Some(format_minutes(before)),
                to: Some(format_minutes((before - entry.minutes).max(0))),
            };
            let detail = format!("Deleted a {}m time entry", entry.minutes);
            txn_push_task_event(
                txn,
                &entry.task_id,
                HistoryKind::TimeDeleted,
                &detail,
                actor,
                change,
                EventCharge {
                    paid_by: None,
                    over: OverQuota::Allow,
                },
            )
            .context("Failed to log the time entry delete")?;
        }
        Ok(true)
    }

    /// Moves a task to a new column/swimlane/position. Crossing into a done column stamps
    /// `completed_at`, and landing in a column that is not done clears it. The moved task is
    /// inserted at the client-sent index with its siblings renumbered densely around it, and the
    /// old cell is renumbered when it differs. Every read and write happens in one write
    /// transaction. A refused move is an error naming the outcome.
    pub fn move_task(
        &self,
        id: &str,
        column_id: &str,
        swimlane_id: Option<&str>,
        position: f64,
    ) -> DbResult<()> {
        let guards = MoveGuards::default();
        match self.move_task_logged(id, column_id, swimlane_id, position, guards, Actor::SYSTEM)? {
            MoveOutcome::Moved | MoveOutcome::MovedOver(_) => Ok(()),
            MoveOutcome::NotFound => Err(format!("task not found: {id}").into()),
            outcome => Err(format!("move refused: {outcome:?}").into()),
        }
    }

    /// [`Db::move_task`] with the checks in `guards`. Every read the move depends on, the checks,
    /// the move, both cells' renumbering, the field carry, the readiness bump, and the history
    /// event share one write transaction.
    pub fn move_task_logged(
        &self,
        id: &str,
        column_id: &str,
        swimlane_id: Option<&str>,
        position: f64,
        guards: MoveGuards<'_>,
        actor: Actor<'_>,
    ) -> DbResult<MoveOutcome> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the task move")?;
        let outcome = Self::move_in(&txn, id, column_id, swimlane_id, position, guards, actor)?;
        if outcome.moved() {
            txn.commit().context("Failed to commit the task move")?;
        }
        Ok(outcome)
    }

    /// Moves every task in `ids` into one cell, the first at `position` and each next one right
    /// after the one before, so the tasks keep the order given. The moves share one write
    /// transaction: when any task is missing, none moves. A move to another column logs the same
    /// `moved` event a single move does, and with `WipCheck::Enforce` a task that would pass the
    /// target column's or limit group's limit moves none, unless the board's limit mode is
    /// `warn`: then it moves and [`BulkMoved::over`] names the limit. With `Commit::Discard` every
    /// move runs and the transaction ends without a commit.
    pub fn move_tasks_logged(
        &self,
        ids: &[String],
        column_id: &str,
        swimlane_id: Option<&str>,
        position: f64,
        run: BulkMove,
        actor: Actor<'_>,
    ) -> DbResult<BulkMoved> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the bulk task move")?;
        let mut over = Vec::new();
        for (offset, id) in ids.iter().enumerate() {
            let Some(task) =
                txn_read_one::<TaskRow>(&txn, TASKS, id).context("Failed to read the task")?
            else {
                return Ok(BulkMoved::stopped(MoveOutcome::NotFound));
            };
            let target: ColumnRow = txn_read_one(&txn, COLUMNS, column_id)
                .context("Failed to read the target column")?
                .ok_or_else(|| format!("unknown column: {column_id}"))
                .context("Failed to find the target column")?;
            let source: Option<ColumnRow> = txn_read_one(&txn, COLUMNS, &task.column_id)
                .context("Failed to read the source column")?;
            let detail = (task.column_id != column_id).then(|| {
                let from = source
                    .as_ref()
                    .map_or("a column", |column| column.name.as_str());
                format!("Moved from {from} to {}", target.name)
            });
            let guards = MoveGuards {
                event: detail.as_deref(),
                batch: &ids[offset + 1..],
                enforce_wip: run.wip == WipCheck::Enforce,
                fence: run.write.fence,
                ..MoveGuards::default()
            };
            let at = position + offset as f64;
            let outcome = Self::move_in(&txn, id, column_id, swimlane_id, at, guards, actor)?;
            if !outcome.moved() {
                return Ok(BulkMoved::stopped(outcome));
            }
            if let MoveOutcome::MovedOver(limit) = outcome {
                over.push((id.clone(), limit));
            }
        }
        run.write.commit.finish(txn)?;
        Ok(BulkMoved {
            outcome: MoveOutcome::Moved,
            over,
        })
    }

    /// Moves one task inside the caller's write transaction, which the caller commits when the
    /// outcome is [`MoveOutcome::Moved`] or [`MoveOutcome::MovedOver`] and drops otherwise. A
    /// sibling whose position changes in the source or target cell is stamped with `updated_at`.
    fn move_in(
        txn: &WriteTxn<'_>,
        id: &str,
        column_id: &str,
        swimlane_id: Option<&str>,
        position: f64,
        guards: MoveGuards<'_>,
        actor: Actor<'_>,
    ) -> DbResult<MoveOutcome> {
        let Some(task) =
            txn_read_one::<TaskRow>(txn, TASKS, id).context("Failed to read the task")?
        else {
            return Ok(MoveOutcome::NotFound);
        };
        let target: ColumnRow = txn_read_one(txn, COLUMNS, column_id)
            .context("Failed to read the target column")?
            .ok_or_else(|| format!("unknown column: {column_id}"))
            .context("Failed to find the target column")?;
        let guarded = task.kind == TaskKind::Epic
            && !guards.skip_epic_guard
            && task.column_id != column_id
            && (target.is_done
                || (target.wip_limit.is_some()
                    && target.wip_limit_applies(
                        txn_points_board(txn, &target.board_id)
                            .context("Failed to read the board's estimate mode")?,
                    )));
        if guarded {
            let finishing = if target.is_done { guards.batch } else { &[] };
            let count = txn_open_children(txn, id, finishing)
                .context("Failed to count the open child tasks")?;
            if count > 0 {
                return Ok(MoveOutcome::OpenChildren { count });
            }
        }
        if !task.fence_allows(guards.fence) {
            return Ok(MoveOutcome::StaleFence);
        }
        let old_column_id = task.column_id.clone();
        let old_swimlane_id = task.swimlane_id.clone();

        let over = if guards.enforce_wip {
            txn_wip_refusal(txn, &task, &target, Some(&old_column_id))
                .context("Failed to check the work in progress limit")?
        } else {
            None
        };
        if let Some(refusal) = over
            && txn_limit_mode(txn, &target.board_id).context("Failed to read the limit mode")?
                == LimitMode::Refuse
        {
            return Ok(refusal.into());
        }

        let old_column: Option<ColumnRow> = txn_read_one(txn, COLUMNS, &old_column_id)
            .context("Failed to read the source column")?;
        let was_done = old_column
            .as_ref()
            .map(|column| column.is_done)
            .unwrap_or(false);
        let completed_at = match (target.is_done, was_done) {
            _ if !task.is_work() => task.completed_at.clone(),
            (true, false) => Some(Utc::now().to_rfc3339()),
            (true, true) => task.completed_at.clone(),
            (false, _) => None,
        };

        // Keep the current swimlane when the caller doesn't name one. Lanes are per-board, so a
        // cross-board move lands in the target board's first lane instead.
        let crosses_boards = old_column
            .as_ref()
            .is_some_and(|column| column.board_id != target.board_id);
        if let Some(old_column) = old_column.as_ref().filter(|_| crosses_boards) {
            for account in txn_board_accounts(txn, &old_column.board_id)
                .context("Failed to list the board accounts")?
            {
                let kept = role_in(txn, &AccountId::new(account.clone()), &target.board_id)
                    .context("Failed to read the board role")?;
                if !matches!(kept, Some(role) if role >= BoardRole::Member) {
                    txn_clear_timer_if(txn, &account, |task_id| task_id == id)
                        .context("Failed to clear the timer")?;
                }
            }
        }
        if crosses_boards {
            let held = txn_board_task_count(txn, &target.board_id)
                .context("Failed to count the board tasks")?;
            txn_refuse_board_over_quota(txn, &target.board_id, Quota::TasksPerBoard, held + 1)?;
        }
        let new_swimlane_id = match swimlane_id {
            Some(lane) => Some(lane.to_string()),
            None if crosses_boards => {
                let mut lanes: Vec<SwimlaneRow> =
                    txn_indexed_rows(txn, SWIMLANES_BY_BOARD, &target.board_id, SWIMLANES)
                        .context("Failed to read the target swimlanes")?;
                lanes.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
                first_unarchived_lane_id(&lanes)
            }
            None => old_swimlane_id.clone(),
        };
        let cell_changed =
            column_id != old_column_id || new_swimlane_id.as_deref() != old_swimlane_id.as_deref();
        let before =
            blocked_around(txn, &[id.to_string()]).context("Failed to read the blocked states")?;

        // Custom field values only travel to a board that defines the same
        // key and accepts the value.
        let target_fields = if crosses_boards {
            board_fields_in(txn, &target.board_id)
                .context("Failed to read the target board fields")?
        } else {
            Vec::new()
        };

        let number = match task.number {
            Some(_) if crosses_boards => txn_take_task_number(txn, &target.board_id)
                .context("Failed to take a task number on the target board")?
                .or_else(|| task.number.clone()),
            _ => task.number.clone(),
        };

        // Colors are per board, so a cross-board move takes the target board's color of the same
        // value, else its default.
        let color_id = match task.color_id.as_deref() {
            Some(color_id) if crosses_boards => {
                let value = txn_read_one::<ColorRow>(txn, TASK_COLORS, color_id)
                    .context("Failed to read the task color")?
                    .map(|color| color.value);
                let colors = txn_board_colors(txn, &target.board_id)
                    .context("Failed to read the target board colors")?;
                colors
                    .iter()
                    .find(|color| Some(&color.value) == value.as_ref())
                    .or_else(|| colors.iter().find(|color| color.is_default))
                    .map(|color| color.id.clone())
            }
            _ => task.color_id.clone(),
        };

        // Explicit index insertion: the target cell's other tasks keep their relative order and the
        // moved task lands exactly at the client-sent index.
        let mut siblings = txn_cell_tasks(txn, column_id, new_swimlane_id.as_deref())
            .context("Failed to read the target cell tasks")?;
        siblings.retain(|sibling| sibling.id != id && !guards.batch.contains(&sibling.id));
        let work = siblings.iter().filter(|sibling| sibling.is_work()).count();
        let work_at = (position.round() as i64).clamp(0, work as i64) as usize;
        let at = siblings
            .iter()
            .enumerate()
            .filter(|(_, sibling)| sibling.is_work())
            .nth(work_at)
            .map_or(siblings.len(), |(index, _)| index);
        let closed = match (target.is_done, was_done) {
            _ if guards.skip_epic_guard => task.closed,
            (true, false) if task.kind == TaskKind::Epic => true,
            (false, true) => false,
            _ => task.closed,
        };
        let closed_changed = closed != task.closed;
        let mut moved = TaskRow {
            closed,
            column_id: column_id.to_string(),
            swimlane_id: new_swimlane_id.clone(),
            position: at as f64,
            completed_at,
            color_id,
            number,

            // The "Added to column" date follows the task across columns, and same-column moves
            // keep the existing stamp
            column_entered_at: if column_id != old_column_id {
                Some(Utc::now().to_rfc3339())
            } else {
                task.column_entered_at.clone()
            },
            updated_at: Some(Utc::now().to_rfc3339()),
            ..task
        };

        // A due target column and a repeat start column belong to the task's old board
        if crosses_boards {
            moved.due_target_column_id = None;
            if let Some(repeat) = moved.due_repeat.as_mut() {
                repeat.start_column_id = None;
            }
            remap_question_choices(txn, &mut moved, &target.board_id)
                .context("Failed to remap the question choices")?;
        }
        let dropped = if crosses_boards {
            carry_fields(&mut moved.fields, &target_fields)
        } else {
            serde_json::Map::new()
        };
        let dropped_note = if dropped.is_empty() {
            String::new()
        } else {
            format!("; dropped fields: {}", serde_json::Value::Object(dropped))
        };
        if closed_changed {
            let (kind, detail) = if closed {
                (HistoryKind::Closed, "Closed the epic")
            } else {
                (HistoryKind::Reopened, "Reopened the epic")
            };
            push_event(&mut moved, kind, detail.to_string(), actor);
        }
        let logged = match guards.event {
            Some(detail) => {
                let detail = format!("{detail}{dropped_note}");
                push_column_event(
                    &mut moved,
                    HistoryKind::Moved,
                    detail,
                    actor,
                    Some(column_id),
                );
                true
            }
            None if !dropped_note.is_empty() => {
                let detail = format!("Moved to another board{dropped_note}");
                push_column_event(
                    &mut moved,
                    HistoryKind::Moved,
                    detail,
                    actor,
                    Some(column_id),
                );
                true
            }
            None => false,
        };
        if logged && column_id != old_column_id {
            let change = EventChange {
                from: old_column.as_ref().map(|column| column.name.clone()),
                to: Some(target.name.clone()),
            };
            record_change(&mut moved, change);
        }
        if crosses_boards {
            let board_name = |board_id: Option<&str>| -> DbResult<Option<String>> {
                let Some(board_id) = board_id else {
                    return Ok(None);
                };
                Ok(txn_read_one::<BoardRow>(txn, BOARDS, board_id)
                    .context("Failed to read the board")?
                    .map(|board| board.name))
            };
            let change = EventChange {
                from: board_name(old_column.as_ref().map(|column| column.board_id.as_str()))
                    .context("Failed to read the source board name")?,
                to: board_name(Some(target.board_id.as_str()))
                    .context("Failed to read the target board name")?,
            };
            let detail = format!(
                "Moved to board {}",
                change.to.as_deref().unwrap_or("(none)")
            );
            push_change_event(&mut moved, HistoryKind::BoardUpdated, detail, actor, change);
        }
        if column_id != old_column_id && !moved.labels.is_empty() {
            let rules = txn_read_one::<BoardRow>(txn, BOARDS, &target.board_id)
                .context("Failed to read the target board")?
                .map(|board| rules::ColumnRules::from_config(&board.config_json))
                .unwrap_or_default();
            let stripped = rules.strips(&old_column_id, column_id, target.is_done, &moved.labels);
            if !stripped.is_empty() {
                let before = moved.labels.clone();
                moved.labels.retain(|label| !stripped.contains(label));
                let (detail, change) = labels_event(&before, &moved.labels);
                push_change_event(
                    &mut moved,
                    HistoryKind::LabelsUpdated,
                    detail,
                    actor,
                    change,
                );
            }
        }
        if new_swimlane_id != old_swimlane_id {
            let lane_name = |lane_id: Option<&str>| -> DbResult<Option<String>> {
                let Some(lane_id) = lane_id else {
                    return Ok(None);
                };
                Ok(txn_read_one::<SwimlaneRow>(txn, SWIMLANES, lane_id)
                    .context("Failed to read the swimlane")?
                    .map(|lane| lane.name))
            };
            let change = EventChange {
                from: lane_name(old_swimlane_id.as_deref())
                    .context("Failed to read the source swimlane name")?,
                to: lane_name(new_swimlane_id.as_deref())
                    .context("Failed to read the target swimlane name")?,
            };
            let detail = format!(
                "Moved to swimlane {}",
                change.to.as_deref().unwrap_or("(none)")
            );
            push_change_event(
                &mut moved,
                HistoryKind::SwimlaneUpdated,
                detail,
                actor,
                change,
            );
        }

        if column_id != old_column_id {
            mmap_remove(txn, TASKS_BY_COLUMN, &old_column_id, id)
                .context("Failed to unindex the task from its old column")?;
            mmap_insert(txn, TASKS_BY_COLUMN, column_id, id)
                .context("Failed to index the task in its new column")?;
        }
        {
            let mut tbl = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            let quota = if guards.allow_over_quota {
                OverQuota::Allow
            } else {
                OverQuota::Refuse
            };
            txn_store_task(txn, &mut tbl, &moved, quota, actor)?;
            for (index, mut sibling) in siblings.into_iter().enumerate() {
                let dense = (if index >= at { index + 1 } else { index }) as f64;
                if sibling.position == dense {
                    continue;
                }
                sibling.position = dense;
                sibling.updated_at = Some(Utc::now().to_rfc3339());
                txn_store_task(txn, &mut tbl, &sibling, OverQuota::Allow, actor)
                    .context("Failed to store a renumbered sibling task")?;
            }
        }
        if cell_changed {
            txn_renumber_cell(txn, &old_column_id, old_swimlane_id.as_deref())
                .context("Failed to renumber the old cell")?;
        }
        bump_flipped(txn, &before, &[id.to_string()])
            .context("Failed to update the blocked tasks")?;
        if column_id != old_column_id {
            demote_to_waiting(txn, id, None)
                .context("Failed to move the blocked task to Waiting")?;
        }
        Ok(over.map_or(MoveOutcome::Moved, MoveOutcome::MovedOver))
    }

    /// Rewrites positions in one column x swimlane cell as dense 0..n ordering.
    pub fn renumber_cell(&self, column_id: &str, swimlane_id: Option<&str>) -> DbResult<()> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the cell renumber")?;
        txn_renumber_cell(&txn, column_id, swimlane_id).context("Failed to renumber the cell")?;
        txn.commit().context("Failed to commit the cell renumber")?;
        Ok(())
    }

    /// Every task on a board with minutes filled in, ordered for rendering:
    /// column position, swimlane position (no swimlane sorts last), task
    /// position, task id.
    pub fn board_tasks(&self, board_id: &str) -> DbResult<Vec<TaskRow>> {
        let lanes = self
            .lane_positions(board_id)
            .context("Failed to read the swimlane positions")?;
        let mut out = Vec::new();
        for column in &self
            .list_columns(board_id)
            .context("Failed to list the columns")?
        {
            let mut tasks = Vec::new();
            for task_id in mmap_get(&self.db, TASKS_BY_COLUMN, &column.id)
                .context("Failed to list the tasks of a column")?
            {
                if let Some(task) = self
                    .board_task(&task_id)
                    .context("Failed to read a board task")?
                {
                    tasks.push(task);
                }
            }
            tasks.sort_by_cached_key(|task| {
                CellOrder::of(
                    &lanes,
                    task.id.clone(),
                    task.swimlane_id.as_deref(),
                    task.position,
                )
            });
            out.extend(tasks);
        }
        Ok(out)
    }

    /// Returns the ids of a board's tasks in the order of [`Db::board_tasks`]. Each task is read
    /// and dropped in turn, so the board is never held whole.
    pub fn board_task_ids(&self, board_id: &str) -> DbResult<Vec<String>> {
        let lanes = self
            .lane_positions(board_id)
            .context("Failed to read the swimlane positions")?;
        let columns: HashMap<String, usize> = self
            .list_columns(board_id)
            .context("Failed to list the columns")?
            .into_iter()
            .enumerate()
            .map(|(index, column)| (column.id, index))
            .collect();
        let mut keys = Vec::new();
        self.visit_board_tasks(board_id, |task: TaskPlace| {
            let column = columns.get(&task.column_id).copied().unwrap_or(usize::MAX);
            let order = CellOrder::of(&lanes, task.id, task.swimlane_id.as_deref(), task.position);
            keys.push((column, order));
            Ok(())
        })
        .context("Failed to read the board tasks")?;
        keys.sort();
        Ok(keys.into_iter().map(|(_, key)| key.id).collect())
    }

    /// Hands every task on a board to `visit`, read as `T`, one at a time and in no set order, so
    /// the board is never held whole and a `T` naming only some fields reads only those.
    pub fn visit_board_tasks<T: DeserializeOwned>(
        &self,
        board_id: &str,
        mut visit: impl FnMut(T) -> DbResult<()>,
    ) -> DbResult<()> {
        for column in self
            .list_columns(board_id)
            .context("Failed to list the columns")?
        {
            for task_id in mmap_get(&self.db, TASKS_BY_COLUMN, &column.id)
                .context("Failed to list the tasks of a column")?
            {
                if let Some(task) = read_one::<T>(&self.db, TASKS, &task_id)
                    .context("Failed to read a board task")?
                {
                    visit(task)?;
                }
            }
        }
        Ok(())
    }

    /// Returns what links read of task `id`.
    pub fn task_head(&self, id: &str) -> DbResult<Option<TaskHead>> {
        self.task_as(id)
    }

    /// Returns task `id` read as `T`, which reads only the fields `T` names.
    fn task_as<T: DeserializeOwned>(&self, id: &str) -> DbResult<Option<T>> {
        read_one(&self.db, TASKS, id)
    }

    /// Returns task `id` with its minutes filled in, as [`Db::board_tasks`] lists it.
    pub fn board_task(&self, id: &str) -> DbResult<Option<TaskRow>> {
        let Some(mut task) = self.task(id).context("Failed to read the task")? else {
            return Ok(None);
        };
        task.total_minutes = self
            .task_total_minutes(id)
            .context("Failed to total the task minutes")?;
        Ok(Some(task))
    }

    /// Returns the stored position of each of a board's swimlanes by id.
    fn lane_positions(&self, board_id: &str) -> DbResult<HashMap<String, i64>> {
        Ok(self
            .list_swimlanes(board_id)
            .context("Failed to list the swimlanes")?
            .into_iter()
            .map(|lane| (lane.id, lane.position))
            .collect())
    }

    // ---- Time entries ----

    /// Logs `minutes` of manual time on a task for the account that owns it; returns the entry id,
    /// empty when the task does not exist.
    pub fn create_entry(&self, task_id: &str, minutes: i64, note: &str) -> DbResult<String> {
        let owner = {
            let txn = self
                .db
                .begin_read()
                .context("Failed to begin the entry owner read")?;
            task_owner_in(&txn, task_id)
                .context("Failed to read the task owner")?
                .map_or_else(AccountId::ownerless, AccountId::new)
        };
        Ok(self
            .create_entry_full(
                &owner,
                NewTimeEntry {
                    task_id: Some(task_id),
                    started_at: &Utc::now().to_rfc3339(),
                    minutes,
                    seconds: minutes * 60,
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
                },
            )?
            .unwrap_or_default())
    }

    /// Logs `entry` for `account` on its task and its `time_logged` history event, reading
    /// `detail`, in one write, so a failed history write stores no entry. A timer session's entry
    /// is the exception when the task row is at [`MAX_TASK_ROW_BYTES`] (or past it by the
    /// reserve, in a done column): it is stored and only the history event is dropped. A manual
    /// entry is refused at the stored-bytes quota, and a timer session's is stored past it as far
    /// as [`OverQuota::TimerSession`] allows. Returns the entry id, or [`None`] with nothing
    /// written when the entry names no task, the task does not exist or `account` holds no role on
    /// its board.
    pub fn log_task_time(
        &self,
        account: &AccountId,
        entry: NewTimeEntry<'_>,
        detail: &str,
        actor: Actor<'_>,
    ) -> DbResult<Option<String>> {
        self.log_task_time_with(account, entry, detail, actor, Commit::Write)
    }

    /// Logs time as [`Db::log_task_time`] does and ends the write the way `commit` says, so
    /// [`Commit::Discard`] runs every check and refusal of the real write and stores nothing.
    pub fn log_task_time_with(
        &self,
        account: &AccountId,
        entry: NewTimeEntry<'_>,
        detail: &str,
        actor: Actor<'_>,
        commit: Commit,
    ) -> DbResult<Option<String>> {
        let Some(task_id) = entry.task_id else {
            return Ok(None);
        };
        let manual = entry.kind == EntryKind::Manual;
        let over = if manual {
            OverQuota::Refuse
        } else {
            OverQuota::TimerSession
        };
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the time log write")?;
        txn_refuse_stranded(&txn, account)?;
        if task_role_in(&txn, account, task_id)
            .context("Failed to read the task role")?
            .is_none()
        {
            return Ok(None);
        }
        let entry = entry.into_row(
            Uuid::new_v4().to_string(),
            task_id,
            account.as_str().to_string(),
        );
        let before = txn_account_minutes(&txn, &entry.account_id, task_id)
            .context("Failed to total the account minutes")?;
        txn_store_entry(&txn, &entry, over)?;
        mmap_insert(&txn, ENTRIES_BY_TASK, task_id, &entry.id)
            .context("Failed to index the time entry")?;
        let change = EventChange {
            from: Some(format_minutes(before)),
            to: Some(format_minutes(before + entry.minutes)),
        };
        let pushed = txn_push_task_event(
            &txn,
            task_id,
            HistoryKind::TimeLogged,
            detail,
            actor,
            change,
            EventCharge {
                paid_by: Some(account.as_str()),
                over,
            },
        );
        match pushed {
            Ok(true) => {}
            Ok(false) => return Ok(None),
            Err(error)
                if !manual
                    && in_chain::<QuotaExceeded>(&*error)
                        .is_some_and(|refusal| refusal.bound == Bound::TaskRowBytes) => {}
            Err(error) => return Err(error),
        }
        commit.finish(txn)?;
        Ok(Some(entry.id))
    }

    /// Time entries for a task, newest first.
    pub fn list_entries(&self, task_id: &str) -> DbResult<Vec<TimeEntryRow>> {
        let mut entries = Vec::new();
        for entry_id in mmap_get(&self.db, ENTRIES_BY_TASK, task_id)
            .context("Failed to list the time entries of a task")?
        {
            if let Some(entry) = self
                .entry(&entry_id)
                .context("Failed to read a time entry")?
            {
                entries.push(entry);
            }
        }
        entries.sort_by(|a, b| {
            b.started_at
                .cmp(&a.started_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        Ok(entries)
    }

    // ---- Settings & timer ----

    pub fn user_count(&self) -> DbResult<u64> {
        self.table_len(USERS)
    }

    /// Returns how many passkeys are registered.
    pub fn passkey_count(&self) -> DbResult<u64> {
        self.table_len(PASSKEYS)
    }

    /// `account`'s settings; defaults when never saved.
    pub fn settings(&self, account: &AccountId) -> DbResult<Settings> {
        let stored: Option<Settings> = read_one(&self.db, ACCOUNT_SETTINGS, account.as_str())
            .context("Failed to read the settings")?;
        Ok(settings_or_default(stored))
    }

    /// Edits `account`'s settings with `edit` in one write, holding the same caps as
    /// [`Db::update_settings`], and returns what `edit` returns.
    pub fn update_settings_with<R>(
        &self,
        account: &AccountId,
        edit: impl FnOnce(&mut Settings) -> R,
    ) -> DbResult<R> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the settings write")?;
        txn_refuse_stranded(&txn, account)?;
        let stored = txn_read_one::<Settings>(&txn, ACCOUNT_SETTINGS, account.as_str())
            .context("Failed to read the settings")?;
        let mut settings = settings_or_default(stored.clone());
        let edited = edit(&mut settings);
        settings.check_caps(stored.as_ref())?;
        write_one(&txn, ACCOUNT_SETTINGS, account.as_str(), &settings)
            .context("Failed to store the settings")?;
        txn.commit()
            .context("Failed to commit the settings write")?;
        Ok(edited)
    }

    /// Stores `account`'s settings.
    pub fn update_settings(&self, account: &AccountId, settings: &Settings) -> DbResult<()> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the settings write")?;
        txn_refuse_stranded(&txn, account)?;
        let stored = txn_read_one::<Settings>(&txn, ACCOUNT_SETTINGS, account.as_str())
            .context("Failed to read the settings")?;
        let mut settings = settings.clone();
        if let Some(stored) = &stored {
            settings.avatar = stored.avatar.clone();
        }
        settings.check_caps(stored.as_ref())?;
        write_one(&txn, ACCOUNT_SETTINGS, account.as_str(), &settings)
            .context("Failed to store the settings")?;
        txn.commit()
            .context("Failed to commit the settings write")?;
        Ok(())
    }

    /// Returns the backup schedule settings, or their defaults when never saved.
    pub fn backup_settings(&self) -> DbResult<BackupSettings> {
        Ok(read_one(&self.db, SETTINGS, BACKUP_SETTINGS_KEY)
            .context("Failed to read the backup settings")?
            .unwrap_or_default())
    }

    /// Stores the backup schedule settings.
    pub fn update_backup_settings(&self, settings: &BackupSettings) -> DbResult<()> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the backup settings write")?;
        write_one(&txn, SETTINGS, BACKUP_SETTINGS_KEY, settings)
            .context("Failed to store the backup settings")?;
        txn.commit()
            .context("Failed to commit the backup settings write")?;
        Ok(())
    }

    /// Returns the outcome of the latest backup attempt, if there was one.
    pub fn backup_status(&self) -> DbResult<Option<BackupStatus>> {
        read_one(&self.db, SETTINGS, BACKUP_STATUS_KEY)
    }

    /// Stores the outcome of a backup attempt.
    pub fn record_backup_status(&self, status: &BackupStatus) -> DbResult<()> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the backup status write")?;
        write_one(&txn, SETTINGS, BACKUP_STATUS_KEY, status)
            .context("Failed to store the backup status")?;
        txn.commit()
            .context("Failed to commit the backup status write")?;
        Ok(())
    }

    /// Where the database file lives.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns a watch that reports when the store has finished closing, and does not keep it open.
    pub fn close_watch(&self) -> CloseWatch {
        self.db.close_watch()
    }

    /// Writes a copy of the database file to `part` that holds exactly the last committed state,
    /// and flushes it to disk, with a copy of the attachment files in the directory `files`.
    ///
    /// Writers wait until both copies are written, and readers are not blocked. The copy carries
    /// redb's "not closed cleanly" mark, so its first open runs redb's crash repair. Every file a
    /// task row of the copy names is in `files`, along with any file whose attachment a delete has
    /// already removed from the rows.
    pub fn snapshot(&self, part: &Path, files: &Path) -> DbResult<()> {
        self.with_writes_held(|| {
            let mut source = std::fs::File::open(&*self.path)?;
            let mut copy = std::fs::File::create(part)?;
            std::io::copy(&mut source, &mut copy)?;
            copy.sync_all()?;
            self.files.copy_to(files).map(drop)
        })
    }

    /// Returns the directory beside the database file that holds the attachment files.
    pub fn attachments_dir(&self) -> &Path {
        self.files.dir()
    }

    /// Returns the bytes the attachment files hold.
    pub fn attachment_file_bytes(&self) -> DbResult<u64> {
        self.files.bytes()
    }

    /// Runs `work` while no writer can commit, and returns its result.
    ///
    /// A writer that starts meanwhile waits until `work` returns, and nothing `work` leaves
    /// uncommitted is stored.
    pub fn with_writes_held<T>(&self, work: impl FnOnce() -> std::io::Result<T>) -> DbResult<T> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the write hold")?;
        let result = work();
        txn.abort().context("Failed to end the write hold")?;
        result.or_else(|error| {
            let message = format!("Failed to run the work under the write hold: {error}");
            Err(error).context(message)
        })
    }

    /// `account`'s running timer, if one runs.
    pub fn active_timer(&self, account: &AccountId) -> DbResult<Option<ActiveTimer>> {
        read_one(&self.db, ACTIVE_TIMER, account.as_str())
    }

    /// Begins a new timer session for `account` and returns its id. Ids live in memory only and
    /// increase with every start, so two sessions that start in the same second still differ.
    pub fn begin_session(&self, account: &AccountId) -> u64 {
        let id = self.session_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(account.clone(), id);
        id
    }

    /// `account`'s running session id; [`None`] when this process did not start it.
    pub fn current_session(&self, account: &AccountId) -> Option<u64> {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(account)
            .copied()
    }

    /// Returns the lock that serializes `account`'s timer reads and writes.
    fn timer_gate(&self, account: &AccountId) -> Arc<Mutex<()>> {
        let mut gates = self.timer_gates.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(gates.entry(account.clone()).or_default())
    }

    /// Stores `account`'s running timer.
    pub fn set_active_timer(&self, account: &AccountId, timer: &ActiveTimer) -> DbResult<()> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the timer write")?;
        txn_refuse_stranded(&txn, account)?;
        if let Some(task_id) = &timer.task_id {
            txn_refuse_timer_below_member(&txn, account, task_id)?;
        }
        write_one(&txn, ACTIVE_TIMER, account.as_str(), timer)
            .context("Failed to store the active timer")?;
        txn.commit().context("Failed to commit the timer write")?;
        Ok(())
    }

    /// Stops `account`'s timer without logging it.
    pub fn clear_active_timer(&self, account: &AccountId) -> DbResult<()> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the timer clear")?;
        {
            let mut tbl = txn
                .open_table(ACTIVE_TIMER)
                .context("Failed to open the active timer table")?;
            tbl.remove(account.as_str())
                .context("Failed to remove the active timer")?;
        }
        txn.commit().context("Failed to commit the timer clear")?;
        Ok(())
    }

    /// Bumps a task's completed-pomodori counter, even past the stored-bytes quota. No-op when
    /// unknown.
    pub fn record_pomodoro_complete(&self, task_id: &str) -> DbResult<()> {
        mutate_task_as(&self.db, task_id, OverQuota::Allow, Actor::SYSTEM, |task| {
            task.pomodori_completed += 1;
        })
        .context("Failed to record the completed pomodoro")?;
        Ok(())
    }

    /// Bumps a task's interruption counter, even past the stored-bytes quota. No-op when unknown.
    pub fn record_interruption(&self, task_id: &str) -> DbResult<()> {
        mutate_task_as(&self.db, task_id, OverQuota::Allow, Actor::SYSTEM, |task| {
            task.interruptions += 1;
        })
        .context("Failed to record the interruption")?;
        Ok(())
    }

    /// Creates `account`'s time entry with full timer metadata, starting at the RFC3339
    /// `started_at`. A `task_id` of `None` writes a task-less entry (an empty `task_id`); returns
    /// `None` and writes nothing when the named task is gone or belongs to another account. An
    /// entry a timer session records is stored past the stored-bytes quota as far as
    /// [`OverQuota::TimerSession`] allows, so a finished session is not lost to a full account; a
    /// manual one is refused at the quota.
    pub fn create_entry_full(
        &self,
        account: &AccountId,
        entry: NewTimeEntry<'_>,
    ) -> DbResult<Option<String>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the time entry write")?;
        txn_refuse_stranded(&txn, account)?;
        let task_id = match entry.task_id {
            Some(id)
                if task_role_in(&txn, account, id)
                    .context("Failed to read the task role")?
                    .is_some() =>
            {
                id
            }
            Some(_) => return Ok(None),
            None => "",
        };
        let id = Uuid::new_v4().to_string();
        let over = if entry.kind == EntryKind::Manual {
            OverQuota::Refuse
        } else {
            OverQuota::TimerSession
        };
        let row = entry.into_row(id.clone(), task_id, account.as_str().to_string());
        txn_store_entry(&txn, &row, over)?;
        if !task_id.is_empty() {
            mmap_insert(&txn, ENTRIES_BY_TASK, task_id, &id)
                .context("Failed to index the time entry")?;
        }
        txn.commit()
            .context("Failed to commit the time entry write")?;
        Ok(Some(id))
    }

    /// Updates a time entry (date/time, task reassignment, note, labels) and writes a
    /// `time_edited` event on its task and, when it moved, on the task it left, in one write. An
    /// empty `task_id` makes it task-less. Returns false when the entry does not exist; the task
    /// must exist (checked by the caller).
    pub fn update_entry(
        &self,
        entry_id: &str,
        task_id: &str,
        edit: EntryEdit<'_>,
        actor: Actor<'_>,
    ) -> DbResult<bool> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the time entry update")?;
        let tbl = txn
            .open_table(TIME_ENTRIES)
            .context("Failed to open the time entries table")?;
        let existing: Option<TimeEntryRow> = tbl
            .get(entry_id)
            .context("Failed to read the time entry")?
            .map(|v| serde_json::from_slice(v.value()))
            .transpose()
            .context("Failed to decode the time entry")?;
        let mut row = match existing {
            Some(r) => r,
            None => return Ok(false),
        };
        let old_task = row.task_id.clone();
        row.task_id = task_id.to_string();
        row.seconds = edit.seconds;
        row.minutes = edit.seconds / 60;
        row.note = edit.note.to_string();
        row.started_at = edit.started_at.to_string();
        row.labels = edit.labels.to_vec();

        drop(tbl);
        let moved = !old_task.is_empty() && old_task != task_id;
        let before = txn_account_minutes(&txn, &row.account_id, task_id)
            .context("Failed to total the account minutes")?;
        let old_before = if moved {
            Some(
                txn_account_minutes(&txn, &row.account_id, &old_task)
                    .context("Failed to total the account minutes of the old task")?,
            )
        } else {
            None
        };
        txn_store_entry(&txn, &row, OverQuota::Refuse)?;

        // Task-less entries (empty `task_id`) are not in the index
        if old_task != task_id {
            if !old_task.is_empty() {
                mmap_remove(&txn, ENTRIES_BY_TASK, &old_task, entry_id)
                    .context("Failed to unindex the time entry")?;
            }
            if !task_id.is_empty() {
                mmap_insert(&txn, ENTRIES_BY_TASK, task_id, entry_id)
                    .context("Failed to index the time entry")?;
            }
        }
        if !task_id.is_empty() {
            let after = txn_account_minutes(&txn, &row.account_id, task_id)
                .context("Failed to total the account minutes")?;
            let change = EventChange {
                from: Some(format_minutes(before)),
                to: Some(format_minutes(after)),
            };
            let detail = format!("Edited a time entry ({}m)", row.minutes);
            txn_push_task_event(
                &txn,
                task_id,
                HistoryKind::TimeEdited,
                &detail,
                actor,
                change,
                EventCharge {
                    paid_by: Some(&row.account_id),
                    over: OverQuota::Refuse,
                },
            )?;
        }
        if let Some(old_before) = old_before {
            let after = txn_account_minutes(&txn, &row.account_id, &old_task)
                .context("Failed to total the account minutes of the old task")?;
            let change = EventChange {
                from: Some(format_minutes(old_before)),
                to: Some(format_minutes(after)),
            };
            let detail = format!("Edited a time entry ({}m)", row.minutes);
            txn_push_task_event(
                &txn,
                &old_task,
                HistoryKind::TimeEdited,
                &detail,
                actor,
                change,
                EventCharge {
                    paid_by: Some(&row.account_id),
                    over: OverQuota::Refuse,
                },
            )?;
        }
        txn.commit()
            .context("Failed to commit the time entry update")?;
        Ok(true)
    }
}

#[cfg(test)]
mod template_repeat_tests {
    //! A template task keeps a repeat only together with a due date. The test
    //! applies a template whose task carries a repeat but no due date, and
    //! reads the created task back to see the repeat dropped. A template task
    //! with both a repeat and a due date is not covered here.

    use super::*;

    #[test]
    fn template_snapshot_should_stay_valid_json_when_its_first_task_is_gone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("test.redb").to_str().expect("utf8 path"))
            .expect("connect");
        let board = db
            .create_board(&AccountId::ownerless(), "Board")
            .expect("board");
        let column = db.create_column(&board, "Todo", None).expect("column");
        let kept = db
            .create_task(&column, None, "Kept", 1, None)
            .expect("task");
        let snapshot = db
            .write_template_snapshot(
                &board,
                &["gone".to_string(), kept],
                (Bound::BoardCopyBytes, MAX_BOARD_COPY_BYTES),
            )
            .expect("snapshot");
        let snapshot: serde_json::Value = serde_json::from_slice(&snapshot).expect("valid JSON");
        let tasks = snapshot["tasks"].as_array().expect("tasks");
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0]["name"], "Kept");
    }

    #[test]
    fn board_copy_should_refuse_a_snapshot_past_its_own_bound() {
        const TINY_LIMIT_BYTES: usize = 64;
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("test.redb").to_str().expect("utf8 path"))
            .expect("connect");
        let board = db
            .create_board(&AccountId::ownerless(), "Board")
            .expect("board");
        let column = db.create_column(&board, "Todo", None).expect("column");
        let task = db
            .create_task(&column, None, "Kept", 1, None)
            .expect("task");
        let refused = db
            .write_template_snapshot(&board, &[task], (Bound::BoardCopyBytes, TINY_LIMIT_BYTES))
            .expect_err("past the bound");
        let refusal = refused
            .downcast_ref::<QuotaExceeded>()
            .expect("a quota refusal");
        assert_eq!(refusal.bound, Bound::BoardCopyBytes);
        assert_eq!(refusal.limit, TINY_LIMIT_BYTES as u64);
        assert_eq!(refusal.bound.describe(), "bytes in one board copy");
    }

    #[test]
    fn apply_template_should_drop_a_repeat_without_a_due_date() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("test.redb").to_str().expect("utf8 path"))
            .expect("connect");
        let snapshot = serde_json::json!({
            "columns": [{"name": "To-do"}],
            "tasks": [
                {"name": "orphan", "column": "To-do", "due_repeat": "every week"},
                {"name": "dated", "column": "To-do", "due_at": "2099-01-01 17:00",
                 "due_repeat": "every week"},
            ],
        });
        let mut row = BoardTemplateRow {
            id: "old".to_string(),
            name: "Old".to_string(),
            description: String::new(),
            built_in: false,
            owner_id: Some(String::new()),
            snapshot_bytes: 0,
        };
        let snapshot = serde_json::to_vec(&snapshot).expect("json");
        let txn = db.db.begin_write().expect("write");
        txn_store_template(&txn, &mut row, &snapshot).expect("template");
        txn.commit().expect("commit");

        let board = db
            .apply_template(&AccountId::ownerless(), "old", "Copy")
            .expect("apply")
            .expect("board");
        let tasks = db.board_tasks(&board).expect("tasks");
        let repeat_of = |name: &str| {
            let task = tasks.iter().find(|task| task.name == name).expect("task");
            (task.due_at.is_some(), task.due_repeat.clone())
        };
        assert_eq!(repeat_of("orphan"), (false, None));
        assert_eq!(
            repeat_of("dated"),
            (true, RepeatSchedule::from_legacy("every week"))
        );
    }

    #[test]
    fn template_snapshot_should_keep_an_epic_and_read_an_old_task_as_open_plain() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("test.redb").to_str().expect("utf8 path"))
            .expect("connect");
        let board = db
            .create_board(&AccountId::ownerless(), "Board")
            .expect("board");
        let column = db.create_column(&board, "Todo", None).expect("column");
        let epic = db
            .create_task(&column, None, "Epic", 1, None)
            .expect("task");
        db.apply_task_change(&epic, Actor::SYSTEM, |row| {
            row.kind = TaskKind::Epic;
            row.closed = true;
            ((), true)
        })
        .expect("epic");
        let snapshot = db
            .write_template_snapshot(
                &board,
                &[epic],
                (Bound::BoardCopyBytes, MAX_BOARD_COPY_BYTES),
            )
            .expect("snapshot");
        let mut snapshot: serde_json::Value =
            serde_json::from_slice(&snapshot).expect("valid JSON");
        let tasks = snapshot["tasks"].as_array_mut().expect("tasks");
        let mut old = tasks[0].clone();
        let fields = old.as_object_mut().expect("object");
        fields.remove("kind");
        fields.remove("closed");
        fields.insert("name".to_string(), serde_json::json!("Old"));
        tasks.push(old);
        let mut row = BoardTemplateRow {
            id: "epics".to_string(),
            name: "Epics".to_string(),
            description: String::new(),
            built_in: false,
            owner_id: Some(String::new()),
            snapshot_bytes: 0,
        };
        let snapshot = serde_json::to_vec(&snapshot).expect("json");
        let txn = db.db.begin_write().expect("write");
        txn_store_template(&txn, &mut row, &snapshot).expect("template");
        txn.commit().expect("commit");

        let copy = db
            .apply_template(&AccountId::ownerless(), "epics", "Copy")
            .expect("apply")
            .expect("board");

        let tasks = db.board_tasks(&copy).expect("tasks");
        let state_of = |name: &str| {
            let task = tasks.iter().find(|task| task.name == name).expect("task");
            (task.kind, task.closed)
        };
        assert_eq!(state_of("Epic"), (TaskKind::Epic, true));
        assert_eq!(state_of("Old"), (TaskKind::Task, false));
    }

    fn seat_slots(pairs: &[(&str, &str)]) -> Vec<SeatSlot> {
        pairs
            .iter()
            .map(|(name, role)| SeatSlot {
                name: (*name).to_string(),
                role: (*role).to_string(),
            })
            .collect()
    }

    fn store_template_snapshot(db: &Db, id: &str, snapshot: &serde_json::Value) {
        let mut row = BoardTemplateRow {
            id: id.to_string(),
            name: id.to_string(),
            description: String::new(),
            built_in: false,
            owner_id: Some(String::new()),
            snapshot_bytes: 0,
        };
        let snapshot = serde_json::to_vec(snapshot).expect("json");
        let txn = db.db.begin_write().expect("write");
        txn_store_template(&txn, &mut row, &snapshot).expect("template");
        txn.commit().expect("commit");
    }

    #[test]
    fn saved_template_should_keep_seats_and_give_them_to_its_tasks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("test.redb").to_str().expect("utf8 path"))
            .expect("connect");
        let owner = AccountId::ownerless();
        let board = db.create_board(&owner, "Source").expect("board");
        let column = db.create_column(&board, "Todo", None).expect("column");
        db.create_task(&column, None, "Work", 1, None)
            .expect("task");
        let slots = seat_slots(&[("code", "implementer"), ("verify", "verifier")]);
        db.set_board_seats(&board, slots.clone()).expect("seats");
        let template = db
            .save_board_as_template(&owner, &board, "Seated", "")
            .expect("save")
            .expect("template");

        let copy = db
            .apply_template(&owner, &template, "Copy")
            .expect("apply")
            .expect("board");

        let copied = db.board(&copy).expect("board").expect("row");
        assert_eq!(copied.seats, slots);
        let tasks = db.board_tasks(&copy).expect("tasks");
        assert_eq!(tasks.len(), 1);
        assert_eq!(
            tasks[0].seats,
            slots.iter().map(Seat::open).collect::<Vec<_>>()
        );
    }

    #[test]
    fn applying_a_saved_agent_template_should_give_the_board_code_style_and_verify_seats() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("test.redb").to_str().expect("utf8 path"))
            .expect("connect");
        let slots = seat_slots(&[
            ("code", "implementer"),
            ("style", "reviewer"),
            ("verify", "verifier"),
        ]);
        store_template_snapshot(
            &db,
            "agent",
            &serde_json::json!({ "seats": slots, "columns": [{ "name": "Todo" }] }),
        );

        let copy = db
            .apply_template(&AccountId::ownerless(), "agent", "Agents")
            .expect("apply")
            .expect("board");

        let copied = db.board(&copy).expect("board").expect("row");
        let names: Vec<&str> = copied.seats.iter().map(|seat| seat.name.as_str()).collect();
        assert_eq!(names, vec!["code", "style", "verify"]);
        assert_eq!(copied.seats, slots);
    }

    #[test]
    fn applying_a_saved_template_without_seats_should_give_no_seats() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("test.redb").to_str().expect("utf8 path"))
            .expect("connect");
        store_template_snapshot(
            &db,
            "old",
            &serde_json::json!({
                "columns": [{ "name": "Todo" }],
                "tasks": [{ "name": "Old", "column": "Todo" }],
            }),
        );

        let copy = db
            .apply_template(&AccountId::ownerless(), "old", "Copy")
            .expect("apply")
            .expect("board");

        assert!(
            db.board(&copy)
                .expect("board")
                .expect("row")
                .seats
                .is_empty()
        );
        let tasks = db.board_tasks(&copy).expect("tasks");
        assert_eq!(tasks.len(), 1);
        assert!(tasks[0].seats.is_empty());
    }

    #[test]
    fn an_epic_created_in_a_done_column_should_not_be_completed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("test.redb").to_str().expect("utf8 path"))
            .expect("connect");
        let board = db
            .create_board(&AccountId::ownerless(), "Board")
            .expect("board");
        let done = db.create_column(&board, "Done", None).expect("column");
        db.set_column_done(&done, true).expect("done flag");
        let mut row = Db::new_task_row(&done, None, "Epic", 1, None);
        row.kind = TaskKind::Epic;
        let epic = db.insert_task(row, NewTaskPlacement::Bottom).expect("epic");
        let plain = db.create_task(&done, None, "Plain", 1, None).expect("task");

        let completed = |id: &str| db.task(id).expect("read").expect("task").completed_at;
        assert_eq!(completed(&epic), None);
        assert!(completed(&plain).is_some());
    }

    #[test]
    fn marking_a_column_done_should_complete_its_cards_but_not_its_epics() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("test.redb").to_str().expect("utf8 path"))
            .expect("connect");
        let board = db
            .create_board(&AccountId::ownerless(), "Board")
            .expect("board");
        let column = db.create_column(&board, "Review", None).expect("column");
        let epic = db
            .create_task(&column, None, "Epic", 1, None)
            .expect("epic");
        let plain = db
            .create_task(&column, None, "Plain", 1, None)
            .expect("task");
        db.apply_task_change(&epic, Actor::SYSTEM, |row| {
            row.kind = TaskKind::Epic;
            ((), true)
        })
        .expect("epic kind");

        db.set_column_done(&column, true).expect("done flag");

        let completed = |id: &str| db.task(id).expect("read").expect("task").completed_at;
        assert_eq!(completed(&epic), None);
        assert!(completed(&plain).is_some());
    }
}

#[cfg(test)]
mod open_children_tests {
    use super::*;

    fn open_children(db: &Db, epic_id: &str) -> DbResult<usize> {
        let txn = db.db.begin_read()?;
        txn_open_children(&txn, epic_id, &[])
    }

    #[test]
    fn grab_owner_should_refuse_an_epic_with_an_open_child_in_its_own_write() {
        // Build an epic with one open and one finished child
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("test.redb").to_str().expect("utf8 path"))
            .expect("connect");
        let board = db
            .create_board(&AccountId::ownerless(), "Board")
            .expect("board");
        let todo = db.create_column(&board, "Todo", None).expect("column");
        let done = db.create_column(&board, "Done", None).expect("column");
        db.set_column_done(&done, true).expect("done flag");
        let epic = db.create_task(&todo, None, "Epic", 1, None).expect("epic");
        db.apply_task_change(&epic, Actor::SYSTEM, |row| {
            row.kind = TaskKind::Epic;
            ((), true)
        })
        .expect("epic kind");
        let open = db.create_task(&todo, None, "Open", 1, None).expect("task");
        let finished = db
            .create_task(&todo, None, "Finished", 1, None)
            .expect("task");
        for child in [&open, &finished] {
            db.add_task_link(child, LinkKind::Parent, &epic, None, Actor::SYSTEM)
                .expect("link");
        }
        db.move_task(&finished, &done, None, 1.0)
            .expect("finish child");
        let request = GrabRequest {
            holder: OwnerHolder::Agent {
                token_id: None,
                name: "builder".to_string(),
            },
            ttl_seconds: Some(60),
            take_over: false,
            role: None,
        };

        // Refuse the grab while a child is open
        let refused = db.grab_owner(&epic, &request, Actor::SYSTEM).expect("grab");
        assert!(matches!(refused, OwnerOutcome::EpicOpen(1)), "{refused:?}");
        let stored = db.task(&epic).expect("read").expect("epic");
        assert_eq!(stored.owner, None);
        assert_eq!(stored.claim_fence, 0);

        // Count an open child on another board the same way as the epic move guard
        let other = db
            .create_board(&AccountId::ownerless(), "Other")
            .expect("board");
        let other_todo = db.create_column(&other, "Todo", None).expect("column");
        let other_done = db.create_column(&other, "Done", None).expect("column");
        db.set_column_done(&other_done, true).expect("done flag");
        let abroad = db
            .create_task(&other_todo, None, "Abroad", 1, None)
            .expect("task");
        db.add_task_link(&abroad, LinkKind::Parent, &epic, None, Actor::SYSTEM)
            .expect("link");
        let refused = db.grab_owner(&epic, &request, Actor::SYSTEM).expect("grab");
        assert!(matches!(refused, OwnerOutcome::EpicOpen(2)), "{refused:?}");
        assert_eq!(open_children(&db, &epic).expect("count"), 2);

        // Grant the grab once every child is done
        db.move_task(&open, &done, None, 2.0).expect("finish open");
        db.move_task(&abroad, &other_done, None, 1.0)
            .expect("finish abroad");
        let granted = db.grab_owner(&epic, &request, Actor::SYSTEM).expect("grab");
        assert!(
            matches!(granted, OwnerOutcome::Granted(_, 1)),
            "{granted:?}"
        );
    }

    #[test]
    fn grab_owner_should_renew_the_holders_own_lease_without_an_event() {
        // Build a task and two grab requests from the same holder
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("test.redb").to_str().expect("utf8 path"))
            .expect("connect");
        let board = db
            .create_board(&AccountId::ownerless(), "Board")
            .expect("board");
        let todo = db.create_column(&board, "Todo", None).expect("column");
        let task = db.create_task(&todo, None, "Task", 1, None).expect("task");
        let holder = OwnerHolder::Agent {
            token_id: None,
            name: "builder".to_string(),
        };
        let first = GrabRequest {
            holder: holder.clone(),
            ttl_seconds: Some(60),
            take_over: false,
            role: Some("implementer".to_string()),
        };
        let second = GrabRequest {
            holder,
            ttl_seconds: Some(3600),
            take_over: false,
            role: None,
        };

        // Grab once and keep what the row held
        let granted = db.grab_owner(&task, &first, Actor::SYSTEM).expect("grab");
        assert!(
            matches!(granted, OwnerOutcome::Granted(_, 1)),
            "{granted:?}"
        );
        let before = db.task(&task).expect("read").expect("task");
        let before_owner = before.owner.clone().expect("owner");

        // Grab again as the same holder with a longer lease and no role
        let renewed = db.grab_owner(&task, &second, Actor::SYSTEM).expect("grab");
        assert!(
            matches!(renewed, OwnerOutcome::Granted(_, 1)),
            "{renewed:?}"
        );
        let after = db.task(&task).expect("read").expect("task");
        let after_owner = after.owner.clone().expect("owner");
        assert_eq!(after.claim_fence, 1);
        assert_eq!(after_owner.since, before_owner.since);
        assert_eq!(after_owner.role.as_deref(), Some("implementer"));
        assert_ne!(after_owner.lease_expires_at, before_owner.lease_expires_at);
        assert_eq!(after.history.len(), before.history.len());
    }

    #[test]
    fn open_children_should_match_the_epic_move_guard_count() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("test.redb").to_str().expect("utf8 path"))
            .expect("connect");
        let board = db
            .create_board(&AccountId::ownerless(), "Board")
            .expect("board");
        let todo = db.create_column(&board, "Todo", None).expect("column");
        let done = db.create_column(&board, "Done", None).expect("column");
        db.set_column_done(&done, true).expect("done flag");
        let epic = db.create_task(&todo, None, "Epic", 1, None).expect("epic");
        db.apply_task_change(&epic, Actor::SYSTEM, |row| {
            row.kind = TaskKind::Epic;
            ((), true)
        })
        .expect("epic kind");
        let open = db.create_task(&todo, None, "Open", 1, None).expect("task");
        let finished = db
            .create_task(&todo, None, "Finished", 1, None)
            .expect("task");
        for child in [&open, &finished] {
            let outcome = db
                .add_task_link(child, LinkKind::Parent, &epic, None, Actor::SYSTEM)
                .expect("link");
            assert!(matches!(outcome, LinkAddOutcome::Added(_)));
        }
        db.move_task(&finished, &done, None, 1.0)
            .expect("finish child");

        let open_count = open_children(&db, &epic).expect("count");
        assert_eq!(open_count, 1);
        match db
            .move_task_logged(
                &epic,
                &done,
                None,
                1.0,
                MoveGuards::default(),
                Actor::SYSTEM,
            )
            .expect("guard")
        {
            MoveOutcome::OpenChildren { count } => assert_eq!(count, open_count),
            _ => panic!("the move guard should refuse the epic"),
        }
    }

    #[test]
    fn move_task_should_report_a_refused_move() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("test.redb").to_str().expect("utf8 path"))
            .expect("connect");
        let board = db
            .create_board(&AccountId::ownerless(), "Board")
            .expect("board");
        let todo = db.create_column(&board, "Todo", None).expect("column");
        let done = db.create_column(&board, "Done", None).expect("column");
        db.set_column_done(&done, true).expect("done flag");
        let epic = db.create_task(&todo, None, "Epic", 1, None).expect("epic");
        db.apply_task_change(&epic, Actor::SYSTEM, |row| {
            row.kind = TaskKind::Epic;
            ((), true)
        })
        .expect("epic kind");
        let open = db.create_task(&todo, None, "Open", 1, None).expect("task");
        let outcome = db
            .add_task_link(&open, LinkKind::Parent, &epic, None, Actor::SYSTEM)
            .expect("link");
        assert!(matches!(outcome, LinkAddOutcome::Added(_)));

        let err = db
            .move_task(&epic, &done, None, 1.0)
            .expect_err("refused move");

        assert!(err.to_string().contains("OpenChildren"));
        let kept = db.task(&epic).expect("read").expect("epic kept");
        assert_eq!(kept.column_id, todo);
    }
}

#[cfg(test)]
mod main_swimlane_tests {
    //! The main swimlane is the board's stored lane, not a name. The tests
    //! rename the first lane, add a lane named default, delete the main lane,
    //! and open a legacy board, then check which lane is main and that the
    //! fallback to the first lane writes nothing.

    use super::*;

    fn test_db() -> (tempfile::TempDir, Db, String) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("test.redb").to_str().expect("utf8 path"))
            .expect("connect");
        let board_id = db
            .create_board(&AccountId::ownerless(), "Lanes")
            .expect("board");
        db.ensure_default_swimlane(&board_id).expect("lane");
        (dir, db, board_id)
    }

    fn main_of(db: &Db, board_id: &str) -> Option<String> {
        let board = db.board(board_id).expect("read").expect("board");
        let lanes = db.list_swimlanes(board_id).expect("lanes");
        board.main_swimlane(&lanes)
    }

    #[test]
    fn main_swimlane_id_should_follow_the_first_lane_through_a_rename() {
        let (_dir, db, board_id) = test_db();
        let first = db.list_swimlanes(&board_id).expect("lanes")[0].id.clone();
        db.update_swimlane(
            &first,
            &SwimlanePatch {
                name: Some("Work"),
                ..SwimlanePatch::default()
            },
        )
        .expect("rename");
        assert_eq!(main_of(&db, &board_id), Some(first));
    }

    #[test]
    fn main_swimlane_id_should_ignore_a_later_lane_named_default() {
        let (_dir, db, board_id) = test_db();
        let first = db.list_swimlanes(&board_id).expect("lanes")[0].id.clone();
        db.update_swimlane(
            &first,
            &SwimlanePatch {
                name: Some("Work"),
                ..SwimlanePatch::default()
            },
        )
        .expect("rename");
        let later = db.create_swimlane(&board_id, "Default").expect("lane");
        assert_ne!(main_of(&db, &board_id), Some(later));
        assert_eq!(main_of(&db, &board_id), Some(first));
    }

    #[test]
    fn main_swimlane_id_should_pass_to_the_next_lane_when_the_main_lane_is_deleted() {
        let (_dir, db, board_id) = test_db();
        let first = db.list_swimlanes(&board_id).expect("lanes")[0].id.clone();
        let second = db.create_swimlane(&board_id, "Other").expect("lane");
        let third = db.create_swimlane(&board_id, "Third").expect("lane");
        db.delete_swimlane(&first).expect("delete");
        assert_eq!(main_of(&db, &board_id), Some(second.clone()));
        db.delete_swimlane(&third).expect("delete a non-main lane");
        assert_eq!(main_of(&db, &board_id), Some(second));
    }

    fn archive(db: &Db, lane_id: &str) {
        let patch = SwimlanePatch {
            archived: Some(true),
            ..SwimlanePatch::default()
        };
        let outcome = db.update_swimlane(lane_id, &patch).expect("archive");
        assert_eq!(outcome, SwimlaneUpdateOutcome::Updated);
    }

    #[test]
    fn main_swimlane_id_should_skip_an_archived_lane_on_delete() {
        let (_dir, db, board_id) = test_db();
        let first = db.list_swimlanes(&board_id).expect("lanes")[0].id.clone();
        let second = db.create_swimlane(&board_id, "Second").expect("lane");
        let third = db.create_swimlane(&board_id, "Third").expect("lane");

        // Archive the first two lanes and make the first lane main again
        archive(&db, &first);
        archive(&db, &second);
        db.set_board_config(&board_id, &main_swimlane_entry(&first))
            .expect("main");

        // Delete the main lane
        db.delete_swimlane(&first).expect("delete");

        // The role skips the archived lane
        assert_eq!(main_of(&db, &board_id), Some(third));
    }

    #[test]
    fn main_swimlane_id_should_leave_an_archived_main_lane() {
        let (_dir, db, board_id) = test_db();
        let first = db.list_swimlanes(&board_id).expect("lanes")[0].id.clone();
        let second = db.create_swimlane(&board_id, "Second").expect("lane");
        let third = db.create_swimlane(&board_id, "Third").expect("lane");

        // Archive the second lane
        archive(&db, &second);

        // Archive the main lane
        archive(&db, &first);

        // The role skips the archived lane
        assert_eq!(main_of(&db, &board_id), Some(third));
    }

    #[test]
    fn main_swimlane_id_should_pass_to_the_earlier_of_two_equally_near_lanes() {
        // Make the middle of three lanes main
        let (_dir, db, board_id) = test_db();
        let first = db.list_swimlanes(&board_id).expect("lanes")[0].id.clone();
        let middle = db.create_swimlane(&board_id, "Middle").expect("lane");
        db.create_swimlane(&board_id, "Last").expect("lane");
        db.set_board_config(&board_id, &main_swimlane_entry(&middle))
            .expect("main");

        // Archive the main lane between two unarchived lanes
        archive(&db, &middle);

        // The earlier lane takes the role
        assert_eq!(main_of(&db, &board_id), Some(first));
    }

    fn clear_main(db: &Db, board_id: &str) {
        let mut cleared = serde_json::Map::new();
        cleared.insert(MAIN_SWIMLANE_KEY.to_string(), serde_json::Value::Null);
        db.set_board_config(board_id, &cleared).expect("clear");
    }

    #[test]
    fn main_swimlane_should_fall_back_to_the_first_lane_without_writing() {
        let (_dir, db, board_id) = test_db();
        let first = db.list_swimlanes(&board_id).expect("lanes")[0].id.clone();
        clear_main(&db, &board_id);
        db.create_swimlane(&board_id, "Second").expect("lane");
        let before = db.board(&board_id).expect("read").expect("board");
        assert_eq!(main_of(&db, &board_id), Some(first));
        let after = db.board(&board_id).expect("read").expect("board");
        assert_eq!(before.config_json, after.config_json);
        assert_eq!(after.main_swimlane_id(), None);
    }

    #[test]
    fn open_should_assign_the_first_lane_as_main_whatever_the_names() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let path = path.to_str().expect("utf8 path");
        let (board_id, first) = {
            let db = Db::connect(path).expect("connect");
            let board_id = db
                .create_board(&AccountId::ownerless(), "Legacy")
                .expect("board");
            db.ensure_default_swimlane(&board_id).expect("lane");
            let first = db.list_swimlanes(&board_id).expect("lanes")[0].id.clone();
            db.update_swimlane(
                &first,
                &SwimlanePatch {
                    name: Some("Work"),
                    ..SwimlanePatch::default()
                },
            )
            .expect("rename");
            db.create_swimlane(&board_id, "Default").expect("lane");
            clear_main(&db, &board_id);
            (board_id, first)
        };
        let db = Db::connect(path).expect("reconnect");
        let board = db.board(&board_id).expect("read").expect("board");
        assert_eq!(board.main_swimlane_id(), Some(first));
        let stored = board.config_json.clone();
        drop(db);
        let db = Db::connect(path).expect("reconnect again");
        let board = db.board(&board_id).expect("read").expect("board");
        assert_eq!(board.config_json, stored);
    }
}

#[cfg(test)]
mod swimlane_tests {
    use super::*;

    struct Board {
        _dir: tempfile::TempDir,
        db: Db,
        id: String,
        columns: Vec<String>,
        lanes: Vec<String>,
    }

    fn board_with_lanes(extra: &[&str]) -> Board {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("test.redb").to_str().expect("utf8 path"))
            .expect("connect");
        let id = db
            .create_board(&AccountId::ownerless(), "Lanes")
            .expect("board");
        db.ensure_default_swimlane(&id).expect("lane");
        let mut lanes = vec![db.list_swimlanes(&id).expect("lanes")[0].id.clone()];
        for name in extra {
            lanes.push(db.create_swimlane(&id, name).expect("lane"));
        }
        let columns = ["Todo", "Done"]
            .iter()
            .map(|name| db.create_column(&id, name, None).expect("column"))
            .collect();
        Board {
            _dir: dir,
            db,
            id,
            columns,
            lanes,
        }
    }

    fn add_task(board: &Board, column: usize, lane: usize, name: &str) -> String {
        board
            .db
            .create_task(
                &board.columns[column],
                Some(&board.lanes[lane]),
                name,
                0,
                None,
            )
            .expect("task")
    }

    fn place(board: &Board, task: &str) -> (String, Option<String>, f64) {
        let row = board.db.task(task).expect("read").expect("task");
        (row.column_id, row.swimlane_id, row.position)
    }

    #[test]
    fn should_move_tasks_into_the_lane_above_and_keep_their_columns() {
        let board = board_with_lanes(&["Two", "Three"]);
        let kept = add_task(&board, 0, 1, "kept");
        let todo = add_task(&board, 0, 2, "todo");
        let done = add_task(&board, 1, 2, "done");
        let outcome = board.db.delete_swimlane(&board.lanes[2]).expect("delete");
        assert_eq!(outcome, SwimlaneDeleteOutcome::Deleted);
        assert_eq!(
            place(&board, &todo),
            (board.columns[0].clone(), Some(board.lanes[1].clone()), 1.0)
        );
        assert_eq!(
            place(&board, &done),
            (board.columns[1].clone(), Some(board.lanes[1].clone()), 0.0)
        );
        assert_eq!(place(&board, &kept).2, 0.0);
    }

    #[test]
    fn should_move_tasks_of_the_first_lane_into_the_next_lane_and_pass_the_main_role() {
        let board = board_with_lanes(&["Two"]);
        let task = add_task(&board, 0, 0, "task");
        let outcome = board.db.delete_swimlane(&board.lanes[0]).expect("delete");
        assert_eq!(outcome, SwimlaneDeleteOutcome::Deleted);
        assert_eq!(place(&board, &task).1, Some(board.lanes[1].clone()));
        let row = board.db.board(&board.id).expect("read").expect("board");
        let lanes = board.db.list_swimlanes(&board.id).expect("lanes");
        assert_eq!(row.main_swimlane(&lanes), Some(board.lanes[1].clone()));
    }

    #[test]
    fn should_refuse_the_last_lane_and_keep_its_tasks() {
        let board = board_with_lanes(&["Two"]);
        let task = add_task(&board, 0, 0, "task");
        board.db.delete_swimlane(&board.lanes[1]).expect("delete");
        let outcome = board.db.delete_swimlane(&board.lanes[0]).expect("delete");
        assert_eq!(outcome, SwimlaneDeleteOutcome::RefusedLast);
        assert_eq!(place(&board, &task).1, Some(board.lanes[0].clone()));
    }

    fn archive_lane(board: &Board, lane: usize) {
        let patch = SwimlanePatch {
            archived: Some(true),
            ..SwimlanePatch::default()
        };
        let outcome = board
            .db
            .update_swimlane(&board.lanes[lane], &patch)
            .expect("archive");
        assert_eq!(outcome, SwimlaneUpdateOutcome::Updated);
    }

    #[test]
    fn delete_should_skip_an_archived_neighbour_and_refuse_the_last_unarchived_lane() {
        let board = board_with_lanes(&["Two", "Three"]);
        archive_lane(&board, 1);
        let task = add_task(&board, 0, 2, "task");

        // Delete the lane beside an archived one
        let outcome = board.db.delete_swimlane(&board.lanes[2]).expect("delete");
        assert_eq!(outcome, SwimlaneDeleteOutcome::Deleted);
        assert_eq!(place(&board, &task).1, Some(board.lanes[0].clone()));

        // Refuse the last unarchived lane
        let outcome = board.db.delete_swimlane(&board.lanes[0]).expect("delete");
        assert_eq!(outcome, SwimlaneDeleteOutcome::RefusedLast);
        assert_eq!(place(&board, &task).1, Some(board.lanes[0].clone()));
    }

    #[test]
    fn merge_should_unarchive_an_archived_main_lane() {
        let board = board_with_lanes(&["Two"]);
        archive_lane(&board, 0);
        board
            .db
            .set_board_config(&board.id, &main_swimlane_entry(&board.lanes[0]))
            .expect("main");
        let task = add_task(&board, 0, 1, "task");
        board
            .db
            .merge_swimlanes(&board.id, Actor::SYSTEM)
            .expect("merge");
        let lane = board
            .db
            .swimlane(&board.lanes[0])
            .expect("read")
            .expect("lane");
        assert!(!lane.archived);
        assert_eq!(place(&board, &task).1, Some(board.lanes[0].clone()));
    }

    fn event_kinds(board: &Board, task: &str) -> Vec<HistoryKind> {
        let row = board.db.task(task).expect("read").expect("task");
        row.history.into_iter().map(|event| event.kind).collect()
    }

    #[test]
    fn merge_should_move_every_task_into_the_main_lane_and_keep_columns() {
        let board = board_with_lanes(&["Two", "Three"]);
        let own = add_task(&board, 0, 0, "own");
        let two = add_task(&board, 0, 1, "two");
        let three = add_task(&board, 0, 2, "three");
        let done = add_task(&board, 1, 2, "done");
        let outcome = board
            .db
            .merge_swimlanes(&board.id, Actor::SYSTEM)
            .expect("merge");
        assert_eq!(
            outcome,
            SwimlaneMergeOutcome::Merged {
                swimlanes: 2,
                tasks: 3
            }
        );
        let lanes = board.db.list_swimlanes(&board.id).expect("lanes");
        assert_eq!(lanes.len(), 1);
        assert_eq!(lanes[0].id, board.lanes[0]);
        let mut positions = Vec::new();
        for (task, column) in [(&own, 0), (&two, 0), (&three, 0), (&done, 1)] {
            let (found_column, lane, position) = place(&board, task);
            assert_eq!(found_column, board.columns[column]);
            assert_eq!(lane, Some(board.lanes[0].clone()));
            if column == 0 {
                positions.push(position);
            }
        }
        positions.sort_by(f64::total_cmp);
        assert_eq!(positions, vec![0.0, 1.0, 2.0], "the cell stays dense");
        assert_eq!(
            place(&board, &own).2,
            0.0,
            "the main lane's own task stays first"
        );
    }

    #[test]
    fn merge_should_write_a_history_event_on_each_moved_task_only() {
        let board = board_with_lanes(&["Two"]);
        let own = add_task(&board, 0, 0, "own");
        let moved = add_task(&board, 0, 1, "moved");
        board
            .db
            .merge_swimlanes(&board.id, Actor::SYSTEM)
            .expect("merge");
        assert!(!event_kinds(&board, &own).contains(&HistoryKind::SwimlaneMerged));
        assert!(event_kinds(&board, &moved).contains(&HistoryKind::SwimlaneMerged));
    }

    #[test]
    fn merge_should_refuse_a_board_with_one_lane_and_an_unknown_board() {
        let board = board_with_lanes(&[]);
        let task = add_task(&board, 0, 0, "task");
        assert_eq!(
            board
                .db
                .merge_swimlanes(&board.id, Actor::SYSTEM)
                .expect("merge"),
            SwimlaneMergeOutcome::RefusedSingle
        );
        assert_eq!(
            board
                .db
                .merge_swimlanes("no-such-board", Actor::SYSTEM)
                .expect("merge"),
            SwimlaneMergeOutcome::NotFound
        );
        assert_eq!(place(&board, &task).1, Some(board.lanes[0].clone()));
    }

    #[test]
    fn merge_should_keep_the_main_lane_that_is_not_first() {
        let board = board_with_lanes(&["Two"]);
        let mut updates = serde_json::Map::new();
        updates.insert(
            MAIN_SWIMLANE_KEY.to_string(),
            serde_json::Value::String(board.lanes[1].clone()),
        );
        board
            .db
            .set_board_config(&board.id, &updates)
            .expect("set main");
        let task = add_task(&board, 0, 0, "task");
        board
            .db
            .merge_swimlanes(&board.id, Actor::SYSTEM)
            .expect("merge");
        assert_eq!(place(&board, &task).1, Some(board.lanes[1].clone()));
    }

    #[test]
    fn merge_should_fall_back_to_the_first_lane_when_the_main_id_dangles() {
        let board = board_with_lanes(&["Two"]);
        let mut updates = serde_json::Map::new();
        updates.insert(
            MAIN_SWIMLANE_KEY.to_string(),
            serde_json::Value::String("gone".to_string()),
        );
        board
            .db
            .set_board_config(&board.id, &updates)
            .expect("set main");
        let first = add_task(&board, 0, 0, "first");
        let second = add_task(&board, 1, 1, "second");
        let outcome = board
            .db
            .merge_swimlanes(&board.id, Actor::SYSTEM)
            .expect("merge");
        assert_eq!(
            outcome,
            SwimlaneMergeOutcome::Merged {
                swimlanes: 1,
                tasks: 1
            }
        );
        assert_eq!(place(&board, &first).1, Some(board.lanes[0].clone()));
        assert_eq!(place(&board, &second).1, Some(board.lanes[0].clone()));
        assert_eq!(board.db.list_swimlanes(&board.id).expect("lanes").len(), 1);
    }

    #[test]
    fn update_should_store_limits_and_refuse_a_column_of_another_board() {
        let board = board_with_lanes(&["Two"]);
        let other = board
            .db
            .create_board(&AccountId::ownerless(), "Other")
            .expect("board");
        let foreign = board
            .db
            .create_column(&other, "Foreign", None)
            .expect("column");
        let own = [LaneLimit {
            column_id: board.columns[0].clone(),
            max: 3,
        }];
        let patch = SwimlanePatch {
            description: Some("Front end"),
            limits: Some(&own),
            ..SwimlanePatch::default()
        };
        assert_eq!(
            board
                .db
                .update_swimlane(&board.lanes[1], &patch)
                .expect("update"),
            SwimlaneUpdateOutcome::Updated
        );
        let lane = board
            .db
            .swimlane(&board.lanes[1])
            .expect("read")
            .expect("lane");
        assert_eq!(lane.description, "Front end");
        assert_eq!(lane.limit_for(&board.columns[0]), Some(3));

        let bad = [LaneLimit {
            column_id: foreign,
            max: 3,
        }];
        let patch = SwimlanePatch {
            description: Some("changed"),
            limits: Some(&bad),
            ..SwimlanePatch::default()
        };
        assert_eq!(
            board
                .db
                .update_swimlane(&board.lanes[1], &patch)
                .expect("update"),
            SwimlaneUpdateOutcome::UnknownColumn
        );
        let lane = board
            .db
            .swimlane(&board.lanes[1])
            .expect("read")
            .expect("lane");
        assert_eq!(
            lane.description, "Front end",
            "a refused patch changes nothing"
        );
        assert_eq!(
            board
                .db
                .update_swimlane("no-such-lane", &SwimlanePatch::default())
                .expect("update"),
            SwimlaneUpdateOutcome::NotFound
        );
    }

    #[test]
    fn deleting_a_column_should_drop_the_lane_limits_on_it() {
        let board = board_with_lanes(&["Two"]);
        let limits = [
            LaneLimit {
                column_id: board.columns[0].clone(),
                max: 2,
            },
            LaneLimit {
                column_id: board.columns[1].clone(),
                max: 4,
            },
        ];
        let patch = SwimlanePatch {
            limits: Some(&limits),
            ..SwimlanePatch::default()
        };
        board
            .db
            .update_swimlane(&board.lanes[0], &patch)
            .expect("update");
        board.db.delete_column(&board.columns[0]).expect("delete");
        let lane = board
            .db
            .swimlane(&board.lanes[0])
            .expect("read")
            .expect("lane");
        assert_eq!(lane.limits, vec![limits[1].clone()]);
    }

    #[test]
    fn create_at_should_insert_at_the_position_and_clamp_past_the_end() {
        let board = board_with_lanes(&["Two"]);
        let top = board
            .db
            .create_swimlane_at(&board.id, "Top", Some(0))
            .expect("lane");
        let far = board
            .db
            .create_swimlane_at(&board.id, "Far", Some(99))
            .expect("lane");
        let order: Vec<String> = board
            .db
            .list_swimlanes(&board.id)
            .expect("lanes")
            .into_iter()
            .map(|lane| lane.id)
            .collect();
        assert_eq!(
            order,
            vec![top, board.lanes[0].clone(), board.lanes[1].clone(), far]
        );
    }

    #[test]
    fn upgrade_should_read_lanes_stored_before_limits_with_defaults() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("v23.redb");
        let path = path.to_str().expect("utf8");
        let (board_id, lane_id) = {
            let db = Db::connect(path).expect("connect");
            let board_id = db
                .create_board(&AccountId::ownerless(), "Legacy")
                .expect("board");
            let lane_id = "legacy-lane".to_string();
            let legacy = serde_json::json!({
                "id": lane_id,
                "board_id": board_id,
                "name": "Old lane",
                "position": 0,
            });
            let txn = db.db.begin_write().expect("write");
            txn.open_table(SWIMLANES)
                .expect("lanes")
                .insert(lane_id.as_str(), legacy.to_string().as_bytes())
                .expect("legacy row");
            mmap_insert(&txn, SWIMLANES_BY_BOARD, &board_id, &lane_id).expect("index");
            txn.open_table(META)
                .expect("meta")
                .insert(SCHEMA_VERSION_KEY, 23)
                .expect("stamp");
            txn.commit().expect("commit");
            (board_id, lane_id)
        };
        let db = Db::connect(path).expect("upgrade from version 23");
        let lanes = db.list_swimlanes(&board_id).expect("lanes");
        let lane = lanes.iter().find(|lane| lane.id == lane_id).expect("kept");
        assert_eq!(lane.name, "Old lane");
        assert!(lane.description.is_empty());
        assert!(lane.limits.is_empty());
        assert!(!lane.collapsed);
        assert_eq!(lane.height, None);
        let patch = SwimlanePatch {
            collapsed: Some(true),
            ..SwimlanePatch::default()
        };
        db.update_swimlane(&lane_id, &patch).expect("update");
        assert!(
            db.swimlane(&lane_id)
                .expect("read")
                .expect("lane")
                .collapsed
        );
    }
}

#[cfg(test)]
mod color_hex_tests {
    //! Stored standard colors read back with the shipped palette. A color
    //! stored with a stale hex value is replaced by the palette hex when it is
    //! read, so a palette change reaches existing boards. The test stores a
    //! stale hex for a standard color and reads it back.

    use super::*;

    #[test]
    fn get_color_should_replace_stale_stored_hex_with_the_palette() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("test.redb").to_str().expect("utf8 path"))
            .expect("connect");
        let board_id = db.list_boards().expect("boards")[0].id.clone();
        let mut blue = db
            .list_colors(&board_id)
            .expect("colors")
            .into_iter()
            .find(|c| c.value == "blue")
            .expect("blue");
        blue.border_hex = "#7faef9".to_string();
        let txn = db.db.begin_write().expect("write txn");
        write_one(&txn, TASK_COLORS, &blue.id, &blue).expect("write stale row");
        txn.commit().expect("commit");

        let read = db.color(&blue.id).expect("read").expect("row");
        assert_eq!(read.border_hex, "#70b0ff");
    }
}

#[cfg(test)]
mod legend_migration_tests {
    //! The one-time `legend_visible` backfill must grant legacy boards the
    //! legend (missing key -> true), run exactly once, and never overwrite an
    //! explicit user choice. New boards keep the key absent so the footer stays
    //! off (KanbanFlow default).

    use super::*;

    fn test_db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        (dir, db)
    }

    /// Drops the one-time marker to simulate a pre-upgrade startup state.
    fn clear_backfill_marker(db: &Db) {
        let txn = db.db.begin_write().expect("write txn");
        txn.open_table(SETTINGS)
            .expect("settings table")
            .remove("legend_backfill_done")
            .expect("remove marker");
        txn.commit().expect("commit");
    }

    fn set_legend(db: &Db, board_id: &str, value: bool) {
        let mut updates = serde_json::Map::new();
        updates.insert("legend_visible".to_string(), serde_json::Value::Bool(value));
        db.set_board_config(board_id, &updates).expect("set config");
    }

    fn legend_of(db: &Db, board_id: &str) -> bool {
        db.board(board_id)
            .expect("get board")
            .expect("board exists")
            .config_bool("legend_visible")
    }

    #[test]
    fn backfill_should_grant_legacy_boards_true_exactly_once() {
        let (_dir, db) = test_db();

        // Fresh install: seeded starter board has no key -> legend OFF
        let general = db.list_boards().expect("list boards")[0].id.clone();
        assert!(!legend_of(&db, &general));

        let legacy = db
            .create_board(&AccountId::ownerless(), "Legacy")
            .expect("create board");
        assert!(!legend_of(&db, &legacy));

        // Simulate the upgrade boot: marker absent, legacy board keyless
        clear_backfill_marker(&db);
        db.migrate_legend_default().expect("backfill");
        assert!(legend_of(&db, &legacy), "legacy board keeps the legend");

        // Re-running must not touch anything (marker short-circuits)
        set_legend(&db, &legacy, false);
        db.migrate_legend_default().expect("second backfill");
        assert!(
            !legend_of(&db, &legacy),
            "explicit false survives re-run when marker is set"
        );

        // Explicit false also survives a fresh backfill pass
        clear_backfill_marker(&db);
        db.migrate_legend_default().expect("backfill again");
        assert!(
            !legend_of(&db, &legacy),
            "explicit user choice is never overwritten"
        );

        // Boards created after the toggle default OFF
        let fresh = db
            .create_board(&AccountId::ownerless(), "Fresh")
            .expect("create board");
        assert!(!legend_of(&db, &fresh));
    }
}

#[cfg(test)]
mod feed_token_tests {
    //! The calendar-feed bearer token round-trips through the board's opaque
    //! config bag, and lookup by token resolves the board. The test stores a
    //! token on a board, then resolves the board from it, so the token never
    //! needs a column of its own.

    use super::*;

    fn test_db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        (dir, db)
    }

    fn set_feed_token(db: &Db, board_id: &str, token: &str) {
        let mut updates = serde_json::Map::new();
        updates.insert(
            "calendar_feed_token".to_string(),
            serde_json::Value::String(token.to_string()),
        );
        db.set_board_config(board_id, &updates).expect("set config");
    }

    #[test]
    fn feed_token_should_round_trip_and_resolve() {
        let (_dir, db) = test_db();
        let board_id = db
            .create_board(&AccountId::ownerless(), "Work")
            .expect("create board");

        // No token until one is stored
        assert!(
            db.board(&board_id)
                .expect("get board")
                .expect("board exists")
                .feeds()
                .is_empty()
        );
        assert!(db.board_by_feed_token("nope").expect("lookup").is_none());

        set_feed_token(&db, &board_id, "tok123");
        let board = db
            .board(&board_id)
            .expect("get board")
            .expect("board exists");
        assert_eq!(board.feeds()[0].token, "tok123");

        let found = db
            .board_by_feed_token("tok123")
            .expect("lookup")
            .expect("board resolves by token");
        assert_eq!(found.id, board_id);

        // Rotating the token invalidates the old one
        set_feed_token(&db, &board_id, "tok456");
        assert!(db.board_by_feed_token("tok123").expect("lookup").is_none());
        let found = db
            .board_by_feed_token("tok456")
            .expect("lookup")
            .expect("new token resolves");
        assert_eq!(found.id, board_id);

        let other = db
            .create_board(&AccountId::ownerless(), "Other")
            .expect("create board");
        set_feed_token(&db, &other, "tok789");
        db.delete_board(&other).expect("delete board");
        assert!(db.board_by_feed_token("tok789").expect("lookup").is_none());
        assert!(db.board_by_feed_token("tok456").expect("lookup").is_some());
    }

    #[test]
    fn feeds_should_resolve_by_their_own_token_until_removed() {
        let (_dir, db) = test_db();
        let board_id = db
            .create_board(&AccountId::ownerless(), "Work")
            .expect("create board");
        let FeedAdd::Added(phone) = db.add_board_feed(&board_id, "Phone", "tok-a").expect("add")
        else {
            panic!("the feed was not added");
        };
        let FeedAdd::Added(laptop) = db
            .add_board_feed(&board_id, "Laptop", "tok-b")
            .expect("add")
        else {
            panic!("the feed was not added");
        };
        assert_ne!(phone.id, laptop.id);
        for token in ["tok-a", "tok-b"] {
            let found = db.board_by_feed_token(token).expect("lookup");
            assert_eq!(
                found.map(|board| board.id),
                Some(board_id.clone()),
                "{token}"
            );
        }
        let labels: Vec<String> = db
            .board(&board_id)
            .expect("get")
            .expect("board")
            .feeds()
            .into_iter()
            .map(|feed| feed.label)
            .collect();
        assert_eq!(labels, ["Phone", "Laptop"]);

        assert!(db.remove_board_feed(&board_id, &phone.id).expect("remove"));
        assert!(!db.remove_board_feed(&board_id, &phone.id).expect("again"));
        assert!(db.board_by_feed_token("tok-a").expect("lookup").is_none());
        assert!(db.board_by_feed_token("tok-b").expect("lookup").is_some());
    }

    #[test]
    fn adding_a_feed_should_stop_at_the_board_limit() {
        let (_dir, db) = test_db();
        let board_id = db
            .create_board(&AccountId::ownerless(), "Work")
            .expect("create board");
        for n in 0..MAX_BOARD_FEEDS {
            let added = db
                .add_board_feed(&board_id, "Feed", &format!("tok-{n}"))
                .expect("add");
            assert!(matches!(added, FeedAdd::Added(_)), "feed {n}");
        }
        let full = db
            .add_board_feed(&board_id, "Feed", "tok-over")
            .expect("add");
        assert_eq!(full, FeedAdd::Full);
        assert!(
            db.board_by_feed_token("tok-over")
                .expect("lookup")
                .is_none()
        );
        let missing = db.add_board_feed("nope", "Feed", "tok-x").expect("add");
        assert_eq!(missing, FeedAdd::NoBoard);
    }

    #[test]
    fn deleting_a_board_should_revoke_all_its_feeds() {
        let (_dir, db) = test_db();
        let board_id = db
            .create_board(&AccountId::ownerless(), "Work")
            .expect("create board");
        db.create_board(&AccountId::ownerless(), "Other")
            .expect("create board");
        db.add_board_feed(&board_id, "Phone", "tok-a").expect("add");
        db.add_board_feed(&board_id, "Laptop", "tok-b")
            .expect("add");
        db.delete_board(&board_id).expect("delete board");
        for token in ["tok-a", "tok-b"] {
            assert!(
                db.board_by_feed_token(token).expect("lookup").is_none(),
                "{token}"
            );
        }
    }

    fn bookmark(owner: &str, name: &str, shared: bool) -> ReportBookmark {
        ReportBookmark {
            id: uuid::Uuid::new_v4().to_string(),
            owner_id: owner.to_string(),
            report: "burndown".to_string(),
            name: name.to_string(),
            shared,
            shortcut: false,
            filters: "{}".to_string(),
        }
    }

    #[test]
    fn report_bookmarks_should_change_only_for_the_account_that_saved_them() {
        let (_dir, db) = test_db();
        let board_id = db
            .create_board(&AccountId::ownerless(), "Work")
            .expect("create board");
        let BookmarkAdd::Added(mine) = db
            .add_report_bookmark(&board_id, bookmark("a", "Mine", true))
            .expect("add")
        else {
            panic!("not added");
        };
        let patch = || BookmarkPatch {
            name: Some("Taken".to_string()),
            ..BookmarkPatch::default()
        };
        assert!(
            db.update_report_bookmark(&board_id, &mine.id, "b", patch())
                .expect("update")
                .is_none()
        );
        assert!(
            !db.remove_report_bookmark(&board_id, &mine.id, "b")
                .expect("remove")
        );
        let row = db.board(&board_id).expect("board").expect("row");
        assert_eq!(row.report_bookmarks, vec![mine.clone()]);

        let renamed = db
            .update_report_bookmark(&board_id, &mine.id, "a", patch())
            .expect("update")
            .expect("own bookmark");
        assert_eq!(renamed.name, "Taken");
        assert!(
            db.remove_report_bookmark(&board_id, &mine.id, "a")
                .expect("remove")
        );
        let row = db.board(&board_id).expect("board").expect("row");
        assert!(row.report_bookmarks.is_empty());
    }

    fn export_template(owner: &str, name: &str) -> ExportTemplate {
        ExportTemplate {
            id: uuid::Uuid::new_v4().to_string(),
            owner_id: owner.to_string(),
            name: name.to_string(),
            choices: r#"{"columns":[],"filters":{},"fields":[]}"#.to_string(),
        }
    }

    #[test]
    fn export_templates_should_change_only_for_the_account_that_saved_them() {
        let (_dir, db) = test_db();
        let board_id = db
            .create_board(&AccountId::ownerless(), "Work")
            .expect("create board");
        let ExportTemplateAdd::Added(mine) = db
            .add_export_template(&board_id, export_template("a", "Mine"))
            .expect("add")
        else {
            panic!("not added");
        };
        let patch = || ExportTemplatePatch {
            name: Some("Taken".to_string()),
            choices: Some(r#"{"columns":["x"],"filters":{},"fields":[]}"#.to_string()),
        };

        // Refuse a change and a delete from another account
        assert!(
            db.update_export_template(&board_id, &mine.id, "b", patch())
                .expect("update")
                .is_none()
        );
        assert!(
            !db.delete_export_template(&board_id, &mine.id, "b")
                .expect("delete")
        );
        let row = db.board(&board_id).expect("board").expect("row");
        assert_eq!(row.export_templates, vec![mine.clone()]);

        // Change the template as its owner
        let renamed = db
            .update_export_template(&board_id, &mine.id, "a", patch())
            .expect("update")
            .expect("own template");
        assert_eq!(renamed.name, "Taken");
        assert_eq!(renamed.choices, patch().choices.expect("choices"));
        let row = db.board(&board_id).expect("board").expect("row");
        assert_eq!(row.export_templates, vec![renamed]);

        // Delete the template as its owner
        assert!(
            db.delete_export_template(&board_id, &mine.id, "a")
                .expect("delete")
        );
        let row = db.board(&board_id).expect("board").expect("row");
        assert!(row.export_templates.is_empty());
    }

    #[test]
    fn export_templates_should_stop_at_the_cap_and_missing_board() {
        let (_dir, db) = test_db();
        let board_id = db
            .create_board(&AccountId::ownerless(), "Work")
            .expect("create board");
        for n in 0..MAX_EXPORT_TEMPLATES {
            let added = db
                .add_export_template(&board_id, export_template("a", &format!("T{n}")))
                .expect("add");
            assert!(matches!(added, ExportTemplateAdd::Added(_)), "template {n}");
        }
        assert_eq!(
            db.add_export_template(&board_id, export_template("a", "More"))
                .expect("add"),
            ExportTemplateAdd::Full
        );
        assert_eq!(
            db.add_export_template("nope", export_template("a", "Lost"))
                .expect("add"),
            ExportTemplateAdd::NoBoard
        );
    }

    #[test]
    fn report_bookmarks_should_show_a_private_one_only_to_its_owner() {
        let private = bookmark("a", "Private", false);
        let shared = bookmark("a", "Shared", true);
        assert!(private.visible_to("a"));
        assert!(!private.visible_to("b"));
        assert!(shared.visible_to("b"));
    }

    #[test]
    fn feed_tokens_should_be_indexed_when_a_version_15_file_is_upgraded() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("upgrade.redb");
        let path = path.to_str().expect("utf8");
        let board_id = {
            let db = Db::connect(path).expect("db");
            let board_id = db
                .create_board(&AccountId::ownerless(), "Work")
                .expect("create board");
            set_feed_token(&db, &board_id, "tok123");
            let txn = db.db.begin_write().expect("write");
            txn.delete_table(FEED_TOKENS).expect("drop index");
            txn.open_table(META)
                .expect("meta")
                .insert(SCHEMA_VERSION_KEY, 15)
                .expect("stamp");
            txn.commit().expect("commit");
            board_id
        };
        let db = Db::connect(path).expect("upgrade from version 15");
        let found = db
            .board_by_feed_token("tok123")
            .expect("lookup")
            .expect("the token resolves after the upgrade");
        assert_eq!(found.id, board_id);
    }
}

#[cfg(test)]
mod pomodori_restore_tests {
    //! The one-time backfill must restore KanbanFlow's "Pomodori" in labels an earlier release
    //! rewrote to "Pomodoros", run exactly once, and never touch user-customized labels. The tests
    //! clear the restore marker, rename labels, and reconnect to check the rename happens once and
    //! the starter board is left alone.

    use super::*;

    fn test_db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        (dir, db)
    }

    /// Drops the one-time marker to simulate a pre-upgrade startup state.
    fn clear_restore_marker(db: &Db) {
        let txn = db.db.begin_write().expect("write txn");
        txn.open_table(SETTINGS)
            .expect("settings table")
            .remove("pomodori_restore_done")
            .expect("remove marker");
        txn.commit().expect("commit");
    }

    fn label_of(db: &Db, color_id: &str) -> String {
        db.color(color_id)
            .expect("get color")
            .expect("color exists")
            .label
    }

    #[test]
    fn restore_should_rename_pomodoros_labels_exactly_once() {
        let (_dir, db) = test_db();
        let board = db
            .create_board(&AccountId::ownerless(), "Legacy")
            .expect("create board");
        let colors = db.list_colors(&board).expect("list colors");

        // A board the earlier rename touched, plus a label of the user's own
        let ids: Vec<String> = colors.iter().take(5).map(|c| c.id.clone()).collect();
        db.update_color(&ids[0], Some("1 Pomodoro"), None, None, None)
            .expect("singular");
        db.update_color(&ids[1], Some("2 Pomodoros"), None, None, None)
            .expect("two");
        db.update_color(&ids[2], Some("3 Pomodoros"), None, None, None)
            .expect("three");
        db.update_color(&ids[3], Some(">3 Pomodoros"), None, None, None)
            .expect("many");
        db.update_color(&ids[4], Some("Pomodoros galore"), None, None, None)
            .expect("custom");

        clear_restore_marker(&db);
        db.restore_pomodori_labels().expect("restore");

        assert_eq!(label_of(&db, &ids[0]), "1 Pomodoro", "singular unchanged");
        assert_eq!(label_of(&db, &ids[1]), "2 Pomodori");
        assert_eq!(label_of(&db, &ids[2]), "3 Pomodori");
        assert_eq!(label_of(&db, &ids[3]), ">3 Pomodori");
        assert_eq!(
            label_of(&db, &ids[4]),
            "Pomodoros galore",
            "user-customized label preserved"
        );

        // Re-running must be a no-op (marker short-circuits the pass)
        db.update_color(&ids[1], Some("2 Pomodoros"), None, None, None)
            .expect("re-set");
        db.restore_pomodori_labels().expect("second restore");
        assert_eq!(
            label_of(&db, &ids[1]),
            "2 Pomodoros",
            "marker prevents a second run"
        );
    }

    #[test]
    fn starter_board_should_keep_pomodori_across_restarts() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let path = path.to_str().expect("utf8 path");
        let board = {
            let db = Db::connect(path).expect("connect");
            db.list_boards().expect("boards")[0].id.clone()
        };
        let db = Db::connect(path).expect("reconnect");
        let labels: Vec<String> = db
            .list_colors(&board)
            .expect("colors")
            .into_iter()
            .map(|c| c.label)
            .collect();
        assert!(labels.contains(&"2 Pomodori".to_string()), "{labels:?}");
        assert!(
            !labels.iter().any(|l| l.contains("Pomodoros")),
            "{labels:?}"
        );
    }
}

#[cfg(test)]
mod builtin_template_refresh_tests {
    //! A database that stored an older built-in template snapshot picks up the
    //! shipped one on the next start. The test plants a stale snapshot,
    //! reconnects, and reads the template back to confirm the shipped version
    //! replaced it.

    use super::*;

    #[test]
    fn stale_builtin_snapshot_should_be_rewritten_on_connect() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let path = path.to_str().expect("utf8 path");
        let template_id = {
            let db = Db::connect(path).expect("connect");
            let mut row = db
                .list_templates(&AccountId::ownerless())
                .expect("templates")
                .into_iter()
                .find(|t| t.built_in && t.name == Db::BUILTIN_TEMPLATE_NAME)
                .expect("built-in template");
            let stale = serde_json::json!({"colors": [], "columns": [], "swimlanes": []});
            let stale = serde_json::to_vec(&stale).expect("json");
            let txn = db.db.begin_write().expect("write txn");
            txn_store_template(&txn, &mut row, &stale).expect("write stale row");
            txn.commit().expect("commit");
            row.id
        };
        let db = Db::connect(path).expect("reconnect");
        let row = db
            .list_templates(&AccountId::ownerless())
            .expect("templates")
            .into_iter()
            .find(|t| t.id == template_id)
            .expect("same template id kept");
        let snapshot = txn_template_snapshot(&db.read().expect("read"), &row.id)
            .expect("snapshot")
            .expect("stored");
        assert_eq!(snapshot, pomodoro_template_snapshot());
    }

    #[test]
    fn stale_builtin_snapshot_should_refresh_its_description_only() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let path = path.to_str().expect("utf8 path");
        let (pomodoro_id, other_id) = {
            let db = Db::connect(path).expect("connect");
            let rows = db
                .list_templates(&AccountId::ownerless())
                .expect("templates");
            let mut pomodoro = rows
                .iter()
                .find(|t| t.built_in && t.name == Db::BUILTIN_TEMPLATE_NAME)
                .expect("pomodoro built-in")
                .clone();
            let mut other = rows
                .iter()
                .find(|t| t.built_in && t.name == Db::KANBAN_BASICS_TEMPLATE_NAME)
                .expect("other built-in")
                .clone();
            let other_snapshot =
                serde_json::to_vec(&kanban_basics_template_snapshot()).expect("json");
            let stale = serde_json::to_vec(&serde_json::json!({"colors": []})).expect("json");
            pomodoro.description = "column and swimlane layout".to_string();
            other.description = "kept as stored".to_string();
            let txn = db.db.begin_write().expect("write txn");
            txn_store_template(&txn, &mut pomodoro, &stale).expect("write stale row");
            txn_store_template(&txn, &mut other, &other_snapshot).expect("write other row");
            txn.commit().expect("commit");
            (pomodoro.id, other.id)
        };
        let db = Db::connect(path).expect("reconnect");
        let rows = db
            .list_templates(&AccountId::ownerless())
            .expect("templates");
        let pomodoro = rows.iter().find(|t| t.id == pomodoro_id).expect("pomodoro");
        assert!(pomodoro.description.starts_with("Pomodoro board:"));
        let other = rows.iter().find(|t| t.id == other_id).expect("other");
        assert_eq!(other.description, "kept as stored");
    }
}

#[cfg(test)]
mod schema_version_tests {
    //! The `meta` stamp: fresh and older files are stamped with
    //! [`SCHEMA_VERSION`], a newer file is refused without application
    //! writes (byte-identical when it was closed cleanly).
    //! The tests cover version 1 and 2 files opening with their rows intact,
    //! newer files refused untouched, and crash-left copies.

    use std::collections::BTreeMap;

    use redb::TableHandle;
    use sha2::{Digest, Sha256};

    use super::*;
    use crate::auth::new_api_token_record;
    use crate::db::support::{drop_seeded_roles, list_api_tokens};
    use crate::models::{AgentRoleRow, FieldKind, FieldOwner, RepeatKind};
    use crate::permissions::Preset;

    fn lead_role_permissions() -> BTreeSet<Permission> {
        STANDARD_ROLES
            .iter()
            .find(|standard| standard.name == "lead")
            .expect("lead")
            .permissions()
    }

    fn temp_path() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let path = path.to_str().expect("utf8 path").to_string();
        (dir, path)
    }

    fn file_hash(path: &str) -> Vec<u8> {
        Sha256::digest(std::fs::read(path).expect("read db file")).to_vec()
    }

    fn stamp(path: &str, version: u64) {
        stamp_schema_version(path, version);
    }

    fn stamp_of(path: &str) -> Option<u64> {
        let db = redb::ReadOnlyDatabase::open(path).expect("read-only open");
        read_schema_version(&db).expect("read stamp")
    }

    /// A session id from before a restart never matches a session started after it.
    #[test]
    fn session_ids_should_differ_across_restarts() {
        let (_dir, path) = temp_path();
        let before = {
            let db = Db::connect(&path).expect("connect");
            db.begin_session(&AccountId::ownerless())
        };
        let db = Db::connect(&path).expect("reconnect");
        let after = db.begin_session(&AccountId::ownerless());
        assert!(after > before, "{after} should follow {before}");
        assert!(after < 1 << 53, "ids stay JavaScript-safe");
    }

    /// A repeat without a due date, left by an older binary, is cleared at
    /// startup and never reaches a template snapshot.
    #[test]
    fn orphan_repeats_should_be_cleared_at_startup_and_in_templates() {
        let (_dir, path) = temp_path();
        let (task_id, template_id) = {
            let db = Db::connect(&path).expect("connect");
            let board = db
                .create_board(&AccountId::ownerless(), "Old")
                .expect("board");
            let column = db.create_column(&board, "Todo", None).expect("column");
            let task = db.create_task(&column, None, "T", 1, None).expect("task");
            mutate(&db.db, TASKS, &task, |row: &mut TaskRow| {
                row.due_repeat = RepeatSchedule::from_legacy("every week");
            })
            .expect("write legacy row");
            let template = db
                .save_board_as_template(&AccountId::ownerless(), &board, "Legacy", "")
                .expect("save")
                .expect("board exists");
            (task, template)
        };
        let db = Db::connect(&path).expect("reopen");
        let task = db.task(&task_id).expect("get").expect("task");
        assert_eq!(task.due_repeat, None);
        assert!(task.due_at.is_none());
        let snapshot = txn_template_snapshot(&db.read().expect("read"), &template_id)
            .expect("get")
            .expect("snapshot");
        assert_eq!(snapshot["tasks"][0]["due_repeat"], serde_json::Value::Null);
    }

    /// A file written when a repeat was free text opens with each stored phrase read as its
    /// schedule, and a phrase the old reader did not know reads as no repeat.
    #[test]
    fn rows_with_string_repeats_should_read_as_schedules() {
        let (_dir, path) = temp_path();
        let ids: Vec<(String, &str)> = {
            let db = Db::connect(&path).expect("connect");
            let board = db
                .create_board(&AccountId::ownerless(), "Old")
                .expect("board");
            let column = db.create_column(&board, "Todo", None).expect("column");
            ["every week", "every 3 days", "annually", "every fortnight"]
                .into_iter()
                .map(|text| {
                    let id = db.create_task(&column, None, text, 1, None).expect("task");
                    (id, text)
                })
                .collect()
        };
        for (id, text) in &ids {
            let db = Db::connect(&path).expect("reconnect");
            let mut row =
                serde_json::to_value(db.task(id).expect("get").expect("task")).expect("json");
            drop(db);
            row["due_at"] = serde_json::json!("2099-01-01T17:00:00Z");
            row["due_repeat"] = serde_json::json!(text);
            put_raw(&path, TASKS, id, &row);
        }
        let db = Db::connect(&path).expect("reopen");
        let read: Vec<Option<(RepeatKind, u32)>> = ids
            .iter()
            .map(|(id, _)| {
                let task = db.task(id).expect("get").expect("task");
                task.due_repeat.map(|repeat| (repeat.kind, repeat.interval))
            })
            .collect();
        assert_eq!(
            read,
            [
                Some((RepeatKind::Weekly, 1)),
                Some((RepeatKind::Daily, 3)),
                Some((RepeatKind::Yearly, 1)),
                None
            ]
        );
    }

    /// Writes `row` into `table` as a version-4 file held it, with a `scopes` list.
    fn put_raw(
        path: &str,
        table: TableDefinition<'_, &str, &[u8]>,
        key: &str,
        row: &serde_json::Value,
    ) {
        let db = Database::create(path).expect("raw open");
        let txn = db.begin_write().expect("write txn");
        {
            let mut tbl = txn.open_table(table).expect("table");
            let raw = serde_json::to_vec(row).expect("json");
            tbl.insert(key, raw.as_slice()).expect("insert");
        }
        txn.commit().expect("commit");
    }

    /// A version-4 file's `scopes` lists become one `scope`: `write` turns into `admin` and
    /// `read` stays, for tokens and for pending device requests.
    #[test]
    fn version_4_file_should_rewrite_scope_lists_to_one_scope() {
        let (_dir, path) = temp_path();
        drop(Db::connect(&path).expect("connect"));
        let mut tokens = Vec::new();
        for (name, scopes) in [
            ("reader", vec!["read"]),
            ("writer", vec!["write"]),
            ("both", vec!["read", "write"]),
        ] {
            let (record, _) =
                new_api_token_record(&AccountId::ownerless(), name, AuthScope::Read, None);
            let mut row = serde_json::to_value(&record).expect("json");
            let object = row.as_object_mut().expect("object");
            object.remove("scope");
            object.insert("scopes".to_string(), serde_json::json!(scopes));
            put_raw(&path, API_TOKENS, &record.id, &row);
            tokens.push(record.id);
        }
        let request = serde_json::json!({
            "device_code_hash": "hash",
            "user_code": "BCDFGHJK",
            "client_name": "waiting",
            "scopes": ["read", "write"],
            "status": "pending",
            "created_at": 0,
            "expires_at": i64::MAX,
            "last_poll_at": null,
        });
        put_raw(&path, DEVICE_AUTHS, "hash", &request);
        stamp(&path, 4);
        {
            let db = Db::connect(&path).expect("open version 4");
            let mut held: Vec<_> = list_api_tokens(&db)
                .expect("list")
                .into_iter()
                .map(|record| (record.name, record.scope))
                .collect();
            held.sort_by(|a, b| a.0.cmp(&b.0));
            assert_eq!(
                held,
                [
                    ("both".to_string(), AuthScope::Admin),
                    ("reader".to_string(), AuthScope::Read),
                    ("writer".to_string(), AuthScope::Admin),
                ]
            );
            let waiting = db.pending_device_auth("BCDFGHJK", 1).expect("pending");
            assert_eq!(waiting.expect("request").scope, AuthScope::Admin);
        }
        assert_eq!(stamp_of(&path), Some(SCHEMA_VERSION));
    }

    #[test]
    fn fresh_db_should_be_stamped_with_current_version() {
        let (_dir, path) = temp_path();
        drop(Db::connect(&path).expect("connect"));
        assert_eq!(stamp_of(&path), Some(SCHEMA_VERSION));
    }

    #[test]
    fn unstamped_db_should_open_and_be_stamped() {
        let (_dir, path) = temp_path();
        let boards = {
            let db = Db::connect(&path).expect("connect");
            let txn = db.db.begin_write().expect("write txn");
            txn.delete_table(META).expect("drop meta");
            txn.commit().expect("commit");
            db.list_boards().expect("boards").len()
        };
        assert_eq!(stamp_of(&path), None, "file predates the meta table");

        let db = Db::connect(&path).expect("open unstamped file");
        assert_eq!(db.list_boards().expect("boards").len(), boards);
        drop(db);
        assert_eq!(stamp_of(&path), Some(SCHEMA_VERSION));
    }

    #[test]
    fn version_5_file_should_upgrade_to_current_keeping_its_tokens() {
        let (_dir, path) = temp_path();
        let (record, _) =
            new_api_token_record(&AccountId::ownerless(), "kept", AuthScope::Work, None);
        {
            let db = Db::connect(&path).expect("connect");
            db.create_api_token(&record).expect("token");
        }
        stamp(&path, 5);
        let db = Db::connect(&path).expect("open version 5");
        let held = list_api_tokens(&db).expect("list");
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].scope, AuthScope::Work);
        drop(db);
        assert_eq!(stamp_of(&path), Some(SCHEMA_VERSION));
    }

    #[test]
    fn version_68_file_should_give_standard_roles_boards_read_and_no_other_role() {
        let (_dir, path) = temp_path();
        let account = AccountId::ownerless();
        let held = BTreeSet::from([Permission::TasksRead, Permission::CommentsWrite]);
        let (planner, custom, covered) = {
            let db = Db::connect(&path).expect("connect");
            let planner = db
                .create_agent_role(account.as_str(), "planner", held.clone())
                .expect("planner");
            let custom = db
                .create_agent_role(account.as_str(), "scribe", held.clone())
                .expect("custom");
            let with_read = BTreeSet::from([Permission::BoardsRead, Permission::TasksRead]);
            let covered = db
                .create_agent_role(account.as_str(), "verifier", with_read)
                .expect("verifier");
            (planner.id, custom.id, covered.id)
        };
        stamp(&path, 68);

        let db = Db::connect(&path).expect("open version 68");
        let role = |id: &str| -> AgentRoleRow {
            read_one(&db.db, AGENT_ROLES, id)
                .expect("read")
                .expect("row")
        };
        let mut expected = held.clone();
        expected.insert(Permission::BoardsRead);
        assert_eq!(role(&planner).permissions, expected);
        assert_eq!(role(&custom).permissions, held);
        assert_eq!(
            role(&covered).permissions,
            BTreeSet::from([Permission::BoardsRead, Permission::TasksRead])
        );
        drop(db);
        assert_eq!(stamp_of(&path), Some(SCHEMA_VERSION));
    }

    /// A version-62 file opens with its tokens' permissions unchanged, an issuing token's child
    /// lifetime read as one hour, and empty agent role tables.
    #[test]
    fn version_62_file_should_open_with_one_hour_children_and_no_agent_roles() {
        let (_dir, path) = temp_path();
        let (record, _) =
            new_api_token_record(&AccountId::ownerless(), "lead", AuthScope::Work, None);
        {
            let db = Db::connect(&path).expect("connect");
            db.create_api_token(&record).expect("token");
        }
        edit_raw(&path, API_TOKENS, &record.id, |object| {
            object.remove("child_lifetime_hours");
        });
        stamp(&path, 62);
        let db = Db::connect(&path).expect("open version 62");
        let held = list_api_tokens(&db).expect("list");
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].child_lifetime_hours, 1);
        assert_eq!(held[0].permissions, record.permissions);
        drop(db);
        assert_eq!(stamp_of(&path), Some(SCHEMA_VERSION));
        assert!(rows_of(&path, AGENT_ROLES).is_empty());
        assert!(rows_of(&path, AGENT_ROLE_GRANTS).is_empty());
    }

    /// Every key and token id of [`TOKENS_BY_ROLE_BOARD`], as `role id/board id` and token id.
    fn role_index(db: &Db) -> BTreeSet<(String, String)> {
        let txn = db.db.begin_read().expect("read txn");
        let tbl = txn
            .open_multimap_table(TOKENS_BY_ROLE_BOARD)
            .expect("table");
        let mut out = BTreeSet::new();
        for entry in tbl.iter().expect("iter") {
            let (key, values) = entry.expect("entry");
            for value in values {
                out.insert((
                    key.value().to_owned(),
                    value.expect("id").value().to_owned(),
                ));
            }
        }
        out
    }

    /// Issues a token as role `role_id` that reaches `boards`, under a fresh issuer.
    fn role_token(
        db: &Db,
        account: &AccountId,
        role_id: &str,
        name: &str,
        boards: &[&str],
        hours: i64,
    ) -> ApiTokenRecord {
        let issuer = {
            let (mut record, _) =
                new_api_token_record(account, &format!("lead-{name}"), AuthScope::Provision, None);
            record.child_lifetime_hours = hours;
            db.create_api_token(&record).expect("issuer");
            record
        };
        let (mut record, _) = new_api_token_record(account, name, AuthScope::Work, None);
        record.parent_id = Some(issuer.id);
        record.boards = BoardAccess::Only(boards.iter().map(|id| (*id).to_string()).collect());
        let hours = Hours::new(hours).expect("hours");
        db.create_api_token_as_role(role_id, record, hours, Utc::now().timestamp())
            .expect("issue")
            .expect("role")
    }

    /// The role index follows a token through issue, revoke, expiry and the board's deletion.
    #[test]
    fn role_index_should_follow_each_way_a_token_ends() {
        let (_dir, path) = temp_path();
        let db = Db::connect(&path).expect("connect");
        let account = db.create_user("alice").expect("account");
        drop_seeded_roles(&db, &account);
        let a = db.create_board(&account, "A").expect("board");
        let b = db.create_board(&account, "B").expect("board");
        let role = db
            .create_agent_role(account.as_str(), "planner", BTreeSet::new())
            .expect("role");

        let both = role_token(&db, &account, &role.id, "both", &[&a, &b], 1);
        let only_a = role_token(&db, &account, &role.id, "only-a", &[&a], 1);
        let expiring = role_token(&db, &account, &role.id, "expiring", &[&b], 1);
        let key = |board: &str, token: &ApiTokenRecord| {
            (format!("{}/{board}", role.id), token.id.clone())
        };
        assert_eq!(
            role_index(&db),
            BTreeSet::from([
                key(&a, &both),
                key(&b, &both),
                key(&a, &only_a),
                key(&b, &expiring),
            ])
        );

        let created = db
            .create_board_by(&account, "C", &both.id)
            .expect("board by token");
        assert!(role_index(&db).contains(&key(&created, &both)));
        assert_eq!(
            db.revoke_role_tokens(account.as_str(), &role.id, Some(&created))
                .expect("revoke"),
            Some(1)
        );
        assert!(role_index(&db).iter().all(|(_, id)| *id != both.id));
        let both = role_token(&db, &account, &role.id, "both-again", &[&a, &b], 2);
        assert!(db.delete_api_token(&account, &only_a.id).expect("revoke"));
        db.prune_expired_issued_tokens(expiring.expires_at.expect("expiry") + 1)
            .expect("prune");
        assert_eq!(
            role_index(&db),
            BTreeSet::from([key(&a, &both), key(&b, &both)])
        );

        db.delete_board(&b).expect("delete board");
        assert_eq!(role_index(&db), BTreeSet::from([key(&a, &both)]));
        assert!(db.delete_api_token(&account, &both.id).expect("revoke"));
        assert!(role_index(&db).is_empty());
    }

    /// One prune removes the expired issued tokens of every account with their children, and
    /// leaves the live tokens.
    #[test]
    fn pruning_should_remove_expired_issued_tokens_of_every_account() {
        let (_dir, path) = temp_path();
        let db = Db::connect(&path).expect("connect");
        let now = Utc::now().timestamp();
        let mut doomed = Vec::new();
        let mut kept = Vec::new();
        for owner in ["alice", "bob"] {
            let account = db.create_user(owner).expect("account");
            let store = |name: &str, parent: Option<&ApiTokenRecord>, expires_at: i64| {
                let (mut record, _) =
                    new_api_token_record(&account, name, AuthScope::Work, Some(expires_at));
                record.parent_id = parent.map(|parent| parent.id.clone());
                db.create_api_token(&record).expect("store");
                record
            };
            let (issuer, _) = new_api_token_record(&account, "lead", AuthScope::Provision, None);
            db.create_api_token(&issuer).expect("issuer");
            let expired = store("expired", Some(&issuer), now - 10);
            let child = store("child", Some(&expired), now + 3600);
            let live = store("live", Some(&issuer), now + 3600);
            doomed.extend([expired.id, child.id]);
            kept.extend([issuer.id, live.id]);
        }

        assert_eq!(db.prune_expired_issued_tokens(now).expect("prune"), 4);
        for id in &doomed {
            let row: Option<ApiTokenRecord> = read_one(&db.db, API_TOKENS, id).expect("read");
            assert!(row.is_none(), "{id} should be gone");
        }
        for id in &kept {
            let row: Option<ApiTokenRecord> = read_one(&db.db, API_TOKENS, id).expect("read");
            assert!(row.is_some(), "{id} should stay");
        }
    }

    /// Deleting a role leaves no role, grant, index or token row of it, and keeps another role's.
    #[test]
    fn delete_agent_role_should_leave_no_row_of_the_role() {
        let (_dir, path) = temp_path();
        let (account, kept_role, kept_token) = {
            let db = Db::connect(&path).expect("connect");
            let account = db.create_user("alice").expect("account");
            drop_seeded_roles(&db, &account);
            let a = db.create_board(&account, "A").expect("board");
            let b = db.create_board(&account, "B").expect("board");
            let role = db
                .create_agent_role(account.as_str(), "planner", BTreeSet::new())
                .expect("role");
            let kept = db
                .create_agent_role(account.as_str(), "keeper", BTreeSet::new())
                .expect("role");
            for board in [&a, &b] {
                for id in [&role.id, &kept.id] {
                    assert!(
                        db.grant_agent_role(account.as_str(), id, board)
                            .expect("grant")
                    );
                }
            }
            role_token(&db, &account, &role.id, "one", &[&a], 1);
            role_token(&db, &account, &role.id, "two", &[&a, &b], 1);
            let kept_token = role_token(&db, &account, &kept.id, "kept", &[&b], 1);
            assert_eq!(
                db.delete_agent_role("someone-else", &role.id)
                    .expect("foreign"),
                None
            );
            assert_eq!(
                db.delete_agent_role(account.as_str(), &role.id)
                    .expect("delete"),
                Some(2)
            );
            assert_eq!(
                db.delete_agent_role(account.as_str(), &role.id)
                    .expect("again"),
                None
            );
            assert!(
                role_index(&db)
                    .iter()
                    .all(|(key, _)| key.starts_with(&kept.id))
            );
            (account, kept.id, kept_token.id)
        };
        let roles = rows_of(&path, AGENT_ROLES);
        assert_eq!(roles.keys().collect::<Vec<_>>(), [&kept_role]);
        let grants = rows_of(&path, AGENT_ROLE_GRANTS);
        assert!(grants.keys().all(|key| key.starts_with(&kept_role)));
        assert_eq!(grants.len(), 2);
        let db = Db::connect(&path).expect("reopen");
        let tokens = db.list_account_api_tokens(&account).expect("tokens");
        assert!(tokens.iter().any(|token| token.id == kept_token));
        assert_eq!(
            db.list_agent_roles(account.as_str()).expect("roles").len(),
            1
        );
    }

    #[test]
    fn revoke_calls_should_refuse_a_foreign_role_and_keep_its_tokens() {
        let (_dir, path) = temp_path();
        let db = Db::connect(&path).expect("connect");
        let owner = db.create_user("alice").expect("account");
        let other = db.create_user("bob").expect("account");
        drop_seeded_roles(&db, &owner);

        // Set up the owner's role with a grant and a token
        let board = db.create_board(&owner, "A").expect("board");
        let role = db
            .create_agent_role(owner.as_str(), "planner", BTreeSet::new())
            .expect("role");
        assert!(
            db.grant_agent_role(owner.as_str(), &role.id, &board)
                .expect("grant")
        );
        let token = role_token(&db, &owner, &role.id, "one", &[&board], 1);

        // Refuse the foreign account and keep the role and token
        assert_eq!(
            db.revoke_role_tokens(other.as_str(), &role.id, None)
                .expect("foreign"),
            None
        );
        assert_eq!(
            db.revoke_agent_role(other.as_str(), &role.id, &board)
                .expect("foreign"),
            None
        );

        // Check that the refusals left the token and the grant in place
        let tokens = db.list_account_api_tokens(&owner).expect("tokens");
        assert!(tokens.iter().any(|record| record.id == token.id));
        assert_eq!(
            db.agent_role_boards(&role.id).expect("boards"),
            vec![board.clone()]
        );

        // Check that the owner's own revokes still return their token counts
        assert_eq!(
            db.revoke_role_tokens(owner.as_str(), &role.id, None)
                .expect("revoke"),
            Some(1)
        );
        role_token(&db, &owner, &role.id, "two", &[&board], 1);
        assert_eq!(
            db.revoke_agent_role(owner.as_str(), &role.id, &board)
                .expect("revoke"),
            Some(1)
        );
    }

    #[test]
    fn revoking_role_tokens_should_count_each_live_token_once() {
        let (_dir, path) = temp_path();
        let db = Db::connect(&path).expect("connect");
        let owner = db.create_user("alice").expect("account");
        drop_seeded_roles(&db, &owner);
        let board = db.create_board(&owner, "A").expect("board");
        let role = db
            .create_agent_role(owner.as_str(), "planner", BTreeSet::new())
            .expect("role");
        let issued = role_token(&db, &owner, &role.id, "one", &[&board], 1);
        let (mut child, _) = new_api_token_record(&owner, "two", AuthScope::Work, None);
        child.parent_id = Some(issued.id.clone());
        child.boards = BoardAccess::Only(BTreeSet::from([board.clone()]));
        let child = db
            .create_api_token_as_role(&role.id, child, Hours::DEFAULT, Utc::now().timestamp())
            .expect("issue")
            .expect("role");
        let (unrelated, _) = new_api_token_record(&owner, "other", AuthScope::Work, None);
        db.create_api_token(&unrelated).expect("unrelated");

        assert_eq!(
            db.revoke_role_tokens(owner.as_str(), &role.id, None)
                .expect("revoke"),
            Some(2)
        );
        let tokens = db.list_account_api_tokens(&owner).expect("tokens");
        assert!(tokens.iter().all(|record| record.id != issued.id));
        assert!(tokens.iter().all(|record| record.id != child.id));
        assert!(tokens.iter().any(|record| record.id == unrelated.id));
    }

    #[test]
    fn deleting_child_tokens_should_count_each_live_token_once() {
        let (_dir, path) = temp_path();
        let db = Db::connect(&path).expect("connect");
        let owner = db.create_user("alice").expect("account");
        let (parent, _) = new_api_token_record(&owner, "parent", AuthScope::Work, None);
        let (mut first, _) = new_api_token_record(&owner, "first", AuthScope::Work, None);
        first.parent_id = Some(parent.id.clone());
        let (mut second, _) = new_api_token_record(&owner, "second", AuthScope::Work, None);
        second.parent_id = Some(parent.id.clone());
        let (mut grandchild, _) = new_api_token_record(&owner, "grandchild", AuthScope::Work, None);
        grandchild.parent_id = Some(first.id.clone());
        for record in [&parent, &first, &second, &grandchild] {
            db.create_api_token(record).expect("token");
        }

        assert_eq!(
            db.delete_child_api_tokens(&owner, &parent.id, None)
                .expect("delete"),
            3
        );
        let tokens = db.list_account_api_tokens(&owner).expect("tokens");
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].id, parent.id);
    }

    #[test]
    fn removing_every_token_of_an_account_should_delete_the_tree_and_count_each_live_token_once() {
        let (_dir, path) = temp_path();
        let db = Db::connect(&path).expect("connect");
        let owner = db.create_user("alice").expect("account");
        let named = |name: &str, id: &str, parent: Option<&str>| {
            let (mut record, _) = new_api_token_record(&owner, name, AuthScope::Work, None);
            record.id = id.to_string();
            record.parent_id = parent.map(str::to_string);
            record
        };
        let parent = named("parent", "b-parent", None);
        let child = named("child", "a-child", Some("b-parent"));
        let grandchild = named("grandchild", "c-grandchild", Some("a-child"));
        let flat = named("flat", "e-flat", None);
        let suspended = named("suspended", "d-suspended", Some("b-parent"));
        for record in [&parent, &child, &grandchild, &flat] {
            db.create_api_token(record).expect("token");
        }
        let txn = db.db.begin_write().expect("write");
        write_one(&txn, SUSPENDED_TOKENS, &suspended.id, &suspended).expect("suspended");
        mmap_insert(&txn, TOKENS_BY_ACCOUNT, owner.as_str(), &suspended.id).expect("index");
        let removed = txn_remove_tokens_of(&txn, owner.as_str()).expect("remove");
        assert_eq!(removed, 4);
        assert!(
            txn_account_tokens(&txn, owner.as_str())
                .expect("tokens")
                .is_empty()
        );
        assert!(
            txn_mmap_get(&txn, TOKENS_BY_ACCOUNT, owner.as_str())
                .expect("index")
                .is_empty()
        );
        txn.commit().expect("commit");
    }

    fn role_names(db: &Db, account: &AccountId) -> Vec<String> {
        let mut names: Vec<String> = db
            .list_agent_roles(account.as_str())
            .expect("roles")
            .into_iter()
            .map(|role| role.name)
            .collect();
        names.sort();
        names
    }

    fn standard_names() -> Vec<String> {
        let mut names: Vec<String> = STANDARD_ROLES
            .iter()
            .map(|standard| standard.name.to_string())
            .collect();
        names.sort();
        names
    }

    /// A new account holds the standard roles, and a version-74 account with none gets them while
    /// an account that holds a role keeps only that one.
    #[test]
    fn standard_roles_added_once_on_upgrade_and_account_creation() {
        let (_dir, path) = temp_path();
        let (bare, custom) = {
            let db = Db::connect(&path).expect("connect");
            let bare = db.create_user("bare").expect("bare");
            assert_eq!(role_names(&db, &bare), standard_names());
            let custom = db.create_user("custom").expect("custom");
            drop_seeded_roles(&db, &bare);
            for role in db.list_agent_roles(custom.as_str()).expect("roles") {
                if role.name != "planner" {
                    db.delete_agent_role(custom.as_str(), &role.id)
                        .expect("delete");
                }
            }
            (bare, custom)
        };
        stamp(&path, 74);
        let db = Db::connect(&path).expect("open version 74");
        assert_eq!(role_names(&db, &bare), standard_names());
        assert_eq!(role_names(&db, &custom), ["planner"]);
        drop(db);
        assert_eq!(stamp_of(&path), Some(SCHEMA_VERSION));
    }

    /// A standard role the owner deleted or edited stays that way after a later start.
    #[test]
    fn deleted_standard_role_is_not_re_added() {
        let (_dir, path) = temp_path();
        let (account, edited) = {
            let db = Db::connect(&path).expect("connect");
            let account = db.create_user("owner").expect("account");
            let roles = db.list_agent_roles(account.as_str()).expect("roles");
            let find = |name: &str| roles.iter().find(|role| role.name == name).expect(name);
            db.delete_agent_role(account.as_str(), &find("planner").id)
                .expect("delete");
            let held = BTreeSet::from([Permission::TasksRead]);
            db.update_agent_role(account.as_str(), &find("lead").id, None, Some(held))
                .expect("edit");
            (account, find("lead").id.clone())
        };
        let db = Db::connect(&path).expect("reopen");
        let names = role_names(&db, &account);
        assert!(!names.contains(&"planner".to_string()));
        assert_eq!(names.len(), STANDARD_ROLES.len() - 1);
        let lead = db
            .agent_role(account.as_str(), &edited)
            .expect("read")
            .expect("lead");
        assert_eq!(lead.permissions, BTreeSet::from([Permission::TasksRead]));
    }

    /// A version-66 file opens with the role index filled from its role tokens.
    #[test]
    fn version_66_file_should_open_with_its_role_tokens_indexed() {
        let (_dir, path) = temp_path();
        let expected = {
            let db = Db::connect(&path).expect("connect");
            let account = db.create_user("alice").expect("account");
            drop_seeded_roles(&db, &account);
            let board = db.create_board(&account, "A").expect("board");
            let role = db
                .create_agent_role(account.as_str(), "planner", BTreeSet::new())
                .expect("role");
            let token = role_token(&db, &account, &role.id, "agent", &[&board], 1);
            let txn = db.db.begin_write().expect("write txn");
            txn.delete_multimap_table(TOKENS_BY_ROLE_BOARD)
                .expect("drop");
            txn.commit().expect("commit");
            BTreeSet::from([(format!("{}/{board}", role.id), token.id)])
        };
        stamp(&path, 66);
        let db = Db::connect(&path).expect("open version 66");
        assert_eq!(role_index(&db), expected);
        drop(db);
        assert_eq!(stamp_of(&path), Some(SCHEMA_VERSION));
    }

    /// Writes an epic in a Done column with one child in a Done column and another in a Done
    /// column or not as `child_in_done` says, an epic with no child outside Done and a plain task
    /// in Done, reopens the file as a version-130 file whose epics are not closed, and returns
    /// whether each of the three is closed after the upgrade.
    fn closed_after_version_130_upgrade(child_in_done: bool) -> [bool; 3] {
        let (_dir, path) = temp_path();
        let rows = {
            // Build the epics, the children and the plain task
            let db = Db::connect(&path).expect("connect");
            let board = db
                .create_board(&AccountId::ownerless(), "Old")
                .expect("board");
            let todo = db.create_column(&board, "Todo", None).expect("column");
            let done = db.create_column(&board, "Done", None).expect("column");
            db.set_column_done(&done, true).expect("done flag");
            let make_epic = |column: &str, title: &str| {
                let epic = db.create_task(column, None, title, 1, None).expect("epic");
                db.apply_task_change(&epic, Actor::SYSTEM, |row| {
                    row.kind = TaskKind::Epic;
                    ((), true)
                })
                .expect("epic kind");
                epic
            };
            let epic = make_epic(&done, "Epic");
            let outside = make_epic(&todo, "Outside");
            let plain = db.create_task(&done, None, "Plain", 1, None).expect("task");
            let finished = db
                .create_task(&done, None, "Finished", 1, None)
                .expect("child");
            let last = if child_in_done { &done } else { &todo };
            let other = db.create_task(last, None, "Other", 1, None).expect("child");
            for child in [&finished, &other] {
                db.add_task_link(child, LinkKind::Parent, &epic, None, Actor::SYSTEM)
                    .expect("link");
            }
            [epic, outside, plain]
        };

        // Rewind the file to version 130 with every epic open
        for id in &rows {
            edit_raw(&path, TASKS, id, |object| {
                object.insert("closed".to_string(), serde_json::Value::Bool(false));
            });
        }
        stamp(&path, 130);

        // Reopen the file and read each row
        let db = Db::connect(&path).expect("open version 130");
        rows.map(|id| db.task(&id).expect("read").expect("row kept").closed)
    }

    /// A version-130 file's epic in a Done column whose every child is in a Done column is closed
    /// by the upgrade.
    #[test]
    fn open_should_close_a_finished_epic_in_done() {
        assert!(closed_after_version_130_upgrade(true)[0]);
    }

    /// A version-130 file's epic in a Done column with a child outside a Done column stays open.
    #[test]
    fn open_should_keep_an_epic_with_an_open_child_open() {
        assert!(!closed_after_version_130_upgrade(false)[0]);
    }

    /// A version-130 file's epic outside a Done column and its plain task in Done stay open.
    #[test]
    fn open_should_leave_an_epic_outside_done_and_a_plain_task_in_done_open() {
        let [_, outside, plain] = closed_after_version_130_upgrade(true);
        assert!(!outside);
        assert!(!plain);
    }

    /// Applies `edit` to the row `key` of `table` as stored.
    fn edit_raw(
        path: &str,
        table: TableDefinition<'_, &str, &[u8]>,
        key: &str,
        edit: impl FnOnce(&mut JsonObject),
    ) {
        let db = Database::create(path).expect("raw open");
        let txn = db.begin_write().expect("write txn");
        {
            let mut tbl = txn.open_table(table).expect("table");
            let mut row: serde_json::Value = {
                let guard = tbl.get(key).expect("get").expect("row");
                serde_json::from_slice(guard.value()).expect("json")
            };
            edit(row.as_object_mut().expect("object"));
            let raw = serde_json::to_vec(&row).expect("json");
            tbl.insert(key, raw.as_slice()).expect("insert");
        }
        txn.commit().expect("commit");
    }

    /// Removes the fields a version-26 file did not store from the row `key` of `table`.
    fn strip_grants(path: &str, table: TableDefinition<'_, &str, &[u8]>, key: &str) {
        edit_raw(path, table, key, |object| {
            object.remove("permissions");
            object.remove("boards");
        });
    }

    /// Takes `tasks.bin` off the row `key` of `table`, as a version-40 file stored it.
    fn strip_bin(path: &str, table: TableDefinition<'_, &str, &[u8]>, key: &str) {
        edit_raw(path, table, key, |object| {
            object["permissions"]
                .as_array_mut()
                .expect("permissions")
                .retain(|name| {
                    name != "tasks.bin" && name != "labels.manage" && name != "epics.manage"
                });
        });
    }

    /// Every row of `table` as JSON, keyed by id.
    #[must_use]
    fn rows_of(
        path: &str,
        table: TableDefinition<'_, &str, &[u8]>,
    ) -> BTreeMap<String, serde_json::Value> {
        let db = redb::ReadOnlyDatabase::open(path).expect("read-only open");
        let txn = db.begin_read().expect("read txn");
        let tbl = txn.open_table(table).expect("table");
        tbl.iter()
            .expect("iter")
            .map(|item| {
                let (key, value) = item.expect("row");
                let row = serde_json::from_slice(value.value()).expect("json");
                (key.value().to_owned(), row)
            })
            .collect()
    }

    /// A version-40 file's tokens and device requests at the lead or admin preset gain
    /// `tasks.bin`, and a custom set and the lower presets keep what they hold.
    #[test]
    fn version_40_file_should_grant_the_bin_to_lead_and_admin_presets_and_no_custom_set() {
        let (_dir, path) = temp_path();
        let account = AccountId::ownerless();
        let (presets, custom, suspended_id) = {
            let db = Db::connect(&path).expect("connect");
            let mut presets = Vec::new();
            for scope in AuthScope::ALL {
                let (record, _) = new_api_token_record(&account, scope.as_str(), scope, None);
                db.create_api_token(&record).expect("token");
                presets.push((scope, record.id));
            }
            let mut custom = Vec::new();
            for (scope, extra) in [
                (AuthScope::Provision, Permission::BoardsDelete),
                (AuthScope::Work, Permission::TasksDelete),
            ] {
                let name = format!("custom-{}", scope.as_str());
                let (mut record, _) = new_api_token_record(&account, &name, scope, None);
                record.permissions.insert(extra);
                db.create_api_token(&record).expect("token");
                custom.push(record.id);
            }
            let (record, _) =
                new_api_token_record(&account, "suspended", AuthScope::Provision, None);
            db.create_api_token(&record).expect("token");
            let txn = db.db.begin_write().expect("write txn");
            move_row_to(&txn, API_TOKENS, &record.id, SUSPENDED_TOKENS, &record.id)
                .expect("suspend");
            txn.commit().expect("commit");
            (presets, custom, record.id)
        };
        let device = DeviceAuthRow {
            device_code_hash: "hash".to_string(),
            user_code: "CODE0000".to_string(),
            client_name: "device".to_string(),
            scope: AuthScope::Provision,
            permissions: AuthScope::Provision.permissions(),
            boards: BoardAccess::All,
            status: DeviceAuthStatus::Pending,
            created_at: 1,
            expires_at: i64::MAX,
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
        let value = serde_json::to_value(&device).expect("json");
        put_raw(&path, DEVICE_AUTHS, &device.device_code_hash, &value);
        for (table, key) in presets
            .iter()
            .map(|(_, id)| (API_TOKENS, id))
            .chain(custom.iter().map(|id| (API_TOKENS, id)))
            .chain([
                (SUSPENDED_TOKENS, &suspended_id),
                (DEVICE_AUTHS, &device.device_code_hash),
            ])
        {
            strip_bin(&path, table, key);
        }
        stamp(&path, 40);

        let db = Db::connect(&path).expect("open version 40");
        let holds_bin = |table, id: &str| {
            let row: ApiTokenRecord = read_one(&db.db, table, id).expect("read").expect("row");
            row.permissions.contains(&Permission::TasksBin)
        };
        for (scope, id) in &presets {
            let token: ApiTokenRecord = read_one(&db.db, API_TOKENS, id)
                .expect("read")
                .expect("row");
            assert!(token.permissions == scope.permissions(), "{scope:?}");
        }
        for id in &custom {
            assert!(!holds_bin(API_TOKENS, id), "a custom set gained tasks.bin");
        }
        assert!(holds_bin(SUSPENDED_TOKENS, &suspended_id));
        let request: DeviceAuthRow = read_one(&db.db, DEVICE_AUTHS, &device.device_code_hash)
            .expect("read")
            .expect("row");
        assert!(request.permissions.contains(&Permission::TasksBin));
    }

    /// A version-50 file's tokens at the lead or admin preset gain `labels.manage` and keep
    /// `tasks.bin`, and a custom set and the lower presets keep what they hold.
    #[test]
    fn version_50_file_should_grant_label_management_to_lead_and_admin_presets_and_no_custom_set() {
        let (_dir, path) = temp_path();
        let account = AccountId::ownerless();
        let (presets, custom) = {
            let db = Db::connect(&path).expect("connect");
            let mut presets = Vec::new();
            for scope in AuthScope::ALL {
                let (record, _) = new_api_token_record(&account, scope.as_str(), scope, None);
                db.create_api_token(&record).expect("token");
                presets.push((scope, record.id));
            }
            let (mut record, _) = new_api_token_record(&account, "custom", AuthScope::Work, None);
            record.permissions.insert(Permission::TasksBin);
            db.create_api_token(&record).expect("token");
            (presets, record.id)
        };
        let strip = |object: &mut serde_json::Map<String, serde_json::Value>| {
            object["permissions"]
                .as_array_mut()
                .expect("permissions")
                .retain(|name| name != "labels.manage" && name != "epics.manage");
        };
        for key in presets.iter().map(|(_, id)| id).chain([&custom]) {
            edit_raw(&path, API_TOKENS, key, strip);
        }
        stamp(&path, 50);

        let db = Db::connect(&path).expect("open version 50");
        for (scope, id) in &presets {
            let token: ApiTokenRecord = read_one(&db.db, API_TOKENS, id)
                .expect("read")
                .expect("row");
            assert!(token.permissions == scope.permissions(), "{scope:?}");
        }
        let token: ApiTokenRecord = read_one(&db.db, API_TOKENS, &custom)
            .expect("read")
            .expect("row");
        assert!(!token.permissions.contains(&Permission::LabelsManage));
        assert!(token.permissions.contains(&Permission::TasksBin));
    }

    /// An admin-preset token made before `webhooks.manage` joined the preset gains `labels.manage`
    /// and `webhooks.manage` on the upgrade.
    #[test]
    fn version_50_file_should_grant_label_and_webhook_management_to_an_admin_token() {
        let (_dir, path) = temp_path();
        let account = AccountId::ownerless();
        let id = {
            let db = Db::connect(&path).expect("connect");
            let (record, _) = new_api_token_record(&account, "admin", AuthScope::Admin, None);
            db.create_api_token(&record).expect("token");
            record.id
        };
        edit_raw(&path, API_TOKENS, &id, |object| {
            object["permissions"]
                .as_array_mut()
                .expect("permissions")
                .retain(|name| name != "webhooks.manage" && name != "labels.manage");
        });
        stamp(&path, 50);

        let db = Db::connect(&path).expect("open version 50");
        let token: ApiTokenRecord = read_one(&db.db, API_TOKENS, &id)
            .expect("read")
            .expect("row");
        assert!(token.permissions.contains(&Permission::LabelsManage));
        assert!(token.permissions.contains(&Permission::WebhooksManage));
    }

    /// A version-57 file's tokens at the lead or admin preset gain `epics.manage`, and a custom set
    /// and the lower presets keep what they hold.
    #[test]
    fn version_57_file_should_grant_epic_management_to_lead_and_admin_presets_and_no_custom_set() {
        let (_dir, path) = temp_path();
        let account = AccountId::ownerless();
        let (presets, custom) = {
            let db = Db::connect(&path).expect("connect");
            let mut presets = Vec::new();
            for scope in AuthScope::ALL {
                let (record, _) = new_api_token_record(&account, scope.as_str(), scope, None);
                db.create_api_token(&record).expect("token");
                presets.push((scope, record.id));
            }
            let (mut record, _) = new_api_token_record(&account, "custom", AuthScope::Work, None);
            record.permissions.insert(Permission::TasksBin);
            db.create_api_token(&record).expect("token");
            (presets, record.id)
        };
        let strip = |object: &mut serde_json::Map<String, serde_json::Value>| {
            object["permissions"]
                .as_array_mut()
                .expect("permissions")
                .retain(|name| name != "epics.manage");
        };
        for key in presets.iter().map(|(_, id)| id).chain([&custom]) {
            edit_raw(&path, API_TOKENS, key, strip);
        }
        stamp(&path, 57);

        let db = Db::connect(&path).expect("open version 57");
        for (scope, id) in &presets {
            let token: ApiTokenRecord = read_one(&db.db, API_TOKENS, id)
                .expect("read")
                .expect("row");
            assert!(token.permissions == scope.permissions(), "{scope:?}");
        }
        let token: ApiTokenRecord = read_one(&db.db, API_TOKENS, &custom)
            .expect("read")
            .expect("row");
        assert!(!token.permissions.contains(&Permission::EpicsManage));
        assert!(token.permissions.contains(&Permission::TasksBin));
    }

    /// A version-57 file's tokens, which hold neither `epics.manage` nor `inbound.manage`, gain
    /// both at the admin preset and `epics.manage` alone at the lead preset.
    #[test]
    fn version_57_file_should_grant_inbound_management_to_admin_presets_beside_epics() {
        let (_dir, path) = temp_path();
        let account = AccountId::ownerless();
        let presets = {
            let db = Db::connect(&path).expect("connect");
            let mut presets = Vec::new();
            for scope in AuthScope::ALL {
                let (record, _) = new_api_token_record(&account, scope.as_str(), scope, None);
                db.create_api_token(&record).expect("token");
                presets.push((scope, record.id));
            }
            presets
        };
        let strip = |object: &mut serde_json::Map<String, serde_json::Value>| {
            object["permissions"]
                .as_array_mut()
                .expect("permissions")
                .retain(|name| name != "epics.manage" && name != "inbound.manage");
        };
        for (_, id) in &presets {
            edit_raw(&path, API_TOKENS, id, strip);
        }
        stamp(&path, 57);

        let db = Db::connect(&path).expect("open version 57");
        for (scope, id) in &presets {
            let token: ApiTokenRecord = read_one(&db.db, API_TOKENS, id)
                .expect("read")
                .expect("row");
            assert!(token.permissions == scope.permissions(), "{scope:?}");
        }
    }

    /// A version-58 file's tokens at the admin preset gain `inbound.manage`, and a custom set and
    /// the lower presets keep what they hold.
    #[test]
    fn version_58_file_should_grant_inbound_management_to_admin_presets_and_no_custom_set() {
        let (_dir, path) = temp_path();
        let account = AccountId::ownerless();
        let (presets, custom) = {
            let db = Db::connect(&path).expect("connect");
            let mut presets = Vec::new();
            for scope in AuthScope::ALL {
                let (record, _) = new_api_token_record(&account, scope.as_str(), scope, None);
                db.create_api_token(&record).expect("token");
                presets.push((scope, record.id));
            }
            let (mut record, _) = new_api_token_record(&account, "custom", AuthScope::Work, None);
            record.permissions.insert(Permission::TasksBin);
            db.create_api_token(&record).expect("token");
            (presets, record.id)
        };
        let strip = |object: &mut serde_json::Map<String, serde_json::Value>| {
            object["permissions"]
                .as_array_mut()
                .expect("permissions")
                .retain(|name| name != "inbound.manage");
        };
        for key in presets.iter().map(|(_, id)| id).chain([&custom]) {
            edit_raw(&path, API_TOKENS, key, strip);
        }
        stamp(&path, 58);

        let db = Db::connect(&path).expect("open version 58");
        for (scope, id) in &presets {
            let token: ApiTokenRecord = read_one(&db.db, API_TOKENS, id)
                .expect("read")
                .expect("row");
            assert!(token.permissions == scope.permissions(), "{scope:?}");
        }
        let token: ApiTokenRecord = read_one(&db.db, API_TOKENS, &custom)
            .expect("read")
            .expect("row");
        assert!(!token.permissions.contains(&Permission::InboundManage));
        assert!(token.permissions.contains(&Permission::TasksBin));
    }

    /// A version-58 admin token without `inbound.manage` or `feeds.manage` keeps its trimmed set
    /// through the upgrade.
    #[test]
    fn version_58_file_should_leave_a_trimmed_admin_set_without_inbound_or_feeds_management() {
        let (_dir, path) = temp_path();
        let account = AccountId::ownerless();
        let trimmed = {
            let db = Db::connect(&path).expect("connect");
            let (record, _) = new_api_token_record(&account, "trimmed", AuthScope::Admin, None);
            db.create_api_token(&record).expect("token");
            record.id
        };
        edit_raw(&path, API_TOKENS, &trimmed, |object| {
            object["permissions"]
                .as_array_mut()
                .expect("permissions")
                .retain(|name| name != "inbound.manage" && name != "feeds.manage");
        });
        stamp(&path, 58);

        let db = Db::connect(&path).expect("open version 58");
        let token: ApiTokenRecord = read_one(&db.db, API_TOKENS, &trimmed)
            .expect("read")
            .expect("row");
        assert!(!token.permissions.contains(&Permission::InboundManage));
        assert!(!token.permissions.contains(&Permission::FeedsManage));
    }

    #[test]
    fn version_85_file_should_grant_outcomes_edit_locked_to_a_full_admin_token_only() {
        let (_dir, path) = temp_path();
        let account = AccountId::ownerless();
        let ids: Vec<(AuthScope, String)> = {
            let db = Db::connect(&path).expect("connect");
            [AuthScope::Admin, AuthScope::Provision, AuthScope::Work]
                .into_iter()
                .map(|scope| {
                    let (record, _) = new_api_token_record(&account, scope.as_str(), scope, None);
                    db.create_api_token(&record).expect("token");
                    (scope, record.id)
                })
                .collect()
        };
        for (_, id) in &ids {
            edit_raw(&path, API_TOKENS, id, |object| {
                object["permissions"]
                    .as_array_mut()
                    .expect("permissions")
                    .retain(|name| name != "outcomes.edit_locked");
            });
        }
        stamp(&path, 85);

        let db = Db::connect(&path).expect("open version 85");
        for (scope, id) in &ids {
            let token: ApiTokenRecord = read_one(&db.db, API_TOKENS, id)
                .expect("read")
                .expect("row");
            assert_eq!(
                token.permissions.contains(&Permission::OutcomesEditLocked),
                *scope == AuthScope::Admin,
                "{scope:?}"
            );
        }
    }

    fn upgraded_preset_token(scope: AuthScope, version: u64, newer: &[&str]) -> ApiTokenRecord {
        let (_dir, path) = temp_path();
        let id = {
            let db = Db::connect(&path).expect("connect");
            let (record, _) =
                new_api_token_record(&AccountId::ownerless(), scope.as_str(), scope, None);
            db.create_api_token(&record).expect("token");
            record.id
        };
        let reset = [
            "tokens.issue",
            "roles.grant",
            "tasks.create",
            "tasks.edit",
            "tasks.move",
            "tasks.claim",
            "subtasks.edit",
            "subtasks.check",
        ];
        edit_raw(&path, API_TOKENS, &id, |object| {
            let held = object["permissions"].as_array_mut().expect("permissions");
            held.retain(|name| !reset.iter().chain(newer).any(|dropped| name == dropped));
            held.push(serde_json::json!("tasks.write"));
            held.push(serde_json::json!("subtasks.write"));
        });
        stamp(&path, version);

        let db = Db::connect(&path).expect("open older version");
        read_one(&db.db, API_TOKENS, &id)
            .expect("read")
            .expect("row")
    }

    #[test]
    fn version_58_admin_token_should_split_its_writes_and_gain_inbound_management_but_not_issuing()
    {
        let token = upgraded_preset_token(AuthScope::Admin, 58, &["inbound.manage"]);
        let mut expected = AuthScope::Admin.permissions();
        expected.remove(&Permission::TokensIssue);
        expected.remove(&Permission::RolesGrant);
        assert_eq!(token.permissions, expected);
    }

    #[test]
    fn version_40_lead_token_should_gain_later_lead_permissions_but_not_issuing() {
        let later = ["tasks.bin", "labels.manage", "epics.manage"];
        let token = upgraded_preset_token(AuthScope::Provision, 40, &later);
        let mut expected = AuthScope::Provision.permissions();
        expected.remove(&Permission::TokensIssue);
        expected.remove(&Permission::RolesGrant);
        assert_eq!(token.permissions, expected);
    }

    #[test]
    fn version_69_lead_token_should_gain_subtasks_delete_and_a_custom_set_should_not() {
        let (_dir, path) = temp_path();
        let account = AccountId::ownerless();
        let (lead, work, custom) = {
            let db = Db::connect(&path).expect("connect");
            let mut ids = Vec::new();
            for scope in [AuthScope::Provision, AuthScope::Work, AuthScope::Provision] {
                let name = format!("{}-{}", scope.as_str(), ids.len());
                let (record, _) = new_api_token_record(&account, &name, scope, None);
                db.create_api_token(&record).expect("token");
                ids.push(record.id);
            }
            (ids[0].clone(), ids[1].clone(), ids[2].clone())
        };
        let without = |object: &mut serde_json::Map<String, serde_json::Value>| {
            let held = object["permissions"].as_array_mut().expect("permissions");
            held.retain(|name| name != "subtasks.delete");
        };
        edit_raw(&path, API_TOKENS, &lead, without);
        edit_raw(&path, API_TOKENS, &work, without);
        edit_raw(&path, API_TOKENS, &custom, |object| {
            without(object);
            let held = object["permissions"].as_array_mut().expect("permissions");
            held.retain(|name| name != "tasks.bin");
        });
        stamp(&path, 69);

        let db = Db::connect(&path).expect("open version 69");
        let token = |id: &str| -> ApiTokenRecord {
            read_one(&db.db, API_TOKENS, id)
                .expect("read")
                .expect("row")
        };
        assert!(
            token(&lead)
                .permissions
                .contains(&Permission::SubtasksDelete)
        );
        assert!(
            !token(&work)
                .permissions
                .contains(&Permission::SubtasksDelete)
        );
        assert!(
            !token(&custom)
                .permissions
                .contains(&Permission::SubtasksDelete)
        );
    }

    #[test]
    fn version_70_file_should_fit_the_lead_role_and_leave_other_roles_and_tokens() {
        let (_dir, path) = temp_path();
        let account = AccountId::ownerless();
        let held = BTreeSet::from([Permission::TasksRead, Permission::TimeWrite]);
        let (lead, planner, token) = {
            let db = Db::connect(&path).expect("connect");
            let lead = db
                .create_agent_role(account.as_str(), "lead", held.clone())
                .expect("lead");
            let planner = db
                .create_agent_role(account.as_str(), "planner", held.clone())
                .expect("planner");
            let (record, _) = new_api_token_record(&account, "issued", AuthScope::Provision, None);
            db.create_api_token(&record).expect("token");
            (lead.id, planner.id, record)
        };
        stamp(&path, 70);

        let db = Db::connect(&path).expect("open version 70");
        let role = |id: &str| -> AgentRoleRow {
            read_one(&db.db, AGENT_ROLES, id)
                .expect("read")
                .expect("row")
        };
        let fitted = lead_role_permissions();
        assert_eq!(role(&lead).permissions, fitted);
        assert_eq!(role(&planner).permissions, held);
        let kept: ApiTokenRecord = read_one(&db.db, API_TOKENS, &token.id)
            .expect("read")
            .expect("row");
        assert_eq!(kept.permissions, token.permissions);
    }

    #[test]
    fn version_72_file_should_widen_an_untouched_lead_role_and_keep_an_edited_one() {
        let held = |extra: &[Permission]| -> BTreeSet<Permission> {
            let mut set: BTreeSet<Permission> = lead_role_permissions()
                .difference(&BTreeSet::from(LEAD_ROLE_V73_ADDED))
                .copied()
                .filter(|permission| {
                    !matches!(
                        permission,
                        Permission::SeatsManage
                            | Permission::SeatsTake
                            | Permission::LinksDelete
                            | Permission::CommentsDecideLocked
                            | Permission::EpicsManage
                            | Permission::NotificationsRead
                            | Permission::RolesRead
                    )
                })
                .collect();
            set.extend(extra.iter().copied());
            set
        };
        let edited = held(&[Permission::TimeRead]);
        let (_dir, path) = temp_path();
        let (untouched, owned, other) = {
            let db = Db::connect(&path).expect("connect");
            let untouched = db.create_agent_role("a", "lead", held(&[])).expect("lead");
            let owned = db
                .create_agent_role("b", "lead", edited.clone())
                .expect("lead");
            let other = db
                .create_agent_role("a", "planner", held(&[]))
                .expect("planner");
            (untouched.id, owned.id, other.id)
        };
        stamp(&path, 72);

        let db = Db::connect(&path).expect("open version 72");
        let role = |id: &str| -> AgentRoleRow {
            read_one(&db.db, AGENT_ROLES, id)
                .expect("read")
                .expect("row")
        };
        let mut widened = held(&[]);
        widened.extend(LEAD_ROLE_V73_ADDED);
        widened.extend([Permission::SeatsManage, Permission::SeatsTake]);
        widened.extend(SETTINGS_READ_SPLIT);
        let mut split_edited = edited.clone();
        split_edited.extend(SETTINGS_READ_SPLIT);
        let mut split_other = held(&[]);
        split_other.extend(SETTINGS_READ_SPLIT);
        let mut untouched_held = role(&untouched).permissions;
        untouched_held.remove(&Permission::LinksDelete);
        untouched_held.remove(&Permission::CommentsDecideLocked);
        untouched_held.remove(&Permission::EpicsManage);
        assert_eq!(untouched_held, widened);
        assert_eq!(role(&owned).permissions, split_edited);
        assert_eq!(role(&other).permissions, split_other);
    }

    #[test]
    fn open_should_add_roles_read_and_notifications_read_once() {
        let split = ["roles.read", "notifications.read"];
        let names = |row: &serde_json::Value| -> BTreeSet<String> {
            row["permissions"]
                .as_array()
                .expect("permissions")
                .iter()
                .map(|name| name.as_str().expect("name").to_owned())
                .collect()
        };
        let (_dir, path) = temp_path();
        let account = AccountId::ownerless();
        let (reader, other, role) = {
            let db = Db::connect(&path).expect("connect");
            let mut made = 0;
            let mut make = |held: &[Permission]| {
                made += 1;
                let name = format!("t-{made}");
                let (mut record, _) = new_api_token_record(&account, &name, AuthScope::Read, None);
                record.permissions = held.iter().copied().collect();
                db.create_api_token(&record).expect("token");
                record.id
            };
            let reader = make(&[Permission::BoardsRead, Permission::SettingsRead]);
            let other = make(&[Permission::BoardsRead, Permission::TasksRead]);
            let role = db
                .create_agent_role("a", "lead", lead_role_permissions())
                .expect("lead")
                .id;
            (reader, other, role)
        };
        let strip = |table: Rows, key: &str| {
            edit_raw(&path, table, key, |object| {
                let held = object["permissions"].as_array_mut().expect("permissions");
                held.retain(|name| !split.iter().any(|dropped| name == dropped));
            });
        };
        strip(API_TOKENS, &reader);
        strip(API_TOKENS, &other);
        strip(AGENT_ROLES, &role);
        stamp(&path, 87);

        drop(Db::connect(&path).expect("open version 87"));
        let opened = |table: Rows, key: &str| rows_of(&path, table)[key].clone();
        let gained = |row: &serde_json::Value| {
            let held = names(row);
            split.iter().all(|name| held.contains(*name))
        };
        assert!(gained(&opened(API_TOKENS, &reader)));
        assert!(gained(&opened(AGENT_ROLES, &role)));
        assert!(!names(&opened(API_TOKENS, &other)).contains("roles.read"));

        let first = (rows_of(&path, API_TOKENS), rows_of(&path, AGENT_ROLES));
        stamp(&path, 87);
        drop(Db::connect(&path).expect("open version 87 again"));
        assert_eq!(first.0, rows_of(&path, API_TOKENS));
        assert_eq!(first.1, rows_of(&path, AGENT_ROLES));
    }

    #[test]
    fn open_should_give_older_admin_tokens_webhooks_manage_once() {
        let held = |path: &str, key: &str| -> BTreeSet<String> {
            rows_of(path, API_TOKENS)[key]["permissions"]
                .as_array()
                .expect("permissions")
                .iter()
                .map(|name| name.as_str().expect("name").to_owned())
                .collect()
        };
        let (_dir, path) = temp_path();
        let account = AccountId::ownerless();
        let (admin, short, work) = {
            let db = Db::connect(&path).expect("connect");
            let mut made = 0;
            let mut make = |scope: AuthScope| {
                made += 1;
                let name = format!("t-{made}");
                let (record, _) = new_api_token_record(&account, &name, scope, None);
                db.create_api_token(&record).expect("token");
                record.id
            };
            (
                make(AuthScope::Admin),
                make(AuthScope::Admin),
                make(AuthScope::Work),
            )
        };
        let strip = |key: &str, names: &[&str]| {
            edit_raw(&path, API_TOKENS, key, |object| {
                let held = object["permissions"].as_array_mut().expect("permissions");
                held.retain(|name| !names.iter().any(|dropped| name == dropped));
            });
        };
        strip(&admin, &["webhooks.manage"]);
        strip(&short, &["webhooks.manage", "labels.manage"]);
        strip(&work, &["webhooks.manage"]);
        stamp(&path, 89);

        drop(Db::connect(&path).expect("open version 89"));
        assert!(held(&path, &admin).contains("webhooks.manage"));
        assert!(!held(&path, &short).contains("webhooks.manage"));
        assert!(!held(&path, &work).contains("webhooks.manage"));

        let first = rows_of(&path, API_TOKENS);
        stamp(&path, 89);
        drop(Db::connect(&path).expect("open version 89 again"));
        assert_eq!(first, rows_of(&path, API_TOKENS));
    }

    #[test]
    fn open_should_give_suspended_and_device_tokens_webhooks_manage() {
        let (_dir, path) = temp_path();
        let account = AccountId::ownerless();
        let mut held = AuthScope::Admin.permissions();
        held.remove(&Permission::WebhooksManage);
        let suspended = {
            let db = Db::connect(&path).expect("connect");
            let (mut record, _) =
                new_api_token_record(&account, "suspended", AuthScope::Admin, None);
            record.permissions = held.clone();
            db.create_api_token(&record).expect("token");
            let txn = db.db.begin_write().expect("write txn");
            move_row_to(&txn, API_TOKENS, &record.id, SUSPENDED_TOKENS, &record.id)
                .expect("suspend");
            txn.commit().expect("commit");
            record.id
        };
        put_device_request(&path, AuthScope::Admin, held, None);
        stamp(&path, 89);
        assert!(!holds_named(
            &path,
            SUSPENDED_TOKENS,
            &suspended,
            "webhooks.manage"
        ));

        drop(Db::connect(&path).expect("open version 89"));
        assert!(holds_named(
            &path,
            SUSPENDED_TOKENS,
            &suspended,
            "webhooks.manage"
        ));
        assert!(holds_named(&path, DEVICE_AUTHS, "hash", "webhooks.manage"));

        let first = (
            rows_of(&path, SUSPENDED_TOKENS),
            rows_of(&path, DEVICE_AUTHS),
        );
        stamp(&path, 89);
        drop(Db::connect(&path).expect("open version 89 again"));
        assert_eq!(first.0, rows_of(&path, SUSPENDED_TOKENS));
        assert_eq!(first.1, rows_of(&path, DEVICE_AUTHS));
    }

    /// A version-92 file holding a lead-role token, a token at the lead preset, a token short of one
    /// lead permission, and an admin token, all without `links.delete`, plus its path and keys.
    fn version_92_file_without_links_delete() -> (tempfile::TempDir, String, [String; 4]) {
        let (dir, path) = temp_path();
        let account = AccountId::ownerless();
        let (lead_role, ids) = {
            let db = Db::connect(&path).expect("connect");
            let role = db
                .create_agent_role(
                    account.as_str(),
                    "chief",
                    BTreeSet::from([Permission::TasksRead]),
                )
                .expect("role");
            let mut made = 0;
            let mut make = |scope: AuthScope| {
                made += 1;
                let name = format!("t-{made}");
                let (record, _) = new_api_token_record(&account, &name, scope, None);
                db.create_api_token(&record).expect("token");
                record.id
            };
            (
                role.id,
                [
                    make(AuthScope::Work),
                    make(AuthScope::Provision),
                    make(AuthScope::Provision),
                    make(AuthScope::Admin),
                ],
            )
        };
        edit_raw(&path, AGENT_ROLES, &lead_role, |object| {
            object.insert("standard".to_string(), serde_json::json!("lead"));
        });
        edit_raw(&path, API_TOKENS, &ids[0], |object| {
            object.insert("role_id".to_string(), serde_json::json!(lead_role));
        });
        for (id, names) in [
            (&ids[0], &["links.delete"][..]),
            (&ids[1], &["links.delete"]),
            (&ids[2], &["links.delete", "labels.manage"]),
            (&ids[3], &["links.delete"]),
        ] {
            edit_raw(&path, API_TOKENS, id, |object| {
                let held = object["permissions"].as_array_mut().expect("permissions");
                held.retain(|name| !names.iter().any(|dropped| name == dropped));
            });
        }
        stamp(&path, 92);
        (dir, path, ids)
    }

    #[must_use]
    fn links_delete_held(path: &str, key: &str) -> bool {
        holds_named(path, API_TOKENS, key, "links.delete")
    }

    #[test]
    fn open_should_give_lead_role_tokens_links_delete() {
        let (_dir, path, ids) = version_92_file_without_links_delete();
        assert!(!links_delete_held(&path, &ids[0]));

        drop(Db::connect(&path).expect("open version 92"));
        assert!(links_delete_held(&path, &ids[0]));
    }

    #[test]
    fn open_should_give_the_old_lead_preset_links_delete_and_leave_other_sets() {
        let (_dir, path, ids) = version_92_file_without_links_delete();

        drop(Db::connect(&path).expect("open version 92"));
        assert!(links_delete_held(&path, &ids[1]));
        assert!(!links_delete_held(&path, &ids[2]));
        assert!(!links_delete_held(&path, &ids[3]));
    }

    #[test]
    fn open_should_not_change_links_delete_tokens_on_a_second_open() {
        let (_dir, path, ids) = version_92_file_without_links_delete();
        drop(Db::connect(&path).expect("open version 92"));
        let first = rows_of(&path, API_TOKENS);

        for id in &ids[..2] {
            edit_raw(&path, API_TOKENS, id, |object| {
                let held = object["permissions"].as_array_mut().expect("permissions");
                held.retain(|name| name != "links.delete");
            });
        }
        let stripped = rows_of(&path, API_TOKENS);
        drop(Db::connect(&path).expect("open version 93"));
        assert_eq!(stripped, rows_of(&path, API_TOKENS));
        assert_ne!(first, stripped);
    }

    /// A version-98 file whose owner's lead role holds the lead preset without `links.delete`,
    /// after `edit` changes it, plus its path and the role's id.
    fn version_98_file_with_lead_role(
        edit: impl FnOnce(&mut BTreeSet<Permission>),
    ) -> (tempfile::TempDir, String, String) {
        let (dir, path) = temp_path();
        let role = {
            let db = Db::connect(&path).expect("connect");
            let account = db.create_user("owner").expect("account");
            let role = db
                .list_agent_roles(account.as_str())
                .expect("roles")
                .into_iter()
                .find(|role| role.name == "lead")
                .expect("lead");
            let mut held = lead_role_permissions();
            held.remove(&Permission::LinksDelete);
            held.remove(&Permission::CommentsDecideLocked);
            held.remove(&Permission::EpicsManage);
            edit(&mut held);
            db.update_agent_role(account.as_str(), &role.id, None, Some(held))
                .expect("update");
            role.id
        };
        stamp(&path, 98);
        (dir, path, role)
    }

    #[test]
    fn open_should_give_a_lead_role_row_links_delete() {
        // Check that the lead role row starts without links.delete
        let (_dir, path, role) = version_98_file_with_lead_role(|_| {});
        assert!(!holds_named(&path, AGENT_ROLES, &role, "links.delete"));

        // Open the version 98 file so the upgrade runs
        drop(Db::connect(&path).expect("open version 98"));
        assert!(holds_named(&path, AGENT_ROLES, &role, "links.delete"));
    }

    #[test]
    fn open_should_leave_an_edited_lead_role_row() {
        // Remove a permission the owner edited out of the lead role row
        let (_dir, path, role) = version_98_file_with_lead_role(|held| {
            held.remove(&Permission::TasksBin);
        });
        let before = rows_of(&path, AGENT_ROLES);

        // Open the version 98 file and compare the rows
        drop(Db::connect(&path).expect("open version 98"));
        assert_eq!(before, rows_of(&path, AGENT_ROLES));
        assert!(!holds_named(&path, AGENT_ROLES, &role, "links.delete"));
    }

    #[test]
    fn open_should_not_change_a_lead_role_row_twice() {
        // Open the version 98 file so the upgrade runs
        let (_dir, path, role) = version_98_file_with_lead_role(|_| {});
        drop(Db::connect(&path).expect("open version 98"));
        assert!(holds_named(&path, AGENT_ROLES, &role, "links.delete"));

        // Strip links.delete again to see whether a second open restores it
        edit_raw(&path, AGENT_ROLES, &role, |object| {
            let held = object["permissions"].as_array_mut().expect("permissions");
            held.retain(|name| name != "links.delete");
        });
        let stripped = rows_of(&path, AGENT_ROLES);

        // Open again and compare the rows
        drop(Db::connect(&path).expect("open again"));
        assert_eq!(stripped, rows_of(&path, AGENT_ROLES));
    }

    /// A version-128 file whose owner's lead role holds the lead standard role without
    /// `epics.manage`, after `edit` changes it, plus its path and the role's id.
    fn version_128_file_with_lead_role(
        edit: impl FnOnce(&mut BTreeSet<Permission>),
    ) -> (tempfile::TempDir, String, String) {
        let (dir, path) = temp_path();
        let role = {
            let db = Db::connect(&path).expect("connect");
            let account = db.create_user("owner").expect("account");
            let role = db
                .list_agent_roles(account.as_str())
                .expect("roles")
                .into_iter()
                .find(|role| role.name == "lead")
                .expect("lead");
            let mut held = lead_role_permissions();
            held.remove(&Permission::EpicsManage);
            edit(&mut held);
            db.update_agent_role(account.as_str(), &role.id, None, Some(held))
                .expect("update");
            role.id
        };
        stamp(&path, 128);
        (dir, path, role)
    }

    #[test]
    fn open_should_give_a_lead_role_row_epics_manage() {
        let (_dir, path, role) = version_128_file_with_lead_role(|_| {});
        assert!(!holds_named(&path, AGENT_ROLES, &role, "epics.manage"));

        drop(Db::connect(&path).expect("open version 128"));
        assert!(holds_named(&path, AGENT_ROLES, &role, "epics.manage"));
    }

    #[test]
    fn open_should_keep_an_edited_lead_role_without_epics_manage() {
        let (_dir, path, role) = version_128_file_with_lead_role(|held| {
            held.remove(&Permission::TasksBin);
        });
        let before = rows_of(&path, AGENT_ROLES);

        drop(Db::connect(&path).expect("open version 128"));
        assert_eq!(before, rows_of(&path, AGENT_ROLES));
        assert!(!holds_named(&path, AGENT_ROLES, &role, "epics.manage"));
    }

    #[test]
    fn open_should_give_a_version_98_lead_role_row_every_later_permission() {
        let (_dir, path, role) = version_98_file_with_lead_role(|_| {});
        for name in ["links.delete", "comments.decide_locked", "epics.manage"] {
            assert!(!holds_named(&path, AGENT_ROLES, &role, name), "{name}");
        }

        drop(Db::connect(&path).expect("open version 98"));
        for name in ["links.delete", "comments.decide_locked", "epics.manage"] {
            assert!(holds_named(&path, AGENT_ROLES, &role, name), "{name}");
        }
    }

    /// A version-105 file whose owner's lead role holds the lead standard role without
    /// `comments.decide_locked`, after `edit` changes it, with a token issued as that role, plus
    /// its path, the role's id and the token's id.
    fn version_105_file_with_lead_role(
        edit: impl FnOnce(&mut BTreeSet<Permission>),
    ) -> (tempfile::TempDir, String, String, String) {
        let (dir, path) = temp_path();
        let (role, token) = {
            let db = Db::connect(&path).expect("connect");
            let account = db.create_user("owner").expect("account");
            let role = db
                .list_agent_roles(account.as_str())
                .expect("roles")
                .into_iter()
                .find(|role| role.name == "lead")
                .expect("lead");
            let mut held = lead_role_permissions();
            held.remove(&Permission::CommentsDecideLocked);
            held.remove(&Permission::EpicsManage);
            edit(&mut held);
            db.update_agent_role(account.as_str(), &role.id, None, Some(held))
                .expect("update");
            let (record, _) = new_api_token_record(&account, "lead-token", AuthScope::Work, None);
            let token = record.id.clone();
            db.create_owner_token_as_role(&role.id, record)
                .expect("issue")
                .expect("role");
            (role.id, token)
        };
        stamp(&path, 105);
        (dir, path, role, token)
    }

    #[test]
    fn open_should_give_a_lead_role_row_and_its_tokens_decide_locked() {
        let (_dir, path, role, token) = version_105_file_with_lead_role(|_| {});
        assert!(!holds_named(
            &path,
            AGENT_ROLES,
            &role,
            Permission::CommentsDecideLocked.name()
        ));
        assert!(!holds_named(
            &path,
            API_TOKENS,
            &token,
            Permission::CommentsDecideLocked.name()
        ));

        drop(Db::connect(&path).expect("open version 105"));
        assert!(holds_named(
            &path,
            AGENT_ROLES,
            &role,
            Permission::CommentsDecideLocked.name()
        ));
        assert!(holds_named(
            &path,
            API_TOKENS,
            &token,
            Permission::CommentsDecideLocked.name()
        ));
    }

    #[test]
    fn open_should_leave_an_edited_lead_role_row_and_its_tokens_without_decide_locked() {
        let (_dir, path, role, token) = version_105_file_with_lead_role(|held| {
            held.remove(&Permission::TasksBin);
        });

        drop(Db::connect(&path).expect("open version 105"));
        assert!(!holds_named(
            &path,
            AGENT_ROLES,
            &role,
            Permission::CommentsDecideLocked.name()
        ));
        assert!(!holds_named(
            &path,
            API_TOKENS,
            &token,
            Permission::CommentsDecideLocked.name()
        ));
    }

    #[test]
    fn open_should_not_give_a_child_token_of_a_lead_role_decide_locked() {
        let (_dir, path, _, token) = version_105_file_with_lead_role(|_| {});
        edit_raw(&path, API_TOKENS, &token, |object| {
            object.insert("parent_id".to_string(), serde_json::json!("issuer"));
        });

        drop(Db::connect(&path).expect("open version 105"));
        assert!(!holds_named(
            &path,
            API_TOKENS,
            &token,
            Permission::CommentsDecideLocked.name()
        ));
    }

    #[test]
    fn open_should_give_suspended_and_device_tokens_of_a_lead_role_decide_locked_once() {
        // Suspend the token and add a device request issued as the lead role
        let (_dir, path, role, token) = version_105_file_with_lead_role(|_| {});
        let mut held = lead_role_permissions();
        held.remove(&Permission::CommentsDecideLocked);
        {
            let db = Db::connect(&path).expect("connect");
            let txn = db.db.begin_write().expect("write txn");
            move_row_to(&txn, API_TOKENS, &token, SUSPENDED_TOKENS, &token).expect("suspend");
            txn.commit().expect("commit");
        }
        put_device_request(&path, AuthScope::Work, held, Some(role.clone()));

        // Strip the permission from the stored rows and stamp the file back to version 105
        let strip = |object: &mut serde_json::Map<String, serde_json::Value>| {
            let held = object["permissions"].as_array_mut().expect("permissions");
            held.retain(|name| {
                name != Permission::CommentsDecideLocked.name()
                    && name != Permission::EpicsManage.name()
            });
        };
        edit_raw(&path, AGENT_ROLES, &role, strip);
        edit_raw(&path, SUSPENDED_TOKENS, &token, strip);
        stamp(&path, 105);
        assert!(!holds_named(
            &path,
            SUSPENDED_TOKENS,
            &token,
            Permission::CommentsDecideLocked.name()
        ));

        // The first open grants it to the suspended token and the device request
        drop(Db::connect(&path).expect("open version 105"));
        assert!(holds_named(
            &path,
            SUSPENDED_TOKENS,
            &token,
            Permission::CommentsDecideLocked.name()
        ));
        assert!(holds_named(
            &path,
            DEVICE_AUTHS,
            "hash",
            Permission::CommentsDecideLocked.name()
        ));

        // A second open at version 105 changes no row
        let first = (
            rows_of(&path, AGENT_ROLES),
            rows_of(&path, SUSPENDED_TOKENS),
            rows_of(&path, DEVICE_AUTHS),
        );
        stamp(&path, 105);
        drop(Db::connect(&path).expect("open version 105 again"));
        assert_eq!(first.0, rows_of(&path, AGENT_ROLES));
        assert_eq!(first.1, rows_of(&path, SUSPENDED_TOKENS));
        assert_eq!(first.2, rows_of(&path, DEVICE_AUTHS));
    }

    #[must_use]
    fn holds_named(
        path: &str,
        table: TableDefinition<'_, &str, &[u8]>,
        key: &str,
        name: &str,
    ) -> bool {
        rows_of(path, table)[key]["permissions"]
            .as_array()
            .expect("permissions")
            .iter()
            .any(|held| held == name)
    }

    fn put_device_request(
        path: &str,
        scope: AuthScope,
        permissions: BTreeSet<Permission>,
        role_id: Option<String>,
    ) {
        let device = DeviceAuthRow {
            device_code_hash: "hash".to_string(),
            user_code: "CODE0000".to_string(),
            client_name: "device".to_string(),
            scope,
            permissions,
            boards: BoardAccess::All,
            status: DeviceAuthStatus::Approved,
            created_at: 1,
            expires_at: i64::MAX,
            last_poll_at: None,
            token_expires_at: None,
            account_id: None,
            client_network: None,
            role_id,
            requested_role: None,
            requested_boards: Vec::new(),
            requested_hours: None,
            reason: None,
            preset: None,
            grants: Vec::new(),
        };
        let value = serde_json::to_value(&device).expect("json");
        put_raw(path, DEVICE_AUTHS, &device.device_code_hash, &value);
    }

    #[test]
    fn open_should_give_suspended_and_device_tokens_links_delete() {
        let (_dir, path) = temp_path();
        let account = AccountId::ownerless();
        let mut held = lead_role_permissions();
        held.remove(&Permission::LinksDelete);
        held.remove(&Permission::TasksRead);
        let (role, suspended) = {
            let db = Db::connect(&path).expect("connect");
            let role = db
                .create_agent_role(
                    account.as_str(),
                    "chief",
                    BTreeSet::from([Permission::TasksRead]),
                )
                .expect("role")
                .id;
            let (mut record, _) =
                new_api_token_record(&account, "suspended", AuthScope::Work, None);
            record.permissions = held.clone();
            record.stamp.role_id = Some(role.clone());
            db.create_api_token(&record).expect("token");
            let txn = db.db.begin_write().expect("write txn");
            move_row_to(&txn, API_TOKENS, &record.id, SUSPENDED_TOKENS, &record.id)
                .expect("suspend");
            txn.commit().expect("commit");
            (role, record.id)
        };
        edit_raw(&path, AGENT_ROLES, &role, |object| {
            object.insert("standard".to_string(), serde_json::json!("lead"));
        });
        put_device_request(&path, AuthScope::Work, held, Some(role));
        stamp(&path, 92);
        assert!(!holds_named(
            &path,
            SUSPENDED_TOKENS,
            &suspended,
            "links.delete"
        ));

        drop(Db::connect(&path).expect("open version 92"));
        assert!(holds_named(
            &path,
            SUSPENDED_TOKENS,
            &suspended,
            "links.delete"
        ));
        assert!(holds_named(&path, DEVICE_AUTHS, "hash", "links.delete"));

        let first = (
            rows_of(&path, SUSPENDED_TOKENS),
            rows_of(&path, DEVICE_AUTHS),
        );
        stamp(&path, 92);
        drop(Db::connect(&path).expect("open version 92 again"));
        assert_eq!(first.0, rows_of(&path, SUSPENDED_TOKENS));
        assert_eq!(first.1, rows_of(&path, DEVICE_AUTHS));
    }

    mod grant_standard_roles_seats_take {
        use super::*;

        #[must_use]
        fn named(names: BTreeSet<&str>) -> BTreeSet<Permission> {
            names
                .into_iter()
                .map(|name| Permission::named(name).expect("permission"))
                .collect()
        }

        fn upgraded_lead(held: BTreeSet<Permission>, version: u64) -> BTreeSet<Permission> {
            let (_dir, path) = temp_path();
            let id = {
                let db = Db::connect(&path).expect("connect");
                db.create_agent_role("a", "lead", held).expect("lead").id
            };
            stamp(&path, version);

            let db = Db::connect(&path).expect("open old file");
            let role: AgentRoleRow = read_one(&db.db, AGENT_ROLES, &id)
                .expect("read")
                .expect("row");
            role.permissions
        }

        #[test]
        fn should_give_a_version_77_lead_role_both_seats_permissions() {
            let held = named(lead_role_v77());
            let mut upgraded = held.clone();
            upgraded.extend([Permission::SeatsManage, Permission::SeatsTake]);
            upgraded.extend(SETTINGS_READ_SPLIT);
            assert_eq!(upgraded_lead(held, 77), upgraded);
        }

        #[test]
        fn fixed_version_77_lead_role_should_gain_both_seats_permissions() {
            let held = BTreeSet::from(
                [
                    "boards.read",
                    "tasks.read",
                    "comments.read",
                    "attachments.read",
                    "comments.write",
                    "tasks.create",
                    "tasks.edit",
                    "tasks.move",
                    "tasks.claim",
                    "tasks.bin",
                    "subtasks.edit",
                    "subtasks.check",
                    "subtasks.delete",
                    "links.write",
                    "labels.manage",
                    "attachments.write",
                    "time.write",
                    "columns.edit",
                    "settings.read",
                    "tokens.issue",
                    "roles.grant",
                ]
                .map(|name| Permission::named(name).expect("permission")),
            );
            assert_eq!(held.len(), 21);
            let upgraded = upgraded_lead(held, 77);
            assert!(upgraded.contains(&Permission::SeatsManage));
            assert!(upgraded.contains(&Permission::SeatsTake));
        }

        #[test]
        fn fixed_version_79_roles_should_gain_seats_take() {
            let base = [
                "boards.read",
                "tasks.read",
                "comments.read",
                "attachments.read",
                "comments.write",
                "tasks.claim",
                "tasks.move",
            ];
            let verifier_names = [&base[..], &["subtasks.check"]].concat();
            let (_dir, path) = temp_path();
            let (reviewer_id, verifier_id) = {
                let db = Db::connect(&path).expect("connect");
                let make = |name: &str, names: &[&str]| {
                    let held = names
                        .iter()
                        .map(|name| Permission::named(name).expect("permission"))
                        .collect();
                    db.create_agent_role("a", name, held).expect("role").id
                };
                (make("reviewer", &base), make("verifier", &verifier_names))
            };
            stamp(&path, 79);

            let db = Db::connect(&path).expect("open version 79");
            for (id, names) in [
                (&reviewer_id, &base[..]),
                (&verifier_id, &verifier_names[..]),
            ] {
                let role: AgentRoleRow = read_one(&db.db, AGENT_ROLES, id)
                    .expect("read")
                    .expect("row");
                let mut upgraded: BTreeSet<Permission> = names
                    .iter()
                    .map(|name| Permission::named(name).expect("permission"))
                    .collect();
                upgraded.insert(Permission::SeatsTake);
                assert_eq!(role.permissions, upgraded);
            }
        }

        fn without_take(role: &str) -> BTreeSet<Permission> {
            match role {
                "reviewer" => named(reviewer_role_v79()),
                "verifier" => named(verifier_role_v79()),
                "lead" => named(lead_role_v79()),
                _ => {
                    let mut held = STANDARD_ROLES
                        .iter()
                        .find(|standard| standard.name == role)
                        .expect("standard role")
                        .permissions();
                    held.remove(&Permission::SeatsTake);
                    held
                }
            }
        }

        fn drop_take(object: &mut JsonObject) {
            let held = object["permissions"].as_array_mut().expect("permissions");
            held.retain(|name| name != "seats.take");
        }

        struct UpgradeTokens {
            work: String,
            lead: String,
            custom: String,
        }

        struct UpgradeRoles {
            reviewer: String,
            verifier: String,
            lead: String,
            edited: String,
            planner: String,
        }

        fn seed_tokens(db: &Db, account: &AccountId) -> UpgradeTokens {
            let mut tokens = Vec::new();
            for scope in [AuthScope::Work, AuthScope::Provision, AuthScope::Work] {
                let name = format!("old-{}", tokens.len());
                let (record, _) = new_api_token_record(account, &name, scope, None);
                db.create_api_token(&record).expect("token");
                tokens.push(record.id);
            }
            UpgradeTokens {
                work: tokens[0].clone(),
                lead: tokens[1].clone(),
                custom: tokens[2].clone(),
            }
        }

        fn seed_roles(db: &Db, account: &AccountId, edited: &BTreeSet<Permission>) -> UpgradeRoles {
            let role = |name: &str, held: BTreeSet<Permission>| {
                db.create_agent_role(account.as_str(), name, held)
                    .expect("role")
                    .id
            };
            UpgradeRoles {
                reviewer: role("reviewer", without_take("reviewer")),
                verifier: role("verifier", without_take("verifier")),
                lead: role("lead", without_take("lead")),
                edited: role("tester", edited.clone()),
                planner: role("planner", without_take("planner")),
            }
        }

        #[test]
        fn should_grant_seats_take_to_preset_tokens_and_matching_stored_roles_once_at_upgrade() {
            let (_dir, path) = temp_path();
            let account = AccountId::ownerless();
            let edited = {
                let mut held = without_take("reviewer");
                held.insert(Permission::TimeRead);
                held
            };
            let (tokens, roles) = {
                let db = Db::connect(&path).expect("connect");
                (
                    seed_tokens(&db, &account),
                    seed_roles(&db, &account, &edited),
                )
            };
            for id in [&tokens.work, &tokens.lead, &tokens.custom] {
                edit_raw(&path, API_TOKENS, id, drop_take);
            }
            edit_raw(&path, API_TOKENS, &tokens.custom, |object| {
                let held = object["permissions"].as_array_mut().expect("permissions");
                held.retain(|name| name != "tasks.move");
            });
            stamp(&path, 79);

            let db = Db::connect(&path).expect("open version 79");
            let token = |id: &str| -> ApiTokenRecord {
                read_one(&db.db, API_TOKENS, id)
                    .expect("read")
                    .expect("row")
            };
            let role = |id: &str| -> AgentRoleRow {
                read_one(&db.db, AGENT_ROLES, id)
                    .expect("read")
                    .expect("row")
            };
            assert!(
                token(&tokens.work)
                    .permissions
                    .contains(&Permission::SeatsTake)
            );
            assert!(
                token(&tokens.lead)
                    .permissions
                    .contains(&Permission::SeatsTake)
            );
            assert!(
                !token(&tokens.custom)
                    .permissions
                    .contains(&Permission::SeatsTake)
            );
            for (id, name) in [
                (&roles.reviewer, "reviewer"),
                (&roles.verifier, "verifier"),
                (&roles.lead, "lead"),
            ] {
                let mut upgraded = without_take(name);
                upgraded.insert(Permission::SeatsTake);
                if name == "lead" {
                    upgraded.extend(SETTINGS_READ_SPLIT);
                }
                let mut held = role(id).permissions;
                held.remove(&Permission::LinksDelete);
                held.remove(&Permission::CommentsDecideLocked);
                held.remove(&Permission::EpicsManage);
                assert_eq!(held, upgraded, "{name}");
            }
            assert_eq!(role(&roles.edited).permissions, edited);
            assert_eq!(role(&roles.planner).permissions, without_take("planner"));

            drop(db);
            edit_raw(&path, AGENT_ROLES, &roles.reviewer, drop_take);
            edit_raw(&path, API_TOKENS, &tokens.work, drop_take);
            let db = Db::connect(&path).expect("reopen at version 80");
            let kept: AgentRoleRow = read_one(&db.db, AGENT_ROLES, &roles.reviewer)
                .expect("read")
                .expect("row");
            assert_eq!(kept.permissions, without_take("reviewer"));
            let kept: ApiTokenRecord = read_one(&db.db, API_TOKENS, &tokens.work)
                .expect("read")
                .expect("row");
            assert!(!kept.permissions.contains(&Permission::SeatsTake));
        }

        #[test]
        fn should_not_give_a_version_77_lead_role_holding_seats_take_seats_manage() {
            let (_dir, path) = temp_path();
            let held = {
                let mut held = named(lead_role_v77());
                held.insert(Permission::SeatsTake);
                held
            };
            let id = {
                let db = Db::connect(&path).expect("connect");
                db.create_agent_role("a", "lead", held.clone())
                    .expect("lead")
                    .id
            };
            stamp(&path, 77);

            let db = Db::connect(&path).expect("open version 77");
            let role: AgentRoleRow = read_one(&db.db, AGENT_ROLES, &id)
                .expect("read")
                .expect("row");
            let mut kept = held;
            kept.extend(SETTINGS_READ_SPLIT);
            assert_eq!(role.permissions, kept);
            assert!(!role.permissions.contains(&Permission::SeatsManage));
        }
    }

    fn upgraded_token_holding(held: &[&str]) -> ApiTokenRecord {
        let (_dir, path) = temp_path();
        let id = {
            let db = Db::connect(&path).expect("connect");
            let (record, _) =
                new_api_token_record(&AccountId::ownerless(), "old", AuthScope::Read, None);
            db.create_api_token(&record).expect("token");
            record.id
        };
        let rewrite = |object: &mut serde_json::Map<String, serde_json::Value>| {
            object["permissions"] = serde_json::json!(held);
        };
        edit_raw(&path, API_TOKENS, &id, rewrite);
        stamp(&path, 61);

        let db = Db::connect(&path).expect("open version 61");
        read_one(&db.db, API_TOKENS, &id)
            .expect("read")
            .expect("row")
    }

    #[test]
    fn stored_tasks_write_should_migrate_to_all_parts() {
        let token = upgraded_token_holding(&["tasks.read", "tasks.write", "comments.write"]);
        assert_eq!(
            token.permissions,
            BTreeSet::from([
                Permission::TasksRead,
                Permission::TasksCreate,
                Permission::TasksEdit,
                Permission::TasksMove,
                Permission::TasksClaim,
                Permission::CommentsWrite,
            ])
        );
    }

    #[test]
    fn stored_subtasks_write_should_migrate_to_both_parts() {
        let token = upgraded_token_holding(&["tasks.read", "subtasks.write"]);
        assert_eq!(
            token.permissions,
            BTreeSet::from([
                Permission::TasksRead,
                Permission::SubtasksEdit,
                Permission::SubtasksCheck,
            ])
        );
    }

    #[test]
    fn stored_write_permissions_should_migrate_in_suspended_tokens_and_device_requests() {
        let (_dir, path) = temp_path();
        let account = AccountId::ownerless();
        let suspended = {
            let db = Db::connect(&path).expect("connect");
            let (record, _) = new_api_token_record(&account, "old", AuthScope::Read, None);
            db.create_api_token(&record).expect("token");
            let txn = db.db.begin_write().expect("write txn");
            move_row_to(&txn, API_TOKENS, &record.id, SUSPENDED_TOKENS, &record.id)
                .expect("suspend");
            txn.commit().expect("commit");
            record.id
        };
        let request = DeviceAuthRow {
            device_code_hash: "hash".to_string(),
            user_code: "CODE0001".to_string(),
            client_name: "device".to_string(),
            scope: AuthScope::Read,
            permissions: BTreeSet::new(),
            boards: BoardAccess::All,
            status: DeviceAuthStatus::Pending,
            created_at: 1,
            expires_at: i64::MAX,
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
        put_raw(
            &path,
            DEVICE_AUTHS,
            "hash",
            &serde_json::to_value(&request).expect("json"),
        );
        let held = serde_json::json!(["tasks.read", "tasks.write", "subtasks.write"]);
        let rewrite = |object: &mut serde_json::Map<String, serde_json::Value>| {
            object["permissions"] = held.clone();
        };
        edit_raw(&path, SUSPENDED_TOKENS, &suspended, rewrite);
        edit_raw(&path, DEVICE_AUTHS, "hash", rewrite);
        stamp(&path, 61);

        let db = Db::connect(&path).expect("open version 61");
        let expected = BTreeSet::from([
            Permission::TasksRead,
            Permission::TasksCreate,
            Permission::TasksEdit,
            Permission::TasksMove,
            Permission::TasksClaim,
            Permission::SubtasksEdit,
            Permission::SubtasksCheck,
        ]);
        let token: ApiTokenRecord = read_one(&db.db, SUSPENDED_TOKENS, &suspended)
            .expect("read")
            .expect("row");
        assert_eq!(token.permissions, expected);
        let request: DeviceAuthRow = read_one(&db.db, DEVICE_AUTHS, "hash")
            .expect("read")
            .expect("row");
        assert_eq!(request.permissions, expected);
    }

    /// A version-26 file's tokens and device requests gain the permissions of their scope's
    /// preset and all boards, and keep every other field and their lookups.
    #[test]
    fn version_26_file_should_gain_the_preset_of_each_scope_and_all_boards() {
        let (_dir, path) = temp_path();
        let account = AccountId::ownerless();
        let mut live = Vec::new();
        let (suspended_id, suspended_raw) = {
            let db = Db::connect(&path).expect("connect");
            for scope in AuthScope::ALL {
                let (record, raw) = new_api_token_record(&account, scope.as_str(), scope, None);
                db.create_api_token(&record).expect("token");
                live.push((record.id, raw));
            }
            let (record, raw) =
                new_api_token_record(&account, "suspended", AuthScope::Provision, Some(i64::MAX));
            db.create_api_token(&record).expect("token");
            let txn = db.db.begin_write().expect("write txn");
            move_row_to(&txn, API_TOKENS, &record.id, SUSPENDED_TOKENS, &record.id)
                .expect("suspend");
            txn.commit().expect("commit");
            (record.id, raw)
        };
        for (n, scope) in AuthScope::ALL.into_iter().enumerate() {
            let approved = n % 2 == 1;
            let row = DeviceAuthRow {
                device_code_hash: format!("hash-{n}"),
                user_code: format!("CODE{n:04}"),
                client_name: format!("device-{n}"),
                scope,
                permissions: scope.permissions(),
                boards: BoardAccess::All,
                status: if approved {
                    DeviceAuthStatus::Approved
                } else {
                    DeviceAuthStatus::Pending
                },
                created_at: 1,
                expires_at: i64::MAX,
                last_poll_at: None,
                token_expires_at: approved.then_some(99),
                account_id: approved.then(|| account.as_str().to_string()),
                client_network: Some("net".to_string()),
                role_id: None,
                requested_role: None,
                requested_boards: Vec::new(),
                requested_hours: None,
                reason: None,
                preset: None,
                grants: Vec::new(),
            };
            let value = serde_json::to_value(&row).expect("json");
            put_raw(&path, DEVICE_AUTHS, &row.device_code_hash, &value);
        }
        let tables = [
            (API_TOKENS, "api_tokens"),
            (SUSPENDED_TOKENS, "suspended_tokens"),
            (DEVICE_AUTHS, "device_auths"),
        ];
        for (table, _) in &tables {
            for key in rows_of(&path, *table).keys() {
                strip_grants(&path, *table, key);
            }
        }
        stamp(&path, 26);
        let before: Vec<_> = tables
            .iter()
            .map(|(table, _)| rows_of(&path, *table))
            .collect();
        assert_eq!(before[0].len(), 4);
        assert_eq!(before[1].len(), 1);
        assert_eq!(before[2].len(), 4);

        let db = Db::connect(&path).expect("open version 26");
        let upgraded = |mut preset: BTreeSet<Permission>| {
            for permission in UNGRANTED {
                preset.remove(&permission);
            }
            preset
        };
        let lead = upgraded(Preset::Lead.permissions());
        let suspended: ApiTokenRecord = read_one(&db.db, SUSPENDED_TOKENS, &suspended_id)
            .expect("read")
            .expect("suspended token");
        assert!(suspended.scope == AuthScope::Provision);
        assert!(suspended.permissions == lead);
        assert!(suspended.boards == BoardAccess::All);
        assert!(db.is_suspended_token(&suspended_raw).expect("suspended"));
        for (id, raw) in &live {
            let found = db.find_api_token(raw).expect("find").expect("token");
            assert!(found.id == *id, "a token no longer finds its own row");
            assert!(found.permissions == upgraded(found.scope.preset().permissions()));
            assert!(found.boards == BoardAccess::All);
            assert!(found.scope != AuthScope::Provision || found.permissions == lead);
        }
        drop(db);
        assert_eq!(stamp_of(&path), Some(SCHEMA_VERSION));

        for ((table, name), rows) in tables.iter().zip(&before) {
            let after = rows_of(&path, *table);
            assert!(after.keys().eq(rows.keys()), "{name} keys changed");
            for (key, old) in rows {
                let scope = old["scope"].as_str().and_then(AuthScope::parse);
                let scope = scope.expect("scope");
                let mut new = after[key].clone();
                let object = new.as_object_mut().expect("object");
                let permissions = serde_json::json!(upgraded(scope.permissions()));
                assert!(
                    object.remove("permissions") == Some(permissions),
                    "{name} row holds the wrong permissions"
                );
                assert!(
                    object.remove("boards") == Some(serde_json::json!("all")),
                    "{name} row holds the wrong boards"
                );
                assert!(new == *old, "{name} row changed beyond the new fields");
            }
        }
    }

    /// A version-26 admin token gains its preset except `webhooks.manage`.
    #[test]
    fn version_26_file_should_not_grant_webhook_management_to_an_admin_token() {
        let (_dir, path) = temp_path();
        let account = AccountId::ownerless();
        let id = {
            let db = Db::connect(&path).expect("connect");
            let (record, _) = new_api_token_record(&account, "admin", AuthScope::Admin, None);
            db.create_api_token(&record).expect("token");
            record.id
        };
        strip_grants(&path, API_TOKENS, &id);
        stamp(&path, 26);

        let db = Db::connect(&path).expect("open version 26");
        let token: ApiTokenRecord = read_one(&db.db, API_TOKENS, &id)
            .expect("read")
            .expect("row");
        assert!(!token.permissions.contains(&Permission::WebhooksManage));
        assert!(token.permissions.contains(&Permission::LabelsManage));
    }

    /// A row with a scope outside the four fails the upgrade, which leaves the file stamped and
    /// its rows as they were.
    #[test]
    fn version_26_file_with_an_unknown_scope_should_fail_and_stay_untouched() {
        let (_dir, path) = temp_path();
        let account = AccountId::ownerless();
        let mut ids = Vec::new();
        {
            let db = Db::connect(&path).expect("connect");
            for name in ["good", "odd"] {
                let (record, _) = new_api_token_record(&account, name, AuthScope::Read, None);
                db.create_api_token(&record).expect("token");
                ids.push(record.id);
            }
        }
        for id in &ids {
            strip_grants(&path, API_TOKENS, id);
        }
        edit_raw(&path, API_TOKENS, &ids[1], |object| {
            object.insert("scope".to_string(), serde_json::json!("root"));
        });
        stamp(&path, 26);
        let before = rows_of(&path, API_TOKENS);

        assert!(Db::connect(&path).is_err());
        assert_eq!(stamp_of(&path), Some(26));
        assert!(
            rows_of(&path, API_TOKENS) == before,
            "the failed upgrade wrote rows"
        );
    }

    #[test]
    fn older_stamp_should_be_raised_to_current_version() {
        let (_dir, path) = temp_path();
        drop(Db::connect(&path).expect("connect"));
        stamp(&path, 0);
        drop(Db::connect(&path).expect("open older file"));
        assert_eq!(stamp_of(&path), Some(SCHEMA_VERSION));
    }

    /// A file written at version 1 opens, is stamped current, and keeps its
    /// rows, which read with the version-2 fields at their defaults.
    #[test]
    fn version_1_file_should_open_stamped_current_with_its_rows() {
        let (_dir, path) = temp_path();
        let (task_id, comment_id) = {
            let db = Db::connect(&path).expect("connect");
            let board = db
                .create_board(&AccountId::ownerless(), "Old")
                .expect("board");
            let column = db.create_column(&board, "Todo", None).expect("column");
            let task = db
                .create_task(&column, None, "Kept", 1, None)
                .expect("task");
            let comment = NewComment {
                author: "audit",
                body: "hi",
                actor_kind: ActorKind::User,
                token_name: None,
                token_id: None,
                account_id: None,
                kind: None,
                proposal: None,
            };
            let FencedWrite::Written(comment) = db
                .add_comment(
                    &task,
                    comment,
                    Actor {
                        name: "audit",
                        token_name: None,
                        kind: ActorKind::User,
                        parent_token: None,
                        stamp: None,
                    },
                    None,
                )
                .expect("comment")
            else {
                panic!("comment not written");
            };
            (task, comment.id)
        };

        // Strip the version-2 fields from the stored row, as version 1
        // wrote it, then stamp the file 1.
        {
            let db = Database::open(&path).expect("open");
            let txn = db.begin_write().expect("write");
            {
                let mut tasks = txn.open_table(TASKS).expect("tasks");
                let raw = tasks
                    .get(task_id.as_str())
                    .expect("get")
                    .expect("row")
                    .value()
                    .to_vec();
                let mut row: serde_json::Value = serde_json::from_slice(&raw).expect("json");
                let object = row.as_object_mut().expect("object");
                for field in [
                    "updated_at",
                    "metadata",
                    "links",
                    "claim",
                    "claim_fence",
                    "fields",
                ] {
                    object.remove(field);
                }
                for comment in object["comments"].as_array_mut().expect("comments") {
                    let comment = comment.as_object_mut().expect("comment");
                    for field in ["actor_kind", "token_name", "kind"] {
                        comment.remove(field);
                    }
                }
                let raw = serde_json::to_vec(&row).expect("bytes");
                tasks
                    .insert(task_id.as_str(), raw.as_slice())
                    .expect("insert");
            }
            txn.commit().expect("commit");
        }
        stamp(&path, 1);
        drop(Db::connect(&path).expect("open version-1 file"));
        assert_eq!(stamp_of(&path), Some(SCHEMA_VERSION));
        let db = Db::connect(&path).expect("reopen");
        let task = db.task(&task_id).expect("read").expect("task kept");
        assert_eq!(task.name, "Kept");
        assert_eq!(task.updated_at, None);
        assert_eq!(task.metadata, None);
        assert!(task.links.is_empty() && task.fields.is_empty());
        assert_eq!(task.comments[0].id, comment_id);
        assert_eq!(task.comments[0].actor_kind, ActorKind::User);
        assert!(
            db.list_fields("any")
                .expect("fields table exists")
                .is_empty()
        );
    }

    /// A file written at version 3 holds `ding_enabled` in its settings row. It opens, is stamped
    /// 4, and keeps every other setting.
    #[test]
    fn version_3_file_should_open_stamped_4_with_settings_intact() {
        let (_dir, path) = temp_path();
        let changed = Settings {
            pomodoro_minutes: 40,
            short_break_minutes: 7,
            long_break_minutes: 20,
            long_break_every: 3,
            notifications_enabled: false,
            interrupt_reasons: vec!["Dog".to_string(), "Meeting".to_string()],
            ticking_mode: "always".to_string(),
            alarm_sound: "chime".to_string(),
            alarm_volume: 33,
            points_volume: 44,
            sounds_enabled: false,
            pip_enabled: false,
            favorite_boards: vec!["board-1".to_string()],
            ..Settings::default()
        };
        drop(Db::connect(&path).expect("connect"));
        {
            let db = Database::open(&path).expect("open");
            let txn = db.begin_write().expect("write");
            {
                let mut settings = txn.open_table(SETTINGS).expect("settings");
                let mut row = serde_json::to_value(&changed).expect("json");
                assert!(
                    row.get("ding_enabled").is_none(),
                    "a version-4 row carries no ding_enabled"
                );
                row["ding_enabled"] = serde_json::Value::Bool(true);
                let raw = serde_json::to_vec(&row).expect("bytes");
                settings.insert("app", raw.as_slice()).expect("insert");
            }
            txn.commit().expect("commit");
        }
        stamp(&path, 3);
        drop(Db::connect(&path).expect("open version-3 file"));
        assert_eq!(stamp_of(&path), Some(SCHEMA_VERSION));
        let db = Db::connect(&path).expect("reopen");
        let loaded = db.settings(&AccountId::ownerless()).expect("settings");
        assert_eq!(
            serde_json::to_value(&loaded).expect("loaded json"),
            serde_json::to_value(&changed).expect("changed json")
        );
    }

    /// A file written at version 6 opens, is stamped current, and keeps every field definition
    /// byte for byte, reading it with no columns.
    #[test]
    fn version_6_file_should_open_with_its_fields_untouched_and_without_columns() {
        let (_dir, path) = temp_path();
        let (field_id, task_id) = {
            let db = Db::connect(&path).expect("connect");
            let board = db
                .create_board(&AccountId::ownerless(), "Old")
                .expect("board");
            let column = db.create_column(&board, "Todo", None).expect("column");
            let task = db.create_task(&column, None, "T", 1, None).expect("task");
            let kinds = [
                (FieldKind::Select, vec!["a".to_string(), "b".to_string()]),
                (FieldKind::Multiline, Vec::new()),
            ];
            let mut first = String::new();
            for (n, (kind, options)) in kinds.into_iter().enumerate() {
                let created = db
                    .create_field(FieldDefRow {
                        id: String::new(),
                        board_id: board.clone(),
                        key: format!("f{n}"),
                        label: format!("F{n}"),
                        kind,
                        options,
                        columns: Vec::new(),
                        default: None,
                        required: n == 0,
                        owner: FieldOwner::User,
                        position: 0,
                        created_at: String::new(),
                    })
                    .expect("field");
                if let FieldCreateOutcome::Created(field) = created
                    && n == 0
                {
                    first = field.id;
                }
            }
            mutate(&db.db, TASKS, &task, |row: &mut TaskRow| {
                row.fields.insert("f0".to_string(), serde_json::json!("a"));
            })
            .expect("value");
            (first, task)
        };

        // A version-6 row has no `columns` key
        let raw_rows = |path: &str| {
            let db = Database::open(path).expect("open");
            let txn = db.begin_read().expect("read");
            let defs = txn.open_table(FIELD_DEFS).expect("field defs");
            defs.iter()
                .expect("iter")
                .map(|item| {
                    let (key, value) = item.expect("row");
                    (key.value().to_string(), value.value().to_vec())
                })
                .collect::<Vec<_>>()
        };
        {
            let db = Database::open(&path).expect("open");
            let txn = db.begin_write().expect("write");
            {
                let mut defs = txn.open_table(FIELD_DEFS).expect("field defs");
                let rows = raw_rows_in(&defs);
                for (key, raw) in rows {
                    let mut row: serde_json::Value = serde_json::from_slice(&raw).expect("json");
                    row.as_object_mut().expect("object").remove("columns");
                    let raw = serde_json::to_vec(&row).expect("bytes");
                    defs.insert(key.as_str(), raw.as_slice()).expect("insert");
                }
            }
            txn.commit().expect("commit");
        }
        let before = raw_rows(&path);
        assert!(
            before
                .iter()
                .all(|(_, raw)| !String::from_utf8_lossy(raw).contains("columns"))
        );
        stamp(&path, 6);
        drop(Db::connect(&path).expect("open version-6 file"));
        assert_eq!(stamp_of(&path), Some(SCHEMA_VERSION));
        assert_eq!(raw_rows(&path), before, "the upgrade rewrites no field row");

        let db = Db::connect(&path).expect("reopen");
        let field = db.field(&field_id).expect("read").expect("field kept");
        assert_eq!(
            (field.kind, field.options, field.required),
            (
                FieldKind::Select,
                vec!["a".to_string(), "b".to_string()],
                true
            )
        );
        assert!(field.columns.is_empty());
        let task = db.task(&task_id).expect("read").expect("task kept");
        assert_eq!(task.fields["f0"], serde_json::json!("a"));
    }

    fn raw_rows_in(defs: &redb::Table<'_, &str, &[u8]>) -> Vec<(String, Vec<u8>)> {
        defs.iter()
            .expect("iter")
            .map(|item| {
                let (key, value) = item.expect("row");
                (key.value().to_string(), value.value().to_vec())
            })
            .collect()
    }

    /// A file written at version 2 opens, is stamped current, and keeps every stored value. Its
    /// subtasks read with no due date until one is set.
    #[test]
    fn version_2_file_should_open_stamped_current_with_every_value_intact() {
        let (_dir, path) = temp_path();
        let (task_id, sub_id) = {
            let db = Db::connect(&path).expect("connect");
            let board = db
                .create_board(&AccountId::ownerless(), "Old")
                .expect("board");
            let column = db.create_column(&board, "Todo", None).expect("column");
            let task = db
                .create_task(&column, None, "Kept", 1, None)
                .expect("task");
            let sub = db
                .add_subtask(&task, "Step")
                .expect("subtask")
                .expect("task exists");
            mutate(&db.db, TASKS, &task, |row: &mut TaskRow| {
                row.subtasks[0].done = true;
                row.due_at = Some("2026-10-20T17:00:00+00:00".to_string());
            })
            .expect("write");
            (task, sub.id)
        };

        // A version-2 row has no `due_at` key on its subtasks
        {
            let db = Database::open(&path).expect("open");
            let txn = db.begin_read().expect("read");
            let tasks = txn.open_table(TASKS).expect("tasks");
            let guard = tasks.get(task_id.as_str()).expect("get").expect("row");
            let row: serde_json::Value = serde_json::from_slice(guard.value()).expect("json");
            assert!(
                row["subtasks"][0].get("due_at").is_none(),
                "an unset subtask due date is not stored"
            );
        }
        stamp(&path, 2);
        drop(Db::connect(&path).expect("open version-2 file"));
        assert_eq!(stamp_of(&path), Some(SCHEMA_VERSION));
        let db = Db::connect(&path).expect("reopen");
        let task = db.task(&task_id).expect("read").expect("task kept");
        assert_eq!(task.name, "Kept");
        assert_eq!(task.due_at.as_deref(), Some("2026-10-20T17:00:00+00:00"));
        assert_eq!(task.subtasks.len(), 1);
        let sub = &task.subtasks[0];
        assert_eq!(
            (sub.id.as_str(), sub.name.as_str()),
            (sub_id.as_str(), "Step")
        );
        assert!(sub.done);
        assert_eq!(sub.due_at, None);
        mutate(&db.db, TASKS, &task_id, |row: &mut TaskRow| {
            row.subtasks[0].due_at = Some("2026-10-21T09:00:00+00:00".to_string());
        })
        .expect("set subtask due");
        let task = db.task(&task_id).expect("read").expect("task");
        assert_eq!(
            task.subtasks[0].due_at.as_deref(),
            Some("2026-10-21T09:00:00+00:00")
        );
    }

    #[test]
    fn version_eighteen_file_should_stamp_the_column_entry_of_every_task() {
        let (_dir, path) = temp_path();
        let (moved, untouched, stamped) = {
            let db = Db::connect(&path).expect("connect");
            let board = db
                .create_board(&AccountId::ownerless(), "Old")
                .expect("board");
            let column = db.create_column(&board, "Todo", None).expect("column");
            let make = |name: &str| db.create_task(&column, None, name, 1, None).expect("task");
            let (moved, untouched, stamped) = (make("Moved"), make("Untouched"), make("Stamped"));
            for id in [&moved, &untouched] {
                mutate(&db.db, TASKS, id, |row: &mut TaskRow| {
                    row.column_entered_at = None;
                })
                .expect("clear stamp");
            }
            mutate(&db.db, TASKS, &moved, |row: &mut TaskRow| {
                for (kind, at) in [
                    (HistoryKind::Moved, "2026-01-02T03:04:05+00:00"),
                    (HistoryKind::Comment, "2026-02-01T00:00:00+00:00"),
                    (HistoryKind::Moved, "2026-01-09T10:00:00+00:00"),
                    (HistoryKind::Comment, "2026-02-02T00:00:00+00:00"),
                ] {
                    row.history.push(TaskEvent {
                        id: at.to_string(),
                        kind,
                        detail: String::new(),
                        actor: "a".to_string(),
                        created_at: at.to_string(),
                        column_id: None,
                        token_name: None,
                        from: None,
                        to: None,
                        parent_token: None,
                        stamp: RoleStamp::default(),
                        paid_by: None,
                        previous_description: None,
                    });
                }
            })
            .expect("add history");
            mutate(&db.db, TASKS, &stamped, |row: &mut TaskRow| {
                row.column_entered_at = Some("2026-03-03T00:00:00+00:00".to_string());
            })
            .expect("set stamp");
            (moved, untouched, stamped)
        };
        stamp(&path, 18);

        drop(Db::connect(&path).expect("open version-18 file"));

        assert_eq!(stamp_of(&path), Some(SCHEMA_VERSION));
        let db = Db::connect(&path).expect("reopen");
        let read = |id: &str| db.task(id).expect("read").expect("task kept");
        assert_eq!(
            read(&moved).column_entered_at.as_deref(),
            Some("2026-01-09T10:00:00+00:00"),
            "the latest move"
        );
        let untouched = read(&untouched);
        assert_eq!(
            untouched.column_entered_at.as_deref(),
            Some(untouched.created_at.as_str()),
            "no move, so the creation"
        );
        assert_eq!(
            read(&stamped).column_entered_at.as_deref(),
            Some("2026-03-03T00:00:00+00:00"),
            "a stamp already there stays"
        );
    }

    #[test]
    fn version_twenty_two_file_should_keep_the_column_stamp_under_its_new_name() {
        const STAMP: &str = "2026-04-05T06:07:08+00:00";
        let (_dir, path) = temp_path();
        let (kept, bare) = {
            let db = Db::connect(&path).expect("connect");
            let board = db
                .create_board(&AccountId::ownerless(), "Old")
                .expect("board");
            let column = db.create_column(&board, "Todo", None).expect("column");
            let make = |name: &str| db.create_task(&column, None, name, 1, None).expect("task");
            (make("Kept"), make("Bare"))
        };
        {
            let raw = Database::create(&path).expect("raw open");
            let txn = raw.begin_write().expect("write txn");
            {
                let mut tbl = txn.open_table(TASKS).expect("tasks");
                for (id, stamp) in [(&kept, Some(STAMP)), (&bare, None)] {
                    let bytes = tbl
                        .get(id.as_str())
                        .expect("get")
                        .expect("row")
                        .value()
                        .to_vec();
                    let mut row: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
                    let object = row.as_object_mut().expect("object");
                    object.remove("column_entered_at");
                    if let Some(stamp) = stamp {
                        object.insert(
                            "column_added_at".to_string(),
                            serde_json::Value::from(stamp),
                        );
                    }
                    let bytes = serde_json::to_vec(&row).expect("bytes");
                    tbl.insert(id.as_str(), bytes.as_slice()).expect("insert");
                }
            }
            txn.commit().expect("commit");
        }
        stamp(&path, 22);

        drop(Db::connect(&path).expect("open version-22 file"));

        assert_eq!(stamp_of(&path), Some(SCHEMA_VERSION));
        let db = Db::connect(&path).expect("reopen");
        let read = |id: &str| db.task(id).expect("read").expect("task kept");
        assert_eq!(read(&kept).column_entered_at.as_deref(), Some(STAMP));
        assert_eq!(read(&bare).column_entered_at, None);
    }

    fn strip_task_fields(path: &str, fields: &[&str]) {
        let raw = Database::create(path).expect("raw open");
        let txn = raw.begin_write().expect("write txn");
        {
            let mut tbl = txn.open_table(TASKS).expect("tasks");
            let rows: Vec<(String, Vec<u8>)> = tbl
                .iter()
                .expect("iter")
                .map(|item| {
                    let (key, value) = item.expect("row");
                    (key.value().to_string(), value.value().to_vec())
                })
                .collect();
            for (id, bytes) in rows {
                let mut row: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
                let object = row.as_object_mut().expect("object");
                for field in fields {
                    assert!(object.remove(*field).is_some(), "{field} was stored");
                }
                let bytes = serde_json::to_vec(&row).expect("bytes");
                tbl.insert(id.as_str(), bytes.as_slice()).expect("insert");
            }
        }
        txn.commit().expect("commit");
    }

    fn kind_of(db: &Db, id: &str) -> TaskKind {
        db.task(id).expect("read").expect("task kept").kind
    }

    #[test]
    fn version_fifty_seven_file_should_make_epics_of_exactly_the_parents_once() {
        let (_dir, path) = temp_path();
        let (parent, grandparent, child, sibling, blocker, blocked, lone) = {
            let db = Db::connect(&path).expect("connect");
            let board = db
                .create_board(&AccountId::ownerless(), "Old")
                .expect("board");
            let column = db.create_column(&board, "Todo", None).expect("column");
            let make = |name: &str| db.create_task(&column, None, name, 1, None).expect("task");
            let tasks = (
                make("Parent"),
                make("Grandparent"),
                make("Child"),
                make("Sibling"),
                make("Blocker"),
                make("Blocked"),
                make("Lone"),
            );
            let link = |holder: &str, kind: LinkKind, target: &str| {
                let outcome = db
                    .add_task_link(holder, kind, target, None, Actor::SYSTEM)
                    .expect("link");
                assert!(matches!(outcome, LinkAddOutcome::Added(_)));
            };
            for id in [&tasks.0, &tasks.1] {
                db.apply_task_change(id, Actor::SYSTEM, |row| {
                    row.kind = TaskKind::Epic;
                    ((), true)
                })
                .expect("epic");
            }
            link(&tasks.2, LinkKind::Parent, &tasks.0);
            link(&tasks.3, LinkKind::Parent, &tasks.0);
            link(&tasks.0, LinkKind::Parent, &tasks.1);
            link(&tasks.5, LinkKind::BlockedBy, &tasks.4);
            tasks
        };
        strip_task_fields(&path, &["kind", "closed"]);
        stamp(&path, 57);

        drop(Db::connect(&path).expect("open version-57 file"));

        assert_eq!(stamp_of(&path), Some(SCHEMA_VERSION));
        let db = Db::connect(&path).expect("reopen");
        let mut kept = db.stored_bytes_by_account().expect("usage");
        kept.retain(|_, bytes| *bytes > 0);
        let recount = db.db.begin_write().expect("write");
        txn_recount_usage(&recount).expect("recount");
        let counted: HashMap<String, u64> = recount
            .open_table(ACCOUNT_USAGE)
            .expect("table")
            .iter()
            .expect("iter")
            .map(|item| {
                let (account, bytes) = item.expect("row");
                (account.value().to_string(), bytes.value())
            })
            .collect();
        recount.abort().expect("abort");
        assert_eq!(kept, counted, "usage was recounted");
        for id in [&parent, &grandparent] {
            assert_eq!(kind_of(&db, id), TaskKind::Epic);
        }
        for id in [&child, &sibling, &blocker, &blocked, &lone] {
            assert_eq!(kind_of(&db, id), TaskKind::Task);
        }
        for id in [
            &parent,
            &grandparent,
            &child,
            &sibling,
            &blocker,
            &blocked,
            &lone,
        ] {
            assert!(!db.task(id).expect("read").expect("task kept").closed);
        }

        db.apply_task_change(&parent, Actor::SYSTEM, |row| {
            row.kind = TaskKind::Task;
            ((), true)
        })
        .expect("demote");
        drop(db);
        drop(Db::connect(&path).expect("open version-58 file"));
        let db = Db::connect(&path).expect("reopen");
        assert_eq!(kind_of(&db, &parent), TaskKind::Task, "no second upgrade");
        assert_eq!(kind_of(&db, &grandparent), TaskKind::Epic);
    }

    #[test]
    fn version_eight_file_should_upgrade_to_default_backup_settings() {
        let (_dir, path) = temp_path();
        let board = {
            let db = Db::connect(&path).expect("connect");
            db.create_board(&AccountId::ownerless(), "Kept")
                .expect("board")
        };
        stamp(&path, 8);
        assert_eq!(stamp_of(&path), Some(8));

        drop(Db::connect(&path).expect("open version-8 file"));

        assert_eq!(stamp_of(&path), Some(SCHEMA_VERSION));
        let db = Db::connect(&path).expect("reopen");
        assert_eq!(
            db.backup_settings().expect("settings"),
            BackupSettings::default()
        );
        assert_eq!(db.backup_status().expect("status"), None);
        assert_eq!(
            db.board(&board).expect("read").expect("board kept").name,
            "Kept"
        );
    }

    #[test]
    fn newer_db_should_be_refused_and_left_byte_identical() {
        let (_dir, path) = temp_path();
        drop(Db::connect(&path).expect("connect"));
        let newer = SCHEMA_VERSION + 1;
        stamp(&path, newer);
        let before = file_hash(&path);

        let err = match Db::connect(&path) {
            Ok(_) => panic!("a newer file must be refused"),
            Err(err) => err,
        };
        let refusal = err.downcast_ref::<SchemaTooNew>().expect("typed refusal");
        assert_eq!((refusal.found, refusal.supported), (newer, SCHEMA_VERSION));
        let text = err.to_string();
        for needle in [
            path.as_str(),
            &format!("schema version {newer}"),
            &format!("supports up to schema version {SCHEMA_VERSION}"),
            "Restore a backup",
            "upgrade pomb",
        ] {
            assert!(text.contains(needle), "{needle:?} missing from {text:?}");
        }
        assert_eq!(file_hash(&path), before, "refusal must not touch the file");
    }

    /// Copies `path` while a writer holds it open: the file a killed server
    /// leaves behind, which needs redb's crash repair.
    fn crash_left_copy(path: &str, copy: &str, version: u64) {
        let db = Database::create(path).expect("raw open");
        let txn = db.begin_write().expect("write txn");
        txn.open_table(META)
            .expect("meta table")
            .insert(SCHEMA_VERSION_KEY, version)
            .expect("stamp");
        txn.commit().expect("commit");
        std::fs::copy(path, copy).expect("copy open file");
        drop(db);
        assert!(matches!(
            redb::ReadOnlyDatabase::open(copy),
            Err(redb::DatabaseError::RepairAborted)
        ));
    }

    /// Every JSON row, keyed by table name and id.
    fn app_rows(path: &str) -> Vec<(String, String, Vec<u8>)> {
        let db = redb::ReadOnlyDatabase::open(path).expect("read-only open");
        let txn = db.begin_read().expect("read txn");
        let mut rows = Vec::new();
        for table in [
            USERS,
            SESSIONS,
            API_TOKENS,
            BOARDS,
            COLUMNS,
            SWIMLANES,
            TASKS,
            TIME_ENTRIES,
            SETTINGS,
            ACTIVE_TIMER,
            TASK_COLORS,
            TEMPLATES,
            TEMPLATE_SNAPSHOTS,
        ] {
            let tbl = txn.open_table(table).expect("table");
            for item in tbl.iter().expect("iter") {
                let (key, value) = item.expect("row");
                rows.push((
                    table.name().to_string(),
                    key.value().to_string(),
                    value.value().to_vec(),
                ));
            }
        }
        rows
    }

    #[test]
    fn crash_left_newer_db_should_be_refused_without_application_writes() {
        let (dir, path) = temp_path();
        let db = Db::connect(&path).expect("connect");
        db.create_board(&AccountId::ownerless(), "Kept")
            .expect("create board");
        drop(db);
        let killed = dir.path().join("killed.redb");
        let killed = killed.to_str().expect("utf8 path").to_string();
        let newer = SCHEMA_VERSION + 1;
        crash_left_copy(&path, &killed, newer);

        let err = match Db::connect(&killed) {
            Ok(_) => panic!("a newer file must be refused"),
            Err(err) => err,
        };
        let refusal = err.downcast_ref::<SchemaTooNew>().expect("typed refusal");
        assert!(refusal.repaired);
        let text = err.to_string();
        for needle in [
            killed.as_str(),
            &format!("schema version {newer}"),
            "not closed cleanly",
        ] {
            assert!(text.contains(needle), "{needle:?} missing from {text:?}");
        }
        assert_eq!(stamp_of(&killed), Some(newer));
        assert_eq!(app_rows(&killed), app_rows(&path), "rows must be untouched");
    }

    #[test]
    fn crash_left_current_db_should_be_repaired_and_open() {
        let (dir, path) = temp_path();
        drop(Db::connect(&path).expect("connect"));
        let killed = dir.path().join("killed.redb");
        let killed = killed.to_str().expect("utf8 path").to_string();
        crash_left_copy(&path, &killed, SCHEMA_VERSION);

        let db = Db::connect(&killed).expect("open crash-left file");
        assert_eq!(db.list_boards().expect("boards").len(), 1);
    }

    #[test]
    fn failed_crash_repair_should_be_reported_as_such() {
        let (dir, path) = temp_path();
        drop(Db::connect(&path).expect("connect"));
        let killed = dir.path().join("killed.redb");
        let killed = killed.to_str().expect("utf8 path").to_string();
        crash_left_copy(&path, &killed, SCHEMA_VERSION);
        let mut perms = std::fs::metadata(&killed).expect("metadata").permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&killed, perms).expect("make read-only");

        // Root (or CAP_DAC_OVERRIDE) writes through the read-only bit, so the repair cannot be made
        // to fail this way.
        if std::fs::OpenOptions::new()
            .write(true)
            .open(&killed)
            .is_ok()
        {
            eprintln!("skipped: this process can write to read-only files");
            return;
        }

        let err = match Db::connect(&killed) {
            Ok(_) => panic!("a read-only file cannot be repaired"),
            Err(err) => err,
        };
        let text = err.to_string();
        for needle in [
            killed.as_str(),
            "not closed cleanly",
            "crash repair, which failed",
        ] {
            assert!(text.contains(needle), "{needle:?} missing from {text:?}");
        }
    }

    #[test]
    fn open_errors_should_name_the_database_path() {
        let (dir, _) = temp_path();
        let path = dir.path().to_str().expect("utf8 path").to_string();
        let err = match Db::connect(&path) {
            Ok(_) => panic!("a directory is not a database"),
            Err(err) => err,
        };
        assert!(err.to_string().contains(&path), "{err}");
    }

    #[test]
    fn equal_version_check_should_write_nothing() {
        let (dir, path) = temp_path();
        drop(Db::connect(&path).expect("connect"));
        let control = dir.path().join("control.redb");
        let control = control.to_str().expect("utf8 path").to_string();
        std::fs::copy(&path, &control).expect("copy db");

        // A writable open/close cycle rewrites redb's header on its own, so
        // compare against a control file that goes through the same cycle.
        drop(Database::create(&control).expect("raw open control"));
        let store = Store::new(Database::create(&path).expect("raw open"));
        ensure_schema_version(&store, &path, false).expect("equal version");
        drop(store);
        assert_eq!(
            file_hash(&path),
            file_hash(&control),
            "equal stamp must not be rewritten"
        );
    }

    #[test]
    fn upgrade_check_should_repair_and_upgrade_an_unclean_older_copy() {
        // Leave a copy that redb must repair and that carries an older stamp
        let (dir, path) = temp_path();
        drop(Db::connect(&path).expect("connect"));
        let killed = dir.path().join("killed.redb");
        let killed = killed.to_str().expect("utf8 path").to_string();
        crash_left_copy(&path, &killed, 8);

        // Run the check on the copy
        let line = Db::upgrade_check(&killed).expect("upgrade check");

        // The line names both versions and the copy holds the new stamp
        assert_eq!(
            line,
            format!("pomb: {killed} upgrades from schema version 8 to {SCHEMA_VERSION}")
        );
        assert_eq!(stamp_of(&killed), Some(SCHEMA_VERSION));
    }

    #[test]
    fn upgrade_check_should_report_a_current_file_as_current() {
        // Close a file at the current version
        let (_dir, path) = temp_path();
        drop(Db::connect(&path).expect("connect"));

        // Run the check on it
        let line = Db::upgrade_check(&path).expect("upgrade check");

        // The line says nothing changed
        assert_eq!(
            line,
            format!("pomb: {path} is at schema version {SCHEMA_VERSION}")
        );
    }

    #[test]
    fn upgrade_check_should_stamp_a_file_with_no_stamp() {
        // Create a database file with no meta table
        let (_dir, path) = temp_path();
        drop(Database::create(&path).expect("raw create"));

        // Run the check on it
        let line = Db::upgrade_check(&path).expect("upgrade check");

        // The line says there was no version and the file now has one
        assert_eq!(
            line,
            format!("pomb: {path} upgrades from schema version none to {SCHEMA_VERSION}")
        );
        assert_eq!(stamp_of(&path), Some(SCHEMA_VERSION));
    }

    #[test]
    fn upgrade_check_should_name_both_versions_for_a_newer_stamp() {
        // Stamp a closed file with a version past this build
        let (_dir, path) = temp_path();
        drop(Db::connect(&path).expect("connect"));
        let newer = SCHEMA_VERSION + 1;
        stamp(&path, newer);
        let before = file_hash(&path);

        // Run the check on it
        let err = Db::upgrade_check(&path).expect_err("a newer file must fail");

        // The one-line error names both versions and the file is untouched
        let refusal = err.downcast_ref::<SchemaTooNew>().expect("typed refusal");
        assert_eq!((refusal.found, refusal.supported), (newer, SCHEMA_VERSION));
        let text = err.to_string();
        assert!(!text.contains('\n'), "one line expected: {text:?}");
        for needle in [
            &format!("database {path} has schema version {newer}"),
            &format!("supports up to schema version {SCHEMA_VERSION}"),
        ] {
            assert!(text.contains(needle), "{needle:?} missing from {text:?}");
        }
        assert_eq!(file_hash(&path), before, "a newer file must be left alone");
    }

    #[test]
    fn in_chain_should_find_a_type_under_two_contexts_and_not_when_absent() {
        // Wrap a typed refusal in two contexts
        let newer = SCHEMA_VERSION + 1;
        let wrapped = refuse_newer("a.redb", Some(newer), false)
            .context("Failed to check the schema stamp")
            .context("Failed to open the database")
            .expect_err("a newer stamp must be refused");

        // The type is found under both and the top error is no longer it
        let chain: &(dyn Error + 'static) = &*wrapped;
        assert!(!chain.is::<SchemaTooNew>());
        let found = in_chain::<SchemaTooNew>(chain).expect("found under two contexts");
        assert_eq!(found.found, newer);
        assert!(in_chain::<QuotaExceeded>(chain).is_none());
    }

    #[test]
    fn name_database_should_show_a_schema_too_new_text_alone_when_a_context_wraps_it() {
        // Wrap a newer-stamp refusal in a context
        let newer = SCHEMA_VERSION + 1;
        let bare = refuse_newer("a.redb", Some(newer), false).expect_err("refused");
        let bare_text = bare.to_string();
        let wrapped = refuse_newer("a.redb", Some(newer), false)
            .context("Failed to check the schema stamp")
            .expect_err("refused");

        // The named error is the refusal itself with its own text and no database prefix
        let named = name_database("a.redb", wrapped);
        assert!(named.is::<SchemaTooNew>());
        assert_eq!(named.to_string(), bare_text);
        assert!(!bare_text.starts_with("database a.redb:"));
    }

    #[test]
    fn upgrade_check_should_refuse_a_file_held_open() {
        // Hold the file open as a running pomb does
        let (_dir, path) = temp_path();
        let held = Db::connect(&path).expect("connect");
        let before = file_hash(&path);

        // Run the check on it
        let err = Db::upgrade_check(&path).expect_err("a held file must be refused");

        // The error says it is held open and the file is untouched
        assert_eq!(
            err.to_string(),
            format!("database {path}: is held open by a running pomb")
        );
        assert_eq!(file_hash(&path), before, "a held file must be left alone");
        drop(held);
    }

    #[test]
    fn upgrade_check_should_refuse_a_missing_file_without_creating_it() {
        // Name a path with no file behind it
        let (_dir, path) = temp_path();

        // Run the check on it
        let err = Db::upgrade_check(&path).expect_err("a missing file must fail");

        // The error says so and no file appears
        assert_eq!(err.to_string(), format!("database {path}: does not exist"));
        assert!(!Path::new(&path).exists());
    }
}

#[cfg(test)]
mod schema_fingerprint_tests {
    //! Enforces the bump rule: any change to a stored type's fields, field
    //! types or enum variants, or to a redb table's name, key or value type,
    //! must come with a new [`SCHEMA_VERSION`] and a new
    //! [`SCHEMA_FINGERPRINTS`] entry.

    use std::cell::RefCell;
    use std::collections::BTreeSet;

    use redb::{Key, MultimapTableHandle, Value};
    use serde::de::value::{Error as ShapeError, StrDeserializer};
    use serde::de::{
        DeserializeSeed, Deserializer, EnumAccess, Expected, IntoDeserializer, MapAccess,
        SeqAccess, VariantAccess, Visitor,
    };
    use sha2::{Digest, Sha256};

    use super::*;
    use crate::models::{
        AgentRoleGrantRow, AgentRoleRow, Avatar, AvatarKind, BinLink, BoardEventRow,
        BoardMemberRow, BoardRole, BoardWidgetData, BreakActivity, ColumnDisplay, DashboardRow,
        DashboardWidget, DeviceGrantRow, DiskLimits, DisplayMode, FieldColumn, InviteRow,
        LimitGroup, NotificationRow, OutboxRow, OwnerHolder, ParentToken, ProposalResolution,
        ProposalStatus, ProposedAction, PruneSettings, PruneStatus, QuestionChoice, Quotas,
        RateLimits, RegistrationMode, RepeatKind, RepeatWeekday, Responsible, SeatVerdict,
        SpentBookmark, SubtaskTemplate, TimeFormat, TimerMode, WebhookEvent, WeekStart, WidgetData,
        WidgetDisplay, WidgetFilter,
    };
    use crate::permissions::StandardKey;

    /// Deserializer that feeds placeholder values to a derived `Deserialize`
    /// impl and records the shape it asks for: field names in sorted order,
    /// primitive kinds, options, sequences, nested structs and enum variants.
    #[derive(Copy, Clone)]
    struct Shape<'a>(&'a RefCell<String>);

    impl Shape<'_> {
        fn push(&self, text: &str) {
            self.0.borrow_mut().push_str(text);
        }
    }

    macro_rules! primitives {
        ($($method:ident => $kind:literal, $visit:ident($value:expr);)*) => {
            $(fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, ShapeError> {
                self.push($kind);
                visitor.$visit($value)
            })*
        };
    }

    impl<'de> Deserializer<'de> for Shape<'_> {
        type Error = ShapeError;

        primitives! {
            deserialize_bool => "bool", visit_bool(false);
            deserialize_i8 => "i8", visit_i8(0);
            deserialize_i16 => "i16", visit_i16(0);
            deserialize_i32 => "i32", visit_i32(0);
            deserialize_i64 => "i64", visit_i64(0);
            deserialize_i128 => "i128", visit_i128(0);
            deserialize_u8 => "u8", visit_u8(0);
            deserialize_u16 => "u16", visit_u16(0);
            deserialize_u32 => "u32", visit_u32(0);
            deserialize_u64 => "u64", visit_u64(0);
            deserialize_u128 => "u128", visit_u128(0);
            deserialize_f32 => "f32", visit_f32(0.0);
            deserialize_f64 => "f64", visit_f64(0.0);
            deserialize_char => "char", visit_char('a');
            deserialize_str => "str", visit_str("");
            deserialize_string => "string", visit_string(String::new());
            deserialize_bytes => "bytes", visit_bytes(&[]);
            deserialize_byte_buf => "byte_buf", visit_byte_buf(Vec::new());
            deserialize_identifier => "identifier", visit_str("");
        }

        fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, ShapeError> {
            self.push("any");
            visitor.visit_unit()
        }

        fn deserialize_ignored_any<V: Visitor<'de>>(
            self,
            visitor: V,
        ) -> Result<V::Value, ShapeError> {
            self.push("ignored");
            visitor.visit_unit()
        }

        fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, ShapeError> {
            self.push("unit");
            visitor.visit_unit()
        }

        fn deserialize_unit_struct<V: Visitor<'de>>(
            self,
            name: &'static str,
            visitor: V,
        ) -> Result<V::Value, ShapeError> {
            self.push(name);
            visitor.visit_unit()
        }

        fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, ShapeError> {
            self.push("option<");
            let value = visitor.visit_some(self)?;
            self.push(">");
            Ok(value)
        }

        fn deserialize_newtype_struct<V: Visitor<'de>>(
            self,
            name: &'static str,
            visitor: V,
        ) -> Result<V::Value, ShapeError> {
            self.push(name);
            self.push("(");
            let value = visitor.visit_newtype_struct(self)?;
            self.push(")");
            Ok(value)
        }

        fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, ShapeError> {
            self.push("seq<");
            let value = visitor.visit_seq(Elements {
                shape: self,
                left: 1,
            })?;
            self.push(">");
            Ok(value)
        }

        fn deserialize_tuple<V: Visitor<'de>>(
            self,
            len: usize,
            visitor: V,
        ) -> Result<V::Value, ShapeError> {
            self.push("tuple<");
            let value = visitor.visit_seq(Elements {
                shape: self,
                left: len,
            })?;
            self.push(">");
            Ok(value)
        }

        fn deserialize_tuple_struct<V: Visitor<'de>>(
            self,
            name: &'static str,
            len: usize,
            visitor: V,
        ) -> Result<V::Value, ShapeError> {
            self.push(name);
            self.deserialize_tuple(len, visitor)
        }

        fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, ShapeError> {
            let expected = format!("{}", &visitor as &dyn Expected);
            if let Some(mut keys) = flat_keys(&expected) {
                keys.sort_unstable();
                self.push("{");
                let value = visitor.visit_map(Fields {
                    shape: self,
                    fields: keys,
                    next: 0,
                })?;
                self.push("}");
                return Ok(value);
            }
            self.push("map<");
            let value = visitor.visit_map(OneEntry {
                shape: self,
                done: false,
            })?;
            self.push(">");
            Ok(value)
        }

        fn deserialize_struct<V: Visitor<'de>>(
            self,
            _name: &'static str,
            fields: &'static [&'static str],
            visitor: V,
        ) -> Result<V::Value, ShapeError> {
            let mut fields = fields.to_vec();
            fields.sort_unstable();
            self.push("{");
            let value = visitor.visit_map(Fields {
                shape: self,
                fields,
                next: 0,
            })?;
            self.push("}");
            Ok(value)
        }

        fn deserialize_enum<V: Visitor<'de>>(
            self,
            _name: &'static str,
            variants: &'static [&'static str],
            visitor: V,
        ) -> Result<V::Value, ShapeError> {
            let mut sorted = variants.to_vec();
            sorted.sort_unstable();
            self.push(&format!("enum({})", sorted.join("|")));
            visitor.visit_enum(FirstVariant {
                shape: self,
                name: variants[0],
            })
        }
    }

    /// The first variant of an enum, whose payload is recorded in the shape.
    struct FirstVariant<'a> {
        shape: Shape<'a>,
        name: &'static str,
    }

    impl<'de, 'a> EnumAccess<'de> for FirstVariant<'a> {
        type Error = ShapeError;
        type Variant = Shape<'a>;

        fn variant_seed<V: DeserializeSeed<'de>>(
            self,
            seed: V,
        ) -> Result<(V::Value, Shape<'a>), ShapeError> {
            let name: StrDeserializer<'_, ShapeError> = self.name.into_deserializer();
            Ok((seed.deserialize(name)?, self.shape))
        }
    }

    impl<'de> VariantAccess<'de> for Shape<'_> {
        type Error = ShapeError;

        fn unit_variant(self) -> Result<(), ShapeError> {
            Ok(())
        }

        fn newtype_variant_seed<T: DeserializeSeed<'de>>(
            self,
            seed: T,
        ) -> Result<T::Value, ShapeError> {
            seed.deserialize(self)
        }

        fn tuple_variant<V: Visitor<'de>>(
            self,
            len: usize,
            visitor: V,
        ) -> Result<V::Value, ShapeError> {
            self.deserialize_tuple(len, visitor)
        }

        fn struct_variant<V: Visitor<'de>>(
            self,
            fields: &'static [&'static str],
            visitor: V,
        ) -> Result<V::Value, ShapeError> {
            self.deserialize_struct("", fields, visitor)
        }
    }

    /// `left` placeholder elements, one shape each.
    struct Elements<'a> {
        shape: Shape<'a>,
        left: usize,
    }

    impl<'de> SeqAccess<'de> for Elements<'_> {
        type Error = ShapeError;

        fn next_element_seed<T: DeserializeSeed<'de>>(
            &mut self,
            seed: T,
        ) -> Result<Option<T::Value>, ShapeError> {
            if self.left == 0 {
                return Ok(None);
            }
            self.left -= 1;
            let value = seed.deserialize(self.shape)?;
            if self.left > 0 {
                self.shape.push(",");
            }
            Ok(Some(value))
        }
    }

    /// One placeholder map entry.
    struct OneEntry<'a> {
        shape: Shape<'a>,
        done: bool,
    }

    impl<'de> MapAccess<'de> for OneEntry<'_> {
        type Error = ShapeError;

        fn next_key_seed<K: DeserializeSeed<'de>>(
            &mut self,
            seed: K,
        ) -> Result<Option<K::Value>, ShapeError> {
            if self.done {
                return Ok(None);
            }
            self.done = true;
            seed.deserialize(self.shape).map(Some)
        }

        fn next_value_seed<V: DeserializeSeed<'de>>(
            &mut self,
            seed: V,
        ) -> Result<V::Value, ShapeError> {
            self.shape.push("=>");
            seed.deserialize(self.shape)
        }
    }

    /// Every field of a struct, in sorted order.
    struct Fields<'a> {
        shape: Shape<'a>,
        fields: Vec<&'static str>,
        next: usize,
    }

    impl<'de> MapAccess<'de> for Fields<'_> {
        type Error = ShapeError;

        fn next_key_seed<K: DeserializeSeed<'de>>(
            &mut self,
            seed: K,
        ) -> Result<Option<K::Value>, ShapeError> {
            let Some(field) = self.fields.get(self.next) else {
                return Ok(None);
            };
            self.shape.push(field);
            self.shape.push(":");
            let key: StrDeserializer<'_, ShapeError> = field.into_deserializer();
            seed.deserialize(key).map(Some)
        }

        fn next_value_seed<V: DeserializeSeed<'de>>(
            &mut self,
            seed: V,
        ) -> Result<V::Value, ShapeError> {
            let value = seed.deserialize(self.shape)?;
            self.next += 1;
            self.shape.push(",");
            Ok(value)
        }
    }

    /// The serde keys of a stored struct that flattens a [`RoleStamp`], which serde reads through
    /// `deserialize_map` and so hides its field list from [`Shape`]. Each entry destructures its
    /// struct without a rest pattern, so a new field fails to compile until it is listed here.
    macro_rules! flat_structs {
        ($($name:ident { $($field:ident),+ $(,)? })+) => {
            #[must_use]
            fn flat_keys(expected: &str) -> Option<Vec<&'static str>> {
                $(
                    let _ = |row: $name| {
                        let $name { $($field: _,)+ stamp: _ } = row;
                    };
                    if expected == concat!("struct ", stringify!($name)) {
                        let mut keys = vec![$(stringify!($field),)+];
                        keys.extend(["label", "role_id", "role_name"]);
                        return Some(keys);
                    }
                )+
                None
            }
        };
    }

    flat_structs! {
        ApiTokenRecord {
            id, name, prefix, last4, token_hash, salt, scope, permissions, boards, created_at,
            last_used_at, last_used_network, last_used_agent, expires_at, account_id, parent_id,
            parent_name, child_lifetime_hours, preset,
        }
        BoardEventRow {
            kind, task_id, column_id, from_column_id, comment_id, name, size, labels_added,
            labels_removed, actor_kind, token_name, parent_token, at,
        }
        TaskAttachment {
            id, name, mime, size, uploaded_by, token_name, parent_token, created_at, sha256, url,
            edited_at, versions,
        }
        TaskComment {
            id, author, body, created_at, actor_kind, token_name, token_id, account_id, kind,
            edited_at, parent_token, reactions, question, proposal,
        }
        TaskEvent {
            id, kind, detail, actor, created_at, column_id, token_name, from, to, parent_token,
            paid_by, previous_description,
        }
    }

    fn shape<T: DeserializeOwned>(type_name: &str) -> String {
        let out = RefCell::new(String::new());
        if let Err(err) = T::deserialize(Shape(&out)) {
            panic!("{type_name}: cannot record its shape: {err}");
        }
        format!("{type_name}: {}", out.into_inner())
    }

    fn table<K: Key + 'static, V: Value + 'static>(
        def: TableDefinition<'_, K, V>,
    ) -> (String, String) {
        let name = def.name().to_string();
        let line = format!(
            "table {name}: {} -> {}",
            K::type_name().name(),
            V::type_name().name()
        );
        (name, line)
    }

    fn multimap<K: Key + 'static, V: Key + 'static>(
        def: MultimapTableDefinition<'_, K, V>,
    ) -> (String, String) {
        let name = def.name().to_string();
        let line = format!(
            "multimap {name}: {} -> {}",
            K::type_name().name(),
            V::type_name().name()
        );
        (name, line)
    }

    /// One line per stored type and per table. A new stored type must be
    /// added to the type list here; a table missing from the table list
    /// fails the test.
    fn stored_schema_listing() -> String {
        let mut lines = vec![
            shape::<ActiveTimer>("ActiveTimer"),
            shape::<AgentRoleGrantRow>("AgentRoleGrantRow"),
            shape::<AgentRoleRow>("AgentRoleRow"),
            shape::<AttachmentVersion>("AttachmentVersion"),
            shape::<ApiTokenRecord>("ApiTokenRecord"),
            shape::<BackupSettings>("BackupSettings"),
            shape::<BackupStatus>("BackupStatus"),
            shape::<BinLink>("BinLink"),
            shape::<BinRow>("BinRow"),
            shape::<BoardAccess>("BoardAccess"),
            shape::<BoardEventRow>("BoardEventRow"),
            shape::<BoardMemberRow>("BoardMemberRow"),
            shape::<BoardRole>("BoardRole"),
            shape::<BoardFeed>("BoardFeed"),
            shape::<BoardRow>("BoardRow"),
            shape::<BoardTemplateRow>("BoardTemplateRow"),
            shape::<BoardWidgetData>("BoardWidgetData"),
            shape::<BreakActivity>("BreakActivity"),
            shape::<ColorRow>("ColorRow"),
            shape::<ColumnDisplay>("ColumnDisplay"),
            shape::<ColumnRow>("ColumnRow"),
            shape::<ColumnStage>("ColumnStage"),
            shape::<DashboardRow>("DashboardRow"),
            shape::<DashboardWidget>("DashboardWidget"),
            shape::<StandardKey>("StandardKey"),
            shape::<DeviceAuthRow>("DeviceAuthRow"),
            shape::<DeviceGrantRow>("DeviceGrantRow"),
            shape::<DiskLimits>("DiskLimits"),
            shape::<DisplayMode>("DisplayMode"),
            shape::<ExportTemplate>("ExportTemplate"),
            shape::<FieldColumn>("FieldColumn"),
            shape::<FieldDefRow>("FieldDefRow"),
            shape::<AccountStatus>("AccountStatus"),
            shape::<InboundAddressRow>("InboundAddressRow"),
            shape::<InstanceSettings>("InstanceSettings"),
            shape::<InviteRow>("InviteRow"),
            shape::<LimitGroup>("LimitGroup"),
            shape::<NotificationRow>("NotificationRow"),
            shape::<ParentToken>("ParentToken"),
            shape::<PasskeyRow>("PasskeyRow"),
            shape::<PruneSettings>("PruneSettings"),
            shape::<PruneStatus>("PruneStatus"),
            shape::<Quotas>("Quotas"),
            shape::<RateLimits>("RateLimits"),
            shape::<RecoveryCodeRow>("RecoveryCodeRow"),
            shape::<ReportBookmark>("ReportBookmark"),
            shape::<RoleStamp>("RoleStamp"),
            shape::<RepeatKind>("RepeatKind"),
            shape::<RepeatSchedule>("RepeatSchedule"),
            shape::<RepeatWeekday>("RepeatWeekday"),
            shape::<RegistrationMode>("RegistrationMode"),
            shape::<OutboxRow>("OutboxRow"),
            shape::<Owner>("Owner"),
            shape::<OwnerHolder>("OwnerHolder"),
            shape::<Responsible>("Responsible"),
            shape::<Seat>("Seat"),
            shape::<SeatSlot>("SeatSlot"),
            shape::<SeatVerdict>("SeatVerdict"),
            shape::<SessionRow>("SessionRow"),
            shape::<Settings>("Settings"),
            shape::<Avatar>("Avatar"),
            shape::<TimeFormat>("TimeFormat"),
            shape::<WeekStart>("WeekStart"),
            shape::<AvatarKind>("AvatarKind"),
            shape::<LaneLimit>("LaneLimit"),
            shape::<Subtask>("Subtask"),
            shape::<SpentBookmark>("SpentBookmark"),
            shape::<SubtaskTemplate>("SubtaskTemplate"),
            shape::<SwimlaneRow>("SwimlaneRow"),
            shape::<TaskAttachment>("TaskAttachment"),
            shape::<TaskComment>("TaskComment"),
            shape::<CommentQuestion>("CommentQuestion"),
            shape::<CommentReaction>("CommentReaction"),
            shape::<QuestionAnswer>("QuestionAnswer"),
            shape::<QuestionChoice>("QuestionChoice"),
            shape::<ReviewProposal>("ReviewProposal"),
            shape::<ProposedAction>("ProposedAction"),
            shape::<ProposalResolution>("ProposalResolution"),
            shape::<ProposalStatus>("ProposalStatus"),
            shape::<TaskEvent>("TaskEvent"),
            shape::<TaskKind>("TaskKind"),
            shape::<TaskRow>("TaskRow"),
            shape::<TimeEntryRow>("TimeEntryRow"),
            shape::<TimerMode>("TimerMode"),
            shape::<UserRow>("UserRow"),
            shape::<WebhookEvent>("WebhookEvent"),
            shape::<WebhookRow>("WebhookRow"),
            shape::<WidgetData>("WidgetData"),
            shape::<WidgetDisplay>("WidgetDisplay"),
            shape::<WidgetFilter>("WidgetFilter"),
        ];

        let mut tables = vec![
            table(USERS),
            table(USERNAMES),
            table(SESSIONS),
            table(BOARDS),
            table(COLUMNS),
            table(SWIMLANES),
            table(TASKS),
            table(BIN),
            table(TIME_ENTRIES),
            table(SETTINGS),
            table(ACTIVE_TIMER),
            table(API_TOKENS),
            table(TASK_COLORS),
            table(TEMPLATES),
            table(TEMPLATE_SNAPSHOTS),
            table(META),
            table(FIELD_DEFS),
            table(WEBHOOKS),
            table(INBOUND_ADDRESSES),
            table(INBOUND_BY_HASH),
            table(AGENT_ROLES),
            table(DASHBOARDS),
            table(AGENT_ROLE_GRANTS),
            table(WEBHOOK_OUTBOX),
            table(DEVICE_AUTHS),
            table(PASSKEYS),
            table(ACCOUNT_SETTINGS),
            table(AVATARS),
            table(RECOVERY_CODES),
            table(INVITES),
            table(ACTIVITY),
            table(SUSPENDED_TOKENS),
            table(BOARD_ACTIVITY),
            table(ACCOUNT_USAGE),
            table(BOARD_USAGE),
            table(BOARD_EVENTS),
            table(EVENT_WAKEUPS),
            table(NOTIFICATIONS),
            table(FEED_TOKENS),
            table(PASSKEYS_BY_CREDENTIAL),
            multimap(TOKENS_BY_ACCOUNT),
            multimap(TOKENS_BY_ROLE_BOARD),
            multimap(SESSIONS_BY_USER),
            multimap(DEVICES_BY_ACCOUNT),
            table(TOKEN_IDS_BY_HASH),
            multimap(TOKEN_IDS_BY_NAME),
            multimap(SALTED_TOKENS_BY_LAST4),
            multimap(DEVICES_BY_USER_CODE),
            multimap(DEVICES_BY_EXPIRY),
            multimap(ENTRIES_BY_ACCOUNT),
            multimap(ENTRIES_BY_DAY),
            multimap(PASSKEYS_BY_USER),
            multimap(BOARDS_BY_OWNER),
            multimap(TEMPLATES_BY_OWNER),
            multimap(COLUMNS_BY_BOARD),
            multimap(SWIMLANES_BY_BOARD),
            multimap(TASKS_BY_COLUMN),
            multimap(ENTRIES_BY_TASK),
            multimap(COLORS_BY_BOARD),
            multimap(FIELDS_BY_BOARD),
            multimap(WEBHOOKS_BY_BOARD),
            multimap(INBOUND_BY_BOARD),
            multimap(AGENT_ROLES_BY_ACCOUNT),
            multimap(DASHBOARDS_BY_ACCOUNT),
            multimap(GRANTS_BY_BOARD),
            multimap(GRANTS_BY_ROLE),
            multimap(WEBHOOK_OUTBOX_BY_HOOK),
            multimap(WEBHOOK_OUTBOX_BY_DUE),
            multimap(LINKS_BY_TARGET),
            table(BOARD_MEMBERS),
            multimap(MEMBERS_BY_BOARD),
            multimap(BOARDS_BY_MEMBER),
            multimap(BIN_BY_BOARD),
        ];
        tables.sort_unstable();

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let txn = db.db.begin_read().expect("read txn");
        let created: BTreeSet<String> = txn
            .list_tables()
            .expect("list tables")
            .map(|t| t.name().to_string())
            .chain(
                txn.list_multimap_tables()
                    .expect("list multimap tables")
                    .map(|t| t.name().to_string()),
            )
            .collect();
        let listed: BTreeSet<String> = tables.iter().map(|(name, _)| name.clone()).collect();
        assert_eq!(
            listed, created,
            "every table Db::connect creates must be in the fingerprint table list"
        );

        lines.extend(tables.into_iter().map(|(_, line)| line));
        lines.join("\n")
    }

    #[test]
    fn stored_schema_should_match_fingerprint() {
        let listing = stored_schema_listing();
        let actual = format!("{:x}", Sha256::digest(listing.as_bytes()));
        let recorded = SCHEMA_FINGERPRINTS[SCHEMA_VERSION as usize - 1];
        assert!(
            recorded == actual,
            "The stored schema changed: a stored field, field type, enum variant or redb \
             table was added, removed, renamed or retyped.\n\
             Bump SCHEMA_VERSION in src/db.rs and append \"{actual}\" to \
             SCHEMA_FINGERPRINTS, so older binaries refuse the newer file instead of \
             dropping its new data on their next save.\n\
             Recorded fingerprint for schema version {SCHEMA_VERSION}: {recorded}\n\
             Current stored schema:\n{listing}"
        );
    }
}

#[cfg(test)]
mod color_backfill_tests {
    //! Boards that predate colors get the standard palette at startup, and
    //! listing colors never writes. The test opens a database holding colorless
    //! boards, checks that the startup backfill added the palette, and checks
    //! that a later read wrote nothing.

    use super::*;

    #[test]
    fn colorless_boards_should_get_colors_at_startup_not_on_read() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let path = path.to_str().expect("utf8 path");
        let board = {
            let db = Db::connect(path).expect("connect");
            let txn = db.db.begin_write().expect("write");
            let board = txn_insert_board(
                &txn,
                &AccountId::ownerless(),
                "Legacy",
                "",
                OverQuota::Allow,
            )
            .expect("board");
            txn.commit().expect("commit");
            let before = std::fs::read(path).expect("read db file");
            assert!(db.list_colors(&board).expect("list").is_empty());
            assert!(
                std::fs::read(path).expect("read db file") == before,
                "list_colors wrote to the database"
            );
            board
        };
        let db = Db::connect(path).expect("reconnect");
        assert_eq!(
            db.list_colors(&board).expect("list").len(),
            standard_color_specs().len()
        );
    }
}

/// The default board is the lowest-position unarchived board, and an archived one only when
/// every board is archived.
#[cfg(test)]
mod first_board_tests {
    use super::*;

    fn replace_boards(db: &Db, boards: &[(&str, i64, bool)]) {
        let txn = db.db.begin_write().expect("write txn");
        {
            let mut tbl = txn.open_table(BOARDS).expect("boards table");
            tbl.retain(|_, _| false).expect("clear boards");
            let mut by_owner = txn.open_multimap_table(BOARDS_BY_OWNER).expect("index");
            by_owner.remove_all("").expect("clear index");
        }
        for (id, position, archived) in boards {
            let row = BoardRow {
                id: (*id).to_string(),
                name: (*id).to_string(),
                position: *position,
                owner_id: String::new(),
                config_json: serde_json::json!({ "archived": archived }).to_string(),
                report_bookmarks: Vec::new(),
                export_templates: Vec::new(),
                seats: Vec::new(),
                limit_groups: Vec::new(),
            };
            write_one(&txn, BOARDS, id, &row).expect("write board");
            mmap_insert(&txn, BOARDS_BY_OWNER, "", id).expect("index board");
        }
        txn.commit().expect("commit");
    }

    fn test_db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        (dir, db)
    }

    #[test]
    fn first_board_id_should_skip_archived_boards() {
        let (_dir, db) = test_db();
        replace_boards(&db, &[("old", 0, true), ("live", 1, false)]);
        assert_eq!(
            db.first_board_id(&AccountId::ownerless()).expect("first"),
            Some("live".to_string())
        );
    }

    fn lane_row(id: &str, archived: bool) -> SwimlaneRow {
        SwimlaneRow {
            id: id.to_string(),
            board_id: "board".to_string(),
            name: id.to_string(),
            position: 0,
            description: String::new(),
            limits: Vec::new(),
            collapsed: false,
            archived,
            height: None,
        }
    }

    #[test]
    fn first_unarchived_lane_id_should_skip_archived_lanes() {
        let lanes = [
            lane_row("a", true),
            lane_row("b", false),
            lane_row("c", false),
        ];
        assert_eq!(first_unarchived_lane_id(&lanes), Some("b".to_string()));
        assert_eq!(first_unarchived_lane_id(&[lane_row("a", true)]), None);
        assert_eq!(first_unarchived_lane_id(&[]), None);
    }

    #[test]
    fn first_board_id_should_fall_back_to_lowest_archived_board() {
        let (_dir, db) = test_db();
        replace_boards(&db, &[("b", 2, true), ("a", 1, true)]);
        assert_eq!(
            db.first_board_id(&AccountId::ownerless()).expect("first"),
            Some("a".to_string())
        );
    }
}

#[cfg(test)]
mod ownership_tests {
    use super::*;
    use crate::auth::new_api_token_record;
    use crate::db::support::list_api_tokens;
    use crate::models::TimerMode;

    fn temp_path() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        (dir, path.to_str().expect("utf8 path").to_string())
    }

    /// Writes `row` as raw JSON, the way a version 9 binary stored it.
    fn put(txn: &WriteTxn<'_>, table: Rows, key: &str, row: serde_json::Value) {
        let raw = serde_json::to_vec(&row).expect("json");
        txn.open_table(table)
            .expect("table")
            .insert(key, raw.as_slice())
            .expect("insert");
    }

    /// Reads a raw JSON row.
    fn get(db: &Db, table: Rows, key: &str) -> Option<serde_json::Value> {
        read_one(&db.db, table, key).expect("read")
    }

    #[test]
    fn migration_should_assign_every_row_to_the_owner() {
        let (_dir, path) = temp_path();
        {
            let db = Db::connect(&path).expect("connect");
            let txn = db.db.begin_write().expect("write");
            txn.open_table(BOARDS)
                .expect("boards")
                .retain(|_, _| false)
                .expect("clear boards");
            txn.open_multimap_table(BOARDS_BY_OWNER)
                .expect("index")
                .remove_all("")
                .expect("clear index");
            txn.open_table(SETTINGS)
                .expect("settings")
                .remove(INSTANCE_SETTINGS_KEY)
                .expect("clear instance");
            put(
                &txn,
                USERS,
                "u1",
                serde_json::json!({"id": "u1", "username": "chip"}),
            );
            txn.open_table(USERNAMES)
                .expect("usernames")
                .insert("chip", "u1")
                .expect("username");
            put(
                &txn,
                BOARDS,
                "b1",
                serde_json::json!({"id": "b1", "name": "Work", "position": 0, "config_json": "{}"}),
            );
            let (token, _) =
                new_api_token_record(&AccountId::ownerless(), "bot", AuthScope::Read, None);
            let mut token = serde_json::to_value(&token).expect("token");
            token.as_object_mut().expect("object").remove("account_id");
            put(&txn, API_TOKENS, "t1", token);
            put(
                &txn,
                TEMPLATES,
                "saved",
                serde_json::json!({
                    "id": "saved", "name": "Saved", "description": "", "built_in": false,
                    "snapshot": {},
                }),
            );
            put(
                &txn,
                TIME_ENTRIES,
                "e1",
                serde_json::json!({
                    "id": "e1", "task_id": "", "minutes": 5, "note": "",
                    "started_at": "2026-01-01T00:00:00Z",
                }),
            );
            put(
                &txn,
                DEVICE_AUTHS,
                "approved",
                serde_json::json!({
                    "device_code_hash": "approved", "user_code": "BCDFGHJK", "client_name": "cli",
                    "scope": "read", "status": "approved", "created_at": 0, "expires_at": 0,
                    "last_poll_at": null, "token_expires_at": null,
                }),
            );
            let settings = Settings {
                pomodoro_minutes: 50,
                ..Settings::default()
            };
            put(
                &txn,
                SETTINGS,
                LEGACY_APP_SETTINGS_KEY,
                serde_json::to_value(&settings).expect("settings"),
            );
            put(
                &txn,
                ACTIVE_TIMER,
                LEGACY_TIMER_KEY,
                serde_json::json!({"task_id": null, "mode": "stopwatch", "started_at": 1,
                    "duration_secs": null}),
            );
            txn.open_table(META)
                .expect("meta")
                .insert(SCHEMA_VERSION_KEY, 9)
                .expect("stamp");
            txn.commit().expect("commit");
        }

        let db = Db::connect(&path).expect("upgrade from version 9");
        let owner = db.user("u1").expect("read").expect("owner");
        assert_eq!(owner.role, AccountRole::Admin);
        assert_eq!(owner.status, AccountStatus::Active);
        assert!(owner.created_at > 0);
        let u1 = AccountId::new("u1");
        assert_eq!(db.board("b1").expect("read").expect("board").owner_id, "u1");
        assert_eq!(db.owner_boards(&u1).expect("boards").len(), 1);
        assert_eq!(list_api_tokens(&db).expect("tokens")[0].account_id, "u1");
        let saved = db.template("saved").expect("read").expect("template");
        assert_eq!(saved.owner_id.as_deref(), Some("u1"));
        let snapshot = txn_template_snapshot(&db.read().expect("read"), "saved")
            .expect("snapshot")
            .expect("moved to its own table");
        assert_eq!(snapshot, serde_json::json!({}));
        assert_eq!(saved.snapshot_bytes, 2);
        assert!(
            db.list_templates(&u1)
                .expect("templates")
                .iter()
                .any(|template| template.id == "saved")
        );
        assert!(
            db.list_templates(&AccountId::new("someone else"))
                .expect("templates")
                .iter()
                .all(|template| template.id != "saved")
        );
        for builtin in db
            .list_templates(&u1)
            .expect("templates")
            .iter()
            .filter(|template| template.built_in)
        {
            assert_eq!(builtin.owner_id, None, "{}", builtin.name);
        }
        assert_eq!(
            db.entry("e1").expect("read").expect("entry").account_id,
            "u1"
        );
        assert_eq!(
            get(&db, DEVICE_AUTHS, "approved").expect("device")["account_id"],
            "u1"
        );
        assert_eq!(db.settings(&u1).expect("settings").pomodoro_minutes, 50);
        assert!(get(&db, SETTINGS, LEGACY_APP_SETTINGS_KEY).is_none());
        assert!(db.active_timer(&u1).expect("timer").is_some());
        assert!(get(&db, ACTIVE_TIMER, LEGACY_TIMER_KEY).is_none());
        assert_eq!(
            read_one::<InstanceSettings>(&db.db, SETTINGS, INSTANCE_SETTINGS_KEY).expect("read"),
            Some(InstanceSettings::default())
        );
    }

    #[test]
    fn first_account_should_claim_the_rows_made_before_it() {
        let (_dir, path) = temp_path();
        let db = Db::connect(&path).expect("connect");
        let starter = db
            .first_board_id(&AccountId::ownerless())
            .expect("first")
            .expect("starter board");
        let early = db
            .create_board(&AccountId::ownerless(), "Early")
            .expect("board");
        db.update_settings(
            &AccountId::ownerless(),
            &Settings {
                pomodoro_minutes: 40,
                ..Settings::default()
            },
        )
        .expect("settings");
        let (token, _) =
            new_api_token_record(&AccountId::ownerless(), "bot", AuthScope::Read, None);
        db.create_api_token(&token).expect("token");

        let owner = db.ensure_owner("owner").expect("owner");
        let owner_id = owner.account_id();
        assert_eq!(owner.role, AccountRole::Admin);
        for board in [&starter, &early] {
            assert_eq!(
                db.board(board).expect("read").expect("board").owner_id,
                owner.id
            );
        }
        assert!(
            db.owner_boards(&AccountId::ownerless())
                .expect("boards")
                .is_empty()
        );
        assert_eq!(
            db.settings(&owner_id).expect("settings").pomodoro_minutes,
            40
        );
        assert_eq!(
            list_api_tokens(&db).expect("tokens")[0].account_id,
            owner.id
        );
        let (clash, _) = new_api_token_record(&owner_id, "bot", AuthScope::Read, None);
        let refused = db.create_api_token(&clash).expect_err("name taken");
        assert!(refused.downcast_ref::<TokenNameTaken>().is_some());

        let member = db.create_user("member").expect("member");
        assert_eq!(
            db.user(member.as_str())
                .expect("read")
                .expect("member")
                .role,
            AccountRole::Member
        );
        assert_eq!(db.owner().expect("owner").expect("owner").id, owner.id);
    }

    #[test]
    fn ownerless_writes_should_be_refused_once_an_account_exists() {
        let (_dir, path) = temp_path();
        let db = Db::connect(&path).expect("connect");
        let ownerless = AccountId::ownerless();
        let board = db
            .first_board_id(&ownerless)
            .expect("first")
            .expect("starter board");
        db.ensure_owner("owner").expect("owner");

        let refused = |result: DbResult<()>| {
            assert_eq!(
                result.expect_err("ownerless write").to_string(),
                OWNER_EXISTS
            );
        };
        refused(db.create_board(&ownerless, "Late").map(drop));
        refused(db.update_settings(&ownerless, &Settings::default()));
        let timer = ActiveTimer {
            task_id: None,
            mode: TimerMode::Stopwatch,
            started_at: 1,
            duration_secs: None,
        };
        refused(db.set_active_timer(&ownerless, &timer));
        let (token, _) = new_api_token_record(&ownerless, "late", AuthScope::Read, None);
        refused(db.create_api_token(&token));
        refused(
            db.save_board_as_template(&ownerless, &board, "Late", "")
                .map(drop),
        );
        assert!(db.owner_boards(&ownerless).expect("boards").is_empty());
        assert!(list_api_tokens(&db).expect("tokens").is_empty());
    }

    #[test]
    fn account_handle_should_load_only_its_own_rows() {
        let (_dir, path) = temp_path();
        let db = Db::connect(&path).expect("connect");
        let a = db.create_user("alice").expect("alice");
        let b = db.create_user("bob").expect("bob");
        let board = db.create_board(&a, "Alice's").expect("board");
        let column = db.create_column(&board, "Todo", None).expect("column");
        let task = db
            .create_task(&column, None, "Secret", 1, None)
            .expect("task");
        let entry = db.create_entry(&task, 5, "").expect("entry");

        let alice = db.account(&a);
        let bob = db.account(&b);
        assert!(alice.board(&board).expect("read").is_some());
        assert!(alice.task(&task).expect("read").is_some());
        assert!(alice.entry(&entry).expect("read").is_some());
        assert!(bob.board(&board).expect("read").is_none());
        assert!(bob.column(&column).expect("read").is_none());
        assert!(bob.task(&task).expect("read").is_none());
        assert!(bob.entry(&entry).expect("read").is_none());
        assert!(bob.list_columns(&board).expect("columns").is_empty());
        assert!(bob.board_tasks(&board).expect("tasks").is_empty());
        bob.visit_board_tasks(&board, |_: TaskRow| Err("another account's task".into()))
            .expect("no task of another account is visited");
        let listed: Vec<String> = alice
            .all_entries()
            .expect("entries")
            .into_iter()
            .map(|entry| entry.id)
            .collect();
        assert_eq!(listed, std::slice::from_ref(&entry));
        assert!(bob.all_entries().expect("entries").is_empty());
        assert!(
            bob.list_boards()
                .expect("boards")
                .iter()
                .all(|row| row.id != board)
        );
        assert_eq!(bob.list_users().expect("users").len(), 1);
        assert_eq!(
            db.account(&b)
                .create_entry_full(NewTimeEntry {
                    task_id: Some(&task),
                    started_at: "2026-01-01T00:00:00Z",
                    minutes: 1,
                    seconds: 60,
                    note: "",
                    kind: EntryKind::Manual,
                    interrupted: false,
                    interrupt_reason: None,
                    labels: &[],
                    created_by: "bob",
                    activity_id: None,
                    role: None,
                    token_name: None,
                    parent_token: None,
                    role_id: None,
                    role_name: None,
                    cost_micros: None,
                    input_tokens: None,
                    output_tokens: None,
                })
                .expect("entry"),
            None,
            "an entry on another account's task is refused"
        );
    }

    #[test]
    fn last_board_refusal_should_count_only_the_owners_boards() {
        let (_dir, path) = temp_path();
        let db = Db::connect(&path).expect("connect");
        let a = db.create_user("alice").expect("alice");
        let b = db.create_user("bob").expect("bob");
        let only = db.create_board(&b, "Bob's only board").expect("board");
        assert!(db.owner_boards(&a).expect("boards").len() == 1);
        assert_eq!(
            db.delete_board(&only).expect_err("last board").to_string(),
            LAST_BOARD
        );
    }
}

#[cfg(test)]
mod session_tests {
    use super::*;
    use crate::auth::new_api_token_record;
    use crate::db::support::list_api_tokens;
    use crate::models::AuthScope;

    /// An open database with one account and its path's directory.
    fn open() -> (tempfile::TempDir, Db, AccountId) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db =
            Db::connect(dir.path().join("sessions.redb").to_str().expect("utf8")).expect("connect");
        let account = db.create_user("admin").expect("admin");
        (dir, db, account)
    }

    /// Stores a session of `account` that started `age` seconds ago, returning its token.
    fn session_aged(db: &Db, account: &AccountId, age: i64) -> String {
        let token = Uuid::new_v4().to_string();
        let started = Utc::now() - chrono::Duration::seconds(age);
        let row = SessionRow {
            user_id: account.as_str().to_string(),
            created_at: started.to_rfc3339(),
            verified_at: None,
            device: String::new(),
        };
        let txn = db.db.begin_write().expect("write");
        let key = hash_session_token(&token);
        write_one(&txn, SESSIONS, &key, &row).expect("session");
        mmap_insert(&txn, SESSIONS_BY_USER, account.as_str(), &key).expect("index");
        txn.commit().expect("commit");
        token
    }

    /// Returns every session key indexed under `account`.
    fn indexed(db: &Db, account: &AccountId) -> Vec<String> {
        let txn = db.db.begin_write().expect("write");
        txn_mmap_get(&txn, SESSIONS_BY_USER, account.as_str()).expect("index")
    }

    /// Returns whether the session `token` is still stored.
    fn stored(db: &Db, token: &str) -> bool {
        read_one::<SessionRow>(&db.db, SESSIONS, &hash_session_token(token))
            .expect("read")
            .is_some()
    }

    /// Returns every stored session as its key and its raw value.
    fn session_rows(db: &Db) -> Vec<(String, String)> {
        let txn = db.db.begin_read().expect("read");
        let tbl = txn.open_table(SESSIONS).expect("sessions");
        tbl.iter()
            .expect("iter")
            .map(|item| {
                let (key, value) = item.expect("row");
                (
                    key.value().to_string(),
                    String::from_utf8_lossy(value.value()).into_owned(),
                )
            })
            .collect()
    }

    const MAX_AGE: i64 = SESSION_MAX_AGE_SECONDS as i64;

    #[test]
    fn user_for_token_should_refuse_and_delete_a_session_past_its_age() {
        let (_dir, db, account) = open();
        let fresh = session_aged(&db, &account, MAX_AGE - 60);
        let expired = session_aged(&db, &account, MAX_AGE + 1);
        assert!(db.user_for_token(&fresh).expect("read").is_some());
        assert!(db.user_for_token(&expired).expect("read").is_none());
        assert!(!stored(&db, &expired));
        assert!(stored(&db, &fresh));
    }

    #[test]
    fn prune_sessions_should_end_only_the_expired_ones() {
        let (_dir, db, account) = open();
        let fresh = db.create_session(&account, "").expect("session");
        let expired = session_aged(&db, &account, MAX_AGE + 1);
        let now = Utc::now().timestamp();
        assert_eq!(db.prune_sessions(now).expect("prune"), 1);
        assert!(stored(&db, &fresh));
        assert!(!stored(&db, &expired));
        assert_eq!(indexed(&db, &account), [hash_session_token(&fresh)]);
        assert_eq!(db.prune_sessions(now).expect("prune"), 0);
    }

    #[test]
    fn end_other_sessions_should_keep_the_current_one_and_other_accounts() {
        let (_dir, db, account) = open();
        let other = db.create_user("bob").expect("member");
        let current = db.create_session(&account, "").expect("session");
        let elsewhere = db.create_session(&account, "").expect("session");
        let theirs = db.create_session(&other, "").expect("session");
        assert_eq!(
            db.end_other_sessions(&account, Some(&current))
                .expect("end"),
            1
        );
        assert!(stored(&db, &current));
        assert!(!stored(&db, &elsewhere));
        assert!(stored(&db, &theirs));
    }

    #[test]
    fn list_sessions_should_name_each_device_and_mark_only_the_current_one() {
        let (_dir, db, account) = open();
        let other = db.create_user("bob").expect("member");
        let phone = db
            .create_session(&account, "Safari on iOS")
            .expect("session");
        let desk = db
            .create_session(&account, "Firefox on Linux")
            .expect("session");
        db.create_session(&other, "Chrome on Windows")
            .expect("session");
        let long = "x".repeat(MAX_SESSION_DEVICE_CHARS + 50);
        let capped = db.create_session(&account, &long).expect("session");

        let listed = db
            .list_sessions(&account, Some(SessionToken::new(&desk)))
            .expect("list");
        assert_eq!(listed.len(), 3);
        let current: Vec<&SessionListing> = listed.iter().filter(|row| row.current).collect();
        assert_eq!(current.len(), 1);
        assert_eq!(current[0].device, "Firefox on Linux");
        assert!(listed.iter().any(|row| row.device == "Safari on iOS"));
        assert!(listed.iter().all(|row| row.device != "Chrome on Windows"));
        assert!(
            listed
                .iter()
                .any(|row| row.device.chars().count() == MAX_SESSION_DEVICE_CHARS)
        );
        let ids = listed.iter().map(|row| row.id.as_str());
        for token in [&phone, &desk, &capped] {
            assert!(ids.clone().all(|id| !token.starts_with(id)));
            assert!(ids.clone().all(|id| id.len() == SESSION_PUBLIC_ID_CHARS));
        }
        assert!(
            db.list_sessions(&account, None)
                .expect("list")
                .iter()
                .all(|row| !row.current)
        );
    }

    #[test]
    fn end_session_should_end_only_the_named_session_of_that_account() {
        let (_dir, db, account) = open();
        let other = db.create_user("bob").expect("member");
        let current = db
            .create_session(&account, "Firefox on Linux")
            .expect("session");
        let elsewhere = db
            .create_session(&account, "Safari on iOS")
            .expect("session");
        let theirs = db
            .create_session(&other, "Chrome on Windows")
            .expect("session");
        let id_of = |owner: &AccountId, device: &str| {
            db.list_sessions(owner, None)
                .expect("list")
                .into_iter()
                .find(|row| row.device == device)
                .expect("row")
                .id
        };
        let elsewhere_id = id_of(&account, "Safari on iOS");
        let current_id = id_of(&account, "Firefox on Linux");
        let theirs_id = id_of(&other, "Chrome on Windows");

        assert_eq!(
            db.end_session(&account, &theirs_id, Some(SessionToken::new(&current)))
                .expect("end"),
            SessionEndOutcome::NotFound
        );
        assert_eq!(
            db.end_session(&account, &current_id, Some(SessionToken::new(&current)))
                .expect("end"),
            SessionEndOutcome::Current
        );
        assert_eq!(
            db.end_session(&account, &elsewhere_id, Some(SessionToken::new(&current)))
                .expect("end"),
            SessionEndOutcome::Ended
        );
        assert_eq!(
            db.end_session(&account, &elsewhere_id, Some(SessionToken::new(&current)))
                .expect("end"),
            SessionEndOutcome::NotFound
        );
        assert_eq!(
            db.end_session(&account, "", Some(SessionToken::new(&current)))
                .expect("end"),
            SessionEndOutcome::NotFound
        );
        assert!(stored(&db, &current));
        assert!(!stored(&db, &elsewhere));
        assert!(stored(&db, &theirs));
        assert_eq!(indexed(&db, &account), [hash_session_token(&current)]);
    }

    #[test]
    fn session_is_fresh_should_hold_for_the_window_after_a_passkey_check() {
        let (_dir, db, account) = open();
        let created = db.create_session(&account, "").expect("session");
        let unverified = session_aged(&db, &account, 0);
        let now = Utc::now().timestamp();
        assert!(db.session_is_fresh(&created, now).expect("read"));
        assert!(
            db.session_is_fresh(&created, now + REAUTH_WINDOW_SECS - 5)
                .expect("read")
        );
        assert!(
            !db.session_is_fresh(&created, now + REAUTH_WINDOW_SECS + 5)
                .expect("read")
        );
        assert!(!db.session_is_fresh(&unverified, now).expect("read"));
        assert!(!db.session_is_fresh("no such session", now).expect("read"));
    }

    #[test]
    fn sessions_table_should_hold_no_raw_cookie_value() {
        let (_dir, db, account) = open();
        let tokens = [
            db.create_session(&account, "").expect("session"),
            session_aged(&db, &account, 0),
        ];
        let rows = session_rows(&db);
        assert_eq!(rows.len(), tokens.len());
        for token in &tokens {
            for (key, value) in &rows {
                assert_ne!(key, token);
                assert!(!value.contains(token.as_str()), "{value}");
            }
            let key = hash_session_token(token);
            assert!(rows.iter().any(|(held, _)| *held == key));
            assert!(db.user_for_token(token).expect("read").is_some());
        }
        let hashed = hash_session_token(&tokens[0]);
        assert!(db.user_for_token(&hashed).expect("read").is_none());
    }

    #[test]
    fn delete_session_should_end_only_the_session_of_that_cookie() {
        let (_dir, db, account) = open();
        let ended = db.create_session(&account, "").expect("session");
        let kept = db.create_session(&account, "").expect("session");
        db.delete_session(&ended).expect("delete");
        assert!(!stored(&db, &ended));
        assert!(stored(&db, &kept));
    }

    #[test]
    fn create_session_should_refuse_a_suspended_account() {
        let (_dir, db, _admin) = open();
        let member = db.create_user("bob").expect("member");
        let before = db.create_session(&member, "").expect("session");
        let outcome = db
            .apply_account_action(member.as_str(), AccountAction::Suspend)
            .expect("suspend");
        assert!(matches!(outcome, AdminActionOutcome::Done(_)));
        assert!(!stored(&db, &before));

        let refusal = db
            .create_session(&member, "")
            .expect_err("suspended account");
        assert!(refusal.downcast_ref::<SessionRefused>().is_some());
        assert!(session_rows(&db).is_empty());
    }

    #[test]
    fn create_session_should_allow_a_pending_account() {
        let (_dir, db, _admin) = open();
        let member = db.create_user("bob").expect("member");
        mutate(&db.db, USERS, member.as_str(), |row: &mut UserRow| {
            row.status = AccountStatus::Pending;
        })
        .expect("pend");
        let token = db
            .create_session(&member, "")
            .expect("a pending account signs in");
        assert!(stored(&db, &token));
    }

    #[test]
    fn create_session_should_refuse_an_absent_account() {
        let (_dir, db, _admin) = open();
        let ghost = AccountId::new("ghost");
        let refusal = db.create_session(&ghost, "").expect_err("absent account");
        assert!(refusal.downcast_ref::<SessionRefused>().is_some());
        assert!(session_rows(&db).is_empty());
    }

    #[test]
    fn create_session_should_stay_gone_after_a_suspension_and_unsuspend() {
        let (_dir, db, _admin) = open();
        let member = db.create_user("bob").expect("member");
        let before = db.create_session(&member, "").expect("session");
        for action in [AccountAction::Suspend, AccountAction::Unsuspend] {
            let outcome = db
                .apply_account_action(member.as_str(), action)
                .expect("status change");
            assert!(matches!(outcome, AdminActionOutcome::Done(_)));
            assert!(!stored(&db, &before));
            assert!(session_rows(&db).is_empty());
        }
    }

    #[test]
    fn no_session_should_survive_unsuspend_when_sign_in_races_a_suspension() {
        let (_dir, db, _admin) = open();
        let member = db.create_user("bob").expect("member");
        for _ in 0..25 {
            let barrier = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    barrier.wait();
                    let _ = db.create_session(&member, "");
                });
                barrier.wait();
                let outcome = db
                    .apply_account_action(member.as_str(), AccountAction::Suspend)
                    .expect("suspend");
                assert!(matches!(outcome, AdminActionOutcome::Done(_)));
            });
            assert!(session_rows(&db).is_empty());
            let outcome = db
                .apply_account_action(member.as_str(), AccountAction::Unsuspend)
                .expect("unsuspend");
            assert!(matches!(outcome, AdminActionOutcome::Done(_)));
            assert!(session_rows(&db).is_empty());
            db.create_session(&member, "")
                .expect("an active account signs in");
            db.end_other_sessions(&member, None).expect("end");
        }
    }

    #[test]
    fn upgrade_from_version_17_should_drop_sessions_and_keep_tokens_and_passkeys() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("v17.redb");
        let path = path.to_str().expect("utf8");
        let (account, session) = {
            let db = Db::connect(path).expect("connect");
            let account = db.create_user("admin").expect("admin");
            let session = db.create_session(&account, "").expect("session");
            let (record, _) = new_api_token_record(&account, "bot", AuthScope::Read, None);
            db.create_api_token(&record).expect("token");
            let passkey = PasskeyRow {
                id: Uuid::new_v4().to_string(),
                user_id: account.as_str().to_string(),
                name: "Laptop".to_string(),
                created_at: 0,
                last_used_at: None,
                credential: serde_json::json!({}),
            };
            let txn = db.db.begin_write().expect("write");
            write_one(&txn, PASSKEYS, &passkey.id, &passkey).expect("passkey");
            mmap_insert(&txn, PASSKEYS_BY_USER, &passkey.user_id, &passkey.id).expect("index");
            txn.open_table(META)
                .expect("meta")
                .insert(SCHEMA_VERSION_KEY, 17)
                .expect("stamp");
            txn.commit().expect("commit");
            (account, session)
        };
        let db = Db::connect(path).expect("upgrade from version 17");
        assert!(!stored(&db, &session));
        assert!(session_rows(&db).is_empty());
        assert_eq!(list_api_tokens(&db).expect("tokens").len(), 1);
        assert_eq!(db.passkeys_of(&account).expect("passkeys").len(), 1);
    }

    #[test]
    fn upgrade_from_version_96_should_raise_only_default_rate_limits() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("v96.redb");
        let path = path.to_str().expect("utf8");
        {
            let db = Db::connect(path).expect("connect");
            let settings = InstanceSettings {
                limits: RateLimits {
                    token_burst: 100,
                    token_per_second: 7,
                    account_burst: 500,
                    account_per_second: 100,
                    ip_per_minute: 100,
                },
                ..InstanceSettings::default()
            };
            let txn = db.db.begin_write().expect("write");
            write_one(&txn, SETTINGS, INSTANCE_SETTINGS_KEY, &settings).expect("settings");
            txn.open_table(META)
                .expect("meta")
                .insert(SCHEMA_VERSION_KEY, 96)
                .expect("stamp");
            txn.commit().expect("commit");
        }
        let db = Db::connect(path).expect("upgrade from version 96");
        let limits = db.instance_settings().expect("settings").limits;
        assert_eq!(
            limits,
            RateLimits {
                token_burst: RateLimits::DEFAULT_TOKEN_BURST,
                token_per_second: 7,
                account_burst: RateLimits::DEFAULT_ACCOUNT_BURST,
                account_per_second: RateLimits::DEFAULT_ACCOUNT_PER_SECOND,
                ip_per_minute: 100,
            }
        );
    }

    #[test]
    fn verify_session_should_stamp_only_that_session() {
        let (_dir, db, account) = open();
        let checked = session_aged(&db, &account, 0);
        let other = session_aged(&db, &account, 0);
        let now = Utc::now().timestamp();
        assert!(db.verify_session(&checked).expect("verify"));
        assert!(db.session_is_fresh(&checked, now).expect("read"));
        assert!(!db.session_is_fresh(&other, now).expect("read"));
        assert!(!db.verify_session("no such session").expect("verify"));
    }
}

#[cfg(test)]
mod device_tests {
    use super::*;
    use crate::auth::new_api_token_record;
    use crate::models::{BoardAccess, DeviceGrantRow};

    /// Returns a pending request from `network`, numbered `n` for its codes.
    fn request(n: usize, network: &str, now: i64) -> DeviceAuthRow {
        DeviceAuthRow {
            device_code_hash: format!("hash-{n}"),
            user_code: format!("CODE{n:04}"),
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
            client_network: Some(network.to_string()),
            role_id: None,
            requested_role: None,
            requested_boards: Vec::new(),
            requested_hours: None,
            reason: None,
            preset: None,
            grants: Vec::new(),
        }
    }

    #[test]
    fn create_device_auth_should_cap_pending_requests_across_every_network() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db =
            Db::connect(dir.path().join("devices.redb").to_str().expect("utf8")).expect("connect");
        let now = Utc::now().timestamp();
        let per_network = Db::MAX_PENDING_DEVICE_AUTHS_PER_NETWORK;
        let last = Db::MAX_PENDING_DEVICE_AUTHS - 1;
        let txn = db.db.begin_write().expect("write");
        for n in 0..last {
            let row = request(n, &format!("network-{}", n / per_network), now);
            write_one(&txn, DEVICE_AUTHS, &row.device_code_hash, &row).expect("request");
            txn_index_device_expiry(&txn, row.expires_at, &row.device_code_hash).expect("index");
        }
        txn.commit().expect("commit");
        let created = db
            .create_device_auth(&request(last, "the last network", now), now)
            .expect("create");
        assert!(matches!(created, DeviceAuthCreateOutcome::Created));
        let fresh = request(Db::MAX_PENDING_DEVICE_AUTHS, "a fresh network", now);
        assert!(matches!(
            db.create_device_auth(&fresh, now).expect("create"),
            DeviceAuthCreateOutcome::TooManyPending
        ));
    }

    #[test]
    fn create_device_auth_should_not_count_decided_or_expired_requests() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db =
            Db::connect(dir.path().join("devices.redb").to_str().expect("utf8")).expect("connect");
        let admin = db.create_user("admin").expect("admin");
        let now = Utc::now().timestamp();
        let per_network = Db::MAX_PENDING_DEVICE_AUTHS_PER_NETWORK;
        for n in 0..per_network {
            let created = db
                .create_device_auth(&request(n, "a network", now), now)
                .expect("create");
            assert!(matches!(created, DeviceAuthCreateOutcome::Created));
        }
        let sixth = request(per_network, "a network", now);
        assert!(matches!(
            db.create_device_auth(&sixth, now).expect("create"),
            DeviceAuthCreateOutcome::TooManyPending
        ));

        assert!(
            db.decide_device_auth(&admin, &request(0, "", now).user_code, None, now)
                .expect("deny")
        );
        assert!(matches!(
            db.create_device_auth(&sixth, now).expect("create"),
            DeviceAuthCreateOutcome::Created
        ));

        let later = now + Db::DEVICE_CODE_TTL_SECONDS + 1;
        for n in 0..per_network {
            let created = db
                .create_device_auth(&request(100 + n, "a network", later), later)
                .expect("create");
            assert!(
                matches!(created, DeviceAuthCreateOutcome::Created),
                "request {n}: an expired request holds no place"
            );
        }
    }

    #[test]
    fn version_twenty_two_file_should_index_its_device_requests_by_expiry() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("devices.redb");
        let path = path.to_str().expect("utf8");
        let now = Utc::now().timestamp();
        let per_network = Db::MAX_PENDING_DEVICE_AUTHS_PER_NETWORK;
        {
            let db = Db::connect(path).expect("connect");
            let txn = db.db.begin_write().expect("write");
            for n in 0..per_network {
                let row = request(n, "a network", now);
                write_one(&txn, DEVICE_AUTHS, &row.device_code_hash, &row).expect("request");
            }
            txn.commit().expect("commit");
        }
        {
            let raw = Database::create(path).expect("raw open");
            let txn = raw.begin_write().expect("write");
            txn.delete_multimap_table(DEVICES_BY_EXPIRY).expect("drop");
            txn.open_table(META)
                .expect("meta")
                .insert(SCHEMA_VERSION_KEY, 22u64)
                .expect("stamp");
            txn.commit().expect("commit");
        }

        let db = Db::connect(path).expect("open version-22 file");

        let refused = db
            .create_device_auth(&request(per_network, "a network", now), now)
            .expect("create");
        assert!(matches!(refused, DeviceAuthCreateOutcome::TooManyPending));
    }

    #[test]
    fn decide_device_auth_should_store_the_permissions_of_the_granted_scope() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db =
            Db::connect(dir.path().join("devices.redb").to_str().expect("utf8")).expect("connect");
        let admin = db.create_user("admin").expect("admin");
        let now = Utc::now().timestamp();
        let asked = DeviceAuthRow {
            scope: AuthScope::Admin,
            permissions: AuthScope::Admin.permissions(),
            ..request(0, "a network", now)
        };
        assert!(matches!(
            db.create_device_auth(&asked, now).expect("create"),
            DeviceAuthCreateOutcome::Created
        ));
        let grant = DeviceGrant {
            scope: AuthScope::Read,
            permissions: AuthScope::Read.permissions(),
            boards: BoardAccess::All,
            expires_at: None,
            role_id: None,
            grants: Vec::new(),
        };
        assert!(
            db.decide_device_auth(&admin, &asked.user_code, Some(&grant), now)
                .expect("approve")
        );
        let stored: DeviceAuthRow = read_one(&db.db, DEVICE_AUTHS, &asked.device_code_hash)
            .expect("read")
            .expect("request");
        assert!(stored.scope == AuthScope::Read);
        assert!(stored.permissions == AuthScope::Read.permissions());
        assert!(stored.boards == BoardAccess::All);
    }

    #[test]
    fn decide_device_auth_should_store_each_grant_approval_and_refuse_a_miscounted_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db =
            Db::connect(dir.path().join("devices.redb").to_str().expect("utf8")).expect("connect");
        let admin = db.create_user("admin").expect("admin");
        let now = Utc::now().timestamp();
        let grant_row = |name: &str| DeviceGrantRow {
            name: name.to_string(),
            scope: AuthScope::Work,
            permissions: AuthScope::Work.permissions(),
            requested_role: None,
            role_id: None,
        };

        // Store a request of two grants
        let asked = DeviceAuthRow {
            grants: vec![grant_row("one"), grant_row("two")],
            ..request(0, "a network", now)
        };
        assert!(matches!(
            db.create_device_auth(&asked, now).expect("create"),
            DeviceAuthCreateOutcome::Created
        ));
        let approval = |role: Option<&str>| DeviceGrantApproval {
            permissions: AuthScope::Read.permissions(),
            role_id: role.map(str::to_string),
        };
        let mut grant = DeviceGrant {
            scope: AuthScope::Read,
            permissions: AuthScope::Read.permissions(),
            boards: BoardAccess::All,
            expires_at: None,
            role_id: None,
            grants: vec![approval(None)],
        };

        // One approval for two grants is refused and the request stays pending
        db.decide_device_auth(&admin, &asked.user_code, Some(&grant), now)
            .expect_err("one approval for two grants");
        let pending: DeviceAuthRow = read_one(&db.db, DEVICE_AUTHS, &asked.device_code_hash)
            .expect("read")
            .expect("request");
        assert!(pending.status == DeviceAuthStatus::Pending);

        // One approval per grant lands on its own grant row
        grant.grants = vec![approval(Some("role-a")), approval(None)];
        assert!(
            db.decide_device_auth(&admin, &asked.user_code, Some(&grant), now)
                .expect("approve")
        );
        let stored: DeviceAuthRow = read_one(&db.db, DEVICE_AUTHS, &asked.device_code_hash)
            .expect("read")
            .expect("request");
        let ids: Vec<_> = stored
            .grants
            .iter()
            .map(|grant| grant.role_id.as_deref())
            .collect();
        assert_eq!(ids, [Some("role-a"), None]);
        assert!(
            stored
                .grants
                .iter()
                .all(|grant| grant.scope == AuthScope::Read)
        );
        assert!(
            stored
                .grants
                .iter()
                .all(|grant| grant.permissions == AuthScope::Read.permissions())
        );
    }

    #[test]
    fn create_device_auth_should_drop_the_index_entry_of_a_request_past_its_retention() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db =
            Db::connect(dir.path().join("devices.redb").to_str().expect("utf8")).expect("connect");
        let admin = db.create_user("admin").expect("admin");
        let now = Utc::now().timestamp();
        let approved = request(0, "a network", now);
        assert!(matches!(
            db.create_device_auth(&approved, now).expect("create"),
            DeviceAuthCreateOutcome::Created
        ));
        let grant = DeviceGrant {
            scope: AuthScope::Read,
            permissions: AuthScope::Read.permissions(),
            boards: BoardAccess::All,
            expires_at: None,
            role_id: None,
            grants: Vec::new(),
        };
        assert!(
            db.decide_device_auth(&admin, &approved.user_code, Some(&grant), now)
                .expect("approve")
        );
        let indexed = txn_mmap_get(
            &db.db.begin_write().expect("write"),
            DEVICES_BY_ACCOUNT,
            admin.as_str(),
        )
        .expect("index");
        assert_eq!(indexed.len(), 1);

        let later = now + Db::DEVICE_CODE_TTL_SECONDS + Db::DEVICE_AUTH_RETENTION_SECONDS + 1;
        let next = request(1, "a network", later);
        assert!(matches!(
            db.create_device_auth(&next, later).expect("create"),
            DeviceAuthCreateOutcome::Created
        ));
        let indexed = txn_mmap_get(
            &db.db.begin_write().expect("write"),
            DEVICES_BY_ACCOUNT,
            admin.as_str(),
        )
        .expect("index");
        assert!(indexed.is_empty(), "{indexed:?}");
    }

    #[test]
    fn poll_device_auth_should_keep_an_approved_request_and_its_poll_time_at_the_token_cap() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db =
            Db::connect(dir.path().join("devices.redb").to_str().expect("utf8")).expect("connect");
        let admin = db.create_user("admin").expect("admin");
        for n in 0..MAX_API_TOKENS_PER_ACCOUNT {
            let (record, _) = new_api_token_record(&admin, &format!("t{n}"), AuthScope::Read, None);
            db.create_api_token(&record).expect("token");
        }
        let now = Utc::now().timestamp();
        let approved = DeviceAuthRow {
            status: DeviceAuthStatus::Approved,
            account_id: Some(admin.as_str().to_string()),
            ..request(0, "a network", now)
        };
        let txn = db.db.begin_write().expect("write");
        write_one(&txn, DEVICE_AUTHS, &approved.device_code_hash, &approved).expect("request");
        txn.commit().expect("commit");
        let mint = |row: &DeviceAuthRow| {
            vec![new_api_token_record(&admin, &row.client_name, row.scope, None).0]
        };

        let poll = db
            .poll_device_auth(&approved.device_code_hash, now, mint)
            .expect("poll");
        assert!(matches!(poll, DevicePoll::TooManyTokens(_)), "{poll:?}");
        let stored: DeviceAuthRow = read_one(&db.db, DEVICE_AUTHS, &approved.device_code_hash)
            .expect("read")
            .expect("request");
        assert_eq!(stored.status, DeviceAuthStatus::Approved);
        assert_eq!(stored.last_poll_at, Some(now));
        let again = db
            .poll_device_auth(&approved.device_code_hash, now, mint)
            .expect("poll");
        assert!(matches!(again, DevicePoll::SlowDown), "{again:?}");
    }

    /// Stores request `n` of `grants` as approved by `admin` and returns it.
    fn store_approved_grants(
        db: &Db,
        admin: &AccountId,
        n: usize,
        grants: Vec<DeviceGrantRow>,
        now: i64,
    ) -> DeviceAuthRow {
        let approved = DeviceAuthRow {
            status: DeviceAuthStatus::Approved,
            account_id: Some(admin.as_str().to_string()),
            grants,
            ..request(n, "a network", now)
        };
        let txn = db.db.begin_write().expect("write");
        write_one(&txn, DEVICE_AUTHS, &approved.device_code_hash, &approved).expect("request");
        txn.commit().expect("commit");
        approved
    }

    fn grant_of(name: &str, role: Option<&AgentRoleRow>) -> DeviceGrantRow {
        DeviceGrantRow {
            name: name.to_string(),
            scope: AuthScope::Read,
            permissions: AuthScope::Read.permissions(),
            requested_role: None,
            role_id: role.map(|role| role.id.clone()),
        }
    }

    /// Mints one read token per grant of `row`, named by the grant.
    fn mint_per_grant(admin: &AccountId, row: &DeviceAuthRow) -> Vec<ApiTokenRecord> {
        row.grants
            .iter()
            .map(|grant| new_api_token_record(admin, &grant.name, grant.scope, None).0)
            .collect()
    }

    fn role_issued(db: &Db, role: &AgentRoleRow) -> u64 {
        read_one::<AgentRoleRow>(&db.db, AGENT_ROLES, &role.id)
            .expect("read")
            .expect("role")
            .issued
    }

    #[test]
    fn device_poll_should_keep_a_grant_request_whole() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db =
            Db::connect(dir.path().join("devices.redb").to_str().expect("utf8")).expect("connect");

        // Hold one token fewer than the cap
        let admin = db.create_user("admin").expect("admin");
        let role = db
            .create_agent_role(admin.as_str(), "scout", AuthScope::Read.permissions())
            .expect("role");
        for n in 0..MAX_API_TOKENS_PER_ACCOUNT - 1 {
            let (record, _) = new_api_token_record(&admin, &format!("t{n}"), AuthScope::Read, None);
            db.create_api_token(&record).expect("token");
        }
        let now = Utc::now().timestamp();

        // Two grants would take the account one past the cap
        let over = store_approved_grants(
            &db,
            &admin,
            0,
            vec![grant_of("one", Some(&role)), grant_of("two", None)],
            now,
        );
        let poll = db
            .poll_device_auth(&over.device_code_hash, now, |row| {
                mint_per_grant(&admin, row)
            })
            .expect("poll");
        assert!(matches!(poll, DevicePoll::TooManyTokens(_)), "{poll:?}");

        // Nothing was stored, no role counted an issue and the request stays approved
        let held = db.list_account_api_tokens(&admin).expect("tokens").len();
        assert_eq!(held, MAX_API_TOKENS_PER_ACCOUNT - 1);
        assert_eq!(role_issued(&db, &role), 0);
        let stored: DeviceAuthRow = read_one(&db.db, DEVICE_AUTHS, &over.device_code_hash)
            .expect("read")
            .expect("request");
        assert_eq!(stored.status, DeviceAuthStatus::Approved);

        // A request of one grant fills the cap exactly and is issued
        let fits = store_approved_grants(&db, &admin, 1, vec![grant_of("one", Some(&role))], now);
        let poll = db
            .poll_device_auth(&fits.device_code_hash, now, |row| {
                mint_per_grant(&admin, row)
            })
            .expect("poll");
        assert!(
            matches!(&poll, DevicePoll::Issued(records) if records.len() == 1),
            "{poll:?}"
        );
        assert_eq!(role_issued(&db, &role), 1);
    }

    #[test]
    fn device_poll_should_deny_a_grant_request_whose_role_is_gone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db =
            Db::connect(dir.path().join("devices.redb").to_str().expect("utf8")).expect("connect");

        // Approve two grants, then delete the role of the second
        let admin = db.create_user("admin").expect("admin");
        let kept = db
            .create_agent_role(admin.as_str(), "kept", AuthScope::Read.permissions())
            .expect("role");
        let gone = db
            .create_agent_role(admin.as_str(), "gone", AuthScope::Read.permissions())
            .expect("role");
        let now = Utc::now().timestamp();
        let row = store_approved_grants(
            &db,
            &admin,
            0,
            vec![grant_of("one", Some(&kept)), grant_of("two", Some(&gone))],
            now,
        );
        db.delete_agent_role(admin.as_str(), &gone.id)
            .expect("delete");

        // The poll is denied and writes no token and no role count
        let poll = db
            .poll_device_auth(&row.device_code_hash, now, |row| {
                mint_per_grant(&admin, row)
            })
            .expect("poll");

        assert!(matches!(poll, DevicePoll::Denied), "{poll:?}");
        assert!(
            db.list_account_api_tokens(&admin)
                .expect("tokens")
                .is_empty()
        );
        assert_eq!(role_issued(&db, &kept), 0);
        let stored: DeviceAuthRow = read_one(&db.db, DEVICE_AUTHS, &row.device_code_hash)
            .expect("read")
            .expect("request");
        assert_eq!(stored.status, DeviceAuthStatus::Denied);
    }

    #[test]
    fn device_poll_should_count_each_grant_that_shares_a_role() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db =
            Db::connect(dir.path().join("devices.redb").to_str().expect("utf8")).expect("connect");

        // Approve three grants, two of them as one role
        let admin = db.create_user("admin").expect("admin");
        let role = db
            .create_agent_role(admin.as_str(), "scout", AuthScope::Read.permissions())
            .expect("role");
        let now = Utc::now().timestamp();
        let row = store_approved_grants(
            &db,
            &admin,
            0,
            vec![
                grant_of("one", Some(&role)),
                grant_of("two", None),
                grant_of("three", Some(&role)),
            ],
            now,
        );

        let poll = db
            .poll_device_auth(&row.device_code_hash, now, |row| {
                mint_per_grant(&admin, row)
            })
            .expect("poll");

        // Each grant of the role counts an issue and takes the next label
        let DevicePoll::Issued(records) = &poll else {
            panic!("issued: {poll:?}");
        };
        let labels: Vec<_> = records
            .iter()
            .map(|record| record.stamp.label.as_deref())
            .collect();
        assert_eq!(labels, [Some("agent-1"), None, Some("agent-2")]);
        assert_eq!(role_issued(&db, &role), 2);
        assert_eq!(db.list_account_api_tokens(&admin).expect("tokens").len(), 3);
    }
}

#[cfg(test)]
mod token_index_tests {
    use sha2::{Digest, Sha256};

    use super::*;
    use crate::auth::new_api_token_record;
    use crate::models::BoardAccess;

    fn open() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db =
            Db::connect(dir.path().join("tokens.redb").to_str().expect("utf8")).expect("connect");
        (dir, db)
    }

    fn indexed_hashes(db: &Db) -> Vec<String> {
        let txn = db.db.begin_read().expect("read");
        let tbl = txn.open_table(TOKEN_IDS_BY_HASH).expect("table");
        tbl.iter()
            .expect("iter")
            .map(|item| item.expect("entry").0.value().to_owned())
            .collect()
    }

    fn legacy_record(account: &AccountId, raw: &str) -> ApiTokenRecord {
        let salt = [7u8; 16];
        let mut hasher = Sha256::new();
        hasher.update(salt);
        hasher.update(raw.as_bytes());
        let (keyed, _) = new_api_token_record(account, "old", AuthScope::Work, None);
        ApiTokenRecord {
            token_hash: format!("{:x}", hasher.finalize()),
            salt: "07".repeat(16),
            last4: api_token_last4(raw),
            ..keyed
        }
    }

    fn request(code: &str, key: &str, now: i64) -> DeviceAuthRow {
        DeviceAuthRow {
            device_code_hash: key.to_string(),
            user_code: code.to_string(),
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
        }
    }

    #[test]
    fn find_api_token_should_find_a_token_by_its_hash_and_reject_a_wrong_one() {
        let (_dir, db) = open();
        let admin = db.create_user("admin").expect("admin");
        let (record, raw) = new_api_token_record(&admin, "agent", AuthScope::Read, None);
        let (other, other_raw) = new_api_token_record(&admin, "other", AuthScope::Read, None);
        db.create_api_token(&record).expect("token");
        db.create_api_token(&other).expect("token");

        let found = db.find_api_token(&raw).expect("find").expect("token");
        assert_eq!(found.id, record.id);
        assert_eq!(
            db.find_api_token(&other_raw)
                .expect("find")
                .expect("token")
                .id,
            other.id
        );
        assert!(db.find_api_token("pomb_wrong").expect("find").is_none());
        let same_tail = format!("pomb_wrong{}", record.last4);
        assert!(db.find_api_token(&same_tail).expect("find").is_none());
        assert!(indexed_hashes(&db).contains(&api_token_digest(&raw)));
    }

    #[test]
    fn find_api_token_should_keep_an_old_format_token_working_after_the_upgrade() {
        let (dir, db) = open();
        let admin = db.create_user("admin").expect("admin");
        let raw = "pomb_0123456789abcdefghijklmnopqrstuvwxyzABCDEFG";
        let old = legacy_record(&admin, raw);
        let path = dir.path().join("tokens.redb");
        drop(db);
        {
            let raw_db = Store::new(Database::create(&path).expect("raw open"));
            let txn = raw_db.begin_write().expect("write");
            write_one(&txn, API_TOKENS, &old.id, &old).expect("row");
            txn.open_table(META)
                .expect("meta")
                .insert(SCHEMA_VERSION_KEY, 21)
                .expect("stamp");
            txn.commit().expect("commit");
        }

        let db = Db::connect(path.to_str().expect("utf8")).expect("upgrade");
        assert!(indexed_hashes(&db).is_empty());
        assert!(db.find_api_token("pomb_wrongDEFG").expect("find").is_none());
        let found = db.find_api_token(raw).expect("find").expect("old token");
        assert_eq!(found.id, old.id);
        assert!(found.salt.is_empty());
        assert_eq!(indexed_hashes(&db), [api_token_digest(raw)]);
        assert!(
            mmap_get(&db.db, SALTED_TOKENS_BY_LAST4, "DEFG")
                .expect("index")
                .is_empty()
        );
        let again = db.find_api_token(raw).expect("find").expect("keyed token");
        assert_eq!(again.id, old.id);
        assert_eq!(again.scope, AuthScope::Work);
        assert!(db.find_api_token("pomb_wrongDEFG").expect("find").is_none());
    }

    #[test]
    fn is_suspended_token_should_find_a_suspended_token_by_its_hash() {
        let (_dir, db) = open();
        db.create_user("admin").expect("admin");
        let member = db.create_user("bob").expect("member");
        let (record, raw) = new_api_token_record(&member, "agent", AuthScope::Read, None);
        db.create_api_token(&record).expect("token");
        assert!(!db.is_suspended_token(&raw).expect("read"));

        db.apply_account_action(member.as_str(), AccountAction::Suspend)
            .expect("suspend");
        assert!(db.is_suspended_token(&raw).expect("read"));
        assert!(!db.is_suspended_token("pomb_wrong").expect("read"));
        assert!(db.find_api_token(&raw).expect("find").is_none());
    }

    #[test]
    fn create_token_should_refuse_a_suspended_tokens_name() {
        let (_dir, db) = open();
        let account = AccountId::ownerless();
        let (held, _) = new_api_token_record(&account, "lead", AuthScope::Work, None);
        db.create_api_token(&held).expect("token");
        let txn = db.db.begin_write().expect("write txn");
        move_row_to(&txn, API_TOKENS, &held.id, SUSPENDED_TOKENS, &held.id).expect("suspend");
        txn.commit().expect("commit");
        let (again, _) = new_api_token_record(&account, "Lead", AuthScope::Work, None);
        let refused = db.create_api_token(&again).expect_err("name held");
        assert!(
            refused.downcast_ref::<TokenNameTaken>().is_some(),
            "{refused}"
        );
    }

    #[test]
    fn unsuspending_should_move_a_suspended_token_back_under_the_same_index_entry() {
        let (_dir, db) = open();
        db.create_user("admin").expect("admin");
        let member = db.create_user("bob").expect("member");
        let (record, raw) = new_api_token_record(&member, "agent", AuthScope::Read, None);
        db.create_api_token(&record).expect("token");

        db.apply_account_action(member.as_str(), AccountAction::Suspend)
            .expect("suspend");
        assert!(db.find_api_token(&raw).expect("find").is_none());
        assert_eq!(indexed_hashes(&db), [api_token_digest(&raw)]);

        db.apply_account_action(member.as_str(), AccountAction::Unsuspend)
            .expect("unsuspend");
        let found = db
            .find_api_token(&raw)
            .expect("find")
            .expect("token works again");
        assert_eq!(found.id, record.id);
        assert!(!db.is_suspended_token(&raw).expect("read"));
        assert_eq!(indexed_hashes(&db), [api_token_digest(&raw)]);
        assert_eq!(db.list_account_api_tokens(&member).expect("list").len(), 1);
    }

    #[test]
    fn is_suspended_token_should_rekey_a_suspended_old_format_token() {
        let (dir, db) = open();
        db.create_user("admin").expect("admin");
        let member = db.create_user("bob").expect("member");
        let raw = "pomb_0123456789abcdefghijklmnopqrstuvwxyzABCDEFG";
        let old = legacy_record(&member, raw);
        let path = dir.path().join("tokens.redb");
        drop(db);
        {
            let raw_db = Store::new(Database::create(&path).expect("raw open"));
            let txn = raw_db.begin_write().expect("write");
            write_one(&txn, SUSPENDED_TOKENS, &old.id, &old).expect("row");
            mmap_insert(&txn, TOKENS_BY_ACCOUNT, &old.account_id, &old.id).expect("account");
            mmap_insert(&txn, SALTED_TOKENS_BY_LAST4, &old.last4, &old.id).expect("last4");
            txn.commit().expect("commit");
        }

        let db = Db::connect(path.to_str().expect("utf8")).expect("reopen");
        assert!(db.is_suspended_token(raw).expect("read"));
        assert!(
            mmap_get(&db.db, SALTED_TOKENS_BY_LAST4, "DEFG")
                .expect("index")
                .is_empty()
        );
        assert_eq!(indexed_hashes(&db), [api_token_digest(raw)]);
        assert!(db.is_suspended_token(raw).expect("read"));
        assert!(db.find_api_token(raw).expect("find").is_none());
    }

    #[test]
    fn list_account_api_tokens_should_leave_out_the_tokens_of_other_accounts() {
        let (_dir, db) = open();
        let admin = db.create_user("admin").expect("admin");
        let member = db.create_user("bob").expect("member");
        let (mine, _) = new_api_token_record(&admin, "mine", AuthScope::Read, None);
        let (theirs, _) = new_api_token_record(&member, "theirs", AuthScope::Read, None);
        db.create_api_token(&mine).expect("token");
        db.create_api_token(&theirs).expect("token");

        let listed = db.list_account_api_tokens(&admin).expect("list");
        assert_eq!(
            listed
                .iter()
                .map(|token| token.id.as_str())
                .collect::<Vec<_>>(),
            [mine.id.as_str()]
        );
        let listed = db.list_account_api_tokens(&member).expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, theirs.id);
    }

    const NAME_NOW: i64 = 1_800_000_000;

    #[must_use]
    fn name_holders(db: &Db, account: &AccountId, name: &str) -> Vec<String> {
        let key = token_name_key(account.as_str(), name);
        let mut holders = mmap_get(&db.db, TOKEN_IDS_BY_NAME, &key).expect("holders");
        holders.sort();
        holders
    }

    #[must_use]
    fn child_of(parent: &ApiTokenRecord, name: &str) -> ApiTokenRecord {
        let (mut child, _) = new_api_token_record(
            &AccountId::new(&parent.account_id),
            name,
            AuthScope::Read,
            None,
        );
        child.parent_id = Some(parent.id.clone());
        child
    }

    #[test]
    fn a_token_name_should_be_found_through_its_index() {
        let (_dir, db) = open();
        let admin = db.create_user("admin").expect("admin");
        let (record, _) = new_api_token_record(&admin, "Agent", AuthScope::Read, None);

        // Create indexes the name in lower case
        db.create_api_token(&record).expect("token");
        assert_eq!(name_holders(&db, &admin, "agent"), [record.id.as_str()]);

        // A rename moves the entry
        let edit = TokenEdit {
            name: Some("Renamed".to_string()),
        };
        db.edit_api_token(&admin, &record.id, edit)
            .expect("edit")
            .expect("token");
        assert!(name_holders(&db, &admin, "agent").is_empty());
        assert_eq!(name_holders(&db, &admin, "renamed"), [record.id.as_str()]);

        // A delete drops the entry
        assert!(db.delete_api_token(&admin, &record.id).expect("delete"));
        assert!(name_holders(&db, &admin, "renamed").is_empty());
    }

    #[test]
    fn a_renamed_token_should_refuse_a_name_another_token_holds_whatever_the_letter_case() {
        let (_dir, db) = open();
        let admin = db.create_user("admin").expect("admin");
        let (first, _) = new_api_token_record(&admin, "first", AuthScope::Read, None);
        let (second, _) = new_api_token_record(&admin, "second", AuthScope::Read, None);
        db.create_api_token(&first).expect("token");
        db.create_api_token(&second).expect("token");

        // Another letter case of a held name is refused and changes nothing
        let edit = TokenEdit {
            name: Some("FIRST".to_string()),
        };
        let refused = db
            .edit_api_token(&admin, &second.id, edit)
            .expect_err("name taken");
        assert!(refused.downcast_ref::<TokenNameTaken>().is_some());
        assert_eq!(name_holders(&db, &admin, "second"), [second.id.as_str()]);

        // A token may change the letter case of its own name
        let edit = TokenEdit {
            name: Some("First".to_string()),
        };
        let same = db.edit_api_token(&admin, &first.id, edit).expect("edit");
        assert_eq!(same.map(|token| token.name), Some("First".to_string()));
        assert_eq!(name_holders(&db, &admin, "first"), [first.id.as_str()]);
    }

    #[test]
    fn reindexing_should_rebuild_the_name_index_from_live_and_suspended_tokens() {
        let (_dir, db) = open();
        let admin = db.create_user("admin").expect("admin");

        // One live and one suspended token
        let (live, _) = new_api_token_record(&admin, "Live", AuthScope::Read, None);
        let (suspended, _) = new_api_token_record(&admin, "Held", AuthScope::Read, None);
        db.create_api_token(&live).expect("token");
        db.create_api_token(&suspended).expect("token");
        let txn = db.db.begin_write().expect("write");
        move_row_to(
            &txn,
            API_TOKENS,
            &suspended.id,
            SUSPENDED_TOKENS,
            &suspended.id,
        )
        .expect("suspend");

        // A stale entry, then the rebuild
        mmap_insert(&txn, TOKEN_IDS_BY_NAME, "stale|name", "gone").expect("stale");
        txn_reindex_token_names(&txn).expect("reindex");
        txn.commit().expect("commit");

        // The pass keeps live and suspended tokens and drops entries no token backs
        assert_eq!(name_holders(&db, &admin, "live"), [live.id.as_str()]);
        assert_eq!(name_holders(&db, &admin, "held"), [suspended.id.as_str()]);
        let txn = db.db.begin_read().expect("read");
        let index = txn.open_multimap_table(TOKEN_IDS_BY_NAME).expect("table");
        assert_eq!(index.len().expect("len"), 2);
    }

    #[test]
    fn upgrading_from_schema_112_should_index_the_names_of_existing_tokens() {
        let (dir, db) = open();
        let admin = db.create_user("admin").expect("admin");
        let (record, _) = new_api_token_record(&admin, "Agent", AuthScope::Read, None);
        db.create_api_token(&record).expect("token");
        let path = dir.path().join("tokens.redb");
        drop(db);

        // Strip the index and stamp the file as version 112
        {
            let raw_db = Database::create(&path).expect("raw open");
            let txn = raw_db.begin_write().expect("write");
            txn.delete_multimap_table(TOKEN_IDS_BY_NAME)
                .expect("clear the index");
            txn.open_table(META)
                .expect("meta")
                .insert(SCHEMA_VERSION_KEY, 112)
                .expect("stamp");
            txn.commit().expect("commit");
        }

        // The upgrade indexes the name again
        let db = Db::connect(path.to_str().expect("utf8")).expect("upgrade");
        assert_eq!(name_holders(&db, &admin, "agent"), [record.id.as_str()]);
    }

    #[test]
    fn a_name_two_tokens_hold_should_stay_held_after_one_is_deleted() {
        let (_dir, db) = open();
        let admin = db.create_user("admin").expect("admin");

        // Two tokens that share a name, as device approvals can make
        let (parent, _) = new_api_token_record(&admin, "lead", AuthScope::Provision, None);
        let (first, _) = new_api_token_record(&admin, "agentctl", AuthScope::Read, None);
        let (second, _) = new_api_token_record(&admin, "AgentCtl", AuthScope::Read, None);
        db.create_api_token(&parent).expect("token");
        let txn = db.db.begin_write().expect("write");
        txn_store_token(&txn, &first).expect("first");
        txn_store_token(&txn, &second).expect("second");
        txn.commit().expect("commit");

        // Deleting one leaves the other holding the name
        assert!(db.delete_api_token(&admin, &second.id).expect("delete"));
        assert_eq!(name_holders(&db, &admin, "agentctl"), [first.id.as_str()]);

        // A child mint of the name is still refused
        let minted = db
            .create_child_api_token(child_of(&parent, "agentctl"), Hours::DEFAULT, NAME_NOW)
            .expect("create");
        assert_eq!(minted.map(|_| ()), Err(ChildTokenRefusal::NameTaken));
    }

    #[test]
    fn an_expired_issued_token_should_free_its_name_for_a_new_child() {
        let (_dir, db) = open();
        let admin = db.create_user("admin").expect("admin");
        let (parent, _) = new_api_token_record(&admin, "lead", AuthScope::Provision, None);
        db.create_api_token(&parent).expect("token");

        // A child that expired two hours ago
        let now = NAME_NOW;
        let stale = child_of(&parent, "Worker");
        let stale_id = stale.id.clone();
        let past = now - 2 * SECONDS_PER_HOUR;
        let stored = db.create_child_api_token(stale, Hours::DEFAULT, past);
        assert!(stored.expect("create").is_ok());

        // A mint of the name removes the expired holder and succeeds
        let fresh = child_of(&parent, "worker");
        let fresh_id = fresh.id.clone();
        let stored = db.create_child_api_token(fresh, Hours::DEFAULT, now);
        assert!(stored.expect("create").is_ok());

        // Only the new token holds the name and the old one is gone
        assert_eq!(name_holders(&db, &admin, "worker"), [fresh_id.as_str()]);
        let ids: Vec<String> = db
            .list_account_api_tokens(&admin)
            .expect("list")
            .into_iter()
            .map(|token| token.id)
            .collect();
        assert!(!ids.contains(&stale_id));
        assert!(ids.contains(&fresh_id));
    }

    #[test]
    fn a_suspended_expired_issued_token_should_free_its_name_for_a_new_child() {
        let (_dir, db) = open();
        let admin = db.create_user("admin").expect("admin");
        let (parent, _) = new_api_token_record(&admin, "lead", AuthScope::Provision, None);
        db.create_api_token(&parent).expect("token");

        // A child that expired two hours ago, then suspended
        let stale = child_of(&parent, "worker");
        let stale_id = stale.id.clone();
        let past = NAME_NOW - 2 * SECONDS_PER_HOUR;
        let stored = db.create_child_api_token(stale, Hours::DEFAULT, past);
        assert!(stored.expect("create").is_ok());
        let txn = db.db.begin_write().expect("write");
        move_row_to(&txn, API_TOKENS, &stale_id, SUSPENDED_TOKENS, &stale_id).expect("suspend");
        txn.commit().expect("commit");

        // A mint of the name succeeds and takes it
        let fresh = child_of(&parent, "worker");
        let fresh_id = fresh.id.clone();
        let stored = db.create_child_api_token(fresh, Hours::DEFAULT, NAME_NOW);
        assert!(stored.expect("create").is_ok());
        assert_eq!(name_holders(&db, &admin, "worker"), [fresh_id.as_str()]);
    }

    #[test]
    fn an_expired_root_token_should_keep_its_name_against_a_child_mint() {
        let (_dir, db) = open();
        let admin = db.create_user("admin").expect("admin");
        let (parent, _) = new_api_token_record(&admin, "lead", AuthScope::Provision, None);

        // A root token that expired a second ago
        let (lapsed, _) =
            new_api_token_record(&admin, "lapsed", AuthScope::Read, Some(NAME_NOW - 1));
        db.create_api_token(&parent).expect("token");
        db.create_api_token(&lapsed).expect("token");

        // The mint is refused, as only an expired issued token frees its name
        let minted = db
            .create_child_api_token(child_of(&parent, "Lapsed"), Hours::DEFAULT, NAME_NOW)
            .expect("create");
        assert_eq!(minted.map(|_| ()), Err(ChildTokenRefusal::NameTaken));

        // The root token stays
        assert_eq!(name_holders(&db, &admin, "lapsed"), [lapsed.id.as_str()]);
        let listed = db.list_account_api_tokens(&admin).expect("list");
        assert!(listed.iter().any(|token| token.id == lapsed.id));
    }

    #[test]
    fn a_live_token_should_keep_its_name_against_a_child_mint_whatever_the_letter_case() {
        let (_dir, db) = open();
        let admin = db.create_user("admin").expect("admin");
        let (parent, _) = new_api_token_record(&admin, "lead", AuthScope::Provision, None);
        db.create_api_token(&parent).expect("token");

        // A live child that holds a name
        let now = NAME_NOW;
        let held = child_of(&parent, "Worker");
        let held_id = held.id.clone();
        let stored = db.create_child_api_token(held, Hours::DEFAULT, now);
        assert!(stored.expect("create").is_ok());

        // Each letter case of a held name, and a root token's name, is refused
        for name in ["worker", "WORKER", "lead"] {
            let again = child_of(&parent, name);
            let refused = db.create_child_api_token(again, Hours::DEFAULT, now);
            assert_eq!(
                refused.expect("create").map(|_| ()),
                Err(ChildTokenRefusal::NameTaken),
                "{name}"
            );
        }

        // The holder is unchanged
        assert_eq!(name_holders(&db, &admin, "worker"), [held_id.as_str()]);
    }

    #[test]
    fn device_user_codes_should_be_looked_up_by_key() {
        let (_dir, db) = open();
        let admin = db.create_user("admin").expect("admin");
        let now = Utc::now().timestamp();
        for (code, key) in [("BCDFGHJK", "first"), ("LMNPQRST", "second")] {
            let created = db.create_device_auth(&request(code, key, now), now);
            assert!(matches!(created, Ok(DeviceAuthCreateOutcome::Created)));
        }
        assert_eq!(
            mmap_get(&db.db, DEVICES_BY_USER_CODE, "LMNPQRST").expect("index"),
            ["second"]
        );

        let pending = db.pending_device_auth("LMNPQRST", now).expect("find");
        assert_eq!(pending.expect("request").device_code_hash, "second");
        assert!(
            db.pending_device_auth("ZZZZZZZZ", now)
                .expect("find")
                .is_none()
        );
        assert!(db.device_code_known("BCDFGHJK", now).expect("known"));
        assert!(!db.device_code_known("ZZZZZZZZ", now).expect("known"));
        let expired = now + Db::DEVICE_CODE_TTL_SECONDS + 1;
        assert!(!db.device_code_known("BCDFGHJK", expired).expect("known"));
        assert!(
            db.pending_device_auth("BCDFGHJK", expired)
                .expect("find")
                .is_none()
        );

        let grant = DeviceGrant {
            scope: AuthScope::Read,
            permissions: AuthScope::Read.permissions(),
            boards: BoardAccess::All,
            expires_at: None,
            role_id: None,
            grants: Vec::new(),
        };
        assert!(
            db.decide_device_auth(&admin, "BCDFGHJK", Some(&grant), now)
                .expect("approve")
        );
        assert!(
            db.pending_device_auth("BCDFGHJK", now)
                .expect("find")
                .is_none()
        );
        assert!(db.device_code_known("BCDFGHJK", now).expect("known"));
        assert!(
            !db.decide_device_auth(&admin, "ZZZZZZZZ", None, now)
                .expect("decide")
        );
    }

    #[test]
    fn create_device_auth_should_drop_the_user_code_entry_of_a_stale_request() {
        let (_dir, db) = open();
        let now = Utc::now().timestamp();
        let created = db.create_device_auth(&request("BCDFGHJK", "old", now), now);
        assert!(matches!(created, Ok(DeviceAuthCreateOutcome::Created)));

        let later = now + Db::DEVICE_CODE_TTL_SECONDS + Db::DEVICE_AUTH_RETENTION_SECONDS + 1;
        let created = db.create_device_auth(&request("LMNPQRST", "new", later), later);
        assert!(matches!(created, Ok(DeviceAuthCreateOutcome::Created)));
        assert!(
            mmap_get(&db.db, DEVICES_BY_USER_CODE, "BCDFGHJK")
                .expect("index")
                .is_empty()
        );
        assert_eq!(
            mmap_get(&db.db, DEVICES_BY_USER_CODE, "LMNPQRST").expect("index"),
            ["new"]
        );
    }

    #[test]
    fn find_api_token_should_not_find_a_revoked_token() {
        let (_dir, db) = open();
        let admin = db.create_user("admin").expect("admin");
        let (record, raw) = new_api_token_record(&admin, "agent", AuthScope::Read, None);
        db.create_api_token(&record).expect("token");
        assert!(db.find_api_token(&raw).expect("find").is_some());

        assert!(db.delete_api_token(&admin, &record.id).expect("delete"));
        assert!(db.find_api_token(&raw).expect("find").is_none());
        assert!(indexed_hashes(&db).is_empty());
    }
}

#[cfg(test)]
mod storage_tests {
    use std::fs;

    use super::*;
    use crate::models::{BreakActivity, DiskLimits};

    #[test]
    fn reopening_should_shrink_a_file_over_the_limit_once_its_data_is_deleted() {
        const LIMIT_MIB: u32 = DiskLimits::MIN_DATABASE_MIB;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("compact.redb");
        let path = path.to_str().expect("utf8");
        let file_mib = || fs::metadata(path).expect("file").len() / MIB;
        let column = {
            let db = Db::connect(path).expect("db");
            db.create_user("admin").expect("admin");
            let member = db.create_user("bob").expect("member");
            let board = db.create_board(&member, "Bob").expect("board");
            let column = db.create_column(&board, "Todo", None).expect("column");
            let block = vec![7u8; 4 * MIB as usize];
            for fill in [true, false] {
                let txn = db.db.begin_write().expect("write");
                {
                    let mut table = txn.open_table(SETTINGS).expect("table");
                    for key in ["bulk0", "bulk1", "bulk2", "bulk3", "bulk4"] {
                        if fill {
                            table.insert(key, block.as_slice()).expect("insert");
                        } else {
                            table.remove(key).expect("remove");
                        }
                    }
                }
                txn.commit().expect("commit");
            }
            assert!(file_mib() >= u64::from(LIMIT_MIB), "{} MiB", file_mib());
            column
        };

        let db = Db::connect(path).expect("reopen");
        assert!(file_mib() < u64::from(LIMIT_MIB), "{} MiB", file_mib());
        let guard = DiskGuard::beside(&db);
        guard.apply(&DiskLimits {
            max_database_mib: Some(LIMIT_MIB),
            min_free_mib: DiskLimits::FLOOR_OFF_MIB,
            ..DiskLimits::default()
        });
        assert_eq!(guard.full(InstanceMode::Multi), None);
        db.create_task(&column, None, "After", 1, None)
            .expect("writes go on");
    }

    #[test]
    fn timer_stop_reason_should_be_capped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("reason.redb").to_str().expect("utf8")).expect("db");
        let account = db.create_user("admin").expect("admin");
        let reason = "r".repeat(1025);
        let entry = NewTimeEntry {
            task_id: None,
            started_at: "2020-01-02T10:00:00+00:00",
            minutes: 1,
            seconds: 60,
            note: "",
            kind: EntryKind::Pomodoro,
            interrupted: true,
            interrupt_reason: Some(&reason),
            labels: &[],
            created_by: "admin",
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
        let refused = db.create_entry_full(&account, entry).expect_err("too long");
        assert_eq!(refused.to_string(), "reason must be at most 1024 bytes");
    }

    #[test]
    fn update_settings_should_keep_stored_text_past_a_cap_and_refuse_new_text_past_it() {
        const OLD_DESCRIPTION_CHARS: usize = 300;
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("settings.redb").to_str().expect("utf8")).expect("db");
        let account = db.create_user("admin").expect("admin");
        let activity = BreakActivity {
            id: "act-old".to_string(),
            name: "Walk".to_string(),
            description: "d".repeat(OLD_DESCRIPTION_CHARS),
            daily_goal: 1,
            daily_limit: None,
        };
        let stored = Settings {
            break_activities: vec![activity.clone()],
            ..Settings::default()
        };
        let txn = db.db.begin_write().expect("write");
        write_one(&txn, ACCOUNT_SETTINGS, account.as_str(), &stored).expect("settings");
        txn.commit().expect("commit");

        let mut edited = db.settings(&account).expect("settings");
        edited.alarm_volume = 10;
        db.update_settings(&account, &edited)
            .expect("an unrelated save goes through");

        let mut grown = edited.clone();
        grown.break_activities.push(BreakActivity {
            id: "act-new".to_string(),
            ..activity
        });
        let refused = db
            .update_settings(&account, &grown)
            .expect_err("new text past the cap");
        assert_eq!(
            refused.to_string(),
            "break_activities.description must be at most 200 characters"
        );
    }
}

#[cfg(test)]
mod rename_label_tests {
    use super::rename_label;

    fn labels(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    #[test]
    fn rename_label_should_keep_the_order_and_drop_a_repeat() {
        let mut held = labels(&["a", "old", "b", "new"]);
        assert!(rename_label(&mut held, "old", "new"));
        assert_eq!(held, labels(&["a", "new", "b"]));
    }

    #[test]
    fn rename_label_should_change_nothing_when_the_label_is_absent() {
        let mut held = labels(&["a", "b"]);
        assert!(!rename_label(&mut held, "old", "new"));
        assert_eq!(held, labels(&["a", "b"]));
    }
}

#[cfg(test)]
mod row_write_tests {
    use super::*;

    #[test]
    fn stamp_if_should_choose_stamp_or_skip() {
        assert!(matches!(RowWrite::stamp_if(true), RowWrite::Stamp));
        assert!(matches!(RowWrite::stamp_if(false), RowWrite::Skip));
    }
}

#[cfg(test)]
mod owner_migration_tests {
    use super::*;
    use crate::models::OwnerHolder;

    fn claim(claimant: &str, expires_at: DateTime<Utc>) -> TaskClaim {
        TaskClaim {
            claimant: claimant.to_string(),
            expires_at: expires_at.to_rfc3339(),
        }
    }

    fn members(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_string()).collect()
    }

    #[test]
    fn owner_migration_prefers_live_claim_then_responsible_then_first_member() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let path = path.to_str().expect("utf8 path");
        let soon = Utc::now() + chrono::Duration::hours(1);
        let past = Utc::now() - chrono::Duration::hours(1);
        let human = |id: &str| OwnerHolder::Human { id: id.to_string() };
        let ids = {
            let db = Db::connect(path).expect("connect");
            let board = db
                .create_board(&AccountId::ownerless(), "Plans")
                .expect("board");
            let column = db.create_column(&board, "Todo", None).expect("column");
            let mut ids = Vec::new();
            for name in ["claimed", "expired", "session", "member", "none"] {
                ids.push(db.create_task(&column, None, name, 1, None).expect("task"));
            }
            let session = Responsible::Session {
                name: "coordinator".to_string(),
            };
            let rows: [(Option<TaskClaim>, Option<Responsible>, Vec<String>); 5] = [
                (
                    Some(claim("agent-a", soon)),
                    Some(Responsible::Member { id: "x".into() }),
                    members(&["m1"]),
                ),
                (
                    Some(claim("agent-b", past)),
                    Some(Responsible::Member { id: "x".into() }),
                    members(&["m1"]),
                ),
                (None, Some(session), members(&["m1"])),
                (None, None, members(&["m1", "m2"])),
                (None, None, Vec::new()),
            ];
            let mut stored_claims = HashMap::new();
            let mut stored_responsibles = HashMap::new();
            let mut stored_members = HashMap::new();
            for (id, (claim, responsible, member_ids)) in ids.iter().zip(rows) {
                mutate_task(&db.db, id, |row| {
                    row.owner = None;
                })
                .expect("mutate");
                stored_members.insert(id.clone(), member_ids);
                if let Some(claim) = claim {
                    stored_claims.insert(id.clone(), claim);
                }
                if let Some(responsible) = responsible {
                    stored_responsibles.insert(id.clone(), responsible);
                }
            }
            let txn = db.db.begin_write().expect("write txn");
            rewrite_rows(&txn, TASKS, |id, task| {
                let claim = stored_claims.get(id);
                let responsible = stored_responsibles.get(id);
                if let Some(claim) = claim {
                    let stamp = Utc::now().to_rfc3339();
                    let stored = serde_json::json!({
                        "claimant": claim.claimant, "role": null, "harness": null,
                        "model": null, "jj_workspace": null, "jj_change_id": null,
                        "session_id": null, "fence": 1, "started_at": stamp,
                        "heartbeat_at": stamp, "expires_at": claim.expires_at,
                    });
                    task.insert("claim".to_string(), stored);
                }
                if let Some(responsible) = responsible {
                    let stored = serde_json::to_value(responsible).expect("responsible json");
                    task.insert("responsible".to_string(), stored);
                }
                let Some(members) = stored_members.get(id) else {
                    return false;
                };
                task.insert("member_ids".to_string(), serde_json::json!(members));
                true
            })
            .expect("store claims, responsibles and members");
            txn.open_table(META)
                .expect("meta table")
                .insert(SCHEMA_VERSION_KEY, 73)
                .expect("stamp");
            txn.commit().expect("commit");
            ids
        };

        let db = Db::connect(path).expect("reconnect");

        let owners: Vec<Option<Owner>> = ids
            .iter()
            .map(|id| db.task(id).expect("read").expect("task").owner.clone())
            .collect();
        assert_eq!(
            owners[0],
            Some(Owner {
                holder: OwnerHolder::Agent {
                    token_id: None,
                    name: "agent-a".to_string(),
                },
                lease_expires_at: Some(soon.to_rfc3339()),
                role: None,
                since: None,
            })
        );
        let unleased = |holder| {
            Some(Owner {
                holder,
                lease_expires_at: None,
                role: None,
                since: None,
            })
        };
        assert_eq!(owners[1], unleased(human("x")));
        assert_eq!(
            owners[2],
            unleased(OwnerHolder::Agent {
                token_id: None,
                name: "coordinator".to_string(),
            })
        );
        assert_eq!(owners[3], unleased(human("m1")));
        assert_eq!(owners[4], None);
    }

    #[test]
    fn upgrade_should_watch_tasks_whose_old_members_held_the_board_owner() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let path = path.to_str().expect("utf8 path");

        // Store the old member lists on a file stamped before the step
        let (board, ids) = {
            let db = Db::connect(path).expect("connect");
            let owner = db.create_user("owner").expect("owner");
            let board = db.create_board(&owner, "Plans").expect("board");
            let column = db.create_column(&board, "Todo", None).expect("column");
            let mut ids = Vec::new();
            for name in [
                "owned",
                "other",
                "none",
                "binned owned",
                "binned other",
                "binned none",
            ] {
                ids.push(db.create_task(&column, None, name, 1, None).expect("task"));
            }
            for id in &ids[3..] {
                assert!(db.delete_task(id, Actor::SYSTEM).expect("bin"));
            }
            let held = [members(&[owner.as_str(), "z"]), members(&["z"]), Vec::new()];
            let stored: HashMap<String, Vec<String>> = ids
                .iter()
                .cloned()
                .zip(held.iter().cycle().cloned())
                .collect();
            let store = |task: &mut JsonObject| {
                let id = task.get("id").and_then(serde_json::Value::as_str);
                let Some(members) = id.and_then(|id| stored.get(id)) else {
                    return false;
                };
                let members = serde_json::json!(members);
                task.insert("member_ids".to_string(), members);
                task.insert("watched".to_string(), serde_json::Value::from(false));
                true
            };
            let txn = db.db.begin_write().expect("write txn");
            rewrite_rows(&txn, TASKS, |_, task| store(task)).expect("store live members");
            rewrite_rows(&txn, BIN, |_, bin| {
                bin.get_mut("task")
                    .and_then(serde_json::Value::as_object_mut)
                    .is_some_and(store)
            })
            .expect("store binned members");
            txn.open_table(META)
                .expect("meta table")
                .insert(SCHEMA_VERSION_KEY, 134)
                .expect("stamp");
            txn.commit().expect("commit");
            (board, ids)
        };

        // Upgrade by reconnecting
        let db = Db::connect(path).expect("reconnect");

        // Check that the owner's tasks are watched, in the board and in the bin
        let live: Vec<bool> = ids[..3]
            .iter()
            .map(|id| db.task(id).expect("read").expect("task").watched)
            .collect();
        assert_eq!(live, [true, false, false]);
        let binned = db.binned_tasks(&board).expect("bin");
        let watched_in_bin = |id: &String| {
            binned
                .iter()
                .find(|row| row.task.id == *id)
                .expect("binned row")
                .task
                .watched
        };
        let in_bin: Vec<bool> = ids[3..].iter().map(watched_in_bin).collect();
        assert_eq!(in_bin, [true, false, false]);
    }
}

#[cfg(test)]
mod mail_origin_upgrade_tests {
    use super::*;

    fn mail() -> Actor<'static> {
        Actor {
            name: EMAIL_ACTOR,
            token_name: None,
            kind: ActorKind::System,
            parent_token: None,
            stamp: None,
        }
    }

    #[test]
    fn upgrade_should_mark_tasks_the_mail_actor_created() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let path = path.to_str().expect("utf8 path");

        // Store five tasks with the histories they had before the flag existed
        let (board, ids) = {
            let db = Db::connect(path).expect("connect");
            let board = db
                .create_board(&AccountId::ownerless(), "Plans")
                .expect("board");
            let column = db.create_column(&board, "Todo", None).expect("column");
            let mut ids = Vec::new();
            for name in [
                "mailed",
                "by hand",
                "mail moved it",
                "binned mailed",
                "history lost",
            ] {
                ids.push(db.create_task(&column, None, name, 1, None).expect("task"));
            }
            let histories = [
                Some((HistoryKind::Created, mail())),
                Some((HistoryKind::Created, Actor::SYSTEM)),
                Some((HistoryKind::Moved, mail())),
                Some((HistoryKind::Created, mail())),
                None,
            ];
            for (id, event) in ids.iter().zip(histories) {
                db.apply_task_change(id, Actor::SYSTEM, |row| {
                    row.history.clear();
                    if let Some((kind, actor)) = event {
                        push_event(row, kind, "An event".to_string(), actor);
                    }
                    ((), true)
                })
                .expect("store the history");
            }
            assert!(db.delete_task(&ids[3], Actor::SYSTEM).expect("bin"));
            (board, ids)
        };
        stamp_schema_version(path, 137);

        // Upgrade by reconnecting
        let db = Db::connect(path).expect("reconnect");

        // Only a created event by the mail actor marks a task, in the board and in the bin
        let live: Vec<bool> = [&ids[0], &ids[1], &ids[2], &ids[4]]
            .into_iter()
            .map(|id| db.task(id).expect("read").expect("task").by_mail)
            .collect();
        assert_eq!(live, [true, false, false, false]);
        let binned = db.binned_tasks(&board).expect("bin");
        let in_bin = binned
            .iter()
            .find(|row| row.task.id == ids[3])
            .expect("binned row");
        assert!(in_bin.task.by_mail);
    }
}

#[cfg(test)]
mod role_key_upgrade_tests {
    use super::*;
    use crate::permissions::StandardKey;

    fn stamp(path: &str, version: u64) {
        stamp_schema_version(path, version);
    }

    #[must_use]
    fn key_of(db: &Db, account: &AccountId, role: &str) -> Option<StandardKey> {
        db.agent_role(account.as_str(), role)
            .expect("read")
            .expect("role")
            .standard
    }

    #[must_use]
    fn role_id(db: &Db, account: &AccountId, name: &str) -> String {
        db.list_agent_roles(account.as_str())
            .expect("roles")
            .into_iter()
            .find(|role| role.name == name)
            .expect("role named")
            .id
    }

    fn rewrite_roles(path: &str, mut edit: impl FnMut(&mut JsonObject)) {
        let raw = Store::new(redb::Database::create(path).expect("raw open"));
        let txn = raw.begin_write().expect("write txn");
        rewrite_rows(&txn, AGENT_ROLES, |_, role| {
            edit(role);
            true
        })
        .expect("rewrite");
        txn.commit().expect("commit");
    }

    fn clear_keys(role: &mut JsonObject) {
        role.insert("standard".to_string(), serde_json::Value::Null);
    }

    #[test]
    fn should_stamp_standard_role_keys_once_at_upgrade() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let path = path.to_str().expect("utf8 path");
        let (account, reviewer, scribe) = {
            let db = Db::connect(path).expect("connect");
            let account = db.create_user("owner").expect("user");
            let held = BTreeSet::from([Permission::TasksRead]);
            let scribe = db
                .create_agent_role(account.as_str(), "scribe", held)
                .expect("scribe");
            let reviewer = role_id(&db, &account, "reviewer");
            (account, reviewer, scribe.id)
        };
        rewrite_roles(path, clear_keys);
        stamp(path, 79);
        let db = Db::connect(path).expect("upgrade");
        assert_eq!(
            key_of(&db, &account, &reviewer),
            Some(StandardKey::Reviewer)
        );
        assert_eq!(key_of(&db, &account, &scribe), None);
        db.update_agent_role(account.as_str(), &reviewer, Some("checker"), None)
            .expect("rename");
        let held = BTreeSet::from([Permission::TasksRead]);
        let custom = db
            .create_agent_role(account.as_str(), "reviewer", held)
            .expect("custom");
        drop(db);
        let db = Db::connect(path).expect("reopen");
        assert_eq!(
            key_of(&db, &account, &reviewer),
            Some(StandardKey::Reviewer)
        );
        assert_eq!(key_of(&db, &account, &custom.id), None);
    }

    #[test]
    fn a_custom_reviewer_should_stay_unkeyed_after_the_schema_81_upgrade() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let path = path.to_str().expect("utf8 path");
        let (account, seeded, custom) = {
            let db = Db::connect(path).expect("connect");
            let account = db.create_user("owner").expect("user");
            let seeded = role_id(&db, &account, "reviewer");
            db.update_agent_role(account.as_str(), &seeded, Some("checker"), None)
                .expect("rename");
            let held = BTreeSet::from([Permission::TasksRead]);
            let custom = db
                .create_agent_role(account.as_str(), "reviewer", held)
                .expect("custom");
            (account, seeded, custom.id)
        };
        rewrite_roles(path, |role| {
            clear_keys(role);
            if role.get("id").and_then(serde_json::Value::as_str) == Some(custom.as_str()) {
                let created = role["created_at"].as_i64().expect("created_at");
                role.insert("created_at".to_string(), serde_json::json!(created + 10));
            }
        });
        stamp(path, 79);
        let db = Db::connect(path).expect("upgrade");
        assert_eq!(key_of(&db, &account, &custom), None);
        assert_eq!(key_of(&db, &account, &seeded), None);
        for standard in STANDARD_ROLES
            .iter()
            .filter(|standard| standard.key != StandardKey::Reviewer)
        {
            let id = role_id(&db, &account, standard.name);
            assert_eq!(key_of(&db, &account, &id), Some(standard.key));
        }
    }
}

#[cfg(test)]
mod stage_upgrade_tests {
    use super::*;

    fn stamp(path: &str, version: u64) {
        stamp_schema_version(path, version);
    }

    fn stage_of(db: &Db, column: &str) -> Option<ColumnStage> {
        db.column(column).expect("read").expect("column").stage
    }

    #[test]
    fn should_assign_stages_from_names_once_at_upgrade() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let path = path.to_str().expect("utf8 path");
        let (working, doing, review) = {
            let db = Db::connect(path).expect("connect");
            let board = db
                .create_board(&AccountId::ownerless(), "Legacy")
                .expect("board");
            let working = db
                .create_column(&board, "In Progress", None)
                .expect("working");
            let doing = db.create_column(&board, "Doing", None).expect("doing");
            let review = db.create_column(&board, "In Review", None).expect("review");
            assert_eq!(stage_of(&db, &working), None);
            (working, doing, review)
        };
        stamp(path, 78);
        let db = Db::connect(path).expect("upgrade");
        assert_eq!(stage_of(&db, &working), Some(ColumnStage::InProgress));
        assert_eq!(stage_of(&db, &doing), None);
        assert_eq!(stage_of(&db, &review), Some(ColumnStage::Review));
        db.rename_column(&working, "Building").expect("rename");
        drop(db);
        let db = Db::connect(path).expect("reopen");
        assert_eq!(stage_of(&db, &working), Some(ColumnStage::InProgress));
    }

    #[test]
    fn should_carry_stages_through_a_template() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let owner = AccountId::ownerless();
        let board = db.create_board(&owner, "Source").expect("board");
        let doing = db.create_column(&board, "Doing", None).expect("doing");
        let verify = db.create_column(&board, "Verify", None).expect("verify");
        let patch = ColumnPatch {
            stage: Some(Some(ColumnStage::Review)),
            ..ColumnPatch::default()
        };
        db.update_column(&doing, &patch).expect("stage");
        let template = db
            .save_board_as_template(&owner, &board, "Staged", "")
            .expect("save")
            .expect("template");
        let copy = db
            .apply_template(&owner, &template, "Copy")
            .expect("apply")
            .expect("board");
        let stages: Vec<(String, Option<ColumnStage>)> = db
            .list_columns(&copy)
            .expect("columns")
            .into_iter()
            .map(|column| (column.name, column.stage))
            .collect();
        assert_eq!(
            stages,
            vec![
                ("Doing".to_string(), Some(ColumnStage::Review)),
                ("Verify".to_string(), None),
            ]
        );
        assert_eq!(stage_of(&db, &verify), None);
    }
}

#[cfg(test)]
mod board_row_default_tests {
    use super::*;

    #[test]
    fn board_row_without_report_bookmarks_should_decode_and_load() {
        // Build a board and read its row
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let board_id = db
            .create_board(&AccountId::ownerless(), "Work")
            .expect("create board");
        let row = db
            .board(&board_id)
            .expect("get board")
            .expect("board exists");

        // Strip report_bookmarks from the JSON
        let mut value = serde_json::to_value(&row).expect("to value");
        let removed = value
            .as_object_mut()
            .expect("object")
            .remove("report_bookmarks");
        assert!(removed.is_some());
        let bytes = serde_json::to_vec(&value).expect("to bytes");

        // Decode the old row
        let decoded: BoardRow = serde_json::from_slice(&bytes).expect("old row decodes");
        assert!(decoded.report_bookmarks.is_empty());

        // Write it back and load it
        let txn = db.db.begin_write().expect("write txn");
        {
            let mut table = txn.open_table(BOARDS).expect("boards table");
            table
                .insert(board_id.as_str(), bytes.as_slice())
                .expect("write old row");
        }
        txn.commit().expect("commit");

        let loaded = db
            .board(&board_id)
            .expect("get board")
            .expect("board exists");
        assert_eq!(loaded.id, board_id);
        assert!(loaded.report_bookmarks.is_empty());
    }
}

#[cfg(test)]
mod context_tests {
    use super::{DbContext, DbResult, TokenNameTaken};

    #[test]
    fn context_keeps_the_error_as_source() {
        let failed: DbResult<()> = Err(Box::new(TokenNameTaken));
        let wrapped = failed.context("Failed to name the token").unwrap_err();
        assert_eq!(wrapped.to_string(), "Failed to name the token");
        let source = wrapped.source().expect("source");
        assert!(source.downcast_ref::<TokenNameTaken>().is_some());
        assert_eq!(source.to_string(), TokenNameTaken.to_string());
    }
}
