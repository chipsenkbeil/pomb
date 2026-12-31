use std::collections::HashMap;
use std::mem::{Discriminant, discriminant};
use std::sync::Arc;
use std::time::Instant;

use chrono::{DateTime, NaiveDate, NaiveTime, TimeDelta, Utc};
use serde::Serialize;
use serde_json::Value;
use utoipa::ToSchema;

use crate::models::{
    BoardRow, ColorRow, ColumnRow, FieldDefRow, FieldKind, LinkKind, OwnerHolder, SwimlaneRow,
    TaskKind, TaskRow, valid_field_key,
};

/// Longest query accepted, in characters.
pub const MAX_QUERY_CHARS: usize = 500;

/// The character that starts a term naming a custom field by its key, as in `$agentctl.turn:owner`.
pub const CUSTOM_PREFIX: char = '$';

/// Every qualifier a term may start with, in the order the finder lists them.
pub const KEYS: [&str; QUALIFIERS.len()] = qualifier_names();

/// A key a term may start with.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Qualifier {
    /// The fields the text terms search.
    In,
    /// The board of a card.
    Board,
    /// The column of a card.
    Column,
    /// The swimlane of a card.
    Lane,
    /// A label of a card.
    Label,
    /// The color of a card.
    Color,
    /// The id of a card.
    Id,
    /// The status of a card.
    Is,
    /// A text of a card.
    Text(TextTarget),
    /// A number of a card.
    Number(NumberTarget),
    /// A time of a card.
    Date(DateTarget),
    /// A name a card holds.
    Named(NamedTarget),
    /// A link of a card.
    Link,
    /// The kind of a card.
    Kind,
    /// A part of a card that holds nothing.
    No,
}

impl Qualifier {
    /// Returns the qualifier a lowercase `key` spells.
    #[must_use]
    fn parse(key: &str) -> Option<Self> {
        QUALIFIERS
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, qualifier)| *qualifier)
    }

    /// Returns the part of a card that `no:` finds empty for this qualifier.
    #[must_use]
    fn absent(self) -> Option<Absent> {
        match self {
            Self::Text(target) => Some(Absent::Text(target)),
            Self::Number(target) => Some(Absent::Number(target)),
            Self::Date(target) => Some(Absent::Date(target)),
            Self::Named(target) => Some(Absent::Named(target)),
            Self::Link => Some(Absent::Link),
            Self::Label => Some(Absent::Label),
            Self::Color => Some(Absent::Color),
            Self::In
            | Self::Board
            | Self::Column
            | Self::Lane
            | Self::Id
            | Self::Is
            | Self::Kind
            | Self::No => None,
        }
    }
}

/// Every qualifier with its key, in the order the finder lists them.
const QUALIFIERS: [(&str, Qualifier); 27] = [
    ("in", Qualifier::In),
    ("board", Qualifier::Board),
    ("column", Qualifier::Column),
    ("lane", Qualifier::Lane),
    ("label", Qualifier::Label),
    ("color", Qualifier::Color),
    ("id", Qualifier::Id),
    ("is", Qualifier::Is),
    ("title", Qualifier::Text(TextTarget::Title)),
    ("description", Qualifier::Text(TextTarget::Description)),
    ("subtask", Qualifier::Text(TextTarget::Subtask)),
    ("comment", Qualifier::Text(TextTarget::Comment)),
    ("size", Qualifier::Number(NumberTarget::Size)),
    ("estimate", Qualifier::Number(NumberTarget::Estimate)),
    ("points", Qualifier::Number(NumberTarget::Points)),
    ("due", Qualifier::Date(DateTarget::Due)),
    ("created", Qualifier::Date(DateTarget::Created)),
    ("updated", Qualifier::Date(DateTarget::Updated)),
    ("completed", Qualifier::Date(DateTarget::Completed)),
    ("moved", Qualifier::Date(DateTarget::Moved)),
    ("assignee", Qualifier::Named(NamedTarget::Assignee)),
    ("author", Qualifier::Named(NamedTarget::Author)),
    ("attachment", Qualifier::Named(NamedTarget::Attachment)),
    ("link", Qualifier::Link),
    ("number", Qualifier::Named(NamedTarget::Number)),
    ("kind", Qualifier::Kind),
    ("no", Qualifier::No),
];

/// Returns the keys of [`QUALIFIERS`].
#[must_use]
const fn qualifier_names() -> [&'static str; QUALIFIERS.len()] {
    let mut names = [""; QUALIFIERS.len()];
    let mut index = 0;
    while index < QUALIFIERS.len() {
        names[index] = QUALIFIERS[index].0;
        index += 1;
    }
    names
}

/// Seconds in a day.
const DAY_SECONDS: i64 = 86_400;

/// Most terms a query may hold.
pub const MAX_TERMS: usize = 20;

/// Fewest characters of a task id an `id:` filter or a bare id word may hold.
pub const MIN_ID_CHARS: usize = 6;

/// Names a part of a card a query can search, in the order a match in it ranks.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Field {
    /// The task name.
    Title,
    /// The task description.
    Description,
    /// The names of the task's subtasks.
    Subtasks,
    /// The bodies of the task's comments.
    Comments,
}

impl Field {
    /// Every field, in ranking order.
    const ALL: [Self; 4] = [
        Self::Title,
        Self::Description,
        Self::Subtasks,
        Self::Comments,
    ];

    /// Returns the field named by the folded `value`, or [`None`].
    fn parse(value: &str) -> Option<Self> {
        match value {
            "title" => Some(Self::Title),
            "description" => Some(Self::Description),
            "subtasks" => Some(Self::Subtasks),
            "comments" => Some(Self::Comments),
            _ => None,
        }
    }
}

/// Names where a card stands, in the order cards rank.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// The card sits in a column that is not a done column, on a board that is not archived.
    Open,
    /// The card sits in a done column of a board that is not archived.
    Done,
    /// The card sits on an archived board.
    Archived,
}

impl Status {
    /// Returns the status named by the folded `value`, or [`None`].
    fn parse(value: &str) -> Option<Self> {
        match value {
            "open" => Some(Self::Open),
            "done" => Some(Self::Done),
            "archived" => Some(Self::Archived),
            _ => None,
        }
    }
}

/// A run of characters in a text, as offsets counted in characters from its start.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct Range {
    /// Offset of the first matched character.
    pub start: usize,
    /// Offset one past the last matched character.
    pub end: usize,
}

/// A card that matched a query.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Hit {
    /// The task id.
    pub task_id: String,
    /// The task name.
    pub name: String,
    /// The board the task sits on.
    pub board_id: String,
    /// The name of that board.
    pub board_name: String,
    /// The column the task sits in.
    pub column_id: String,
    /// The name of that column.
    pub column_name: String,
    /// Where the card stands: `open`, `done` or `archived`.
    pub status: Status,
    /// The best field the query matched: `title`, `description`, `subtasks` or `comments`.
    /// A query with no text to match reports `title`.
    pub matched_field: Field,
    /// For `subtasks` and `comments`, the position (from 0) of the matched subtask or comment in
    /// the task's own list, as the task detail returns it. Null for the other fields.
    pub matched_index: Option<usize>,
    /// The matched character ranges, counted in characters (not bytes) from the start of the
    /// matched text: the title, the description, the matched subtask's name or the matched
    /// comment's body. Sorted, without overlaps, and empty for a query with no text to match.
    pub ranges: Vec<Range>,
    /// How far into the text and how scattered the matches are, which ranks equal fields.
    #[serde(skip)]
    #[schema(ignore)]
    score: usize,
    /// Whether a bare word matched the start of the task id, which ranks above every text match.
    #[serde(skip)]
    #[schema(ignore)]
    by_id: bool,
}

impl Hit {
    /// Sorts `hits` best first: cards a bare word matched by id, then open before done before
    /// archived, then by matched field, then by score, then by name and id.
    pub fn rank(hits: &mut [Self]) {
        hits.sort_by(|a, b| {
            b.by_id
                .cmp(&a.by_id)
                .then_with(|| a.status.cmp(&b.status))
                .then_with(|| a.matched_field.cmp(&b.matched_field))
                .then_with(|| a.score.cmp(&b.score))
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.task_id.cmp(&b.task_id))
        });
    }
}

/// A board with the lookups a card needs to be placed: its columns and colors.
#[derive(Debug)]
pub struct BoardView {
    /// The board's id.
    id: String,
    /// The board's name.
    name: String,
    /// Whether the board is archived.
    archived: bool,
    /// The columns by id.
    columns: HashMap<String, ColumnRow>,
    /// The colors by id.
    colors: HashMap<String, ColorRow>,
    /// The swimlanes, with the lane a card with no lane sits in resolved by `main_lane`.
    lanes: Vec<SwimlaneRow>,
    /// The id of the board's main lane, if it has a lane.
    main_lane: Option<String>,
    /// The custom field definitions by key.
    fields: HashMap<String, FieldDefRow>,
    /// The folded usernames of the members that hold cards, by user id.
    members: HashMap<String, String>,
    /// The links that other cards hold to the cards of this board.
    inbound: Arc<Inbound>,
}

/// The links cards hold to other cards, found from the card they target.
#[derive(Debug, Default)]
pub struct Inbound {
    /// For each target card id, the kind the target sees and the id of the card that holds it.
    held: HashMap<String, Vec<(LinkKind, String)>>,
}

