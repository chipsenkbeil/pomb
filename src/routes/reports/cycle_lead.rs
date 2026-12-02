use chrono::{DateTime, Datelike, Days, NaiveDate, Utc, Weekday};
use serde::Serialize;
use utoipa::ToSchema;

use super::column_history::Bands;
use super::throughput::{Bucket, Window, bucket_starts};
use super::{
    Filter, LocalCalendar, QueryError, ReportParams, ReportRows, parse_ms, parse_zone, stamp,
};
use crate::models::{HistoryKind, TaskRow, WeekStart};

/// Days in a week.
const DAYS_PER_WEEK: u64 = 7;

/// Milliseconds in a day.
const MS_PER_DAY: f64 = 86_400_000.0;

/// The point a task's span starts at.
#[derive(Clone, Debug, PartialEq, Eq)]
enum SpanFrom {
    /// The task's creation.
    Created,
    /// The task's first move, or its creation when it never moved or moved before it.
    FirstMove,
    /// The task's first arrival in the column with this id.
    Column(String),
}

impl SpanFrom {
    /// Returns the point the query value names, [`SpanFrom::Created`] for none.
    #[must_use]
    fn parse(name: Option<&str>) -> Self {
        match name {
            None | Some("" | "created") => Self::Created,
            Some("first-move") => Self::FirstMove,
            Some(id) => Self::Column(id.to_owned()),
        }
    }
}

/// The point a task's span ends at.
#[derive(Clone, Debug, PartialEq, Eq)]
enum SpanTo {
    /// The task's completion.
    Done,
    /// The task's first arrival in the column with this id at or after the start of the span.
    Column(String),
}

impl SpanTo {
    /// Returns the point the query value names, [`SpanTo::Done`] for none.
    #[must_use]
    fn parse(name: Option<&str>) -> Self {
        match name {
            None | Some("" | "done") => Self::Done,
            Some(id) => Self::Column(id.to_owned()),
        }
    }
}

/// What a cycle and lead time request asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CycleQuery {
    /// The zone whose days the weeks run between.
    calendar: LocalCalendar,
    /// The instant the handler read the clock.
    now: DateTime<Utc>,
    /// Where a task's span starts.
    from: SpanFrom,
    /// Where a task's span ends.
    to: SpanTo,
    /// The days the tasks must reach the end of their span in. A period of weeks runs to the last
    /// day of the current week.
    window: Window,
    /// The member, color, label and swimlane filters.
    filter: Filter,
}

impl CycleQuery {
    /// Returns the query `params` names, as of `now`.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError`] when a name or day is not valid, or the period reaches back more
    /// than 3 years or starts after today.
    pub(crate) fn new(params: &ReportParams, now: DateTime<Utc>) -> Result<Self, QueryError> {
        let query = Self {
            calendar: LocalCalendar::new(parse_zone(params)?),
            now,
            from: SpanFrom::parse(params.span_from.as_deref()),
            to: SpanTo::parse(params.span_to.as_deref()),
            window: Window::parse(params)?,
            filter: Filter::for_flow(params)?,
        };

        // Refuse a period no first day of the week can make valid
        query
            .window
            .range(query.calendar, now, WeekStart::default())?;
        Ok(query)
    }
}

/// One week of the period, with the mean days its tasks took.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct CycleWeek {
    /// The first day of the week as `YYYY-MM-DD`, in the zone of the request. The first week may
    /// start before the period.
    start: String,
    /// The mean days from the start of a task's span to its end, for the tasks that reached the end
    /// in the week. Zero for a week with none.
    span: f64,
    /// The `span` of the week averaged with the weeks beside it, which draws the trend line.
    trend: f64,
    /// The tasks that reached the end of their span in the week.
    n: usize,
}

/// A task that reached the end of its span inside the period.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct CycleTask {
    /// The task's id.
    id: String,
    /// The task's name.
    name: String,
    /// When the span began, as RFC3339.
    from_at: String,
    /// When the span ended, as RFC3339.
    to_at: String,
    /// The days from `from_at` to `to_at`, never below zero.
    span: f64,
}

/// The cycle and lead time report: a mean for each week of the period and the tasks behind them.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct CycleLead {
    /// The weeks of the period, oldest first.
    weeks: Vec<CycleWeek>,
    /// The tasks that reached the end of their span inside the period, in board order.
    tasks: Vec<CycleTask>,
    /// The tasks that reached the end of their span at any time, the ones outside the period
    /// included.
    completed: usize,
}

/// A task measured between the two points.
struct Measured {
    /// The task's id.
    id: String,
    /// The task's name.
    name: String,
    /// When the span began, in milliseconds since the epoch.
    from: i64,
    /// When the span ended, in milliseconds since the epoch.
    to: i64,
}

