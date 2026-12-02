use chrono::{DateTime, Days, Months, NaiveDate, Utc};
use rand::{RngCore, SeedableRng};
use rand_chacha::ChaCha8Rng;
use serde::Serialize;
use utoipa::ToSchema;

use super::column_history::Bands;
use super::throughput::default_target;
use super::time_in_column::recorded_destination;
use super::{
    Filter, LocalCalendar, QueryError, ReportParams, ReportRows, parse_custom, parse_day, parse_ms,
    parse_zone,
};
use crate::models::{HistoryKind, TaskRow};

/// Most simulations a request may run.
const MAX_RUNS: u32 = 10_000;

/// Days a simulated run may last before it gives up.
const MAX_SIMULATED_DAYS: u32 = 1825;

/// Most tasks a forecast may cover.
const MAX_TASKS: u32 = 10_000;

/// Days the period of history may span.
const MAX_BASIS_DAYS: u64 = 3660;

/// Fewest completed tasks in the period that a forecast needs.
const MIN_BASIS_TASKS: u32 = 5;

/// The probabilities a forecast names a date for, most likely last.
const PROBABILITIES: [u8; 4] = [95, 85, 70, 50];

/// The days of history a forecast samples.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Window {
    /// This many days that end with today.
    Days(u64),
    /// From this many months before today to today.
    Months(u32),
    /// From the first day to the last, or to today when that comes first.
    Custom(NaiveDate, NaiveDate),
}

/// How many tasks a forecast covers.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum TaskCount {
    /// No forecast is asked for.
    Unset,
    /// This many tasks.
    Fixed(u32),
    /// The tasks on the board that the count filters pick.
    Board,
}

/// The tasks a board count picks.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CountFilter {
    /// The id of the column the tasks sit in, or [`None`] for the open tasks of any column.
    column: Option<String>,
    /// The member, color and label filters.
    filter: Filter,
}

/// What a Monte Carlo request asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MonteCarloQuery {
    /// The zone whose days the history is counted in.
    calendar: LocalCalendar,
    /// The first day of the history and how many days it spans.
    history: (NaiveDate, usize),
    /// The id of the column whose arrivals are counted, or the board's done column for [`None`].
    target: Option<String>,
    /// The member, color and label filters of the history.
    filter: Filter,
    /// The day the forecast starts.
    start: NaiveDate,
    /// How many tasks the forecast covers.
    tasks: TaskCount,
    /// The tasks a board count picks.
    count: CountFilter,
    /// The seed of the simulation.
    seed: u64,
    /// The number of simulations.
    runs: u32,
}

impl MonteCarloQuery {
    /// Returns the query `params` names, as of `now`.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError`] when a name or day is not valid, the period starts after today or
    /// spans more than 3660 days, or a count, seed or number of runs is out of range.
    pub(crate) fn new(params: &ReportParams, now: DateTime<Utc>) -> Result<Self, QueryError> {
        // Read the zone and the days of history
        let calendar = LocalCalendar::new(parse_zone(params)?);
        let today = calendar.day_of(now);
        let window = match params.period.as_deref() {
            None | Some("" | "30") => Window::Days(30),
            Some("6m") => Window::Months(6),
            Some("12m") => Window::Months(12),
            Some("custom") => parse_custom(params).map(|(from, to)| Window::Custom(from, to))?,
            Some(days) => days
                .parse::<u64>()
                .ok()
                .filter(|days| (1..=MAX_BASIS_DAYS).contains(days))
                .map(Window::Days)
                .ok_or_else(|| {
                    QueryError("period must be a number of days, 6m, 12m or custom".to_string())
                })?,
        };
        let history = history_of(window, today)?;

        // Read the start day, the task count and the simulation settings
        let start = match params.start.as_deref() {
            None | Some("") => today,
            value => parse_day("start", value)?,
        };
        let tasks = match params.tasks.as_deref() {
            None | Some("") => TaskCount::Unset,
            Some("board") => TaskCount::Board,
            Some(count) => count
                .parse::<u32>()
                .ok()
                .filter(|count| (1..=MAX_TASKS).contains(count))
                .map(TaskCount::Fixed)
                .ok_or_else(|| {
                    QueryError("tasks must be a number from 1 to 10000 or board".to_string())
                })?,
        };
        let seed = match params.seed.as_deref() {
            None | Some("") => 0,
            Some(seed) => seed
                .parse::<u64>()
                .map_err(|_| QueryError("seed must be a whole number".to_string()))?,
        };
        let runs = match params.runs.as_deref() {
            None | Some("") => MAX_RUNS,
            Some(runs) => runs
                .parse::<u32>()
                .ok()
                .filter(|runs| (1..=MAX_RUNS).contains(runs))
                .ok_or_else(|| QueryError("runs must be a number from 1 to 10000".to_string()))?,
        };

        // Build the query from the filters
        Ok(Self {
            calendar,
            history,
            target: params.target.clone().filter(|target| !target.is_empty()),
            filter: Filter::new(
                params.user.clone(),
                params.color.clone(),
                params.label.clone(),
                None,
            ),
            start,
            tasks,
            count: CountFilter {
                column: params
                    .count_column
                    .clone()
                    .filter(|column| !column.is_empty()),
                filter: Filter::new(
                    params.count_user.clone(),
                    params.count_color.clone(),
                    params.count_label.clone(),
                    None,
                ),
            },
            seed,
            runs,
        })
    }
}

