use chrono::{DateTime, Utc};
use serde::Serialize;
use utoipa::ToSchema;

use super::column_history::Bands;
use super::throughput::{Bucket, Window, bucket_starts};
use super::{
    DAY_LEN, Filter, LocalCalendar, QueryError, ReportParams, ReportRows, parse_ms, parse_zone,
    stamp,
};
use crate::models::{TaskRow, WeekStart};

/// What a due date report request asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DueDateQuery {
    /// The zone whose days the buckets run between.
    calendar: LocalCalendar,
    /// The instant the handler read the clock.
    now: DateTime<Utc>,
    /// The days the due dates must fall in.
    window: Window,
    /// The days each group of due dates covers.
    bucket: Bucket,
    /// The id of the column whose first arrival meets a due date, or any done column for [`None`].
    target: Option<String>,
    /// The member, color, label and swimlane filters.
    filter: Filter,
}

impl DueDateQuery {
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
            window: Window::parse(params)?,
            bucket: Bucket::parse(params.group.as_deref())?,
            target: params.target.clone().filter(|target| !target.is_empty()),
            filter: Filter::for_flow(params)?,
        };

        // Refuse a period no first day of the week can make valid
        query
            .window
            .due_range(query.calendar, now, WeekStart::default())?;
        Ok(query)
    }
}

/// How a task with a due date stands against it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DueStatus {
    /// The task completed at or before its due date, or the due date was marked done.
    OnTime,
    /// The task completed after its due date.
    Late,
    /// The due date has passed and the task is not completed.
    Overdue,
    /// The due date has not come and the task is not completed.
    Upcoming,
}

/// A task that has a due date.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct DueDateRow {
    /// The task's id.
    id: String,
    /// The task's name, empty when it has none.
    name: String,
    /// The due date as RFC3339 in UTC.
    due_at: String,
    /// When the task met its due date as RFC3339 in UTC: its completion for any done column, or
    /// its first arrival in the target column. Null when it has not.
    completed_at: Option<String>,
    /// How the task stands against its due date.
    status: DueStatus,
}

/// The tasks due in one bucket of days.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct DueGroup {
    /// The first day of the bucket as `YYYY-MM-DD`. The first bucket may start before the period,
    /// at the start of its week or month.
    start: String,
    /// The tasks due in the bucket.
    due: usize,
    /// The percentage of the tasks not upcoming that were on time, or null when every task is
    /// upcoming or none is due.
    on_time: Option<f64>,
    /// The percentage of the tasks not upcoming that were late or overdue, or null when every task
    /// is upcoming or none is due.
    overdue: Option<f64>,
}

/// The due date report: the tasks due in the period, earliest due date first.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct DueDate {
    /// The size of each group.
    group: Bucket,
    /// The id of the column whose first arrival meets a due date, or null for any done column.
    target: Option<String>,
    /// The tasks that pass the filters with a due date that reads as a time and falls in the
    /// period, earliest due date first, and in board order among equal ones.
    rows: Vec<DueDateRow>,
    /// One entry for each bucket that overlaps the period, oldest first.
    groups: Vec<DueGroup>,
}

/// How many tasks of a bucket are due, on time and overdue.
#[derive(Copy, Clone, Debug, Default)]
struct Tally {
    /// The tasks due.
    due: usize,
    /// The tasks met at or before their due date.
    on_time: usize,
    /// The tasks met after their due date or still open past it.
    overdue: usize,
    /// The tasks that are not upcoming, which the shares divide by.
    settled: usize,
}

impl Tally {
    /// Counts a task that stands as `status`.
    fn add(&mut self, status: DueStatus) {
        self.due += 1;
        match status {
            DueStatus::OnTime => self.on_time += 1,
            DueStatus::Late | DueStatus::Overdue => self.overdue += 1,
            DueStatus::Upcoming => return,
        }
        self.settled += 1;
    }

    /// Returns the percentage `count` makes of the tasks that are not upcoming, or [`None`] when
    /// there is none.
    #[must_use]
    fn share(self, count: usize) -> Option<f64> {
        (self.settled > 0).then(|| count as f64 * 100.0 / self.settled as f64)
    }
}

