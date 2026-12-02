use std::collections::HashSet;

use chrono::{DateTime, Days, NaiveDate, Utc};
use serde::Serialize;
use utoipa::ToSchema;

use super::column_history::{Bands, Step};
use super::throughput::default_target;
use super::{
    Filter, LocalCalendar, QueryError, ReportParams, ReportRows, ValueType, parse_day, parse_ms,
    parse_zone,
};

/// Days of history a burndown chart may reach back.
const MAX_BURNDOWN_DAYS: u64 = 1095;

/// Days a projection may run past today.
const MAX_PROJECTION_DAYS: u64 = 365;

/// The days of completions the rate defaults to averaging over.
const DEFAULT_BASIS_DAYS: u64 = 30;

/// What a burndown request asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BurndownQuery {
    /// The zone whose days the chart counts.
    calendar: LocalCalendar,
    /// The instant the handler read the clock.
    now: DateTime<Utc>,
    /// What a task adds.
    value: ValueType,
    /// The first day of the chart.
    start: NaiveDate,
    /// The days of completions the rate averages over.
    basis: u64,
    /// The id of the column whose arrivals burn a task down, or the board's done column for
    /// [`None`].
    target: Option<String>,
    /// The ids of the columns a task has to have sat in, or [`None`] for every column.
    from: Option<HashSet<String>>,
    /// The member, color, label and swimlane filters.
    filter: Filter,
}

impl BurndownQuery {
    /// Returns the query `params` names, as of `now`.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError`] when a name or day is not valid, the start is after today or more
    /// than 3 years back, or `columns` names no column.
    pub(crate) fn new(params: &ReportParams, now: DateTime<Utc>) -> Result<Self, QueryError> {
        // Read the zone and the start day
        let calendar = LocalCalendar::new(parse_zone(params)?);
        let today = calendar.day_of(now);
        let start = parse_day("start", params.start.as_deref())
            .map_err(|_| QueryError("start must be a day as YYYY-MM-DD".to_string()))?;
        if start > today {
            return Err(QueryError("start must be on or before today".to_string()));
        }
        let earliest = today
            .checked_sub_days(Days::new(MAX_BURNDOWN_DAYS))
            .unwrap_or(today);
        if start < earliest {
            return Err(QueryError(
                "start must be within the last 3 years".to_string(),
            ));
        }

        // Read the basis and the columns a task came from
        let basis = match params.basis.as_deref() {
            None | Some("") => DEFAULT_BASIS_DAYS,
            Some(days) => days
                .parse::<u64>()
                .ok()
                .filter(|days| (1..=MAX_BURNDOWN_DAYS).contains(days))
                .ok_or_else(|| QueryError("basis must be a number of days".to_string()))?,
        };
        let from = match params.columns.as_deref() {
            None => None,
            Some(ids) => {
                let ids: HashSet<String> = ids
                    .split(',')
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
                    .collect();
                if ids.is_empty() {
                    return Err(QueryError(
                        "columns must name at least one column".to_string(),
                    ));
                }
                Some(ids)
            }
        };

        // Build the query from the rest of the parameters
        Ok(Self {
            calendar,
            now,
            value: ValueType::parse(params.value_type.as_deref())?,
            start,
            basis,
            target: params.target.clone().filter(|target| !target.is_empty()),
            from,
            filter: Filter::for_flow(params)?,
        })
    }
}

/// The burndown report: what is left to do at the end of each day, and where the recent rate of
/// completions would run it out.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct Burndown {
    /// What each task adds.
    value_type: ValueType,
    /// The tasks on the board.
    board_tasks: usize,
    /// The tasks that pass the filters.
    matched: usize,
    /// The days from the start to today as `YYYY-MM-DD`, then the days of the projection.
    days: Vec<String>,
    /// What was left at the end of each day from the start to today, in the order of `days`.
    counts: Vec<f64>,
    /// What the rate leaves at the end of each day after today, in the order of the last `days`.
    /// Empty when nothing is left or nothing was completed in the basis.
    projection: Vec<f64>,
}

/// What one task contributes to the days it is still open.
struct Stay {
    /// When the task was created, in milliseconds since the epoch.
    created: i64,
    /// When the task completed, if it did.
    done: Option<i64>,
    /// Whether the target is a done column, which finishes a task on completion.
    target_done: bool,
    /// What the task adds to a day.
    value: f64,
}

