use std::collections::HashMap;
use std::fmt;

use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use chrono::{
    DateTime, Datelike, Days, Duration, Months, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc,
};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::slot::Slot;
use super::{AppError, found};
use crate::AppState;
use crate::auth::AuthUser;
use crate::db::AccountDb;
use crate::models::{ColorRow, ColumnRow, Responsible, TaskRow, UserRow};

/// Days a period for archived columns may reach back.
const MAX_PERIOD_DAYS: u64 = 36_500;

/// The period a request gets when it names none, in days.
const DEFAULT_PERIOD_DAYS: u64 = 7;

/// Minutes between the local times a day start tries when midnight does not exist.
const GAP_STEP_MINUTES: i64 = 15;

/// Characters of a day written as `YYYY-MM-DD`.
const DAY_LEN: usize = 10;

/// The value of a filter that keeps the tasks with nothing set.
const NONE: &str = "none";

/// A request that names no report, zone, period or filter that exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QueryError(String);

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for QueryError {}

/// The reports the server computes.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReportName {
    /// The number of tasks in each column.
    TaskCount,
    /// The hours of estimated work in each column.
    TimeEstimate,
}

impl ReportName {
    /// Returns the report `name` names, or [`None`] when no report has that name.
    #[must_use]
    pub(crate) fn parse(name: &str) -> Option<Self> {
        match name {
            "task-count" => Some(Self::TaskCount),
            "time-estimate" => Some(Self::TimeEstimate),
            _ => None,
        }
    }

    /// Returns what `task` adds to its cell.
    #[must_use]
    fn measure(self, task: &TaskRow) -> f64 {
        match self {
            Self::TaskCount => 1.0,
            Self::TimeEstimate => task
                .estimate_hours
                .filter(|hours| hours.is_finite() && *hours > 0.0)
                .unwrap_or(0.0),
        }
    }
}

/// What a report breaks its columns into.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Group {
    /// One row for every task.
    Total,
    /// One row for each color.
    Color,
    /// One row for each label, with a task under each of its labels.
    Label,
    /// One row for each responsible member or session.
    Responsible,
    /// One row for each member, with a task under each of its members.
    User,
}

impl Group {
    /// Returns the group `name` names, or [`None`] when no group has that name.
    #[must_use]
    fn parse(name: &str) -> Option<Self> {
        match name {
            "total" => Some(Self::Total),
            "color" => Some(Self::Color),
            "label" => Some(Self::Label),
            "responsible" => Some(Self::Responsible),
            "user" => Some(Self::User),
            _ => None,
        }
    }
}

/// Query of `GET /api/boards/{id}/reports/{report}`.
#[derive(Clone, Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct ReportParams {
    /// An IANA time zone such as `America/Chicago`, whose calendar days the period follows. `UTC`
    /// when absent.
    tz: Option<String>,
    /// What each row stands for: `total` (the default), `color`, `label`, `responsible` or
    /// `user`.
    group: Option<String>,
    /// The days of archived columns to keep: a number of days ending today (`7`, the default),
    /// `this-month`, `last-month` or `custom`.
    period: Option<String>,
    /// The first day of a `custom` period, as `YYYY-MM-DD`.
    from: Option<String>,
    /// The last day of a `custom` period, as `YYYY-MM-DD`, never before `from`.
    to: Option<String>,
    /// Keeps the tasks of one member by user id, or the tasks with no member for `none`.
    user: Option<String>,
    /// Keeps the tasks of one color by color id, or the tasks with no color for `none`.
    color: Option<String>,
    /// Keeps the tasks with one label.
    label: Option<String>,
}

/// A filter value that keeps everything, the tasks with nothing set, or the tasks holding one id.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Pick {
    /// Keeps every task.
    Any,
    /// Keeps the tasks that have none.
    Unset,
    /// Keeps the tasks that hold this id.
    Is(String),
}

impl Pick {
    /// Returns the pick the query value `value` names.
    #[must_use]
    fn parse(value: Option<String>) -> Self {
        match value.as_deref() {
            None | Some("") => Self::Any,
            Some(NONE) => Self::Unset,
            Some(id) => Self::Is(id.to_owned()),
        }
    }
}

/// The tasks a report counts.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Filter {
    /// The member a task holds.
    user: Pick,
    /// The color a task has.
    color: Pick,
    /// The label a task carries.
    label: Option<String>,
}