impl Inbound {
    /// Records the links `holder` holds, as each target sees them.
    pub fn note(&mut self, holder: &TaskRow) {
        for link in &holder.links {
            self.held
                .entry(link.target_id.clone())
                .or_default()
                .push((link.kind.seen_by_target(), holder.id.clone()));
        }
    }

    /// Returns the links other cards hold to card `id`, as it sees them.
    #[must_use]
    fn to(&self, id: &str) -> &[(LinkKind, String)] {
        self.held.get(id).map_or(&[], Vec::as_slice)
    }
}

impl BoardView {
    /// Creates the view of `board` with its `columns`, `colors`, swimlanes `lanes` and custom
    /// `fields`.
    #[must_use]
    pub fn new(
        board: &BoardRow,
        columns: Vec<ColumnRow>,
        colors: Vec<ColorRow>,
        lanes: Vec<SwimlaneRow>,
        fields: Vec<FieldDefRow>,
    ) -> Self {
        Self {
            id: board.id.clone(),
            name: board.name.clone(),
            archived: board.config_bool("archived"),
            main_lane: board.main_swimlane(&lanes),
            fields: fields
                .into_iter()
                .map(|field| (field.key.clone(), field))
                .collect(),
            members: HashMap::new(),
            inbound: Arc::default(),
            lanes,
            columns: columns
                .into_iter()
                .map(|column| (column.id.clone(), column))
                .collect(),
            colors: colors
                .into_iter()
                .map(|color| (color.id.clone(), color))
                .collect(),
        }
    }

    /// Records the links that other cards hold to the cards of this board, which a `link:` term
    /// and `no:link` read.
    pub fn set_inbound(&mut self, inbound: Arc<Inbound>) {
        self.inbound = inbound;
    }

    /// Returns whether the username of member `id` was recorded.
    #[must_use]
    pub fn has_member(&self, id: &str) -> bool {
        self.members.contains_key(id)
    }

    /// Records the `username` of member `id`, which an `assignee:` term matches.
    pub fn add_member(&mut self, id: &str, username: &str) {
        self.members.insert(id.to_string(), fold_str(username));
    }

    /// Returns the lane that holds `task`, which for a card with no lane is the main lane.
    #[must_use]
    fn lane_of(&self, task: &TaskRow) -> Option<&SwimlaneRow> {
        let id = task.swimlane_id.as_ref().or(self.main_lane.as_ref())?;
        self.lanes.iter().find(|lane| lane.id == *id)
    }
}

/// Which lanes a `lane:` term keeps.
#[derive(Clone, Debug)]
enum LaneTerm {
    /// Every archived lane.
    Archived,
    /// The lane with this id or name, folded to lowercase.
    Named(String),
}

/// How a term filters, with its value folded to lowercase.
#[derive(Clone, Debug)]
enum Filter {
    /// The board's id or name.
    Board(String),
    /// The column's id or name.
    Column(String),
    /// The swimlane the card sits in.
    Lane(LaneTerm),
    /// One of the task's labels.
    Label(String),
    /// The task color's id or label.
    Color(String),
    /// The card's status.
    Is(Status),
    /// The start of the task id.
    Id(String),
    /// A text of the card.
    Text(TextTarget, TextMatch),
    /// A number of the card.
    Number(NumberTarget, Span<f64>),
    /// A time of the card, as seconds since the epoch.
    Date(DateTarget, Span<i64>),
    /// A name of the card, folded.
    Named(NamedTarget, String),
    /// A link of the card.
    Link(LinkTerm),
    /// Whether the card is a task or an epic.
    Kind(TaskKind),
    /// The card holds no value for the part.
    Absent(Absent),
    /// The value of a custom field.
    Custom(CustomTerm),
}

impl Filter {
    /// Returns whether a card must satisfy every filter of this kind, where the other kinds accept
    /// a card that satisfies any of them.
    #[must_use]
    fn is_conjunctive(&self) -> bool {
        !matches!(
            self,
            Self::Board(_)
                | Self::Column(_)
                | Self::Lane(_)
                | Self::Color(_)
                | Self::Is(_)
                | Self::Id(_)
        )
    }
}

/// A text of a card that a keyed term searches.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum TextTarget {
    /// The task name.
    Title,
    /// The task description.
    Description,
    /// A subtask name.
    Subtask,
    /// A comment body.
    Comment,
}

/// What a keyed text term looks for, folded to lowercase.
#[derive(Clone, Debug)]
enum TextMatch {
    /// Characters that appear in order, the first at the start of a word.
    Fuzzy(Vec<char>),
    /// The whole text, ignoring case.
    Whole(Vec<char>),
}

impl TextMatch {
    /// Returns the folded characters the term holds.
    #[must_use]
    fn chars(&self) -> &[char] {
        match self {
            Self::Fuzzy(chars) | Self::Whole(chars) => chars,
        }
    }

    /// Returns whether `text` satisfies the term.
    #[must_use]
    fn holds(&self, text: &str) -> bool {
        match self {
            Self::Fuzzy(word) => locate_fuzzy(word, &fold_chars(text)).is_some(),
            Self::Whole(_) => self.holds_whole(text),
        }
    }

    /// Returns whether `text` is the whole value of the term, ignoring case.
    #[must_use]
    fn holds_whole(&self, text: &str) -> bool {
        fold_chars(text.trim()) == self.chars()
    }
}

/// A number of a card.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum NumberTarget {
    /// The size in pomodori.
    Size,
    /// The estimate in hours.
    Estimate,
    /// The points.
    Points,
}

/// A time of a card.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum DateTarget {
    /// The due date.
    Due,
    /// When the card was created.
    Created,
    /// When the card was last written.
    Updated,
    /// When the card was completed.
    Completed,
    /// When the card entered its column.
    Moved,
}

/// A name a card holds, matched as a whole.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum NamedTarget {
    /// The holder of the card.
    Assignee,
    /// The author of a comment.
    Author,
    /// The name of an attachment.
    Attachment,
    /// The number such as `PS-1`.
    Number,
}

/// What a `link:` term names.
#[derive(Clone, Debug)]
enum LinkTerm {
    /// The kind of a link.
    Kind(LinkKind),
    /// The start of the id a link targets, folded.
    Target(String),
}

/// A part of a card a `no:` term finds empty.
#[derive(Clone, Debug)]
enum Absent {
    /// A text.
    Text(TextTarget),
    /// A number.
    Number(NumberTarget),
    /// A time.
    Date(DateTarget),
    /// A name.
    Named(NamedTarget),
    /// Any link.
    Link,
    /// Any label.
    Label,
    /// A color.
    Color,
    /// A custom field.
    Custom(CustomKey),
}

/// The key of a custom field a term names.
#[derive(Clone, Debug)]
struct CustomKey {
    /// The term as typed, for the messages.
    term: String,
    /// The field key, lowercase.
    key: String,
    /// Whether the term spelled the key without [`CUSTOM_PREFIX`].
    bare: bool,
}

impl CustomKey {
    /// Returns the definitions among `defs` that carry the key.
    fn defs<'a>(&'a self, defs: &'a [FieldDefRow]) -> impl Iterator<Item = &'a FieldDefRow> {
        defs.iter().filter(|def| def.key == self.key)
    }

    /// Returns an error when no definition in `defs` carries the key.
    fn check(&self, defs: &[FieldDefRow]) -> Result<(), String> {
        if self.defs(defs).next().is_some() {
            return Ok(());
        }
        Err(if self.bare {
            format!("unknown term {}: {}", self.term, accepted_keys())
        } else {
            format!(
                "{} names no custom field on any board you can search",
                self.term
            )
        })
    }
}

/// A term on the value of a custom field, held until a board says what kind the field is.
#[derive(Clone, Debug)]
struct CustomTerm {
    /// The field the term names.
    key: CustomKey,
    /// The value read as text.
    text: TextMatch,
    /// The value read as a number or a range, or the message for a malformed one.
    number: Result<Span<f64>, String>,
    /// The value read as a bool, or none.
    boolean: Option<bool>,
}

impl CustomTerm {
    /// Returns an error when no field of `defs` carrying the key can take the value.
    fn check(&self, defs: &[FieldDefRow]) -> Result<(), String> {
        self.key.check(defs)?;
        let mut refusal = None;
        for def in self.key.defs(defs) {
            match self.refuses(def.kind) {
                Some(message) => refusal = refusal.or(Some(message)),
                None => return Ok(()),
            }
        }
        refusal.map_or(Ok(()), Err)
    }

    /// Returns the message for a value that a field of `kind` cannot take.
    #[must_use]
    fn refuses(&self, kind: FieldKind) -> Option<String> {
        match kind {
            FieldKind::Number => self.number.as_ref().err().cloned(),
            FieldKind::Bool if self.boolean.is_none() => Some(format!(
                "{} is not a bool: use true or false",
                self.key.term
            )),
            _ => None,
        }
    }

