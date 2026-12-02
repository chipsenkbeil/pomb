use chrono::{DateTime, Datelike, Days, Months, NaiveDate, Utc};
use serde::Serialize;
use utoipa::ToSchema;

use super::column_history::Bands;
use super::cycle_lead::week_of;
use super::{
    DayRange, Filter, LocalCalendar, MAX_PERIOD_DAYS, QueryError, ReportParams, ReportRows,
    ValueType, first_of_month, parse_custom, parse_zone,
};
use crate::models::{OwnerHolder, TaskRow, WeekStart};

/// Days in a week.
const DAYS_PER_WEEK: u64 = 7;

/// Weeks of the `12w` period.
const SHORT_WEEKS: u64 = 12;

/// Weeks of the `24w` period.
const LONG_WEEKS: u64 = 24;

/// The owner value that keeps the tasks nobody owns.
const UNASSIGNED: &str = "unassigned";

/// The days each value of a throughput report adds up: a day, 1 to 4 weeks or a calendar month.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Bucket {
    Day,
    Week,
    #[serde(rename = "2w")]
    TwoWeeks,
    #[serde(rename = "3w")]
    ThreeWeeks,
    #[serde(rename = "4w")]
    FourWeeks,
    Month,
}

impl Bucket {
    /// Returns the bucket the query value names, [`Bucket::Week`] for none.
    pub(crate) fn parse(name: Option<&str>) -> Result<Self, QueryError> {
        match name {
            None | Some("" | "week") => Ok(Self::Week),
            Some("day") => Ok(Self::Day),
            Some("2w") => Ok(Self::TwoWeeks),
            Some("3w") => Ok(Self::ThreeWeeks),
            Some("4w") => Ok(Self::FourWeeks),
            Some("month") => Ok(Self::Month),
            Some(_) => Err(QueryError(
                "group must be day, week, 2w, 3w, 4w or month".to_string(),
            )),
        }
    }

    /// Returns the weeks the bucket lasts, or [`None`] for a day and a month.
    #[must_use]
    fn weeks(self) -> Option<u64> {
        match self {
            Self::Week => Some(1),
            Self::TwoWeeks => Some(2),
            Self::ThreeWeeks => Some(3),
            Self::FourWeeks => Some(4),
            Self::Day | Self::Month => None,
        }
    }

    /// Returns the first day of the bucket that holds `day`, given the first day of a week.
    #[must_use]
    fn first_start(self, day: NaiveDate, week_start: WeekStart) -> NaiveDate {
        match self {
            Self::Month => first_of_month(day),
            Self::Day => day,
            _ => week_of(day, week_start),
        }
    }

    /// Returns the first day of the bucket after the one that starts on `start`.
    #[must_use]
    fn next_start(self, start: NaiveDate) -> Option<NaiveDate> {
        match (self, self.weeks()) {
            (Self::Month, _) => start.checked_add_months(Months::new(1)),
            (_, Some(weeks)) => start.checked_add_days(Days::new(DAYS_PER_WEEK * weeks)),
            (_, None) => start.checked_add_days(Days::new(1)),
        }
    }
}

/// Where the last day of a window falls.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum End {
    /// No later than today.
    Today,
    /// At the end of the current period, which may lie after today.
    Ahead,
}

/// The days a throughput report covers.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum Window {
    /// This many weeks that end with the current one.
    Weeks(u64),
    /// From the first of January to today.
    ThisYear,
    /// The whole of last year.
    LastYear,
    /// This many days that end with today.
    Days(u64),
    /// From the first day to the last, or to today when that comes first.
    Custom(NaiveDate, NaiveDate),
}

impl Window {
    /// Returns the window the `period`, `from` and `to` parameters name, the last 12 weeks for
    /// none.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError`] when the period or a day is not valid.
    pub(crate) fn parse(params: &ReportParams) -> Result<Self, QueryError> {
        match params.period.as_deref() {
            None | Some("" | "12w") => Ok(Self::Weeks(SHORT_WEEKS)),
            Some("24w") => Ok(Self::Weeks(LONG_WEEKS)),
            Some("this-year") => Ok(Self::ThisYear),
            Some("last-year") => Ok(Self::LastYear),
            Some("custom") => parse_custom(params).map(|(from, to)| Self::Custom(from, to)),
            Some(days) => days
                .parse::<u64>()
                .ok()
                .filter(|days| (1..=MAX_PERIOD_DAYS).contains(days))
                .map(Self::Days)
                .ok_or_else(|| {
                    QueryError(
                        "period must be 12w, 24w, this-year, last-year, a number of days or custom"
                            .to_string(),
                    )
                }),
        }
    }