impl Filter {
    /// Returns whether `task` passes the member, color and label filters.
    #[must_use]
    fn keeps(&self, task: &TaskRow) -> bool {
        let user = match &self.user {
            Pick::Any => true,
            Pick::Unset => task.member_ids.is_empty(),
            Pick::Is(id) => task.member_ids.contains(id),
        };
        let color = match &self.color {
            Pick::Any => true,
            Pick::Unset => task.color_id.as_deref().is_none_or(str::is_empty),
            Pick::Is(id) => task.color_id.as_ref() == Some(id),
        };
        let label = self
            .label
            .as_ref()
            .is_none_or(|label| task.labels.contains(label));
        user && color && label
    }
}

/// The days of archived columns a report keeps.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Period {
    /// This many days that end with today.
    Days(u64),
    /// From the first of this month to the first of the next.
    ThisMonth,
    /// From the first of last month to the first of this one.
    LastMonth,
    /// From the start of the first day to the end of the last.
    Custom(NaiveDate, NaiveDate),
}

/// The instants a period spans, its end left out.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct Span {
    /// The first instant kept.
    from: DateTime<Utc>,
    /// The first instant left out.
    to: DateTime<Utc>,
}

/// The days of one time zone, which have 23, 24 or 25 hours across a change of clocks.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct LocalCalendar {
    /// The zone whose midnights the days run between.
    zone: Tz,
}

impl LocalCalendar {
    /// Returns the calendar of `zone`.
    #[must_use]
    pub(crate) fn new(zone: Tz) -> Self {
        Self { zone }
    }

    /// Returns the day of `at` in the zone.
    #[must_use]
    pub(crate) fn day_of(self, at: DateTime<Utc>) -> NaiveDate {
        at.with_timezone(&self.zone).date_naive()
    }

    /// Returns the first instant of `day`: its midnight, or the first local time after it when a
    /// change of clocks skips midnight.
    #[must_use]
    pub(crate) fn day_start(self, day: NaiveDate) -> DateTime<Utc> {
        let midnight = day.and_time(NaiveTime::MIN);
        std::iter::successors(Some(midnight), |local: &NaiveDateTime| {
            local.checked_add_signed(Duration::minutes(GAP_STEP_MINUTES))
        })
        .find_map(|local| self.zone.from_local_datetime(&local).earliest())
        .map_or_else(|| midnight.and_utc(), |at| at.to_utc())
    }

    /// Returns the first instant after `day`, which is the start of the next day.
    #[must_use]
    pub(crate) fn day_end(self, day: NaiveDate) -> DateTime<Utc> {
        self.day_start(day.succ_opt().unwrap_or(day))
    }
}

/// What a request asks a report for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReportQuery {
    /// The zone the days of the period follow.
    calendar: LocalCalendar,
    /// The instant the handler read the clock.
    now: DateTime<Utc>,
    /// What each row stands for.
    group: Group,
    /// The days of archived columns to keep.
    period: Period,
    /// The tasks to count.
    filter: Filter,
}

impl ReportQuery {
    /// Returns the query `params` names, as of `now`.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError`] when the zone, group, period or a day names none that exists, or a
    /// custom period ends before it starts.
    pub(crate) fn new(params: ReportParams, now: DateTime<Utc>) -> Result<Self, QueryError> {
        // Resolve the zone, group and period the names stand for
        let zone = match params.tz.as_deref() {
            None | Some("") => Tz::UTC,
            Some(name) => name
                .parse::<Tz>()
                .map_err(|_| QueryError(format!("tz must be an IANA time zone, not {name}")))?,
        };
        let group = match params.group.as_deref() {
            None | Some("") => Group::Total,
            Some(name) => Group::parse(name).ok_or_else(|| {
                QueryError("group must be total, color, label, responsible or user".to_string())
            })?,
        };
        let period = parse_period(&params)?;

        // Gather the filters
        Ok(Self {
            calendar: LocalCalendar::new(zone),
            now,
            group,
            period,
            filter: Filter {
                user: Pick::parse(params.user),
                color: Pick::parse(params.color),
                label: params.label.filter(|label| !label.is_empty()),
            },
        })
    }

