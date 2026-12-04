use chrono::Utc;
use redb::WriteTransaction;
use uuid::Uuid;

use super::{
    Bound, DASHBOARDS, DASHBOARDS_BY_ACCOUNT, Db, DbContext, DbResult, QuotaExceeded, mmap_get,
    mmap_insert, mmap_remove, read_one, txn_mmap_get, txn_read_one, write_one,
};
use crate::models::DashboardRow;

/// Most dashboards one account may hold.
pub const MAX_DASHBOARDS: usize = 50;

/// Removes dashboard `id` and its index entry, inside an open write transaction, and returns
/// whether it existed.
fn txn_delete_dashboard(txn: &WriteTransaction, id: &str) -> DbResult<bool> {
    let removed = txn
        .open_table(DASHBOARDS)
        .context("Failed to open the dashboards table")?
        .remove(id)
        .context("Failed to remove the dashboard")?
        .map(|guard| serde_json::from_slice::<DashboardRow>(guard.value()))
        .transpose()
        .context("Failed to read the removed dashboard")?;
    let Some(row) = removed else {
        return Ok(false);
    };
    mmap_remove(txn, DASHBOARDS_BY_ACCOUNT, &row.account_id, id)?;
    Ok(true)
}

/// Removes every dashboard of `account`, inside an open write transaction.
pub(crate) fn txn_remove_dashboards_of(txn: &WriteTransaction, account: &str) -> DbResult<()> {
    for id in txn_mmap_get(txn, DASHBOARDS_BY_ACCOUNT, account)? {
        txn_delete_dashboard(txn, &id)?;
    }
    Ok(())
}

impl Db {
    /// Returns dashboard `id` when `account` holds it.
    pub fn dashboard(&self, account: &str, id: &str) -> DbResult<Option<DashboardRow>> {
        let row = read_one::<DashboardRow>(&self.db, DASHBOARDS, id)?;
        Ok(row.filter(|row| row.account_id == account))
    }

    /// Returns the dashboards of `account`, oldest first.
    pub fn list_dashboards(&self, account: &str) -> DbResult<Vec<DashboardRow>> {
        let mut rows = Vec::new();
        for id in mmap_get(&self.db, DASHBOARDS_BY_ACCOUNT, account)? {
            rows.extend(self.dashboard(account, &id)?);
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
        if txn_mmap_get(&txn, DASHBOARDS_BY_ACCOUNT, account)?.len() >= MAX_DASHBOARDS {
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
        };
        write_one(&txn, DASHBOARDS, &row.id, &row)?;
        mmap_insert(&txn, DASHBOARDS_BY_ACCOUNT, account, &row.id)?;
        txn.commit().context("Failed to commit the new dashboard")?;
        Ok(row)
    }

    /// Renames dashboard `id` and returns it as stored, or [`None`] when it is gone.
    pub fn rename_dashboard(&self, id: &str, name: &str) -> DbResult<Option<DashboardRow>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the dashboard write")?;
        let Some(mut row) = txn_read_one::<DashboardRow>(&txn, DASHBOARDS, id)? else {
            return Ok(None);
        };
        row.name = name.to_string();
        write_one(&txn, DASHBOARDS, id, &row)?;
        txn.commit()
            .context("Failed to commit the dashboard rename")?;
        Ok(Some(row))
    }

    /// Deletes dashboard `id` and returns whether it existed.
    pub fn delete_dashboard(&self, id: &str) -> DbResult<bool> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin the dashboard write")?;
        let removed = txn_delete_dashboard(&txn, id)?;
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
