use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use chrono::{DateTime, Datelike, Days, FixedOffset, Months, NaiveDate, Utc};
use serde::de::{self, Deserializer, IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use webauthn_rs::prelude::Passkey;

use crate::disk::MIB;
use crate::permissions::{ALL_PRESET, Permission, Preset, STANDARD_ROLES, StandardKey};

/// Pomodoro size of a task. `Many` (stored as 4) means ">3 pomodori".
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Size {
    One = 1,
    Two = 2,
    Three = 3,
    Many = 4,
}

impl Size {
    /// Converts a stored integer to a [`Size`], defaulting to [`Size::One`].
    pub fn from_i64(value: i64) -> Self {
        match value {
            2 => Size::Two,
            3 => Size::Three,
            4 => Size::Many,
            _ => Size::One,
        }
    }

    /// Human label, e.g. "2 Pomodori" (KanbanFlow's spelling).
    pub fn label(self) -> &'static str {
        match self {
            Size::One => "1 Pomodoro",
            Size::Two => "2 Pomodori",
            Size::Three => "3 Pomodori",
            Size::Many => ">3 Pomodori",
        }
    }
}

// ---- Row types: one per table, serialized as JSON values in redb ----

/// Board config key holding the main swimlane's id.
pub const MAIN_SWIMLANE_KEY: &str = "main_swimlane_id";

/// Board config key set while the board shows its swimlane names folded.
pub const LANE_NAMES_FOLDED_KEY: &str = "lane_names_folded";

/// Config key of the board setting that estimates in points instead of hours.
pub const ESTIMATE_IN_POINTS_KEY: &str = "estimate_in_points";

/// Key in a board's config bag of the id of its Blocked column, where a posted question moves a
/// card.
pub const BLOCKED_COLUMN_KEY: &str = "blocked_column_id";

/// Key in a board's config bag of the template that turns a commit hash into a link to the
/// board's repository.
pub const COMMIT_URL_TEMPLATE_KEY: &str = "commit_url_template";

/// Key in a board's config bag of the board field whose text on a task names the blocker the task
/// is stacked on.
pub const STACKING_FIELD_KEY: &str = "stacking_field";

/// Label a posted question puts on its card and an answer removes.
pub const NEEDS_HUMAN_LABEL: &str = "needs:human";

/// The addressee that names the owner, which a question with no addressee also has.
pub const OWNER_ADDRESSEE: &str = "owner";

/// The comment `kind` of a structured question.
pub const QUESTION_KIND: &str = "question";

/// The comment `kind` of a decision note.
pub const DECISION_KIND: &str = "decision";

/// The comment `kind` of an escalation's reason.
pub const BLOCKED_KIND: &str = "blocked";

/// The comment `kind` of an AI review proposal.
pub const PROPOSAL_KIND: &str = "proposal";

/// The author label of a comment Pomb AI writes, which no request may use.
pub const AI_AUTHOR: &str = "Pomb AI";

/// Returns whether `label` reads as [`AI_AUTHOR`] once case, spacing and punctuation are ignored.
#[must_use]
pub fn is_ai_author(label: &str) -> bool {
    let letters = |text: &str| -> Vec<char> {
        text.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    letters(label) == letters(AI_AUTHOR)
}

/// The kind of the comment that gives the reason an AI review failed.
pub const AI_FAILED_KIND: &str = "ai_failed";

/// The kind of the comment Pomb AI writes when an accepted proposal adds a note.
pub const AI_NOTE_KIND: &str = "ai_note";

/// The kind of a message the owner sends in the Chat tab.
pub const CHAT_KIND: &str = "chat";

/// The kind of Pomb AI's reply in the Chat tab.
pub const AI_CHAT_KIND: &str = "ai_chat";

/// The comment kinds only the server writes, and which refuse an edit.
pub const AI_COMMENT_KINDS: [&str; 4] = [PROPOSAL_KIND, AI_CHAT_KIND, AI_FAILED_KIND, AI_NOTE_KIND];

/// Returns whether `kind` is one of [`AI_COMMENT_KINDS`], in any case.
#[must_use]
pub fn is_ai_comment_kind(kind: &str) -> bool {
    AI_COMMENT_KINDS
        .iter()
        .any(|ai| ai.eq_ignore_ascii_case(kind))
}

/// Who an escalated card waits on.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EscalationTier {
    /// The lead, who takes a card an implementer is stuck on.
    Lead,
    /// The planner, who takes a card whose outcome is wrong.
    Planner,
}

impl EscalationTier {
    /// Parses a wire name: `lead` or `planner`.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "lead" => Some(Self::Lead),
            "planner" => Some(Self::Planner),
            _ => None,
        }
    }

    /// Returns the label a card waiting on this tier carries.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Lead => "needs:lead",
            Self::Planner => "needs:planner",
        }
    }

    /// Returns the other tier.
    #[must_use]
    pub fn other(self) -> Self {
        match self {
            Self::Lead => Self::Planner,
            Self::Planner => Self::Lead,
        }
    }
}

/// Key in a board's config bag of the setting that lets its owner delete tasks from the recycle
/// bin for good.
pub const BIN_PERMANENT_DELETE_KEY: &str = "bin_permanent_delete";

/// Key in a board's config bag of the setting that shows a card count in the header of every
/// column that has no WIP limit and no Column sum of its own.
pub const SHOW_CARD_COUNTS_KEY: &str = "show_card_counts";

/// Key in a board's config bag of how column and group limits are enforced.
pub const LIMIT_MODE_KEY: &str = "limit_mode";

/// How a board enforces its column and group limits.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum LimitMode {
    /// A move over a limit goes through and warns.
    #[default]
    Warn,
    /// A move over a limit is refused unless it passes force.
    Refuse,
}

impl LimitMode {
    /// Returns the name the mode has in JSON.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Warn => "warn",
            Self::Refuse => "refuse",
        }
    }
}

/// Key in a board's config bag of its task numbering.
pub const NUMBERING_KEY: &str = "numbering";

/// Longest numbering name, in characters.
pub const MAX_NUMBERING_NAME_CHARS: usize = 50;

/// Longest numbering prefix, in characters.
pub const MAX_NUMBERING_PREFIX_CHARS: usize = 10;

/// Largest number a task label takes: the largest integer a JSON client reads exactly.
pub const MAX_NUMBERING_NUMBER: u64 = (1 << 53) - 1;

/// A board's task numbering: new tasks take the next number under the prefix, such as `PS-1`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Numbering {
    /// What the numbering is called in the board settings.
    pub name: String,
    /// The letters and digits that start every number.
    pub prefix: String,
    /// The number the next new task takes. It only grows, so a number is never reused.
    pub next: u64,
}

impl Numbering {
    /// Returns the label a task takes under `prefix` for `number`, such as `PS-1`.
    #[must_use]
    pub fn label(prefix: &str, number: u64) -> String {
        format!("{prefix}-{number}")
    }

    /// Returns the number a numbering starts or resumes at: `start`, or the number after `highest`
    /// when that is later, and an error past [`MAX_NUMBERING_NUMBER`].
    pub fn resume_at(start: u64, highest: u64) -> Result<u64, String> {
        let next = start.max(highest.saturating_add(1));
        if next > MAX_NUMBERING_NUMBER {
            return Err(format!(
                "a numbering cannot start or resume past {MAX_NUMBERING_NUMBER}"
            ));
        }
        Ok(next)
    }

    /// Returns the number a numbering takes after a prefix change: `next`, or a restart at 1 when
    /// `next` is past [`MAX_NUMBERING_NUMBER`], resumed after `highest` as [`Self::resume_at`]
    /// does.
    ///
    /// # Errors
    ///
    /// Returns an error when the resume point is past [`MAX_NUMBERING_NUMBER`].
    pub fn resume_after_prefix_change(next: u64, highest: u64) -> Result<u64, String> {
        if next > MAX_NUMBERING_NUMBER {
            return Self::resume_at(1, highest);
        }
        Self::resume_at(next, highest)
    }

    /// Returns the number inside `label` when it was made under `prefix`.
    #[must_use]
    pub fn number_of(label: &str, prefix: &str) -> Option<u64> {
        label.strip_prefix(prefix)?.strip_prefix('-')?.parse().ok()
    }
}

/// Returns `minutes` as "2h 30m", "45m" or "3h".
#[must_use]
pub fn format_minutes(minutes: i64) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

/// Seconds in a day, for expiry arithmetic.
pub const SECONDS_PER_DAY: i64 = 86_400;

/// Seconds in an hour.
pub const SECONDS_PER_HOUR: i64 = 3_600;

/// Returns `count` followed by `noun`, which takes a plural `s` unless `count` is one.
#[must_use]
pub fn count_noun(count: u64, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

/// How much of one kind of user input a write may store.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Cap {
    /// Most characters in one text.
    Chars(usize),
    /// Most bytes in one text, as UTF-8.
    Bytes(usize),
    /// Most entries in one list.
    Items(usize),
}

impl fmt::Display for Cap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Chars(max) => write!(f, "{max} characters"),
            Self::Bytes(max) => write!(f, "{max} bytes"),
            Self::Items(max) => write!(f, "{max} entries"),
        }
    }
}

/// Refusal of user input past its [`Cap`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TooLong {
    /// The input as the request names it, such as `name` or `labels`.
    pub field: &'static str,
    /// The most it may hold.
    pub cap: Cap,
}

impl fmt::Display for TooLong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} must be at most {}", self.field, self.cap)
    }
}

impl std::error::Error for TooLong {}

/// One kind of user input and the most of it a write may store.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TextCap {
    /// The input as the request names it.
    pub field: &'static str,
    /// The most it may hold.
    pub cap: Cap,
}

impl TextCap {
    /// An attachment's MIME type.
    pub const ATTACHMENT_MIME: Self = Self::chars("mime", 200);
    /// An attachment's file name.
    pub const ATTACHMENT_NAME: Self = Self::bytes("name", 255);
    /// An avatar's text, in the account settings.
    pub const AVATAR_TEXT: Self = Self::chars("avatar.text", 3);
    /// A report bookmark's filter values, as JSON.
    pub const BOOKMARK_FILTERS: Self = Self::bytes("filters", 4 * 1024);
    /// A report bookmark's name.
    pub const BOOKMARK_NAME: Self = Self::chars("name", 60);
    /// Most break activities, in the account settings.
    pub const BREAK_ACTIVITIES: Self = Self::items("break_activities", 50);
    /// A break activity's description, as long as the activity dialog allows.
    pub const BREAK_ACTIVITY_DESCRIPTION: Self = Self::chars("break_activities.description", 200);
    /// A break activity's id.
    pub const BREAK_ACTIVITY_ID: Self = Self::chars("break_activities.id", 100);
    /// A break activity's name, as long as the activity dialog allows.
    pub const BREAK_ACTIVITY_NAME: Self = Self::chars("break_activities.name", 80);
    /// Who holds a task claim.
    pub const CLAIMANT: Self = Self::chars("claimant", 200);
    /// A color's description.
    pub const COLOR_DESCRIPTION: Self = Self::chars("description", 500);
    /// A column's name.
    pub const COLUMN_NAME: Self = Self::chars("column name", 200);
    /// Most accounts that watch one column.
    pub const COLUMN_WATCHERS: Self = Self::items("watchers", 1000);
    /// The settings bag of a board or a column, as JSON.
    pub const CONFIG: Self = Self::bytes("config", 16 * 1024);
    /// A task's or a column's description.
    pub const DESCRIPTION: Self = Self::bytes("description", 64 * 1024);
    /// One board name a device request asks for.
    pub const DEVICE_BOARD: Self = Self::chars("boards", 200);
    /// Most board names one device request asks for.
    pub const DEVICE_BOARDS: Self = Self::items("boards", 50);
    /// The reason a device request gives.
    pub const DEVICE_REASON: Self = Self::chars("reason", 200);
    /// A time entry's note.
    pub const ENTRY_NOTE: Self = Self::bytes("note", 4 * 1024);
    /// An export template's saved choices, as JSON.
    pub const EXPORT_TEMPLATE_CHOICES: Self = Self::bytes("choices", 4 * 1024);
    /// An export template's name.
    pub const EXPORT_TEMPLATE_NAME: Self = Self::chars("name", 60);
    /// A calendar feed's label.
    pub const FEED_LABEL: Self = Self::chars("label", 100);
    /// Most columns of one table field.
    pub const FIELD_COLUMNS: Self = Self::items("columns", 50);
    /// A table column's label.
    pub const FIELD_COLUMN_NAME: Self = Self::chars("columns.label", 200);
    /// A custom field's label, which names it in the dialog.
    pub const FIELD_NAME: Self = Self::chars("label", 200);
    /// One option of a select field or of a table column.
    pub const FIELD_OPTION: Self = Self::chars("options", 200);
    /// Most options of one select field or table column.
    pub const FIELD_OPTIONS: Self = Self::items("options", 200);
    /// A text value of a custom field, or one cell of a table field.
    pub const FIELD_VALUE: Self = Self::bytes("value", 4 * 1024);
    /// One folded group key of the task dialog sidebar, in the account settings.
    pub const FOLDED_GROUP: Self = Self::chars("modal_folded_groups", 200);
    /// Most folded groups of the task dialog sidebar, in the account settings.
    pub const FOLDED_GROUPS: Self = Self::items("modal_folded_groups", 64);
    /// An account's full name, in the account settings.
    pub const FULL_NAME: Self = Self::chars("full_name", 80);
    /// An inbound address's name.
    pub const INBOUND_NAME: Self = Self::chars("name", 100);
    /// One attachment file name pattern of an inbound address. A caller renames the field to the
    /// list it checks.
    pub const INBOUND_PATTERN: Self = Self::chars("attachment_patterns", 100);
    /// Most attachment file name patterns in one list of an inbound address. A caller renames the
    /// field to the list it checks.
    pub const INBOUND_PATTERNS: Self = Self::items("attachment_patterns", 20);
    /// One preset reason a timer may stop early, in the account settings, as long as the Timer
    /// settings reason editor allows. A reason typed when stopping is a [`TextCap::STOP_REASON`].
    pub const INTERRUPT_REASON: Self = Self::chars("interrupt_reasons", 80);
    /// Most reasons a timer may stop early, in the account settings.
    pub const INTERRUPT_REASONS: Self = Self::items("interrupt_reasons", 50);
    /// One task label.
    pub const LABEL: Self = Self::chars("labels", 50);
    /// Most labels on one task.
    pub const LABELS: Self = Self::items("labels", 50);
    /// The role label an owner grab sends.
    pub const OWNER_ROLE: Self = Self::chars("role", 40);
    /// The filter state one board remembers, as JSON, in the account settings.
    pub const REMEMBERED_FILTER: Self = Self::bytes("remembered_filter.filter", 4 * 1024);
    /// Most boards that remember a filter, in the account settings.
    pub const REMEMBERED_FILTERS: Self = Self::items("remembered_filters", 50);
    /// The change a reviewer suggests with a seat verdict.
    pub const SEAT_REVISION: Self = Self::bytes("revision", 4 * 1024);
    /// Most time spent bookmarks, in the account settings.
    pub const SPENT_BOOKMARKS: Self = Self::items("spent_bookmarks", 50);
    /// A filter id or value in a time spent bookmark.
    pub const SPENT_BOOKMARK_FILTER: Self = Self::chars("spent_bookmarks.filters.value", 200);
    /// Most filters in one time spent bookmark.
    pub const SPENT_BOOKMARK_FILTERS: Self = Self::items("spent_bookmarks.filters", 10);
    /// A time spent bookmark's name.
    pub const SPENT_BOOKMARK_NAME: Self = Self::chars("spent_bookmarks.name", 60);
    /// Why a timer session stopped early.
    pub const STOP_REASON: Self = Self::bytes("reason", 1024);
    /// A subtask's name.
    pub const SUBTASK_NAME: Self = Self::chars("subtask name", 500);
    /// Most subtask templates, in the account settings.
    pub const SUBTASK_TEMPLATES: Self = Self::items("subtask_templates", 50);
    /// A subtask template's id.
    pub const SUBTASK_TEMPLATE_ID: Self = Self::chars("subtask_templates.id", 100);
    /// Most subtask names in one subtask template.
    pub const SUBTASK_TEMPLATE_NAMES: Self = Self::items("subtask_templates.subtasks", 200);
    /// A swimlane's description.
    pub const SWIMLANE_DESCRIPTION: Self = Self::chars("swimlane description", 500);
    /// A swimlane's name.
    pub const SWIMLANE_NAME: Self = Self::chars("swimlane name", 200);
    /// A task's name.
    pub const TASK_NAME: Self = Self::chars("name", 500);
    /// A saved template's name.
    pub const TEMPLATE_NAME: Self = Self::chars("name", 200);
    /// A webhook's name.
    pub const WEBHOOK_NAME: Self = Self::chars("name", 100);
    /// A webhook's callback URL.
    pub const WEBHOOK_URL: Self = Self::chars("url", 2048);

    /// Returns the cap of at most `max` entries in the list `field`.
    const fn items(field: &'static str, max: usize) -> Self {
        Self {
            field,
            cap: Cap::Items(max),
        }
    }

    /// Returns the cap of at most `max` characters in the text `field`.
    const fn chars(field: &'static str, max: usize) -> Self {
        Self {
            field,
            cap: Cap::Chars(max),
        }
    }

    /// Returns the cap of at most `max` UTF-8 bytes in the text `field`.
    const fn bytes(field: &'static str, max: usize) -> Self {
        Self {
            field,
            cap: Cap::Bytes(max),
        }
    }

    /// Returns the refusal of this input.
    fn refusal(self) -> TooLong {
        TooLong {
            field: self.field,
            cap: self.cap,
        }
    }

    /// Returns [`TooLong`] when `text` holds more than this cap allows. A list cap counts no text.
    pub fn check(self, text: &str) -> Result<(), TooLong> {
        let over = match self.cap {
            Cap::Chars(max) => text.len() > max && text.chars().count() > max,
            Cap::Bytes(max) => text.len() > max,
            Cap::Items(_) => false,
        };
        if over {
            return Err(self.refusal());
        }
        Ok(())
    }

    /// Returns [`TooLong`] when `items` holds more entries than this cap allows. A text cap counts
    /// no entries.
    pub fn check_count<T>(self, items: &[T]) -> Result<(), TooLong> {
        match self.cap {
            Cap::Items(max) if items.len() > max => Err(self.refusal()),
            _ => Ok(()),
        }
    }
}

/// Returns [`TooLong`] when `labels` adds labels past [`TextCap::LABELS`] or holds a label past
/// [`TextCap::LABEL`] that `held`, the labels as stored, does not.
fn check_labels(labels: &[String], held: Option<&[String]>) -> Result<(), TooLong> {
    if labels.len() > held.map_or(0, <[String]>::len) {
        TextCap::LABELS.check_count(labels)?;
    }
    for label in labels {
        if held.is_none_or(|held| !held.contains(label)) {
            TextCap::LABEL.check(label)?;
        }
    }
    Ok(())
}

/// The config bag key that holds a board's calendar feeds.
const FEEDS_KEY: &str = "calendar_feed_secrets";
/// The config bag key of a board's single unnamed feed token.
const LEGACY_FEED_KEY: &str = "calendar_feed_token";
/// The id of the feed that token becomes.
pub const LEGACY_FEED_ID: &str = "legacy";
/// The label of that feed.
const LEGACY_FEED_LABEL: &str = "Calendar feed";
/// Most calendar feeds one board holds.
pub const MAX_BOARD_FEEDS: usize = 20;

/// One named calendar feed of a board. The token is the bearer secret of its iCal URL, which only
/// the authenticated feed endpoints reveal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardFeed {
    /// The feed's id, which the delete endpoint names.
    pub id: String,
    /// The name the owner gave it.
    pub label: String,
    /// The token in its URL.
    pub token: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BoardRow {
    pub id: String,
    pub name: String,
    pub position: i64,
    /// The account the board belongs to, empty until the instance's first account claims it.
    #[serde(default)]
    pub owner_id: String,
    /// Opaque bag for board-level settings the UI manages itself
    /// (e.g. legend visibility). Defaults to "{}" for older rows.
    #[serde(default = "default_board_config")]
    pub config_json: String,
    /// The report bookmarks of the board, oldest first.
    #[serde(default)]
    pub report_bookmarks: Vec<ReportBookmark>,
    /// The export templates of the board, oldest first.
    #[serde(default)]
    pub export_templates: Vec<ExportTemplate>,
    /// The seats the board offers, which a new task copies, in the order the board lists them.
    #[serde(default)]
    pub seats: Vec<SeatSlot>,
    /// The limit groups of the board, each one card limit shared by adjacent columns.
    #[serde(default)]
    pub limit_groups: Vec<LimitGroup>,
}

/// Most limit groups one board holds.
pub const MAX_LIMIT_GROUPS: usize = 20;

/// One card limit shared by a run of adjacent columns of a board.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitGroup {
    /// The group's id.
    pub id: String,
    /// The ids of the columns the group covers, in board order.
    pub column_ids: Vec<String>,
    /// The most cards the columns of the group hold together.
    pub limit: i64,
}

impl LimitGroup {
    /// Returns whether the group covers column `column_id`.
    #[must_use]
    pub fn holds(&self, column_id: &str) -> bool {
        self.column_ids.iter().any(|held| held == column_id)
    }

    /// Returns whether the group's columns sit next to each other in `order`, the ids of the
    /// board's columns in board order.
    #[must_use]
    pub fn is_adjacent_in(&self, order: &[&str]) -> bool {
        let mut places: Vec<usize> = Vec::with_capacity(self.column_ids.len());
        for id in &self.column_ids {
            match order.iter().position(|column| column == id) {
                Some(place) => places.push(place),
                None => return false,
            }
        }
        places.sort_unstable();
        places.windows(2).all(|pair| pair[1] == pair[0] + 1)
    }

    /// Returns why a group of `column_ids` with `limit` is refused beside the `others` already on
    /// the board, whose columns are `order` in board order: a limit under 1, fewer than two
    /// columns, a column listed twice or not on the board, a column another group covers, or
    /// columns that are not adjacent.
    pub fn check(
        order: &[&str],
        others: &[Self],
        column_ids: &[String],
        limit: i64,
    ) -> Result<(), String> {
        if limit < 1 {
            return Err("the limit must be at least 1".to_string());
        }
        if column_ids.len() < 2 {
            return Err("a limit group needs at least two columns".to_string());
        }
        for (index, id) in column_ids.iter().enumerate() {
            if !order.contains(&id.as_str()) {
                return Err(format!("column {id} is not on the board"));
            }
            if column_ids[..index].contains(id) {
                return Err(format!("column {id} is listed twice"));
            }
            if others.iter().any(|other| other.holds(id)) {
                return Err(format!("column {id} belongs to another limit group"));
            }
        }
        let group = Self {
            id: String::new(),
            column_ids: column_ids.to_vec(),
            limit,
        };
        if !group.is_adjacent_in(order) {
            return Err("the columns of a limit group must be adjacent".to_string());
        }
        Ok(())
    }
}

/// The chart reports, the history page, the timeline and the board's filter panel that keep
/// bookmarks, by the last segment of their page path.
pub const BOOKMARK_REPORTS: [&str; 8] = [
    "burndown",
    "cumulative-flow",
    "cycle-lead",
    "throughput",
    "monte-carlo",
    "history",
    "timeline",
    "board",
];

/// Most report bookmarks one board holds.
pub const MAX_REPORT_BOOKMARKS: usize = 50;

/// A saved set of filter values for one chart report of a board.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportBookmark {
    /// The bookmark's id.
    pub id: String,
    /// The account that saved it.
    pub owner_id: String,
    /// The report it belongs to, one of [`BOOKMARK_REPORTS`].
    pub report: String,
    /// The name the owner gave it.
    pub name: String,
    /// Whether every member of the board sees it, not only its owner.
    pub shared: bool,
    /// Whether the Reports menu lists it under its report.
    pub shortcut: bool,
    /// The filter values, a JSON object.
    pub filters: String,
}

impl ReportBookmark {
    /// Returns whether `account` may see the bookmark.
    pub fn visible_to(&self, account: &str) -> bool {
        self.shared || self.owner_id == account
    }
}

/// Most export templates one board holds.
pub const MAX_EXPORT_TEMPLATES: usize = 20;

/// The choices of the export wizard that a member saved under a name, for one board.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportTemplate {
    /// The template's id.
    pub id: String,
    /// The account that saved it, the only one that sees or changes it.
    pub owner_id: String,
    /// The name the owner gave it.
    pub name: String,
    /// The saved choices, a JSON object holding at least `columns`, `filters` and `fields`.
    pub choices: String,
}

impl BoardRow {
    /// Returns how the board enforces its limits, which is warn unless the board chose refuse.
    #[must_use]
    pub fn limit_mode(&self) -> LimitMode {
        self.config_value(LIMIT_MODE_KEY)
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default()
    }

    /// Reads one value from the board config bag, or none when the bag is not a JSON object or
    /// lacks the key.
    #[must_use]
    fn config_value(&self, key: &str) -> Option<serde_json::Value> {
        let mut bag: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&self.config_json).ok()?;
        bag.remove(key)
    }

    /// Reads a boolean flag from the board config bag.
    pub fn config_bool(&self, key: &str) -> bool {
        self.config_value(key)
            .and_then(|value| value.as_bool())
            .unwrap_or(false)
    }

    /// Returns the board's task numbering, or none when it has none.
    #[must_use]
    pub fn numbering(&self) -> Option<Numbering> {
        serde_json::from_value(self.config_value(NUMBERING_KEY)?).ok()
    }

    /// Returns the board's main swimlane among `lanes`, the lane the board shows without a label.
    ///
    /// A board with no stored id falls back to its first lane by position,
    /// without storing the choice.
    pub fn main_swimlane(&self, lanes: &[SwimlaneRow]) -> Option<String> {
        if let Some(id) = self.main_swimlane_id() {
            return lanes.iter().any(|lane| lane.id == id).then_some(id);
        }
        lanes
            .iter()
            .min_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)))
            .map(|lane| lane.id.clone())
    }

    /// Returns the lane among `lanes` that holds a card whose swimlane is `lane_id`, which for a
    /// card with no lane is the board's main lane.
    #[must_use]
    pub fn lane_of<'a>(
        &self,
        lanes: &'a [SwimlaneRow],
        lane_id: Option<&str>,
    ) -> Option<&'a SwimlaneRow> {
        let id = lane_id
            .map(str::to_string)
            .or_else(|| self.main_swimlane(lanes))?;
        lanes.iter().find(|lane| lane.id == id)
    }

    /// Reports whether the board shows its swimlane names folded into a narrow rotated column.
    pub fn lane_names_folded(&self) -> bool {
        self.config_bool(LANE_NAMES_FOLDED_KEY)
    }

    /// Reads a string from the board config bag.
    fn config_string(&self, key: &str) -> Option<String> {
        match self.config_value(key)? {
            serde_json::Value::String(value) => Some(value),
            _ => None,
        }
    }

    /// Returns the id of the column the board marks as Blocked.
    pub fn blocked_column_id(&self) -> Option<String> {
        self.config_string(BLOCKED_COLUMN_KEY)
            .filter(|id| !id.is_empty())
    }

    /// Returns the key of the task field that marks a task as stacked on a blocker, or none when
    /// unset or empty.
    #[must_use]
    pub fn stacking_field(&self) -> Option<String> {
        self.config_string(STACKING_FIELD_KEY)
            .filter(|key| !key.is_empty())
    }

    /// Returns the board's commit URL template, or none when unset or empty.
    pub fn commit_url_template(&self) -> Option<String> {
        self.config_string(COMMIT_URL_TEMPLATE_KEY)
            .filter(|template| !template.is_empty())
    }

    /// Returns whether `column_id` is the column the board marks as Blocked.
    pub fn is_blocked_column(&self, column_id: &str) -> bool {
        self.blocked_column_id().as_deref() == Some(column_id)
    }

    /// Returns the id stored for the board's main swimlane.
    pub fn main_swimlane_id(&self) -> Option<String> {
        self.config_string(MAIN_SWIMLANE_KEY)
    }

    /// Returns the board's calendar feeds, including the one a token held under the older
    /// single-feed key, which has the id [`LEGACY_FEED_ID`] so a subscribed URL keeps working.
    pub fn feeds(&self) -> Vec<BoardFeed> {
        let Ok(bag) =
            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&self.config_json)
        else {
            return Vec::new();
        };
        let mut feeds: Vec<BoardFeed> = bag
            .get(FEEDS_KEY)
            .and_then(|list| serde_json::from_value(list.clone()).ok())
            .unwrap_or_default();
        if let Some(token) = bag.get(LEGACY_FEED_KEY).and_then(serde_json::Value::as_str) {
            feeds.push(BoardFeed {
                id: LEGACY_FEED_ID.to_string(),
                label: LEGACY_FEED_LABEL.to_string(),
                token: token.to_string(),
            });
        }
        feeds
    }

    /// Returns the config bag as JSON with `feeds` as its calendar feeds.
    pub fn config_with_feeds(&self, feeds: &[BoardFeed]) -> String {
        let mut bag =
            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&self.config_json)
                .unwrap_or_default();
        bag.remove(LEGACY_FEED_KEY);
        bag.insert(FEEDS_KEY.to_string(), serde_json::json!(feeds));
        serde_json::Value::Object(bag).to_string()
    }

    /// The time a date-only due date gets on this board: the `due_time` "HH:MM" entry in the config
    /// bag, 5:00 PM when unset.
    pub fn due_time(&self) -> chrono::NaiveTime {
        self.config_value("due_time")
            .and_then(|value| value.as_str().and_then(parse_due_time))
            .unwrap_or_else(default_due_time)
    }
}

/// KanbanFlow's default "Due date time" for a board: 5:00 PM.
pub fn default_due_time() -> chrono::NaiveTime {
    chrono::NaiveTime::from_hms_opt(17, 0, 0).expect("valid time")
}

/// Parses a board "Due date time" written as zero-padded 24-hour "HH:MM".
pub fn parse_due_time(raw: &str) -> Option<chrono::NaiveTime> {
    let time = chrono::NaiveTime::parse_from_str(raw, "%H:%M").ok()?;
    (time.format("%H:%M").to_string() == raw).then_some(time)
}

