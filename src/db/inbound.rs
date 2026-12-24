use std::error::Error;
use std::fmt::{self, Write as _};

use chrono::Utc;
use rand::{RngCore, thread_rng};
use uuid::Uuid;

use super::usage::{OverQuota, txn_remove_owned, txn_store_owned};
use super::{
    Bound, COLUMNS, Db, DbContext, DbResult, INBOUND_ADDRESSES, INBOUND_BY_BOARD, INBOUND_BY_HASH,
    MAX_INBOUND_PER_BOARD, QuotaExceeded, TASK_COLORS, WriteTxn, mmap_get, mmap_insert,
    mmap_remove, read_in, read_one, txn_mmap_get, txn_read_one, txn_refuse_stranded_board,
};
use crate::auth::{constant_time_eq, hash_inbound_address};
use crate::models::{ColorRow, ColumnRow, InboundAddressRow};

/// Bytes of randomness in an inbound address's secret.
const SECRET_BYTES: usize = 32;

/// Most characters in an address prefix.
pub const MAX_PREFIX_CHARS: usize = 32;

/// An inbound address to store, before it has an id, a secret or a creation time.
#[derive(Clone, Debug)]
pub struct NewInbound {
    /// The board the address belongs to.
    pub board_id: String,
    /// The name the settings show.
    pub name: String,
    /// The prefix that starts the address, or empty for none.
    pub prefix: String,
    /// The column a task made from mail lands in.
    pub column_id: String,
}

/// An inbound address as stored, with the address itself, which no read returns again.
#[derive(Clone)]
pub struct IssuedInbound {
    /// The stored row, holding only the hash of the address.
    pub row: InboundAddressRow,
    /// The address, shown once.
    pub address: String,
}

impl fmt::Debug for IssuedInbound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IssuedInbound")
            .field("row", &self.row)
            .field("address", &"<redacted>")
            .finish()
    }
}

/// The presets a task made from mail gets, which replace the ones an address holds.
#[derive(Clone, Debug)]
pub struct InboundPresets {
    /// The board color, or none for the board default.
    pub color_id: Option<String>,
    /// The labels to add.
    pub labels: Vec<String>,
    /// The names of the subtasks to add.
    pub subtasks: Vec<String>,
    /// Whether the task names its sender.
    pub add_sender: bool,
    /// The file name patterns an attachment must match, or empty to take every one.
    pub attachment_allow: Vec<String>,
    /// The file name patterns that leave an attachment out.
    pub attachment_deny: Vec<String>,
    /// Whether the text made from an HTML body keeps its line breaks.
    pub html_line_breaks: bool,
    /// Whether the text made from the HTML body is preferred over the text body.
    pub html_over_text: bool,
}

/// Refusal of an inbound address whose column is not on its board.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct InboundColumnMissing;

impl fmt::Display for InboundColumnMissing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("column_id is not a column of this board")
    }
}

impl Error for InboundColumnMissing {}

/// Refusal of inbound presets whose color is not on the address's board.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct InboundColorMissing;

impl fmt::Display for InboundColorMissing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("unknown color")
    }
}

impl Error for InboundColorMissing {}

/// Refuses a column that is not on board `board_id`, read inside an open write transaction.
fn txn_check_column(txn: &WriteTxn<'_>, board_id: &str, column_id: &str) -> DbResult<()> {
    match txn_read_one::<ColumnRow>(txn, COLUMNS, column_id)
        .context("Failed to read the column row")?
    {
        Some(column) if column.board_id == board_id => Ok(()),
        _ => Err(Box::new(InboundColumnMissing)),
    }
}

/// Returns a fresh address made of `prefix` and a random secret.
fn new_address(prefix: &str) -> String {
    let mut raw = [0u8; SECRET_BYTES];
    thread_rng().fill_bytes(&mut raw);
    let mut address = String::new();
    if !prefix.is_empty() {
        address.push_str(prefix);
        address.push('-');
    }
    for byte in raw {
        let _ = write!(address, "{byte:02x}");
    }
    address
}

/// Removes inbound address `id` and its hash entry without counting the freed bytes, inside an
/// open write transaction, for the removal of a whole board that counts them once.
pub(crate) fn txn_drop_inbound(txn: &WriteTxn<'_>, id: &str) -> DbResult<()> {
    if let Some(row) = txn_read_one::<InboundAddressRow>(txn, INBOUND_ADDRESSES, id)
        .context("Failed to read the inbound address")?
    {
        txn.open_table(INBOUND_BY_HASH)
            .context("Failed to open the inbound hash table")?
            .remove(row.token_hash.as_str())
            .context("Failed to remove the inbound hash row")?;
    }
    txn.open_table(INBOUND_ADDRESSES)
        .context("Failed to open the inbound addresses table")?
        .remove(id)
        .context("Failed to remove the inbound address row")?;
    Ok(())
}

