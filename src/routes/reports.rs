/// The burndown report.
pub(crate) mod burndown;
mod column_history;
/// The cumulative flow report.
pub(crate) mod cumulative_flow;
/// The cycle and lead time report.
pub(crate) mod cycle_lead;
/// The due date report.
pub(crate) mod due_date;
/// The Monte Carlo forecast report.
pub(crate) mod monte_carlo;
/// The throughput report.
pub(crate) mod throughput;
/// The time in column report.
pub(crate) mod time_in_column;
/// The timeline report.
pub(crate) mod timeline;

use std::collections::HashMap;
use std::fmt;

use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use chrono::{
    DateTime, Datelike, Days, Duration, Months, NaiveDate, NaiveDateTime, NaiveTime, SecondsFormat,
    TimeZone, Utc,
};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use self::burndown::{Burndown, BurndownQuery};
use self::cumulative_flow::{CumulativeFlow, FlowQuery};
use self::cycle_lead::{CycleLead, CycleQuery};
use self::due_date::{DueDate, DueDateQuery};
use self::monte_carlo::{MonteCarlo, MonteCarloQuery};
use self::throughput::{Throughput, ThroughputQuery};
use self::time_in_column::{TaskTimeInColumn, TimeInColumn, TimeQuery};
use self::timeline::{Timeline, TimelineQuery};
use super::slot::Slot;
use super::{AppError, found};
use crate::AppState;
use crate::auth::AuthUser;
use crate::db::AccountDb;
use crate::models::{ColorRow, ColumnRow, Responsible, SwimlaneRow, TaskRow, UserRow, WeekStart};

/// Days a period for archived columns may reach back.
const MAX_PERIOD_DAYS: u64 = 36_500;

/// Days a flow report may span from its first day to its last.
const MAX_SPAN_DAYS: f64 = 1095.0;

/// Milliseconds in a day.
const MS_PER_DAY: f64 = 86_400_000.0;

/// The period a flow report gets when it names none, in days.
const DEFAULT_FLOW_DAYS: u64 = 30;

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
    /// One row for each swimlane.
    Swimlane,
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
            "swimlane" => Some(Self::Swimlane),
            _ => None,
        }
    }
}

/// What a flow report adds up for each task.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ValueType {
    /// One for each task.
    Count,
    /// The task's hours of estimate.
    Estimate,
    /// The task's points.
    Points,
}

impl ValueType {
    /// Returns the value type the query value names, [`ValueType::Count`] for none.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError`] when no value type has the name.
    fn parse(name: Option<&str>) -> Result<Self, QueryError> {
        match name {
            None | Some("" | "count") => Ok(Self::Count),
            Some("estimate") => Ok(Self::Estimate),
            Some("points") => Ok(Self::Points),
            Some(_) => Err(QueryError(
                "value_type must be count, estimate or points".to_string(),
            )),
        }
    }

    /// Returns what `task` adds.
    #[must_use]
    fn measure(self, task: &TaskRow) -> f64 {
        let positive = |amount: Option<f64>| {
            amount
                .filter(|amount| amount.is_finite() && *amount > 0.0)
                .unwrap_or(0.0)
        };
        match self {
            Self::Count => 1.0,
            Self::Estimate => positive(task.estimate_hours),
            Self::Points => positive(task.points),
        }
    }
}

/// The days a flow report covers, both ends included.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct DayRange {
    /// The first day.
    first: NaiveDate,
    /// The last day.
    last: NaiveDate,
}

