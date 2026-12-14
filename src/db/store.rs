use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use redb::{
    CompactionError, Database, Key, MultimapTable, MultimapTableDefinition, MultimapTableHandle,
    ReadTransaction, ReadableDatabase, StorageError, Table, TableDefinition, TableError,
    TableHandle, TransactionError, UntypedTableHandle, Value, WriteTransaction,
};
use tokio::sync::watch;

use super::events::txn_take_wakeups;
use super::{DbContext, DbResult};

/// The redb database, which wakes the waiters on a board's events when a commit wrote some.
#[derive(Debug)]
pub struct Store {
    /// The database every read and write goes through.
    database: Database,
    /// The waiters on each board's events, by board id.
    feeds: Mutex<HashMap<String, watch::Sender<()>>>,
    /// The close flag, declared last so it drops after the database finished closing.
    closed: CloseSignal,
}

/// The flag a [`Store`] sets once it has dropped every field before this one.
#[derive(Debug, Default)]
struct CloseSignal(Arc<CloseState>);

/// The flag and the condition variable that wakes those waiting for it.
#[derive(Debug, Default)]
struct CloseState {
    /// True once the store is gone.
    closed: Mutex<bool>,
    /// The condition variable that wakes every waiter when the flag is set.
    changed: Condvar,
}

impl Drop for CloseSignal {
    fn drop(&mut self) {
        *self.0.closed.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.0.changed.notify_all();
    }
}

/// A view of a [`Store`]'s close signal that does not keep the store open.
#[derive(Clone, Debug)]
pub struct CloseWatch(Arc<CloseState>);

impl CloseWatch {
    /// Waits up to `bound` for the store to finish dropping and returns whether it did.
    #[must_use]
    pub fn wait_closed(&self, bound: Duration) -> bool {
        let closed = self.0.closed.lock().unwrap_or_else(PoisonError::into_inner);
        let (closed, _) = self
            .0
            .changed
            .wait_timeout_while(closed, bound, |closed| !*closed)
            .unwrap_or_else(PoisonError::into_inner);
        *closed
    }
}

impl Store {
    /// Returns the store around `database`.
    #[must_use]
    pub fn new(database: Database) -> Self {
        Self {
            database,
            feeds: Mutex::default(),
            closed: CloseSignal::default(),
        }
    }

    /// Returns a watch on the store's close signal.
    #[must_use]
    pub fn close_watch(&self) -> CloseWatch {
        CloseWatch(Arc::clone(&self.closed.0))
    }

    /// Begins a read transaction.
    pub fn begin_read(&self) -> Result<ReadTransaction, TransactionError> {
        self.database.begin_read()
    }

    /// Begins the write transaction, waiting for the one that may be open.
    pub fn begin_write(&self) -> Result<WriteTxn<'_>, TransactionError> {
        Ok(WriteTxn {
            txn: self.database.begin_write()?,
            store: self,
        })
    }

    /// Gives the free pages of the database file back to the file system.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be compacted.
    pub fn compact(&mut self) -> Result<bool, CompactionError> {
        self.database.compact()
    }

    /// Returns a receiver that sees every commit that wrote events of `board` from now on, and
    /// forgets the feeds nobody waits on.
    #[must_use]
    pub fn board_feed(&self, board: &str) -> watch::Receiver<()> {
        let mut feeds = self.feeds.lock().unwrap_or_else(PoisonError::into_inner);
        feeds.retain(|_, feed| feed.receiver_count() > 0);
        feeds
            .entry(board.to_string())
            .or_insert_with(|| watch::channel(()).0)
            .subscribe()
    }

    /// Wakes the waiters on the events of `boards`.
    fn wake(&self, boards: &[String]) {
        let feeds = self.feeds.lock().unwrap_or_else(PoisonError::into_inner);
        for feed in boards.iter().filter_map(|board| feeds.get(board)) {
            feed.send_replace(());
        }
    }
}