    /// Returns whether the card's value of the field satisfies the term.
    #[must_use]
    fn holds(&self, board: &BoardView, task: &TaskRow) -> bool {
        let (Some(def), Some(value)) = (
            board.fields.get(&self.key.key),
            task.fields.get(&self.key.key),
        ) else {
            return false;
        };
        match def.kind {
            FieldKind::Text | FieldKind::Multiline => {
                value.as_str().is_some_and(|text| self.text.holds(text))
            }
            FieldKind::Select => value
                .as_str()
                .is_some_and(|text| self.text.holds_whole(text)),
            FieldKind::Multiselect => value.as_array().is_some_and(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|text| self.text.holds_whole(text))
            }),
            FieldKind::Number => match (&self.number, value.as_f64()) {
                (Ok(span), Some(number)) => span.holds(number),
                _ => false,
            },
            FieldKind::Bool => self
                .boolean
                .is_some_and(|wanted| value.as_bool() == Some(wanted)),
            FieldKind::Table => value.as_array().is_some_and(|rows| {
                rows.iter()
                    .filter_map(Value::as_object)
                    .flat_map(|row| row.values())
                    .filter_map(cell_text)
                    .any(|text| self.text.holds(&text))
            }),
        }
    }
}

/// Returns the text of a table cell, or [`None`] for a cell that holds none.
#[must_use]
fn cell_text(cell: &Value) -> Option<String> {
    match cell {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// One end of a [`Span`].
#[derive(Copy, Clone, Debug)]
struct Edge<T> {
    /// Where the end sits.
    at: T,
    /// Whether a value equal to it is inside.
    inclusive: bool,
}

/// A range of values with either end open.
#[derive(Copy, Clone, Debug)]
struct Span<T> {
    /// The lower end, or none for an open end.
    low: Option<Edge<T>>,
    /// The upper end, or none for an open end.
    high: Option<Edge<T>>,
}

impl<T> Span<T>
where
    T: PartialOrd + Copy,
{
    /// Returns whether `value` lies inside the range.
    #[must_use]
    fn holds(&self, value: T) -> bool {
        self.low
            .is_none_or(|edge| value > edge.at || (edge.inclusive && value == edge.at))
            && self
                .high
                .is_none_or(|edge| value < edge.at || (edge.inclusive && value == edge.at))
    }
}

/// Why a range did not parse.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum SpanError {
    /// A part is not a value.
    Malformed,
    /// The range ends before it starts.
    Backwards,
}

/// Parses `value` as a single value, a comparison with one, or `A..B` with `*` for an open end.
/// `one` reads a single value as the first and the last instant it covers, and `end_inclusive`
/// says whether that last one is inside.
fn parse_span<T: PartialOrd + Copy>(
    value: &str,
    end_inclusive: bool,
    one: impl Fn(&str) -> Option<(T, T)>,
) -> Result<Span<T>, SpanError> {
    let point = |text: &str| one(text.trim()).ok_or(SpanError::Malformed);
    let edge = |at: T, inclusive: bool| Some(Edge { at, inclusive });

    // Read a bound that includes everything up to the end of its value
    if let Some(rest) = value.strip_prefix("<=") {
        let (_, end) = point(rest)?;
        return Ok(Span {
            low: None,
            high: edge(end, end_inclusive),
        });
    }

    // Read a bound that includes everything from the start of its value
    if let Some(rest) = value.strip_prefix(">=") {
        let (start, _) = point(rest)?;
        return Ok(Span {
            low: edge(start, true),
            high: None,
        });
    }

    // Read a bound that stops before the start of its value
    if let Some(rest) = value.strip_prefix('<') {
        let (start, _) = point(rest)?;
        return Ok(Span {
            low: None,
            high: edge(start, false),
        });
    }

    // Read a bound that starts after the end of its value
    if let Some(rest) = value.strip_prefix('>') {
        let (_, end) = point(rest)?;
        return Ok(Span {
            low: edge(end, !end_inclusive),
            high: None,
        });
    }

    // Read a range whose open end is a star
    if let Some((from, to)) = value.split_once("..") {
        let low = (from.trim() != "*").then(|| point(from)).transpose()?;
        let high = (to.trim() != "*").then(|| point(to)).transpose()?;
        if let (Some((first, _)), Some((later, _))) = (low, high)
            && first > later
        {
            return Err(SpanError::Backwards);
        }
        return Ok(Span {
            low: low.and_then(|(start, _)| edge(start, true)),
            high: high.and_then(|(_, end)| edge(end, end_inclusive)),
        });
    }

    // Read a single value as the range it covers
    let (start, end) = point(value)?;
    Ok(Span {
        low: edge(start, true),
        high: edge(end, end_inclusive),
    })
}

/// Reads a decimal number as both ends of one value.
#[must_use]
fn parse_number(text: &str) -> Option<(f64, f64)> {
    let number = text
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite())?;
    Some((number, number))
}

/// Returns the first second of `day` and the first second after it.
#[must_use]
fn day_bounds(day: NaiveDate) -> (i64, i64) {
    let start = day.and_time(NaiveTime::MIN).and_utc().timestamp();
    (start, start + DAY_SECONDS)
}

/// Returns the day `text` names relative to `today`, such as `-7d` or `+2w`.
#[must_use]
fn offset_day(text: &str, today: NaiveDate) -> Option<NaiveDate> {
    let sign = match text.chars().next()? {
        '-' => -1,
        '+' => 1,
        _ => return None,
    };
    let rest = &text[1..];
    let unit_days = match rest.chars().last()? {
        'd' => 1,
        'w' => 7,
        _ => return None,
    };
    let digits = &rest[..rest.len() - 1];
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let days = digits.parse::<i64>().ok()?.checked_mul(sign * unit_days)?;
    today.checked_add_signed(TimeDelta::try_days(days)?)
}

/// Reads a date term as the first second it covers and the first second after it. A day, a
/// keyword or an offset covers the whole day, and an RFC 3339 time covers its second.
#[must_use]
fn parse_day(text: &str, today: NaiveDate) -> Option<(i64, i64)> {
    let lower = text.to_ascii_lowercase();
    let day = match lower.as_str() {
        "today" => Some(today),
        "yesterday" => today.pred_opt(),
        "tomorrow" => today.succ_opt(),
        _ => offset_day(&lower, today).or_else(|| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()),
    };
    if let Some(day) = day {
        return Some(day_bounds(day));
    }
    let stamp = DateTime::parse_from_rfc3339(text).ok()?.timestamp();
    Some((stamp, stamp + 1))
}

/// Returns the seconds since the epoch `text` holds, as an RFC 3339 time or a day.
#[must_use]
fn stamp_of(text: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.timestamp())
        .or_else(|| {
            NaiveDate::parse_from_str(text, "%Y-%m-%d")
                .ok()
                .map(|day| day_bounds(day).0)
        })
}

/// Returns the message that lists what a key accepts, for an unknown term.
#[must_use]
fn accepted_keys() -> String {
    let keys: Vec<String> = KEYS.iter().map(|key| format!("{key}:")).collect();
    format!(
        "use {}, or {CUSTOM_PREFIX}KEY: for a custom field",
        keys.join(", ")
    )
}

/// What a number term accepts, as the end of its message.
const NUMBER_FORMS: &str =
    "a number: use 3, a comparison sign with 3, or 2..5 with * for an open end";

/// What a date term accepts, as the end of its message.
const DATE_FORMS: &str = "a date: use YYYY-MM-DD, today, yesterday, tomorrow or an offset such as -7d, alone, with a comparison sign, or as A..B with * for an open end";

/// Returns the message for a range that did not parse, where `forms` says what is accepted.
#[must_use]
fn span_message(term: &str, error: SpanError, forms: &str) -> String {
    match error {
        SpanError::Malformed => format!("{term} is not {forms}"),
        SpanError::Backwards => format!("{term} ends before it starts"),
    }
}

/// Refuses an unquoted `value` that starts a range, for a term that takes none.
fn refuse_range(term: &str, value: &str, quoted: bool) -> Result<(), String> {
    if !quoted && value.starts_with(['<', '>']) {
        return Err(format!("{term} does not take a range"));
    }
    Ok(())
}

/// Reads `value` as the whole text when quoted and as a fuzzy word otherwise.
#[must_use]
fn text_match(value: &str, quoted: bool) -> TextMatch {
    if quoted {
        TextMatch::Whole(fold_chars(value))
    } else {
        TextMatch::Fuzzy(fold_chars(value))
    }
}

/// Reads the value of a `link:` term, a link kind or the start of a task id.
fn link_term(term: &str, folded: &str) -> Result<LinkTerm, String> {
    if let Some(kind) = LinkKind::parse(folded) {
        return Ok(LinkTerm::Kind(kind));
    }
    if folded.chars().count() >= MIN_ID_CHARS {
        return Ok(LinkTerm::Target(folded.to_string()));
    }
    Err(format!(
        "{term} needs a link kind such as blocked_by or at least {MIN_ID_CHARS} characters of a task id"
    ))
}

/// Reads the key of a custom field, spelled with [`CUSTOM_PREFIX`] when `bare` is false.
fn custom_key(term: &str, name: &str, bare: bool) -> Result<CustomKey, String> {
    if name.is_empty() {
        return Err(format!("{term} has no key after {CUSTOM_PREFIX}"));
    }
    if !valid_field_key(name) {
        return Err(format!(
            "{term} is not a custom field key: use dotted lowercase words such as agentctl.turn"
        ));
    }
    Ok(CustomKey {
        term: term.to_string(),
        key: name.to_string(),
        bare,
    })
}

/// Reads the value of a `no:` term, the part of a card that holds nothing.
fn absent_target(term: &str, folded: &str) -> Result<Absent, String> {
    let absent = match Qualifier::parse(folded).and_then(Qualifier::absent) {
        Some(absent) => absent,
        None => match folded.strip_prefix(CUSTOM_PREFIX) {
            Some(name) => Absent::Custom(custom_key(term, name, false)?),
            None if valid_field_key(folded) => Absent::Custom(custom_key(term, folded, true)?),
            None => {
                return Err(format!(
                    "{term} names nothing: use a key such as due or assignee, or {CUSTOM_PREFIX}KEY for a custom field"
                ));
            }
        },
    };
    Ok(absent)
}