fn default_board_config() -> String {
    "{}".to_string()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is one stored column state"
)]
pub struct ColumnRow {
    pub id: String,
    pub board_id: String,
    pub name: String,
    pub position: i64,
    pub wip_limit: Option<i64>,
    /// Whether moving a task into this column stamps `completed_at`;
    /// moving out clears it. (Replaces the old name-based "Done" check.)
    pub is_done: bool,
    /// Column description shown in the column dialog/settings.
    /// Defaults to "" for rows written before this field existed.
    #[serde(default)]
    pub description: String,
    /// Collapsed columns hide their task cells. Defaults to false.
    #[serde(default)]
    pub collapsed: bool,
    /// Opaque bag for column-dialog settings the UI manages itself
    /// (column sums, sorting, group-by-date, display options).
    /// Defaults to "{}" for older rows.
    #[serde(default = "default_column_config")]
    pub config_json: String,
    /// Names the column had before each rename, oldest first, so reports can map history recorded
    /// under an old name. Empty for rows written before the field existed.
    #[serde(default)]
    pub former_names: Vec<String>,
    /// The ids of the accounts that watch the column. Empty for rows written before the field
    /// existed.
    #[serde(default)]
    pub watchers: Vec<String>,
    /// The step of the pull model the column stands in for, which the standard role moves read
    /// instead of the name. None for a column that stands in for none.
    #[serde(default)]
    pub stage: Option<ColumnStage>,
    /// Whether a card in this column counts as met for the cards it blocks, as one in a Done
    /// column does. False for rows written before the field existed.
    #[serde(default)]
    pub clears_blockers: bool,
    /// Whether this is the board's column for landed cards whose trunk gate is pending. At most
    /// one column of a board holds it. False for rows written before the field existed.
    #[serde(default)]
    pub gate_pending: bool,
}

/// What a WIP limit counts: tasks, or their estimated hours.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum LimitUnit {
    Count,
    Hours,
}

impl LimitUnit {
    /// Returns the name the unit has in JSON.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Count => "count",
            Self::Hours => "hours",
        }
    }
}

/// A step of the pull model that a board column can stand in for. Blocked and Done are not
/// stages: the board config and `is_done` name those columns.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ColumnStage {
    /// Where an implementer works a task.
    InProgress,
    /// Where a reviewer checks a task.
    Review,
    /// Where a verifier proves a task.
    Verify,
    /// Where a release role ships a task.
    Release,
    /// Where a task waits to be picked up.
    Ready,
    /// Where a task waits for an open blocker, until the last one clears.
    Waiting,
}

impl ColumnStage {
    /// Returns the stage's name in the API and in the Edit column dialog.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::InProgress => "in_progress",
            Self::Review => "review",
            Self::Verify => "verify",
            Self::Release => "release",
            Self::Ready => "ready",
            Self::Waiting => "waiting",
        }
    }

    /// Returns the stage a seeded column name maps to, or [`None`] for any other name.
    #[must_use]
    pub fn from_legacy_name(name: &str) -> Option<Self> {
        match name.trim().to_lowercase().as_str() {
            "in progress" => Some(Self::InProgress),
            "review" | "in review" => Some(Self::Review),
            "verify" => Some(Self::Verify),
            "release" => Some(Self::Release),
            "ready" => Some(Self::Ready),
            _ => None,
        }
    }
}

impl ColumnRow {
    /// Most former names a column remembers.
    pub const MAX_FORMER_NAMES: usize = 50;

    /// Returns whether account `account` watches the column.
    #[must_use]
    pub fn watched_by(&self, account: &str) -> bool {
        self.watchers.iter().any(|watcher| watcher == account)
    }

    /// Returns whether the WIP limit counts the column's estimated hours rather than its tasks.
    #[must_use]
    pub fn wip_limit_in_hours(&self) -> bool {
        let bag: serde_json::Value = serde_json::from_str(&self.config_json).unwrap_or_default();
        bag["wip_limit_type"] == "hours"
    }

    /// Returns whether the column's WIP limit is enforced and shown on a board that estimates in
    /// points when `points_board` is set, where an hours limit pauses and keeps its stored value.
    #[must_use]
    pub fn wip_limit_applies(&self, points_board: bool) -> bool {
        !(points_board && self.wip_limit_in_hours())
    }

    /// Returns what the WIP limit counts, tasks or their estimated hours.
    #[must_use]
    pub fn wip_limit_unit(&self) -> LimitUnit {
        if self.wip_limit_in_hours() {
            LimitUnit::Hours
        } else {
            LimitUnit::Count
        }
    }

    /// Renames the column to `name` and remembers the old name in `former_names`, forgetting the
    /// oldest past [`ColumnRow::MAX_FORMER_NAMES`].
    pub fn rename(&mut self, name: &str) {
        let old = std::mem::replace(&mut self.name, name.to_string());
        self.former_names.retain(|former| former != &old);
        self.former_names.push(old);
        let len = self.former_names.len();
        if len > Self::MAX_FORMER_NAMES {
            self.former_names.drain(..len - Self::MAX_FORMER_NAMES);
        }
    }
}

fn default_column_config() -> String {
    "{}".to_string()
}

/// A swimlane's cap on how many tasks one column may hold in that lane.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct LaneLimit {
    /// The column the limit applies to.
    pub column_id: String,
    /// Most tasks the lane's cell in that column may hold before the board flags it.
    pub max: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SwimlaneRow {
    pub id: String,
    pub board_id: String,
    pub name: String,
    pub position: i64,
    /// Shown as a tooltip from the lane's header. Defaults to "" for rows written before this
    /// field existed.
    #[serde(default)]
    pub description: String,
    /// One limit per column at most. Empty for rows written before this field existed.
    #[serde(default)]
    pub limits: Vec<LaneLimit>,
    /// A folded lane renders as one thin row with its counts. Defaults to false.
    #[serde(default)]
    pub collapsed: bool,
    /// An archived lane is out of view and takes no new tasks by default. Defaults to false.
    #[serde(default)]
    pub archived: bool,
    /// The lane's height in pixels once dragged, or null for the default height.
    #[serde(default)]
    pub height: Option<i64>,
}

impl SwimlaneRow {
    /// Returns the limit this lane puts on `column_id`, if any.
    pub fn limit_for(&self, column_id: &str) -> Option<i64> {
        self.limits
            .iter()
            .find(|limit| limit.column_id == column_id)
            .map(|limit| limit.max)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is stored on its own for older rows, and none is a mode of the others"
)]
pub struct TaskRow {
    pub id: String,
    pub column_id: String,
    pub swimlane_id: Option<String>,
    pub name: String,
    pub description: String,
    pub size: i64,
    pub position: f64,
    pub created_at: String,
    pub completed_at: Option<String>,
    /// Aggregated by the DB layer on read; 0 for freshly created tasks.
    pub total_minutes: i64,
    /// Completed pomodoro sessions; defaults to 0 for rows written before
    /// this field existed.
    #[serde(default)]
    pub pomodori_completed: u32,
    /// Pomodoro sessions stopped early; defaults to 0 for older rows.
    #[serde(default)]
    pub interruptions: u32,
    /// Per-board task color id, or null for rows written before colors
    /// existed — those render via the legacy size mapping.
    #[serde(default)]
    pub color_id: Option<String>,
    /// Checklist subtasks (KanbanFlow parity). Empty for rows written
    /// before subtasks existed.
    #[serde(default)]
    pub subtasks: Vec<Subtask>,
    /// The one holder of the task, or null.
    #[serde(default)]
    pub owner: Option<Owner>,
    /// The review seats of the task, which start as the board's seats.
    #[serde(default)]
    pub seats: Vec<Seat>,
    /// Override date used when the column groups tasks by date
    /// ("Edit grouping date"). Null means use the created/completed date.
    #[serde(default)]
    pub grouping_date: Option<String>,
    /// First day of the task's timeline as `YYYY-MM-DD`, set together with `timeline_end`, or
    /// null when the task has no timeline.
    #[serde(default)]
    pub timeline_start: Option<String>,
    /// Last day of the task's timeline as `YYYY-MM-DD`, never before `timeline_start`, or null.
    #[serde(default)]
    pub timeline_end: Option<String>,
    /// Watch flag (KanbanFlow parity: task More menu "Watch"). False for
    /// rows written before watching existed.
    #[serde(default)]
    pub watched: bool,
    /// Labels attached via the Labels sub-dialog (KanbanFlow parity).
    /// Empty for rows written before labels existed.
    #[serde(default)]
    pub labels: Vec<String>,
    /// Due date/time as RFC3339 (KanbanFlow parity: "Add due date").
    /// Null when the task has no due date.
    #[serde(default)]
    pub due_at: Option<String>,
    /// Hour-based time estimate: the canonical estimate, e.g. 4.0 for "4h". Null when no estimate
    /// is set. `size` (pomodori) is kept as the derived/display concept for the pomodoro legend and
    /// legacy coloring.
    #[serde(default)]
    pub estimate_hours: Option<f64>,
    /// Points estimate, kept beside the hour estimate so switching a board's estimation unit
    /// loses neither. Null when no points are set.
    #[serde(default)]
    pub points: Option<f64>,
    /// The task's number such as "PS-1", or null when it was created without numbering.
    #[serde(default)]
    pub number: Option<String>,
    /// How the due date repeats, or null for no repeat. A row an older binary wrote holds text
    /// such as "every week", which reads as the matching schedule.
    #[serde(default, deserialize_with = "repeat_or_legacy")]
    pub due_repeat: Option<RepeatSchedule>,
    /// Whether the due date was marked done (KanbanFlow parity: the
    /// due-date item can be checked; the card then shows "(Done)").
    /// False for rows written before the field existed.
    #[serde(default)]
    pub due_done: bool,
    /// The column the task should reach by its due date (KanbanFlow's "Target column"). Null means
    /// "Any archived column", and it is null for rows written before the field existed.
    #[serde(default)]
    pub due_target_column_id: Option<String>,
    /// RFC3339 timestamp of when the task entered its current column
    /// (KanbanFlow parity: card "Added to column" date). Set on create and
    /// on every move to another column, and filled in for older rows from
    /// their history or creation time.
    #[serde(default)]
    pub column_entered_at: Option<String>,
    /// Task comments (KanbanFlow parity). Empty for older rows.
    #[serde(default)]
    pub comments: Vec<TaskComment>,
    /// Task attachments (KanbanFlow parity). Metadata lives here; the
    /// bytes live in a file beside the database. Empty for older rows.
    #[serde(default)]
    pub attachments: Vec<TaskAttachment>,
    /// The id of the image attachment shown as the task's cover, or null.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_id: Option<String>,
    /// Whether the task is a plain task or an epic, the only kind that holds children.
    #[serde(default)]
    pub kind: TaskKind,
    /// Whether the epic is closed, by someone closing it or by a move into a Done column.
    /// Moving it out of a Done column reopens it.
    #[serde(default)]
    pub closed: bool,
    /// Activity trail (KanbanFlow parity: History report). Newest appended
    /// last; capped by the DB layer. Empty for older rows.
    #[serde(default)]
    pub history: Vec<TaskEvent>,
    /// RFC3339 timestamp of the last write to this row. Null for rows
    /// written before the field existed, which report `created_at`.
    #[serde(default)]
    pub updated_at: Option<String>,
    /// Caller-owned JSON object, merged by top-level key through the API.
    /// Null when unset, including rows written before the field existed.
    #[serde(default)]
    #[schema(value_type = Option<Object>)]
    pub metadata: Option<serde_json::Map<String, serde_json::Value>>,
    /// Links this task holds: its `blocked_by` and `related` links. Empty
    /// for rows written before links existed.
    #[serde(default)]
    pub links: Vec<TaskLink>,
    /// Owner fence, which each new owner grab advances, and 0 until the first grab.
    #[serde(default)]
    pub claim_fence: u64,
    /// Custom field values by field key. Empty for rows written before
    /// fields existed.
    #[serde(default)]
    #[schema(value_type = Object)]
    pub fields: serde_json::Map<String, serde_json::Value>,
    /// The due instant of the latest repeat copy made from this task, as RFC 3339. Null before
    /// the first copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat_last_at: Option<String>,
    /// Whether the card was made from forwarded mail, which makes its description an untrusted
    /// input. Set once when the mail makes the card, and false for every other card.
    #[serde(default)]
    pub by_mail: bool,
}

/// The actor an older task named as responsible: a member account, or a named agent session. A
/// task no longer stores it, and the owner migration and the import of an older export read it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    try_from = "ResponsibleWire",
    into = "ResponsibleWire"
)]
pub enum Responsible {
    /// A member account, by user id.
    Member {
        /// The member's user id.
        id: String,
    },
    /// An agent session, by the name it had when it was set. The name is plain text, so it
    /// outlives the API token that set it.
    Session {
        /// The session's name.
        name: String,
    },
}

/// The variant of a [`Responsible`] as stored.
#[derive(Copy, Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ResponsibleKind {
    Member,
    Session,
}

/// A [`Responsible`] as one flat record with a `kind` tag and an optional `id` and `name`.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct ResponsibleWire {
    kind: ResponsibleKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

impl From<Responsible> for ResponsibleWire {
    fn from(responsible: Responsible) -> Self {
        match responsible {
            Responsible::Member { id } => Self {
                kind: ResponsibleKind::Member,
                id: Some(id),
                name: None,
            },
            Responsible::Session { name } => Self {
                kind: ResponsibleKind::Session,
                id: None,
                name: Some(name),
            },
        }
    }
}

impl TryFrom<ResponsibleWire> for Responsible {
    type Error = &'static str;

    fn try_from(wire: ResponsibleWire) -> Result<Self, Self::Error> {
        match wire.kind {
            ResponsibleKind::Member => wire
                .id
                .map(|id| Self::Member { id })
                .ok_or("a member responsible needs an id"),
            ResponsibleKind::Session => wire
                .name
                .map(|name| Self::Session { name })
                .ok_or("a session responsible needs a name"),
        }
    }
}

/// Who holds a task: a member account, or an agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    try_from = "OwnerHolderWire",
    into = "OwnerHolderWire"
)]
pub enum OwnerHolder {
    /// A member account, by user id.
    Human {
        /// The member's user id.
        id: String,
    },
    /// An agent, by the name it sent and the token that grabbed the task. Many agents share one
    /// token. The name is plain text and outlives the token.
    Agent {
        /// The id of the API token that grabbed the task, or null when it is not known.
        token_id: Option<String>,
        /// The name the agent sent.
        name: String,
    },
}

impl OwnerHolder {
    /// Returns the holder as history and errors name it.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Human { id } => format!("member {id}"),
            Self::Agent { name, .. } => name.clone(),
        }
    }

    /// Returns the id of the token an agent holder acts through, or [`None`] for a member and for
    /// an agent whose token is not known.
    #[must_use]
    pub fn token_id(&self) -> Option<&str> {
        match self {
            Self::Agent { token_id, .. } => token_id.as_deref(),
            Self::Human { .. } => None,
        }
    }

    /// Returns whether `other` is the same holder. An agent with no token id matches an agent of
    /// the same name.
    #[must_use]
    pub fn is_same_as(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Agent {
                    token_id: None,
                    name,
                },
                Self::Agent {
                    name: other_name, ..
                },
            ) => name == other_name,
            _ => self == other,
        }
    }

    /// Returns whether `other` acts through the same credential: the same token id for an agent
    /// and the same account id for a member. The name an agent sent never counts, and an agent
    /// with no token id matches no one.
    #[must_use]
    pub fn is_same_credential(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Human { id }, Self::Human { id: other }) => id == other,
            (
                Self::Agent {
                    token_id: Some(token),
                    ..
                },
                Self::Agent {
                    token_id: Some(other),
                    ..
                },
            ) => token == other,
            _ => false,
        }
    }
}

/// The variant of an [`OwnerHolder`] as stored.
#[derive(Copy, Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OwnerHolderKind {
    /// A member account.
    Human,
    /// An agent.
    Agent,
}

/// An [`OwnerHolder`] as one flat record with a `kind` tag and the fields its variants use.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct OwnerHolderWire {
    /// Which variant the record holds.
    kind: OwnerHolderKind,
    /// The member's user id of a human.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    /// The id of the token that grabbed the task, for an agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    token_id: Option<String>,
    /// The name an agent sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

impl From<OwnerHolder> for OwnerHolderWire {
    fn from(holder: OwnerHolder) -> Self {
        match holder {
            OwnerHolder::Human { id } => Self {
                kind: OwnerHolderKind::Human,
                id: Some(id),
                token_id: None,
                name: None,
            },
            OwnerHolder::Agent { token_id, name } => Self {
                kind: OwnerHolderKind::Agent,
                id: None,
                token_id,
                name: Some(name),
            },
        }
    }
}

impl TryFrom<OwnerHolderWire> for OwnerHolder {
    type Error = &'static str;

    fn try_from(wire: OwnerHolderWire) -> Result<Self, Self::Error> {
        match wire.kind {
            OwnerHolderKind::Human => wire
                .id
                .map(|id| Self::Human { id })
                .ok_or("a human owner needs an id"),
            OwnerHolderKind::Agent => wire
                .name
                .map(|name| Self::Agent {
                    token_id: wire.token_id,
                    name,
                })
                .ok_or("an agent owner needs a name"),
        }
    }
}

/// Returns whether a lease ending at `end` still holds at `now`. A lease with no end always holds,
/// and an unparseable end counts as lapsed.
fn lease_holds(end: Option<&str>, now: DateTime<Utc>) -> bool {
    end.is_none_or(|end| DateTime::parse_from_rfc3339(end).is_ok_and(|end| end > now))
}

/// The one holder of a task, with the lease that lets someone else grab it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Owner {
    /// Who holds the task.
    pub holder: OwnerHolder,
    /// RFC3339 time the lease ends, or null for a lease that never ends. The task is free to
    /// grab once it has passed, and the owner stays named.
    #[serde(default)]
    pub lease_expires_at: Option<String>,
    /// A short label for the role an agent plays, as sent with its grab, or null. Pomb stores it
    /// as given and never parses the agent's name.
    #[serde(default)]
    pub role: Option<String>,
    /// RFC3339 time the holder last changed, kept across renewals. Null when unknown.
    #[serde(default)]
    pub since: Option<String>,
}

impl Owner {
    /// Returns whether the lease still holds at `now`. A lease with no end always holds, and an
    /// unparseable end counts as lapsed.
    #[must_use]
    pub fn is_live(&self, now: DateTime<Utc>) -> bool {
        lease_holds(self.lease_expires_at.as_deref(), now)
    }

    /// Returns the text that ends a message about the lease: `" until END"`, or nothing for a
    /// lease that never ends.
    #[must_use]
    pub fn until_suffix(&self) -> String {
        self.lease_expires_at
            .as_ref()
            .map(|end| format!(" until {end}"))
            .unwrap_or_default()
    }

    /// Returns the owner a task with these holders gets: the live claim's holder, else the
    /// responsible actor, else the first member, else none. A claim carries its lease over. Only
    /// the migration of an older file and the import of an older export hold a claim.
    #[must_use]
    pub fn from_holders(
        claim: Option<&TaskClaim>,
        responsible: Option<&Responsible>,
        member_ids: &[String],
        now: DateTime<Utc>,
    ) -> Option<Self> {
        let unleased = |holder| Self {
            holder,
            lease_expires_at: None,
            role: None,
            since: None,
        };
        if let Some(claim) = claim.filter(|claim| claim.is_live(now)) {
            return Some(Self {
                holder: OwnerHolder::Agent {
                    token_id: None,
                    name: claim.claimant.clone(),
                },
                lease_expires_at: Some(claim.expires_at.clone()),
                role: None,
                since: None,
            });
        }
        let human = |id: &String| unleased(OwnerHolder::Human { id: id.clone() });
        match responsible {
            Some(Responsible::Member { id }) => Some(human(id)),
            Some(Responsible::Session { name }) => Some(unleased(OwnerHolder::Agent {
                token_id: None,
                name: name.clone(),
            })),
            None => member_ids.first().map(human),
        }
    }
}

/// Most seats one board or one task holds.
pub const MAX_SEATS: usize = 20;

/// A seat a board offers: a name and the standard role that sits in it, as in `code (reviewer)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SeatSlot {
    /// The seat's name, such as `code`.
    pub name: String,
    /// The name of the standard role that sits in the seat.
    pub role: String,
}

impl SeatSlot {
    /// Most characters in a seat's name.
    pub const MAX_NAME_CHARS: usize = 50;

    /// Returns the slot with its name and role trimmed, or why it is refused: a blank or long
    /// name, a name holding a slash, or a role that is not a standard one.
    pub fn normalized(self) -> Result<Self, String> {
        let name = self.name.trim().to_string();
        if name.is_empty() {
            return Err("a seat needs a name".to_string());
        }
        if name.chars().count() > Self::MAX_NAME_CHARS {
            return Err(format!(
                "a seat name holds at most {} characters",
                Self::MAX_NAME_CHARS
            ));
        }
        if name.contains('/') {
            return Err("a seat name cannot hold a slash".to_string());
        }
        let role = self.role.trim().to_string();
        if !STANDARD_ROLES.iter().any(|standard| standard.name == role) {
            return Err(format!("unknown role \"{role}\""));
        }
        Ok(Self { name, role })
    }

    /// Returns `slots` normalized, or why they are refused: more than [`MAX_SEATS`], a refused
    /// slot, or a name listed twice.
    pub fn normalize_all(slots: Vec<Self>) -> Result<Vec<Self>, String> {
        if slots.len() > MAX_SEATS {
            return Err(format!("a board holds at most {MAX_SEATS} seats"));
        }
        let mut kept: Vec<Self> = Vec::with_capacity(slots.len());
        for slot in slots {
            let slot = slot.normalized()?;
            if kept
                .iter()
                .any(|held| held.name.eq_ignore_ascii_case(&slot.name))
            {
                return Err(format!("seat \"{}\" is listed twice", slot.name));
            }
            kept.push(slot);
        }
        Ok(kept)
    }
}

/// A reviewer's answer on a card.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SeatVerdict {
    /// The reviewer accepts the card.
    Approved,
    /// The reviewer wants a change before the card goes on.
    ChangesNeeded,
}

/// One seat on a card: who holds it, how long, and what they answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Seat {
    /// The seat's name, which is unique on the card.
    pub name: String,
    /// The name of the standard role that sits in the seat.
    pub role: String,
    /// The one taker of the seat, or null while it is open.
    #[serde(default)]
    pub holder: Option<OwnerHolder>,
    /// RFC3339 time the holder's lease ends, or null.
    #[serde(default)]
    pub lease_expires_at: Option<String>,
    /// Whether the seat waits rather than works: true after a verdict and after ask again, false
    /// while a holder works.
    #[serde(default)]
    pub idle: bool,
    /// The holder's answer, `approved` or `changes_needed`, or null before one. Ask again clears
    /// a `changes_needed` answer to null and keeps an `approved` one.
    #[serde(default)]
    pub verdict: Option<SeatVerdict>,
    /// The free text the holder sent with the verdict, or null before one. Ask again clears it
    /// only with a `changes_needed` verdict.
    #[serde(default)]
    pub revision: Option<String>,
}

impl Seat {
    /// Returns an open seat for `slot`.
    #[must_use]
    pub fn open(slot: &SeatSlot) -> Self {
        Self {
            name: slot.name.clone(),
            role: slot.role.clone(),
            holder: None,
            lease_expires_at: None,
            idle: false,
            verdict: None,
            revision: None,
        }
    }

    /// Returns whether `holder` holds the seat at `now` with a lease that still holds.
    #[must_use]
    pub fn is_held_by(&self, holder: &OwnerHolder, now: DateTime<Utc>) -> bool {
        self.holder.as_ref() == Some(holder) && lease_holds(self.lease_expires_at.as_deref(), now)
    }

    /// Returns whether the holder is at work at `now`: the seat has a holder whose lease holds,
    /// who is not waiting after an ask again and has not answered.
    #[must_use]
    pub fn is_busy(&self, now: DateTime<Utc>) -> bool {
        self.holder.is_some()
            && !self.idle
            && self.verdict.is_none()
            && lease_holds(self.lease_expires_at.as_deref(), now)
    }

    /// Returns whether another taker may sit in the seat at `now` without taking over: it has no
    /// holder, or its holder is at work and the lease has lapsed. A holder that answered, or that
    /// waits after an ask again, keeps the seat. Only the credential holding it takes it again,
    /// whatever agent name the request sends.
    #[must_use]
    pub fn is_takeable(&self, now: DateTime<Utc>) -> bool {
        self.holder.is_none() || (!self.idle && !lease_holds(self.lease_expires_at.as_deref(), now))
    }

    /// Sits `holder` in the seat with `lease_expires_at`, which starts a new review: the verdict
    /// and revision of the last one go.
    pub fn sit(&mut self, holder: OwnerHolder, lease_expires_at: Option<String>) {
        self.holder = Some(holder);
        self.lease_expires_at = lease_expires_at;
        self.idle = false;
        self.verdict = None;
        self.revision = None;
    }

    /// Records the holder's `verdict` and `revision`. The seat then waits with no lease and keeps
    /// its holder.
    pub fn answer(&mut self, verdict: SeatVerdict, revision: Option<String>) {
        self.verdict = Some(verdict);
        self.revision = revision;
        self.idle = true;
        self.lease_expires_at = None;
    }

    /// Sends a seat that answered Changes needed back to waiting with no verdict and no revision,
    /// and returns whether it did.
    pub fn reset_changes_needed(&mut self) -> bool {
        if self.verdict != Some(SeatVerdict::ChangesNeeded) {
            return false;
        }
        self.verdict = None;
        self.revision = None;
        self.idle = true;
        true
    }
}

/// The parts of a stored task its board card and its calendar entry show. The description is
/// read as a preview, the comments and attachments as counts, and the history and metadata are
/// skipped, so a board renders without holding them.
#[derive(Clone, Debug, Deserialize)]
pub struct TaskCard {
    /// The task's id.
    pub id: String,
    /// The column the task sits in.
    pub column_id: String,
    /// The swimlane the task sits in, or null when it has none.
    pub swimlane_id: Option<String>,
    /// The task's name.
    pub name: String,
    /// The start of the description, at most [`TaskCard::DESCRIPTION_PREVIEW_CHARS`] characters
    /// and an ellipsis when it is longer.
    #[serde(deserialize_with = "description_preview")]
    pub description: String,
    /// Legacy size in pomodori, which colors a task without a color id.
    pub size: i64,
    /// Sort position within the task's cell.
    pub position: f64,
    /// RFC3339 time the task was created.
    pub created_at: String,
    /// RFC3339 time the task reached a done column, or null.
    pub completed_at: Option<String>,
    /// Minutes logged on the task, filled in from its time entries after it is read.
    #[serde(skip)]
    pub total_minutes: i64,
    /// Per-board task color id, or null for rows written before colors existed.
    #[serde(default)]
    pub color_id: Option<String>,
    /// Checklist subtasks (KanbanFlow parity).
    #[serde(default)]
    pub subtasks: Vec<Subtask>,
    /// Override date used when the column groups tasks by date.
    #[serde(default)]
    pub grouping_date: Option<String>,
    /// First day of the task's timeline as `YYYY-MM-DD`, set together with `timeline_end`, or
    /// null when the task has no timeline.
    #[serde(default)]
    pub timeline_start: Option<String>,
    /// Last day of the task's timeline as `YYYY-MM-DD`, never before `timeline_start`, or null.
    #[serde(default)]
    pub timeline_end: Option<String>,
    /// Watch flag (KanbanFlow parity: task More menu "Watch").
    #[serde(default)]
    pub watched: bool,
    /// Labels attached via the Labels sub-dialog (KanbanFlow parity).
    #[serde(default)]
    pub labels: Vec<String>,
    /// Due date/time as RFC3339, or null when the task has no due date.
    #[serde(default)]
    pub due_at: Option<String>,
    /// Hour-based time estimate, or null when no estimate is set.
    #[serde(default)]
    pub estimate_hours: Option<f64>,
    /// Points estimate, or null when none is set.
    #[serde(default)]
    pub points: Option<f64>,
    /// The task's number such as "PS-1", or null.
    #[serde(default)]
    pub number: Option<String>,
    /// How the due date repeats, or null.
    #[serde(default, deserialize_with = "repeat_or_legacy")]
    pub due_repeat: Option<RepeatSchedule>,
    /// Whether the due date was marked done.
    #[serde(default)]
    pub due_done: bool,
    /// The column the task should reach by its due date, or null.
    #[serde(default)]
    pub due_target_column_id: Option<String>,
    /// RFC3339 time the task entered its current column, or null.
    #[serde(default)]
    pub column_entered_at: Option<String>,
    /// How many comments the task holds.
    #[serde(default, deserialize_with = "count_items")]
    pub comments: usize,
    /// How many attachments the task holds.
    #[serde(default, deserialize_with = "count_items")]
    pub attachments: usize,
    /// The id of the image attachment shown as the task's cover, or null.
    #[serde(default)]
    pub cover_id: Option<String>,
    /// Whether the task is a plain task or an epic.
    #[serde(default)]
    pub kind: TaskKind,
    /// Whether someone closed the epic.
    #[serde(default)]
    pub closed: bool,
    /// Links this task holds: its `blocked_by` and `related` links.
    #[serde(default)]
    pub links: Vec<TaskLink>,
    /// The one holder of the task, or null.
    #[serde(default)]
    pub owner: Option<Owner>,
    /// Owner fence, which each new owner grab advances, and 0 until the first grab.
    #[serde(default)]
    pub claim_fence: u64,
    /// The review seats of the task.
    #[serde(default)]
    pub seats: Vec<Seat>,
    /// Custom field values by field key.
    #[serde(default)]
    pub fields: serde_json::Map<String, serde_json::Value>,
}

impl TaskCard {
    /// Most characters of a description a card keeps.
    pub const DESCRIPTION_PREVIEW_CHARS: usize = 200;

    /// Returns whether the task's kind holds work.
    #[must_use]
    pub fn is_work(&self) -> bool {
        self.kind.is_work()
    }

    /// Returns the owner whose lease holds at `now`. No owner holds while the owner fence is 0.
    #[must_use]
    pub fn live_owner(&self, now: DateTime<Utc>) -> Option<&Owner> {
        self.owner
            .as_ref()
            .filter(|owner| self.claim_fence > 0 && owner.is_live(now))
    }
}

impl From<&TaskRow> for TaskCard {
    fn from(row: &TaskRow) -> Self {
        Self {
            id: row.id.clone(),
            column_id: row.column_id.clone(),
            swimlane_id: row.swimlane_id.clone(),
            name: row.name.clone(),
            description: preview(&row.description),
            size: row.size,
            position: row.position,
            created_at: row.created_at.clone(),
            completed_at: row.completed_at.clone(),
            total_minutes: row.total_minutes,
            color_id: row.color_id.clone(),
            subtasks: row.subtasks.clone(),
            grouping_date: row.grouping_date.clone(),
            timeline_start: row.timeline_start.clone(),
            timeline_end: row.timeline_end.clone(),
            watched: row.watched,
            labels: row.labels.clone(),
            due_at: row.due_at.clone(),
            estimate_hours: row.estimate_hours,
            points: row.points,
            number: row.number.clone(),
            due_repeat: row.due_repeat.clone(),
            due_done: row.due_done,
            due_target_column_id: row.due_target_column_id.clone(),
            column_entered_at: row.column_entered_at.clone(),
            comments: row.comments.len(),
            attachments: row.attachments.len(),
            cover_id: row.cover_id.clone(),
            kind: row.kind,
            closed: row.closed,
            links: row.links.clone(),
            owner: row.owner.clone(),
            claim_fence: row.claim_fence,
            seats: row.seats.clone(),
            fields: row.fields.clone(),
        }
    }
}