impl Measured {
    /// Returns `task` measured between `from` and `to`, or [`None`] when a point is missing or does
    /// not parse.
    #[must_use]
    fn of(task: &TaskRow, from: &SpanFrom, to: &SpanTo, bands: &mut Bands) -> Option<Self> {
        let started = match from {
            SpanFrom::Created => parse_ms(&task.created_at)?,
            SpanFrom::FirstMove => {
                let created = parse_ms(&task.created_at)?;
                let first_move = task
                    .history
                    .iter()
                    .filter(|event| event.kind == HistoryKind::Moved)
                    .filter_map(|event| parse_ms(&event.created_at))
                    .min();
                first_move.map_or(created, |at| at.max(created))
            }
            SpanFrom::Column(id) => bands.timeline(task).iter().find(|step| step.col == *id)?.at,
        };
        let ended = match to {
            SpanTo::Done => parse_ms(task.completed_at.as_deref().filter(|at| !at.is_empty())?)?,
            SpanTo::Column(id) => {
                bands
                    .timeline(task)
                    .iter()
                    .find(|step| step.col == *id && step.at >= started)?
                    .at
            }
        };
        Some(Self {
            id: task.id.clone(),
            name: task.name.clone(),
            from: started,
            to: ended,
        })
    }

    /// Returns the days the span lasted, never below zero.
    #[must_use]
    fn days(&self) -> f64 {
        ((self.to - self.from) as f64 / MS_PER_DAY).max(0.0)
    }
}

/// Returns the first day of the week that holds `day`.
#[must_use]
pub(crate) fn week_of(day: NaiveDate, week_start: WeekStart) -> NaiveDate {
    let first = match week_start {
        WeekStart::Monday => Weekday::Mon,
        WeekStart::Sunday => Weekday::Sun,
    };
    let behind = (day.weekday().num_days_from_sunday() + 7 - first.num_days_from_sunday()) % 7;
    day.checked_sub_days(Days::new(u64::from(behind)))
        .unwrap_or(day)
}

/// Adds up the spans of the tasks `rows` hold, as `query` asks, over the weeks that overlap its
/// period.
///
/// # Errors
///
/// Returns [`QueryError`] when the period reaches back more than 3 years or starts after today.
pub(crate) fn build(
    rows: &ReportRows,
    query: &CycleQuery,
    week_start: WeekStart,
) -> Result<CycleLead, QueryError> {
    // Work out the days covered and the week each one falls in
    let range = query.window.range(query.calendar, query.now, week_start)?;
    let calendar = query.calendar;
    let starts = bucket_starts(Bucket::Week, range, week_start);
    let start_at: Vec<i64> = starts
        .iter()
        .map(|start| calendar.day_start(*start).timestamp_millis())
        .collect();
    let from = calendar.day_start(range.first).timestamp_millis();
    let last_day = match (query.window, starts.last()) {
        (Window::Weeks(_), Some(start)) => start
            .checked_add_days(Days::new(DAYS_PER_WEEK - 1))
            .unwrap_or(range.last),
        _ => range.last,
    };
    let to = calendar.day_end(last_day).timestamp_millis();

    // Measure each kept task between the two points
    let mut bands = Bands::lookup(rows);
    let measured: Vec<Measured> = rows
        .tasks
        .iter()
        .filter(|task| query.filter.keeps(task))
        .filter_map(|task| Measured::of(task, &query.from, &query.to, &mut bands))
        .collect();

    // Put each task in the week its span ended in, and drop the ones outside the period
    let mut sums = vec![(0.0, 0_usize); starts.len()];
    let mut tasks = Vec::new();
    for task in &measured {
        if !(from..to).contains(&task.to) {
            continue;
        }
        let slot = start_at
            .partition_point(|start| *start <= task.to)
            .saturating_sub(1);
        let days = task.days();
        if let Some(sum) = sums.get_mut(slot) {
            sum.0 += days;
            sum.1 += 1;
        }
        tasks.push(CycleTask {
            id: task.id.clone(),
            name: task.name.clone(),
            from_at: stamp(task.from),
            to_at: stamp(task.to),
            span: days,
        });
    }

    // Average each week, and smooth the averages into the trend
    let spans: Vec<f64> = sums
        .iter()
        .map(|(sum, n)| if *n == 0 { 0.0 } else { sum / *n as f64 })
        .collect();
    let trend = moving_average(&spans);
    Ok(CycleLead {
        weeks: starts
            .iter()
            .enumerate()
            .map(|(at, start)| CycleWeek {
                start: start.format("%Y-%m-%d").to_string(),
                span: spans[at],
                trend: trend[at],
                n: sums[at].1,
            })
            .collect(),
        tasks,
        completed: measured.len(),
    })
}

/// Returns each value averaged with its neighbours on both sides. A value at an edge averages the
/// ones it has.
#[must_use]
pub(crate) fn moving_average(values: &[f64]) -> Vec<f64> {
    (0..values.len())
        .map(|at| {
            let window = &values[at.saturating_sub(1)..(at + 2).min(values.len())];
            window.iter().sum::<f64>() / window.len() as f64
        })
        .collect()
}
