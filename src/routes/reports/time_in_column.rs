use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Utc};
use serde::Serialize;
use utoipa::ToSchema;

use super::{
    BreakdownColumn, Filter, MAX_PERIOD_DAYS, QueryError, ReportParams, ReportRows, parse_ms, stamp,
};
use crate::db::AccountDb;
use crate::models::{ColumnRow, HistoryKind, TaskEvent, TaskRow};

/// Milliseconds in a day.
const MS_PER_DAY: i64 = 86_400_000;

/// What a time in column request asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TimeQuery {
    /// The instant the handler read the clock, which ends every open stay.
    now: i64,
    /// The ids of the columns to show, or every column of the board for [`None`].
    columns: Option<Vec<String>>,
    /// The days before now to count, or all time for [`None`].
    days: Option<u64>,
    /// The tasks to count.
    filter: Filter,
    /// The one task to report on, which the other filters leave out of account.
    task: Option<String>,
}

impl TimeQuery {
    /// Returns the query `params` names, as of `now`.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError`] when the period is neither `all` nor a number of days.
    pub(crate) fn new(params: ReportParams, now: DateTime<Utc>) -> Result<Self, QueryError> {
        let days = match params.period.as_deref() {
            None | Some("" | "all") => None,
            Some(text) => Some(
                text.parse::<u64>()
                    .ok()
                    .filter(|days| (1..=MAX_PERIOD_DAYS).contains(days))
                    .ok_or_else(|| {
                        QueryError("period must be all or a number of days".to_string())
                    })?,
            ),
        };
        let columns = params
            .columns
            .as_deref()
            .map(|text| {
                text.split(',')
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .filter(|ids| !ids.is_empty());
        Ok(Self {
            now: now.timestamp_millis(),
            columns,
            days,
            filter: Filter::new(params.color, params.label, params.swimlane),
            task: params.task.filter(|id| !id.is_empty()),
        })
    }

    /// Returns the id of the one task the query asks for, if it names one.
    #[must_use]
    pub(crate) fn task(&self) -> Option<&str> {
        self.task.as_deref()
    }
}

/// A stay in a column.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct Stay {
    /// When the stay began, as RFC3339, or when the period began for a stay that began before it.
    start: String,
    /// When the stay ended, as RFC3339: the move out, or now for a task still in the column.
    end: String,
    /// Whether the task is still in the column.
    open: bool,
    /// The milliseconds from `start` to `end`.
    ms: i64,
}

/// What one task spent in each column.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct TaskTime {
    /// The task's id.
    id: String,
    /// The task's name.
    name: String,
    /// The milliseconds in each column, by column id. A column the task never sat in is absent.
    ms: BTreeMap<String, i64>,
    /// The stays in each column, by column id, oldest first.
    periods: BTreeMap<String, Vec<Stay>>,
}

/// The time in column report: the board's tasks and what each spent in each column.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct TimeInColumn {
    /// The columns shown, in board order, then the deleted columns the stays name when no column
    /// filter is set.
    columns: Vec<BreakdownColumn>,
    /// The tasks that spent time in a shown column, in board order.
    rows: Vec<TaskTime>,
}

/// What one task spent in one of the board's columns.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct ColumnTime {
    /// The column's id.
    id: String,
    /// The column's name.
    name: String,
    /// The milliseconds in the column.
    ms: i64,
    /// The stays in the column, oldest first.
    intervals: Vec<Stay>,
}

/// The time in column report of one task.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct TaskTimeInColumn {
    /// The task's id.
    id: String,
    /// The task's name.
    name: String,
    /// The columns the task sat in, in board order. Deleted columns are left out.
    rows: Vec<ColumnTime>,
}

/// A task's arrival in a column.
struct Arrival {
    /// When the task arrived, in milliseconds since the epoch.
    at: i64,
    /// The id of the column.
    col: String,
    /// The name the event recorded for the column.
    name: String,
}

/// A stay of a task in a column, in milliseconds since the epoch.
struct Visit {
    /// The id of the column.
    col: String,
    /// When the stay began, cut to the period.
    start: i64,
    /// When the stay ended.
    end: i64,
    /// Whether the stay is the task's last.
    open: bool,
    /// When the task arrived, before the cut.
    at: i64,
    /// The name the arrival recorded for the column.
    name: String,
}

impl Visit {
    /// Returns the milliseconds the stay lasted.
    #[must_use]
    fn span(&self) -> i64 {
        self.end - self.start
    }

    /// Returns the stay as the report writes it.
    #[must_use]
    fn stay(&self) -> Stay {
        Stay {
            start: stamp(self.start),
            end: stamp(self.end),
            open: self.open,
            ms: self.span(),
        }
    }
}