/// Query of `GET /api/boards/{id}/reports/{report}`.
#[derive(Clone, Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct ReportParams {
    /// An IANA time zone such as `America/Chicago`, whose calendar days the period and the weeks
    /// of `cycle-lead` follow, and the days of a `timeline`. `UTC` when absent.
    tz: Option<String>,
    /// What each row stands for in `task-count` and `time-estimate`: `total` (the default),
    /// `color`, `label`, `responsible`, `user` or `swimlane`. For `throughput`, the days each value
    /// adds up: `day`, `week` (the default), `2w`, `3w`, `4w` or `month`. For `due-date`, the same
    /// sizes group the due dates.
    group: Option<String>,
    /// For `task-count` and `time-estimate`, the days of archived columns to keep: a number of
    /// days ending today (`7`, the default), `this-month`, `last-month` or `custom`. For
    /// `time-in-column`, the time to count: `all` (the default) or a number of days back from now.
    /// For `cumulative-flow`, a number of days ending today (`30`, the default), `this-month`,
    /// `last-month` or `custom`, which ends no later than today. For `throughput`, `due-date`
    /// and `cycle-lead`, `12w` (the default) or `24w` for that many weeks ending with this one,
    /// `this-year`, `last-year`, a number of days ending today, or `custom`, which ends no later
    /// than today. `due-date` is the exception, and keeps the tasks due in that period, which runs
    /// to the end of the current week or year, or that many days ahead for a number of days, and
    /// whose custom `to` may be in the future. `cycle-lead` keeps the tasks whose span ends in the
    /// period. No flow period spans more than 3 years. For `monte-carlo`, the days of arrivals to
    /// sample: `30` (the default) or another number of days up to 3660, `6m`, `12m` or `custom`.
    period: Option<String>,
    /// For `throughput`, `cumulative-flow` and `burndown`, what each task adds: `count` (the
    /// default), `estimate` for its hours of estimate or `points`.
    value_type: Option<String>,
    /// For `throughput`, `burndown` and `monte-carlo`, the id of the column whose arrivals are
    /// counted. The first done column when absent, or the last column when none is done. For
    /// `due-date`, the id of the column whose first arrival meets a due date, and any done column
    /// when absent.
    target: Option<String>,
    /// For `throughput`, keeps the tasks one holder owns: `u:USER_ID`, `a:AGENT_NAME`, or
    /// `unassigned` for the tasks nobody owns.
    owner: Option<String>,
    /// For `throughput`, `cumulative-flow`, `burndown`, `due-date` and `cycle-lead`, keeps the tasks
    /// that carry these labels, as a JSON array of label names such as `["bug","ui"]`.
    labels: Option<String>,
    /// How `labels` match, for the reports that read it: `and` (the default) keeps a task that
    /// carries every label and `or` keeps one that carries any.
    label_mode: Option<String>,
    /// For `time-in-column`, the ids of the columns to show, separated by commas. Every column of
    /// the board when absent. For `burndown`, the ids of the columns a task has to have sat in,
    /// separated by commas, every column when absent.
    columns: Option<String>,
    /// For `time-in-column`, the id of one task: the answer then lists the columns that task sat
    /// in, and the filters do not apply.
    task: Option<String>,
    /// The first day of a `custom` period, as `YYYY-MM-DD`.
    from: Option<String>,
    /// The last day of a `custom` period, as `YYYY-MM-DD`, never before `from`.
    to: Option<String>,
    /// Keeps the tasks of one member by user id, or the tasks with no member for `none`. The
    /// `due-date` and `cycle-lead` reports read it too.
    user: Option<String>,
    /// Keeps the tasks of one color by color id, or the tasks with no color for `none`. The
    /// `due-date` and `cycle-lead` reports read it too.
    color: Option<String>,
    /// Keeps the tasks with one label. The `due-date` and `cycle-lead` reports read it too.
    label: Option<String>,
    /// Keeps the tasks of one swimlane by id, where a task with no swimlane sits in the board's
    /// main swimlane. Every swimlane when absent or empty.
    swimlane: Option<String>,
    /// For `cycle-lead`, where a task's span starts: `created` (the default), `first-move` or the
    /// id of a column, for the task's first arrival there.
    span_from: Option<String>,
    /// For `cycle-lead`, where a task's span ends: `done` (the default) for its completion, or the
    /// id of a column, for its first arrival there at or after the start of the span.
    span_to: Option<String>,
    /// For `cycle-lead`, the lines the chart draws: `moving` (the default) for the 50th, 85th and
    /// 95th percentiles of the spans that ended in the trailing window of each day, `static` for
    /// the percentiles of the whole period on every day, or `average` for the mean of the trailing
    /// window.
    lines: Option<String>,
    /// For `cycle-lead`, the days the `moving` and `average` lines look back over, from 7 to 90.
    /// 30 by default.
    window: Option<String>,
    /// For `burndown`, the first day of the chart as `YYYY-MM-DD`, on or before today and within
    /// 3 years of it. For `monte-carlo`, the day the forecast starts, today when absent.
    start: Option<String>,
    /// For `burndown`, the days of completions the rate that draws the projection averages over:
    /// 30 by default.
    basis: Option<String>,
    /// For `monte-carlo`, how many tasks to forecast: a number from 1 to 10000, or `board` for the
    /// tasks the `count_*` filters pick. No forecast when absent.
    tasks: Option<String>,
    /// For `monte-carlo`, the id of the column the tasks to count sit in. The open tasks of any
    /// column when absent.
    count_column: Option<String>,
    /// For `monte-carlo`, keeps the counted tasks of one member by user id, or the tasks with no
    /// member for `none`.
    count_user: Option<String>,
    /// For `monte-carlo`, keeps the counted tasks of one color by color id, or the tasks with no
    /// color for `none`.
    count_color: Option<String>,
    /// For `monte-carlo`, keeps the counted tasks with one label.
    count_label: Option<String>,
    /// For `monte-carlo`, the seed of the simulation, a whole number. 0 by default, and the answer
    /// repeats it.
    seed: Option<String>,
    /// For `monte-carlo`, the number of simulations, from 1 to 10000, which is the default.
    runs: Option<String>,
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
    /// The swimlane a task sits in.
    swimlane: Option<String>,
    /// The labels a task carries, all of them or any one.
    labels: Vec<String>,
    /// How a task matches `labels`.
    mode: LabelMode,
}