/// Removes inbound address `id`, its hash entry and its stored bytes, inside an open write
/// transaction.
pub(crate) fn txn_remove_inbound(txn: &WriteTxn<'_>, id: &str) -> DbResult<()> {
    if let Some(row) = txn_remove_owned::<InboundAddressRow>(txn, INBOUND_ADDRESSES, id)
        .context("Failed to remove the inbound address row")?
    {
        txn.open_table(INBOUND_BY_HASH)
            .context("Failed to open the inbound hash table")?
            .remove(row.token_hash.as_str())
            .context("Failed to remove the inbound hash row")?;
    }
    Ok(())
}

impl Db {
    /// Returns inbound address `id`.
    pub fn inbound_address(&self, id: &str) -> DbResult<Option<InboundAddressRow>> {
        read_one(&self.db, INBOUND_ADDRESSES, id)
    }

    /// Returns a board's inbound addresses, oldest first.
    pub fn list_inbound(&self, board_id: &str) -> DbResult<Vec<InboundAddressRow>> {
        let mut rows = Vec::new();
        for id in mmap_get(&self.db, INBOUND_BY_BOARD, board_id)
            .context("Failed to read the board's inbound address ids")?
        {
            rows.extend(
                self.inbound_address(&id)
                    .context("Failed to read the inbound address")?,
            );
        }
        rows.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(rows)
    }