/// What a board's calendar feed reads of a task.
#[derive(Clone, Debug, Deserialize)]
pub struct FeedTask {
    /// The task's id.
    pub id: String,
    /// The task's name.
    pub name: String,
    /// The column the task sits in.
    pub column_id: String,
    /// The swimlane the task sits in, or null for the board's main lane.
    #[serde(default)]
    pub swimlane_id: Option<String>,
    /// Due date/time as RFC3339, or null when the task has no due date.
    #[serde(default)]
    pub due_at: Option<String>,
    /// How the due date repeats, or null.
    #[serde(default, deserialize_with = "repeat_or_legacy")]
    pub due_repeat: Option<RepeatSchedule>,
    /// The due instant of the latest repeat copy, or null before the first copy.
    #[serde(default)]
    pub repeat_last_at: Option<String>,
    /// The task's kind.
    #[serde(default)]
    pub kind: TaskKind,
}

/// What links and their checks read of the task a link names.
#[derive(Clone, Debug, Deserialize)]
pub struct TaskHead {
    /// The task's id.
    pub id: String,
    /// The task's name.
    pub name: String,
    /// The column the task sits in.
    pub column_id: String,
    /// Per-board task color id, or null for rows written before colors existed.
    #[serde(default)]
    pub color_id: Option<String>,
    /// The legacy size, which names the color of a row without a color id.
    #[serde(default)]
    pub size: i64,
    /// Links this task holds: its `blocked_by`, `related` and `parent` links.
    #[serde(default)]
    pub links: Vec<TaskLink>,
    /// Whether the task is a plain task or an epic.
    #[serde(default)]
    pub kind: TaskKind,
    /// Whether someone closed the epic.
    #[serde(default)]
    pub closed: bool,
    /// The labels attached to the task.
    #[serde(default)]
    pub labels: Vec<String>,
}

/// What the timer and its reports show of the task a time entry is logged on.
#[derive(Clone, Debug, Deserialize)]
pub struct TaskBrief {
    /// The task's name.
    pub name: String,
    /// The column the task sits in.
    pub column_id: String,
    /// Per-board task color id, or null for rows written before colors existed.
    #[serde(default)]
    pub color_id: Option<String>,
    /// The swimlane the task sits in, or null for a task in the board's main lane.
    #[serde(default)]
    pub swimlane_id: Option<String>,
    /// The board the task sits on, filled in after it is read.
    #[serde(skip)]
    pub board_id: String,
}

/// Returns `text` cut to [`TaskCard::DESCRIPTION_PREVIEW_CHARS`] characters, with an ellipsis
/// when it was longer.
fn preview(text: &str) -> String {
    let mut chars = text.char_indices();
    match chars.nth(TaskCard::DESCRIPTION_PREVIEW_CHARS) {
        None => text.to_string(),
        Some((end, _)) => {
            let kept = &text[..end];
            format!("{kept}…")
        }
    }
}

/// Reads a description as its [`preview`], without keeping the rest.
fn description_preview<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    struct Preview;

    impl Visitor<'_> for Preview {
        type Value = String;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a description")
        }

        fn visit_str<E: de::Error>(self, text: &str) -> Result<String, E> {
            Ok(preview(text))
        }
    }

    deserializer.deserialize_str(Preview)
}

/// Reads a list as the number of entries it holds, without keeping them.
fn count_items<'de, D>(deserializer: D) -> Result<usize, D::Error>
where
    D: Deserializer<'de>,
{
    struct Count;

    impl<'de> Visitor<'de> for Count {
        type Value = usize;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a list")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<usize, A::Error> {
            let mut count = 0;
            while items.next_element::<IgnoredAny>()?.is_some() {
                count += 1;
            }
            Ok(count)
        }
    }

    deserializer.deserialize_seq(Count)
}

/// A task shape that sits in a column and has a kind.
pub trait ColumnTask {
    /// Returns whether the task's kind holds work.
    #[must_use]
    fn holds_work(&self) -> bool;

    /// Returns the id of the column the task sits in.
    #[must_use]
    fn column(&self) -> &str;

    /// Returns the task's estimate in hours, `None` when unset.
    #[must_use]
    fn estimate_hours(&self) -> Option<f64>;

    /// Returns the task's estimate in whole minutes, 0 when unset.
    #[must_use]
    fn estimate_minutes(&self) -> i64 {
        (self.estimate_hours().unwrap_or(0.0) * 60.0).round() as i64
    }
}

impl ColumnTask for TaskRow {
    fn holds_work(&self) -> bool {
        self.is_work()
    }

    fn column(&self) -> &str {
        &self.column_id
    }

    fn estimate_hours(&self) -> Option<f64> {
        self.estimate_hours
    }
}

impl<T> ColumnTask for &T
where
    T: ColumnTask,
{
    fn holds_work(&self) -> bool {
        (**self).holds_work()
    }

    fn column(&self) -> &str {
        (**self).column()
    }

    fn estimate_hours(&self) -> Option<f64> {
        (**self).estimate_hours()
    }
}

impl ColumnTask for TaskCard {
    fn holds_work(&self) -> bool {
        self.is_work()
    }

    fn column(&self) -> &str {
        &self.column_id
    }

    fn estimate_hours(&self) -> Option<f64> {
        self.estimate_hours
    }
}

/// Yields the tasks of `tasks` that hold work, leaving epics out.
pub fn work_tasks<T: ColumnTask>(tasks: &[T]) -> impl Iterator<Item = &T> {
    tasks.iter().filter(|task| task.holds_work())
}

/// Yields the tasks of `tasks` that hold work and sit in column `column_id`.
pub fn column_work_tasks<'a, T: ColumnTask>(
    tasks: &'a [T],
    column_id: &'a str,
) -> impl Iterator<Item = &'a T> {
    work_tasks(tasks).filter(move |task| task.column() == column_id)
}

impl TaskRow {
    /// Returns whether the task's kind holds work.
    #[must_use]
    pub fn is_work(&self) -> bool {
        self.kind.is_work()
    }

    /// Returns the owner whose lease holds at `now`. No owner holds while the owner fence is 0.
    #[must_use]
    pub fn live_owner(&self, now: DateTime<Utc>) -> Option<&Owner> {
        self.owner
            .as_ref()
            .filter(|owner| self.claim_fence > 0 && owner.is_live(now))
    }

    /// Returns false when `fence` is given, an owner lease holds the task, and `fence` is not the
    /// task's latest.
    pub fn fence_allows(&self, fence: Option<u64>) -> bool {
        let held = self.live_owner(Utc::now()).is_some();
        match fence {
            Some(fence) if held => self.claim_fence == fence,
            _ => true,
        }
    }

    /// Returns [`TooLong`] for the first text this row holds past its [`TextCap`] that differs
    /// from `before`, the row as stored. Text a row already held stays, so an older row past a
    /// cap that was added later can still be written.
    pub fn check_caps(&self, before: Option<&Self>) -> Result<(), TooLong> {
        let changed = |now: &str, then: Option<&str>| then != Some(now);
        if changed(&self.name, before.map(|row| row.name.as_str())) {
            TextCap::TASK_NAME.check(&self.name)?;
        }
        if changed(
            &self.description,
            before.map(|row| row.description.as_str()),
        ) {
            TextCap::DESCRIPTION.check(&self.description)?;
        }
        check_labels(&self.labels, before.map(|row| row.labels.as_slice()))?;
        for subtask in &self.subtasks {
            let held =
                before.and_then(|row| row.subtasks.iter().find(|held| held.id == subtask.id));
            if changed(&subtask.name, held.map(|held| held.name.as_str())) {
                TextCap::SUBTASK_NAME.check(&subtask.name)?;
            }
        }
        Ok(())
    }
}

/// Value type of a custom field.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    Text,
    Multiline,
    Number,
    Bool,
    Select,
    Multiselect,
    Table,
}

impl FieldKind {
    /// Parses a wire name such as `multiselect`.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "text" => Some(Self::Text),
            "multiline" => Some(Self::Multiline),
            "number" => Some(Self::Number),
            "bool" => Some(Self::Bool),
            "select" => Some(Self::Select),
            "multiselect" => Some(Self::Multiselect),
            "table" => Some(Self::Table),
            _ => None,
        }
    }

    /// Wire name, e.g. `multiselect`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Multiline => "multiline",
            Self::Number => "number",
            Self::Bool => "bool",
            Self::Select => "select",
            Self::Multiselect => "multiselect",
            Self::Table => "table",
        }
    }

    /// True for the kinds whose values come from `options`.
    pub fn has_options(self) -> bool {
        matches!(self, Self::Select | Self::Multiselect)
    }

    /// True for the kinds a table column may hold.
    pub fn is_column_kind(self) -> bool {
        matches!(
            self,
            Self::Text | Self::Number | Self::Bool | Self::Select | Self::Multiselect
        )
    }
}

/// Most rows a table field value holds.
pub const MAX_TABLE_ROWS: usize = 200;

/// What a JSON list of columns or rows becomes when it cannot serialize.
const EMPTY_JSON_LIST: &str = "[]";

/// One typed column of a table field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FieldColumn {
    /// Dotted lowercase key with the same rules as a field key; unique within the table.
    pub key: String,
    pub label: String,
    /// One of `text`, `number`, `bool`, `select` or `multiselect`.
    pub kind: FieldKind,
    /// Choices for `select` and `multiselect`; empty otherwise.
    pub options: Vec<String>,
    /// Whether every row must hold a value for this column.
    pub required: bool,
}

/// Who edits a custom field: people in the task dialog, or programs only.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FieldOwner {
    User,
    System,
}

impl FieldOwner {
    /// Wire name: `user` or `system`.
    pub fn name(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::System => "system",
        }
    }
}

/// Characters that break a line: `\n`, `\r`, NEL (U+0085), and the
/// Unicode line and paragraph separators (U+2028, U+2029).
pub const LINE_BREAKS: [char; 5] = ['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'];

/// True when `text` contains any of [`LINE_BREAKS`].
pub fn has_line_break(text: &str) -> bool {
    text.contains(LINE_BREAKS)
}

/// Longest custom field key, in characters.
pub const MAX_FIELD_KEY_LEN: usize = 64;

/// True when `key` is dotted lowercase segments, each starting with a
/// letter (`^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)*$`), at most 64 chars.
pub fn valid_field_key(key: &str) -> bool {
    key.len() <= MAX_FIELD_KEY_LEN
        && key.split('.').all(|segment| {
            let mut chars = segment.chars();
            chars.next().is_some_and(|c| c.is_ascii_lowercase())
                && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
}

/// A custom field defined on one board.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FieldDefRow {
    pub id: String,
    pub board_id: String,
    pub key: String,
    pub label: String,
    pub kind: FieldKind,
    pub options: Vec<String>,
    /// Typed columns of a `table` field; empty for every other kind.
    #[serde(default)]
    pub columns: Vec<FieldColumn>,
    pub default: Option<serde_json::Value>,
    pub required: bool,
    pub owner: FieldOwner,
    pub position: i64,
    /// RFC3339.
    pub created_at: String,
}

impl FieldColumn {
    /// Returns the columns as JSON for the editors in the dialog and the settings page.
    pub fn list_json(columns: &[Self]) -> String {
        serde_json::to_string(columns).unwrap_or_else(|_| EMPTY_JSON_LIST.to_string())
    }

    /// Returns the rows of a table value as JSON, or `[]` for any other value.
    pub fn rows_json(value: Option<&Value>) -> String {
        match value {
            Some(rows @ Value::Array(_)) => rows.to_string(),
            _ => EMPTY_JSON_LIST.to_string(),
        }
    }
}

impl FieldDefRow {
    /// Checks a non-null value against the field's kind, options and columns
    /// and returns it as stored (multiselect choices deduplicated). The error
    /// says what was expected, without the key.
    pub fn check_value(&self, value: &Value) -> Result<Value, String> {
        check_kind_value(self.kind, &self.options, &self.columns, value)
    }

    /// Returns [`TooLong`] for the label, option or table column past its [`TextCap`].
    pub fn check_caps(&self) -> Result<(), TooLong> {
        TextCap::FIELD_NAME.check(&self.label)?;
        TextCap::FIELD_OPTIONS.check_count(&self.options)?;
        for option in &self.options {
            TextCap::FIELD_OPTION.check(option)?;
        }
        TextCap::FIELD_COLUMNS.check_count(&self.columns)?;
        for column in &self.columns {
            TextCap::FIELD_COLUMN_NAME.check(&column.label)?;
            TextCap::FIELD_OPTIONS.check_count(&column.options)?;
            for option in &column.options {
                TextCap::FIELD_OPTION.check(option)?;
            }
        }
        Ok(())
    }

    /// True when a required field counts as done: filled in, and valid for
    /// the field as defined now (a choice its options no longer list is
    /// not).
    pub fn is_complete(&self, value: Option<&serde_json::Value>) -> bool {
        Self::is_filled(value) && value.is_some_and(|value| self.check_value(value).is_ok())
    }

    /// True when a value counts as filled in for the `required` hint.
    pub fn is_filled(value: Option<&serde_json::Value>) -> bool {
        match value {
            None | Some(serde_json::Value::Null) => false,
            Some(serde_json::Value::String(text)) => !text.trim().is_empty(),
            Some(serde_json::Value::Array(items)) => !items.is_empty(),
            Some(_) => true,
        }
    }
}

/// An event a webhook can subscribe to.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum WebhookEvent {
    /// A task was created.
    TaskCreated,
    /// A task was changed.
    TaskChanged,
    /// A task was deleted.
    TaskDeleted,
    /// A deleted task was restored.
    TaskRestored,
    /// A comment was created.
    CommentCreated,
    /// A comment was changed.
    CommentChanged,
    /// A comment was deleted.
    CommentDeleted,
}

impl WebhookEvent {
    /// Every event, in the order the settings list them.
    pub const ALL: [Self; 7] = [
        Self::TaskCreated,
        Self::TaskChanged,
        Self::TaskDeleted,
        Self::TaskRestored,
        Self::CommentCreated,
        Self::CommentChanged,
        Self::CommentDeleted,
    ];

    /// Returns the name the API and the payload spell.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::TaskCreated => "taskCreated",
            Self::TaskChanged => "taskChanged",
            Self::TaskDeleted => "taskDeleted",
            Self::TaskRestored => "taskRestored",
            Self::CommentCreated => "commentCreated",
            Self::CommentChanged => "commentChanged",
            Self::CommentDeleted => "commentDeleted",
        }
    }

    /// Returns the name the settings show.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::TaskCreated => "Task created",
            Self::TaskChanged => "Task changed",
            Self::TaskDeleted => "Task deleted",
            Self::TaskRestored => "Task restored",
            Self::CommentCreated => "Comment created",
            Self::CommentChanged => "Comment changed",
            Self::CommentDeleted => "Comment deleted",
        }
    }
}

/// A webhook that calls a URL when events happen on one board.
#[derive(Clone, Serialize, Deserialize)]
pub struct WebhookRow {
    /// The webhook's id.
    pub id: String,
    /// The board the webhook belongs to.
    pub board_id: String,
    /// The name the settings show.
    pub name: String,
    /// The `http` or `https` URL the webhook calls.
    pub url: String,
    /// The events the webhook receives, each once.
    pub events: Vec<WebhookEvent>,
    /// The column whose events the webhook receives, or absent for every column.
    pub column_id: Option<String>,
    /// Whether the webhook receives events.
    pub enabled: bool,
    /// Hex of the random bytes that sign deliveries.
    pub secret: String,
    /// RFC3339.
    pub created_at: String,
    /// RFC3339 time of the last delivery dropped because the callback address is not public, or
    /// absent when none was or the URL changed since.
    #[serde(default)]
    pub last_refused_at: Option<String>,
}

/// An address that turns mail forwarded to Pomb into tasks on one board.
#[derive(Clone, Serialize, Deserialize)]
pub struct InboundAddressRow {
    /// The address's id.
    pub id: String,
    /// The board the address belongs to.
    pub board_id: String,
    /// The name the settings show.
    pub name: String,
    /// Lowercase letters, digits and hyphens that start the address, or empty for none.
    pub prefix: String,
    /// The column a task made from mail lands in.
    pub column_id: String,
    /// Hex SHA-256 of the address, which is never stored itself.
    pub token_hash: String,
    /// RFC3339.
    pub created_at: String,
    /// The color of the board a task made from mail gets, or none for the board default.
    #[serde(default)]
    pub color_id: Option<String>,
    /// The labels a task made from mail gets.
    #[serde(default)]
    pub labels: Vec<String>,
    /// The names of the subtasks a task made from mail gets.
    #[serde(default)]
    pub subtasks: Vec<String>,
    /// Whether a task made from mail names its sender.
    #[serde(default)]
    pub add_sender: bool,
    /// The file name patterns an attachment must match to be taken, where `*` matches any run of
    /// characters, or empty to take every attachment.
    #[serde(default)]
    pub attachment_allow: Vec<String>,
    /// The file name patterns that leave an attachment out, where `*` matches any run of
    /// characters.
    #[serde(default)]
    pub attachment_deny: Vec<String>,
    /// Whether a line break of an HTML body is kept in the text made from it.
    #[serde(default)]
    pub html_line_breaks: bool,
    /// Whether the text made from the HTML body is preferred over the text body.
    #[serde(default)]
    pub html_over_text: bool,
}

impl fmt::Debug for InboundAddressRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InboundAddressRow")
            .field("id", &self.id)
            .field("board_id", &self.board_id)
            .field("name", &self.name)
            .field("prefix", &self.prefix)
            .field("column_id", &self.column_id)
            .field("token_hash", &"<redacted>")
            .field("created_at", &self.created_at)
            .field("color_id", &self.color_id)
            .field("labels", &self.labels)
            .field("subtasks", &self.subtasks)
            .field("add_sender", &self.add_sender)
            .field("attachment_allow", &self.attachment_allow)
            .field("attachment_deny", &self.attachment_deny)
            .field("html_line_breaks", &self.html_line_breaks)
            .field("html_over_text", &self.html_over_text)
            .finish()
    }
}

/// An identity an agent acts as: a name and the permissions a token issued as it starts from.
/// The id never changes, so a rename leaves every grant and every token that names the role intact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRoleRow {
    /// The role's id, generated once.
    pub id: String,
    /// The account the role belongs to.
    pub account_id: String,
    /// Lowercase letters, digits and hyphens, unique on the account.
    pub name: String,
    /// The permissions a token issued as the role starts from.
    pub permissions: BTreeSet<Permission>,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds of the last rename or template change.
    pub updated_at: i64,
    /// How many tokens the role has issued, which numbers the next `agent-N` label and never
    /// falls.
    #[serde(default)]
    pub issued: u64,
    /// The standard role this one stands for, which the standard role moves read instead of the
    /// name. [`None`] for a role that stands in for none.
    #[serde(default)]
    pub standard: Option<StandardKey>,
    /// Whether the role holds the all grant, which covers every permission an all grant holds, the
    /// ones added later included. `permissions` stays beside it as the set stored with the role.
    #[serde(default)]
    pub all: bool,
}

impl AgentRoleRow {
    /// Most characters a role's name holds.
    pub const MAX_NAME_CHARS: usize = 32;

    /// Returns every permission the role holds: the stored set, plus the all grant when the role
    /// holds one.
    #[must_use]
    pub fn effective_permissions(&self) -> BTreeSet<Permission> {
        let mut held = self.permissions.clone();
        if self.all {
            held.extend(Permission::all_grant());
        }
        held
    }

    /// Returns whether `name` is 1 to [`Self::MAX_NAME_CHARS`] lowercase letters, digits and
    /// hyphens.
    #[must_use]
    pub fn valid_name(name: &str) -> bool {
        (1..=Self::MAX_NAME_CHARS).contains(&name.len())
            && name
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    }
}

/// The grant of one agent role on one board of the role's account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRoleGrantRow {
    /// The account that owns the role and the board.
    pub account_id: String,
    /// The granted role.
    pub role_id: String,
    /// The board the role is granted on.
    pub board_id: String,
}

/// A dashboard of one account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardRow {
    /// The dashboard's id, generated once.
    pub id: String,
    /// The account the dashboard belongs to.
    pub account_id: String,
    /// The trimmed name, 1 to [`DashboardRow::MAX_NAME_CHARS`] characters.
    pub name: String,
    /// Unix seconds.
    pub created_at: i64,
    /// The widgets in the order they flow on the page.
    #[serde(default)]
    pub widgets: Vec<DashboardWidget>,
}

/// One widget on a dashboard.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardWidget {
    /// The widget's id, generated once.
    pub id: String,
    /// The trimmed name, 1 to [`DashboardWidget::MAX_NAME_CHARS`] characters.
    pub name: String,
    /// Where the widget flows among its dashboard's widgets, counting from 0.
    pub position: u32,
    /// How many rows tall the widget is, 1 to [`DashboardWidget::MAX_SIZE`].
    pub rows: u8,
    /// How many columns wide the widget is, 1 to [`DashboardWidget::MAX_SIZE`].
    pub cols: u8,
    /// What the widget shows.
    pub data: WidgetData,
}

impl DashboardWidget {
    /// Most characters a widget's name holds.
    pub const MAX_NAME_CHARS: usize = 100;
    /// Most rows tall, and most columns wide, a widget is.
    pub const MAX_SIZE: u8 = 4;

    /// Returns `name` trimmed when it holds 1 to [`Self::MAX_NAME_CHARS`] characters, otherwise
    /// [`None`].
    #[must_use]
    pub fn clean_name(name: &str) -> Option<&str> {
        let name = name.trim();
        (1..=Self::MAX_NAME_CHARS)
            .contains(&name.chars().count())
            .then_some(name)
    }

    /// Returns whether `size` is 1 to [`Self::MAX_SIZE`].
    #[must_use]
    pub fn valid_size(size: u8) -> bool {
        (1..=Self::MAX_SIZE).contains(&size)
    }
}

/// What a dashboard widget shows, by kind.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetData {
    /// Markdown text, rendered like a description.
    Markdown {
        /// The markdown source, at most [`WidgetData::MAX_TEXT_CHARS`] characters.
        text: String,
    },
    /// A board with the columns and the swimlane to show of it.
    Board(BoardWidgetData),
}

impl WidgetData {
    /// Most characters a markdown widget's text holds.
    pub const MAX_TEXT_CHARS: usize = 20_000;
}

/// The board a board widget shows, and which of its columns and swimlanes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardWidgetData {
    /// The board the widget shows.
    pub board_id: String,
    /// The columns of that board the widget shows, in the order they were picked, none twice.
    pub column_ids: Vec<String>,
    /// The one swimlane of that board the widget shows.
    pub swimlane_id: String,
    /// What the widget is for, at most [`BoardWidgetData::MAX_DESCRIPTION_CHARS`] characters,
    /// empty when none was written.
    #[serde(default)]
    pub description: String,
    /// The cards the widget keeps, every condition it sets at once.
    #[serde(default)]
    pub filter: WidgetFilter,
    /// What the widget's cards show, from the board's column settings or from its own choices.
    #[serde(default)]
    pub display: WidgetDisplay,
}

impl BoardWidgetData {
    /// Most characters a board widget's description holds.
    pub const MAX_DESCRIPTION_CHARS: usize = 500;
}

/// Where a board widget takes what its cards show from.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DisplayMode {
    /// Each column's own settings on the board.
    #[default]
    Board,
    /// The widget's own choice for each column that has one.
    Custom,
}

/// What the cards of a board widget show.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct WidgetDisplay {
    /// Where the choices come from.
    #[serde(default)]
    pub mode: DisplayMode,
    /// The widget's choice for each of its columns by column id, which `custom` mode reads and
    /// which is empty in `board` mode. A column with no entry follows the board.
    #[serde(default)]
    pub columns: BTreeMap<String, ColumnDisplay>,
}

/// What the cards of one column show, as the column's settings dialog stores each choice.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ColumnDisplay {
    /// `show` or `hide`.
    #[serde(default)]
    pub description: String,
    /// `show` or `hide`.
    #[serde(default)]
    pub labels: String,
    /// `hide`, `next_1` to `next_5`, `unfinished` or `show`.
    #[serde(default)]
    pub subtasks: String,
    /// `overdue`, `active_7d` or `show`.
    #[serde(default)]
    pub due_dates: String,
}

impl ColumnDisplay {
    /// The choices a column offers for its due dates.
    pub const DUE_DATES: [&'static str; 3] = ["overdue", "active_7d", "show"];
    /// Most unfinished subtasks a "next N" choice lists.
    pub const MAX_NEXT: usize = 5;
    /// The choices a column offers for its description and its labels.
    pub const TOGGLES: [&'static str; 2] = ["show", "hide"];

    /// Reads the N of a "next_N" subtasks choice, for N from 1 to [`Self::MAX_NEXT`].
    #[must_use]
    pub fn next_count(choice: &str) -> Option<usize> {
        choice
            .strip_prefix("next_")
            .and_then(|n| n.parse().ok())
            .filter(|n| (1..=Self::MAX_NEXT).contains(n))
    }

    /// Returns whether every choice is one the column's settings dialog offers.
    #[must_use]
    pub fn is_offered(&self) -> bool {
        let subtasks = self.subtasks.as_str();
        Self::TOGGLES.contains(&self.description.as_str())
            && Self::TOGGLES.contains(&self.labels.as_str())
            && (matches!(subtasks, "hide" | "unfinished" | "show")
                || Self::next_count(subtasks).is_some())
            && Self::DUE_DATES.contains(&self.due_dates.as_str())
    }
}

/// The conditions a board widget's cards meet, which a card meets all of at once. A condition
/// left out keeps every card.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct WidgetFilter {
    /// The id of a color of the board.
    #[serde(default)]
    pub color_id: Option<String>,
    /// A label some card of the board carries.
    #[serde(default)]
    pub label: Option<String>,
}

impl DashboardRow {
    /// Most characters a dashboard's name holds.
    pub const MAX_NAME_CHARS: usize = 100;
    /// Most widgets a dashboard holds.
    pub const MAX_WIDGETS: usize = 30;

    /// Returns `name` trimmed when it holds 1 to [`Self::MAX_NAME_CHARS`] characters, otherwise
    /// [`None`].
    #[must_use]
    pub fn clean_name(name: &str) -> Option<&str> {
        let name = name.trim();
        (1..=Self::MAX_NAME_CHARS)
            .contains(&name.chars().count())
            .then_some(name)
    }
}

/// One event waiting to be delivered to one webhook.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutboxRow {
    /// The row's key: a zero-padded sequence number, so the oldest row sorts first.
    pub id: String,
    /// The webhook the event is for.
    pub webhook_id: String,
    /// The board the webhook belongs to.
    pub board_id: String,
    /// What happened.
    pub event: WebhookEvent,
    /// The JSON payload, serialized once so every delivery sends the same bytes.
    pub body: String,
    /// RFC3339 time the event was queued.
    pub created_at: String,
    /// Count of failed deliveries.
    pub attempts: u32,
    /// RFC3339 time from which the event may be delivered, or absent when it may be at once.
    pub next_attempt_at: Option<String>,
}

impl fmt::Debug for WebhookRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebhookRow")
            .field("id", &self.id)
            .field("board_id", &self.board_id)
            .field("name", &self.name)
            .field("url", &self.url)
            .field("events", &self.events)
            .field("column_id", &self.column_id)
            .field("enabled", &self.enabled)
            .field("secret", &"<redacted>")
            .field("created_at", &self.created_at)
            .field("last_refused_at", &self.last_refused_at)
            .finish()
    }
}

/// Checks a non-null value against a kind with its options and columns, and returns it as stored.
fn check_kind_value(
    kind: FieldKind,
    options: &[String],
    columns: &[FieldColumn],
    value: &Value,
) -> Result<Value, String> {
    let option = |choice: &str| {
        if options.iter().any(|o| o == choice) {
            Ok(())
        } else {
            Err(format!("\"{choice}\" is not an option"))
        }
    };
    match (kind, value) {
        (FieldKind::Text, Value::String(text)) if has_line_break(text) => {
            Err("text must be a single line; use a multiline field".into())
        }
        (FieldKind::Text | FieldKind::Multiline, Value::String(text)) => TextCap::FIELD_VALUE
            .check(text)
            .map(|()| value.clone())
            .map_err(|refusal| refusal.to_string()),
        (FieldKind::Text | FieldKind::Multiline, _) => Err("expected a string".into()),
        (FieldKind::Number, Value::Number(_)) => Ok(value.clone()),
        (FieldKind::Number, _) => Err("expected a number".into()),
        (FieldKind::Bool, Value::Bool(_)) => Ok(value.clone()),
        (FieldKind::Bool, _) => Err("expected true or false".into()),
        (FieldKind::Select, Value::String(choice)) => option(choice).map(|_| value.clone()),
        (FieldKind::Select, _) => Err("expected one option as a string".into()),
        (FieldKind::Multiselect, Value::Array(items)) => {
            let mut chosen: Vec<Value> = Vec::new();
            for item in items {
                let Value::String(choice) = item else {
                    return Err("expected an array of options".into());
                };
                option(choice)?;
                if !chosen.contains(item) {
                    chosen.push(item.clone());
                }
            }
            Ok(Value::Array(chosen))
        }
        (FieldKind::Multiselect, _) => Err("expected an array of options".into()),
        (FieldKind::Table, Value::Array(rows)) => check_table_rows(columns, rows),
        (FieldKind::Table, _) => Err("expected an array of rows".into()),
    }
}

/// Checks the rows of a table value, keeping their order, and returns them as stored.
fn check_table_rows(columns: &[FieldColumn], rows: &[Value]) -> Result<Value, String> {
    if rows.len() > MAX_TABLE_ROWS {
        return Err(format!(
            "at most {MAX_TABLE_ROWS} rows are allowed, got {}",
            rows.len()
        ));
    }
    rows.iter()
        .enumerate()
        .map(|(index, row)| check_table_row(columns, index, row))
        .collect::<Result<Vec<_>, _>>()
        .map(Value::Array)
}

/// Checks one row against the columns. The error names the row and column, e.g. `rows[1].on`.
fn check_table_row(columns: &[FieldColumn], index: usize, row: &Value) -> Result<Value, String> {
    let Value::Object(cells) = row else {
        return Err(format!("rows[{index}]: expected an object"));
    };
    if let Some(key) = cells
        .keys()
        .find(|key| !columns.iter().any(|column| column.key == **key))
    {
        return Err(format!("rows[{index}].{key}: unknown column"));
    }
    let mut stored = serde_json::Map::new();
    for column in columns {
        match cells.get(&column.key) {
            None | Some(Value::Null) if column.required => {
                return Err(format!("rows[{index}].{}: is required", column.key));
            }
            None | Some(Value::Null) => {}
            Some(cell) => {
                let cell = check_kind_value(column.kind, &column.options, &[], cell)
                    .map_err(|why| format!("rows[{index}].{}: {why}", column.key))?;
                stored.insert(column.key.clone(), cell);
            }
        }
    }
    Ok(Value::Object(stored))
}

