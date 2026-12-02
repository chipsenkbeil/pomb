use std::collections::HashMap;

use chrono::{DateTime, Days, NaiveDate, Utc};
use serde::Serialize;
use utoipa::ToSchema;

use super::{DAY_LEN, LocalCalendar, QueryError, ReportParams, ReportRows, parse_ms, parse_zone};
use crate::models::TaskKind;

/// Days the range runs before its earliest day.
const LEAD_DAYS: u64 = 7;

/// Days the range runs after its latest day.
const TRAIL_DAYS: u64 = 14;

/// Days the range spans at least.
const MIN_DAYS: u64 = 45;

/// What a timeline request asks for.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct TimelineQuery {
    /// The zone whose days the bars and due dates fall on.
    calendar: LocalCalendar,
    /// The instant the handler read the clock.
    now: DateTime<Utc>,
}

impl TimelineQuery {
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

/// A task with a timeline.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct TimelineBar {
    /// The task's id.
    id: String,
    /// The task's name.
    name: String,
    /// The name of the task's column, or null when the column is gone.
    column: Option<String>,
    /// The first day of the bar as `YYYY-MM-DD`.
    start: String,
    /// The last day of the bar as `YYYY-MM-DD`, never before `start`.
    end: String,
    /// The day the task is due as `YYYY-MM-DD` in the zone of the request, or null when it has no
    /// due date that reads as a time.
    due: Option<String>,
    /// The id of the task's color, or null when it has none.
    color_id: Option<String>,
}

/// The timeline report: the bars of the tasks and the days the chart spans.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct Timeline {
    /// The first day of the chart as `YYYY-MM-DD`: a week before the earliest of today, a bar and
    /// a due date.
    first: String,
    /// The last day of the chart as `YYYY-MM-DD`: two weeks after the latest of today, a bar and a
    /// due date, and at least 45 days after `first`.
    last: String,
    /// The bars of the tasks that are not epics and have a timeline, earliest start first and
    /// earliest end first among equal starts, then in board order.
    bars: Vec<TimelineBar>,
}

/// A bar with its days as dates.
struct Placed {
    /// The task the bar draws.
    bar: TimelineBar,
    /// The first day.
    start: NaiveDate,
    /// The last day.
    end: NaiveDate,
    /// The due day.
    due: Option<NaiveDate>,
}

/// Returns the day `text` writes as `YYYY-MM-DD`, or [`None`] when it is not one.
#[must_use]
fn parse_iso(text: Option<&str>) -> Option<NaiveDate> {
    text.filter(|text| text.len() == DAY_LEN)
        .and_then(|text| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok())
}

/// Returns `day` as `YYYY-MM-DD`.
#[must_use]
fn iso(day: NaiveDate) -> String {
    day.format("%Y-%m-%d").to_string()
}

/// Returns the day `days` after `day`, or `day` when that is past the calendar.
#[must_use]
fn after(day: NaiveDate, days: u64) -> NaiveDate {
    day.checked_add_days(Days::new(days)).unwrap_or(day)
}

/// Returns the bars of the tasks `rows` hold and the days that frame them, as `query` asks.
#[must_use]
pub(crate) fn build(rows: &ReportRows, query: &TimelineQuery) -> Timeline {
    // Draw a bar for each card whose timeline reads as days
    let columns: HashMap<&str, &str> = rows
        .columns
        .iter()
        .map(|column| (column.id.as_str(), column.name.as_str()))
        .collect();
    let mut spans: Vec<Placed> = rows
        .tasks
        .iter()
        .filter(|task| task.kind != TaskKind::Epic)
        .filter_map(|task| {
            let start = parse_iso(task.timeline_start.as_deref())?;
            let end = parse_iso(task.timeline_end.as_deref()).filter(|end| *end >= start)?;
            let due = task
                .due_at
                .as_deref()
                .and_then(parse_ms)
                .and_then(DateTime::from_timestamp_millis)
                .map(|at| query.calendar.day_of(at));
            Some(Placed {
                bar: TimelineBar {
                    id: task.id.clone(),
                    name: task.name.clone(),
                    column: columns
                        .get(task.column_id.as_str())
                        .map(|name| (*name).to_owned()),
                    start: iso(start),
                    end: iso(end),
                    due: due.map(iso),
                    color_id: task.color_id.clone(),
                },
                start,
                end,
                due,
            })
        })
        .collect();
    spans.sort_by_key(|span| (span.start, span.end));

    // Frame the days with a lead and a trail around today, the bars and the due dates
    let today = query.calendar.day_of(query.now);
    let (mut first, mut last) = (today, today);
    for span in &spans {
        first = first.min(span.start).min(span.due.unwrap_or(span.start));
        last = last.max(span.end).max(span.due.unwrap_or(span.end));
    }
    let first = first
        .checked_sub_days(Days::new(LEAD_DAYS))
        .unwrap_or(first);
    let last = after(last, TRAIL_DAYS).max(after(first, MIN_DAYS - 1));
    Timeline {
        first: iso(first),
        last: iso(last),
        bars: spans.into_iter().map(|span| span.bar).collect(),
    }
}