/// Reads a term whose key is no built-in qualifier as a term on a custom field.
fn custom_filter(term: &str, key: &str, value: &str, quoted: bool) -> Result<Filter, String> {
    let key = match key.strip_prefix(CUSTOM_PREFIX) {
        Some(name) => custom_key(term, name, false)?,
        None if valid_field_key(key) => custom_key(term, key, true)?,
        None => return Err(format!("unknown term {term}: {}", accepted_keys())),
    };
    let boolean = match value.to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    };
    Ok(Filter::Custom(CustomTerm {
        key,
        text: text_match(value, quoted),
        number: parse_span(value, true, parse_number)
            .map_err(|error| span_message(term, error, NUMBER_FORMS)),
        boolean,
    }))
}

/// Returns the keyed text of `target` on `task` that satisfies `needle`.
#[must_use]
fn text_holds(target: TextTarget, needle: &TextMatch, task: &TaskRow) -> bool {
    match target {
        TextTarget::Title => needle.holds(&task.name),
        TextTarget::Description => needle.holds(&task.description),
        TextTarget::Subtask => task
            .subtasks
            .iter()
            .any(|subtask| needle.holds(&subtask.name)),
        TextTarget::Comment => task
            .comments
            .iter()
            .any(|comment| needle.holds(&comment.body)),
    }
}

/// Returns the number of `target` on `task`, or [`None`] when the card has none.
#[must_use]
fn number_of(target: NumberTarget, task: &TaskRow) -> Option<f64> {
    match target {
        NumberTarget::Size => i32::try_from(task.size).ok().map(f64::from),
        NumberTarget::Estimate => task.estimate_hours,
        NumberTarget::Points => task.points,
    }
}

/// Returns the time of `target` on `task` in seconds since the epoch, or [`None`].
#[must_use]
fn date_of(target: DateTarget, task: &TaskRow) -> Option<i64> {
    let text = match target {
        DateTarget::Due => task.due_at.as_deref()?,
        DateTarget::Created => &task.created_at,
        DateTarget::Updated => task.last_updated(),
        DateTarget::Completed => task.completed_at.as_deref()?,
        DateTarget::Moved => task.column_entered_at(),
    };
    stamp_of(text)
}

/// Returns whether the folded `wanted` names the `target` of `task`.
#[must_use]
fn named_holds(target: NamedTarget, wanted: &str, board: &BoardView, task: &TaskRow) -> bool {
    match target {
        NamedTarget::Assignee => task
            .owner
            .as_ref()
            .is_some_and(|owner| match &owner.holder {
                OwnerHolder::Agent { name, .. } => fold_str(name) == wanted,
                OwnerHolder::Human { id } => {
                    fold_str(id) == wanted
                        || board.members.get(id).is_some_and(|name| name == wanted)
                }
            }),
        NamedTarget::Author => task
            .comments
            .iter()
            .any(|comment| fold_str(&comment.author) == wanted),
        NamedTarget::Attachment => task
            .attachments
            .iter()
            .any(|attachment| fold_str(&attachment.name) == wanted),
        NamedTarget::Number => task
            .number
            .as_ref()
            .is_some_and(|number| fold_str(number) == wanted),
    }
}

/// Returns whether `task` holds a link that `term` names.
#[must_use]
fn link_holds(term: &LinkTerm, board: &BoardView, task: &TaskRow) -> bool {
    let held = task
        .links
        .iter()
        .map(|link| (link.kind, link.target_id.as_str()));
    let seen = board
        .inbound
        .to(&task.id)
        .iter()
        .map(|(kind, holder)| (*kind, holder.as_str()));
    held.chain(seen).any(|(kind, target)| match term {
        LinkTerm::Kind(wanted) => kind == *wanted,
        LinkTerm::Target(start) => fold_str(target).starts_with(start.as_str()),
    })
}

/// Returns whether `task` holds no value for the part `absent` names.
#[must_use]
fn lacks(absent: &Absent, board: &BoardView, task: &TaskRow) -> bool {
    match absent {
        Absent::Text(TextTarget::Title) => task.name.trim().is_empty(),
        Absent::Text(TextTarget::Description) => task.description.trim().is_empty(),
        Absent::Text(TextTarget::Subtask) => task.subtasks.is_empty(),
        Absent::Text(TextTarget::Comment) => task.comments.is_empty(),
        Absent::Number(NumberTarget::Size) => task.size == 0,
        Absent::Number(target) => number_of(*target, task).is_none(),
        Absent::Date(target) => date_of(*target, task).is_none(),
        Absent::Named(NamedTarget::Assignee) => task.owner.is_none(),
        Absent::Named(NamedTarget::Author) => task.comments.is_empty(),
        Absent::Named(NamedTarget::Attachment) => task.attachments.is_empty(),
        Absent::Named(NamedTarget::Number) => task.number.is_none(),
        Absent::Link => task.links.is_empty() && board.inbound.to(&task.id).is_empty(),
        Absent::Label => task.labels.is_empty(),
        Absent::Color => task.color_id.is_none(),
        Absent::Custom(custom) => !FieldDefRow::is_filled(task.fields.get(&custom.key)),
    }
}

/// A filter, kept or inverted.
#[derive(Clone, Debug)]
struct Condition {
    /// Whether the filter excludes instead of keeps.
    negated: bool,
    /// The filter to apply.
    filter: Filter,
}

/// What a text term looks for, folded to lowercase.
#[derive(Clone, Debug)]
enum Needle {
    /// Characters that must appear in order, the first at the start of a word.
    Fuzzy(Vec<char>),
    /// Characters that must appear as one run.
    Phrase(Vec<char>),
}

/// A text term, kept or inverted.
#[derive(Clone, Debug)]
struct Word {
    /// Whether the term excludes instead of requires.
    negated: bool,
    /// What the term looks for.
    needle: Needle,
}

impl Word {
    /// Returns the digits of the term when it is a bare run of at least [`MIN_ID_CHARS`] hex
    /// digits.
    #[must_use]
    fn id_chars(&self) -> Option<&[char]> {
        let Needle::Fuzzy(chars) = &self.needle else {
            return None;
        };
        (chars.len() >= MIN_ID_CHARS && chars.iter().all(char::is_ascii_hexdigit))
            .then_some(chars.as_slice())
    }

    /// Returns whether the term is a bare run of at least [`MIN_ID_CHARS`] hex digits that starts
    /// the task `id`.
    fn matches_id(&self, id: &str) -> bool {
        self.id_chars()
            .is_some_and(|chars| fold_chars(id).starts_with(chars))
    }

    /// Returns the position of the first comment of `task` whose id the term starts, when the
    /// term is a bare run of hex digits.
    #[must_use]
    fn comment_position(&self, task: &TaskRow) -> Option<usize> {
        let chars = self.id_chars()?;
        task.comments
            .iter()
            .position(|comment| fold_chars(&comment.id).starts_with(chars))
    }
}

/// What a bare hex word of a query was found to start in the account.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Claim {
    /// No card id and no comment id starts with the word.
    Unclaimed,
    /// A card id starts with the word.
    Card,
    /// No card id but a comment id starts with the word.
    Comment,
}

/// A parsed card finder query.
///
/// A query is a list of terms separated by spaces. A plain word matches fuzzily, a quoted phrase
/// matches as a case-insensitive run of whole words, and `key:value` terms (the [`KEYS`], and the
/// key of a custom field with or without [`CUSTOM_PREFIX`]) filter. A leading `-` turns any term
/// into an exclusion. Every term must hold for a card to match.
#[derive(Clone, Debug)]
pub struct Query {
    /// The fields the text terms search.
    fields: Vec<Field>,
    /// Whether an `in:` term named the fields, which stops a bare word matching a task by id.
    narrowed: bool,
    /// The filters, all of which apply.
    conditions: Vec<Condition>,
    /// The text terms, all of which apply.
    words: Vec<Word>,
    /// What each word was found to start, in the order of `words`, or empty before the account
    /// was read, which treats every word as starting a card id.
    claims: Vec<Claim>,
}

/// Folds a character to lowercase, one character for one, so offsets stay aligned.
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// Folds every character of `text` to lowercase.
fn fold_str(text: &str) -> String {
    text.chars().map(fold).collect()
}

/// Folds every character of `text` to lowercase, as characters.
fn fold_chars(text: &str) -> Vec<char> {
    text.chars().map(fold).collect()
}

/// Splits `query` at whitespace outside quotes.
fn split_terms(query: &str) -> Result<Vec<String>, String> {
    let mut terms = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for c in query.chars() {
        if c == '"' {
            quoted = !quoted;
            current.push(c);
        } else if c.is_whitespace() && !quoted {
            if !current.is_empty() {
                terms.push(std::mem::take(&mut current));
            }
        } else {
            current.push(c);
        }
    }
    if quoted {
        return Err(format!("unclosed quote in {current}"));
    }
    if !current.is_empty() {
        terms.push(current);
    }
    Ok(terms)
}

/// Returns the text between the quotes of `quoted`, or [`None`] when it is not one quoted run.
fn unquote(quoted: &str) -> Option<&str> {
    let inner = quoted.strip_prefix('"')?.strip_suffix('"')?;
    (!inner.contains('"')).then_some(inner)
}