/// A lease an older binary stored on a task, which a migration and an archive import map to the
/// owner.
#[derive(Clone, Debug, Deserialize)]
pub struct TaskClaim {
    pub claimant: String,
    /// RFC3339.
    pub expires_at: String,
}

impl TaskClaim {
    /// True while `expires_at` is not in the past at `now`. An unparseable
    /// `expires_at` counts as expired.
    pub fn is_live(&self, now: DateTime<Utc>) -> bool {
        DateTime::parse_from_rfc3339(&self.expires_at).is_ok_and(|at| at >= now)
    }
}

/// The unit a repeating due date steps by.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RepeatKind {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

impl RepeatKind {
    /// Returns the singular unit name, such as `week`.
    #[must_use]
    fn unit(self) -> &'static str {
        match self {
            Self::Daily => "day",
            Self::Weekly => "week",
            Self::Monthly => "month",
            Self::Yearly => "year",
        }
    }
}

/// A day of the week a weekly repeat falls on.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum RepeatWeekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl RepeatWeekday {
    /// Returns the same day as a [`chrono::Weekday`].
    #[must_use]
    pub fn to_chrono(self) -> chrono::Weekday {
        match self {
            Self::Mon => chrono::Weekday::Mon,
            Self::Tue => chrono::Weekday::Tue,
            Self::Wed => chrono::Weekday::Wed,
            Self::Thu => chrono::Weekday::Thu,
            Self::Fri => chrono::Weekday::Fri,
            Self::Sat => chrono::Weekday::Sat,
            Self::Sun => chrono::Weekday::Sun,
        }
    }

    /// Returns the two-letter iCalendar day name, such as `MO`.
    #[must_use]
    pub fn ical(self) -> &'static str {
        match self {
            Self::Mon => "MO",
            Self::Tue => "TU",
            Self::Wed => "WE",
            Self::Thu => "TH",
            Self::Fri => "FR",
            Self::Sat => "SA",
            Self::Sun => "SU",
        }
    }

    /// Returns the lowercase three-letter name, such as `mon`.
    #[must_use]
    fn name(self) -> &'static str {
        match self {
            Self::Mon => "mon",
            Self::Tue => "tue",
            Self::Wed => "wed",
            Self::Thu => "thu",
            Self::Fri => "fri",
            Self::Sat => "sat",
            Self::Sun => "sun",
        }
    }
}

/// How a task's due date repeats.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RepeatSchedule {
    /// The unit the schedule steps by.
    pub kind: RepeatKind,
    /// How many units pass between two instances, from 1 to 99. Absent means 1.
    #[serde(default = "RepeatSchedule::default_interval")]
    pub interval: u32,
    /// The days of the week a weekly schedule falls on, in week order. Empty means the due date's
    /// own weekday, and any other kind must leave it empty.
    #[serde(default)]
    pub weekdays: Vec<RepeatWeekday>,
    /// The last day an instance may fall on, as `YYYY-MM-DD`, or null for no end.
    #[serde(default)]
    pub end_date: Option<String>,
    /// The id of a column on the task's board that a copy of the task starts in, or null for the
    /// task's own column.
    #[serde(default)]
    pub start_column_id: Option<String>,
}

impl RepeatSchedule {
    /// Most units that may pass between two instances.
    pub const MAX_INTERVAL: u32 = 99;

    /// Returns the interval a schedule gets when it names none.
    #[must_use]
    fn default_interval() -> u32 {
        1
    }

    /// Returns the schedule that steps by `interval` units of `kind`, with no weekdays, end or
    /// start column.
    #[must_use]
    pub fn every(kind: RepeatKind, interval: u32) -> Self {
        Self {
            kind,
            interval,
            weekdays: Vec::new(),
            end_date: None,
            start_column_id: None,
        }
    }

    /// Reads the text an older binary stored as a repeat, such as `every week` or
    /// `every 3 days`, and returns [`None`] for text it does not know.
    #[must_use]
    pub fn from_legacy(text: &str) -> Option<Self> {
        let text = text.trim().to_lowercase();
        let (kind, interval) = match text.as_str() {
            "every day" | "daily" => (RepeatKind::Daily, 1),
            "every week" | "weekly" => (RepeatKind::Weekly, 1),
            "every month" | "monthly" => (RepeatKind::Monthly, 1),
            "every year" | "yearly" | "annually" => (RepeatKind::Yearly, 1),
            other => {
                let (count, unit) = other.strip_prefix("every ")?.split_once(' ')?;
                let kind = match unit {
                    "days" => RepeatKind::Daily,
                    "weeks" => RepeatKind::Weekly,
                    "months" => RepeatKind::Monthly,
                    "years" => RepeatKind::Yearly,
                    _ => return None,
                };
                (kind, count.parse::<u32>().ok()?)
            }
        };
        (1..=Self::MAX_INTERVAL)
            .contains(&interval)
            .then(|| Self::every(kind, interval))
    }

    /// Returns the schedule with its weekdays sorted and without repeats, or the reason it is
    /// invalid. The start column is checked against the board where the schedule is stored.
    ///
    /// # Errors
    ///
    /// Returns the reason when the interval is outside 1 to 99, weekdays sit on a schedule that
    /// is not weekly, or the end date is not a real `YYYY-MM-DD` day.
    pub fn checked(mut self) -> Result<Self, String> {
        if !(1..=Self::MAX_INTERVAL).contains(&self.interval) {
            return Err(format!(
                "repeat interval must be from 1 to {}",
                Self::MAX_INTERVAL
            ));
        }
        if !self.weekdays.is_empty() && self.kind != RepeatKind::Weekly {
            return Err("repeat weekdays need a weekly repeat".to_string());
        }
        self.weekdays.sort_unstable();
        self.weekdays.dedup();
        if let Some(end) = &self.end_date {
            let day = chrono::NaiveDate::parse_from_str(end.trim(), "%Y-%m-%d")
                .map_err(|_| "repeat end_date must be a real day written YYYY-MM-DD")?;
            self.end_date = Some(day.format("%Y-%m-%d").to_string());
        }
        self.start_column_id = self
            .start_column_id
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty());
        Ok(self)
    }

    /// Returns the last day an instance may fall on, or [`None`] without an end.
    #[must_use]
    pub fn end_day(&self) -> Option<chrono::NaiveDate> {
        chrono::NaiveDate::parse_from_str(self.end_date.as_deref()?, "%Y-%m-%d").ok()
    }

    /// Returns the instances after `due`, in `due`'s own offset, that fall on or before the day
    /// `last`, or without a bound when `last` is [`None`]. A monthly or yearly instance counts
    /// from `due` so a month end holds, and a weekly schedule with weekdays falls on them in every
    /// nth week from the one that holds `due`.
    #[must_use]
    pub fn occurrences(
        &self,
        due: DateTime<FixedOffset>,
        last: Option<NaiveDate>,
    ) -> Occurrences<'_> {
        Occurrences {
            schedule: self,
            due,
            last,
            step: 0,
        }
    }

    /// Returns the latest instance after `due_at` that is at or before `now`, counting in the
    /// offset of `due_at`, and stops at the end date. Returns [`None`] when `due_at` is not RFC
    /// 3339 or no instance is due yet.
    #[must_use]
    pub fn latest_through(
        &self,
        due_at: &str,
        now: DateTime<Utc>,
    ) -> Option<DateTime<FixedOffset>> {
        let due = DateTime::parse_from_rfc3339(due_at).ok()?;
        let today = now.with_timezone(due.offset()).date_naive();
        let last = self.end_day().map_or(today, |end| end.min(today));
        self.occurrences(due, Some(last))
            .take_while(|instance| *instance <= now)
            .last()
    }

    /// Returns the schedule as words, such as `every 2 weeks on mon, wed until 2026-12-31`.
    #[must_use]
    pub fn label(&self) -> String {
        let unit = self.kind.unit();
        let mut label = match self.interval {
            1 => format!("every {unit}"),
            interval => format!("every {interval} {unit}s"),
        };
        if !self.weekdays.is_empty() {
            let days: Vec<&str> = self.weekdays.iter().map(|day| day.name()).collect();
            label.push_str(&format!(" on {}", days.join(", ")));
        }
        if let Some(end) = &self.end_date {
            label.push_str(&format!(" until {end}"));
        }
        label
    }
}

/// The instances of a [`RepeatSchedule`] after a due date, from [`RepeatSchedule::occurrences`].
#[derive(Clone, Debug)]
pub struct Occurrences<'a> {
    /// The schedule that sets the steps.
    schedule: &'a RepeatSchedule,
    /// The due date the steps count from.
    due: DateTime<FixedOffset>,
    /// The last day an instance may fall on, or null for no bound.
    last: Option<NaiveDate>,
    /// The number of days or units the walk has stepped past the due date.
    step: u32,
}

impl Occurrences<'_> {
    /// Returns the `step`th instance of the due date, counted from it so a month end holds.
    #[must_use]
    fn instance(&self, step: u32) -> Option<DateTime<FixedOffset>> {
        let units = step.checked_mul(self.schedule.interval)?;
        match self.schedule.kind {
            RepeatKind::Daily => self.due.checked_add_days(Days::new(u64::from(units))),
            RepeatKind::Weekly => self.due.checked_add_days(Days::new(7 * u64::from(units))),
            RepeatKind::Monthly => self.due.checked_add_months(Months::new(units)),
            RepeatKind::Yearly => self
                .due
                .checked_add_months(Months::new(units.checked_mul(12)?)),
        }
    }

    /// Returns whether a weekly schedule with weekdays falls on `day`.
    #[must_use]
    fn falls_on(&self, day: NaiveDate) -> bool {
        let weeks =
            (Self::week_start(day) - Self::week_start(self.due.date_naive())).num_days() / 7;
        weeks % i64::from(self.schedule.interval) == 0
            && self
                .schedule
                .weekdays
                .iter()
                .any(|weekday| weekday.to_chrono() == day.weekday())
    }

    /// Returns the Monday of the week that holds `day`.
    #[must_use]
    fn week_start(day: NaiveDate) -> NaiveDate {
        day - Days::new(u64::from(day.weekday().num_days_from_monday()))
    }
}

impl Iterator for Occurrences<'_> {
    type Item = DateTime<FixedOffset>;

    fn next(&mut self) -> Option<Self::Item> {
        let on_weekdays =
            self.schedule.kind == RepeatKind::Weekly && !self.schedule.weekdays.is_empty();
        loop {
            self.step = self.step.checked_add(1)?;
            let next = if on_weekdays {
                self.due.checked_add_days(Days::new(u64::from(self.step)))
            } else {
                self.instance(self.step)
            };
            let Some(next) = next else {
                self.step = u32::MAX;
                return None;
            };
            let day = next.date_naive();
            if self.last.is_some_and(|last| day > last) {
                self.step = u32::MAX;
                return None;
            }
            if on_weekdays && !self.falls_on(day) {
                continue;
            }
            return Some(next);
        }
    }
}

/// Reads a stored repeat, which an older binary wrote as text such as `every week`, as a
/// schedule, and text it does not know as no repeat.
///
/// # Errors
///
/// Returns the deserializer's error when the value is neither text, null nor a schedule object.
pub fn repeat_or_legacy<'de, D>(deserializer: D) -> Result<Option<RepeatSchedule>, D::Error>
where
    D: Deserializer<'de>,
{
    struct Repeat;

    impl<'de> Visitor<'de> for Repeat {
        type Value = Option<RepeatSchedule>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a repeat schedule, repeat text or null")
        }

        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_str<E: de::Error>(self, text: &str) -> Result<Self::Value, E> {
            Ok(RepeatSchedule::from_legacy(text))
        }

        fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
            RepeatSchedule::deserialize(de::value::MapAccessDeserializer::new(map)).map(Some)
        }
    }

    deserializer.deserialize_any(Repeat)
}

/// What a task is: a plain task, or an epic that groups children.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    /// A plain task.
    #[default]
    Task,
    /// A task that groups child cards and holds no work of its own.
    Epic,
}

impl TaskKind {
    /// Returns whether the kind holds work. Every count, limit, claim and readiness check uses it.
    #[must_use]
    pub fn is_work(self) -> bool {
        self == Self::Task
    }

    /// Returns the wire name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Epic => "epic",
        }
    }
}

/// Relationship between two tasks. `blocks` is never stored: it is the
/// blocker's view of a `blocked_by` link held by the blocked task. `parent` is held by a child and
/// targets its umbrella, and `child` is never stored: it is the umbrella's view of it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    BlockedBy,
    Blocks,
    Related,
    Parent,
    Child,
}

impl LinkKind {
    /// Returns the kind a task sees for a link of this kind held by another task that targets it:
    /// `blocks` for `blocked_by`, `child` for `parent`, and the kind itself otherwise.
    #[must_use]
    pub fn seen_by_target(self) -> Self {
        match self {
            Self::BlockedBy => Self::Blocks,
            Self::Parent => Self::Child,
            other => other,
        }
    }

    /// Returns true for `blocked_by` and `related`.
    #[must_use]
    pub fn is_relation(self) -> bool {
        matches!(self, Self::BlockedBy | Self::Related)
    }

    /// Returns true for `blocked_by`, the one kind that blocks its holder.
    #[must_use]
    pub fn blocks_holder(self) -> bool {
        matches!(self, Self::BlockedBy)
    }

    /// Returns the words a task shows for a link of this kind, such as `Depends on` for
    /// `blocked_by` and `Umbrella of` for `child`.
    #[must_use]
    pub const fn phrase(self) -> &'static str {
        match self {
            Self::BlockedBy => "Depends on",
            Self::Blocks => "Required by",
            Self::Related => "Relates to",
            Self::Parent => "Part of",
            Self::Child => "Umbrella of",
        }
    }

    /// Returns the wire name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BlockedBy => "blocked_by",
            Self::Blocks => "blocks",
            Self::Related => "related",
            Self::Parent => "parent",
            Self::Child => "child",
        }
    }

    /// Parses a wire name: `blocked_by`, `blocks`, `related`, `parent`, or `child`.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "blocked_by" => Some(Self::BlockedBy),
            "blocks" => Some(Self::Blocks),
            "related" => Some(Self::Related),
            "parent" => Some(Self::Parent),
            "child" => Some(Self::Child),
            _ => None,
        }
    }
}

/// One link between two tasks, as seen from the task it is listed on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TaskLink {
    pub id: String,
    pub kind: LinkKind,
    /// The other task.
    pub target_id: String,
    /// RFC3339.
    pub created_at: String,
    /// The other task's board, filled in when links are listed; never
    /// stored, since the other task can move between boards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_id: Option<String>,
    /// Id of the API token that created it, or null for the browser, a system write and any link
    /// stored before the field existed. Without `links.delete`, only that token may delete it.
    #[serde(default)]
    pub token_id: Option<String>,
}

impl TaskRow {
    /// Returns `updated_at`, or `created_at` for rows never written since
    /// the field existed.
    pub fn last_updated(&self) -> &str {
        self.updated_at.as_deref().unwrap_or(&self.created_at)
    }

    /// Returns `column_entered_at`, or `created_at` for a row without the stamp.
    pub fn column_entered_at(&self) -> &str {
        self.column_entered_at
            .as_deref()
            .unwrap_or(&self.created_at)
    }
}

/// How the author of a comment or an event authenticated.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    /// The browser session; also every comment stored before the field
    /// existed.
    #[default]
    User,
    /// An API token, the bootstrap token included.
    ApiToken,
    /// The server acting on its own, such as a background job.
    System,
}

/// Whose credential wrote a comment or a question answer, which only Pomb decides from the
/// credential of the request and never from the request body.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum WriterKind {
    /// The owner's browser session, or a root token the owner marked in the browser as an
    /// integration that answers as him.
    Owner,
    /// Any other credential, and every comment and answer stored before Pomb recorded the kind.
    #[default]
    Agent,
}

impl WriterKind {
    /// Returns the kind as the API names it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Agent => "agent",
        }
    }
}

/// The agent role a token was issued as, recorded with what the token wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RoleStamp {
    /// Id of the agent role the token was issued as, absent for any other actor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_id: Option<String>,
    /// The role's name when the token was issued, absent for any other actor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_name: Option<String>,
    /// The `agent-N` label of the token's issue, absent for any other actor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// One comment on a task (KanbanFlow parity).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TaskComment {
    pub id: String,
    pub author: String,
    pub body: String,
    /// RFC3339.
    pub created_at: String,
    /// Filled in by the server.
    #[serde(default)]
    pub actor_kind: ActorKind,
    /// Whose credential wrote the body: `owner` for the owner's browser session or a token the
    /// owner marked to answer as him, `agent` for every other credential and for a comment stored
    /// before Pomb recorded it. Only Pomb sets it, and an edit sets it to the editor's.
    #[serde(default)]
    pub credential_kind: WriterKind,
    /// Name of the API token that wrote it, or null.
    #[serde(default)]
    pub token_name: Option<String>,
    /// Id of the API token that wrote it, or null. Only that token may edit or delete the
    /// comment without the `admin` scope.
    #[serde(default)]
    pub token_id: Option<String>,
    /// Id of the account that posted the comment, or null for a comment the server wrote, one
    /// imported from a board archive, one written before Pomb stored it, or one another account
    /// edited.
    #[serde(default)]
    pub account_id: Option<String>,
    /// Free-form tag such as "agent", "oracle", "review", or "system";
    /// null when untagged.
    #[serde(default)]
    pub kind: Option<String>,
    /// RFC3339 time of the last edit of the body, or null when never edited.
    #[serde(default)]
    pub edited_at: Option<String>,
    /// The lead token that issued the child token that wrote it, or null.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_token: Option<ParentToken>,
    /// The role the token was issued as.
    #[serde(flatten)]
    pub stamp: RoleStamp,
    /// The reactions the comment holds, one entry per account and emoji, oldest first.
    #[serde(default)]
    pub reactions: Vec<CommentReaction>,
    /// The structured question this comment poses, or null for a plain comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<CommentQuestion>,
    /// The AI review this comment proposes, or null for any other comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal: Option<ReviewProposal>,
}

impl TaskComment {
    /// Returns whether the board owner `owner_id` wrote this comment from a browser session.
    ///
    /// A comment with any token trace or a kind other than User is not. A session comment is the
    /// owner's when its account is `owner_id`, and a comment with no account is the owner's only
    /// when `single_mode` is set, where only the owner holds a session.
    #[must_use]
    pub fn session_by_owner(&self, single_mode: bool, owner_id: &str) -> bool {
        if self.actor_kind != ActorKind::User || self.token_id.is_some() {
            return false;
        }
        match self.account_id.as_deref() {
            Some(account) => account == owner_id,
            None => single_mode,
        }
    }
}

/// Fewest actions a proposal holds.
pub const MIN_PROPOSAL_ACTIONS: usize = 1;

/// Most actions a proposal holds.
pub const MAX_PROPOSAL_ACTIONS: usize = 10;

/// Longest proposal brief, in characters.
pub const MAX_PROPOSAL_BRIEF_CHARS: usize = 1200;

/// Longest proposal action text, in characters.
pub const MAX_PROPOSAL_TEXT_CHARS: usize = 500;

/// Longest proposal action reason, in characters.
pub const MAX_PROPOSAL_REASON_CHARS: usize = 200;

/// Why a text cannot be a part of a proposal.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ProposalTextError {
    /// When the text is blank.
    Blank,
    /// When the text is longer than the most characters its part holds.
    TooLong {
        /// The most characters the part holds.
        max: usize,
    },
    /// When the text holds a URL.
    Url,
}

impl fmt::Display for ProposalTextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Blank => f.write_str("is required"),
            Self::TooLong { max } => write!(f, "must be at most {max} characters"),
            Self::Url => f.write_str("must not hold a URL"),
        }
    }
}

impl std::error::Error for ProposalTextError {}

/// Why a brief and actions cannot make a [`ReviewProposal`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProposalError {
    /// When a text of the proposal is refused.
    Text {
        /// The part of the proposal, such as `brief` or `action 2 text`.
        part: String,
        /// Why the text is refused.
        error: ProposalTextError,
    },
    /// When the proposal holds too few or too many actions.
    Actions,
    /// When a move names a column the caller does not accept.
    Column {
        /// The part of the proposal, such as `action 1 column_id`.
        part: String,
    },
}

impl fmt::Display for ProposalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text { part, error } => write!(f, "proposal {part} {error}"),
            Self::Actions => write!(
                f,
                "proposal actions needs between {MIN_PROPOSAL_ACTIONS} and \
                 {MAX_PROPOSAL_ACTIONS} actions"
            ),
            Self::Column { part } => write!(
                f,
                "proposal {part} names a column that is not on this board"
            ),
        }
    }
}

impl std::error::Error for ProposalError {}

/// Returns `text` trimmed, or the reason it cannot be a part of a proposal when it is blank,
/// longer than `max` characters or holds a URL.
///
/// # Errors
///
/// Returns [`ProposalTextError`] for a blank text, a long one and one holding a URL.
pub fn proposal_text(text: &str, max: usize) -> Result<String, ProposalTextError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(ProposalTextError::Blank);
    }
    if text.chars().count() > max {
        return Err(ProposalTextError::TooLong { max });
    }
    let lower = text.to_lowercase();
    if ["http://", "https://", "www."]
        .iter()
        .any(|scheme| lower.contains(scheme))
    {
        return Err(ProposalTextError::Url);
    }
    Ok(text.to_string())
}

/// A brief and the actions an AI review proposes for a card, and how the owner settled them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ReviewProposal {
    /// What the review found, at most 1200 characters.
    pub brief: String,
    /// The proposed actions in the order they apply, from 1 to 10.
    pub actions: Vec<ProposedAction>,
    /// How the proposal was settled, or null while it is open.
    #[serde(default)]
    pub resolution: Option<ProposalResolution>,
    /// How many untrusted inputs the card held when the proposal was written, counted by the
    /// server then and never changed. A request cannot set it, and it is null for a proposal
    /// written before the server stored it.
    #[serde(default)]
    pub untrusted: Option<u32>,
}

impl ReviewProposal {
    /// Returns whether the proposal takes a settlement: it has no resolution, or its apply was
    /// interrupted.
    #[must_use]
    pub fn takes_settlement(&self) -> bool {
        self.resolution
            .as_ref()
            .is_none_or(|resolution| resolution.status == ProposalStatus::Interrupted)
    }

    /// Returns the open proposal of `brief` and `actions`, each text trimmed and checked against
    /// the limits of the review that writes one.
    ///
    /// `column` answers the column a move goes to, given the id the move names, or [`None`] for a
    /// column the caller refuses.
    ///
    /// # Errors
    ///
    /// Returns the first [`ProposalError`]: a blank, long or URL-holding text, a number of actions
    /// outside the limits, or a move to a column `column` refuses.
    pub fn checked(
        brief: &str,
        actions: Vec<ProposedAction>,
        untrusted: Option<u32>,
        mut column: impl FnMut(&str) -> Option<String>,
    ) -> Result<Self, ProposalError> {
        let text = |text: &str, part: &str, max: usize| {
            proposal_text(text, max).map_err(|error| ProposalError::Text {
                part: part.to_string(),
                error,
            })
        };

        // Check the brief and the number of actions
        let brief = text(brief, "brief", MAX_PROPOSAL_BRIEF_CHARS)?;
        if !(MIN_PROPOSAL_ACTIONS..=MAX_PROPOSAL_ACTIONS).contains(&actions.len()) {
            return Err(ProposalError::Actions);
        }

        // Check each action in order
        let mut checked = Vec::with_capacity(actions.len());
        for (index, action) in actions.into_iter().enumerate() {
            let number = index + 1;
            let reason = |reason: &str| {
                text(
                    reason,
                    &format!("action {number} reason"),
                    MAX_PROPOSAL_REASON_CHARS,
                )
            };
            let body = |body: &str| {
                text(
                    body,
                    &format!("action {number} text"),
                    MAX_PROPOSAL_TEXT_CHARS,
                )
            };
            checked.push(match action {
                ProposedAction::Move {
                    column_id,
                    reason: why,
                } => {
                    let reason = reason(&why)?;
                    let column_id =
                        column(column_id.trim()).ok_or_else(|| ProposalError::Column {
                            part: format!("action {number} column_id"),
                        })?;
                    ProposedAction::Move { column_id, reason }
                }
                ProposedAction::Note { text, reason: why } => ProposedAction::Note {
                    text: body(&text)?,
                    reason: reason(&why)?,
                },
                ProposedAction::AddOutcome { text, reason: why } => ProposedAction::AddOutcome {
                    text: body(&text)?,
                    reason: reason(&why)?,
                },
            });
        }
        Ok(Self {
            brief,
            actions: checked,
            resolution: None,
            untrusted,
        })
    }
}

/// One change a proposal asks for, with the reason for it of at most 200 characters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProposedAction {
    /// Moves the card to a column of its board.
    Move {
        /// The id of the column.
        column_id: String,
        /// The reason for the change, at most 200 characters.
        reason: String,
    },
    /// Adds a comment to the card.
    Note {
        /// The comment text, at most 500 characters.
        text: String,
        /// The reason for the change, at most 200 characters.
        reason: String,
    },
    /// Adds an unticked outcome to the card.
    AddOutcome {
        /// The outcome text, at most 500 characters.
        text: String,
        /// The reason for the change, at most 200 characters.
        reason: String,
    },
}

/// How a proposal was settled.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ProposalResolution {
    /// Where the settlement stands.
    pub status: ProposalStatus,
    /// The numbers, counting from 0, of the actions that ran.
    #[serde(default)]
    pub applied: Vec<u32>,
    /// Why an action was refused and the rest did not run, or null.
    #[serde(default)]
    pub refusal: Option<String>,
    /// RFC3339 time of the settlement.
    pub at: String,
}

/// The refusal an interrupted proposal carries.
pub const INTERRUPTED_REFUSAL: &str = "The server stopped before the apply finished, so some actions may already have run. Dismiss the proposal, or apply it again.";

impl ProposalResolution {
    /// Turns a resolution that is still applying into an interrupted one, keeping the actions that
    /// ran and the time, and returns whether it changed.
    pub fn interrupt(&mut self) -> bool {
        if self.status != ProposalStatus::Applying {
            return false;
        }
        self.status = ProposalStatus::Interrupted;
        self.refusal = Some(INTERRUPTED_REFUSAL.to_string());
        true
    }
}

/// The stages of settling a proposal: claimed and running, finished, turned down, or started and
/// never finished because the server stopped, which leaves it open to settle again.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    /// An apply claimed the proposal and has not recorded its end.
    Applying,
    /// The apply finished, and `applied` lists the actions that ran.
    Applied,
    /// The owner turned the proposal down and nothing ran.
    Dismissed,
    /// The server stopped while the proposal was applying, or an import carried it in that state,
    /// so some actions may have run. It can be dismissed or applied again.
    Interrupted,
}

/// A question an agent posts on a card it cannot move on alone, and the answer it gets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CommentQuestion {
    /// The question.
    pub text: String,
    /// The choices, numbered from 1 in order. At least two.
    pub choices: Vec<QuestionChoice>,
    /// The number of the choice the agent recommends.
    pub recommended: u32,
    /// Why the agent cannot decide alone.
    pub why: String,
    /// Who the question asks: the name of an agent role that holds the board, the username of a
    /// board member, or null for the owner.
    #[serde(default)]
    pub addressee: Option<String>,
    /// The answer, or null while the question is open.
    #[serde(default)]
    pub answer: Option<QuestionAnswer>,
}

impl CommentQuestion {
    /// Returns whether the question asks the owner, which a missing addressee and `owner` both do.
    #[must_use]
    pub fn for_owner(&self) -> bool {
        self.addressee
            .as_deref()
            .is_none_or(|addressee| addressee == OWNER_ADDRESSEE)
    }

    /// Returns the choice numbered `number`, counting from 1.
    #[must_use]
    pub fn choice(&self, number: u32) -> Option<&QuestionChoice> {
        let index = usize::try_from(number).ok()?.checked_sub(1)?;
        self.choices.get(index)
    }
}

/// One choice of a question.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct QuestionChoice {
    /// What picking the choice means.
    pub label: String,
    /// The column the card moves to when this choice is picked, or null when picking it moves
    /// no card.
    #[serde(default)]
    pub column_id: Option<String>,
}

/// How a question was answered. A token's answer for the owner is relayed: it names the token and
/// quotes the owner's own words. A token issued as the addressed role answers for itself and
/// needs no quote, and the addressed member answers in the browser.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct QuestionAnswer {
    /// The number of the choice picked, or null when the answer is an Other text.
    #[serde(default)]
    pub choice: Option<u32>,
    /// The Other text that answered in place of a choice, or null when a choice was picked.
    #[serde(default)]
    pub other: Option<String>,
    /// The username of the account that answered.
    pub answered_by: String,
    /// Whose credential answered: `owner` for the owner's browser session or a token the owner
    /// marked to answer as him, `agent` for every other credential and for an answer stored before
    /// Pomb recorded it. The request never sets it.
    #[serde(default)]
    pub credential_kind: WriterKind,
    /// Name of the API token that answered, or null when an account answered in the browser.
    pub token_name: Option<String>,
    /// The owner's own words a token relayed, or null for a browser answer and for a role
    /// token's own answer that sent none.
    pub quote: Option<String>,
    /// RFC3339.
    pub answered_at: String,
}

/// One account's reaction to a comment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CommentReaction {
    /// One of the five emoji a comment accepts.
    pub emoji: String,
    /// Handle of the account that reacted.
    pub handle: String,
}

impl CommentReaction {
    /// The five emoji a comment accepts as a reaction.
    pub const EMOJI: [&str; 5] = [
        "\u{1F44D}",
        "\u{1F44E}",
        "\u{1F601}",
        "\u{1F389}",
        "\u{2764}\u{FE0F}",
    ];
}

/// One file attachment on a task (KanbanFlow parity). The bytes are stored
/// in a file beside the database named by `id`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TaskAttachment {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub uploaded_by: String,
    /// Name of the API token that uploaded it, or null.
    #[serde(default)]
    pub token_name: Option<String>,
    /// The lead token that issued the child token that uploaded it, or null.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_token: Option<ParentToken>,
    /// The role the token was issued as.
    #[serde(flatten)]
    pub stamp: RoleStamp,
    /// RFC3339.
    pub created_at: String,
    /// Hex SHA-256 of the file's bytes, which an upload since duplicate detection records and an
    /// older attachment or an imported one lacks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// The address of a link attachment, whose file holds the same address, or null for a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// RFC3339 time the current content of a text document was saved, or null for a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_at: Option<String>,
    /// The earlier contents of a text document, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub versions: Vec<AttachmentVersion>,
}

/// Whether a task's image attachment becomes its cover or stops being it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CoverChange {
    /// Makes the attachment the cover.
    Set,
    /// Stops the attachment being the cover.
    Clear,
}