    /// Stores a new inbound address on its board and returns it with the address, refusing it
    /// with [`QuotaExceeded`] while the board holds [`MAX_INBOUND_PER_BOARD`].
    pub fn create_inbound(&self, new: NewInbound) -> DbResult<IssuedInbound> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        txn_refuse_stranded_board(&txn, &new.board_id)
            .context_with_cause("Failed to check that the board is not stranded")?;
        let held = txn_mmap_get(&txn, INBOUND_BY_BOARD, &new.board_id)
            .context("Failed to read the board's inbound address ids")?
            .len();
        if held >= MAX_INBOUND_PER_BOARD {
            return Err(Box::new(QuotaExceeded {
                bound: Bound::InboundPerBoard,
                limit: MAX_INBOUND_PER_BOARD as u64,
            }));
        }
        txn_check_column(&txn, &new.board_id, &new.column_id)
            .context("Failed to check the inbound address's column")?;
        let address = new_address(&new.prefix);
        let row = InboundAddressRow {
            id: Uuid::new_v4().to_string(),
            board_id: new.board_id,
            name: new.name,
            prefix: new.prefix,
            column_id: new.column_id,
            token_hash: hash_inbound_address(&address),
            created_at: Utc::now().to_rfc3339(),
            color_id: None,
            labels: Vec::new(),
            subtasks: Vec::new(),
            add_sender: false,
            attachment_allow: Vec::new(),
            attachment_deny: Vec::new(),
            html_line_breaks: false,
            html_over_text: false,
        };
        txn_store_owned(&txn, INBOUND_ADDRESSES, &row.id, &row, OverQuota::Refuse)
            .context_with_cause("Failed to store the inbound address")?;
        txn.open_table(INBOUND_BY_HASH)
            .context("Failed to open the inbound hash table")?
            .insert(row.token_hash.as_str(), row.id.as_str())
            .context("Failed to write the inbound hash row")?;
        mmap_insert(&txn, INBOUND_BY_BOARD, &row.board_id, &row.id)
            .context("Failed to write the board's inbound address row")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(IssuedInbound { row, address })
    }

    /// Gives inbound address `id` a new secret, so the old address stops working at once, and
    /// returns it, or [`None`] when it is unknown.
    pub fn rotate_inbound(&self, id: &str) -> DbResult<Option<IssuedInbound>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let held = txn_read_one::<InboundAddressRow>(&txn, INBOUND_ADDRESSES, id)
            .context("Failed to read the inbound address")?;
        let Some(mut row) = held else {
            return Ok(None);
        };
        txn_refuse_stranded_board(&txn, &row.board_id)
            .context_with_cause("Failed to check that the board is not stranded")?;
        let address = new_address(&row.prefix);
        txn.open_table(INBOUND_BY_HASH)
            .context("Failed to open the inbound hash table")?
            .remove(row.token_hash.as_str())
            .context("Failed to remove the inbound hash row")?;
        row.token_hash = hash_inbound_address(&address);
        txn_store_owned(&txn, INBOUND_ADDRESSES, id, &row, OverQuota::Allow)
            .context("Failed to write the inbound address row")?;
        txn.open_table(INBOUND_BY_HASH)
            .context("Failed to open the inbound hash table")?
            .insert(row.token_hash.as_str(), id)
            .context("Failed to write the inbound hash row")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(Some(IssuedInbound { row, address }))
    }

    /// Replaces the presets of inbound address `id` and returns it, or [`None`] when it is
    /// unknown.
    pub fn set_inbound_presets(
        &self,
        id: &str,
        presets: InboundPresets,
    ) -> DbResult<Option<InboundAddressRow>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let held = txn_read_one::<InboundAddressRow>(&txn, INBOUND_ADDRESSES, id)
            .context("Failed to read the inbound address")?;
        let Some(mut row) = held else {
            return Ok(None);
        };
        txn_refuse_stranded_board(&txn, &row.board_id)
            .context_with_cause("Failed to check the inbound address's board")?;
        if let Some(color_id) = &presets.color_id {
            let color = txn_read_one::<ColorRow>(&txn, TASK_COLORS, color_id)
                .context("Failed to read the preset color")?;
            match color {
                Some(color) if color.board_id == row.board_id => {}
                _ => return Err(Box::new(InboundColorMissing)),
            }
        }
        row.color_id = presets.color_id;
        row.labels = presets.labels;
        row.subtasks = presets.subtasks;
        row.add_sender = presets.add_sender;
        row.attachment_allow = presets.attachment_allow;
        row.attachment_deny = presets.attachment_deny;
        row.html_line_breaks = presets.html_line_breaks;
        row.html_over_text = presets.html_over_text;
        txn_store_owned(&txn, INBOUND_ADDRESSES, id, &row, OverQuota::Refuse)
            .context_with_cause("Failed to store the inbound presets")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(Some(row))
    }

    /// Deletes inbound address `id`. Returns `false` when it is unknown.
    pub fn delete_inbound(&self, id: &str) -> DbResult<bool> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let held = txn_read_one::<InboundAddressRow>(&txn, INBOUND_ADDRESSES, id)
            .context("Failed to read the inbound address")?;
        let Some(row) = held else {
            return Ok(false);
        };
        txn_remove_inbound(&txn, id).context("Failed to remove the inbound address")?;
        mmap_remove(&txn, INBOUND_BY_BOARD, &row.board_id, id)
            .context("Failed to remove the board's inbound address row")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(true)
    }

    /// Returns the inbound address that `address` names, found by its hash and then confirmed
    /// against the stored hash in constant time.
    pub fn inbound_by_address(&self, address: &str) -> DbResult<Option<InboundAddressRow>> {
        let hash = hash_inbound_address(address);
        let txn = self.read().context("Failed to begin a read transaction")?;
        let Some(id) = txn
            .open_table(INBOUND_BY_HASH)
            .context("Failed to open the inbound hash table")?
            .get(hash.as_str())
            .context("Failed to read the inbound hash row")?
            .map(|guard| guard.value().to_string())
        else {
            return Ok(None);
        };
        let found = read_in::<InboundAddressRow>(&txn, INBOUND_ADDRESSES, &id)
            .context("Failed to read the inbound address")?;
        let Some(row) = found else {
            return Ok(None);
        };
        Ok(constant_time_eq(row.token_hash.as_bytes(), hash.as_bytes()).then_some(row))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::support::{db_with_member, leave_room};
    use crate::db::{BOARDS, QuotaExceeded, Stranded, in_chain};
    use crate::models::{AccountId, Quota};

    fn presets() -> InboundPresets {
        InboundPresets {
            color_id: None,
            labels: vec!["urgent".to_string()],
            subtasks: Vec::new(),
            add_sender: false,
            attachment_allow: Vec::new(),
            attachment_deny: Vec::new(),
            html_line_breaks: false,
            html_over_text: false,
        }
    }

    fn new_inbound(board: &str, column: &str) -> NewInbound {
        NewInbound {
            board_id: board.to_string(),
            name: "Mail".to_string(),
            prefix: String::new(),
            column_id: column.to_string(),
        }
    }

    fn stranded_address(db: &Db, owner: &AccountId) -> (String, IssuedInbound) {
        let board = db.create_board(owner, "Board").expect("board");
        let column = db.create_column(&board, "Todo", None).expect("column");
        let issued = db
            .create_inbound(new_inbound(&board, &column))
            .expect("address");
        let txn = db.db.begin_write().expect("write");
        txn.open_table(BOARDS)
            .expect("table")
            .remove(board.as_str())
            .expect("remove");
        txn.commit().expect("commit");
        (board, issued)
    }

    #[test]
    fn create_inbound_should_carry_the_stored_bytes_text_under_its_context() {
        // Give a member a board with a column and fill the member's storage
        let dir = tempfile::tempdir().expect("tempdir");
        let (db, member) = db_with_member(&dir.path().join("inbound.redb"));
        let board = db.create_board(&member, "Bob").expect("board");
        let column = db.create_column(&board, "Todo", None).expect("column");
        leave_room(&db, &member, 0);

        // Create an address on the board
        let error = db
            .create_inbound(new_inbound(&board, &column))
            .expect_err("a member with no room left");

        // The message leads with its cause's text, and the cause stays in the chain
        let full = QuotaExceeded::of(Quota::StoredMibPerAccount, 1);
        assert_eq!(
            error.to_string(),
            format!(
                "Failed to store the inbound address: Failed to check the stored bytes quota: {full}"
            )
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<QuotaExceeded>(chain), Some(&full));
    }

    #[test]
    fn rotate_inbound_should_carry_the_missing_board_text_under_its_context() {
        // Remove the board row from under a stored address
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("inbound.redb").to_str().expect("utf8")).expect("db");
        let admin = db.create_user("admin").expect("admin");
        let (board, issued) = stranded_address(&db, &admin);

        // Rotate the address
        let error = db
            .rotate_inbound(&issued.row.id)
            .expect_err("a board that is gone");

        // The message leads with its cause's text, and the cause stays in the chain
        let gone = Stranded::BoardGone(board);
        assert_eq!(
            error.to_string(),
            format!("Failed to check that the board is not stranded: {gone}")
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<Stranded>(chain), Some(&gone));
    }

    #[test]
    fn set_inbound_presets_should_carry_the_missing_board_text_under_its_context() {
        // Remove the board row from under a stored address
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("inbound.redb").to_str().expect("utf8")).expect("db");
        let admin = db.create_user("admin").expect("admin");
        let (board, issued) = stranded_address(&db, &admin);

        // Replace the address's presets
        let error = db
            .set_inbound_presets(&issued.row.id, presets())
            .expect_err("a board that is gone");

        // The message leads with its cause's text, and the cause stays in the chain
        let gone = Stranded::BoardGone(board);
        assert_eq!(
            error.to_string(),
            format!("Failed to check the inbound address's board: {gone}")
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<Stranded>(chain), Some(&gone));
    }

    #[test]
    fn set_inbound_presets_should_carry_the_stored_bytes_text_under_its_context() {
        // Give a member an address and fill the member's storage
        let dir = tempfile::tempdir().expect("tempdir");
        let (db, member) = db_with_member(&dir.path().join("inbound.redb"));
        let board = db.create_board(&member, "Bob").expect("board");
        let column = db.create_column(&board, "Todo", None).expect("column");
        let issued = db
            .create_inbound(new_inbound(&board, &column))
            .expect("address");
        leave_room(&db, &member, 0);

        // Replace the address's presets with larger ones
        let error = db
            .set_inbound_presets(&issued.row.id, presets())
            .expect_err("a member with no room left");

        // The message leads with its cause's text, and the cause stays in the chain
        let full = QuotaExceeded::of(Quota::StoredMibPerAccount, 1);
        assert_eq!(
            error.to_string(),
            format!(
                "Failed to store the inbound presets: Failed to check the stored bytes quota: {full}"
            )
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<QuotaExceeded>(chain), Some(&full));
    }

    #[test]
    fn create_inbound_should_carry_the_missing_board_text_under_its_context() {
        // Open a database and describe an address for a board that does not exist
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("inbound.redb").to_str().expect("utf8")).expect("db");
        db.create_user("admin").expect("admin");
        let new = NewInbound {
            board_id: "no-such-board".to_string(),
            name: "Mail".to_string(),
            prefix: String::new(),
            column_id: "column".to_string(),
        };

        // Create an address on a board that does not exist
        let error = db.create_inbound(new).expect_err("a board that is gone");

        // The message leads with its cause's text, and the cause stays in the chain
        let gone = Stranded::BoardGone("no-such-board".to_string());
        assert_eq!(
            error.to_string(),
            format!("Failed to check that the board is not stranded: {gone}")
        );
        let chain: &(dyn Error + 'static) = &*error;
        assert_eq!(in_chain::<Stranded>(chain), Some(&gone));
    }
}