/// The columns of a board, by id and by every name they ever had.
struct Names<'a> {
    /// The ids of the columns the board has.
    current: HashSet<&'a str>,
    /// The id of the column each name stands for.
    by_name: HashMap<&'a str, &'a str>,
}

impl<'a> Names<'a> {
    /// Returns the names of `columns`: each current name, then each former name no column holds.
    #[must_use]
    fn of(columns: &'a [ColumnRow]) -> Self {
        let mut by_name: HashMap<&str, &str> = columns
            .iter()
            .map(|column| (column.name.as_str(), column.id.as_str()))
            .collect();
        for column in columns {
            for former in &column.former_names {
                by_name.entry(former).or_insert(&column.id);
            }
        }
        Self {
            current: columns.iter().map(|column| column.id.as_str()).collect(),
            by_name,
        }
    }
}

/// Returns the name of the column `event` recorded the task arriving in, or [`None`] for another
/// event.
#[must_use]
pub(crate) fn recorded_destination(event: &TaskEvent) -> Option<&str> {
    match event.kind {
        HistoryKind::Created => event.detail.strip_prefix("Task created in "),
        HistoryKind::Moved => {
            let body = event.detail.strip_prefix("Moved from ")?;
            body.rfind(" to ").map(|at| &body[at + " to ".len()..])
        }
        _ => None,
    }
}

/// Returns the name of the column `event` recorded the task arriving in, preferring a split of
/// the move text that `known` accepts, or [`None`] for another event.
///
/// A column name can hold " to ", so the text splits more than one way. The earliest split whose
/// destination and origin are both known wins, then the earliest whose destination is known, then
/// the last split.
#[must_use]
pub(crate) fn destination(event: &TaskEvent, known: impl Fn(&str) -> bool) -> Option<&str> {
    if event.kind != HistoryKind::Moved {
        return recorded_destination(event);
    }
    let body = event.detail.strip_prefix("Moved from ")?;
    let splits: Vec<(&str, &str)> = body
        .match_indices(" to ")
        .map(|(at, sep)| (&body[..at], &body[at + sep.len()..]))
        .collect();
    splits
        .iter()
        .find(|(origin, dest)| known(dest) && known(origin))
        .or_else(|| splits.iter().find(|(_, dest)| known(dest)))
        .or_else(|| splits.last())
        .map(|&(_, dest)| dest)
}

impl Names<'_> {
    /// Returns the name of the column `event` recorded the task arriving in, preferring the
    /// split that names columns of the board.
    #[must_use]
    fn destination<'e>(&self, event: &'e TaskEvent) -> Option<&'e str> {
        destination(event, |name| self.by_name.contains_key(name))
    }
}

/// Returns the columns `task` arrived in, oldest first, the last of them its current column.
#[must_use]
fn timeline(task: &TaskRow, names: &Names<'_>) -> Vec<Arrival> {
    // List the columns the history says the task arrived in
    let mut arrivals: Vec<Arrival> = task
        .history
        .iter()
        .filter_map(|event| {
            let name = names.destination(event)?;
            let at = parse_ms(&event.created_at)?;
            let col = event
                .column_id
                .as_deref()
                .filter(|id| !id.is_empty())
                .or_else(|| names.by_name.get(name).copied())?;
            Some(Arrival {
                at,
                col: col.to_owned(),
                name: name.to_owned(),
            })
        })
        .collect();
    arrivals.sort_by_key(|arrival| arrival.at);

    // Fall back to the creation when the history names none
    if arrivals.is_empty()
        && let Some(created) = parse_ms(&task.created_at)
    {
        arrivals.push(Arrival {
            at: created,
            col: task.column_id.clone(),
            name: String::new(),
        });
    }

    // Point the last arrival at the task's current column
    if names.current.contains(task.column_id.as_str())
        && let Some(last) = arrivals.last_mut()
    {
        last.col.clone_from(&task.column_id);
    }
    arrivals
}

/// Returns the stays of `task`, cut to start no earlier than `from` and to end no later than
/// `now`, and without the ones that end up empty.
#[must_use]
fn visits(task: &TaskRow, names: &Names<'_>, now: i64, from: Option<i64>) -> Vec<Visit> {
    let arrivals = timeline(task, names);
    let mut out = Vec::new();
    for (position, arrival) in arrivals.iter().enumerate() {
        let next = arrivals.get(position + 1);
        let visit = Visit {
            col: arrival.col.clone(),
            start: from.map_or(arrival.at, |from| arrival.at.max(from)),
            end: next.map_or(now, |next| next.at.min(now)),
            open: next.is_none(),
            at: arrival.at,
            name: arrival.name.clone(),
        };
        if visit.span() > 0 {
            out.push(visit);
        }
    }
    out
}