/// Returns when the task `stay` describes first burned down, or [`None`] when it never did or
/// never sat in a source column `query` names.
#[must_use]
fn first_arrival(stay: &Stay, steps: &[Step], target: &str, query: &BurndownQuery) -> Option<i64> {
    let in_scope = query
        .from
        .as_ref()
        .is_none_or(|from| steps.iter().any(|step| from.contains(&step.col)));
    if !in_scope {
        return None;
    }
    if stay.target_done {
        stay.done
    } else {
        steps
            .iter()
            .find(|step| step.col == target)
            .map(|step| step.at)
    }
}

/// Adds the value of the task `stay` describes to each day in `ends` on which it was not yet
/// finished and, when `query` names source columns, sat in one of them.
fn add_remaining(
    counts: &mut [f64],
    ends: &[i64],
    steps: &[Step],
    stay: &Stay,
    target: &str,
    query: &BurndownQuery,
) {
    let mut seen = 0;
    for (day, end) in ends.iter().enumerate() {
        if stay.created > *end {
            continue;
        }
        while seen < steps.len() && steps[seen].at <= *end {
            seen += 1;
        }
        let col = seen.checked_sub(1).map(|at| steps[at].col.as_str());
        let finished = if stay.target_done {
            stay.done.is_some_and(|at| at <= *end)
        } else {
            col == Some(target)
        };
        let held = query
            .from
            .as_ref()
            .is_none_or(|from| col.is_some_and(|col| from.contains(col)));
        if !finished && held {
            counts[day] += stay.value;
        }
    }
}

/// Returns what `rate` completions a day leave of `left` at the end of each day after today,
/// until nothing is left or the projection reaches its limit.
#[must_use]
fn project(left: f64, rate: f64) -> Vec<f64> {
    if left <= 0.0 || rate <= 0.0 {
        return Vec::new();
    }
    let steps = (left / rate).ceil().min(MAX_PROJECTION_DAYS as f64) as u64;
    (1..=steps)
        .map(|step| (left - rate * step as f64).max(0.0))
        .collect()
}

/// Adds up what each day left, as `query` asks, over the tasks `rows` hold.
#[must_use]
pub(crate) fn build(rows: &ReportRows, query: &BurndownQuery) -> Burndown {
    // List the days, each ending a millisecond before the next begins
    let calendar = query.calendar;
    let today = calendar.day_of(query.now);
    let mut days: Vec<NaiveDate> = query
        .start
        .iter_days()
        .take_while(|day| *day <= today)
        .collect();
    let ends: Vec<i64> = days
        .iter()
        .map(|day| calendar.day_end(*day).timestamp_millis() - 1)
        .collect();

    // Resolve the target column and whether it is a done column
    let target = query.target.clone().unwrap_or_else(|| default_target(rows));
    let target_done = rows
        .columns
        .iter()
        .any(|column| column.id == target && column.is_done);

    // Add up what each task left each day and note when it burned down
    let kept: Vec<_> = rows
        .tasks
        .iter()
        .filter(|task| query.filter.keeps(task))
        .collect();
    let mut bands = Bands::lookup(rows);
    let mut counts = vec![0.0; ends.len()];
    let mut burned: Vec<(i64, f64)> = Vec::new();
    for task in &kept {
        let Some(created) = parse_ms(&task.created_at) else {
            continue;
        };
        let value = query.value.measure(task);
        let done = task
            .completed_at
            .as_deref()
            .filter(|at| !at.is_empty())
            .and_then(parse_ms);
        let steps = bands.timeline(task);
        let stay = Stay {
            created,
            done,
            target_done,
            value,
        };
        burned.extend(first_arrival(&stay, &steps, &target, query).map(|at| (at, value)));
        add_remaining(&mut counts, &ends, &steps, &stay, &target, query);
    }

    // Average the completions of the basis into a rate and run the remainder out at it
    let window_day = today
        .checked_sub_days(Days::new(query.basis))
        .unwrap_or(query.start);
    let window_start = calendar.day_end(window_day).timestamp_millis() - 1;
    let total: f64 = burned
        .iter()
        .filter(|(at, _)| *at > window_start)
        .map(|(_, value)| value)
        .sum();
    let rate = total / query.basis as f64;
    let left = counts.last().copied().unwrap_or(0.0);
    let projection = project(left, rate);
    days.extend(
        (1..=projection.len() as u64).filter_map(|step| today.checked_add_days(Days::new(step))),
    );
    Burndown {
        value_type: query.value,
        board_tasks: rows.tasks.len(),
        matched: kept.len(),
        days: days
            .iter()
            .map(|day| day.format("%Y-%m-%d").to_string())
            .collect(),
        counts,
        projection,
    }
}