/// How a task matches a list of labels.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum LabelMode {
    /// The task carries every label.
    All,
    /// The task carries at least one label.
    Any,
}

impl Filter {
    /// Returns the filter the query values name.
    #[must_use]
    fn new(
        user: Option<String>,
        color: Option<String>,
        label: Option<String>,
        swimlane: Option<String>,
    ) -> Self {
        Self {
            user: Pick::parse(user),
            color: Pick::parse(color),
            label: label.filter(|label| !label.is_empty()),
            swimlane: swimlane.filter(|lane| !lane.is_empty()),
            labels: Vec::new(),
            mode: LabelMode::All,
        }
    }

    /// Returns the filter the query values name, with the labels and mode of a flow report.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError`] when `labels` is not a JSON array of names or the mode is neither
    /// `and` nor `or`.
    fn for_flow(params: &ReportParams) -> Result<Self, QueryError> {
        // Read the labels
        let labels = match params.labels.as_deref() {
            None | Some("") => Vec::new(),
            Some(text) => serde_json::from_str::<Vec<String>>(text).map_err(|_| {
                QueryError("labels must be a JSON array of label names".to_string())
            })?,
        };

        // Read how the labels match
        let mode = match params.label_mode.as_deref() {
            None | Some("" | "and") => LabelMode::All,
            Some("or") => LabelMode::Any,
            Some(_) => return Err(QueryError("label_mode must be and or or".to_string())),
        };

        // Add them to the member and color filters
        Ok(Self {
            labels,
            mode,
            ..Self::new(
                params.user.clone(),
                params.color.clone(),
                params.label.clone(),
                params.swimlane.clone(),
            )
        })
    }

    /// Returns whether `task` passes the member, color, label and swimlane filters.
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
        let held = |label: &String| task.labels.contains(label);
        let labels = self.labels.is_empty()
            || match self.mode {
                LabelMode::All => self.labels.iter().all(held),
                LabelMode::Any => self.labels.iter().any(held),
            };
        let swimlane = self
            .swimlane
            .as_ref()
            .is_none_or(|lane| task.swimlane_id.as_ref() == Some(lane));
        user && color && label && labels && swimlane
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

    /// Returns the days from `first` to `last`.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError`] when the days last more than 3 years.
    fn range(self, first: NaiveDate, last: NaiveDate) -> Result<DayRange, QueryError> {
        let elapsed = (self.day_start(last) - self.day_start(first)).num_milliseconds();
        if elapsed as f64 / MS_PER_DAY > MAX_SPAN_DAYS {
            return Err(QueryError(
                "period must cover at most 3 years and start on or before today".to_string(),
            ));
        }
        Ok(DayRange { first, last })
    }
}