/// Returns whether `key` can name a filter: a letter, then letters, digits, `_`, `-` and `.`,
/// with [`CUSTOM_PREFIX`] allowed in front.
fn is_key(key: &str) -> bool {
    let Some(name) = key.strip_prefix(CUSTOM_PREFIX) else {
        return is_name(key);
    };
    name.is_empty() || is_name(name)
}

/// Returns whether `name` is a letter, then letters, digits, `_`, `-` and `.`.
#[must_use]
fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

impl Query {
    /// Parses `text` into a query.
    ///
    /// # Errors
    ///
    /// Returns a message naming the term when the query is blank or too long, holds an unknown
    /// `key:value` key or a value the key does not accept, or breaks the quoting.
    pub fn parse(text: &str) -> Result<Self, String> {
        Self::parse_on(text, Utc::now().date_naive())
    }

    /// Parses `text` into a query, reading `today`, `yesterday` and offsets of a date term from
    /// `today`.
    fn parse_on(text: &str, today: NaiveDate) -> Result<Self, String> {
        if text.chars().count() > MAX_QUERY_CHARS {
            return Err(format!("q is longer than {MAX_QUERY_CHARS} characters"));
        }
        let terms = split_terms(text)?;
        if terms.is_empty() {
            return Err("q has no terms".to_string());
        }
        if terms.len() > MAX_TERMS {
            return Err(format!("q has more than {MAX_TERMS} terms"));
        }
        let mut query = Self {
            fields: Vec::new(),
            narrowed: false,
            conditions: Vec::new(),
            words: Vec::new(),
            claims: Vec::new(),
        };
        for term in &terms {
            query.add_term(term, today)?;
        }
        query.narrowed = !query.fields.is_empty();
        if query.fields.is_empty() {
            query.fields = Field::ALL.to_vec();
        }
        Ok(query)
    }

    /// Returns whether a bare word of the query may be an id, which a card id or a comment id
    /// settles.
    #[must_use]
    pub fn has_id_words(&self) -> bool {
        !self.narrowed
            && self
                .words
                .iter()
                .any(|word| !word.negated && word.id_chars().is_some())
    }

    /// Returns whether a term reads the links other cards hold, which [`BoardView::set_inbound`]
    /// supplies.
    #[must_use]
    pub fn names_links(&self) -> bool {
        self.conditions.iter().any(|condition| {
            matches!(
                condition.filter,
                Filter::Link(_) | Filter::Absent(Absent::Link)
            )
        })
    }

    /// Returns whether a term names a custom field, which [`Query::check_fields`] settles.
    #[must_use]
    pub fn names_fields(&self) -> bool {
        self.conditions.iter().any(|condition| {
            matches!(
                condition.filter,
                Filter::Custom(_) | Filter::Absent(Absent::Custom(_))
            )
        })
    }

    /// Checks the custom field terms against `defs`, the field definitions of every board that
    /// is searched.
    ///
    /// # Errors
    ///
    /// Returns a message naming the term when a key matches no definition, or a value does not
    /// suit the kind of a field that has the key.
    pub fn check_fields(&self, defs: &[FieldDefRow]) -> Result<(), String> {
        for condition in &self.conditions {
            match &condition.filter {
                Filter::Custom(term) => term.check(defs)?,
                Filter::Absent(Absent::Custom(key)) => key.check(defs)?,
                _ => {}
            }
        }
        Ok(())
    }

    /// Returns whether a positive `id:` term limits the query to the cards whose id it starts.
    #[must_use]
    pub fn has_id_filter(&self) -> bool {
        self.conditions
            .iter()
            .any(|condition| !condition.negated && matches!(condition.filter, Filter::Id(_)))
    }

    /// Returns whether the card `id` is one the query reads by id alone: a positive `id:` term
    /// starts it, or with no such term, a bare hex word does.
    #[must_use]
    pub fn names_card(&self, id: &str) -> bool {
        if self.has_id_filter() {
            let folded = fold_str(id);
            return self.conditions.iter().any(|condition| {
                !condition.negated
                    && matches!(&condition.filter, Filter::Id(wanted) if folded.starts_with(wanted.as_str()))
            });
        }
        !self.narrowed
            && self
                .words
                .iter()
                .any(|word| !word.negated && word.matches_id(id))
    }

    /// Starts reading the account for the ids the bare hex words start, with every word
    /// unclaimed.
    pub fn begin_id_claims(&mut self) {
        self.claims = vec![Claim::Unclaimed; self.words.len()];
    }

    /// Claims the bare hex words that start the card `id`.
    pub fn claim_card(&mut self, id: &str) {
        for (word, claim) in self.words.iter().zip(self.claims.iter_mut()) {
            if *claim == Claim::Unclaimed && !word.negated && word.matches_id(id) {
                *claim = Claim::Card;
            }
        }
    }

    /// Claims the bare hex words that no card id starts and a comment id of `task` does.
    pub fn claim_comments(&mut self, task: &TaskRow) {
        for (word, claim) in self.words.iter().zip(self.claims.iter_mut()) {
            if *claim == Claim::Unclaimed && !word.negated && word.comment_position(task).is_some()
            {
                *claim = Claim::Comment;
            }
        }
    }

    /// Returns whether a bare hex word still starts no card id.
    #[must_use]
    pub fn needs_comment_ids(&self) -> bool {
        self.words.iter().zip(&self.claims).any(|(word, claim)| {
            *claim == Claim::Unclaimed && !word.negated && word.id_chars().is_some()
        }) && !self.narrowed
    }

    /// Adds one whitespace-separated `term`, a word, a phrase or a filter.
    fn add_term(&mut self, term: &str, today: NaiveDate) -> Result<(), String> {
        let (negated, body) = match term.strip_prefix('-') {
            Some(rest) if !rest.is_empty() => (true, rest),
            _ => (false, term),
        };
        if body.starts_with('"') {
            let phrase = unquote(body)
                .filter(|inner| !inner.trim().is_empty())
                .ok_or_else(|| format!("bad quoted phrase {term}"))?;
            self.words.push(Word {
                negated,
                needle: Needle::Phrase(fold_chars(phrase)),
            });
        } else if let Some((key, value)) = body.split_once(':')
            && is_key(key)
        {
            self.add_filter(term, negated, key, value, today)?;
        } else if body.contains('"') {
            return Err(format!("stray quote in {term}"));
        } else {
            self.words.push(Word {
                negated,
                needle: Needle::Fuzzy(fold_chars(body)),
            });
        }
        Ok(())
    }

    /// Adds the `key:value` filter or field choice `term` names.
    fn add_filter(
        &mut self,
        term: &str,
        negated: bool,
        key: &str,
        value: &str,
        today: NaiveDate,
    ) -> Result<(), String> {
        let quoted = value.starts_with('"');
        let value = if quoted {
            unquote(value).ok_or_else(|| format!("bad quoted value in {term}"))?
        } else if value.contains('"') {
            return Err(format!("stray quote in {term}"));
        } else {
            value
        };
        let value = value.trim();
        if value.is_empty() {
            return Err(format!("{term} has no value"));
        }
        let folded = fold_str(value);
        let key_lower = key.to_ascii_lowercase();
        let Some(qualifier) = Qualifier::parse(&key_lower) else {
            let filter = custom_filter(term, &key_lower, value, quoted)?;
            self.conditions.push(Condition { negated, filter });
            return Ok(());
        };
        let filter = match qualifier {
            Qualifier::In => {
                if negated {
                    return Err(format!("{term} cannot be excluded"));
                }
                let field = Field::parse(&folded).ok_or_else(|| {
                    format!("{term} names no field: use title, description, subtasks or comments")
                })?;
                if !self.fields.contains(&field) {
                    self.fields.push(field);
                }
                return Ok(());
            }
            Qualifier::Board => Filter::Board(folded),
            Qualifier::Column => Filter::Column(folded),
            Qualifier::Lane if folded == "archived" => Filter::Lane(LaneTerm::Archived),
            Qualifier::Lane => Filter::Lane(LaneTerm::Named(folded)),
            Qualifier::Label => Filter::Label(folded),
            Qualifier::Color => Filter::Color(folded),
            Qualifier::Id => {
                if folded.chars().count() < MIN_ID_CHARS {
                    return Err(format!(
                        "{term} needs at least {MIN_ID_CHARS} characters of a task id"
                    ));
                }
                Filter::Id(folded)
            }
            Qualifier::Is => Filter::Is(
                Status::parse(&folded)
                    .ok_or_else(|| format!("{term} is not a status: use open, done or archived"))?,
            ),
            Qualifier::Text(target) => {
                refuse_range(term, value, quoted)?;
                Filter::Text(target, text_match(value, quoted))
            }
            Qualifier::Number(target) => {
                let span = parse_span(value, true, parse_number)
                    .map_err(|error| span_message(term, error, NUMBER_FORMS))?;
                Filter::Number(target, span)
            }
            Qualifier::Date(target) => {
                let span = parse_span(value, false, |text| parse_day(text, today))
                    .map_err(|error| span_message(term, error, DATE_FORMS))?;
                Filter::Date(target, span)
            }
            Qualifier::Named(target) => {
                refuse_range(term, value, quoted)?;
                Filter::Named(target, folded)
            }
            Qualifier::Link => {
                refuse_range(term, value, quoted)?;
                Filter::Link(link_term(term, &folded)?)
            }
            Qualifier::Kind => {
                refuse_range(term, value, quoted)?;
                match folded.as_str() {
                    "task" => Filter::Kind(TaskKind::Task),
                    "epic" => Filter::Kind(TaskKind::Epic),
                    _ => return Err(format!("{term} is not a kind: use task or epic")),
                }
            }
            Qualifier::No => Filter::Absent(absent_target(term, &folded)?),
        };
        self.conditions.push(Condition { negated, filter });
        Ok(())
    }