/// A column no longer on the board that a stay names.
struct Gone {
    /// The column's id.
    id: String,
    /// The newest name a stay recorded for the column.
    name: String,
    /// When that stay's arrival happened.
    at: i64,
}

/// Adds up the time each task of `rows` spent in each column, as `query` asks.
#[must_use]
pub(crate) fn board_table(rows: &ReportRows, query: &TimeQuery) -> TimeInColumn {
    // Index the columns and work out where the period begins
    let names = Names::of(&rows.columns);
    let from = query.days.map(|days| {
        query.now.saturating_sub(
            i64::try_from(days)
                .unwrap_or(i64::MAX)
                .saturating_mul(MS_PER_DAY),
        )
    });

    // Add up the stays of each task that passes the filters
    let mut gone: Vec<Gone> = Vec::new();
    let mut tasks = Vec::new();
    for task in rows.tasks.iter().filter(|task| query.filter.keeps(task)) {
        let mut ms: BTreeMap<String, i64> = BTreeMap::new();
        let mut periods: BTreeMap<String, Vec<Stay>> = BTreeMap::new();
        for visit in visits(task, &names, query.now, from) {
            *ms.entry(visit.col.clone()).or_default() += visit.span();
            periods
                .entry(visit.col.clone())
                .or_default()
                .push(visit.stay());
            if query.columns.is_some() || names.current.contains(visit.col.as_str()) {
                continue;
            }
            match gone.iter_mut().find(|column| column.id == visit.col) {
                None => gone.push(Gone {
                    id: visit.col,
                    name: visit.name,
                    at: visit.at,
                }),
                Some(known) if visit.at >= known.at => {
                    known.name = visit.name;
                    known.at = visit.at;
                }
                Some(_) => {}
            }
        }
        tasks.push(TaskTime {
            id: task.id.clone(),
            name: task.name.clone(),
            ms,
            periods,
        });
    }

    // Name the columns, and keep the tasks that spent time in one of them
    let columns: Vec<BreakdownColumn> = rows
        .columns
        .iter()
        .filter(|column| {
            query
                .columns
                .as_ref()
                .is_none_or(|ids| ids.contains(&column.id))
        })
        .map(|column| BreakdownColumn {
            id: column.id.clone(),
            name: column.name.clone(),
        })
        .chain(gone.into_iter().map(|column| BreakdownColumn {
            id: column.id,
            name: column.name,
        }))
        .collect();
    tasks.retain(|task| {
        columns
            .iter()
            .any(|column| task.ms.contains_key(&column.id))
    });
    TimeInColumn {
        columns,
        rows: tasks,
    }
}

/// Reads the task `query` names on board `board_id` through `account` and adds up what it spent in
/// each column of the board. Returns [`None`] when the query names no task or the board has none
/// by that id.
///
/// # Errors
///
/// Returns the database error as text when a read fails.
pub(crate) fn task_report(
    account: &AccountDb,
    board_id: &str,
    query: &TimeQuery,
) -> Result<Option<TaskTimeInColumn>, String> {
    let Some(task_id) = query.task() else {
        return Ok(None);
    };
    let owned = account.task(task_id).map_err(|e| e.to_string())?;
    if owned.is_none_or(|owned| owned.board_id() != board_id) {
        return Ok(None);
    }
    let columns = account.list_columns(board_id).map_err(|e| e.to_string())?;
    let task = account.board_task(task_id).map_err(|e| e.to_string())?;
    Ok(task.map(|task| task_table(&columns, &task, query)))
}

/// Adds up the time `task` spent in each of `columns`, as of the clock of `query`.
#[must_use]
pub(crate) fn task_table(
    columns: &[ColumnRow],
    task: &TaskRow,
    query: &TimeQuery,
) -> TaskTimeInColumn {
    let visits = visits(task, &Names::of(columns), query.now, None);
    let rows = columns
        .iter()
        .filter_map(|column| {
            let mine: Vec<&Visit> = visits
                .iter()
                .filter(|visit| visit.col == column.id)
                .collect();
            (!mine.is_empty()).then(|| ColumnTime {
                id: column.id.clone(),
                name: column.name.clone(),
                ms: mine.iter().map(|visit| visit.span()).sum(),
                intervals: mine.iter().map(|visit| visit.stay()).collect(),
            })
        })
        .collect();
    TaskTimeInColumn {
        id: task.id.clone(),
        name: task.name.clone(),
        rows,
    }
}
