use std::collections::{HashMap, HashSet};

use super::time_in_column::destination;
use super::{ReportRows, parse_ms};
use crate::models::{TaskEvent, TaskRow};

/// A task's arrival in a band.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Step {
    /// When the task arrived, in milliseconds since the epoch.
    pub(crate) at: i64,
    /// The key of the band.
    pub(crate) col: String,
}

/// The bands of a board, which grow as history names columns nothing else knows.
///
/// A band is a column keyed by its id. An event that carries a column id joins that column's band
/// even after the column is deleted, and a deleted column's band takes the newest name recorded for
/// its id. History that names a column only resolves through the current names, then the former
/// names, then the names recorded for deleted columns, and otherwise gets a band of its own.
#[derive(Debug)]
pub(crate) struct Bands {
    /// The name of each band by key.
    label: HashMap<String, String>,
    /// The ids of the columns the board has.
    current: HashSet<String>,
    /// The key of the band each name stands for.
    by_name: HashMap<String, String>,
}

impl Bands {
    /// Returns the bands of `rows`: the board's columns, then the deleted columns its tasks'
    /// history names by id.
    #[must_use]
    pub(crate) fn lookup(rows: &ReportRows) -> Self {
        // Index the board's columns by id and by name, then by each former name nobody holds
        let mut label = HashMap::new();
        let mut current = HashSet::new();
        let mut by_name = HashMap::new();
        for column in &rows.columns {
            label.insert(column.id.clone(), column.name.clone());
            current.insert(column.id.clone());
            by_name.insert(column.name.clone(), column.id.clone());
        }
        for column in &rows.columns {
            for former in &column.former_names {
                by_name
                    .entry(former.clone())
                    .or_insert_with(|| column.id.clone());
            }
        }

        // Follow each deleted column through the names its events recorded
        let mut newest: HashMap<&str, (i64, &str)> = HashMap::new();
        for event in rows.tasks.iter().flat_map(|task| &task.history) {
            let Some(id) = event.column_id.as_deref().filter(|id| !id.is_empty()) else {
                continue;
            };
            let Some(name) = destination(event, |name| by_name.contains_key(name)) else {
                continue;
            };
            let Some(at) = parse_ms(&event.created_at) else {
                continue;
            };
            if current.contains(id) {
                continue;
            }
            if newest.get(id).is_none_or(|&(seen, _)| at >= seen) {
                newest.insert(id, (at, name));
            }
            by_name
                .entry(name.to_owned())
                .or_insert_with(|| id.to_owned());
        }
        for (id, (_, name)) in newest {
            label.insert(id.to_owned(), name.to_owned());
        }
        Self {
            label,
            current,
            by_name,
        }
    }

    /// Returns whether `key` is a column the board has.
    #[must_use]
    pub(crate) fn is_current(&self, key: &str) -> bool {
        self.current.contains(key)
    }

    /// Returns the name of band `key`, or [`None`] for a key no band has.
    #[must_use]
    pub(crate) fn label_of(&self, key: &str) -> Option<&str> {
        self.label.get(key).map(String::as_str)
    }

    /// Returns the key of the band `event` put the task in, or [`None`] for an event that put it
    /// in none.
    pub(crate) fn event_key(&mut self, event: &TaskEvent) -> Option<String> {
        let name = destination(event, |name| self.by_name.contains_key(name))?;
        if let Some(id) = event.column_id.as_deref().filter(|id| !id.is_empty())
            && self.label.contains_key(id)
        {
            return Some(id.to_owned());
        }
        if let Some(key) = self.by_name.get(name) {
            return Some(key.clone());
        }
        let key = format!("name:{name}");
        self.label.insert(key.clone(), name.to_owned());
        Some(key)
    }

    /// Returns the bands `task` sat in, oldest first. A task with no usable event sits in its
    /// current column from its creation, and the last band is always the current column.
    pub(crate) fn timeline(&mut self, task: &TaskRow) -> Vec<Step> {
        // List the arrivals the history records
        let mut steps = Vec::new();
        for event in &task.history {
            let Some(at) = parse_ms(&event.created_at) else {
                continue;
            };
            if let Some(col) = self.event_key(event) {
                steps.push(Step { at, col });
            }
        }
        steps.sort_by_key(|step| step.at);

        // Fall back to the creation, and end in the column the task is in
        let home = self
            .is_current(&task.column_id)
            .then(|| task.column_id.clone());
        if steps.is_empty()
            && let (Some(at), Some(col)) = (parse_ms(&task.created_at), home.clone())
        {
            steps.push(Step { at, col });
        }
        if let (Some(col), Some(last)) = (home, steps.last_mut()) {
            last.col = col;
        }
        steps
    }
}