    /// Returns the instants the period spans.
    #[must_use]
    fn span(&self) -> Span {
        let calendar = self.calendar;
        let today = calendar.day_of(self.now);
        let first_of = |day: NaiveDate| day.with_day(1).unwrap_or(day);
        let (first, last) = match self.period {
            Period::Days(days) => (
                today
                    .succ_opt()
                    .and_then(|tomorrow| tomorrow.checked_sub_days(Days::new(days)))
                    .unwrap_or(today),
                today,
            ),
            Period::ThisMonth => (first_of(today), month_end(today)),
            Period::LastMonth => {
                let last_month = first_of(today)
                    .checked_sub_months(Months::new(1))
                    .unwrap_or(today);
                (first_of(last_month), month_end(last_month))
            }
            Period::Custom(from, to) => (from, to),
        };
        Span {
            from: calendar.day_start(first),
            to: calendar.day_end(last),
        }
    }
}

/// Returns the last day of the month of `day`.
#[must_use]
fn month_end(day: NaiveDate) -> NaiveDate {
    day.with_day(1)
        .and_then(|first| first.checked_add_months(Months::new(1)))
        .and_then(|next| next.pred_opt())
        .unwrap_or(day)
}

/// Returns the period the parameters name.
fn parse_period(params: &ReportParams) -> Result<Period, QueryError> {
    let day = |name: &str, value: Option<&str>| {
        value
            .filter(|value| value.len() == DAY_LEN)
            .and_then(|value| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
            .ok_or_else(|| QueryError(format!("{name} must be a day as YYYY-MM-DD")))
    };
    match params.period.as_deref() {
        None | Some("") => Ok(Period::Days(DEFAULT_PERIOD_DAYS)),
        Some("this-month") => Ok(Period::ThisMonth),
        Some("last-month") => Ok(Period::LastMonth),
        Some("custom") => {
            let from = day("from", params.from.as_deref())?;
            let to = day("to", params.to.as_deref())?;
            if to < from {
                return Err(QueryError("from must be on or before to".to_string()));
            }
            Ok(Period::Custom(from, to))
        }
        Some(days) => days
            .parse::<u64>()
            .ok()
            .filter(|days| (1..=MAX_PERIOD_DAYS).contains(days))
            .map(Period::Days)
            .ok_or_else(|| {
                QueryError(
                    "period must be a number of days, this-month, last-month or custom".to_string(),
                )
            }),
    }
}

/// The rows of a board a report reads.
#[derive(Clone, Debug)]
pub(crate) struct ReportRows {
    /// The columns of the board, in board order.
    pub(crate) columns: Vec<ColumnRow>,
    /// The colors of the board.
    pub(crate) colors: Vec<ColorRow>,
    /// The accounts a task can name.
    pub(crate) users: Vec<UserRow>,
    /// The tasks of the board, in board order.
    pub(crate) tasks: Vec<TaskRow>,
}

impl ReportRows {
    /// Reads the rows of board `board_id` through `account`, the tasks as the board export reads
    /// them.
    fn load(account: &AccountDb, board_id: &str) -> Result<Self, String> {
        let columns = account.list_columns(board_id).map_err(|e| e.to_string())?;
        let colors = account.list_colors(board_id).map_err(|e| e.to_string())?;
        let users = account.list_users().map_err(|e| e.to_string())?;
        let mut tasks = Vec::new();
        for id in account
            .board_task_ids(board_id)
            .map_err(|e| e.to_string())?
        {
            if let Some(task) = account.board_task(&id).map_err(|e| e.to_string())? {
                tasks.push(task);
            }
        }
        Ok(Self {
            columns,
            colors,
            users,
            tasks,
        })
    }
}

/// A column of a report.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct BreakdownColumn {
    /// The column's id.
    id: String,
    /// The column's name.
    name: String,
}

/// A row of a report, with one sum for each column.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct BreakdownRow {
    /// What the row stands for: a color, a label, a member, a session or `Total`.
    label: String,
    /// The color of the row's dot for the color group: a color name, or the hex of a custom color.
    /// Null for another group and for a task with no color.
    value: Option<String>,
    /// The sum of each column, in the order of `columns`: tasks for the task count and hours for
    /// the time estimate.
    sums: Vec<f64>,
}