/// An earlier content of a text document, kept in a file beside the database like the document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct AttachmentVersion {
    /// The id of the version, which names its file.
    pub id: String,
    /// The size of the version in bytes.
    pub size: u64,
    /// RFC3339 time this content was saved.
    pub saved_at: String,
}

impl TaskAttachment {
    /// The MIME type of a text document attachment.
    pub const DOCUMENT_MIME: &'static str = "text/markdown";
    /// The MIME type of a link attachment.
    pub const LINK_MIME: &'static str = "text/uri-list";
    /// The most characters a link address holds.
    pub const LINK_URL_MAX_CHARS: usize = 2000;
    /// The most earlier contents a text document keeps, after which the oldest is dropped.
    pub const MAX_VERSIONS: usize = 50;

    /// Returns whether this is a text document.
    #[must_use]
    pub fn is_document(&self) -> bool {
        self.mime == Self::DOCUMENT_MIME
    }

    /// Returns whether this is an image, which can be the task's cover.
    #[must_use]
    pub fn is_image(&self) -> bool {
        self.mime.starts_with("image/")
    }

    /// Returns the ids of the files this attachment keeps: its own and one per earlier version.
    pub fn file_ids(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.id.as_str()).chain(self.versions.iter().map(|v| v.id.as_str()))
    }

    /// Returns the bytes of the files this attachment keeps.
    #[must_use]
    pub fn stored_bytes(&self) -> u64 {
        self.size + self.versions.iter().map(|v| v.size).sum::<u64>()
    }

    /// Returns `url` trimmed, or the reason it cannot be a link: it must be an `http://` or
    /// `https://` address of at most [`Self::LINK_URL_MAX_CHARS`] characters with a host and no
    /// spaces or control characters.
    pub fn link_url(url: &str) -> Result<String, &'static str> {
        let url = url.trim();
        let lower = url.to_ascii_lowercase();
        let rest = lower
            .strip_prefix("https://")
            .or_else(|| lower.strip_prefix("http://"))
            .ok_or("the address must start with http:// or https://")?;
        if rest.is_empty() || rest.starts_with(['/', '?', '#']) {
            return Err("the address needs a host");
        }
        if url.chars().count() > Self::LINK_URL_MAX_CHARS {
            return Err("the address is too long");
        }
        if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("the address must not contain spaces or control characters");
        }
        Ok(url.to_string())
    }

    /// Returns the extension of the file name `name` with its dot (`.txt`), or an empty string if
    /// it has none.
    #[must_use]
    pub fn extension(name: &str) -> &str {
        match name.rfind('.') {
            Some(dot) if dot > 0 && !name[dot..].contains(char::is_whitespace) => &name[dot..],
            _ => "",
        }
    }

    /// Returns `name` with the extension of `current` appended, unless `name` already ends with
    /// it.
    #[must_use]
    pub fn keep_extension(current: &str, name: &str) -> String {
        let extension = Self::extension(current);
        if name.ends_with(extension) {
            name.to_string()
        } else {
            format!("{name}{extension}")
        }
    }
}

/// Who makes a change: the actor recorded on history events and, for an API token, its name.
#[derive(Copy, Clone, Debug)]
pub struct Actor<'a> {
    /// The username, `api-token` for an API token or `system` for the server itself.
    pub name: &'a str,
    /// Name of the API token behind the change, absent for the browser session, the bootstrap
    /// token and the server.
    pub token_name: Option<&'a str>,
    /// How the actor authenticated.
    pub kind: ActorKind,
    /// The token that issued the child token behind the change, absent for any other actor.
    pub parent_token: Option<&'a ParentToken>,
    /// The agent role the token behind the change was issued as, absent for any other actor.
    pub stamp: Option<&'a RoleStamp>,
}

impl Actor<'_> {
    /// Returns the role stamp of the token behind the change, empty for any other actor.
    #[must_use]
    pub fn role_stamp(&self) -> RoleStamp {
        self.stamp.cloned().unwrap_or_default()
    }
}

/// The name of the actor that records a forwarded mail's changes.
pub const EMAIL_ACTOR: &str = "email";

impl Actor<'static> {
    /// Pomb AI, which writes the review comments and applies an accepted proposal.
    pub const AI: Self = Self {
        name: "pomb-ai",
        token_name: None,
        kind: ActorKind::System,
        parent_token: None,
        stamp: None,
    };
    /// The server acting on its own.
    pub const SYSTEM: Self = Self {
        name: "system",
        token_name: None,
        kind: ActorKind::System,
        parent_token: None,
        stamp: None,
    };
}

/// The lead token that issued the child token behind a change, as it was named at the time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ParentToken {
    /// The parent token's id.
    pub id: String,
    /// The parent token's name.
    pub name: String,
}

/// Returns `token_name` for a token that acted alone, and `token_name <- parent` for a child token.
#[must_use]
pub fn delegation_label(token_name: &str, parent: Option<&ParentToken>) -> String {
    match parent {
        Some(parent) => format!("{token_name} <- {}", parent.name),
        None => token_name.to_string(),
    }
}

/// Returns who made a change as a page names them: `role (label)` for a token issued as a role,
/// `actor (token)` for any other token and `actor` for a person or the server.
#[must_use]
pub fn attribution(
    actor: &str,
    token_name: Option<&str>,
    parent: Option<&ParentToken>,
    stamp: &RoleStamp,
) -> String {
    match (
        stamp.role_name.as_deref(),
        stamp.label.as_deref(),
        token_name,
    ) {
        (Some(role), Some(label), _) => format!("{role} ({label})"),
        (Some(role), None, _) => role.to_string(),
        (None, _, Some(name)) => format!("{actor} ({})", delegation_label(name, parent)),
        (None, _, None) => actor.to_string(),
    }
}

/// Returns the full identity of a role token for a hover title: its name, its label and the token
/// that issued it.
#[must_use]
pub fn token_title(token_name: &str, label: Option<&str>, parent: Option<&ParentToken>) -> String {
    let issuer = parent.map(|parent| format!("issued by {}", parent.name));
    [
        Some(token_name.to_string()),
        label.map(str::to_string),
        issuer,
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ")
}

/// Days a deleted task waits in the recycle bin before the daily cleanup deletes it for good.
pub const BIN_RETENTION_DAYS: i64 = 30;

/// A deleted task in the recycle bin, held whole with its time entries, until it is restored or
/// [`BIN_RETENTION_DAYS`] pass.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BinRow {
    /// The task as it was deleted, its links dropped.
    pub task: TaskRow,
    /// The task's time entries.
    pub entries: Vec<TimeEntryRow>,
    /// The board the task was on.
    pub board_id: String,
    /// The account that owns that board.
    pub account_id: String,
    /// Name of the column the task was deleted from.
    pub column_name: String,
    /// Name of the actor that deleted the task.
    pub deleted_by: String,
    /// Unix seconds the task was deleted.
    pub deleted_at: i64,
    /// The links the task held and the links other tasks held to it when it was deleted.
    #[serde(default)]
    pub links: Vec<BinLink>,
}

/// A link a deleted task held or was the target of, kept for its restore.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BinLink {
    /// The task that held the link: the deleted task or the task that linked to it.
    pub holder_id: String,
    /// The link as the holder stored it.
    pub link: TaskLink,
}

impl BinRow {
    /// Returns the Unix second from which the task can no longer be restored.
    #[must_use]
    pub fn expires_at(&self) -> i64 {
        self.deleted_at + BIN_RETENTION_DAYS * SECONDS_PER_DAY
    }
}

/// Counts the identifiers it is given.
macro_rules! count_kinds {
    () => {
        0
    };
    ($head:ident $($tail:ident)*) => {
        1 + count_kinds!($($tail)*)
    };
}

/// Declares `HistoryKind` with its JSON names and docs from one table.
macro_rules! history_kinds {
    ($($variant:ident, $name:literal;)*) => {
        /// What a task history event records.
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
        #[serde(rename_all = "snake_case")]
        pub enum HistoryKind {
            $(
                #[doc = concat!("The `", $name, "` event.")]
                $variant,
            )*
        }

        impl HistoryKind {
            /// Every kind, in declaration order.
            pub const ALL: [Self; count_kinds!($($variant)*)] = [$(Self::$variant),*];

            /// Returns the name the kind has in JSON.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)*
                }
            }
        }
    };
}

history_kinds! {
    Created, "created";
    Moved, "moved";
    BoardUpdated, "board_updated";
    SwimlaneUpdated, "swimlane_updated";
    Deleted, "deleted";
    Restored, "restored";
    Renamed, "renamed";
    DescriptionUpdated, "description_updated";
    EstimateUpdated, "estimate_updated";
    PointsUpdated, "points_updated";
    ColorUpdated, "color_updated";
    LabelsUpdated, "labels_updated";
    DueUpdated, "due_updated";
    DueDoneUpdated, "due_done_updated";
    MembersUpdated, "members_updated";
    ResponsibleUpdated, "responsible_updated";
    GroupingDateUpdated, "grouping_date_updated";
    TimelineUpdated, "timeline_updated";
    SubtaskAdded, "subtask_added";
    SubtaskDeleted, "subtask_deleted";
    SubtaskDone, "subtask_done";
    SubtaskReopened, "subtask_reopened";
    SubtaskRenamed, "subtask_renamed";
    SubtaskDueSet, "subtask_due_set";
    SubtaskDueCleared, "subtask_due_cleared";
    SubtaskMembersUpdated, "subtask_members_updated";
    SubtaskConverted, "subtask_converted";
    TimeLogged, "time_logged";
    TimeEdited, "time_edited";
    TimeDeleted, "time_deleted";
    Comment, "comment";
    CommentAdded, "comment_added";
    CommentEdited, "comment_edited";
    CommentDeleted, "comment_deleted";
    AttachmentAdded, "attachment_added";
    AttachmentRenamed, "attachment_renamed";
    AttachmentEdited, "attachment_edited";
    AttachmentReplaced, "attachment_replaced";
    CoverSet, "cover_set";
    CoverRemoved, "cover_removed";
    AttachmentDeleted, "attachment_deleted";
    LinkAdded, "link_added";
    LinkRemoved, "link_removed";
    Claimed, "claimed";
    ClaimReleased, "claim_released";
    ClaimExpired, "claim_expired";
    OwnerGrabbed, "owner_grabbed";
    OwnerReleased, "owner_released";
    SwimlaneMerged, "swimlane_merged";
    Watched, "watched";
    Unwatched, "unwatched";
    KindChanged, "kind_changed";
    Closed, "closed";
    Reopened, "reopened";
}

impl HistoryKind {
    /// Returns the readable label of the kind.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Created => "Created",
            Self::Moved => "Column",
            Self::BoardUpdated => "Board",
            Self::SwimlaneUpdated => "Swimlane",
            Self::Deleted => "Task deleted",
            Self::Restored => "Task restored",
            Self::Renamed => "Name",
            Self::DescriptionUpdated => "Description",
            Self::EstimateUpdated => "Time estimate",
            Self::PointsUpdated => "Points estimate",
            Self::ColorUpdated => "Color",
            Self::LabelsUpdated => "Labels",
            Self::DueUpdated => "Due date",
            Self::DueDoneUpdated => "Due date done",
            Self::MembersUpdated => "Members",
            Self::ResponsibleUpdated => "Responsible",
            Self::GroupingDateUpdated => "Date group",
            Self::TimelineUpdated => "Timeline",
            Self::SubtaskAdded => "Subtask added",
            Self::SubtaskDeleted => "Subtask deleted",
            Self::SubtaskDone => "Subtask completed",
            Self::SubtaskReopened => "Subtask reopened",
            Self::SubtaskRenamed => "Subtask",
            Self::SubtaskDueSet => "Subtask due date",
            Self::SubtaskDueCleared => "Subtask due date",
            Self::SubtaskMembersUpdated => "Subtask members",
            Self::SubtaskConverted => "Subtask converted",
            Self::TimeLogged => "Time spent",
            Self::TimeEdited => "Time edited",
            Self::TimeDeleted => "Time deleted",
            Self::Comment => "Comment",
            Self::CommentAdded => "Comment",
            Self::CommentEdited => "Comment edited",
            Self::CommentDeleted => "Comment deleted",
            Self::AttachmentAdded => "Attachment added",
            Self::AttachmentRenamed => "Attachment renamed",
            Self::AttachmentEdited => "Attachment edited",
            Self::AttachmentReplaced => "Attachment replaced",
            Self::CoverSet => "Cover image set",
            Self::CoverRemoved => "Cover image removed",
            Self::AttachmentDeleted => "Attachment deleted",
            Self::LinkAdded => "Link added",
            Self::LinkRemoved => "Link removed",
            Self::Claimed => "Claimed",
            Self::ClaimReleased => "Claim released",
            Self::ClaimExpired => "Claim expired",
            Self::OwnerGrabbed => "Owner grabbed",
            Self::OwnerReleased => "Owner released",
            Self::SwimlaneMerged => "Swimlane merged",
            Self::Watched => "Watching",
            Self::Unwatched => "Stopped watching",
            Self::KindChanged => "Kind changed",
            Self::Closed => "Closed",
            Self::Reopened => "Reopened",
        }
    }
}

/// One activity-trail event on a task (KanbanFlow parity: History).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TaskEvent {
    pub id: String,
    /// What the event records.
    pub kind: HistoryKind,
    /// Human-readable one-liner, e.g. "Moved to Done".
    pub detail: String,
    /// The username, `api-token` for an API token or `system` for the server.
    pub actor: String,
    /// RFC3339.
    pub created_at: String,
    /// The column a "created" or "moved" event put the task in, so reports follow renames. Null for
    /// other kinds and for older events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column_id: Option<String>,
    /// Name of the API token that made the change. Null for the browser session, for the
    /// bootstrap token, for the server itself and for older events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_name: Option<String>,
    /// The value the change replaced, cut to a short preview. Null for events that changed no
    /// value and for older events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The value the change set, cut to a short preview. Null for events that changed no value
    /// and for older events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// The lead token that issued the child token that made the change. Null for any other actor
    /// and for older events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_token: Option<ParentToken>,
    /// The role the token was issued as.
    #[serde(flatten)]
    pub stamp: RoleStamp,
    /// Id of the account whose stored-bytes quota this event's bytes count against. Null for the
    /// board owner and for older events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paid_by: Option<String>,
    /// The whole description a description update replaced, uncut. Null for other kinds, for an
    /// update that replaced an empty description and for older events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_description: Option<String>,
}

/// The values a history event replaced and set, before they are cut for storage.
#[derive(Clone, Debug, Default)]
pub struct EventChange {
    /// The value the event replaced, if any.
    pub from: Option<String>,
    /// The value the event set, if any.
    pub to: Option<String>,
}

/// Name history events record for a change an API token made, whichever token.
pub const API_TOKEN_ACTOR: &str = "api-token";

/// What a board event reports.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// A task was created on the board.
    TaskAdded,
    /// A task changed column.
    TaskMoved,
    /// A task's name, size, labels or description changed.
    TaskUpdated,
    /// A comment was added to a task.
    CommentAdded,
    /// A task was deleted into the recycle bin.
    TaskDeleted,
    /// The text of a comment was edited.
    CommentEdited,
}

impl EventKind {
    /// Every kind, in the order the API lists them.
    pub const ALL: [Self; 6] = [
        Self::TaskAdded,
        Self::TaskMoved,
        Self::TaskUpdated,
        Self::CommentAdded,
        Self::TaskDeleted,
        Self::CommentEdited,
    ];

    /// Returns the kind the API calls `name`.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        serde_json::from_value(Value::from(name)).ok()
    }
}

/// One change on a board, as stored under its board and a sequence number.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoardEventRow {
    /// What happened.
    pub kind: EventKind,
    /// The task it happened to.
    pub task_id: String,
    /// The column the task sits in after the change, absent on the board a task left for another
    /// board.
    pub column_id: Option<String>,
    /// The column a [`EventKind::TaskMoved`] event took the task from.
    #[serde(default)]
    pub from_column_id: Option<String>,
    /// The comment a [`EventKind::CommentAdded`] or [`EventKind::CommentEdited`] event reports.
    #[serde(default)]
    pub comment_id: Option<String>,
    /// The new name, when a [`EventKind::TaskUpdated`] event changed it.
    #[serde(default)]
    pub name: Option<String>,
    /// The new size, when a [`EventKind::TaskUpdated`] event changed it.
    #[serde(default)]
    pub size: Option<i64>,
    /// Labels a [`EventKind::TaskUpdated`] event put on the task.
    #[serde(default)]
    pub labels_added: Vec<String>,
    /// Labels a [`EventKind::TaskUpdated`] event took off the task.
    #[serde(default)]
    pub labels_removed: Vec<String>,
    /// How the change's author authenticated.
    pub actor_kind: ActorKind,
    /// Name of the API token that made the change, or null.
    #[serde(default)]
    pub token_name: Option<String>,
    /// The lead token that issued the child token that made the change, or null.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_token: Option<ParentToken>,
    /// The role the token was issued as.
    #[serde(flatten)]
    pub stamp: RoleStamp,
    /// RFC3339.
    pub at: String,
}

impl BoardEventRow {
    /// Returns an event of `kind` on `task`, made by `actor_kind` and `token_name` at `at`, with no
    /// detail.
    #[must_use]
    pub fn new(
        kind: EventKind,
        task: &TaskRow,
        actor_kind: ActorKind,
        token_name: Option<String>,
        at: &str,
    ) -> Self {
        Self {
            kind,
            task_id: task.id.clone(),
            column_id: Some(task.column_id.clone()),
            from_column_id: None,
            comment_id: None,
            name: None,
            size: None,
            labels_added: Vec::new(),
            labels_removed: Vec::new(),
            actor_kind,
            token_name,
            parent_token: None,
            stamp: RoleStamp::default(),
            at: at.to_string(),
        }
    }
}

/// What a notification reports.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NotificationKind {
    /// The account was made a member of a task. Nothing makes one now, and a stored one still
    /// reads.
    TaskAssigned,
    /// A comment was added to a task the account follows.
    CommentAdded,
    /// A task the account follows changed column.
    TaskMoved,
    /// A task the account follows was deleted.
    TaskDeleted,
    /// A column was renamed.
    ColumnRenamed,
    /// A column was deleted.
    ColumnDeleted,
    /// A board was deleted.
    BoardDeleted,
}

impl NotificationKind {
    /// Every kind, in the order the API lists them.
    pub const ALL: [Self; 7] = [
        Self::TaskAssigned,
        Self::CommentAdded,
        Self::TaskMoved,
        Self::TaskDeleted,
        Self::ColumnRenamed,
        Self::ColumnDeleted,
        Self::BoardDeleted,
    ];

    /// Returns the name the kind has in JSON.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TaskAssigned => "task_assigned",
            Self::CommentAdded => "comment_added",
            Self::TaskMoved => "task_moved",
            Self::TaskDeleted => "task_deleted",
            Self::ColumnRenamed => "column_renamed",
            Self::ColumnDeleted => "column_deleted",
            Self::BoardDeleted => "board_deleted",
        }
    }
}

/// One notification of an account, as stored under the account and a sequence number.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NotificationRow {
    /// What happened.
    pub kind: NotificationKind,
    /// The board it happened on.
    pub board_id: String,
    /// The board's name when it happened.
    pub board_name: String,
    /// The task it happened to, absent for a column or board event.
    #[serde(default)]
    pub task_id: Option<String>,
    /// The task's name when it happened.
    #[serde(default)]
    pub task_name: Option<String>,
    /// The column a moved task went to, or the name of a renamed or deleted column.
    #[serde(default)]
    pub detail: Option<String>,
    /// The username, `api-token` or `system` of whoever made the change.
    pub actor: String,
    /// How the change's author authenticated.
    pub actor_kind: ActorKind,
    /// Name of the API token that made the change, or null.
    #[serde(default)]
    pub token_name: Option<String>,
    /// RFC3339.
    pub created_at: String,
    /// Whether the account has read it.
    #[serde(default)]
    pub read: bool,
}

/// One checklist item on a task (KanbanFlow parity: Subtasks section).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Subtask {
    pub id: String,
    pub name: String,
    pub done: bool,
    /// Due date/time as RFC3339. Absent when the subtask has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_at: Option<String>,
    /// Whether the outcome was added by applying an AI review proposal.
    #[serde(default)]
    pub ai: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TimeEntryRow {
    pub id: String,
    pub task_id: String,
    pub minutes: i64,
    /// Precise elapsed seconds. For rows written before this field existed, defaults to 0 and
    /// `minutes` is used for display.
    #[serde(default)]
    pub seconds: i64,
    pub note: String,
    pub started_at: String,
    /// "pomodoro" | "stopwatch" | "short_break" | "long_break" | "manual".
    /// Defaults to "manual" for rows written before this field existed.
    #[serde(default = "default_entry_kind")]
    pub kind: String,
    /// True when a pomodoro/stopwatch session was stopped before finishing.
    #[serde(default)]
    pub interrupted: bool,
    /// Why the session was stopped early, if a reason was given.
    #[serde(default)]
    pub interrupt_reason: Option<String>,
    /// Labels attached via the manual-time / edit-entry dialogs
    /// (KanbanFlow parity). Empty for rows written before labels existed.
    #[serde(default)]
    pub labels: Vec<String>,
    /// Handle of the account that created the entry (for the time-log avatar/name).
    /// Empty for rows written before it was recorded.
    #[serde(default)]
    pub created_by: String,
    /// Break-activity id the session was attributed to. Only meaningful on short_break/long_break
    /// entries, and None when the user picked no activity or the session predates activity logging.
    #[serde(default)]
    pub activity_id: Option<String>,
    /// The account that logged the entry, which also owns an entry without a task.
    #[serde(default)]
    pub account_id: String,
    /// Role the author logged the time in, such as `reviewer`. [`None`] for an entry logged
    /// without one and for a row written before roles existed.
    #[serde(default)]
    pub role: Option<String>,
    /// Name of the API token that logged the entry. [`None`] for a browser session and for a row
    /// written before token names were recorded.
    #[serde(default)]
    pub token_name: Option<String>,
    /// The lead token that issued the child token that logged the entry. [`None`] for any other
    /// author and for an older row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_token: Option<ParentToken>,
    /// Id of the agent role of the token that logged the entry. [`None`] for a roleless token and
    /// for an older row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_id: Option<String>,
    /// The role's name when the token was issued. [`None`] for a roleless token and for an older
    /// row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_name: Option<String>,
    /// What the session cost in millionths of a US dollar, as the author reported it. [`None`]
    /// when none was reported and for an older row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micros: Option<u64>,
    /// Input tokens the session used, as reported. [`None`] when none were reported and for an
    /// older row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    /// Output tokens the session produced, as reported. [`None`] when none were reported and for
    /// an older row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
}

impl TimeEntryRow {
    /// Returns the entry's length in seconds, falling back to `minutes` for
    /// rows written before `seconds` existed.
    pub fn duration_seconds(&self) -> i64 {
        if self.seconds > 0 {
            self.seconds
        } else {
            self.minutes * 60
        }
    }

    /// Returns [`TooLong`] for the first text this entry holds past its [`TextCap`] that differs
    /// from `before`, the entry as stored.
    pub fn check_caps(&self, before: Option<&Self>) -> Result<(), TooLong> {
        if before.is_none_or(|row| row.note != self.note) {
            TextCap::ENTRY_NOTE.check(&self.note)?;
        }
        if let Some(reason) = &self.interrupt_reason
            && before.is_none_or(|row| row.interrupt_reason.as_ref() != Some(reason))
        {
            TextCap::STOP_REASON.check(reason)?;
        }
        check_labels(&self.labels, before.map(|row| row.labels.as_slice()))
    }
}

fn default_entry_kind() -> String {
    EntryKind::Manual.as_str().to_string()
}

// ---- Per-board task colors (KanbanFlow parity) ----

/// One color slot on a board's palette. The hex values are fixed per
/// standard color (see [`STANDARD_COLORS`]); the board config only
/// enables/disables, renames, describes, reorders, and picks the default.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ColorRow {
    pub id: String,
    pub board_id: String,
    /// Standard color value: "yellow" | "green" | "blue" | "red" |
    /// "orange" | "purple" | "magenta" | "cyan" | "brown" | "white".
    pub value: String,
    /// User-facing label (max 50 chars), e.g. "1 Pomodoro".
    pub label: String,
    /// Legend tooltip text; empty when none is set.
    pub description: String,
    pub background_hex: String,
    pub border_hex: String,
    pub light_hex: String,
    /// Whether the task color picker offers this color.
    pub enabled: bool,
    /// Whether new tasks get this color by default.
    pub is_default: bool,
    /// Picker/legend ordering, dense within the board.
    pub sort_order: i64,
}

impl ColorRow {
    /// Returns the row with its hexes taken from the fixed palette.
    ///
    /// Rows stored before a palette correction read back with the current values, and a value
    /// outside the palette keeps its own.
    #[must_use]
    pub fn with_palette_hexes(mut self) -> Self {
        if let Some((background, border, light, _)) = standard_color(&self.value) {
            self.background_hex = background.to_string();
            self.border_hex = border.to_string();
            self.light_hex = light.to_string();
        }
        self
    }
}

/// One standard KanbanFlow color: (value, background, border, light, default label). Hex values are
/// fixed and never user-editable, and borders follow KanbanFlow's taskBorderColor variables.
pub const STANDARD_COLORS: &[(&str, &str, &str, &str, &str)] = &[
    ("yellow", "#ffffe0", "#f5cc00", "#ffffe0", "Yellow"),
    ("green", "#dbffc2", "#59d600", "#e4ffd1", "Green"),
    ("blue", "#cce3ff", "#70b0ff", "#d6e9ff", "Blue"),
    ("red", "#ffccd0", "#ff858f", "#ffe0e3", "Red"),
    ("orange", "#ffeac2", "#faa200", "#ffeac2", "Orange"),
    ("purple", "#eddbff", "#c994ff", "#f2e6ff", "Purple"),
    ("magenta", "#ffe0ff", "#ff85ff", "#ffebff", "Magenta"),
    ("cyan", "#dbffff", "#00d6d6", "#e6ffff", "Cyan"),
    ("brown", "#f6ddcb", "#e49b67", "#f9e8dc", "Brown"),
    ("white", "#fbfbfb", "#d4d4d4", "#fbfbfb", "White"),
];

/// Look up a standard color's fixed hex values by value name.
pub fn standard_color(value: &str) -> Option<(&str, &str, &str, &str)> {
    STANDARD_COLORS
        .iter()
        .find_map(|(v, bg, border, light, _label)| {
            if *v == value {
                Some((*bg, *border, *light, *v))
            } else {
                None
            }
        })
}

/// Most custom colors a board holds, one per internal id from `custom1` to `custom10`.
pub const MAX_CUSTOM_COLORS: usize = 10;

/// Lowest contrast ratio a custom color keeps against black and against gray text.
pub const MIN_TEXT_CONTRAST: f64 = 3.0;

/// The gray the board draws secondary text in.
const GRAY_TEXT: (u8, u8, u8) = (0x66, 0x66, 0x66);

/// Returns the internal id of custom color number `number`, from 1.
#[must_use]
pub fn custom_color_value(number: usize) -> String {
    format!("custom{number}")
}

/// Returns whether `value` is an internal id from `custom1` to `custom10`.
#[must_use]
pub fn is_custom_color(value: &str) -> bool {
    value
        .strip_prefix("custom")
        .filter(|number| {
            !number.starts_with('0') && number.bytes().all(|byte| byte.is_ascii_digit())
        })
        .and_then(|number| number.parse::<usize>().ok())
        .is_some_and(|number| (1..=MAX_CUSTOM_COLORS).contains(&number))
}

/// Reads `hex` as `#rrggbb`, with or without the `#`, and returns its channels.
fn hex_channels(hex: &str) -> Option<(u8, u8, u8)> {
    let digits = hex.strip_prefix('#').unwrap_or(hex);
    if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |at: usize| u8::from_str_radix(&digits[at..at + 2], 16).ok();
    Some((channel(0)?, channel(2)?, channel(4)?))
}

/// Returns `channels` as lowercase `#rrggbb`.
fn channels_hex((red, green, blue): (u8, u8, u8)) -> String {
    format!("#{red:02x}{green:02x}{blue:02x}")
}

/// Returns `hex` as lowercase `#rrggbb`, or [`None`] when it is not a six digit hex color.
#[must_use]
pub fn normalize_hex(hex: &str) -> Option<String> {
    hex_channels(hex.trim()).map(channels_hex)
}

/// Returns the relative luminance of `channels`.
fn luminance((red, green, blue): (u8, u8, u8)) -> f64 {
    let linear = |channel: u8| {
        let value = f64::from(channel) / 255.0;
        if value <= 0.039_28 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue)
}

/// Returns the contrast ratio of `first` against `second`.
fn contrast(first: (u8, u8, u8), second: (u8, u8, u8)) -> f64 {
    let (first, second) = (luminance(first), luminance(second));
    (first.max(second) + 0.05) / (first.min(second) + 0.05)
}

/// Returns the lower contrast ratio of the background `hex` against black text and gray text, or
/// [`None`] when it is not a hex color.
#[must_use]
pub fn text_contrast(hex: &str) -> Option<f64> {
    let channels = hex_channels(hex)?;
    Some(contrast(channels, (0, 0, 0)).min(contrast(channels, GRAY_TEXT)))
}

/// Steps in which [`lighter_hex`] mixes a color toward white.
const LIGHTER_STEPS: u16 = 20;

/// Percent a custom color's border is darkened from its background.
const BORDER_DARKEN_PERCENT: u16 = 25;

/// Percent of white a custom color's light shade mixes into its background.
const LIGHT_TINT_PERCENT: u16 = 40;

/// Returns a lighter `#rrggbb` that keeps [`MIN_TEXT_CONTRAST`], or `hex` itself when it already
/// does.
#[must_use]
pub fn lighter_hex(hex: &str) -> Option<String> {
    let (red, green, blue) = hex_channels(hex)?;
    for step in 0..=LIGHTER_STEPS {
        let mix = |channel: u8| {
            let channel = u16::from(channel);
            (channel + (255 - channel) * step / LIGHTER_STEPS) as u8
        };
        let lighter = channels_hex((mix(red), mix(green), mix(blue)));
        if text_contrast(&lighter)? >= MIN_TEXT_CONTRAST {
            return Some(lighter);
        }
    }
    Some(channels_hex((255, 255, 255)))
}

/// Returns the (background, border, light) hexes of a custom color whose background is `hex`: the
/// border is a darker shade and the light a paler one.
#[must_use]
pub fn custom_color_hexes(hex: &str) -> Option<(String, String, String)> {
    let (red, green, blue) = hex_channels(hex)?;
    let shade = |weight: u16| {
        let mix = |channel: u8, toward: u16| {
            ((u16::from(channel) * (100 - weight) + toward * weight) / 100) as u8
        };
        (mix(red, 0), mix(green, 0), mix(blue, 0))
    };
    let tint = |channel: u8| {
        ((u16::from(channel) * (100 - LIGHT_TINT_PERCENT) + 255 * LIGHT_TINT_PERCENT) / 100) as u8
    };
    Some((
        channels_hex((red, green, blue)),
        channels_hex(shade(BORDER_DARKEN_PERCENT)),
        channels_hex((tint(red), tint(green), tint(blue))),
    ))
}