/// Returns the first day of `window` and how many days it spans, as of `today`.
fn history_of(window: Window, today: NaiveDate) -> Result<(NaiveDate, usize), QueryError> {
    let refuse = || {
        QueryError(format!(
            "period must cover at most {MAX_BASIS_DAYS} days and start on or before today"
        ))
    };
    let (first, last) = match window {
        Window::Days(days) => (
            today
                .checked_sub_days(Days::new(days - 1))
                .ok_or_else(refuse)?,
            today,
        ),
        Window::Months(months) => (
            today
                .checked_sub_months(Months::new(months))
                .ok_or_else(refuse)?,
            today,
        ),
        Window::Custom(from, to) => (from, to.min(today)),
    };
    let span = (last - first).num_days() + 1;
    match usize::try_from(span) {
        Ok(days) if (1..=MAX_BASIS_DAYS as usize).contains(&days) => Ok((first, days)),
        _ => Err(refuse()),
    }
}

/// The completions the forecast samples, one count for each day of the period.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct Basis {
    /// The first day as `YYYY-MM-DD`.
    from: String,
    /// What arrived in the target column on each day from `from`, oldest first.
    counts: Vec<u32>,
}

/// A date and the probability that the tasks are done by it.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct Percentile {
    /// The probability in percent.
    probability: u8,
    /// The day as `YYYY-MM-DD`: the simulations that finished by it make up `probability` percent.
    date: String,
}

/// How many simulations finished on each day.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
pub(crate) struct Histogram {
    /// The day of the first bucket as `YYYY-MM-DD`.
    first: String,
    /// The simulations that finished on each day from `first`, up to the last day any finished.
    buckets: Vec<u32>,
}

/// The dates the simulation forecasts.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct Forecast {
    /// The tasks the forecast covers.
    tasks: u32,
    /// The day the forecast starts as `YYYY-MM-DD`.
    start: String,
    /// The simulations run.
    runs: u32,
    /// The seed the simulation ran with.
    seed: u64,
    /// The date for each probability, most likely first.
    percentiles: Vec<Percentile>,
    /// How the simulations spread over the days.
    histogram: Histogram,
}

/// The Monte Carlo report: the history a forecast samples and the forecast itself.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct MonteCarlo {
    /// The tasks on the board.
    board_tasks: usize,
    /// The tasks that pass the filters.
    matched: usize,
    /// The tasks the count filters pick: the tasks of the count column, or the open tasks.
    board_count: usize,
    /// What arrived in the target column in the period.
    basis: Basis,
    /// The sum of `basis.counts`.
    total: u32,
    /// The forecast. Null when no `tasks` count was asked for, the board count is 0 or the period
    /// holds fewer than 5 arrivals.
    forecast: Option<Forecast>,
}

/// Returns `day` as `YYYY-MM-DD`.
#[must_use]
fn day_text(day: NaiveDate) -> String {
    day.format("%Y-%m-%d").to_string()
}

/// Returns the date at probability `p` percent of `sorted`, [`None`] when `sorted` is empty.
#[must_use]
pub(crate) fn percentile<T: Copy>(sorted: &[T], p: u8) -> Option<T> {
    let last = sorted.len().checked_sub(1)?;
    let rank = (f64::from(p) / 100.0 * sorted.len() as f64).ceil() as usize;
    sorted.get(rank.saturating_sub(1).min(last)).copied()
}

/// Returns how many of the days `sorted` fall on each day from the first to the last, or
/// [`None`] when `sorted` is empty.
#[must_use]
pub(crate) fn histogram(sorted: &[NaiveDate]) -> Option<Histogram> {
    let (first, last) = (sorted.first()?, sorted.last()?);
    let span = usize::try_from((*last - *first).num_days()).ok()? + 1;
    let mut buckets = vec![0; span];
    for day in sorted {
        if let Ok(at) = usize::try_from((*day - *first).num_days()) {
            buckets[at] += 1;
        }
    }
    Some(Histogram {
        first: day_text(*first),
        buckets,
    })
}