/// A report: what each column adds up to for each row.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct Breakdown {
    /// The columns of the board, in board order.
    columns: Vec<BreakdownColumn>,
    /// The rows, in the order each first appears.
    rows: Vec<BreakdownRow>,
    /// The tasks that add more than nothing.
    matched: usize,
    /// The sum of every cell.
    total: f64,
    /// What each row stands for.
    group: Group,
}

/// Where a task falls in a [`Group`].
struct Cell {
    /// Tells the rows apart.
    key: String,
    /// The row's label.
    label: String,
    /// The row's dot.
    dot: Option<String>,
}

impl Cell {
    /// Returns the cell keyed `key` and labelled `label`.
    #[must_use]
    fn new(key: impl Into<String>, label: impl Into<String>, dot: Option<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            dot,
        }
    }
}

/// The names a report resolves ids by.
struct Lookup<'a> {
    /// The colors by id.
    colors: HashMap<&'a str, &'a ColorRow>,
    /// The handles by user id.
    users: HashMap<&'a str, &'a str>,
}

impl Lookup<'_> {
    /// Returns the handle of user `id`.
    #[must_use]
    fn user_name(&self, id: &str) -> String {
        self.users
            .get(id)
            .map_or_else(|| "Unknown user".to_string(), |name| (*name).to_string())
    }

    /// Returns the cells of `task` in `group`.
    #[must_use]
    fn cells(&self, task: &TaskRow, group: Group) -> Vec<Cell> {
        match group {
            Group::Total => vec![Cell::new("total", "Total", None)],
            Group::Color => {
                let id = task.color_id.clone().unwrap_or_default();
                let color = task
                    .color_id
                    .as_deref()
                    .and_then(|id| self.colors.get(id).copied());
                vec![match color {
                    Some(color) => Cell::new(
                        id,
                        if color.label.is_empty() {
                            &color.value
                        } else {
                            &color.label
                        },
                        Some(dot_of(color)),
                    ),
                    None => Cell::new(id, "No color", None),
                }]
            }
            Group::Label if task.labels.is_empty() => vec![Cell::new("", "No label", None)],
            Group::Label => task
                .labels
                .iter()
                .map(|label| Cell::new(label, label, None))
                .collect(),
            Group::Responsible => vec![match &task.responsible {
                Some(Responsible::Member { id }) => {
                    Cell::new(format!("u:{id}"), self.user_name(id), None)
                }
                Some(Responsible::Session { name }) => Cell::new(format!("s:{name}"), name, None),
                None => Cell::new("", "Unassigned", None),
            }],
            Group::User if task.member_ids.is_empty() => vec![Cell::new("", "Unassigned", None)],
            Group::User => task
                .member_ids
                .iter()
                .map(|id| Cell::new(id, self.user_name(id), None))
                .collect(),
        }
    }
}

/// Returns the dot of `color`: its hex when it is a custom color, its name otherwise.
#[must_use]
fn dot_of(color: &ColorRow) -> String {
    let custom = color
        .value
        .strip_prefix("custom")
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
    if custom {
        color.background_hex.clone()
    } else {
        color.value.clone()
    }
}

/// Collects the rows of a report in the order each first appears.
struct Table {
    /// The rows so far.
    rows: Vec<BreakdownRow>,
    /// The position of each row by key.
    index: HashMap<String, usize>,
    /// Sums in each row.
    width: usize,
}

impl Table {
    /// Returns an empty table of rows `width` sums wide.
    #[must_use]
    fn new(width: usize) -> Self {
        Self {
            rows: Vec::new(),
            index: HashMap::new(),
            width,
        }
    }

    /// Returns the row of `cell`, adding it when it is the first.
    fn row_for(&mut self, cell: Cell) -> &mut BreakdownRow {
        let position = *self.index.entry(cell.key).or_insert_with(|| {
            self.rows.push(BreakdownRow {
                label: cell.label,
                value: cell.dot,
                sums: vec![0.0; self.width],
            });
            self.rows.len() - 1
        });
        &mut self.rows[position]
    }
}

impl ReportQuery {
    /// Returns whether `task` belongs in the report: a task in an archived column has to have
    /// finished inside the period, and every task has to pass the filter.
    #[must_use]
    fn passes(&self, task: &TaskRow, span: Span) -> bool {
        let finished = task
            .completed_at
            .as_deref()
            .filter(|at| !at.is_empty())
            .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
            .map(|at| at.to_utc());
        if let Some(at) = finished
            && (at < span.from || at >= span.to)
        {
            return false;
        }
        self.filter.keeps(task)
    }
}