    /// Returns the days the window covers as of `now`, with the weeks starting on `week_start`.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError`] when the period reaches back more than 3 years or starts after today.
    pub(crate) fn range(
        self,
        calendar: LocalCalendar,
        now: DateTime<Utc>,
        week_start: WeekStart,
    ) -> Result<DayRange, QueryError> {
        self.range_ending(calendar, now, week_start, End::Today)
    }

    /// Returns the days the window covers as of `now` for a report of what is due, which may reach
    /// past today: a weeks window ends with the current week, this year ends on 31 December, a
    /// number of days also reaches that many days ahead and a custom window keeps its last day.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError`] when the period lasts more than 3 years or starts after today.
    pub(crate) fn due_range(
        self,
        calendar: LocalCalendar,
        now: DateTime<Utc>,
        week_start: WeekStart,
    ) -> Result<DayRange, QueryError> {
        self.range_ending(calendar, now, week_start, End::Ahead)
    }

    /// Returns the days the window covers, ending as `end` says.
    fn range_ending(
        self,
        calendar: LocalCalendar,
        now: DateTime<Utc>,
        week_start: WeekStart,
        end: End,
    ) -> Result<DayRange, QueryError> {
        let today = calendar.day_of(now);
        let back = |day: NaiveDate, days: u64| day.checked_sub_days(Days::new(days)).unwrap_or(day);
        let forward =
            |day: NaiveDate, days: u64| day.checked_add_days(Days::new(days)).unwrap_or(day);
        let year_day = |year: i32, month: u32, day: u32| {
            NaiveDate::from_ymd_opt(year, month, day).unwrap_or(today)
        };
        let (first, last) = match (self, end) {
            (Self::Weeks(weeks), End::Today) => (
                back(week_of(today, week_start), DAYS_PER_WEEK * (weeks - 1)),
                today,
            ),
            (Self::Weeks(weeks), End::Ahead) => {
                let this_week = week_of(today, week_start);
                (
                    back(this_week, DAYS_PER_WEEK * (weeks - 1)),
                    forward(this_week, DAYS_PER_WEEK - 1),
                )
            }
            (Self::ThisYear, End::Today) => (year_day(today.year(), 1, 1), today),
            (Self::ThisYear, End::Ahead) => {
                (year_day(today.year(), 1, 1), year_day(today.year(), 12, 31))
            }
            (Self::LastYear, _) => (
                year_day(today.year() - 1, 1, 1),
                year_day(today.year() - 1, 12, 31),
            ),
            (Self::Days(days), End::Today) => (back(today, days - 1), today),
            (Self::Days(days), End::Ahead) => (back(today, days - 1), forward(today, days - 1)),
            (Self::Custom(from, to), _) => {
                let last = match end {
                    End::Today => to.min(today),
                    End::Ahead => to,
                };
                if last < from || from > today {
                    return Err(QueryError(
                        "period must cover at most 3 years and start on or before today"
                            .to_string(),
                    ));
                }
                (from, last)
            }
        };
        calendar.range(first, last)
    }
}

/// What a throughput request asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ThroughputQuery {
    /// The zone whose days the buckets run between.
    calendar: LocalCalendar,
    /// The instant the handler read the clock.
    now: DateTime<Utc>,
    /// What a task adds.
    value: ValueType,
    /// The id of the column whose arrivals count, or the board's done column for [`None`].
    target: Option<String>,
    /// The days the report covers.
    window: Window,
    /// The days each value adds up.
    bucket: Bucket,
    /// The member, color and label filters.
    filter: Filter,
    /// The holder the tasks must have: `u:ID`, `a:NAME` or `unassigned`.
    owner: Option<String>,
}

impl ThroughputQuery {
    /// Returns the query `params` names, as of `now`.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError`] when a name or day is not valid, or the period reaches back more
    /// than 3 years or starts after today.
    pub(crate) fn new(params: &ReportParams, now: DateTime<Utc>) -> Result<Self, QueryError> {
        // Read the period window
        let window = Window::parse(params)?;

        // Build the query from the rest of the parameters
        let query = Self {
            calendar: LocalCalendar::new(parse_zone(params)?),
            now,
            value: ValueType::parse(params.value_type.as_deref())?,
            target: params.target.clone(),
            window,
            bucket: Bucket::parse(params.group.as_deref())?,
            filter: Filter::for_flow(params)?,
            owner: params.owner.clone().filter(|owner| !owner.is_empty()),
        };

        // Refuse a period no first day of the week can make valid
        query.range(WeekStart::default())?;
        Ok(query)
    }