/// Returns a number below `bound`, drawn evenly. `bound` must not be 0.
fn below(rng: &mut ChaCha8Rng, bound: usize) -> usize {
    let bound = bound as u64;
    let limit = u64::MAX - u64::MAX % bound;
    loop {
        let draw = rng.next_u64();
        if draw < limit {
            return (draw % bound) as usize;
        }
    }
}

/// Returns the days `runs` simulations finish `tasks` on, oldest first. A simulated day draws one
/// day of `counts` evenly, and a run gives up after 1825 days.
#[must_use]
fn simulate(counts: &[u32], tasks: u32, start: NaiveDate, runs: u32, seed: u64) -> Vec<NaiveDate> {
    let mut rng = ChaCha8Rng::seed_from_u64(seed);
    let mut finished: Vec<u32> = (0..runs)
        .map(|_| {
            let (mut done, mut days) = (0_u64, 0_u32);
            while done < u64::from(tasks) && days < MAX_SIMULATED_DAYS {
                done += u64::from(counts[below(&mut rng, counts.len())]);
                days += 1;
            }
            days
        })
        .collect();
    finished.sort_unstable();
    finished
        .into_iter()
        .map(|days| {
            start
                .checked_add_days(Days::new(u64::from(days)))
                .unwrap_or(start)
        })
        .collect()
}

/// Returns the forecast of `tasks` tasks from `start`, or [`None`] when no simulation ran.
#[must_use]
fn forecast_of(counts: &[u32], tasks: u32, query: &MonteCarloQuery) -> Option<Forecast> {
    let sorted = simulate(counts, tasks, query.start, query.runs, query.seed);
    Some(Forecast {
        tasks,
        start: day_text(query.start),
        runs: query.runs,
        seed: query.seed,
        percentiles: PROBABILITIES
            .iter()
            .filter_map(|&probability| {
                percentile(&sorted, probability).map(|day| Percentile {
                    probability,
                    date: day_text(day),
                })
            })
            .collect(),
        histogram: histogram(&sorted)?,
    })
}

/// Returns whether `task` is one the count filters pick.
#[must_use]
fn counts_task(count: &CountFilter, task: &TaskRow) -> bool {
    let placed = match &count.column {
        Some(column) => task.column_id == *column,
        None => task.completed_at.as_deref().is_none_or(str::is_empty),
    };
    placed && count.filter.keeps(task)
}

/// Counts the arrivals of `kept` into the target of `query` on each day of its period.
#[must_use]
fn daily_arrivals(rows: &ReportRows, kept: &[&TaskRow], query: &MonteCarloQuery) -> Vec<u32> {
    let (first, days) = query.history;
    let target = query.target.clone().unwrap_or_else(|| default_target(rows));
    let mut bands = Bands::lookup(rows);
    let mut counts = vec![0_u32; days];
    for event in kept.iter().flat_map(|task| &task.history) {
        if event.kind != HistoryKind::Moved
            || recorded_destination(event).is_none()
            || bands.event_key(event).as_deref() != Some(target.as_str())
        {
            continue;
        }
        let Some(at) = parse_ms(&event.created_at).and_then(DateTime::from_timestamp_millis) else {
            continue;
        };
        let offset = (query.calendar.day_of(at) - first).num_days();
        if let Ok(day) = usize::try_from(offset)
            && let Some(count) = counts.get_mut(day)
        {
            *count += 1;
        }
    }
    counts
}

/// Builds the report over the tasks `rows` hold, as `query` asks.
#[must_use]
pub(crate) fn build(rows: &ReportRows, query: &MonteCarloQuery) -> MonteCarlo {
    // Count the arrivals into the target on each day of the period
    let kept: Vec<&TaskRow> = rows
        .tasks
        .iter()
        .filter(|task| query.filter.keeps(task))
        .collect();
    let counts = daily_arrivals(rows, &kept, query);
    let first = query.history.0;

    // Count the tasks the board holds for the count filters
    let board_count = rows
        .tasks
        .iter()
        .filter(|task| counts_task(&query.count, task))
        .count();

    // Run the forecast when it was asked for and the period holds enough arrivals
    let total: u32 = counts.iter().sum();
    let tasks = match query.tasks {
        TaskCount::Unset => None,
        TaskCount::Fixed(tasks) => Some(tasks),
        TaskCount::Board => u32::try_from(board_count)
            .ok()
            .filter(|tasks| (1..=MAX_TASKS).contains(tasks)),
    };
    let forecast = tasks
        .filter(|_| total >= MIN_BASIS_TASKS)
        .and_then(|tasks| forecast_of(&counts, tasks, query));
    MonteCarlo {
        board_tasks: rows.tasks.len(),
        matched: kept.len(),
        board_count,
        basis: Basis {
            from: day_text(first),
            counts,
        },
        total,
        forecast,
    }
}