/// Adds up report `name` over `rows` as `query` asks.
#[must_use]
pub(crate) fn build(name: ReportName, rows: &ReportRows, query: &ReportQuery) -> Breakdown {
    // Index the colors, users and columns by id
    let span = query.span();
    let lookup = Lookup {
        colors: rows.colors.iter().map(|c| (c.id.as_str(), c)).collect(),
        users: rows
            .users
            .iter()
            .map(|u| (u.id.as_str(), u.username.as_str()))
            .collect(),
    };
    let position: HashMap<&str, usize> = rows
        .columns
        .iter()
        .enumerate()
        .map(|(at, column)| (column.id.as_str(), at))
        .collect();
    let mut table = Table::new(rows.columns.len());
    if query.group == Group::Total {
        table.row_for(Cell::new("total", "Total", None));
    }

    // Add each task that passes to the rows its group puts it in
    let mut matched = 0;
    let mut total = 0.0;
    for task in &rows.tasks {
        let Some(&at) = position.get(task.column_id.as_str()) else {
            continue;
        };
        if !query.passes(task, span) {
            continue;
        }
        let value = name.measure(task);
        if value > 0.0 {
            matched += 1;
        }
        total += value;
        for cell in lookup.cells(task, query.group) {
            table.row_for(cell).sums[at] += value;
        }
    }

    // Name the columns beside the sums
    Breakdown {
        columns: rows
            .columns
            .iter()
            .map(|c| BreakdownColumn {
                id: c.id.clone(),
                name: c.name.clone(),
            })
            .collect(),
        rows: table.rows,
        matched,
        total,
        group: query.group,
    }
}

/// Returns a report of the board: its columns, and for each row of the group the sum of the tasks
/// or the hours of estimate in each column. `report` is `task-count` or `time-estimate`. `tz`
/// names the time zone whose calendar days `period`, `from` and `to` follow, and the server reads
/// the clock itself for today. A task in an archived column counts only when it finished inside
/// the period. `user`, `color` and `label` narrow the tasks. The server builds 3 whole-board
/// responses at once, 1 for each account, and one that waits more than 10 seconds gets 503 `busy`.
#[utoipa::path(
    get,
    path = "/api/boards/{id}/reports/{report}",
    operation_id = "get_board_report",
    tag = "Boards",
    params(
        ("id" = String, Path, description = "Board id"),
        ("report" = String, Path, description = "`task-count` or `time-estimate`"),
        ReportParams,
    ),
    responses(
        (status = 200, description = "The report", body = Breakdown),
        (status = 400, description = "Invalid input: an unknown report, time zone, group or period, a day that is not YYYY-MM-DD, or a custom period that ends before it starts"),
        (status = 401, description = "Missing or invalid credentials"),
        (status = 404, description = "Board not found"),
        (status = 503, description = "`busy`: the server is sending its limit of whole-board reads, or this account is, and this one waited more than 10 seconds for its turn"),
    ),
)]
pub(crate) async fn board_report(
    State(state): State<AppState>,
    account: AccountDb,
    Extension(_user): Extension<AuthUser>,
    Path((id, report)): Path<(String, String)>,
    Query(params): Query<ReportParams>,
) -> Result<Response, AppError> {
    // Refuse a request that names no report or query before touching the board
    let name = ReportName::parse(&report)
        .ok_or_else(|| AppError::bad_request("report must be task-count or time-estimate"))?;
    let query = ReportQuery::new(params, Utc::now())
        .map_err(|error| AppError::bad_request(error.to_string()))?;
    found(account.board(&id), "board not found")?;

    // Hold a whole-board slot until the blocking read ends
    let slot = match Slot::Board(account.account_id().as_str())
        .acquire(&state)
        .await
    {
        Ok(slot) => slot,
        Err(busy) => return Ok(*busy),
    };

    // Read the board and add up the report off the async threads
    let reader = account.clone();
    let breakdown = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        ReportRows::load(&reader, &id).map(|rows| build(name, &rows, &query))
    })
    .await
    .map_err(|error| AppError::internal(error.to_string()))?
    .map_err(AppError::internal)?;
    Ok(Json(breakdown).into_response())
}