/// Legacy size -> color value mapping (kept for backward compatibility).
pub fn size_to_color_value(size: i64) -> &'static str {
    match Size::from_i64(size) {
        Size::One => "yellow",
        Size::Two => "green",
        Size::Three => "blue",
        Size::Many => "red",
    }
}

/// Legacy color value -> size mapping (so a color assignment keeps the
/// integer `size` meaningful to old clients).
pub fn color_value_to_size(value: &str) -> i64 {
    match value {
        "yellow" => 1,
        "green" => 2,
        "blue" => 3,
        "red" => 4,
        _ => 1,
    }
}

// ---- Board templates ----

/// A named, reusable board recipe. Its snapshot of the board's colors (all, with their config),
/// columns, swimlanes and tasks is stored apart, so listing templates never reads one.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BoardTemplateRow {
    pub id: String,
    pub name: String,
    pub description: String,
    /// True for the shipped built-in templates (cannot be deleted).
    pub built_in: bool,
    /// The account that saved the template, or [`None`] for a built-in one every account sees.
    #[serde(default)]
    pub owner_id: Option<String>,
    /// Bytes the stored snapshot takes.
    #[serde(default)]
    pub snapshot_bytes: u64,
}

/// The id of an account, or the ownerless id that holds a fresh instance's rows until its first
/// account claims them. It is stored as the bare id, and the ownerless id as an empty string.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AccountId(String);

impl AccountId {
    /// Wraps a stored account id.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// Returns the ownerless id.
    #[must_use]
    pub fn ownerless() -> Self {
        Self(String::new())
    }

    /// Returns whether this is the ownerless id.
    #[must_use]
    pub fn is_ownerless(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns the id as stored.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What an account may do beyond its own boards.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum AccountRole {
    /// Runs the instance: backups and instance settings.
    Admin,
    /// Uses only its own boards.
    Member,
}

impl AccountRole {
    /// Returns the role as stored and as the API names it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Member => "member",
        }
    }
}

/// Whether an account may sign in.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum AccountStatus {
    /// Signs in and works normally.
    Active,
    /// Requested an account and waits for the admin's approval. It signs in to a page that says
    /// so, and reaches nothing else.
    Pending,
    /// Stopped by the admin: it cannot sign in, and its data stays.
    Suspended,
}

impl AccountStatus {
    /// Returns the status as stored and as the API names it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Pending => "pending",
            Self::Suspended => "suspended",
        }
    }
}

/// How a person without an invite link gets an account, chosen by the admin.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum RegistrationMode {
    /// Only an invite link registers an account.
    #[default]
    Invite,
    /// Anyone may request an account, which waits for the admin's approval. Invite links still
    /// register active accounts.
    Request,
}

/// An account: the user that owns boards, tokens and settings.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UserRow {
    /// A UUID, which doubles as the WebAuthn user handle.
    pub id: String,
    /// The account's handle.
    pub username: String,
    /// What the account may do beyond its own boards.
    pub role: AccountRole,
    /// Whether the account may sign in.
    pub status: AccountStatus,
    /// Unix seconds of the account's creation.
    pub created_at: i64,
}

impl UserRow {
    /// Returns the account's id.
    #[must_use]
    pub fn account_id(&self) -> AccountId {
        AccountId::new(self.id.as_str())
    }
}

/// How many accounts an instance serves, chosen with `--mode`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum InstanceMode {
    /// One account, which is the admin.
    Single,
    /// The admin plus the members it invites, each with only its own boards.
    Multi,
}

impl fmt::Display for InstanceMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Single => "single",
            Self::Multi => "multi",
        })
    }
}

/// Instance-wide settings, stored as the `instance` row of the settings table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceSettings {
    /// How many accounts the instance serves.
    pub mode: InstanceMode,
    /// How a person without an invite link gets an account.
    #[serde(default)]
    pub registration: RegistrationMode,
    /// Most accounts that may wait for approval at once. A request to join past it is refused.
    #[serde(default = "InstanceSettings::default_pending_cap")]
    pub pending_cap: u32,
    /// How much each member account may hold, in multi mode.
    #[serde(default)]
    pub quotas: Quotas,
    /// How fast credentials, accounts and client addresses may send requests.
    #[serde(default)]
    pub limits: RateLimits,
    /// When the instance stops taking writes that grow the database.
    #[serde(default)]
    pub disk: DiskLimits,
    /// When member boards nobody uses are deleted.
    #[serde(default)]
    pub prune: PruneSettings,
    /// Unix seconds of the latest change to `prune`, absent while it holds its first settings.
    /// No board is pruned before a full warning period has passed since.
    #[serde(default)]
    pub prune_changed_at: Option<i64>,
    /// Whether first-visit tips are off for every account, whatever each account's own setting.
    #[serde(default)]
    pub disable_tips: bool,
    /// KiB a second that a slotted response or a streamed export must average once its first
    /// seconds have passed.
    #[serde(default = "InstanceSettings::default_send_floor_kib")]
    pub send_floor_kib: u32,
}

impl InstanceSettings {
    /// Most pending accounts an instance takes unless the admin sets another cap.
    pub const DEFAULT_PENDING_CAP: u32 = 100;
    /// KiB a second a send must average unless the admin sets another floor.
    pub const DEFAULT_SEND_FLOOR_KIB: u32 = 64;
    /// Largest pending-account cap the admin may set.
    pub const MAX_PENDING_CAP: u32 = 10_000;
    /// Largest send floor the admin may set, in KiB a second.
    pub const MAX_SEND_FLOOR_KIB: u32 = 1024;
    /// Smallest pending-account cap the admin may set.
    pub const MIN_PENDING_CAP: u32 = 1;
    /// Smallest send floor the admin may set, in KiB a second.
    pub const MIN_SEND_FLOOR_KIB: u32 = 1;

    /// Returns [`InstanceSettings::DEFAULT_PENDING_CAP`], which a stored row without a cap reads.
    fn default_pending_cap() -> u32 {
        Self::DEFAULT_PENDING_CAP
    }

    /// Returns [`InstanceSettings::DEFAULT_SEND_FLOOR_KIB`], which a stored row without a floor
    /// reads.
    fn default_send_floor_kib() -> u32 {
        Self::DEFAULT_SEND_FLOOR_KIB
    }

    /// Returns an error naming `send_floor_kib` when `floor` lies outside the bounds the admin may
    /// set.
    ///
    /// # Errors
    ///
    /// Returns the message the 400 carries when `floor` is out of range.
    pub fn validate_send_floor_kib(floor: u32) -> Result<(), String> {
        check_bound(
            "send_floor_kib",
            floor,
            Self::MIN_SEND_FLOOR_KIB,
            Self::MAX_SEND_FLOOR_KIB,
        )
    }

    /// Replaces the prune settings with `prune`, and records `now` as the time they changed when
    /// they differ from the stored ones.
    pub fn set_prune(&mut self, prune: PruneSettings, now: i64) {
        if self.prune != prune {
            self.prune = prune;
            self.prune_changed_at = Some(now);
        }
    }

    /// Returns the pruning that applies to boards of an account with `role` and `status`: none
    /// in single mode, while pruning is off, and for the admin and a pending or suspended
    /// account.
    #[must_use]
    pub fn prune_policy(&self, role: AccountRole, status: AccountStatus) -> Option<PrunePolicy> {
        let applies = self.mode == InstanceMode::Multi
            && self.prune.enabled
            && role != AccountRole::Admin
            && status == AccountStatus::Active;
        applies.then_some(PrunePolicy {
            settings: self.prune,
            changed_at: self.prune_changed_at,
        })
    }
}

impl Default for InstanceSettings {
    /// Returns the settings of an instance that has stored none: single mode, invites only.
    fn default() -> Self {
        Self {
            mode: InstanceMode::Single,
            registration: RegistrationMode::Invite,
            pending_cap: Self::DEFAULT_PENDING_CAP,
            quotas: Quotas::default(),
            limits: RateLimits::default(),
            disk: DiskLimits::default(),
            prune: PruneSettings::default(),
            prune_changed_at: None,
            disable_tips: false,
            send_floor_kib: Self::DEFAULT_SEND_FLOOR_KIB,
        }
    }
}

/// Returns an error naming `name` when `value` lies outside `min..=max`.
fn check_bound<T: PartialOrd + fmt::Display>(
    name: &str,
    value: T,
    min: T,
    max: T,
) -> Result<(), String> {
    if value < min || value > max {
        return Err(format!("{name} must be from {min} to {max}"));
    }
    Ok(())
}

/// One of the per-account [`Quotas`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Quota {
    /// Boards one account owns.
    BoardsPerAccount,
    /// Tasks on one board.
    TasksPerBoard,
    /// Comments on one task.
    CommentsPerTask,
    /// Attachments on one task.
    AttachmentsPerTask,
    /// Subtasks on one task.
    SubtasksPerTask,
    /// Saved board templates one account owns.
    TemplatesPerAccount,
    /// MiB of task rows, time entries, saved templates and attachment files one account stores.
    StoredMibPerAccount,
    /// MiB of task rows and attachment files one board holds.
    StoredMibPerBoard,
    /// Columns on one board.
    ColumnsPerBoard,
    /// Swimlanes on one board.
    SwimlanesPerBoard,
    /// Custom field definitions on one board.
    FieldsPerBoard,
    /// Time entries one account logs.
    TimeEntriesPerAccount,
}

impl Quota {
    /// Every quota, in the order the settings list them.
    pub const ALL: [Self; 12] = [
        Self::BoardsPerAccount,
        Self::TasksPerBoard,
        Self::CommentsPerTask,
        Self::AttachmentsPerTask,
        Self::SubtasksPerTask,
        Self::TemplatesPerAccount,
        Self::StoredMibPerAccount,
        Self::StoredMibPerBoard,
        Self::ColumnsPerBoard,
        Self::SwimlanesPerBoard,
        Self::FieldsPerBoard,
        Self::TimeEntriesPerAccount,
    ];

    /// Returns the quota's name as the settings name it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BoardsPerAccount => "boards_per_account",
            Self::TasksPerBoard => "tasks_per_board",
            Self::CommentsPerTask => "comments_per_task",
            Self::AttachmentsPerTask => "attachments_per_task",
            Self::SubtasksPerTask => "subtasks_per_task",
            Self::TemplatesPerAccount => "templates_per_account",
            Self::StoredMibPerAccount => "stored_mib_per_account",
            Self::StoredMibPerBoard => "stored_mib_per_board",
            Self::ColumnsPerBoard => "columns_per_board",
            Self::SwimlanesPerBoard => "swimlanes_per_board",
            Self::FieldsPerBoard => "fields_per_board",
            Self::TimeEntriesPerAccount => "time_entries_per_account",
        }
    }

    /// Returns the largest value the admin may give the quota.
    #[must_use]
    pub fn max(self) -> u32 {
        match self {
            Self::BoardsPerAccount => Quotas::MAX_BOARDS_PER_ACCOUNT,
            Self::TasksPerBoard => Quotas::MAX_TASKS_PER_BOARD,
            Self::CommentsPerTask => Quotas::MAX_COMMENTS_PER_TASK,
            Self::AttachmentsPerTask => Quotas::MAX_ATTACHMENTS_PER_TASK,
            Self::SubtasksPerTask => Quotas::MAX_SUBTASKS_PER_TASK,
            Self::TemplatesPerAccount => Quotas::MAX_TEMPLATES_PER_ACCOUNT,
            Self::StoredMibPerAccount => Quotas::MAX_STORED_MIB_PER_ACCOUNT,
            Self::StoredMibPerBoard => Quotas::MAX_STORED_MIB_PER_BOARD,
            Self::ColumnsPerBoard | Self::SwimlanesPerBoard | Self::FieldsPerBoard => {
                Quotas::MAX_LAYOUT_PER_BOARD
            }
            Self::TimeEntriesPerAccount => Quotas::MAX_TIME_ENTRIES_PER_ACCOUNT,
        }
    }
}

/// How much each member account may hold in multi mode. The admin's account and single mode have
/// no quotas.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Quotas {
    /// Boards one account owns, from 1 to 1000.
    pub boards_per_account: u32,
    /// Tasks on one board, from 1 to 100000. The starter board a new account gets is exempt.
    pub tasks_per_board: u32,
    /// Comments on one task, from 1 to 10000.
    pub comments_per_task: u32,
    /// Attachments on one task, from 1 to 1000.
    pub attachments_per_task: u32,
    /// Subtasks on one task, from 1 to 1000. Absent means 200.
    #[serde(default = "Quotas::default_subtasks_per_task")]
    pub subtasks_per_task: u32,
    /// Saved board templates one account owns, from 1 to 1000. Absent means 50.
    #[serde(default = "Quotas::default_templates_per_account")]
    pub templates_per_account: u32,
    /// MiB one account stores, from 1 to 65536: its boards and their layout, its task rows, its
    /// time entries, its saved templates, its dashboards with their widgets and its attachment
    /// files. Absent means 32.
    #[serde(default = "Quotas::default_stored_mib_per_account")]
    pub stored_mib_per_account: u32,
    /// MiB one board holds, from 1 to 65536: its task rows and their attachment files, its
    /// recycle bin included. Absent means 65536, which is no limit in practice.
    #[serde(default = "Quotas::default_stored_mib_per_board")]
    pub stored_mib_per_board: u32,
    /// Columns on one board, from 1 to 1000. Absent means 50.
    #[serde(default = "Quotas::default_columns_per_board")]
    pub columns_per_board: u32,
    /// Swimlanes on one board, from 1 to 1000. Absent means 20.
    #[serde(default = "Quotas::default_swimlanes_per_board")]
    pub swimlanes_per_board: u32,
    /// Custom field definitions on one board, from 1 to 1000. Absent means 50.
    #[serde(default = "Quotas::default_fields_per_board")]
    pub fields_per_board: u32,
    /// Time entries one account logs, from 1 to 100000. Absent means 20000.
    #[serde(default = "Quotas::default_time_entries_per_account")]
    pub time_entries_per_account: u32,
}

impl Quotas {
    /// Attachments per task until the admin changes it.
    pub const DEFAULT_ATTACHMENTS_PER_TASK: u32 = 20;
    /// Boards per account until the admin changes it.
    pub const DEFAULT_BOARDS_PER_ACCOUNT: u32 = 20;
    /// Columns per board until the admin changes it.
    pub const DEFAULT_COLUMNS_PER_BOARD: u32 = 50;
    /// Comments per task until the admin changes it.
    pub const DEFAULT_COMMENTS_PER_TASK: u32 = 500;
    /// Custom fields per board until the admin changes it.
    pub const DEFAULT_FIELDS_PER_BOARD: u32 = 50;
    /// MiB one account stores until the admin changes it.
    pub const DEFAULT_STORED_MIB_PER_ACCOUNT: u32 = 32;
    /// MiB one board holds until the admin changes it.
    pub const DEFAULT_STORED_MIB_PER_BOARD: u32 = Self::MAX_STORED_MIB_PER_BOARD;
    /// Subtasks per task until the admin changes it.
    pub const DEFAULT_SUBTASKS_PER_TASK: u32 = 200;
    /// Swimlanes per board until the admin changes it.
    pub const DEFAULT_SWIMLANES_PER_BOARD: u32 = 20;
    /// Tasks per board until the admin changes it.
    pub const DEFAULT_TASKS_PER_BOARD: u32 = 2000;
    /// Saved templates per account until the admin changes it.
    pub const DEFAULT_TEMPLATES_PER_ACCOUNT: u32 = 50;
    /// Time entries per account until the admin changes it.
    pub const DEFAULT_TIME_ENTRIES_PER_ACCOUNT: u32 = 20_000;
    /// Most attachments per task the admin may allow.
    pub const MAX_ATTACHMENTS_PER_TASK: u32 = 1000;
    /// Most boards per account the admin may allow.
    pub const MAX_BOARDS_PER_ACCOUNT: u32 = 1000;
    /// Most comments per task the admin may allow.
    pub const MAX_COMMENTS_PER_TASK: u32 = 10_000;
    /// Most columns, swimlanes or custom fields per board the admin may allow.
    pub const MAX_LAYOUT_PER_BOARD: u32 = 1000;
    /// Most MiB per account the admin may allow: 64 GiB.
    pub const MAX_STORED_MIB_PER_ACCOUNT: u32 = 65_536;
    /// Most MiB per board the admin may allow: 64 GiB.
    pub const MAX_STORED_MIB_PER_BOARD: u32 = 65_536;
    /// Most subtasks per task the admin may allow.
    pub const MAX_SUBTASKS_PER_TASK: u32 = 1000;
    /// Most tasks per board the admin may allow.
    pub const MAX_TASKS_PER_BOARD: u32 = 100_000;
    /// Most saved templates per account the admin may allow.
    pub const MAX_TEMPLATES_PER_ACCOUNT: u32 = 1000;
    /// Most time entries per account the admin may allow.
    pub const MAX_TIME_ENTRIES_PER_ACCOUNT: u32 = 100_000;
    /// Fewest of anything a quota allows.
    pub const MIN: u32 = 1;

    /// Returns [`Quotas::DEFAULT_SUBTASKS_PER_TASK`], which a stored row without the quota reads.
    fn default_subtasks_per_task() -> u32 {
        Self::DEFAULT_SUBTASKS_PER_TASK
    }

    /// Returns [`Quotas::DEFAULT_TEMPLATES_PER_ACCOUNT`], which a stored row without the quota
    /// reads.
    fn default_templates_per_account() -> u32 {
        Self::DEFAULT_TEMPLATES_PER_ACCOUNT
    }

    /// Returns [`Quotas::DEFAULT_STORED_MIB_PER_ACCOUNT`], which a stored row without the quota
    /// reads.
    fn default_stored_mib_per_account() -> u32 {
        Self::DEFAULT_STORED_MIB_PER_ACCOUNT
    }

    /// Returns [`Quotas::DEFAULT_STORED_MIB_PER_BOARD`], which a stored row without the quota
    /// reads.
    fn default_stored_mib_per_board() -> u32 {
        Self::DEFAULT_STORED_MIB_PER_BOARD
    }

    /// Returns [`Quotas::DEFAULT_COLUMNS_PER_BOARD`], which a stored row without the quota reads.
    fn default_columns_per_board() -> u32 {
        Self::DEFAULT_COLUMNS_PER_BOARD
    }

    /// Returns [`Quotas::DEFAULT_SWIMLANES_PER_BOARD`], which a stored row without the quota
    /// reads.
    fn default_swimlanes_per_board() -> u32 {
        Self::DEFAULT_SWIMLANES_PER_BOARD
    }

    /// Returns [`Quotas::DEFAULT_FIELDS_PER_BOARD`], which a stored row without the quota reads.
    fn default_fields_per_board() -> u32 {
        Self::DEFAULT_FIELDS_PER_BOARD
    }

    /// Returns [`Quotas::DEFAULT_TIME_ENTRIES_PER_ACCOUNT`], which a stored row without the quota
    /// reads.
    fn default_time_entries_per_account() -> u32 {
        Self::DEFAULT_TIME_ENTRIES_PER_ACCOUNT
    }

    /// Returns how many of `quota`'s items one account, board or task may hold.
    #[must_use]
    pub fn limit(&self, quota: Quota) -> u32 {
        match quota {
            Quota::BoardsPerAccount => self.boards_per_account,
            Quota::TasksPerBoard => self.tasks_per_board,
            Quota::CommentsPerTask => self.comments_per_task,
            Quota::AttachmentsPerTask => self.attachments_per_task,
            Quota::SubtasksPerTask => self.subtasks_per_task,
            Quota::TemplatesPerAccount => self.templates_per_account,
            Quota::StoredMibPerAccount => self.stored_mib_per_account,
            Quota::StoredMibPerBoard => self.stored_mib_per_board,
            Quota::ColumnsPerBoard => self.columns_per_board,
            Quota::SwimlanesPerBoard => self.swimlanes_per_board,
            Quota::FieldsPerBoard => self.fields_per_board,
            Quota::TimeEntriesPerAccount => self.time_entries_per_account,
        }
    }

    /// Returns the first bound these quotas break, worded for the admin.
    pub fn validate(&self) -> Result<(), String> {
        for quota in Quota::ALL {
            let name = format!("quotas.{}", quota.as_str());
            check_bound(&name, self.limit(quota), Self::MIN, quota.max())?;
        }
        Ok(())
    }
}

impl Default for Quotas {
    fn default() -> Self {
        Self {
            boards_per_account: Self::DEFAULT_BOARDS_PER_ACCOUNT,
            tasks_per_board: Self::DEFAULT_TASKS_PER_BOARD,
            comments_per_task: Self::DEFAULT_COMMENTS_PER_TASK,
            attachments_per_task: Self::DEFAULT_ATTACHMENTS_PER_TASK,
            subtasks_per_task: Self::DEFAULT_SUBTASKS_PER_TASK,
            templates_per_account: Self::DEFAULT_TEMPLATES_PER_ACCOUNT,
            stored_mib_per_account: Self::DEFAULT_STORED_MIB_PER_ACCOUNT,
            stored_mib_per_board: Self::DEFAULT_STORED_MIB_PER_BOARD,
            columns_per_board: Self::DEFAULT_COLUMNS_PER_BOARD,
            swimlanes_per_board: Self::DEFAULT_SWIMLANES_PER_BOARD,
            fields_per_board: Self::DEFAULT_FIELDS_PER_BOARD,
            time_entries_per_account: Self::DEFAULT_TIME_ENTRIES_PER_ACCOUNT,
        }
    }
}

/// One of the [`RateLimits`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RateLimit {
    /// Requests one API token can make at once.
    TokenBurst,
    /// Requests added back to an API token's bucket each second.
    TokenPerSecond,
    /// Requests one account's sessions and tokens together can make at once.
    AccountBurst,
    /// Requests added back to an account's bucket each second.
    AccountPerSecond,
    /// Requests one client address gets on each limited sign-in endpoint per minute.
    IpPerMinute,
}

impl RateLimit {
    /// Every rate limit, in the order the settings list them.
    pub const ALL: [Self; 5] = [
        Self::TokenBurst,
        Self::TokenPerSecond,
        Self::AccountBurst,
        Self::AccountPerSecond,
        Self::IpPerMinute,
    ];

    /// Returns the limit's name as the settings name it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TokenBurst => "token_burst",
            Self::TokenPerSecond => "token_per_second",
            Self::AccountBurst => "account_burst",
            Self::AccountPerSecond => "account_per_second",
            Self::IpPerMinute => "ip_per_minute",
        }
    }

    /// Returns the largest value the admin may give the limit.
    #[must_use]
    pub fn max(self) -> u32 {
        match self {
            Self::TokenBurst | Self::AccountBurst => RateLimits::MAX_BURST,
            Self::TokenPerSecond | Self::AccountPerSecond => RateLimits::MAX_PER_SECOND,
            Self::IpPerMinute => RateLimits::MAX_IP_PER_MINUTE,
        }
    }
}

/// How fast requests may come: a token bucket per API token, one per account shared by its
/// sessions and tokens, and a one-minute window per client address on sign-in, setup, device
/// pairing, registration and recovery.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RateLimits {
    /// Requests one API token can make at once from a full bucket, from 1 to 100000.
    pub token_burst: u32,
    /// Requests added back to an API token's bucket each second, from 1 to 10000.
    pub token_per_second: u32,
    /// Requests one account's sessions and tokens together can make at once, from 1 to 100000.
    pub account_burst: u32,
    /// Requests added back to an account's bucket each second, from 1 to 10000.
    pub account_per_second: u32,
    /// Requests one client address gets on each limited sign-in endpoint per minute, from 1 to
    /// 1000.
    pub ip_per_minute: u32,
}

impl RateLimits {
    /// Burst of an account until the admin changes it.
    pub const DEFAULT_ACCOUNT_BURST: u32 = 5000;
    /// Refill of an account until the admin changes it.
    pub const DEFAULT_ACCOUNT_PER_SECOND: u32 = 1000;
    /// Requests per client address and minute until the admin changes it.
    pub const DEFAULT_IP_PER_MINUTE: u32 = 10;
    /// Burst of an API token until the admin changes it.
    pub const DEFAULT_TOKEN_BURST: u32 = 1000;
    /// Refill of an API token until the admin changes it.
    pub const DEFAULT_TOKEN_PER_SECOND: u32 = 200;
    /// Largest burst the admin may allow.
    pub const MAX_BURST: u32 = 100_000;
    /// Most requests per client address and minute the admin may allow.
    pub const MAX_IP_PER_MINUTE: u32 = 1000;
    /// Largest refill per second the admin may allow.
    pub const MAX_PER_SECOND: u32 = 10_000;
    /// Smallest value of any rate limit.
    pub const MIN: u32 = 1;

    /// Returns the value of `limit`.
    #[must_use]
    pub fn value(&self, limit: RateLimit) -> u32 {
        match limit {
            RateLimit::TokenBurst => self.token_burst,
            RateLimit::TokenPerSecond => self.token_per_second,
            RateLimit::AccountBurst => self.account_burst,
            RateLimit::AccountPerSecond => self.account_per_second,
            RateLimit::IpPerMinute => self.ip_per_minute,
        }
    }

    /// Returns the first bound these limits break, worded for the admin.
    pub fn validate(&self) -> Result<(), String> {
        for limit in RateLimit::ALL {
            let name = format!("limits.{}", limit.as_str());
            check_bound(&name, self.value(limit), Self::MIN, limit.max())?;
        }
        Ok(())
    }
}

impl Default for RateLimits {
    fn default() -> Self {
        Self {
            token_burst: Self::DEFAULT_TOKEN_BURST,
            token_per_second: Self::DEFAULT_TOKEN_PER_SECOND,
            account_burst: Self::DEFAULT_ACCOUNT_BURST,
            account_per_second: Self::DEFAULT_ACCOUNT_PER_SECOND,
            ip_per_minute: Self::DEFAULT_IP_PER_MINUTE,
        }
    }
}

/// Reads an optional value whose field must be present, so a missing field is an error rather
/// than [`None`].
fn present_option<'de, D>(deserializer: D) -> Result<Option<u32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::deserialize(deserializer)
}

/// When the instance stops taking writes that grow the database. Deletes, sign-in, sign-out,
/// setup, recovery, account deletion and admin actions stay open.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DiskLimits {
    /// Most data the database may hold in MiB, from 16 to 1048576, or null for no limit. The field
    /// is required. It applies in multi mode only, to both the data the database holds and the
    /// size of its file, which can stay larger after deletes.
    #[serde(deserialize_with = "present_option")]
    pub max_database_mib: Option<u32>,
    /// Free disk space in MiB below which writes stop, from 0 (no floor) to 1048576. It applies in
    /// both modes, and a backup must also leave this much free.
    pub min_free_mib: u32,
    /// Largest attachment file in MiB, from 1 to 8191. It applies in both modes, to every account.
    /// Absent means 50.
    #[serde(default = "DiskLimits::default_max_attachment_mib")]
    pub max_attachment_mib: u32,
}

impl DiskLimits {
    /// Largest attachment file in MiB until the admin changes it.
    pub const DEFAULT_MAX_ATTACHMENT_MIB: u32 = 50;
    /// Most data the database holds in MiB until the admin changes it.
    pub const DEFAULT_MAX_DATABASE_MIB: u32 = 512;
    /// Free disk space floor in MiB until the admin changes it.
    pub const DEFAULT_MIN_FREE_MIB: u32 = 256;
    /// Free space floor that turns the floor off.
    pub const FLOOR_OFF_MIB: u32 = 0;
    /// Largest attachment limit in MiB the admin may set: 8191, the most the archive's tar header
    /// writes for one file.
    pub const MAX_ATTACHMENT_MIB: u32 = 8191;
    /// Largest database limit or free space floor in MiB the admin may set: 1 TiB.
    pub const MAX_MIB: u32 = 1_048_576;
    /// Smallest attachment limit in MiB the admin may set.
    pub const MIN_ATTACHMENT_MIB: u32 = 1;
    /// Smallest database limit in MiB the admin may set.
    pub const MIN_DATABASE_MIB: u32 = 16;

    /// Returns [`DiskLimits::DEFAULT_MAX_ATTACHMENT_MIB`], which a stored row without the limit
    /// reads.
    fn default_max_attachment_mib() -> u32 {
        Self::DEFAULT_MAX_ATTACHMENT_MIB
    }

    /// Returns the largest attachment file in bytes.
    #[must_use]
    pub fn max_attachment_bytes(&self) -> u64 {
        u64::from(self.max_attachment_mib) * MIB
    }

    /// Returns the first bound these settings break, worded for the admin.
    pub fn validate(&self) -> Result<(), String> {
        check_bound(
            "disk.max_attachment_mib",
            self.max_attachment_mib,
            Self::MIN_ATTACHMENT_MIB,
            Self::MAX_ATTACHMENT_MIB,
        )?;
        if let Some(max) = self.max_database_mib {
            check_bound(
                "disk.max_database_mib",
                max,
                Self::MIN_DATABASE_MIB,
                Self::MAX_MIB,
            )?;
        }
        check_bound(
            "disk.min_free_mib",
            self.min_free_mib,
            Self::FLOOR_OFF_MIB,
            Self::MAX_MIB,
        )
    }
}

impl Default for DiskLimits {
    fn default() -> Self {
        Self {
            max_database_mib: Some(Self::DEFAULT_MAX_DATABASE_MIB),
            min_free_mib: Self::DEFAULT_MIN_FREE_MIB,
            max_attachment_mib: Self::DEFAULT_MAX_ATTACHMENT_MIB,
        }
    }
}

/// When member boards nobody uses are deleted, in multi mode. The boards of the admin and of
/// pending and suspended accounts are never pruned, and neither is anything in single mode.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PruneSettings {
    /// Whether unused boards are deleted at all.
    pub enabled: bool,
    /// Days without activity after which a board is deleted, from 30 to 3650.
    pub inactive_days: u32,
    /// Days before the deletion during which the board shows a warning, from 1 to 365 and fewer
    /// than `inactive_days`.
    pub warning_days: u32,
}

impl PruneSettings {
    /// Days without activity before deletion until the admin changes it.
    pub const DEFAULT_INACTIVE_DAYS: u32 = 180;
    /// Days of warning until the admin changes it.
    pub const DEFAULT_WARNING_DAYS: u32 = 14;
    /// Most days without activity the admin may allow.
    pub const MAX_INACTIVE_DAYS: u32 = 3650;
    /// Most days of warning the admin may set.
    pub const MAX_WARNING_DAYS: u32 = 365;
    /// Fewest days without activity the admin may allow.
    pub const MIN_INACTIVE_DAYS: u32 = 30;
    /// Fewest days of warning the admin may set.
    pub const MIN_WARNING_DAYS: u32 = 1;