/// A write transaction of a [`Store`], whose commit wakes the waiters on the events it wrote.
pub struct WriteTxn<'a> {
    /// The transaction every write goes through.
    txn: WriteTransaction,
    /// The store whose waiters the commit wakes.
    store: &'a Store,
}

impl fmt::Debug for WriteTxn<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WriteTxn").finish_non_exhaustive()
    }
}

impl WriteTxn<'_> {
    /// Opens a table of the transaction.
    ///
    /// # Errors
    ///
    /// Returns an error when the table cannot be opened.
    pub fn open_table<K: Key + 'static, V: Value + 'static>(
        &self,
        definition: TableDefinition<'_, K, V>,
    ) -> Result<Table<'_, K, V>, TableError> {
        self.txn.open_table(definition)
    }

    /// Opens a multimap table of the transaction.
    ///
    /// # Errors
    ///
    /// Returns an error when the table cannot be opened.
    pub fn open_multimap_table<K: Key + 'static, V: Key + 'static>(
        &self,
        definition: MultimapTableDefinition<'_, K, V>,
    ) -> Result<MultimapTable<'_, K, V>, TableError> {
        self.txn.open_multimap_table(definition)
    }

    /// Deletes a table and returns whether it existed.
    ///
    /// # Errors
    ///
    /// Returns an error when the table cannot be deleted.
    pub fn delete_table(&self, table: impl TableHandle) -> Result<bool, TableError> {
        self.txn.delete_table(table)
    }

    /// Deletes a multimap table and returns whether it existed.
    ///
    /// # Errors
    ///
    /// Returns an error when the table cannot be deleted.
    pub fn delete_multimap_table(
        &self,
        table: impl MultimapTableHandle,
    ) -> Result<bool, TableError> {
        self.txn.delete_multimap_table(table)
    }

    /// Lists the tables of the transaction.
    ///
    /// # Errors
    ///
    /// Returns an error when the table list cannot be read.
    pub fn list_tables(
        &self,
    ) -> Result<impl Iterator<Item = UntypedTableHandle> + '_, StorageError> {
        self.txn.list_tables()
    }

    /// Commits the transaction, then wakes the waiters on the events it wrote.
    pub fn commit(self) -> DbResult<()> {
        let boards = txn_take_wakeups(&self).context("Failed to take the board wakeups")?;
        self.txn
            .commit()
            .context("Failed to commit the transaction")?;
        if !boards.is_empty() {
            self.store.wake(&boards);
        }
        Ok(())
    }

    /// Aborts the transaction, leaving every waiter asleep.
    pub fn abort(self) -> Result<(), StorageError> {
        self.txn.abort()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_txn_should_open_a_table_and_read_back_its_committed_row() {
        const ROWS: TableDefinition<'_, &str, &str> = TableDefinition::new("rows");
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Store::new(Database::create(dir.path().join("pomb.redb")).expect("create"));

        // Write a row through the wrapper
        let txn = store.begin_write().expect("begin write");
        txn.open_table(ROWS)
            .expect("open table")
            .insert("key", "value")
            .expect("insert");

        // Commit it
        txn.commit().expect("commit");

        // Read the row back through a read transaction
        let read = store.begin_read().expect("begin read");
        let table = read.open_table(ROWS).expect("open table");
        let row = table.get("key").expect("get").expect("row");
        assert_eq!(row.value(), "value");
    }

    #[test]
    fn close_watch_should_report_closed_after_the_file_is_released() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("pomb.redb");
        let store = Store::new(Database::create(&path).expect("create"));
        let watch = store.close_watch();
        assert!(!watch.wait_closed(Duration::ZERO));
        let dropper = std::thread::spawn(move || drop(store));
        assert!(watch.wait_closed(Duration::from_secs(5)));
        assert!(redb::ReadOnlyDatabase::open(&path).is_ok());
        dropper.join().expect("dropper thread");
    }
}