    /// Returns the [`Hit`] for `task` on `board` when the task matches, or [`None`].
    ///
    /// A word matches a text when its characters appear in the text in order, case-insensitively,
    /// and the first one sits at the start of a word of the text. A match with fewer skipped
    /// characters scores better, and a match earlier in the text breaks a tie.
    ///
    /// # Errors
    ///
    /// Returns [`TimedOut`] when `deadline` passes before the card's texts are read.
    pub fn find(
        &self,
        board: &BoardView,
        task: &TaskRow,
        deadline: Instant,
    ) -> Result<Option<Hit>, TimedOut> {
        let Some(column) = board.columns.get(&task.column_id) else {
            return Ok(None);
        };
        let status = if board.archived {
            Status::Archived
        } else if column.is_done {
            Status::Done
        } else {
            Status::Open
        };
        if !self.passes_filters(board, column, status, task) {
            return Ok(None);
        }
        let Some(found) = self.match_text(task, deadline)? else {
            return Ok(None);
        };
        Ok(Some(Hit {
            task_id: task.id.clone(),
            name: task.name.clone(),
            board_id: board.id.clone(),
            board_name: board.name.clone(),
            column_id: column.id.clone(),
            column_name: column.name.clone(),
            status,
            matched_field: found.field,
            matched_index: found.index,
            ranges: found.ranges,
            score: found.score,
            by_id: found.by_id,
        }))
    }

    /// Returns whether the card passes every filter.
    fn passes_filters(
        &self,
        board: &BoardView,
        column: &ColumnRow,
        status: Status,
        task: &TaskRow,
    ) -> bool {
        let is_named =
            |wanted: &str, id: &str, name: &str| wanted == fold_str(id) || wanted == fold_str(name);
        let lane = board.lane_of(task);
        let in_archived_lane = lane.is_some_and(|lane| lane.archived);
        let names_lane = self
            .conditions
            .iter()
            .any(|condition| !condition.negated && matches!(condition.filter, Filter::Lane(_)));
        if in_archived_lane && !names_lane {
            return false;
        }
        let holds = |filter: &Filter| match filter {
            Filter::Board(wanted) => is_named(wanted, &board.id, &board.name),
            Filter::Column(wanted) => is_named(wanted, &column.id, &column.name),
            Filter::Lane(LaneTerm::Archived) => in_archived_lane,
            Filter::Lane(LaneTerm::Named(wanted)) => {
                lane.is_some_and(|lane| is_named(wanted, &lane.id, &lane.name))
            }
            Filter::Label(wanted) => task.labels.iter().any(|label| fold_str(label) == *wanted),
            Filter::Color(wanted) => task
                .color_id
                .as_ref()
                .and_then(|id| board.colors.get(id))
                .is_some_and(|color| is_named(wanted, &color.id, &color.label)),
            Filter::Is(wanted) => *wanted == status,
            Filter::Id(wanted) => fold_str(&task.id).starts_with(wanted.as_str()),
            Filter::Text(target, needle) => text_holds(*target, needle, task),
            Filter::Number(target, span) => {
                number_of(*target, task).is_some_and(|number| span.holds(number))
            }
            Filter::Date(target, span) => {
                date_of(*target, task).is_some_and(|stamp| span.holds(stamp))
            }
            Filter::Named(target, wanted) => named_holds(*target, wanted, board, task),
            Filter::Link(term) => link_holds(term, board, task),
            Filter::Kind(kind) => task.kind == *kind,
            Filter::Absent(absent) => lacks(absent, board, task),
            Filter::Custom(term) => term.holds(board, task),
        };
        let mut alternatives: HashMap<Discriminant<Filter>, bool> = HashMap::new();
        for condition in &self.conditions {
            let kept = holds(&condition.filter);
            if condition.negated {
                if kept {
                    return false;
                }
            } else if condition.filter.is_conjunctive() {
                if !kept {
                    return false;
                }
            } else {
                *alternatives
                    .entry(discriminant(&condition.filter))
                    .or_insert(false) |= kept;
            }
        }
        alternatives.values().all(|&any| any)
    }

    /// Matches the text terms against the card's texts, or returns [`None`] when they fail.
    fn match_text(&self, task: &TaskRow, deadline: Instant) -> Result<Option<Found>, TimedOut> {
        if self.words.is_empty() {
            return Ok(Some(Found::none()));
        }
        let positives: Vec<&Word> = self.words.iter().filter(|word| !word.negated).collect();
        let segments = self.segments(task, deadline)?;
        for word in self.words.iter().filter(|word| word.negated) {
            if segments
                .iter()
                .any(|segment| locate(&word.needle, &segment.chars).is_some())
            {
                return Ok(None);
            }
        }
        if positives.is_empty() {
            return Ok(Some(Found::none()));
        }
        let mut by_id = false;
        let mut comment_hit = None;
        let mut bests = Vec::with_capacity(positives.len());
        for (position, word) in self
            .words
            .iter()
            .enumerate()
            .filter(|(_, word)| !word.negated)
        {
            if !self.narrowed && word.id_chars().is_some() {
                match self.claims.get(position).copied().unwrap_or(Claim::Card) {
                    Claim::Unclaimed => return Ok(None),
                    Claim::Comment => {
                        if let Some(index) = word.comment_position(task) {
                            comment_hit = Some(index);
                            continue;
                        }
                    }
                    Claim::Card => {}
                }
            }
            let best = segments
                .iter()
                .filter_map(|segment| {
                    locate(&word.needle, &segment.chars).map(|located| (segment, located))
                })
                .min_by_key(|(segment, located)| (segment.field, located.gaps, located.start));
            let id_match = !self.narrowed && word.matches_id(&task.id);
            by_id |= id_match;
            match best {
                Some(best) => bests.push(best),
                None if id_match => {}
                None => return Ok(None),
            }
        }
        if let Some(index) = comment_hit {
            return Ok(Some(Found {
                field: Field::Comments,
                index: Some(index),
                by_id: true,
                ..Found::none()
            }));
        }
        let Some((segment, _)) = bests
            .iter()
            .min_by_key(|(segment, located)| (segment.field, located.gaps, located.start))
        else {
            return Ok(Some(Found {
                by_id,
                ..Found::none()
            }));
        };
        let mut ranges = Vec::new();
        for word in &positives {
            if let Some(located) = locate(&word.needle, &segment.chars) {
                ranges.extend(located.ranges);
            }
        }
        Ok(Some(Found {
            field: segment.field,
            index: segment.index,
            ranges: merge_ranges(ranges),
            score: bests
                .iter()
                .map(|(_, located)| located.gaps + located.start)
                .sum(),
            by_id,
        }))
    }

    /// Returns the folded texts of the searched fields, or [`TimedOut`] past `deadline`.
    fn segments(&self, task: &TaskRow, deadline: Instant) -> Result<Vec<Segment>, TimedOut> {
        let mut segments = Vec::new();
        for &field in &Field::ALL {
            if !self.fields.contains(&field) {
                continue;
            }
            match field {
                Field::Title => segments.push(Segment::new(field, None, &task.name)),
                Field::Description => {
                    segments.push(Segment::new(field, None, &task.description));
                }
                Field::Subtasks => {
                    for (index, subtask) in task.subtasks.iter().enumerate() {
                        check(deadline)?;
                        segments.push(Segment::new(field, Some(index), &subtask.name));
                    }
                }
                Field::Comments => {
                    for (index, comment) in task.comments.iter().enumerate() {
                        check(deadline)?;
                        segments.push(Segment::new(field, Some(index), &comment.body));
                    }
                }
            }
        }
        Ok(segments)
    }
}

/// The time budget ran out before a card was read.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TimedOut;

/// Returns [`TimedOut`] once `deadline` has passed.
fn check(deadline: Instant) -> Result<(), TimedOut> {
    if Instant::now() >= deadline {
        return Err(TimedOut);
    }
    Ok(())
}

/// One searchable text of a card, folded.
struct Segment {
    /// The field the text belongs to.
    field: Field,
    /// The position of the subtask or comment in the task's list, or none.
    index: Option<usize>,
    /// The folded text.
    chars: Vec<char>,
}

impl Segment {
    /// Folds `text` into a segment of `field`.
    fn new(field: Field, index: Option<usize>, text: &str) -> Self {
        Self {
            field,
            index,
            chars: fold_chars(text),
        }
    }
}

/// What a card's text matched.
struct Found {
    /// The best field matched.
    field: Field,
    /// The position of the matched subtask or comment, or none.
    index: Option<usize>,
    /// The matched ranges in the matched text.
    ranges: Vec<Range>,
    /// The sum of the matches' gaps and starts, lower is better.
    score: usize,
    /// Whether a bare word matched the start of the task id.
    by_id: bool,
}

impl Found {
    /// Returns the result for a query with no text to match.
    fn none() -> Self {
        Self {
            field: Field::Title,
            index: None,
            ranges: Vec::new(),
            score: 0,
            by_id: false,
        }
    }
}

