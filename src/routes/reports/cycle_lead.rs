use chrono::{DateTime, Datelike, Days, NaiveDate, Utc, Weekday};
use serde::Serialize;
use utoipa::ToSchema;

use super::column_history::Bands;
use super::monte_carlo::percentile;
use super::throughput::{Bucket, Window, bucket_starts};
use super::{
    Filter, LocalCalendar, QueryError, ReportParams, ReportRows, parse_ms, parse_zone, stamp,
};
use crate::models::{HistoryKind, TaskRow, WeekStart};

/// Days in a week.
const DAYS_PER_WEEK: u64 = 7;

/// The fewest days a trailing window may hold.
const MIN_TRAILING_DAYS: u64 = 7;

/// The most days a trailing window may hold.
const MAX_TRAILING_DAYS: u64 = 90;

/// The days of a trailing window when the request names none.
const DEFAULT_TRAILING_DAYS: u64 = 30;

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

/// What the lines of a cycle and lead time report summarize.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Lines {
    /// The percentiles of the spans that ended in the trailing window of each day.
    Moving,
    /// The percentiles of every span of the period, the same on each day.
    Static,
    /// The mean of the spans that ended in the trailing window of each day.
    Average,
}

impl Lines {
    /// Returns the lines the query value names, [`Lines::Moving`] for none.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError`] when the value names no lines.
    fn parse(name: Option<&str>) -> Result<Self, QueryError> {
        match name {
            None | Some("" | "moving") => Ok(Self::Moving),
            Some("static") => Ok(Self::Static),
            Some("average") => Ok(Self::Average),
            Some(_) => Err(QueryError(
                "lines must be moving, static or average".to_string(),
            )),
        }
    }
}