/// Returns the first day of the month of `day`.
#[must_use]
fn first_of_month(day: NaiveDate) -> NaiveDate {
    day.with_day(1).unwrap_or(day)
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
        let zone = parse_zone(&params)?;
        let group = match params.group.as_deref() {
            None | Some("") => Group::Total,
            Some(name) => Group::parse(name).ok_or_else(|| {
                QueryError(
                    "group must be total, color, label, responsible, user or swimlane".to_string(),
                )
            })?,
        };
        let period = parse_period(&params, DEFAULT_PERIOD_DAYS)?;

        // Gather the filters
        Ok(Self {
            calendar: LocalCalendar::new(zone),
            now,
            group,
            period,
            filter: Filter::new(params.user, params.color, params.label, params.swimlane),
        })
    }

    /// Returns the instants the period spans.
    #[must_use]
    fn span(&self) -> Span {
        let calendar = self.calendar;
        let today = calendar.day_of(self.now);
        let (first, last) = match self.period {
            Period::Days(days) => (
                today
                    .succ_opt()
                    .and_then(|tomorrow| tomorrow.checked_sub_days(Days::new(days)))
                    .unwrap_or(today),
                today,
            ),
            Period::ThisMonth => (first_of_month(today), month_end(today)),
            Period::LastMonth => {
                let last_month = first_of_month(today)
                    .checked_sub_months(Months::new(1))
                    .unwrap_or(today);
                (first_of_month(last_month), month_end(last_month))
            }
            Period::Custom(from, to) => (from, to),
        };
        Span {
            from: calendar.day_start(first),
            to: calendar.day_end(last),
        }
    }
}

/// Returns the time zone the parameters name, `UTC` for none.
fn parse_zone(params: &ReportParams) -> Result<Tz, QueryError> {
    match params.tz.as_deref() {
        None | Some("") => Ok(Tz::UTC),
        Some(name) => name
            .parse::<Tz>()
            .map_err(|_| QueryError(format!("tz must be an IANA time zone, not {name}"))),
    }
}

/// Returns the milliseconds since the epoch of the RFC3339 time `text`, or [`None`] when it is not
/// one.
#[must_use]
fn parse_ms(text: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|at| at.timestamp_millis())
}

