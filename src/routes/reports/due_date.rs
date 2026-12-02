use chrono::{DateTime, Utc};
use serde::Serialize;
use utoipa::ToSchema;

use super::{DAY_LEN, ReportRows, parse_ms, stamp};

/// What a due date report request asks for.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct DueDateQuery {
    /// The instant the handler read the clock.
    now: DateTime<Utc>,
}

impl DueDateQuery {
    /// Returns the query as of `now`.
    #[must_use]
    pub(crate) fn new(now: DateTime<Utc>) -> Self {
        Self { now }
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
    /// When the task completed as RFC3339 in UTC, or null when it is not completed.
    completed_at: Option<String>,
    /// How the task stands against its due date.
    status: DueStatus,
}

/// The due date report: every task with a due date, earliest due date first.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct DueDate {
    /// The tasks with a due date that reads as a time, earliest due date first, and in board
    /// order among equal ones.
    rows: Vec<DueDateRow>,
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

/// Lists the tasks of `rows` that have a due date, as `query` asks.
#[must_use]
pub(crate) fn build(rows: &ReportRows, query: &DueDateQuery) -> DueDate {
    // Classify each task whose due date reads as a time
    let now = query.now.timestamp_millis();
    let mut found: Vec<(i64, DueDateRow)> = rows
        .tasks
        .iter()
        .filter_map(|task| {
            let due = task.due_at.as_deref().and_then(parse_due)?;
            let done = task
                .completed_at
                .as_deref()
                .filter(|at| !at.is_empty())
                .and_then(parse_ms);
            let row = DueDateRow {
                id: task.id.clone(),
                name: task.name.clone(),
                due_at: stamp(due),
                completed_at: done.map(stamp),
                status: status_of(due, done, task.due_done, now),
            };
            Some((due, row))
        })
        .collect();

    // Put the earliest due date first, keeping board order among equal ones
    found.sort_by_key(|(due, _)| *due);
    DueDate {
        rows: found.into_iter().map(|(_, row)| row).collect(),
    }
}