/// Where a needle sits in a text.
struct Located {
    /// Characters skipped between the first and last matched character.
    gaps: usize,
    /// Offset of the first matched character.
    start: usize,
    /// The matched runs, sorted.
    ranges: Vec<Range>,
}

/// Finds the best place of `needle` in the folded `text`.
fn locate(needle: &Needle, text: &[char]) -> Option<Located> {
    match needle {
        Needle::Phrase(phrase) => {
            let start = text
                .windows(phrase.len())
                .enumerate()
                .position(|(index, window)| {
                    let before = index.checked_sub(1).and_then(|prior| text.get(prior));
                    let after = text.get(index + phrase.len());
                    window == phrase.as_slice()
                        && !joins_word(before, phrase.first())
                        && !joins_word(after, phrase.last())
                })?;
            Some(Located {
                gaps: 0,
                start,
                ranges: vec![Range {
                    start,
                    end: start + phrase.len(),
                }],
            })
        }
        Needle::Fuzzy(word) => locate_fuzzy(word, text),
    }
}

/// Returns whether the characters `outside` and `inside` of a phrase edge are both word
/// characters, which makes the phrase part of a longer word.
#[must_use]
fn joins_word(outside: Option<&char>, inside: Option<&char>) -> bool {
    outside.is_some_and(|c| c.is_alphanumeric()) && inside.is_some_and(|c| c.is_alphanumeric())
}

/// Finds the match of `word` in `text` that skips the fewest characters, trying each word start
/// where the first character matches.
fn locate_fuzzy(word: &[char], text: &[char]) -> Option<Located> {
    let (&first, rest) = word.split_first()?;
    let mut best: Option<Located> = None;
    for start in 0..text.len() {
        let at_word_start = start == 0 || !text[start - 1].is_alphanumeric();
        if text[start] != first || !at_word_start {
            continue;
        }
        let mut positions = vec![start];
        let mut previous = start;
        for &wanted in rest {
            let Some(offset) = text[previous + 1..].iter().position(|&c| c == wanted) else {
                return best;
            };
            previous += 1 + offset;
            positions.push(previous);
        }
        let gaps = previous + 1 - start - word.len();
        if best.as_ref().is_none_or(|found| gaps < found.gaps) {
            best = Some(Located {
                gaps,
                start,
                ranges: runs(&positions),
            });
        }
        if gaps == 0 {
            break;
        }
    }
    best
}

/// Turns ascending matched offsets into the ranges of their consecutive runs.
fn runs(positions: &[usize]) -> Vec<Range> {
    let mut ranges: Vec<Range> = Vec::new();
    for &position in positions {
        match ranges.last_mut() {
            Some(last) if last.end == position => last.end += 1,
            _ => ranges.push(Range {
                start: position,
                end: position + 1,
            }),
        }
    }
    ranges
}