    /// Returns the first bound these settings break, worded for the admin.
    pub fn validate(&self) -> Result<(), String> {
        check_bound(
            "prune.inactive_days",
            self.inactive_days,
            Self::MIN_INACTIVE_DAYS,
            Self::MAX_INACTIVE_DAYS,
        )?;
        check_bound(
            "prune.warning_days",
            self.warning_days,
            Self::MIN_WARNING_DAYS,
            Self::MAX_WARNING_DAYS,
        )?;
        if self.warning_days >= self.inactive_days {
            return Err("prune.warning_days must be fewer than prune.inactive_days".to_string());
        }
        Ok(())
    }
}

/// The pruning that applies to one account's boards: its settings and when they last changed.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PrunePolicy {
    /// The prune settings in force.
    pub settings: PruneSettings,
    /// Unix seconds of the latest change to the settings, absent while they are the first ones.
    pub changed_at: Option<i64>,
}

impl PrunePolicy {
    /// Returns the Unix seconds at which a board last used at `last_used` is deleted. It is never
    /// earlier than a full warning period after the settings changed.
    #[must_use]
    pub fn deletes_at(&self, last_used: i64) -> i64 {
        let by_use = last_used + i64::from(self.settings.inactive_days) * SECONDS_PER_DAY;
        let warned = self
            .changed_at
            .map(|changed| changed + i64::from(self.settings.warning_days) * SECONDS_PER_DAY);
        warned.map_or(by_use, |warned| by_use.max(warned))
    }

    /// Returns whether a board last used at `last_used` is deleted at `now`.
    #[must_use]
    pub fn is_due(&self, last_used: i64, now: i64) -> bool {
        now > self.deletes_at(last_used)
    }

    /// Returns the warning a board last used at `last_used` shows at `now`, absent before the
    /// warning window opens.
    #[must_use]
    pub fn notice(&self, last_used: i64, now: i64) -> Option<PruneNotice> {
        let deletes_at = self.deletes_at(last_used);
        let opens_at = deletes_at - i64::from(self.settings.warning_days) * SECONDS_PER_DAY;
        (now >= opens_at).then(|| PruneNotice {
            idle_days: (now - last_used).max(0) / SECONDS_PER_DAY,
            deletes_at,
        })
    }
}

impl Default for PruneSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            inactive_days: Self::DEFAULT_INACTIVE_DAYS,
            warning_days: Self::DEFAULT_WARNING_DAYS,
        }
    }
}

/// The warning a board shows in the days before it is deleted for lack of use.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PruneNotice {
    /// Whole days since the board was last used.
    pub idle_days: i64,
    /// Unix seconds at which the board is deleted unless it is used.
    pub deletes_at: i64,
}

/// The outcome of the most recent run of the unused-board cleanup, stored as one JSON row.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PruneStatus {
    /// Unix seconds of the run.
    pub ran_at: i64,
    /// Boards the run deleted.
    pub boards_deleted: u64,
    /// Accounts the run deleted because it left them without a board.
    pub accounts_deleted: u64,
}

/// An account's recovery code, stored only as a salted hash and keyed by the account id.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecoveryCodeRow {
    /// Hex-encoded SHA-256(salt || code), over the code in canonical form.
    pub hash: String,
    /// Hex-encoded random salt.
    pub salt: String,
    /// Unix seconds of the code's issue.
    pub created_at: i64,
}

/// A single-use invite link, keyed by the SHA-256 of its token, which is never stored.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InviteRow {
    /// A UUID naming the invite in the admin's list.
    pub id: String,
    /// The account that minted the invite.
    pub created_by: String,
    /// Unix seconds of the invite's creation.
    pub created_at: i64,
    /// Unix seconds after which the invite no longer registers an account.
    pub expires_at: i64,
}

impl InviteRow {
    /// Returns whether the invite is past its expiry at `now`.
    #[must_use]
    pub fn is_expired(&self, now: i64) -> bool {
        now >= self.expires_at
    }
}

/// A passkey registered to a user.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PasskeyRow {
    /// A UUID naming the stored passkey, not the WebAuthn credential id.
    pub id: String,
    /// The [`UserRow`] the passkey signs in.
    pub user_id: String,
    /// The owner's label for the passkey, e.g. "Laptop".
    pub name: String,
    /// Unix seconds of the registration.
    pub created_at: i64,
    /// Unix seconds of the last sign-in with this passkey.
    pub last_used_at: Option<i64>,
    /// The webauthn-rs passkey as the JSON it serializes to: the public key and signature counter
    /// the relying party checks.
    pub credential: Value,
}

impl PasskeyRow {
    /// Returns the stored credential.
    pub fn passkey(&self) -> serde_json::Result<Passkey> {
        serde_json::from_value(self.credential.clone())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionRow {
    pub user_id: String,
    pub created_at: String,
    /// RFC 3339 time the session last proved a passkey, absent for a session that never did.
    #[serde(default)]
    pub verified_at: Option<String>,
    /// The browser and system the sign-in came from, as the sessions list names it, empty when
    /// unknown.
    #[serde(default)]
    pub device: String,
}

/// One Pomodoro break activity (KanbanFlow parity: Break activities tab).
/// Shown as break suggestions; a null `daily_limit` means "No limit".
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct BreakActivity {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_daily_goal")]
    pub daily_goal: u32,
    #[serde(default)]
    pub daily_limit: Option<u32>,
}

fn default_daily_goal() -> u32 {
    1
}

/// A time spent report filter set an account saved under a name.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SpentBookmark {
    /// The bookmark's name, unique within the account.
    pub name: String,
    /// The report's filter values by filter id, such as `spent-board` and `spent-period`.
    pub filters: BTreeMap<String, String>,
}

/// A saved list of subtask names an account adds to a task in one step.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SubtaskTemplate {
    /// The template's id, generated by the server.
    pub id: String,
    /// The template's name, unique within the account.
    pub name: String,
    /// The subtask names, in the order they are added.
    pub subtasks: Vec<String>,
}

/// App settings, edited on the /settings page and stored as one JSON row.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is one switch on the settings page"
)]
pub struct Settings {
    pub pomodoro_minutes: u32,
    pub short_break_minutes: u32,
    pub long_break_minutes: u32,
    /// Number of completed pomodori between long breaks.
    pub long_break_every: u32,
    /// Whether a browser notification shows when a pomodoro or break ends.
    pub notifications_enabled: bool,
    /// Preset answers for "Why did you stop?", editable on /settings.
    pub interrupt_reasons: Vec<String>,
    /// Ticking mode: "always" | "timer_start" | "never".
    #[serde(default = "default_ticking_mode")]
    pub ticking_mode: String,
    /// Alarm sound id: bell | chime | beeps | blip | glass | microwave |
    /// egg_timer | grandpa_clock | melodic.
    #[serde(default = "default_alarm_sound")]
    pub alarm_sound: String,
    /// Alarm volume 0-100.
    #[serde(default = "default_volume")]
    pub alarm_volume: u32,
    /// Points volume 0-100.
    #[serde(default = "default_volume")]
    pub points_volume: u32,
    /// Master sounds toggle.
    #[serde(default = "default_true")]
    pub sounds_enabled: bool,
    /// Picture-in-Picture toggle.
    #[serde(default = "default_true")]
    pub pip_enabled: bool,
    /// Break activities for the Timer settings modal's Break activities tab. Empty for rows written
    /// before the field existed.
    #[serde(default)]
    pub break_activities: Vec<BreakActivity>,
    /// Board ids pinned in the Boards sidebar's Favorites section. Empty for rows written before
    /// the field existed.
    #[serde(default)]
    pub favorite_boards: Vec<String>,
    /// Keys of the task dialog sidebar folds the account set: `panel` for the whole sidebar, so
    /// the description fills the dialog, `details`, `claim`, `edit-fields`, `metadata`, and
    /// `fields:` followed by the field group name for a custom field group, and `children-done`
    /// for hiding the done children in the Children tab. Empty for rows written before the field
    /// existed.
    #[serde(default)]
    pub modal_folded_groups: Vec<String>,
    /// Notification kinds the account turned off, so none of them is recorded for it.
    #[serde(default)]
    pub muted_notifications: Vec<NotificationKind>,
    /// Subtask templates saved from a task's checklist, added from its Subtasks menu.
    #[serde(default)]
    pub subtask_templates: Vec<SubtaskTemplate>,
    /// Time spent report filter sets saved under a name.
    #[serde(default)]
    pub spent_bookmarks: Vec<SpentBookmark>,
    /// The name members show as, in place of the handle. Empty means the handle.
    #[serde(default)]
    pub full_name: String,
    /// Ids of the first-visit hints the account dismissed with "Got it!".
    #[serde(default)]
    pub dismissed_hints: Vec<String>,
    /// Whether the first-visit tips show for the account.
    #[serde(default = "default_true")]
    pub show_tips: bool,
    /// What the account's avatar shows.
    #[serde(default)]
    pub avatar: Avatar,
    /// Whether times of day show on a 12-hour or a 24-hour clock.
    #[serde(default)]
    pub time_format: TimeFormat,
    /// The first day of the week in calendars and weekly reports.
    #[serde(default)]
    pub week_start: WeekStart,
    /// Whether the dark theme is on for the account.
    #[serde(default)]
    pub dark: bool,
    /// Whether task names show larger on the board.
    #[serde(default)]
    pub large_names: bool,
    /// Whether the calendar shows repeating tasks on every day they recur.
    #[serde(default = "default_true")]
    pub calendar_show_repeats: bool,
    /// The board filter each board remembers for the account, by board id, as the JSON the filter
    /// panel saves. Empty for rows written before the field existed.
    #[serde(default)]
    pub remembered_filters: BTreeMap<String, String>,
}

tokio::task_local! {
    /// The time format of the account a request acts for, set while the request runs.
    static ACCOUNT_CLOCK: TimeFormat;
}

/// How times of day are written.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub enum TimeFormat {
    /// A 12-hour clock: "5:00 PM".
    #[default]
    #[serde(rename = "12h")]
    Hours12,
    /// A 24-hour clock: "17:00".
    #[serde(rename = "24h")]
    Hours24,
}

impl TimeFormat {
    /// Returns the format of the account the running request acts for, or the default outside one.
    #[must_use]
    pub fn current() -> Self {
        ACCOUNT_CLOCK.try_with(|format| *format).unwrap_or_default()
    }

    /// Runs `work` with `self` as the format [`TimeFormat::current`] returns.
    pub async fn scope<F: std::future::Future>(self, work: F) -> F::Output {
        ACCOUNT_CLOCK.scope(self, work).await
    }

    /// Returns the chrono pattern of a time of day.
    #[must_use]
    pub fn clock(self) -> &'static str {
        match self {
            Self::Hours12 => "%-I:%M %p",
            Self::Hours24 => "%H:%M",
        }
    }

    /// Returns the name the API and the pages use.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hours12 => "12h",
            Self::Hours24 => "24h",
        }
    }
}

/// The first day of the week.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum WeekStart {
    /// Weeks run from Monday to Sunday.
    Monday,
    /// Weeks run from Sunday to Saturday.
    #[default]
    Sunday,
}

impl WeekStart {
    /// Returns the name the API and the pages use.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Monday => "monday",
            Self::Sunday => "sunday",
        }
    }
}

/// What an avatar shows.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum AvatarKind {
    /// The avatar's text on its background, which is the initials of the name without text.
    #[default]
    Text,
    /// The uploaded image.
    Image,
}

/// An account's avatar: text on a colour, or an uploaded image.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Avatar {
    /// Whether the avatar shows its text or the uploaded image.
    pub kind: AvatarKind,
    /// Up to 3 characters. Empty means the initials of the name.
    pub text: String,
    /// The text colour as `#rrggbb`. Empty means the default colour.
    pub text_color: String,
    /// The background colour as `#rrggbb`. Empty means the default colour.
    pub background: String,
    /// Counts the uploads, so a changed image is fetched again.
    pub image_version: u64,
}

/// Ids of the first-visit hints, in the order the app shows them.
pub const HINT_IDS: [&str; 2] = ["members", "timer"];

/// The most minutes a pomodoro or a break lasts.
pub const MAX_TIMER_MINUTES: u32 = 180;

/// The most pomodoros between two long breaks.
pub const MAX_LONG_BREAK_EVERY: u32 = 12;

/// The loudest an alarm or a points sound plays, as a percentage.
pub const MAX_VOLUME_PERCENT: u32 = 100;

/// The most a break activity's daily goal holds.
pub const MAX_DAILY_GOAL: u32 = 100;

/// The values of [`Settings::ticking_mode`].
pub const TICKING_MODES: [&str; 3] = ["always", "timer_start", "never"];

/// The values of [`Settings::alarm_sound`].
pub const ALARM_SOUNDS: [&str; 9] = [
    "bell",
    "chime",
    "beeps",
    "blip",
    "glass",
    "microwave",
    "egg_timer",
    "grandpa_clock",
    "melodic",
];

fn default_ticking_mode() -> String {
    "never".to_string()
}

fn default_alarm_sound() -> String {
    "bell".to_string()
}

fn default_volume() -> u32 {
    70
}

fn default_true() -> bool {
    true
}

impl Settings {
    /// Returns the name members show as: the full name, or `handle` without one.
    #[must_use]
    pub fn display_name(&self, handle: &str) -> String {
        if self.full_name.is_empty() {
            handle.to_string()
        } else {
            self.full_name.clone()
        }
    }

    /// Returns [`TooLong`] for the first interrupt reason or break activity text past its
    /// [`TextCap`] that `before`, the settings as stored, does not hold, or when either list
    /// grows past its most entries. Text the settings already held stays, so an older row past
    /// a cap that was added later can still be saved.
    pub fn check_caps(&self, before: Option<&Self>) -> Result<(), TooLong> {
        if before.is_none_or(|held| held.full_name != self.full_name) {
            TextCap::FULL_NAME.check(&self.full_name)?;
        }
        if before.is_none_or(|held| held.avatar.text != self.avatar.text) {
            TextCap::AVATAR_TEXT.check(&self.avatar.text)?;
        }
        let held_reasons = before.map_or(&[][..], |held| held.interrupt_reasons.as_slice());
        if self.interrupt_reasons.len() > held_reasons.len() {
            TextCap::INTERRUPT_REASONS.check_count(&self.interrupt_reasons)?;
        }
        for reason in &self.interrupt_reasons {
            if !held_reasons.contains(reason) {
                TextCap::INTERRUPT_REASON.check(reason)?;
            }
        }
        let held_folded = before.map_or(&[][..], |held| held.modal_folded_groups.as_slice());
        if self.modal_folded_groups.len() > held_folded.len() {
            TextCap::FOLDED_GROUPS.check_count(&self.modal_folded_groups)?;
        }
        for group in &self.modal_folded_groups {
            if !held_folded.contains(group) {
                TextCap::FOLDED_GROUP.check(group)?;
            }
        }
        let held_filters = before.map(|held| &held.remembered_filters);
        if self.remembered_filters.len() > held_filters.map_or(0, BTreeMap::len) {
            TextCap::REMEMBERED_FILTERS
                .check_count(&self.remembered_filters.keys().collect::<Vec<_>>())?;
        }
        for (board, state) in &self.remembered_filters {
            if held_filters.and_then(|held| held.get(board)) != Some(state) {
                TextCap::REMEMBERED_FILTER.check(state)?;
            }
        }
        let held_bookmarks = before.map_or(&[][..], |held| held.spent_bookmarks.as_slice());
        if self.spent_bookmarks.len() > held_bookmarks.len() {
            TextCap::SPENT_BOOKMARKS.check_count(&self.spent_bookmarks)?;
        }
        for bookmark in &self.spent_bookmarks {
            let held = held_bookmarks
                .iter()
                .find(|held| held.name == bookmark.name);
            if held.is_none() {
                TextCap::SPENT_BOOKMARK_NAME.check(&bookmark.name)?;
            }
            let held_filters = held.map(|held| &held.filters);
            if bookmark.filters.len() > held_filters.map_or(0, BTreeMap::len) {
                TextCap::SPENT_BOOKMARK_FILTERS
                    .check_count(&bookmark.filters.keys().collect::<Vec<_>>())?;
            }
            for (key, value) in &bookmark.filters {
                if held_filters.and_then(|held| held.get(key)) != Some(value) {
                    TextCap::SPENT_BOOKMARK_FILTER.check(key)?;
                    TextCap::SPENT_BOOKMARK_FILTER.check(value)?;
                }
            }
        }
        let held_templates = before.map_or(&[][..], |held| held.subtask_templates.as_slice());
        if self.subtask_templates.len() > held_templates.len() {
            TextCap::SUBTASK_TEMPLATES.check_count(&self.subtask_templates)?;
        }
        for template in &self.subtask_templates {
            let held = held_templates.iter().find(|held| held.id == template.id);
            if held.is_none() {
                TextCap::SUBTASK_TEMPLATE_ID.check(&template.id)?;
            }
            if held.map(|held| &held.name) != Some(&template.name) {
                TextCap::TEMPLATE_NAME.check(&template.name)?;
            }
            let held_names = held.map_or(&[][..], |held| held.subtasks.as_slice());
            if template.subtasks.len() > held_names.len() {
                TextCap::SUBTASK_TEMPLATE_NAMES.check_count(&template.subtasks)?;
            }
            for name in &template.subtasks {
                if !held_names.contains(name) {
                    TextCap::SUBTASK_NAME.check(name)?;
                }
            }
        }
        let held_activities = before.map_or(&[][..], |held| held.break_activities.as_slice());
        if self.break_activities.len() > held_activities.len() {
            TextCap::BREAK_ACTIVITIES.check_count(&self.break_activities)?;
        }
        for activity in &self.break_activities {
            let held = held_activities.iter().find(|held| held.id == activity.id);
            let texts = [
                (
                    TextCap::BREAK_ACTIVITY_ID,
                    &activity.id,
                    held.map(|held| &held.id),
                ),
                (
                    TextCap::BREAK_ACTIVITY_NAME,
                    &activity.name,
                    held.map(|held| &held.name),
                ),
                (
                    TextCap::BREAK_ACTIVITY_DESCRIPTION,
                    &activity.description,
                    held.map(|held| &held.description),
                ),
            ];
            for (cap, text, stored) in texts {
                if stored != Some(text) {
                    cap.check(text)?;
                }
            }
        }
        Ok(())
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            pomodoro_minutes: 25,
            short_break_minutes: 5,

            // KanbanFlow's default long break (live ref 08)
            long_break_minutes: 15,
            long_break_every: 4,
            notifications_enabled: true,
            ticking_mode: default_ticking_mode(),
            alarm_sound: default_alarm_sound(),
            alarm_volume: default_volume(),
            points_volume: default_volume(),
            sounds_enabled: true,
            pip_enabled: true,
            break_activities: Vec::new(),
            favorite_boards: Vec::new(),
            modal_folded_groups: Vec::new(),
            muted_notifications: Vec::new(),
            subtask_templates: Vec::new(),
            spent_bookmarks: Vec::new(),
            full_name: String::new(),
            dismissed_hints: Vec::new(),
            show_tips: true,
            avatar: Avatar::default(),
            time_format: TimeFormat::default(),
            week_start: WeekStart::default(),
            dark: false,
            large_names: false,
            calendar_show_repeats: true,
            remembered_filters: BTreeMap::new(),
            interrupt_reasons: vec![
                "Boss interrupted",
                "Colleague interrupted",
                "Context switch",
                "Dog",
                "Email",
                "Family",
                "Finished with no new task",
                "Food Delivery",
                "Meeting",
                "Other",
                "Phone call",
                "Restroom",
                "Sleep",
                "Web browsing",
                "Workchat",
            ]
            .into_iter()
            .map(str::to_string)
            .collect(),
        }
    }
}

/// How the scheduled database backups run, stored as one JSON row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct BackupSettings {
    /// Whether the schedule takes backups. Off until the owner turns it on.
    pub enabled: bool,
    /// Hours between scheduled backups, from 1 to 168.
    pub interval_hours: u32,
    /// Backup files kept after each successful backup, from 1 to 90. Older ones are deleted.
    pub keep: u32,
}

impl BackupSettings {
    /// Hours between scheduled backups until the owner changes it.
    pub const DEFAULT_INTERVAL_HOURS: u32 = 24;
    /// Backup files kept until the owner changes it.
    pub const DEFAULT_KEEP: u32 = 7;
    /// Most hours between scheduled backups: one week.
    pub const MAX_INTERVAL_HOURS: u32 = 168;
    /// Most backup files kept.
    pub const MAX_KEEP: u32 = 90;
    /// Fewest hours between scheduled backups.
    pub const MIN_INTERVAL_HOURS: u32 = 1;
    /// Fewest backup files kept.
    pub const MIN_KEEP: u32 = 1;

    /// Returns the interval between scheduled backups in seconds.
    #[must_use]
    pub fn interval_secs(&self) -> i64 {
        i64::from(self.interval_hours) * SECONDS_PER_HOUR
    }

    /// Returns the first bound these settings break, worded for the owner.
    pub fn validate(&self) -> Result<(), String> {
        if !(Self::MIN_INTERVAL_HOURS..=Self::MAX_INTERVAL_HOURS).contains(&self.interval_hours) {
            return Err(format!(
                "interval_hours must be from {} to {}",
                Self::MIN_INTERVAL_HOURS,
                Self::MAX_INTERVAL_HOURS
            ));
        }
        if !(Self::MIN_KEEP..=Self::MAX_KEEP).contains(&self.keep) {
            return Err(format!(
                "keep must be from {} to {}",
                Self::MIN_KEEP,
                Self::MAX_KEEP
            ));
        }
        Ok(())
    }
}

impl Default for BackupSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_hours: Self::DEFAULT_INTERVAL_HOURS,
            keep: Self::DEFAULT_KEEP,
        }
    }
}

/// The attachment files that no task names.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct UnnamedFiles {
    /// How many files.
    pub count: usize,
    /// Their total size in bytes.
    pub bytes: u64,
}

/// The outcome of the most recent backup attempt, stored as one JSON row.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct BackupStatus {
    /// Unix time of the attempt, in seconds.
    pub at: i64,
    /// Whether the attempt produced a backup file.
    pub ok: bool,
    /// What went wrong, when `ok` is false.
    pub error: Option<String>,
    /// Name of the file the attempt wrote, when `ok` is true.
    pub file: Option<String>,
    /// Size in bytes of the file the attempt wrote, when `ok` is true.
    pub size_bytes: Option<u64>,
    /// Unix time of the latest successful backup, in seconds. It survives later failures.
    pub last_ok_at: Option<i64>,
}

/// What the timer is currently doing.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimerMode {
    Pomodoro,
    Stopwatch,
    ShortBreak,
    LongBreak,
}

impl std::str::FromStr for TimerMode {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "pomodoro" => Ok(TimerMode::Pomodoro),
            "stopwatch" => Ok(TimerMode::Stopwatch),
            "short_break" => Ok(TimerMode::ShortBreak),
            "long_break" => Ok(TimerMode::LongBreak),
            _ => Err(format!("unknown timer mode: {value}")),
        }
    }
}

impl TimerMode {
    pub fn title(self) -> &'static str {
        match self {
            TimerMode::Pomodoro => "Pomodoro",
            TimerMode::Stopwatch => "Stopwatch",
            TimerMode::ShortBreak => "Short break",
            TimerMode::LongBreak => "Long break",
        }
    }

    /// snake_case id used by the API and JavaScript.
    pub fn as_str(self) -> &'static str {
        match self {
            TimerMode::Pomodoro => "pomodoro",
            TimerMode::Stopwatch => "stopwatch",
            TimerMode::ShortBreak => "short_break",
            TimerMode::LongBreak => "long_break",
        }
    }

    /// Returns the entry kind recorded when a session of this mode is logged.
    pub fn entry_kind(self) -> EntryKind {
        match self {
            TimerMode::Pomodoro => EntryKind::Pomodoro,
            TimerMode::Stopwatch => EntryKind::Stopwatch,
            TimerMode::ShortBreak => EntryKind::ShortBreak,
            TimerMode::LongBreak => EntryKind::LongBreak,
        }
    }
}

/// What kind of session a time entry records.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EntryKind {
    /// A pomodoro work session.
    Pomodoro,
    /// A stopwatch session.
    Stopwatch,
    /// A short break.
    ShortBreak,
    /// A long break.
    LongBreak,
    /// Minutes logged by hand.
    Manual,
}

impl EntryKind {
    /// Returns the string stored in a time entry's `kind` field.
    pub fn as_str(self) -> &'static str {
        match self {
            EntryKind::Pomodoro => "pomodoro",
            EntryKind::Stopwatch => "stopwatch",
            EntryKind::ShortBreak => "short_break",
            EntryKind::LongBreak => "long_break",
            EntryKind::Manual => "manual",
        }
    }

    /// Parses a stored `kind` string, returning `None` for a value no kind writes.
    pub fn parse(stored: &str) -> Option<Self> {
        match stored {
            "pomodoro" => Some(EntryKind::Pomodoro),
            "stopwatch" => Some(EntryKind::Stopwatch),
            "short_break" => Some(EntryKind::ShortBreak),
            "long_break" => Some(EntryKind::LongBreak),
            "manual" => Some(EntryKind::Manual),
            _ => None,
        }
    }

    /// Reports whether the kind is a pomodoro work session.
    pub fn is_pomodoro(self) -> bool {
        self == EntryKind::Pomodoro
    }

    /// Reports whether the kind is a short or long break.
    pub fn is_break(self) -> bool {
        matches!(self, EntryKind::ShortBreak | EntryKind::LongBreak)
    }
}

/// The single currently-running timer, if any. `duration_secs` is `None`
/// for the stopwatch, which counts up without a target.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActiveTimer {
    pub task_id: Option<String>,
    pub mode: TimerMode,
    pub started_at: i64,
    pub duration_secs: Option<u64>,
}

/// Where a device-pairing request stands.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceAuthStatus {
    /// The request waits for the owner.
    Pending,
    /// The owner approved the request.
    Approved,
    /// The owner denied the request, or its approval was cancelled before the token was issued.
    Denied,
    /// The token was handed to the device; the code cannot be used again.
    Issued,
}

/// A device-pairing request (RFC 8628 device authorization grant). Keyed
/// by the SHA-256 of its device code; the code itself is never stored.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceAuthRow {
    pub device_code_hash: String,
    /// Canonical user code, e.g. "BCDFGHJK".
    pub user_code: String,
    pub client_name: String,
    /// The scope the client requested, lowered to the granted one when the owner approves.
    pub scope: AuthScope,
    /// The permissions the request grants, the preset of `scope`.
    #[serde(default)]
    pub permissions: BTreeSet<Permission>,
    /// The boards the issued token may reach.
    #[serde(default)]
    pub boards: BoardAccess,
    pub status: DeviceAuthStatus,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    pub expires_at: i64,
    /// Unix seconds of the last token poll, for the polling interval.
    pub last_poll_at: Option<i64>,
    /// Unix seconds at which the token issued for this request expires, set when the owner
    /// approves it; [`None`] means the token never expires.
    pub token_expires_at: Option<i64>,
    /// The account that approved the request, which the issued token acts for.
    #[serde(default)]
    pub account_id: Option<String>,
    /// The client network the request came from, which caps its pending requests. Absent for a
    /// request stored before the cap counted per network.
    #[serde(default)]
    pub client_network: Option<String>,
    /// The agent role the owner approved the request as, which the issued token is issued as.
    /// Absent for a request approved as no role and for one stored before roles could approve.
    #[serde(default)]
    pub role_id: Option<String>,
    /// The name of the standard role the request asked for, which the approval page preselects.
    /// Absent for a request that named no role and for one stored before requests could name one.
    #[serde(default)]
    pub requested_role: Option<String>,
    /// The names of the boards the request asks for. Empty asks for every board, including boards
    /// made later. The approval matches them against the approver's boards.
    #[serde(default)]
    pub requested_boards: Vec<String>,
    /// The hours the request asks its token to live, which the approval never exceeds. Absent for
    /// a request that named none and for one stored before requests could name one.
    #[serde(default)]
    pub requested_hours: Option<i64>,
    /// Why the client asks, in its own words, which nothing verifies.
    #[serde(default)]
    pub reason: Option<String>,
    /// The name of the preset the request asked for, absent for a request that asked for custom
    /// permissions or a role.
    #[serde(default)]
    pub preset: Option<String>,
    /// The tokens the request asks for, in request order. Empty for a request that asks for one
    /// token through `scope`, `permissions` and `requested_role`.
    #[serde(default)]
    pub grants: Vec<DeviceGrantRow>,
    /// What the approval lets the issued tokens do about issuing root tokens. Plain until the
    /// request is approved.
    #[serde(default)]
    pub issuance: Issuance,
}

/// Whether a device approval opts the tokens it issues in to issuing root tokens, or names the
/// opted-in token that approved it as their maker.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Issuance {
    /// The issued tokens hold no opt-in and name no maker.
    #[default]
    Plain,
    /// The owner opted in, in the browser, each issued token that holds the all grant.
    OptedIn,
    /// The opted-in token with this id approved the request, so each issued token names it as its
    /// maker.
    MadeBy(String),
}

/// One token a device request asks for, among several.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceGrantRow {
    /// The name the issued token takes, unique among the request's grants ignoring case.
    pub name: String,
    /// The scope the grant asks for, the label of `permissions`.
    pub scope: AuthScope,
    /// The permissions the grant asks for.
    pub permissions: BTreeSet<Permission>,
    /// The name of the standard role the grant asked for, absent for a grant that asked for a
    /// preset.
    pub requested_role: Option<String>,
    /// The agent role the owner approved the grant as. Absent until the approval sets it.
    pub role_id: Option<String>,
    /// Whether the grant asked for the all grant, which the approved token holds only while its
    /// approved permissions are still every permission an all grant holds.
    #[serde(default)]
    pub all: bool,
}

impl DeviceAuthRow {
    /// Returns whether the token this request issues holds the all grant: the request asked for it
    /// and the approval left every permission of it in place.
    #[must_use]
    pub fn holds_all(&self) -> bool {
        self.preset.as_deref() == Some(ALL_PRESET)
            && self.grants.is_empty()
            && self.permissions == Permission::all_grant()
    }

    /// Clears the all request, which an approval does when the role it chose does not hold all.
    pub fn drop_all(&mut self) {
        if self.preset.as_deref() == Some(ALL_PRESET) {
            self.preset = None;
        }
    }
}

impl DeviceGrantRow {
    /// Returns whether the token this grant issues holds the all grant: the grant asked for it and
    /// the approval left every permission of it in place.
    #[must_use]
    pub fn holds_all(&self) -> bool {
        self.all && self.permissions == Permission::all_grant()
    }
}