    /// Returns the days the report covers.
    fn range(&self, week_start: WeekStart) -> Result<DayRange, QueryError> {
        self.window.range(self.calendar, self.now, week_start)
    }

    /// Returns whether `task` passes the filters and belongs to the owner the query names.
    #[must_use]
    fn keeps(&self, task: &TaskRow) -> bool {
        if !self.filter.keeps(task) {
            return false;
        }
        let holder = task.owner.as_ref().map(|owner| match &owner.holder {
            OwnerHolder::Human { id } => format!("u:{id}"),
            OwnerHolder::Agent { name, .. } => format!("a:{name}"),
        });
        match self.owner.as_deref() {
            None => true,
            Some(UNASSIGNED) => holder.is_none(),
            Some(chosen) => holder.as_deref() == Some(chosen),
        }
    }
}

/// The throughput report: what arrived in a column in each bucket of days.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct Throughput {
    /// What each task adds to its bucket.
    value_type: ValueType,
    /// The size of each bucket.
    group: Bucket,
    /// The id of the column whose arrivals are counted.
    target: String,
    /// The tasks on the board.
    board_tasks: usize,
    /// The tasks that pass the filters.
    matched: usize,
    /// The first day of each bucket as `YYYY-MM-DD`, oldest first. The first bucket may start
    /// before the period, at the start of its week or month.
    starts: Vec<String>,
    /// What arrived in each bucket, in the order of `starts`.
    values: Vec<f64>,
}

/// Returns the first day of each bucket that overlaps `range`, oldest first.
pub(crate) fn bucket_starts(
    bucket: Bucket,
    range: DayRange,
    week_start: WeekStart,
) -> Vec<NaiveDate> {
    std::iter::successors(Some(bucket.first_start(range.first, week_start)), |start| {
        bucket.next_start(*start)
    })
    .take_while(|start| *start <= range.last)
    .collect()
}

/// Returns the id of the board's first done column, or of its last column when none is done.
pub(crate) fn default_target(rows: &ReportRows) -> String {
    rows.columns
        .iter()
        .find(|column| column.is_done)
        .or_else(|| rows.columns.last())
        .map(|column| column.id.clone())
        .unwrap_or_default()
}

/// Adds up the arrivals into the target column of the tasks `rows` hold, as `query` asks, with the
/// weeks starting on `week_start`.
///
/// # Errors
///
/// Returns [`QueryError`] when the period reaches back more than 3 years or starts after today.
pub(crate) fn build(
    rows: &ReportRows,
    query: &ThroughputQuery,
    week_start: WeekStart,
) -> Result<Throughput, QueryError> {
    // Work out the days covered and the bucket each one falls in
    let range = query.range(week_start)?;
    let calendar = query.calendar;
    let starts = bucket_starts(query.bucket, range, week_start);
    let start_at: Vec<i64> = starts
        .iter()
        .map(|start| calendar.day_start(*start).timestamp_millis())
        .collect();
    let from = calendar.day_start(range.first).timestamp_millis();
    let to = calendar.day_end(range.last).timestamp_millis();

    // Count each arrival into the target in the bucket it falls in
    let target = query.target.clone().unwrap_or_else(|| default_target(rows));
    let kept: Vec<&TaskRow> = rows.tasks.iter().filter(|task| query.keeps(task)).collect();
    let mut bands = Bands::lookup(rows);
    let mut values = vec![0.0; starts.len()];
    for task in &kept {
        let value = query.value.measure(task);
        let steps = bands.timeline(task);
        for (at, step) in steps.iter().enumerate() {
            let arrived = step.col == target && (at == 0 || steps[at - 1].col != target);
            if arrived && (from..to).contains(&step.at) {
                let slot = start_at.partition_point(|start| *start <= step.at);
                values[slot.saturating_sub(1)] += value;
            }
        }
    }
    Ok(Throughput {
        value_type: query.value,
        group: query.bucket,
        target,
        board_tasks: rows.tasks.len(),
        matched: kept.len(),
        starts: starts
            .iter()
            .map(|start| start.format("%Y-%m-%d").to_string())
            .collect(),
        values,
    })
}