/// Sorts `ranges` and joins the ones that overlap or touch.
fn merge_ranges(mut ranges: Vec<Range>) -> Vec<Range> {
    ranges.sort_by_key(|range| (range.start, range.end));
    let mut merged: Vec<Range> = Vec::new();
    for range in ranges {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::FieldOwner;

    type LocatedTuple = (usize, usize, Vec<(usize, usize)>);

    fn located(word: &str, text: &str) -> Option<LocatedTuple> {
        locate(&Needle::Fuzzy(fold_chars(word)), &fold_chars(text)).map(|found| {
            (
                found.gaps,
                found.start,
                found.ranges.iter().map(|r| (r.start, r.end)).collect(),
            )
        })
    }

    fn error_of(text: &str) -> String {
        Query::parse(text).expect_err("a refused query")
    }

    #[test]
    fn fuzzy_should_match_the_first_letter_of_a_word() {
        assert!(located("dep", "Deploy to staging").is_some());
        assert!(located("dpl", "Deploy to staging").is_some());
        assert!(located("tst", "Run the tests").is_some());
    }

    #[test]
    fn fuzzy_should_refuse_a_match_that_starts_inside_a_word() {
        assert!(located("ploy", "Deploy to staging").is_none());
        assert!(located("zz", "Deploy").is_none());
    }

    #[test]
    fn fuzzy_should_match_a_later_word_start() {
        assert_eq!(
            located("st", "Deploy to staging"),
            Some((0, 10, vec![(10, 12)]))
        );
    }

    #[test]
    fn fuzzy_should_prefer_the_contiguous_match() {
        let (gaps, start, ranges) = located("ab", "a xb ab").expect("a match");
        assert_eq!((gaps, start), (0, 5));
        assert_eq!(ranges, vec![(5, 7)]);
    }

    #[test]
    fn fuzzy_should_report_runs_of_matched_characters() {
        let (gaps, _, ranges) = located("dpl", "deploy").expect("a match");
        assert_eq!(gaps, 1);
        assert_eq!(ranges, vec![(0, 1), (2, 4)]);
    }

    #[test]
    fn fuzzy_should_count_offsets_in_characters() {
        let (_, start, ranges) = located("b", "éé b").expect("a match");
        assert_eq!(start, 3);
        assert_eq!(ranges, vec![(3, 4)]);
    }

    #[test]
    fn parse_should_refuse_a_blank_query() {
        assert!(error_of("").contains("no terms"));
        assert!(error_of("   ").contains("no terms"));
    }

    #[test]
    fn parse_should_name_an_unknown_key() {
        assert!(error_of("foo-bar:baz").contains("foo-bar:baz"));
        assert!(error_of("-foo-bar:baz").contains("-foo-bar:baz"));
    }

    #[test]
    fn parse_should_name_a_bad_value() {
        assert!(error_of("is:foo").contains("is:foo"));
        assert!(error_of("in:foo").contains("in:foo"));
        assert!(error_of("label:").contains("label:"));
        assert!(error_of("-in:title").contains("-in:title"));
    }

    #[test]
    fn parse_should_refuse_broken_quotes() {
        assert!(error_of("\"open").contains("unclosed"));
        assert!(error_of("a\"b").contains("a\"b"));
        assert!(error_of("\"\"").contains("\"\""));
    }

    #[test]
    fn parse_should_take_a_quoted_value() {
        let query = Query::parse("board:\"My Board\" label:\"two words\"").expect("a query");
        assert_eq!(query.conditions.len(), 2);
    }

    #[test]
    fn parse_should_read_a_time_as_a_word() {
        let query = Query::parse("10:30").expect("a query");
        assert_eq!(query.words.len(), 1);
    }

    #[test]
    fn parse_should_cap_the_terms() {
        let many = "a ".repeat(MAX_TERMS + 1);
        assert!(error_of(&many).contains("terms"));
    }

    #[test]
    fn parse_should_search_every_field_unless_in_narrows_it() {
        assert_eq!(Query::parse("x").expect("a query").fields, Field::ALL);
        let query = Query::parse("x in:comments in:title in:title").expect("a query");
        assert_eq!(query.fields, vec![Field::Comments, Field::Title]);
    }

    #[test]
    fn merge_should_join_touching_ranges() {
        let ranges = merge_ranges(vec![
            Range { start: 4, end: 6 },
            Range { start: 0, end: 2 },
            Range { start: 2, end: 3 },
            Range { start: 5, end: 8 },
        ]);
        assert_eq!(
            ranges,
            vec![Range { start: 0, end: 3 }, Range { start: 4, end: 8 }]
        );
    }

    #[must_use]
    fn phrase_range(phrase: &str, text: &str) -> Option<Vec<Range>> {
        locate(&Needle::Phrase(fold_chars(phrase)), &fold_chars(text)).map(|found| found.ranges)
    }

    #[test]
    fn phrase_should_match_whole_words_ignoring_case() {
        assert_eq!(
            phrase_range("To Staging", "Deploy to staging now"),
            Some(vec![Range { start: 7, end: 17 }])
        );
        assert_eq!(
            phrase_range("deploy", "Deploy"),
            Some(vec![Range { start: 0, end: 6 }])
        );
    }

    #[test]
    fn phrase_should_miss_a_run_inside_a_longer_word() {
        assert_eq!(phrase_range("log", "login page"), None);
        assert_eq!(phrase_range("gin", "login page"), None);
        assert_eq!(phrase_range("ploy to", "Deploy to staging"), None);
    }

    #[test]
    fn phrase_should_find_a_later_whole_word_after_a_partial_one() {
        assert_eq!(
            phrase_range("log", "login and log"),
            Some(vec![Range { start: 10, end: 13 }])
        );
    }

    #[test]
    fn phrase_should_end_at_punctuation_and_inside_accented_words() {
        assert_eq!(
            phrase_range("c++", "a c++ tool"),
            Some(vec![Range { start: 2, end: 5 }])
        );
        assert_eq!(
            phrase_range("c", "c++ tool"),
            Some(vec![Range { start: 0, end: 1 }])
        );
        assert_eq!(phrase_range("caf", "un café noir"), None);
        assert_eq!(
            phrase_range("café", "un café noir"),
            Some(vec![Range { start: 3, end: 7 }])
        );
    }

    #[must_use]
    fn day(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").expect("a date")
    }

    #[must_use]
    fn parsed(text: &str) -> Query {
        Query::parse_on(text, day("2026-12-22")).expect("a query")
    }

    #[must_use]
    fn date_span(text: &str) -> Span<i64> {
        let query = parsed(text);
        match &query.conditions[0].filter {
            Filter::Date(_, span) => *span,
            other => panic!("not a date filter: {other:?}"),
        }
    }

    #[must_use]
    fn stamp(text: &str) -> i64 {
        day_bounds(day(text)).0
    }

    #[test]
    fn date_should_match_the_whole_of_a_bare_day() {
        let span = date_span("due:2026-12-22");
        assert!(span.holds(stamp("2026-12-22")));
        assert!(span.holds(stamp("2026-12-22") + DAY_SECONDS - 1));
        assert!(!span.holds(stamp("2026-12-23")));
        assert!(!span.holds(stamp("2026-12-21")));
    }

    #[test]
    fn date_should_read_keywords_and_offsets_from_today() {
        assert!(date_span("due:today").holds(stamp("2026-12-22")));
        assert!(date_span("due:yesterday").holds(stamp("2026-12-21")));
        assert!(date_span("due:tomorrow").holds(stamp("2026-12-23")));
        assert!(date_span("due:-7d").holds(stamp("2026-12-15")));
        assert!(date_span("due:+2w").holds(stamp("2027-01-05")));
        assert!(!date_span("due:+2w").holds(stamp("2027-01-04")));
    }

    #[test]
    fn date_should_take_comparisons_and_ranges() {
        let before = date_span("created:<2026-12-22");
        assert!(before.holds(stamp("2026-12-21")));
        assert!(!before.holds(stamp("2026-12-22")));
        let through = date_span("created:<=2026-12-22");
        assert!(through.holds(stamp("2026-12-22") + 5));
        assert!(!through.holds(stamp("2026-12-23")));
        let after = date_span("created:>2026-12-22");
        assert!(!after.holds(stamp("2026-12-22") + 5));
        assert!(after.holds(stamp("2026-12-23")));
        let from = date_span("created:>=2026-12-22");
        assert!(from.holds(stamp("2026-12-22")));
        let between = date_span("updated:2026-12-01..2026-12-05");
        assert!(between.holds(stamp("2026-12-05") + 5));
        assert!(!between.holds(stamp("2026-12-06")));
        let open = date_span("updated:2026-12-01..*");
        assert!(open.holds(stamp("2030-01-01")));
        assert!(!open.holds(stamp("2026-11-30")));
        let open_start = date_span("updated:*..2026-12-01");
        assert!(open_start.holds(stamp("2020-01-01")));
    }

    #[test]
    fn date_should_read_an_rfc3339_time_as_its_second() {
        let span = date_span("due:2026-12-22T10:00:00Z");
        let at = stamp("2026-12-22") + 10 * 3600;
        assert!(span.holds(at));
        assert!(!span.holds(at + 1));
    }

    #[test]
    fn number_should_take_comparisons_and_ranges() {
        let span = |text: &str| match &parsed(text).conditions[0].filter {
            Filter::Number(_, span) => *span,
            other => panic!("not a number filter: {other:?}"),
        };
        assert!(span("size:3").holds(3.0));
        assert!(!span("size:3").holds(4.0));
        assert!(span("size:>=3").holds(3.0));
        assert!(!span("size:>3").holds(3.0));
        assert!(span("size:<3").holds(2.0));
        assert!(span("estimate:<=2.5").holds(2.5));
        assert!(span("points:2..5").holds(5.0));
        assert!(!span("points:2..5").holds(5.5));
        assert!(span("size:2..*").holds(99.0));
        assert!(span("size:*..2").holds(-1.0));
    }

    #[test]
    fn parse_should_refuse_a_malformed_date_naming_the_forms() {
        let message = error_of("due:soon");
        assert!(message.contains("due:soon is not a date"));
        assert!(message.contains("YYYY-MM-DD"));
        assert!(message.contains("-7d"));
        assert!(message.contains("A..B"));
        assert!(error_of("due:2026-13-45").contains("is not a date"));
        assert!(error_of("created:<x").contains("is not a date"));
    }

    #[test]
    fn parse_should_refuse_a_malformed_number_naming_the_forms() {
        let message = error_of("size:big");
        assert!(message.contains("size:big is not a number"));
        assert!(message.contains("2..5"));
        assert!(error_of("size:1..x").contains("is not a number"));
        assert!(error_of("points:NaN").contains("is not a number"));
    }

    #[test]
    fn parse_should_refuse_a_range_that_ends_before_it_starts() {
        assert!(error_of("size:5..2").contains("size:5..2 ends before it starts"));
        assert!(error_of("due:2026-12-05..2026-12-01").contains("ends before it starts"));
    }

    #[test]
    fn parse_should_refuse_a_range_on_a_term_that_takes_none() {
        for term in [
            "title:<x",
            "assignee:>x",
            "author:<x",
            "attachment:>x",
            "link:<abcdef",
            "kind:>task",
            "number:<PS-1",
        ] {
            assert!(error_of(term).contains("does not take a range"), "{term}");
        }
        assert!(Query::parse("title:\"<x\"").is_ok());
    }

    #[test]
    fn parse_should_refuse_a_bad_kind_and_a_short_link() {
        assert!(error_of("kind:story").contains("use task or epic"));
        assert!(error_of("link:abc").contains("blocked_by"));
        assert!(Query::parse("link:blocked_by").is_ok());
        assert!(Query::parse("link:abcdef").is_ok());
    }

    #[test]
    fn parse_should_read_a_bare_key_and_a_prefixed_key_as_custom_fields() {
        for term in [
            "agentctl.turn:owner",
            "$agentctl.turn:owner",
            "-$agentctl.turn:owner",
        ] {
            let query = parsed(term);
            assert!(
                matches!(&query.conditions[0].filter, Filter::Custom(_)),
                "{term}"
            );
            assert!(query.names_fields());
        }
    }

    #[test]
    fn parse_should_give_a_bare_key_that_names_a_built_in_to_the_built_in() {
        assert!(matches!(
            parsed("size:3").conditions[0].filter,
            Filter::Number(..)
        ));
        assert!(matches!(
            parsed("$size:3").conditions[0].filter,
            Filter::Custom(_)
        ));
    }

    #[test]
    fn parse_should_refuse_a_prefix_with_no_key_or_a_bad_key() {
        assert!(error_of("$:x").contains("has no key"));
        assert!(error_of("$Bad-Key:x").contains("is not a custom field key"));
        assert!(error_of("no:$").contains("has no key"));
    }

    #[test]
    fn parse_should_read_no_for_a_built_in_and_a_custom_key() {
        for term in [
            "no:due",
            "no:assignee",
            "no:$env",
            "no:agentctl.kind",
            "-no:size",
        ] {
            assert!(matches!(
                parsed(term).conditions[0].filter,
                Filter::Absent(_)
            ));
        }
        assert_eq!(parsed("no:$env").conditions.len(), 1);
        assert!(parsed("-no:due").conditions[0].negated);
        assert!(error_of("no:Bad-Key").contains("names nothing"));
        assert!(error_of("no:").contains("no:"));
    }

    #[must_use]
    fn definition(key: &str, kind: FieldKind) -> FieldDefRow {
        FieldDefRow {
            id: format!("id-{key}"),
            board_id: "board".to_string(),
            key: key.to_string(),
            label: key.to_string(),
            kind,
            options: Vec::new(),
            columns: Vec::new(),
            default: None,
            required: false,
            owner: FieldOwner::User,
            position: 0,
            created_at: String::new(),
        }
    }

    #[test]
    fn check_fields_should_name_a_key_no_board_defines() {
        let defs = [definition("env", FieldKind::Text)];
        assert!(parsed("$env:prod").check_fields(&defs).is_ok());
        assert!(parsed("env:prod").check_fields(&defs).is_ok());
        assert!(parsed("no:$env").check_fields(&defs).is_ok());
        let prefixed = parsed("$stage:prod")
            .check_fields(&defs)
            .expect_err("refused");
        assert!(prefixed.contains("$stage:prod names no custom field on any board you can search"));
        let bare = parsed("stage:prod")
            .check_fields(&defs)
            .expect_err("refused");
        assert!(bare.contains("unknown term stage:prod"));
        assert!(bare.contains("title:"));
        assert!(parsed("no:$stage").check_fields(&defs).is_err());
    }

    #[test]
    fn check_fields_should_refuse_a_value_the_field_kind_cannot_take() {
        let defs = [
            definition("n", FieldKind::Number),
            definition("b", FieldKind::Bool),
            definition("t", FieldKind::Text),
        ];
        assert!(parsed("$n:2..5").check_fields(&defs).is_ok());
        assert!(
            parsed("$n:many")
                .check_fields(&defs)
                .expect_err("refused")
                .contains("is not a number")
        );
        assert!(parsed("$b:true").check_fields(&defs).is_ok());
        assert!(
            parsed("$b:maybe")
                .check_fields(&defs)
                .expect_err("refused")
                .contains("$b:maybe is not a bool: use true or false")
        );
        assert!(parsed("$t:many").check_fields(&defs).is_ok());
    }

    #[test]
    fn check_fields_should_accept_a_value_one_board_field_of_the_key_takes() {
        let defs = [
            definition("runs", FieldKind::Number),
            definition("runs", FieldKind::Text),
        ];
        assert!(parsed("$runs:many").check_fields(&defs).is_ok());
        assert!(parsed("$runs:4").check_fields(&defs).is_ok());
        let only_numbers = [definition("runs", FieldKind::Number)];
        assert!(parsed("$runs:many").check_fields(&only_numbers).is_err());
    }
}