/// A named API token for agent/script access. The raw token is shown once
/// at creation and never stored; only its SHA-256 is persisted.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApiTokenRecord {
    pub id: String,
    pub name: String,
    /// Token prefix shown in the UI (e.g. "pomb_"), never the secret.
    pub prefix: String,
    /// Last 4 characters of the raw token, for visual identification.
    pub last4: String,
    /// Hex-encoded SHA-256 of the token, or SHA-256(salt || token) while `salt` is set.
    pub token_hash: String,
    /// Hex-encoded random salt of a token that predates the keyed lookup, empty once the token is
    /// keyed by its SHA-256.
    pub salt: String,
    /// The access the token grants.
    pub scope: AuthScope,
    /// The permissions the token holds, the preset of `scope`.
    #[serde(default)]
    pub permissions: BTreeSet<Permission>,
    /// The boards the token may reach.
    #[serde(default)]
    pub boards: BoardAccess,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    /// The network of the client that last used the token: its IPv4 address or IPv6 /48.
    #[serde(default)]
    pub last_used_network: Option<String>,
    /// The `User-Agent` of the request that last used the token, cut to 200 characters.
    #[serde(default)]
    pub last_used_agent: Option<String>,
    /// Unix timestamp, or None for no expiry.
    pub expires_at: Option<i64>,
    /// The account the token acts for.
    #[serde(default)]
    pub account_id: String,
    /// The id of the lead token that issued this one, absent for a token made in the browser.
    #[serde(default)]
    pub parent_id: Option<String>,
    /// The name of the lead token that issued this one, as it was named when it did.
    #[serde(default)]
    pub parent_name: Option<String>,
    /// The most hours a child of this token may live, set by the owner in the browser.
    #[serde(default = "default_child_token_hours")]
    pub child_lifetime_hours: i64,
    /// The role the token was issued as, empty for a token issued as none.
    #[serde(flatten)]
    pub stamp: RoleStamp,
    /// The name of the preset the token was minted from, absent for a token minted from custom
    /// permissions or as a role.
    #[serde(default)]
    pub preset: Option<String>,
    /// Whether the token holds the all grant, which covers every permission an all grant holds, the
    /// ones added later included. `permissions` stays beside it as the set the token held at issue.
    #[serde(default)]
    pub all: bool,
    /// Whether the token may create root tokens and approve device pairings over Bearer. Only the
    /// owner sets it, in the browser, and only on a token that holds the all grant.
    #[serde(default)]
    pub issues_roots: bool,
    /// Whether the owner marked the token in the browser as an integration he approves to answer
    /// as him, so what it writes reads back as `owner`. Only the admin in the browser sets or
    /// clears it, and a child or made token never holds it.
    #[serde(default)]
    pub owner_integration: bool,
    /// The id of the opted-in token that made this one, absent for a token made in the browser or
    /// by a person's approval. Unlike `parent_id` it leaves the token a root token.
    #[serde(default)]
    pub issued_by: Option<String>,
}

/// Returns the lifetime a stored token that predates the field allows its children.
fn default_child_token_hours() -> i64 {
    Hours::DEFAULT.get()
}

/// A child token lifetime in whole hours, from 1 to 8.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Hours(i64);

impl Hours {
    /// Hours a child token lives when the request names none, and the most the children of a new
    /// token may live until the owner raises it.
    pub const DEFAULT: Self = Self(1);
    /// Most hours the owner may let the children of one token live.
    pub const MAX: Self = Self(8);
    /// Fewest hours a child token may live.
    pub const MIN: Self = Self(1);

    /// Returns the lifetime for `hours`, or [`None`] when it is outside 1 to 8.
    #[must_use]
    pub fn new(hours: i64) -> Option<Self> {
        (Self::MIN.0..=Self::MAX.0)
            .contains(&hours)
            .then_some(Self(hours))
    }

    /// Returns the number of hours.
    #[must_use]
    pub const fn get(self) -> i64 {
        self.0
    }
}

/// The boards a token may reach.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BoardAccess {
    /// Every board of the account.
    #[default]
    All,
    /// Only the boards with these ids.
    Only(BTreeSet<String>),
}

impl BoardAccess {
    /// Returns whether board `board_id` lies within the access.
    #[must_use]
    pub fn allows(&self, board_id: &str) -> bool {
        match self {
            Self::All => true,
            Self::Only(ids) => ids.contains(board_id),
        }
    }

    /// Returns whether every board of this access lies within `outer`.
    #[must_use]
    pub fn within(&self, outer: &Self) -> bool {
        match (self, outer) {
            (_, Self::All) => true,
            (Self::All, Self::Only(_)) => false,
            (Self::Only(own), Self::Only(held)) => own.is_subset(held),
        }
    }

    /// Removes board `board_id` from a set, and returns whether the set held it.
    pub fn forget(&mut self, board_id: &str) -> bool {
        match self {
            Self::All => false,
            Self::Only(ids) => ids.remove(board_id),
        }
    }
}

/// What an account may do on a board it reaches. The roles are ordered, and each may do everything
/// the ones before it may.
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ToSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum BoardRole {
    /// Reads the board and everything on it, and writes nothing.
    Viewer,
    /// Adds, edits, moves, deletes and comments on tasks and logs time, and leaves the board's
    /// settings, members and layout alone.
    Member,
    /// Owns the board and does everything, including managing its members.
    Owner,
}

impl BoardRole {
    /// Returns the role as stored and as the API names it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Member => "member",
            Self::Owner => "owner",
        }
    }

    /// Returns whether the role may change the board's tasks, which a viewer may not.
    #[must_use]
    pub const fn writes(self) -> bool {
        !matches!(self, Self::Viewer)
    }

    /// Returns whether the role is the board owner's.
    #[must_use]
    pub const fn is_owner(self) -> bool {
        matches!(self, Self::Owner)
    }
}

/// An account that joined a board it does not own, with the role the board's owner gave it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardMemberRow {
    /// The board the account joined.
    pub board_id: String,
    /// The account that joined.
    pub account_id: String,
    /// The account's role, never [`BoardRole::Owner`], which the board's `owner_id` holds.
    pub role: BoardRole,
    /// Unix seconds of the account's first role on the board.
    pub added_at: i64,
}

/// Access a credential holds. The scopes are ordered, and each includes the ones before it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum AuthScope {
    /// Holds the `read` preset: every `.read` permission, so every GET except the calendar-feed
    /// secret.
    Read,
    /// Holds the `work` preset: read, plus the task workflow of creating, updating and moving
    /// tasks, claims, comments, subtasks, links, attachments, time, the timer and the watch flag.
    Work,
    /// Holds the `lead` preset: work, plus moving tasks to the recycle bin, creating boards and
    /// creating and editing columns, swimlanes, colors and fields on every board, and saving a
    /// board as a template.
    Provision,
    /// Holds the `admin` preset, every permission: deletes, board config, settings and the
    /// calendar feed.
    Admin,
}

impl AuthScope {
    /// Every scope, lowest first.
    pub const ALL: [Self; 4] = [Self::Read, Self::Work, Self::Provision, Self::Admin];

    /// Returns the scope's stored and wire spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Work => "work",
            Self::Provision => "provision",
            Self::Admin => "admin",
        }
    }

    /// Parses a submitted scope string, returning [`None`] for an unknown one.
    #[must_use]
    pub fn parse(scope: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|candidate| candidate.as_str() == scope)
    }

    /// Returns the preset of permissions this scope stands for.
    #[must_use]
    pub const fn preset(self) -> Preset {
        match self {
            Self::Read => Preset::Read,
            Self::Work => Preset::Work,
            Self::Provision => Preset::Lead,
            Self::Admin => Preset::Admin,
        }
    }

    /// Returns the permissions this scope stands for.
    #[must_use]
    pub fn permissions(self) -> BTreeSet<Permission> {
        self.preset().permissions()
    }

    /// Returns the scope that stands for `preset`.
    #[must_use]
    pub const fn of_preset(preset: Preset) -> Self {
        match preset {
            Preset::Read => Self::Read,
            Preset::Work => Self::Work,
            Preset::Lead => Self::Provision,
            Preset::Admin => Self::Admin,
        }
    }

    /// Returns the highest scope whose every permission lies within `permissions`, the label of a
    /// custom set, and [`AuthScope::Read`] when none does.
    #[must_use]
    pub fn label_of(permissions: &BTreeSet<Permission>) -> Self {
        Self::ALL
            .into_iter()
            .rev()
            .find(|scope| scope.permissions().is_subset(permissions))
            .unwrap_or(Self::Read)
    }

    /// Returns the scope whose preset holds exactly `permissions`, or [`None`] for any other set.
    #[must_use]
    pub fn exact_of(permissions: &BTreeSet<Permission>) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|scope| scope.permissions() == *permissions)
    }

    /// Returns the scope names as a quoted list for messages, e.g. `["read", "work"]`.
    #[must_use]
    pub fn quoted_list() -> String {
        let quoted: Vec<String> = Self::ALL
            .into_iter()
            .map(|scope| format!("\"{}\"", scope.as_str()))
            .collect();
        format!("[{}]", quoted.join(", "))
    }

    /// Returns the highest of the submitted scope strings, or [`None`] when the list is empty or
    /// names an unknown scope.
    #[must_use]
    pub fn highest(scopes: &[String]) -> Option<Self> {
        let parsed: Option<Vec<Self>> = scopes.iter().map(|scope| Self::parse(scope)).collect();
        parsed?.into_iter().max()
    }
}

impl ApiTokenRecord {
    /// Returns whether the owner may mark the token: it is neither a child nor a token another
    /// token made, so only a token the owner or a person's approval made takes the mark.
    #[must_use]
    pub fn markable(&self) -> bool {
        self.parent_id.is_none() && self.issued_by.is_none()
    }

    /// Returns whether what the token writes reads as the owner's: the owner marked it and it
    /// takes the mark, so no child or made token speaks as the owner through a mark it was given.
    #[must_use]
    pub fn answers_as_owner(&self) -> bool {
        self.owner_integration && self.markable()
    }

    /// Returns whether the token may create root tokens and approve device pairings: it holds the
    /// opt-in and the all grant, and was made in the browser or by a person's approval, so no child
    /// and no made token passes.
    #[must_use]
    pub fn may_issue_roots(&self) -> bool {
        self.issues_roots && self.all && self.parent_id.is_none() && self.issued_by.is_none()
    }

    /// True when the token is past its expiry (None = never expires).
    pub fn is_expired(&self, now: i64) -> bool {
        self.expires_at.map(|exp| now >= exp).unwrap_or(false)
    }

    /// Returns every permission the token holds: the stored set, plus the all grant when the token
    /// holds one. A token that was itself issued never holds `tokens.issue` through the all grant.
    #[must_use]
    pub fn effective_permissions(&self) -> BTreeSet<Permission> {
        let mut held = self.permissions.clone();
        if self.all {
            let issued = self.parent_id.is_some();
            held.extend(
                Permission::all_grant()
                    .into_iter()
                    .filter(|permission| !(issued && *permission == Permission::TokensIssue)),
            );
        }
        held
    }
}

#[cfg(test)]
mod palette_tests {
    use super::*;

    fn stale_row(value: &str) -> ColorRow {
        ColorRow {
            id: "c".to_string(),
            board_id: "b".to_string(),
            value: value.to_string(),
            label: "Label".to_string(),
            description: String::new(),
            background_hex: "#000001".to_string(),
            border_hex: "#000002".to_string(),
            light_hex: "#000003".to_string(),
            enabled: true,
            is_default: false,
            sort_order: 1,
        }
    }

    /// One method maps a standard color to the palette's hexes.
    #[test]
    fn with_palette_hexes_should_use_the_palette_for_standard_colors_only() {
        let blue = stale_row("blue").with_palette_hexes();
        assert_eq!(blue.background_hex, "#cce3ff");
        assert_eq!(blue.border_hex, "#70b0ff");
        assert_eq!(blue.light_hex, "#d6e9ff");

        let custom = stale_row("teal").with_palette_hexes();
        assert_eq!(custom.border_hex, "#000002");
    }
}

#[cfg(test)]
mod hours_tests {
    use super::*;

    #[test]
    fn hours_should_hold_only_one_to_eight() {
        // Everything outside 1 to 8 is refused
        for hours in [i64::MIN, -1, 0, 9, 400, i64::MAX] {
            assert_eq!(Hours::new(hours), None, "{hours}");
        }

        // Every hour from 1 to 8 is held, and the constants match
        for hours in 1..=8 {
            assert_eq!(Hours::new(hours).map(Hours::get), Some(hours));
        }
        assert_eq!(Hours::DEFAULT.get(), 1);
        assert_eq!(Hours::MAX.get(), 8);
    }
}

#[cfg(test)]
mod estimate_tests {
    use super::*;

    fn row_with_estimate(estimate_hours: Option<f64>) -> TaskRow {
        let mut row: TaskRow = serde_json::from_value(serde_json::json!({
            "id": "t",
            "column_id": "c",
            "swimlane_id": null,
            "name": "n",
            "description": "",
            "size": 1,
            "position": 0.0,
            "created_at": "2026-01-01T00:00:00Z",
            "completed_at": null,
            "total_minutes": 0,
        }))
        .unwrap();
        row.estimate_hours = estimate_hours;
        row
    }

    #[test]
    fn task_row_should_report_estimate_minutes() {
        // An unset estimate counts as nothing
        assert_eq!(row_with_estimate(None).estimate_minutes(), 0);

        // Whole and fractional hours convert to minutes
        assert_eq!(row_with_estimate(Some(1.5)).estimate_minutes(), 90);

        // A fractional hour rounds to the nearest minute
        assert_eq!(row_with_estimate(Some(0.0083)).estimate_minutes(), 0);
        assert_eq!(row_with_estimate(Some(0.0084)).estimate_minutes(), 1);
    }
}

#[cfg(test)]
mod custom_color_tests {
    use super::*;

    #[test]
    fn is_custom_color_should_take_plain_digits_only() {
        for value in ["custom1", "custom9", "custom10"] {
            assert!(is_custom_color(value), "{value}");
        }
        for value in [
            "custom+1",
            "custom+10",
            "custom0",
            "custom01",
            "custom11",
            "custom",
            "custom-1",
        ] {
            assert!(!is_custom_color(value), "{value}");
        }
    }
}

#[cfg(test)]
mod history_kind_tests {
    use super::*;

    #[test]
    fn as_str_should_be_the_serde_name_of_every_kind() {
        for kind in HistoryKind::ALL {
            let json = serde_json::to_string(&kind).expect("serialise");
            assert_eq!(json, format!("\"{}\"", kind.as_str()));
        }
    }

    #[test]
    fn history_kind_json_names_should_match_as_str() {
        for kind in HistoryKind::ALL {
            let name = format!("\"{}\"", kind.as_str());
            assert_eq!(serde_json::to_string(&kind).expect("serialise"), name);
            assert_eq!(
                serde_json::from_str::<HistoryKind>(&name).expect("deserialise"),
                kind
            );
        }
    }

    #[test]
    fn label_should_read_as_the_history_page_shows_it() {
        assert_eq!(HistoryKind::Moved.label(), "Column");
        assert_eq!(HistoryKind::TimeLogged.label(), "Time spent");
        assert_eq!(HistoryKind::SubtaskDueCleared.label(), "Subtask due date");
        assert_eq!(HistoryKind::Comment.label(), "Comment");
        assert_eq!(HistoryKind::OwnerGrabbed.label(), "Owner grabbed");
        assert_eq!(HistoryKind::OwnerReleased.label(), "Owner released");
    }

    #[test]
    fn an_event_stored_before_the_enum_should_still_read() {
        let stored = r#"{"id":"e1","kind":"time_logged","detail":"Logged 5m","actor":"admin","created_at":"2026-01-01T00:00:00+00:00"}"#;
        let event: TaskEvent = serde_json::from_str(stored).expect("older event");
        assert_eq!(event.kind, HistoryKind::TimeLogged);
        assert_eq!(event.kind.label(), "Time spent");
    }

    #[test]
    fn a_claim_event_stored_before_the_owner_kinds_should_read_with_its_label() {
        let cases = [
            ("claimed", HistoryKind::Claimed, "Claimed"),
            (
                "claim_released",
                HistoryKind::ClaimReleased,
                "Claim released",
            ),
            ("claim_expired", HistoryKind::ClaimExpired, "Claim expired"),
        ];
        for (name, kind, label) in cases {
            let stored = format!(
                r#"{{"id":"e1","kind":"{name}","detail":"Claimed by a","actor":"admin","created_at":"2026-01-01T00:00:00+00:00"}}"#
            );
            let event: TaskEvent = serde_json::from_str(&stored).expect("older event");
            assert_eq!(event.kind, kind);
            assert_eq!(event.kind.label(), label);
        }
    }

    #[test]
    fn an_epic_event_stored_before_the_enum_should_read_with_its_label() {
        let cases = [
            ("kind_changed", HistoryKind::KindChanged, "Kind changed"),
            ("closed", HistoryKind::Closed, "Closed"),
            ("reopened", HistoryKind::Reopened, "Reopened"),
        ];
        for (name, kind, label) in cases {
            let stored = format!(
                r#"{{"id":"e1","kind":"{name}","detail":"Closed the epic","actor":"admin","created_at":"2026-01-01T00:00:00+00:00"}}"#
            );
            let event: TaskEvent = serde_json::from_str(&stored).expect("older event");
            assert_eq!(event.kind, kind);
            assert_eq!(event.kind.label(), label);
        }
    }
}

#[cfg(test)]
mod task_kind_tests {
    use super::*;

    #[test]
    fn task_kind_json_names_should_match_as_str() {
        for kind in [TaskKind::Task, TaskKind::Epic] {
            let json = serde_json::to_string(&kind).expect("serialise");
            assert_eq!(json, format!("\"{}\"", kind.as_str()));
        }
    }
}

#[cfg(test)]
mod entry_kind_tests {
    use super::*;

    #[test]
    fn parse_should_round_trip_every_kind_through_as_str() {
        for kind in [
            EntryKind::Pomodoro,
            EntryKind::Stopwatch,
            EntryKind::ShortBreak,
            EntryKind::LongBreak,
            EntryKind::Manual,
        ] {
            assert_eq!(EntryKind::parse(kind.as_str()), Some(kind));
        }
    }
}

#[cfg(test)]
mod backup_settings_tests {
    use super::*;

    fn with(interval_hours: u32, keep: u32) -> BackupSettings {
        BackupSettings {
            enabled: true,
            interval_hours,
            keep,
        }
    }

    #[test]
    fn default_should_be_off_daily_and_keep_seven() {
        let settings = BackupSettings::default();
        assert_eq!(
            (settings.enabled, settings.interval_hours, settings.keep),
            (
                false,
                BackupSettings::DEFAULT_INTERVAL_HOURS,
                BackupSettings::DEFAULT_KEEP
            )
        );
        assert_eq!(settings.validate(), Ok(()));
    }

    #[test]
    fn validate_should_accept_the_bounds() {
        for (hours, keep) in [
            (1, 1),
            (168, 90),
            (
                BackupSettings::DEFAULT_INTERVAL_HOURS,
                BackupSettings::DEFAULT_KEEP,
            ),
        ] {
            assert_eq!(with(hours, keep).validate(), Ok(()), "{hours} {keep}");
        }
    }

    #[test]
    fn validate_should_refuse_values_outside_the_bounds() {
        for (hours, keep) in [(0, 7), (169, 7), (24, 0), (24, 91)] {
            assert!(with(hours, keep).validate().is_err(), "{hours} {keep}");
        }
        assert!(
            with(0, 7)
                .validate()
                .unwrap_err()
                .contains("interval_hours")
        );
        assert!(with(24, 91).validate().unwrap_err().contains("keep"));
    }

    #[test]
    fn deserialize_should_fill_missing_fields_with_defaults() {
        let settings: BackupSettings = serde_json::from_str(r#"{"enabled":true}"#).expect("json");
        assert_eq!(
            settings,
            with(
                BackupSettings::DEFAULT_INTERVAL_HOURS,
                BackupSettings::DEFAULT_KEEP
            )
        );
    }
}

#[cfg(test)]
mod attachment_limit_tests {
    use super::*;

    fn with(max_attachment_mib: u32) -> DiskLimits {
        DiskLimits {
            max_attachment_mib,
            ..DiskLimits::default()
        }
    }

    #[test]
    fn validate_should_hold_the_attachment_limit_to_what_the_archive_carries() {
        assert!(with(1).validate().is_ok());
        assert!(with(50).validate().is_ok());
        assert!(with(8191).validate().is_ok());
        for refused in [0, 8192] {
            let error = with(refused).validate().unwrap_err();
            assert!(error.contains("max_attachment_mib"), "{refused}: {error}");
        }
    }

    #[test]
    fn default_should_hold_65536_mib_per_board() {
        assert_eq!(Quotas::DEFAULT_STORED_MIB_PER_BOARD, 65_536);
        assert_eq!(Quotas::default().stored_mib_per_board, 65_536);
    }

    #[test]
    fn deserialize_should_default_the_limits_an_older_row_lacks() {
        let disk: DiskLimits = serde_json::from_value(
            serde_json::json!({"max_database_mib": null, "min_free_mib": 0}),
        )
        .expect("disk");
        assert_eq!(
            disk.max_attachment_mib,
            DiskLimits::DEFAULT_MAX_ATTACHMENT_MIB
        );
        let mut quotas = serde_json::to_value(Quotas::default()).expect("json");
        quotas
            .as_object_mut()
            .expect("object")
            .remove("stored_mib_per_board");
        let quotas: Quotas = serde_json::from_value(quotas).expect("quotas");
        assert_eq!(
            quotas.stored_mib_per_board,
            Quotas::DEFAULT_STORED_MIB_PER_BOARD
        );
    }
}

#[cfg(test)]
mod count_noun_tests {
    use super::*;

    #[test]
    fn count_noun_should_pluralize_every_count_but_one() {
        assert_eq!(count_noun(0, "board"), "0 boards");
        assert_eq!(count_noun(1, "board"), "1 board");
        assert_eq!(count_noun(3, "unused board"), "3 unused boards");
    }
}

#[cfg(test)]
mod owner_suffix_tests {
    use super::*;

    fn owner(lease_expires_at: Option<&str>) -> Owner {
        Owner {
            holder: OwnerHolder::Human { id: "m".into() },
            lease_expires_at: lease_expires_at.map(str::to_string),
            role: None,
            since: None,
        }
    }

    #[test]
    fn until_suffix_should_end_with_the_lease_end() {
        assert_eq!(
            owner(Some("2026-01-02T03:04:05+00:00")).until_suffix(),
            " until 2026-01-02T03:04:05+00:00"
        );
        assert_eq!(owner(None).until_suffix(), "");
    }
}

#[cfg(test)]
mod responsible_tests {
    use super::*;

    #[test]
    fn responsible_should_round_trip_through_json_with_a_kind_tag() {
        let session = Responsible::Session {
            name: "coord".into(),
        };
        let json = serde_json::to_value(&session).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"kind": "session", "name": "coord"})
        );
        let back: Responsible = serde_json::from_value(json).unwrap();
        assert_eq!(back, session);
        let bare = serde_json::json!({"kind": "member"});
        assert!(serde_json::from_value::<Responsible>(bare).is_err());
    }
}

#[cfg(test)]
mod settings_cap_tests {
    use super::*;

    fn remembering(boards: usize, state: &str) -> Settings {
        Settings {
            remembered_filters: (0..boards)
                .map(|n| (format!("board-{n}"), state.to_string()))
                .collect(),
            ..Settings::default()
        }
    }

    #[test]
    fn remembered_filters_should_hold_50_boards_and_refuse_a_51st() {
        assert_eq!(remembering(50, "{}").check_caps(None), Ok(()));
        assert_eq!(
            remembering(51, "{}").check_caps(None),
            Err(TooLong {
                field: "remembered_filters",
                cap: Cap::Items(50),
            })
        );
    }

    #[test]
    fn remembered_filters_should_hold_4_kib_a_state_and_refuse_a_byte_more() {
        assert_eq!(
            remembering(1, &"x".repeat(4 * 1024)).check_caps(None),
            Ok(())
        );
        assert_eq!(
            remembering(1, &"x".repeat(4 * 1024 + 1)).check_caps(None),
            Err(TooLong {
                field: "remembered_filter.filter",
                cap: Cap::Bytes(4 * 1024),
            })
        );
    }

    #[test]
    fn remembered_filters_should_let_a_row_past_the_caps_be_saved_unchanged() {
        let held = remembering(51, &"x".repeat(4 * 1024 + 1));
        assert_eq!(held.check_caps(Some(&held)), Ok(()));
    }
}

#[cfg(test)]
mod limit_unit_tests {
    use super::*;

    #[test]
    fn as_str_should_match_the_serde_name() {
        for unit in [LimitUnit::Count, LimitUnit::Hours] {
            let json = serde_json::to_value(unit).unwrap();
            assert_eq!(json, serde_json::json!(unit.as_str()));
        }
        assert_eq!(LimitUnit::Count.as_str(), "count");
        assert_eq!(LimitUnit::Hours.as_str(), "hours");
    }
}

#[cfg(test)]
mod link_kind_relation_tests {
    use super::*;

    #[test]
    fn is_relation_should_hold_for_blocked_by_and_related_only() {
        let kinds = [
            LinkKind::BlockedBy,
            LinkKind::Blocks,
            LinkKind::Related,
            LinkKind::Parent,
            LinkKind::Child,
        ];
        let relations: Vec<bool> = kinds.iter().map(|kind| kind.is_relation()).collect();
        assert_eq!(relations, [true, false, true, false, false]);
    }

    #[test]
    fn blocks_holder_should_hold_for_blocked_by_only() {
        let kinds = [
            LinkKind::BlockedBy,
            LinkKind::Blocks,
            LinkKind::Related,
            LinkKind::Parent,
            LinkKind::Child,
        ];
        let blocks: Vec<bool> = kinds.iter().map(|kind| kind.blocks_holder()).collect();
        assert_eq!(blocks, [true, false, false, false, false]);
    }

    #[test]
    fn link_kind_should_name_its_phrase() {
        let phrases = [
            LinkKind::BlockedBy,
            LinkKind::Blocks,
            LinkKind::Related,
            LinkKind::Parent,
            LinkKind::Child,
        ]
        .map(LinkKind::phrase);
        assert_eq!(
            phrases,
            [
                "Depends on",
                "Required by",
                "Relates to",
                "Part of",
                "Umbrella of"
            ]
        );
    }
}

#[cfg(test)]
mod subtask_row_tests {
    use super::*;

    #[test]
    fn a_subtask_row_with_a_stored_token_id_should_still_load() {
        let row = serde_json::json!({
            "id": "sub",
            "name": "Step",
            "done": true,
            "token_id": "tok",
            "member_ids": ["m1"],
        });
        let subtask: Subtask = serde_json::from_value(row).unwrap();
        assert_eq!(subtask.id, "sub");
        assert_eq!(subtask.name, "Step");
        assert!(subtask.done);
    }
}

#[cfg(test)]
mod role_stamp_tests {
    use super::*;

    #[must_use]
    fn comment_json() -> Value {
        serde_json::json!({
            "id": "c1",
            "author": "alice",
            "body": "done",
            "created_at": "2026-12-01T00:00:00Z",
        })
    }

    #[must_use]
    fn stamped() -> RoleStamp {
        RoleStamp {
            role_id: Some("r1".to_string()),
            role_name: Some("planner".to_string()),
            label: Some("agent-1".to_string()),
        }
    }

    #[test]
    fn role_stamp_should_flatten_into_task_comment_json() {
        let mut json = comment_json();
        json["role_id"] = "r1".into();
        json["role_name"] = "planner".into();
        json["label"] = "agent-1".into();
        let comment: TaskComment = serde_json::from_value(json).expect("comment");
        assert_eq!(comment.stamp, stamped());

        let written = serde_json::to_value(&comment).expect("json");
        assert_eq!(written["role_id"], "r1");
        assert_eq!(written["role_name"], "planner");
        assert_eq!(written["label"], "agent-1");
        assert!(written.get("stamp").is_none());
    }

    #[test]
    fn role_stamp_should_flatten_into_every_other_stored_struct() {
        let rows = [
            serde_json::json!({
                "id": "a1", "name": "f.txt", "mime": "text/plain", "size": 1,
                "uploaded_by": "alice", "created_at": "2026-12-01T00:00:00Z",
            }),
            serde_json::json!({
                "id": "e1", "kind": "created", "detail": "Created", "actor": "alice",
                "created_at": "2026-12-01T00:00:00Z",
            }),
            serde_json::json!({
                "kind": "task_added", "task_id": "t1", "actor_kind": "user",
                "at": "2026-12-01T00:00:00Z",
            }),
        ];
        for (index, mut row) in rows.into_iter().enumerate() {
            row["role_id"] = "r1".into();
            row["role_name"] = "planner".into();
            row["label"] = "agent-1".into();
            match index {
                0 => assert_flat::<TaskAttachment>(&row, |item| &item.stamp),
                1 => assert_flat::<TaskEvent>(&row, |item| &item.stamp),
                _ => assert_flat::<BoardEventRow>(&row, |item| &item.stamp),
            }
        }
    }

    fn assert_flat<T>(row: &Value, stamp: fn(&T) -> &RoleStamp)
    where
        T: serde::de::DeserializeOwned + Serialize,
    {
        let item: T = serde_json::from_value(row.clone()).expect("row");
        assert_eq!(stamp(&item), &stamped());
        let written = serde_json::to_value(&item).expect("json");
        for key in ["role_id", "role_name", "label"] {
            assert_eq!(written[key], row[key], "{key}");
        }
        assert!(written.get("stamp").is_none());
    }

    #[test]
    fn role_stamp_should_read_a_comment_without_a_role() {
        // Read a comment stored with no role keys
        let comment: TaskComment = serde_json::from_value(comment_json()).expect("comment");
        assert_eq!(comment.stamp, RoleStamp::default());

        // Write it back without role keys
        let written = serde_json::to_value(&comment).expect("json");
        for key in ["role_id", "role_name", "label"] {
            assert!(written.get(key).is_none(), "{key}");
        }

        // Read a comment whose role keys are null
        let mut nulls = comment_json();
        for key in ["role_id", "role_name", "label"] {
            nulls[key] = Value::Null;
        }
        let comment: TaskComment = serde_json::from_value(nulls).expect("comment");
        assert_eq!(comment.stamp, RoleStamp::default());
    }

    #[test]
    fn attribution_should_format_from_a_role_stamp() {
        let parent = ParentToken {
            id: "p".to_string(),
            name: "lead".to_string(),
        };
        let none = RoleStamp::default();
        let no_label = RoleStamp {
            label: None,
            ..stamped()
        };
        assert_eq!(
            attribution("alice", Some("tok"), None, &stamped()),
            "planner (agent-1)"
        );
        assert_eq!(
            attribution("alice", Some("tok"), None, &no_label),
            "planner"
        );
        assert_eq!(
            attribution("api-token", Some("tok"), Some(&parent), &none),
            "api-token (tok <- lead)"
        );
        assert_eq!(attribution("alice", None, None, &none), "alice");
    }
}