/// Returns the days of the trailing window the query value names, 30 for none.
///
/// # Errors
///
/// Returns [`QueryError`] when the value is not a number from 7 to 90.
fn parse_trailing(value: Option<&str>) -> Result<u64, QueryError> {
    match value {
        None | Some("") => Ok(DEFAULT_TRAILING_DAYS),
        Some(days) => days
            .parse::<u64>()
            .ok()
            .filter(|days| (MIN_TRAILING_DAYS..=MAX_TRAILING_DAYS).contains(days))
            .ok_or_else(|| {
                QueryError(format!(
                    "window must be a number of days from {MIN_TRAILING_DAYS} to {MAX_TRAILING_DAYS}"
                ))
            }),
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
    /// What the lines summarize.
    lines: Lines,
    /// The days a moving or average line looks back over, the day itself included.
    trailing: u64,
}

impl CycleQuery {
    /// Returns the query `params` names, as of `now`.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError`] when a name, day, lines value or window is not valid, or the period
    /// reaches back more than 3 years or starts after today.
    pub(crate) fn new(params: &ReportParams, now: DateTime<Utc>) -> Result<Self, QueryError> {
        let query = Self {
            calendar: LocalCalendar::new(parse_zone(params)?),
            now,
            from: SpanFrom::parse(params.span_from.as_deref()),
            to: SpanTo::parse(params.span_to.as_deref()),
            window: Window::parse(params)?,
            filter: Filter::for_flow(params)?,
            lines: Lines::parse(params.lines.as_deref())?,
            trailing: parse_trailing(params.window.as_deref())?,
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
    /// The tasks that reached the end of their span in the week.
    n: usize,
}

/// One day of the lines the chart draws. A field is null for a day with no span to summarize.
#[derive(Clone, Debug, Serialize, ToSchema)]
#[serde(untagged)]
pub(crate) enum CycleLine {
    /// A day of the `moving` or `static` lines, with the days at each percentile of the spans.
    Percentiles {
        /// The day as `YYYY-MM-DD`, in the zone of the request.
        day: String,
        /// The 50th percentile by the nearest-rank rule.
        p50: Option<f64>,
        /// The 85th percentile by the nearest-rank rule.
        p85: Option<f64>,
        /// The 95th percentile by the nearest-rank rule.
        p95: Option<f64>,
    },
    /// A day of the `average` line.
    Mean {
        /// The day as `YYYY-MM-DD`, in the zone of the request.
        day: String,
        /// The mean days of the spans in the trailing window.
        mean: Option<f64>,
    },
}

impl CycleLine {
    /// Returns the percentile line of `day` over `sorted`, which runs from the shortest span up.
    #[must_use]
    fn percentiles(day: NaiveDate, sorted: &[f64]) -> Self {
        Self::Percentiles {
            day: day.format("%Y-%m-%d").to_string(),
            p50: percentile(sorted, 50),
            p85: percentile(sorted, 85),
            p95: percentile(sorted, 95),
        }
    }

    /// Returns the mean line of `day` over `spans`.
    #[must_use]
    fn mean(day: NaiveDate, spans: &[f64]) -> Self {
        Self::Mean {
            day: day.format("%Y-%m-%d").to_string(),
            mean: (!spans.is_empty()).then(|| spans.iter().sum::<f64>() / spans.len() as f64),
        }
    }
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
    /// One point for each day of the period, oldest first, which draws the percentile or average
    /// lines the request chose with `lines` and `window`.
    lines: Vec<CycleLine>,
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
    let mut ended = Vec::new();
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
        ended.push((task.to, days));
        tasks.push(CycleTask {
            id: task.id.clone(),
            name: task.name.clone(),
            from_at: stamp(task.from),
            to_at: stamp(task.to),
            span: days,
        });
    }

    // Average each week
    let spans: Vec<f64> = sums
        .iter()
        .map(|(sum, n)| if *n == 0 { 0.0 } else { sum / *n as f64 })
        .collect();

    // Summarize the spans of each day of the period, as the chosen lines say. A moving window may
    // reach back before the period, so it sees every span that ended before the period's end.
    let mut reach: Vec<(i64, f64)> = measured
        .iter()
        .filter(|task| task.to < to)
        .map(|task| (task.to, task.days()))
        .collect();
    reach.sort_by_key(|(at, _)| *at);
    let points = LinePoints {
        days: range.first.iter_days().take_while(|day| *day <= last_day),
        today: range.last,
        period: ended.iter().map(|(_, span)| *span).collect(),
        reach,
    };
    Ok(CycleLead {
        weeks: starts
            .iter()
            .enumerate()
            .map(|(at, start)| CycleWeek {
                start: start.format("%Y-%m-%d").to_string(),
                span: spans[at],
                n: sums[at].1,
            })
            .collect(),
        tasks,
        lines: lines(points, query),
        completed: measured.len(),
    })
}

/// What the lines of a report are drawn from.
struct LinePoints<I> {
    /// The days to give a point to.
    days: I,
    /// The last day that is not after today, which is the last day a point holds a value on.
    today: NaiveDate,
    /// The spans that ended inside the period.
    period: Vec<f64>,
    /// The spans that ended before the period's end with the instant each one ended at, in order of
    /// that instant.
    reach: Vec<(i64, f64)>,
}

/// Returns the line point of each of the days of `points`, as `query` asks.
#[must_use]
fn lines(
    points: LinePoints<impl Iterator<Item = NaiveDate>>,
    query: &CycleQuery,
) -> Vec<CycleLine> {
    let LinePoints {
        days,
        today,
        mut period,
        reach: ended,
    } = points;
    period.sort_by(f64::total_cmp);
    let back = Days::new(query.trailing - 1);
    days.map(|day| {
        if day > today {
            return match query.lines {
                Lines::Average => CycleLine::mean(day, &[]),
                Lines::Moving | Lines::Static => CycleLine::percentiles(day, &[]),
            };
        }
        if query.lines == Lines::Static {
            return CycleLine::percentiles(day, &period);
        }

        // Take the spans that ended in the window that ends with the day
        let first = query
            .calendar
            .day_start(day.checked_sub_days(back).unwrap_or(day))
            .timestamp_millis();
        let last = query.calendar.day_end(day).timestamp_millis();
        let begin = ended.partition_point(|(at, _)| *at < first);
        let end = ended.partition_point(|(at, _)| *at < last);
        let mut inside: Vec<f64> = ended[begin..end].iter().map(|(_, span)| *span).collect();
        if query.lines == Lines::Average {
            return CycleLine::mean(day, &inside);
        }
        inside.sort_by(f64::total_cmp);
        CycleLine::percentiles(day, &inside)
    })
    .collect()
}
