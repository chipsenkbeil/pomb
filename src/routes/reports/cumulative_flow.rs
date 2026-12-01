use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Days, Months, NaiveDate, Utc};
use serde::Serialize;
use utoipa::ToSchema;

use super::column_history::Bands;
use super::{
    DEFAULT_FLOW_DAYS, DayRange, Filter, LocalCalendar, Period, QueryError, ReportParams,
    ReportRows, ValueType, first_of_month, month_end, parse_period, parse_zone,
};
use crate::models::TaskRow;

/// What a cumulative flow request asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FlowQuery {
    /// The zone whose days the report counts.
    calendar: LocalCalendar,
    /// The instant the handler read the clock.
    now: DateTime<Utc>,
    /// What a task adds.
    value: ValueType,
    /// The days the report covers.
    period: Period,
    /// The member, color and label filters.
    filter: Filter,
}

impl FlowQuery {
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
            value: ValueType::parse(params.value_type.as_deref())?,
            period: parse_period(params, DEFAULT_FLOW_DAYS)?,
            filter: Filter::for_flow(params)?,
        };
        query.range()?;
        Ok(query)
    }

    /// Returns the days the report covers, which end no later than today.
    fn range(&self) -> Result<DayRange, QueryError> {
        let today = self.calendar.day_of(self.now);
        let (first, last) = match self.period {
            Period::Days(days) => (
                today.checked_sub_days(Days::new(days - 1)).unwrap_or(today),
                today,
            ),
            Period::ThisMonth => (first_of_month(today), today),
            Period::LastMonth => {
                let last_month = first_of_month(today)
                    .checked_sub_months(Months::new(1))
                    .unwrap_or(today);
                (first_of_month(last_month), month_end(last_month))
            }
            Period::Custom(from, to) => (from, to.min(today)),
        };
        if last < first {
            return Err(QueryError(
                "period must cover at most 3 years and start on or before today".to_string(),
            ));
        }
        self.calendar.range(first, last)
    }
}

/// A column of the cumulative flow report.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct FlowBand {
    /// The column's id, or `name:` and the name for a column that history names and no id covers.
    key: String,
    /// The column's name: its current one, or the newest name recorded for a deleted column.
    name: String,
    /// What the column held at the end of each day, in the order of `days`.
    counts: Vec<f64>,
}

/// The cumulative flow report: what each column held at the end of each day.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct CumulativeFlow {
    /// What each task adds.
    value_type: ValueType,
    /// The tasks on the board.
    board_tasks: usize,
    /// The tasks that pass the filters.
    matched: usize,
    /// The days the report covers as `YYYY-MM-DD`, oldest first.
    days: Vec<String>,
    /// The board's columns in board order, then the deleted columns that held a task in the period
    /// in the order history first names them.
    bands: Vec<FlowBand>,
}

/// Returns the keys of the bands in order: the board's columns, then each band only history names,
/// as history first does.
fn band_order(rows: &ReportRows, bands: &mut Bands) -> Vec<String> {
    let mut order: Vec<String> = rows
        .columns
        .iter()
        .map(|column| column.id.clone())
        .collect();
    let mut seen: HashSet<String> = order.iter().cloned().collect();
    for event in rows.tasks.iter().flat_map(|task| &task.history) {
        if let Some(key) = bands.event_key(event)
            && seen.insert(key.clone())
        {
            order.push(key);
        }
    }
    order
}

/// Adds up what each column held at the end of each day, as `query` asks, over the tasks `rows`
/// hold.
///
/// # Errors
///
/// Returns [`QueryError`] when the period reaches back more than 3 years or starts after today.
pub(crate) fn build(rows: &ReportRows, query: &FlowQuery) -> Result<CumulativeFlow, QueryError> {
    // List the days, each ending a millisecond before the next begins
    let range = query.range()?;
    let days: Vec<NaiveDate> = range
        .first
        .iter_days()
        .take_while(|day| *day <= range.last)
        .collect();
    let ends: Vec<i64> = days
        .iter()
        .map(|day| query.calendar.day_end(*day).timestamp_millis() - 1)
        .collect();

    // Order the bands
    let mut bands = Bands::lookup(rows);
    let order = band_order(rows, &mut bands);
    let position: HashMap<&str, usize> = order
        .iter()
        .enumerate()
        .map(|(at, key)| (key.as_str(), at))
        .collect();

    // Place each task in the band it sat in at the end of each day
    let kept: Vec<&TaskRow> = rows
        .tasks
        .iter()
        .filter(|task| query.filter.keeps(task))
        .collect();
    let mut counts = vec![vec![0.0; ends.len()]; order.len()];
    for task in &kept {
        let steps = bands.timeline(task);
        if steps.is_empty() {
            continue;
        }
        let value = query.value.measure(task);
        let mut current = 0;
        for (day, end) in ends.iter().enumerate() {
            while current + 1 < steps.len() && steps[current + 1].at <= *end {
                current += 1;
            }
            if steps[current].at <= *end
                && let Some(&band) = position.get(steps[current].col.as_str())
            {
                counts[band][day] += value;
            }
        }
    }

    // Keep the board's columns and the history-only bands that held something
    let shown = order
        .iter()
        .zip(counts)
        .filter(|(key, counts)| bands.is_current(key) || counts.iter().any(|count| *count > 0.0))
        .map(|(key, counts)| FlowBand {
            key: key.clone(),
            name: bands.label_of(key).unwrap_or_default().to_owned(),
            counts,
        })
        .collect();
    Ok(CumulativeFlow {
        value_type: query.value,
        board_tasks: rows.tasks.len(),
        matched: kept.len(),
        days: days
            .iter()
            .map(|day| day.format("%Y-%m-%d").to_string())
            .collect(),
        bands: shown,
    })
}
