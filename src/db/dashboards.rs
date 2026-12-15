use chrono::Utc;
use uuid::Uuid;

use super::usage::{OverQuota, txn_remove_owned, txn_store_owned};
use super::{
    Bound, DASHBOARDS, DASHBOARDS_BY_ACCOUNT, Db, DbContext, DbResult, QuotaExceeded, WriteTxn,
    mmap_get, mmap_insert, mmap_remove, read_one, txn_mmap_get, txn_read_one,
};
use crate::models::{DashboardRow, DashboardWidget, WidgetData, WidgetDisplay, WidgetFilter};

/// Most dashboards one account may hold.
pub const MAX_DASHBOARDS: usize = 50;

/// What adding a widget to a dashboard came to.
#[derive(Debug, PartialEq, Eq)]
pub enum WidgetAdded {
    /// The widget as stored.
    Added(Box<DashboardWidget>),
    /// When the dashboard holds [`DashboardRow::MAX_WIDGETS`] already.
    Full,
    /// When the dashboard was deleted meanwhile.
    Gone,
}

/// What putting the widgets of a dashboard in a new order came to.
#[derive(Debug, PartialEq, Eq)]
pub enum WidgetsReordered {
    /// The widgets now flow in the given order.
    Reordered,
    /// When the list misses a widget, repeats one or names a widget the dashboard lacks.
    Mismatch,
    /// When the dashboard was deleted meanwhile.
    Gone,
}

/// A widget to add to a dashboard, already trimmed and checked.
#[derive(Clone, Debug)]
pub struct NewWidget {
    /// The name.
    pub name: String,
    /// How many rows tall.
    pub rows: u8,
    /// How many columns wide.
    pub cols: u8,
    /// What the widget shows.
    pub data: WidgetData,
}

/// The fields of a widget a change sets, and the ones it leaves alone.
#[derive(Clone, Debug, Default)]
pub struct WidgetEdit {
    /// The new name, already trimmed and checked.
    pub name: Option<String>,
    /// The new height, already checked.
    pub rows: Option<u8>,
    /// The new width, already checked.
    pub cols: Option<u8>,
    /// The new markdown text, already checked, which a board widget ignores.
    pub text: Option<String>,
    /// The new description, already checked, which a markdown widget ignores.
    pub description: Option<String>,
    /// The new columns, already checked, which a markdown widget ignores.
    pub column_ids: Option<Vec<String>>,
    /// The new swimlane, already checked, which a markdown widget ignores.
    pub swimlane_id: Option<String>,
    /// The new filter, already checked, which a markdown widget ignores.
    pub filter: Option<WidgetFilter>,
    /// The new display, already checked, which a markdown widget ignores.
    pub display: Option<WidgetDisplay>,
}

/// Removes dashboard `id` and its index entry, inside an open write transaction, and returns
/// whether it existed.
fn txn_delete_dashboard(txn: &WriteTxn<'_>, id: &str) -> DbResult<bool> {
    let removed = txn_remove_owned::<DashboardRow>(txn, DASHBOARDS, id)
        .context("Failed to remove the dashboard")?;
    let Some(row) = removed else {
        return Ok(false);
    };
    mmap_remove(txn, DASHBOARDS_BY_ACCOUNT, &row.account_id, id)
        .context("Failed to drop the dashboard from its account index")?;
    Ok(true)
}

/// Removes every dashboard of `account`, inside an open write transaction.
pub(crate) fn txn_remove_dashboards_of(txn: &WriteTxn<'_>, account: &str) -> DbResult<()> {
    for id in txn_mmap_get(txn, DASHBOARDS_BY_ACCOUNT, account)
        .context("Failed to list the dashboards to remove")?
    {
        txn_delete_dashboard(txn, &id).context("Failed to remove an account's dashboard")?;
    }
    Ok(())
}

impl Db {
    /// Returns dashboard `id` when `account` holds it.
    pub fn dashboard(&self, account: &str, id: &str) -> DbResult<Option<DashboardRow>> {
        let row = read_one::<DashboardRow>(&self.db, DASHBOARDS, id)
            .context("Failed to read the dashboard row")?;
        Ok(row.filter(|row| row.account_id == account))
    }