/// Returns the RFC3339 time of `ms` milliseconds since the epoch, to the millisecond.
#[must_use]
fn stamp(ms: i64) -> String {
    DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Returns the last day of the month of `day`.
#[must_use]
fn month_end(day: NaiveDate) -> NaiveDate {
    day.with_day(1)
        .and_then(|first| first.checked_add_months(Months::new(1)))
        .and_then(|next| next.pred_opt())
        .unwrap_or(day)
}

/// Returns the day the parameter `name` holds as `YYYY-MM-DD`.
fn parse_day(name: &str, value: Option<&str>) -> Result<NaiveDate, QueryError> {
    value
        .filter(|value| value.len() == DAY_LEN)
        .and_then(|value| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
        .ok_or_else(|| QueryError(format!("{name} must be a day as YYYY-MM-DD")))
}

/// Returns the first and last day of the custom period the parameters name.
fn parse_custom(params: &ReportParams) -> Result<(NaiveDate, NaiveDate), QueryError> {
    let from = parse_day("from", params.from.as_deref())?;
    let to = parse_day("to", params.to.as_deref())?;
    if to < from {
        return Err(QueryError("from must be on or before to".to_string()));
    }
    Ok((from, to))
}

/// Returns the period the parameters name, `default_days` days for none.
fn parse_period(params: &ReportParams, default_days: u64) -> Result<Period, QueryError> {
    match params.period.as_deref() {
        None | Some("") => Ok(Period::Days(default_days)),
        Some("this-month") => Ok(Period::ThisMonth),
        Some("last-month") => Ok(Period::LastMonth),
        Some("custom") => parse_custom(params).map(|(from, to)| Period::Custom(from, to)),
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
    /// The swimlanes of the board, in board order.
    pub(crate) swimlanes: Vec<SwimlaneRow>,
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
        let swimlanes = account
            .list_swimlanes(board_id)
            .map_err(|e| e.to_string())?;
        let main = account
            .board(board_id)
            .map_err(|e| e.to_string())?
            .and_then(|board| board.row().main_swimlane(&swimlanes));
        for task in &mut tasks {
            if task.swimlane_id.is_none() {
                task.swimlane_id.clone_from(&main);
            }
        }
        Ok(Self {
            columns,
            colors,
            users,
            tasks,
            swimlanes,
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
    /// The swimlanes by id.
    swimlanes: HashMap<&'a str, &'a SwimlaneRow>,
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
            Group::Swimlane => vec![match task.swimlane_id.as_deref() {
                Some(id) => Cell::new(
                    id,
                    self.swimlanes
                        .get(id)
                        .map_or("Unknown swimlane", |lane| lane.name.as_str()),
                    None,
                ),
                None => Cell::new("", "No swimlane", None),
            }],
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
        swimlanes: rows.swimlanes.iter().map(|l| (l.id.as_str(), l)).collect(),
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
    if query.group == Group::Swimlane {
        for lane in rows.swimlanes.iter().filter(|lane| !lane.archived) {
            table.row_for(Cell::new(&lane.id, &lane.name, None));
        }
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

/// What a report answers with: the shape depends on the report.
#[derive(Clone, Debug, Serialize, ToSchema)]
#[serde(untagged)]
pub(crate) enum ReportBody {
    /// The `task-count` and `time-estimate` reports.
    Breakdown(Breakdown),
    /// The `cycle-lead` report.
    CycleLead(CycleLead),
    /// The `time-in-column` report of a board.
    TimeInColumn(TimeInColumn),
    /// The `time-in-column` report of one task, which `task` asks for.
    TaskTimeInColumn(TaskTimeInColumn),
    /// The `throughput` report.
    Throughput(Throughput),
    /// The `cumulative-flow` report.
    CumulativeFlow(CumulativeFlow),
    /// The `burndown` report.
    Burndown(Burndown),
    /// The `monte-carlo` report.
    MonteCarlo(MonteCarlo),
    /// The `due-date` report.
    DueDate(DueDate),
    /// The `timeline` report.
    Timeline(Timeline),
}

/// Returns the first day of the week the account's settings name.
fn week_start_of(account: &AccountDb) -> Result<WeekStart, String> {
    account
        .settings()
        .map(|settings| settings.week_start)
        .map_err(|error| error.to_string())
}

/// A request the handler has checked.
enum Plan {
    /// A `task-count` or `time-estimate` report.
    Breakdown(ReportName, ReportQuery),
    /// A `cycle-lead` report.
    CycleLead(CycleQuery),
    /// A `time-in-column` report.
    TimeInColumn(TimeQuery),
    /// A `throughput` report.
    Throughput(ThroughputQuery),
    /// A `cumulative-flow` report.
    CumulativeFlow(FlowQuery),
    /// A `burndown` report.
    Burndown(BurndownQuery),
    /// A `monte-carlo` report.
    MonteCarlo(MonteCarloQuery),
    /// A `due-date` report.
    DueDate(DueDateQuery),
    /// A `timeline` report.
    Timeline(TimelineQuery),
}

impl Plan {
    /// Returns the plan for report `report` and `params`, as of `now`.
    ///
    /// # Errors
    ///
    /// Returns a 400 [`AppError`] when no report has the name or the query is not valid.
    fn new(report: &str, params: ReportParams, now: DateTime<Utc>) -> Result<Self, AppError> {
        let refuse = |error: QueryError| AppError::bad_request(error.to_string());
        match report {
            "cycle-lead" => CycleQuery::new(&params, now)
                .map(Self::CycleLead)
                .map_err(refuse),
            "time-in-column" => TimeQuery::new(params, now)
                .map(Self::TimeInColumn)
                .map_err(refuse),
            "throughput" => ThroughputQuery::new(&params, now)
                .map(Self::Throughput)
                .map_err(refuse),
            "cumulative-flow" => FlowQuery::new(&params, now)
                .map(Self::CumulativeFlow)
                .map_err(refuse),
            "burndown" => BurndownQuery::new(&params, now)
                .map(Self::Burndown)
                .map_err(refuse),
            "monte-carlo" => MonteCarloQuery::new(&params, now)
                .map(Self::MonteCarlo)
                .map_err(refuse),
            "due-date" => DueDateQuery::new(&params, now)
                .map(Self::DueDate)
                .map_err(refuse),
            "timeline" => TimelineQuery::new(&params, now)
                .map(Self::Timeline)
                .map_err(refuse),
            other => {
                let name = ReportName::parse(other).ok_or_else(|| {
                    AppError::bad_request(
                        "report must be task-count, time-estimate, cycle-lead, time-in-column, \
                         throughput, cumulative-flow, burndown, monte-carlo, due-date or timeline",
                    )
                })?;
                ReportQuery::new(params, now)
                    .map(|query| Self::Breakdown(name, query))
                    .map_err(refuse)
            }
        }
    }

    /// Reads board `board_id` through `account` and adds up the report.
    fn run(self, account: &AccountDb, board_id: &str) -> Result<ReportBody, String> {
        let rows = ReportRows::load(account, board_id)?;
        Ok(match self {
            Self::Breakdown(name, query) => ReportBody::Breakdown(build(name, &rows, &query)),
            Self::CycleLead(query) => ReportBody::CycleLead(
                cycle_lead::build(&rows, &query, week_start_of(account)?)
                    .map_err(|error| error.to_string())?,
            ),
            Self::TimeInColumn(query) => {
                ReportBody::TimeInColumn(time_in_column::board_table(&rows, &query))
            }
            Self::Throughput(query) => ReportBody::Throughput(
                throughput::build(&rows, &query, week_start_of(account)?)
                    .map_err(|error| error.to_string())?,
            ),
            Self::CumulativeFlow(query) => ReportBody::CumulativeFlow(
                cumulative_flow::build(&rows, &query).map_err(|error| error.to_string())?,
            ),
            Self::Burndown(query) => ReportBody::Burndown(burndown::build(&rows, &query)),
            Self::MonteCarlo(query) => ReportBody::MonteCarlo(monte_carlo::build(&rows, &query)),
            Self::DueDate(query) => ReportBody::DueDate(
                due_date::build(&rows, &query, week_start_of(account)?)
                    .map_err(|error| error.to_string())?,
            ),
            Self::Timeline(query) => ReportBody::Timeline(timeline::build(&rows, &query)),
        })
    }
}

/// Returns a report of the board. `report` is `task-count`, `time-estimate`, `cycle-lead`,
/// `time-in-column`, `throughput`, `cumulative-flow`, `burndown`, `monte-carlo`, `due-date` or
/// `timeline`.
///
/// `task-count` and `time-estimate` give each row of the group the sum of the tasks or the hours of
/// estimate in each column. `tz` names the time zone whose calendar days `period`, `from` and `to`
/// follow, and the server reads the clock itself for today. A task in an archived column counts
/// only when it finished inside the period. `user`, `color`, `label` and `swimlane` narrow the
/// tasks.
///
/// `cycle-lead` gives the mean days from one point of a task to another in each week of `period`,
/// and the tasks behind them. `span_from` picks where the span starts (the task's creation, its
/// first move, or its first arrival in a column) and `span_to` where it ends (its completion, or
/// its first arrival in a column after the start). A task with no such point is skipped, and the
/// report keeps the tasks whose span ends in the period. `lines` and `window` add a point for each
/// day of the period up to today, with the percentiles or the mean of the spans that ended in the
/// trailing window of the day (a window may reach back before the period), or of the whole period
/// for static percentiles. `user`, `color`, `label`, `labels`,
/// `label_mode` and `swimlane` narrow the tasks, and the weeks run from the account's first day of
/// the week in the zone `tz` names.
///
/// `time-in-column` gives the milliseconds each task spent in each column and the stays behind
/// them. `period` counts the last days only, `columns` narrows the columns and `user`, `color` and
/// `label` narrow the tasks. With `task`, it lists the columns that one task sat in.
///
/// `throughput` adds up what arrives in the column `target` names, for each bucket of `group`
/// between the first and last day of `period`. A task arrives when its history first puts it in the
/// column, and again each time it comes back. `value_type` picks whether a task adds 1, its hours
/// of estimate or its points. `owner`, `color`, `labels` and `label_mode` narrow the tasks, and the
/// weeks run from the account's first day of the week in the zone `tz` names.
///
/// `cumulative-flow` gives, for each day of `period` in the zone `tz` names, what the tasks held in
/// each column at the end of that day, rebuilt from their history. A column follows its id through
/// a rename. A column deleted since keeps a band under its newest recorded name, and a band
/// appears only for a deleted column that held a task in the period. `value_type`, `user`,
/// `color`, `labels` and `label_mode` narrow and weigh the tasks.
///
/// `burndown` gives what was left at the end of each day from `start` to today in the zone `tz`
/// names. A task counts as burned down once it is done, or once its history first puts it in the
/// column `target` names when that column is not a done column, and `columns` keeps only the tasks
/// that sat in one of those columns. `projection` then runs the remainder out at the rate of the
/// last `basis` days, for at most 365 days past today. `value_type`, `user`, `color`, `labels` and
/// `label_mode` narrow and weigh the tasks.
///
/// `monte-carlo` counts the arrivals into the column `target` names on each day of `period`
/// (`30`, the default, or another number of days, `6m`, `12m` or `custom` with `from` and `to`),
/// after `user`, `color` and `label` narrow the tasks, and `board_count` counts the tasks the
/// `count_*` filters pick. With `tasks` and at least 5 arrivals, it simulates `runs` runs from
/// `start`, each drawing a day of the arrivals until the tasks are done, and answers the date for
/// 95, 85, 70 and 50 percent and how many runs ended on each day. The simulation is seeded, so
/// the same `seed` and parameters give the same answer, and a run that needs more than 1825 days
/// stops there.
///
/// `due-date` lists the tasks whose `due_at` reads as a time and falls in `period`, earliest due
/// date first, with its `due_at`, its `completed_at` (the time it met the due date, null when it
/// has not) and a `status`: `on_time` when it was met at or before the due date or the due date was
/// marked done, `late` when it was met after, `overdue` when the due date has passed and it is not
/// met, and `upcoming` otherwise. With no `target` a task is met when it completes. With a `target`
/// column it is met at its first arrival there. `groups` then gives, for each bucket of `group`
/// between the first and last day of `period`, the tasks due (`due`) and the percentage of them
/// that were on time (`on_time`) and late or overdue (`overdue`), null when none is due. `user`,
/// `color`, `label`, `labels`, `label_mode` and `swimlane` narrow the tasks, and the weeks run from
/// the account's first day of the week in the zone `tz` names.
///
/// `timeline` lists the bars of the tasks that are not epics and have a timeline, earliest start
/// first. Each bar names its column, its `start` and `end` days, the day it is due in the zone
/// `tz` names, and its `color_id`. `first` and `last` frame the chart: a week before the earliest
/// of today, a bar and a due date, and two weeks after the latest, at least 45 days wide.
///
/// The server builds 3 whole-board responses at once, 1 for each account, and one that waits more
/// than 10 seconds gets 503 `busy`. A `task` request reads one task and never waits.
#[utoipa::path(
    get,
    path = "/api/boards/{id}/reports/{report}",
    operation_id = "get_board_report",
    tag = "Boards",
    params(
        ("id" = String, Path, description = "Board id"),
        ("report" = String, Path, description = "`task-count`, `time-estimate`, `cycle-lead`, `time-in-column`, `throughput`, `cumulative-flow`, `burndown`, `monte-carlo`, `due-date` or `timeline`"),
        ReportParams,
    ),
    responses(
        (status = 200, description = "The report", body = ReportBody),
        (status = 400, description = "Invalid input: an unknown report, time zone, group, period, value type or label mode, labels that are not a JSON array, a day that is not YYYY-MM-DD, a custom period that ends before it starts, a flow period of more than 3 years, a burndown start after today or more than 3 years back, no burndown column, or a forecast count, seed or number of runs out of range"),
        (status = 401, description = "Missing or invalid credentials"),
        (status = 404, description = "Board or task not found"),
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
    let plan = Plan::new(&report, params, Utc::now())?;
    found(account.board(&id), "board not found")?;

    // Answer a request for one task without a whole-board slot
    if let Plan::TimeInColumn(query) = &plan
        && query.task().is_some()
    {
        let task = time_in_column::task_report(&account, &id, query)
            .map_err(AppError::internal)?
            .ok_or_else(|| AppError::not_found("task not found"))?;
        return Ok(Json(ReportBody::TaskTimeInColumn(task)).into_response());
    }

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
    let body = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        plan.run(&reader, &id)
    })
    .await
    .map_err(|error| AppError::internal(error.to_string()))?
    .map_err(AppError::internal)?;
    Ok(Json(body).into_response())
}
