use chrono::{DateTime, Datelike, Days, NaiveDate, Utc, Weekday};
use serde::Serialize;
use utoipa::ToSchema;

use super::{LocalCalendar, QueryError, ReportParams, ReportRows, parse_ms, parse_zone, stamp};
use crate::models::{HistoryKind, TaskRow, WeekStart};

/// Weeks in the window of the report, the current one included.
const WEEKS: usize = 12;

/// Days in a week.
const DAYS_PER_WEEK: u64 = 7;

/// Milliseconds in a day.
const MS_PER_DAY: f64 = 86_400_000.0;

/// What a cycle and lead time request asks for.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct CycleQuery {
    /// The zone whose days the weeks run between.
    calendar: LocalCalendar,
    /// The instant the handler read the clock.
    now: DateTime<Utc>,
}

impl CycleQuery {
    /// Returns the query `params` names, as of `now`.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError`] when the zone names none that exists.
    pub(crate) fn new(params: &ReportParams, now: DateTime<Utc>) -> Result<Self, QueryError> {
        Ok(Self {
            calendar: LocalCalendar::new(parse_zone(params)?),
            now,
        })
    }
}

/// One week of the window, with the mean days its completed tasks took.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct CycleWeek {
    /// The first day of the week as `YYYY-MM-DD`, in the zone of the request.
    start: String,
    /// The mean days from a task's first move to its completion. Zero for a week with none.
    cycle: f64,
    /// The mean days from a task's creation to its completion. Zero for a week with none.
    lead: f64,
    /// The `cycle` of the week averaged with the weeks beside it, which draws the trend line.
    cycle_trend: f64,
    /// The `lead` of the week averaged with the weeks beside it, which draws the trend line.
    lead_trend: f64,
    /// The tasks that completed in the week.
    n: usize,
}

/// A task that completed inside the window.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct CycleTask {
    /// The task's id.
    id: String,
    /// The task's name.
    name: String,
    /// When the task completed, as RFC3339.
    done_at: String,
    /// When the task's cycle began, as RFC3339: its first move, or its creation when it never
    /// moved.
    cycle_from: String,
    /// When the task's lead time began, as RFC3339: its creation.
    lead_from: String,
    /// The days from `cycle_from` to `done_at`.
    cycle: f64,
    /// The days from `lead_from` to `done_at`.
    lead: f64,
}

/// The cycle and lead time report: a mean for each of the last weeks and the tasks behind them.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct CycleLead {
    /// The weeks of the window, oldest first.
    weeks: Vec<CycleWeek>,
    /// The tasks that completed inside the window, in board order.
    tasks: Vec<CycleTask>,
    /// The tasks that completed at any time, the ones outside the window included.
    completed: usize,
}

/// A completed task with the days it took.
struct Finished {
    /// The task's id.
    id: String,
    /// The task's name.
    name: String,
    /// When the task completed, in milliseconds since the epoch.
    done: i64,
    /// When the cycle began, in milliseconds since the epoch.
    cycle_from: i64,
    /// When the lead time began, in milliseconds since the epoch.
    lead_from: i64,
}

impl Finished {
    /// Returns what `task` took, or [`None`] when it has not completed or a date does not parse.
    #[must_use]
    fn of(task: &TaskRow) -> Option<Self> {
        let done = parse_ms(task.completed_at.as_deref().filter(|at| !at.is_empty())?)?;
        let created = parse_ms(&task.created_at)?;
        let first_move = task
            .history
            .iter()
            .filter(|event| event.kind == HistoryKind::Moved)
            .filter_map(|event| parse_ms(&event.created_at))
            .min();
        Some(Self {
            id: task.id.clone(),
            name: task.name.clone(),
            done,
            cycle_from: first_move.map_or(created, |at| at.max(created)),
            lead_from: created,
        })
    }

    /// Returns the days from `from` to the completion, never below zero.
    #[must_use]
    fn days_since(&self, from: i64) -> f64 {
        ((self.done - from) as f64 / MS_PER_DAY).max(0.0)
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

/// Adds up the cycle and lead time of the tasks `rows` hold, over the weeks that end with the week
/// of the query's clock.
#[must_use]
pub(crate) fn build(rows: &ReportRows, query: &CycleQuery, week_start: WeekStart) -> CycleLead {
    // Work out what each completed task took
    let finished: Vec<Finished> = rows.tasks.iter().filter_map(Finished::of).collect();

    // List the weeks of the window, oldest first
    let this_week = week_of(query.calendar.day_of(query.now), week_start);
    let starts: Vec<NaiveDate> = (0..WEEKS as u64)
        .rev()
        .map(|back| {
            this_week
                .checked_sub_days(Days::new(DAYS_PER_WEEK * back))
                .unwrap_or(this_week)
        })
        .collect();

    // Put each task in the week it completed in, and drop the ones outside the window
    let mut sums = vec![(0.0, 0.0, 0_usize); starts.len()];
    let mut tasks = Vec::new();
    for task in &finished {
        let week = DateTime::from_timestamp_millis(task.done)
            .map(|at| week_of(query.calendar.day_of(at), week_start));
        let Some(slot) = week.and_then(|week| starts.iter().position(|start| *start == week))
        else {
            continue;
        };
        let (cycle, lead) = (
            task.days_since(task.cycle_from),
            task.days_since(task.lead_from),
        );
        sums[slot].0 += cycle;
        sums[slot].1 += lead;
        sums[slot].2 += 1;
        tasks.push(CycleTask {
            id: task.id.clone(),
            name: task.name.clone(),
            done_at: stamp(task.done),
            cycle_from: stamp(task.cycle_from),
            lead_from: stamp(task.lead_from),
            cycle,
            lead,
        });
    }

    // Average each week, and smooth the averages into the trend
    let mean = |sum: f64, n: usize| if n == 0 { 0.0 } else { sum / n as f64 };
    let cycles: Vec<f64> = sums.iter().map(|(sum, _, n)| mean(*sum, *n)).collect();
    let leads: Vec<f64> = sums.iter().map(|(_, sum, n)| mean(*sum, *n)).collect();
    let (cycle_trend, lead_trend) = (moving_average(&cycles), moving_average(&leads));
    CycleLead {
        weeks: starts
            .iter()
            .enumerate()
            .map(|(at, start)| CycleWeek {
                start: start.format("%Y-%m-%d").to_string(),
                cycle: cycles[at],
                lead: leads[at],
                cycle_trend: cycle_trend[at],
                lead_trend: lead_trend[at],
                n: sums[at].2,
            })
            .collect(),
        tasks,
        completed: finished.len(),
    }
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