/// Returns the milliseconds since the epoch of the due date `text`, where a lowercase `t` or `z`
/// and a space between the day and the time read as the RFC3339 forms, or [`None`] when it is not
/// a time.
#[must_use]
fn parse_due(text: &str) -> Option<i64> {
    let mut text = text.trim().to_owned();
    let bytes = text.as_bytes();
    let shaped = text.get(..DAY_LEN).is_some_and(|day| {
        day.bytes().enumerate().all(|(at, byte)| match at {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        })
    });
    let spaced = matches!(bytes.get(DAY_LEN), Some(b'T' | b't' | b' '))
        && bytes.get(DAY_LEN + 1).is_some_and(u8::is_ascii_digit);
    if shaped && spaced {
        text.replace_range(DAY_LEN..=DAY_LEN, "T");
    }
    if text.ends_with('z') {
        text.pop();
        text.push('Z');
    }
    parse_ms(&text)
}

/// Returns how a task due at `due` stands: `done` is when it completed, `marked` whether its due
/// date was marked done and `now` the instant of the request, all in milliseconds.
#[must_use]
fn status_of(due: i64, done: Option<i64>, marked: bool, now: i64) -> DueStatus {
    match done {
        Some(done) if done <= due => DueStatus::OnTime,
        Some(_) => DueStatus::Late,
        None if marked => DueStatus::OnTime,
        None if due < now => DueStatus::Overdue,
        None => DueStatus::Upcoming,
    }
}

/// Returns when `task` met its due date in milliseconds, and whether its due date was marked done.
///
/// With no `target` the task is met at its completion and the flag counts. With a target column it
/// is met at its first arrival there and the flag is ignored.
#[must_use]
fn met_at(task: &TaskRow, target: Option<&str>, bands: &mut Bands) -> (Option<i64>, bool) {
    match target {
        None => (
            task.completed_at
                .as_deref()
                .filter(|at| !at.is_empty())
                .and_then(parse_ms),
            task.due_done,
        ),
        Some(target) => (
            bands
                .timeline(task)
                .iter()
                .find(|step| step.col == target)
                .map(|step| step.at),
            false,
        ),
    }
}

/// Lists the tasks of `rows` that are due in the period and groups them by due date, as `query`
/// asks, with the weeks starting on `week_start`.
///
/// # Errors
///
/// Returns [`QueryError`] when the period reaches back more than 3 years or starts after today.
pub(crate) fn build(
    rows: &ReportRows,
    query: &DueDateQuery,
    week_start: WeekStart,
) -> Result<DueDate, QueryError> {
    // Work out the days covered and the bucket each one falls in
    let range = query
        .window
        .due_range(query.calendar, query.now, week_start)?;
    let calendar = query.calendar;
    let starts = bucket_starts(query.bucket, range, week_start);
    let start_at: Vec<i64> = starts
        .iter()
        .map(|start| calendar.day_start(*start).timestamp_millis())
        .collect();
    let from = calendar.day_start(range.first).timestamp_millis();
    let to = calendar.day_end(range.last).timestamp_millis();

    // Classify each kept task that is due in the period and count it in its bucket
    let now = query.now.timestamp_millis();
    let mut bands = Bands::lookup(rows);
    let mut tallies = vec![Tally::default(); starts.len()];
    let mut found: Vec<(i64, DueDateRow)> = Vec::new();
    for task in rows.tasks.iter().filter(|task| query.filter.keeps(task)) {
        let Some(due) = task.due_at.as_deref().and_then(parse_due) else {
            continue;
        };
        if !(from..to).contains(&due) {
            continue;
        }
        let (met, marked) = met_at(task, query.target.as_deref(), &mut bands);
        let status = status_of(due, met, marked, now);
        let slot = start_at.partition_point(|start| *start <= due);
        if let Some(tally) = tallies.get_mut(slot.saturating_sub(1)) {
            tally.add(status);
        }
        found.push((
            due,
            DueDateRow {
                id: task.id.clone(),
                name: task.name.clone(),
                due_at: stamp(due),
                completed_at: met.map(stamp),
                status,
            },
        ));
    }

    // Put the earliest due date first, keeping board order among equal ones
    found.sort_by_key(|(due, _)| *due);
    Ok(DueDate {
        group: query.bucket,
        target: query.target.clone(),
        rows: found.into_iter().map(|(_, row)| row).collect(),
        groups: starts
            .iter()
            .zip(tallies)
            .map(|(start, tally)| DueGroup {
                start: start.format("%Y-%m-%d").to_string(),
                due: tally.due,
                on_time: tally.share(tally.on_time),
                overdue: tally.share(tally.overdue),
            })
            .collect(),
    })
}