    /// Returns the dashboards of `account`, oldest first.
    pub fn list_dashboards(&self, account: &str) -> DbResult<Vec<DashboardRow>> {
        let mut rows = Vec::new();
        for id in mmap_get(&self.db, DASHBOARDS_BY_ACCOUNT, account)
            .context("Failed to read the account's dashboard index")?
        {
            rows.extend(
                self.dashboard(account, &id)
                    .context("Failed to load a listed dashboard")?,
            );
        }
        rows.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
        Ok(rows)
    }

    /// Stores a new dashboard of `account` named `name`, and refuses it with [`QuotaExceeded`]
    /// when the account holds [`MAX_DASHBOARDS`] already.
    pub fn create_dashboard(&self, account: &str, name: &str) -> DbResult<DashboardRow> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the dashboard write")?;
        let held = txn_mmap_get(&txn, DASHBOARDS_BY_ACCOUNT, account)
            .context("Failed to count the account's dashboards")?;
        if held.len() >= MAX_DASHBOARDS {
            return Err(Box::new(QuotaExceeded {
                bound: Bound::Dashboards,
                limit: MAX_DASHBOARDS as u64,
            }));
        }
        let row = DashboardRow {
            id: Uuid::new_v4().to_string(),
            account_id: account.to_string(),
            name: name.to_string(),
            created_at: Utc::now().timestamp(),
            widgets: Vec::new(),
        };
        txn_store_owned(&txn, DASHBOARDS, &row.id, &row, OverQuota::Refuse)
            .context("Failed to store the new dashboard")?;
        mmap_insert(&txn, DASHBOARDS_BY_ACCOUNT, account, &row.id)
            .context("Failed to index the new dashboard")?;
        txn.commit().context("Failed to commit the new dashboard")?;
        Ok(row)
    }

    /// Renames dashboard `id` and returns it as stored, or [`None`] when it is gone.
    pub fn rename_dashboard(&self, id: &str, name: &str) -> DbResult<Option<DashboardRow>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the dashboard write")?;
        let Some(mut row) = txn_read_one::<DashboardRow>(&txn, DASHBOARDS, id)
            .context("Failed to read the dashboard")?
        else {
            return Ok(None);
        };
        row.name = name.to_string();
        txn_store_owned(&txn, DASHBOARDS, id, &row, OverQuota::Refuse)
            .context("Failed to store the renamed dashboard")?;
        txn.commit()
            .context("Failed to commit the dashboard rename")?;
        Ok(Some(row))
    }

    /// Adds a widget to dashboard `id` at the next position, with a fresh id, in one write.
    pub fn add_widget(&self, id: &str, new: NewWidget) -> DbResult<WidgetAdded> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the widget write")?;
        let Some(mut row) = txn_read_one::<DashboardRow>(&txn, DASHBOARDS, id)
            .context("Failed to read the dashboard")?
        else {
            return Ok(WidgetAdded::Gone);
        };
        if row.widgets.len() >= DashboardRow::MAX_WIDGETS {
            return Ok(WidgetAdded::Full);
        }
        let widget = DashboardWidget {
            id: Uuid::new_v4().to_string(),
            name: new.name,
            position: row
                .widgets
                .iter()
                .map(|widget| widget.position + 1)
                .max()
                .unwrap_or(0),
            rows: new.rows,
            cols: new.cols,
            data: new.data,
        };
        row.widgets.push(widget.clone());
        txn_store_owned(&txn, DASHBOARDS, id, &row, OverQuota::Refuse)
            .context("Failed to store the new widget")?;
        txn.commit().context("Failed to commit the new widget")?;
        Ok(WidgetAdded::Added(Box::new(widget)))
    }

    /// Applies `edit` to widget `widget_id` of dashboard `id` and returns it as stored, or
    /// [`None`] when the dashboard or the widget is gone.
    pub fn update_widget(
        &self,
        id: &str,
        widget_id: &str,
        edit: WidgetEdit,
    ) -> DbResult<Option<DashboardWidget>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the widget write")?;
        let Some(mut row) = txn_read_one::<DashboardRow>(&txn, DASHBOARDS, id)
            .context("Failed to read the dashboard")?
        else {
            return Ok(None);
        };
        let Some(widget) = row.widgets.iter_mut().find(|widget| widget.id == widget_id) else {
            return Ok(None);
        };
        if let Some(name) = edit.name {
            widget.name = name;
        }
        if let Some(rows) = edit.rows {
            widget.rows = rows;
        }
        if let Some(cols) = edit.cols {
            widget.cols = cols;
        }
        if let (Some(text), WidgetData::Markdown { text: stored }) = (edit.text, &mut widget.data) {
            *stored = text;
        }
        if let WidgetData::Board(board) = &mut widget.data {
            if let Some(description) = edit.description {
                board.description = description;
            }
            if let Some(column_ids) = edit.column_ids {
                board.column_ids = column_ids;
            }
            if let Some(swimlane_id) = edit.swimlane_id {
                board.swimlane_id = swimlane_id;
            }
            if let Some(filter) = edit.filter {
                board.filter = filter;
            }
            if let Some(display) = edit.display {
                board.display = display;
            }
            let shown = &board.column_ids;
            board.display.columns.retain(|id, _| shown.contains(id));
        }
        let updated = widget.clone();
        txn_store_owned(&txn, DASHBOARDS, id, &row, OverQuota::Refuse)
            .context("Failed to store the changed widget")?;
        txn.commit().context("Failed to commit the widget change")?;
        Ok(Some(updated))
    }

    /// Removes widget `widget_id` from dashboard `id`, closes the gap in the positions, and
    /// returns whether the widget existed.
    pub fn delete_widget(&self, id: &str, widget_id: &str) -> DbResult<bool> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the widget write")?;
        let Some(mut row) = txn_read_one::<DashboardRow>(&txn, DASHBOARDS, id)
            .context("Failed to read the dashboard")?
        else {
            return Ok(false);
        };
        let Some(index) = row.widgets.iter().position(|widget| widget.id == widget_id) else {
            return Ok(false);
        };
        row.widgets.remove(index);
        for (widget, position) in row.widgets.iter_mut().zip(0..) {
            widget.position = position;
        }
        txn_store_owned(&txn, DASHBOARDS, id, &row, OverQuota::Allow)
            .context("Failed to store the dashboard without the widget")?;
        txn.commit().context("Failed to commit the widget delete")?;
        Ok(true)
    }

    /// Puts the widgets of dashboard `id` in the order of `order`, which must name each of them
    /// once, and renumbers their positions from 0, in one write.
    pub fn reorder_widgets(&self, id: &str, order: &[String]) -> DbResult<WidgetsReordered> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the widget write")?;
        let Some(mut row) = txn_read_one::<DashboardRow>(&txn, DASHBOARDS, id)
            .context("Failed to read the dashboard")?
        else {
            return Ok(WidgetsReordered::Gone);
        };
        let mut left = std::mem::take(&mut row.widgets);
        let mut ordered = Vec::with_capacity(order.len());
        for widget_id in order {
            let Some(index) = left.iter().position(|widget| &widget.id == widget_id) else {
                return Ok(WidgetsReordered::Mismatch);
            };
            ordered.push(left.remove(index));
        }
        if !left.is_empty() {
            return Ok(WidgetsReordered::Mismatch);
        }
        for (widget, position) in ordered.iter_mut().zip(0..) {
            widget.position = position;
        }
        row.widgets = ordered;
        txn_store_owned(&txn, DASHBOARDS, id, &row, OverQuota::Allow)
            .context("Failed to store the reordered widgets")?;
        txn.commit().context("Failed to commit the widget order")?;
        Ok(WidgetsReordered::Reordered)
    }

    /// Deletes dashboard `id` and returns whether it existed.
    pub fn delete_dashboard(&self, id: &str) -> DbResult<bool> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the dashboard write")?;
        let removed = txn_delete_dashboard(&txn, id)
            .context("Failed to delete the dashboard and its index entry")?;
        txn.commit()
            .context("Failed to commit the dashboard delete")?;
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleting_an_account_should_remove_its_dashboards() {
        // Two accounts, each holding a dashboard
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("dashboards.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        db.create_user("admin").expect("admin");
        let leaving = db.create_user("leaving").expect("leaving");
        let staying = db.create_user("staying").expect("staying");
        let gone = db
            .create_dashboard(leaving.as_str(), "Mine")
            .expect("dashboard");
        let kept = db
            .create_dashboard(staying.as_str(), "Theirs")
            .expect("dashboard");

        // Delete one account
        db.delete_member(leaving.as_str()).expect("delete");

        // Its dashboards and index entry are gone and the other account's stay
        assert!(
            db.list_dashboards(leaving.as_str())
                .expect("list")
                .is_empty()
        );
        assert!(
            db.dashboard(leaving.as_str(), &gone.id)
                .expect("read")
                .is_none()
        );
        assert_eq!(db.list_dashboards(staying.as_str()).expect("list"), [kept]);
    }
}
