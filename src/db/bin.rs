use std::collections::HashMap;

use redb::ReadableTable;

use super::events::txn_record_task_deleted;
use super::outbox::{txn_queue_task_deleted, txn_queue_task_restored};
use super::usage::{
    OverQuota, txn_count_board_usage, txn_count_usage, txn_remove_entry, txn_store_entry,
    txn_write_task,
};
use super::{
    BIN, BIN_BY_BOARD, BOARDS, BulkDeleted, BulkWrite, COLUMNS, COLUMNS_BY_BOARD, Db, DbContext,
    DbResult, ENTRIES_BY_TASK, LINKS_BY_TARGET, SETTINGS, SWIMLANES, SWIMLANES_BY_BOARD,
    TASK_COLORS, TASKS, TASKS_BY_COLUMN, TIME_ENTRIES, USERS, WipCheck, WipRefused, WriteTxn,
    blocked_before, blocked_by_reaches, bump_flipped, demote_to_waiting, index_in,
    link_event_detail, mmap_insert, mmap_remove, parent_chain_reaches, push_column_event,
    push_event, read_in, read_one, remove_label, rename_label, row_board_bytes, task_in,
    task_owner_in, txn_board_accounts, txn_board_task_count, txn_clear_timer_if, txn_limit_mode,
    txn_mmap_get, txn_read_one, txn_refuse_board_over_quota, txn_task_bytes, txn_wip_refusal,
    unlink_deleted_tasks, waits_on, write_one,
};
use crate::models::{
    Actor, BIN_PERMANENT_DELETE_KEY, BinLink, BinRow, BoardRow, ColorRow, ColumnRow, HistoryKind,
    LimitMode, LinkKind, Quota, SECONDS_PER_DAY, SwimlaneRow, TaskAttachment, TaskKind, TaskLink,
    TaskRow, UserRow,
};

/// Key of the Unix second the cleanup of the recycle bin last ran, in [`SETTINGS`].
const BIN_PURGE_KEY: &str = "bin_purge";

/// What deleting a task from the recycle bin for good did.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PurgeOutcome {
    /// The task, its time entries and its files are gone.
    Purged,
    /// When no such task is in the bin.
    NotFound,
    /// When the board does not allow deleting from its bin.
    Refused,
}

/// What restoring a task from the recycle bin did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreOutcome {
    /// The task is back in the column named, which is its old column or the board's first.
    Restored {
        column_id: String,
        column_name: String,
        /// The limit the task went over, on a board whose limit mode is `warn`.
        over: Option<WipRefused>,
    },
    /// When no such task is in the bin.
    NotFound,
    /// When the task waited longer than the retention period, so only the cleanup can remove it.
    Expired,
}

/// Returns the bytes the account stores for `row`: its task row, its time entries and its
/// attachment files.
fn bin_bytes(row: &BinRow) -> DbResult<u64> {
    Ok(
        task_row_bytes(row).context("Failed to size the binned task")?
            + entries_bytes(row).context("Failed to size the binned time entries")?
            + files_bytes(row),
    )
}

/// Returns the bytes of the task row of `row`.
fn task_row_bytes(row: &BinRow) -> DbResult<u64> {
    Ok(serde_json::to_vec(&row.task)
        .context("Failed to serialize the binned task")?
        .len() as u64)
}

/// Returns the bytes of the time entries of `row`.
fn entries_bytes(row: &BinRow) -> DbResult<u64> {
    let mut bytes = 0;
    for entry in &row.entries {
        bytes += serde_json::to_vec(entry)
            .context("Failed to serialize the binned time entry")?
            .len() as u64;
    }
    Ok(bytes)
}

/// Returns the bytes of the attachment files of `row`.
fn files_bytes(row: &BinRow) -> u64 {
    row.task
        .attachments
        .iter()
        .map(TaskAttachment::stored_bytes)
        .sum()
}

/// Removes the tasks in the recycle bin of `board_id` and returns their attachment ids and bytes.
pub(crate) fn txn_remove_board_bin(
    txn: &WriteTxn<'_>,
    board_id: &str,
) -> DbResult<(Vec<String>, u64)> {
    let mut attachment_ids = Vec::new();
    let mut freed = 0;
    for task_id in txn_mmap_get(txn, BIN_BY_BOARD, board_id).context("Failed to list the bin")? {
        if let Some(row) =
            txn_read_one::<BinRow>(txn, BIN, &task_id).context("Failed to read the bin row")?
        {
            freed += bin_bytes(&row).context("Failed to size the binned task")?;
            attachment_ids.extend(attachment_ids_of(&row));
        }
        txn.open_table(BIN)
            .context("Failed to open the bin table")?
            .remove(task_id.as_str())
            .context("Failed to remove the bin row")?;
    }
    txn.open_multimap_table(BIN_BY_BOARD)
        .context("Failed to open the bin index table")?
        .remove_all(board_id)
        .context("Failed to remove the bin index rows")?;
    Ok((attachment_ids, freed))
}

/// Returns every label on the tasks in the recycle bin of `board_id` and on their time entries.
pub(crate) fn txn_bin_labels(txn: &WriteTxn<'_>, board_id: &str) -> DbResult<Vec<String>> {
    let mut labels = Vec::new();
    let ids = txn_mmap_get(txn, BIN_BY_BOARD, board_id).context("Failed to list the bin")?;
    for task_id in ids {
        let held =
            txn_read_one::<BinRow>(txn, BIN, &task_id).context("Failed to read the bin row")?;
        if let Some(row) = held {
            labels.extend(row.task.labels);
            labels.extend(row.entries.into_iter().flat_map(|entry| entry.labels));
        }
    }
    Ok(labels)
}

/// Renames the label `old` to `new` on the tasks in the recycle bin of `board_id` and on their
/// time entries, and counts the change in size against the owner of each.
pub(crate) fn txn_rename_bin_labels(
    txn: &WriteTxn<'_>,
    board_id: &str,
    old: &str,
    new: &str,
) -> DbResult<()> {
    let ids = txn_mmap_get(txn, BIN_BY_BOARD, board_id).context("Failed to list the bin")?;
    for task_id in ids {
        let Some(mut row) =
            txn_read_one::<BinRow>(txn, BIN, &task_id).context("Failed to read the bin row")?
        else {
            continue;
        };
        let held = bin_bytes(&row).context("Failed to size the binned task")?;
        let held_row = task_row_bytes(&row).context("Failed to size the binned task")?;
        let mut changed = rename_label(&mut row.task.labels, old, new);
        for entry in &mut row.entries {
            changed |= rename_label(&mut entry.labels, old, new);
        }
        if changed {
            let bytes = bin_bytes(&row).context("Failed to size the binned task")?;
            txn_count_usage(txn, &row.account_id, bytes, held)
                .context("Failed to count the bin usage")?;
            let row_now = task_row_bytes(&row).context("Failed to size the binned task")?;
            txn_count_board_usage(txn, &row.board_id, row_now, held_row)
                .context("Failed to count the board usage")?;
            write_one(txn, BIN, &task_id, &row).context("Failed to store a binned task")?;
        }
    }
    Ok(())
}

/// Drops the label `label` from the tasks in the recycle bin of `board_id` and from their time
/// entries, and counts the change in size against the owner of each.
pub(crate) fn txn_remove_bin_label(
    txn: &WriteTxn<'_>,
    board_id: &str,
    label: &str,
) -> DbResult<()> {
    let ids = txn_mmap_get(txn, BIN_BY_BOARD, board_id).context("Failed to list the bin")?;
    for task_id in ids {
        let Some(mut row) =
            txn_read_one::<BinRow>(txn, BIN, &task_id).context("Failed to read the bin row")?
        else {
            continue;
        };
        let held = bin_bytes(&row).context("Failed to size the binned task")?;
        let held_row = task_row_bytes(&row).context("Failed to size the binned task")?;
        let mut changed = remove_label(&mut row.task.labels, label);
        for entry in &mut row.entries {
            changed |= remove_label(&mut entry.labels, label);
        }
        if changed {
            let bytes = bin_bytes(&row).context("Failed to size the binned task")?;
            txn_count_usage(txn, &row.account_id, bytes, held)
                .context("Failed to count the bin usage")?;
            let row_now = task_row_bytes(&row).context("Failed to size the binned task")?;
            txn_count_board_usage(txn, &row.board_id, row_now, held_row)
                .context("Failed to count the board usage")?;
            write_one(txn, BIN, &task_id, &row).context("Failed to store a binned task")?;
        }
    }
    Ok(())
}

/// Adds the bytes of every task in the recycle bins to `usage`, by owning account.
pub(crate) fn txn_bin_usage(txn: &WriteTxn<'_>, usage: &mut HashMap<String, u64>) -> DbResult<()> {
    for item in txn
        .open_table(BIN)
        .context("Failed to open the bin table")?
        .iter()
        .context("Failed to read the bin")?
    {
        let (_, raw) = item.context("Failed to read the bin row")?;
        let row: BinRow =
            serde_json::from_slice(raw.value()).context("Failed to parse the binned task")?;
        *usage.entry(row.account_id.clone()).or_default() +=
            bin_bytes(&row).context("Failed to size the binned task")?;
    }
    Ok(())
}

/// Returns the first column of `board_id` by position, read inside an open write transaction.
fn first_column(txn: &WriteTxn<'_>, board_id: &str) -> DbResult<Option<ColumnRow>> {
    let mut first: Option<ColumnRow> = None;
    for id in txn_mmap_get(txn, COLUMNS_BY_BOARD, board_id)
        .context("Failed to list the columns of the board")?
    {
        if let Some(column) =
            read_in::<ColumnRow>(txn, COLUMNS, &id).context("Failed to read the column row")?
            && first
                .as_ref()
                .is_none_or(|held| column.position < held.position)
        {
            first = Some(column);
        }
    }
    Ok(first)
}

/// Returns the swimlane the restored task lands in: its old lane when it still exists, else the
/// board's first lane, else none.
fn restore_lane(txn: &WriteTxn<'_>, board_id: &str, old: Option<&str>) -> DbResult<Option<String>> {
    let mut first: Option<SwimlaneRow> = None;
    for id in txn_mmap_get(txn, SWIMLANES_BY_BOARD, board_id)
        .context("Failed to list the swimlanes of the board")?
    {
        if let Some(lane) = read_in::<SwimlaneRow>(txn, SWIMLANES, &id)
            .context("Failed to read the swimlane row")?
        {
            if old == Some(lane.id.as_str()) {
                return Ok(Some(lane.id));
            }
            if first
                .as_ref()
                .is_none_or(|held| lane.position < held.position)
            {
                first = Some(lane);
            }
        }
    }
    Ok(first.map(|lane| lane.id))
}

/// Moves the task `id` into the recycle bin in `txn`, writes its `task_deleted` event to the board
/// and returns its row, or [`None`] when the task is unknown.
fn bin_task_in(txn: &WriteTxn<'_>, id: &str, actor: Actor<'_>) -> DbResult<Option<BinRow>> {
    let row = take_task_in(txn, id, actor).context("Failed to bin the task")?;
    if let Some(row) = &row {
        txn_record_task_deleted(txn, &row.board_id, &row.task, actor)
            .context("Failed to record the task deletion")?;
    }
    Ok(row)
}

/// Moves the task `id` into the recycle bin in `txn` and returns its row, or [`None`] when the
/// task is unknown. It writes no board event.
fn take_task_in(txn: &WriteTxn<'_>, id: &str, actor: Actor<'_>) -> DbResult<Option<BinRow>> {
    let Some(mut task) =
        txn_read_one::<TaskRow>(txn, TASKS, id).context("Failed to read the task row")?
    else {
        return Ok(None);
    };
    let Some(column) = read_in::<ColumnRow>(txn, COLUMNS, &task.column_id)
        .context("Failed to read the column row")?
    else {
        return Ok(None);
    };
    let live_len = serde_json::to_vec(&task)
        .context("Failed to size the live task")?
        .len();
    let live = row_board_bytes(live_len as u64, &task.attachments);
    let owner = task_owner_in(txn, id)
        .context("Failed to find the owner of the task")?
        .unwrap_or_default();
    let entry_ids = txn_mmap_get(txn, ENTRIES_BY_TASK, id)
        .context("Failed to list the time entries of the task")?;
    let freed =
        txn_task_bytes(txn, &[id.to_string()]).context("Failed to size the task for removal")?;
    txn_queue_task_deleted(txn, &task, actor).context("Failed to queue the task deletion")?;
    let links = links_around(txn, id, &task).context("Failed to read the links of the task")?;
    unlink_deleted_tasks(txn, &[id.to_string()]).context("Failed to unlink the deleted task")?;
    txn_count_usage(txn, &owner, 0, freed.owner).context("Failed to count the owner usage")?;
    freed
        .release_payers(txn)
        .context("Failed to release the usage of the payers")?;
    let mut entries = Vec::new();
    {
        txn.open_table(TASKS)
            .context("Failed to open the tasks table")?
            .remove(id)
            .context("Failed to remove the task row")?;
        mmap_remove(txn, TASKS_BY_COLUMN, &task.column_id, id)
            .context("Failed to remove the column index row")?;
        let mut table = txn
            .open_table(TIME_ENTRIES)
            .context("Failed to open the time entries table")?;
        for entry_id in &entry_ids {
            entries.extend(
                txn_remove_entry(txn, &mut table, entry_id)
                    .context("Failed to remove the time entry row")?,
            );
            mmap_remove(txn, ENTRIES_BY_TASK, id, entry_id)
                .context("Failed to remove the task index row")?;
        }
    }
    for account in txn_board_accounts(txn, &column.board_id)
        .context("Failed to list the accounts of the board")?
    {
        txn_clear_timer_if(txn, &account, |task_id| task_id == id)
            .context("Failed to clear the timer")?;
    }
    task.links.clear();
    let detail = format!("Task {} was deleted from column {}", task.name, column.name);
    push_event(&mut task, HistoryKind::Deleted, detail, actor);
    let row = BinRow {
        task,
        entries,
        board_id: column.board_id.clone(),
        account_id: owner.clone(),
        column_name: column.name,
        deleted_by: actor.name.to_string(),
        deleted_at: chrono::Utc::now().timestamp(),
        links,
    };
    txn_count_usage(
        txn,
        &owner,
        bin_bytes(&row).context("Failed to size the binned task")?,
        0,
    )
    .context("Failed to count the owner usage")?;
    let binned =
        task_row_bytes(&row).context("Failed to size the binned task")? + files_bytes(&row);
    txn_count_board_usage(txn, &row.board_id, binned, live)
        .context("Failed to count the board usage")?;
    write_one(txn, BIN, id, &row).context("Failed to write the bin row")?;
    mmap_insert(txn, BIN_BY_BOARD, &column.board_id, id)
        .context("Failed to write the bin index row")?;
    Ok(Some(row))
}

/// Returns the links `task` holds and the links other tasks hold to it, read before they go.
fn links_around(txn: &WriteTxn<'_>, id: &str, task: &TaskRow) -> DbResult<Vec<BinLink>> {
    let mut links: Vec<BinLink> = task
        .links
        .iter()
        .map(|link| BinLink {
            holder_id: id.to_string(),
            link: link.clone(),
        })
        .collect();
    for holder_id in
        txn_mmap_get(txn, LINKS_BY_TARGET, id).context("Failed to list the links to the task")?
    {
        if holder_id == id {
            continue;
        }
        let Some(holder) = txn_read_one::<TaskRow>(txn, TASKS, &holder_id)
            .context("Failed to read the task row")?
        else {
            continue;
        };
        links.extend(
            holder
                .links
                .into_iter()
                .filter(|link| link.target_id == id)
                .map(|link| BinLink {
                    holder_id: holder_id.clone(),
                    link,
                }),
        );
    }
    Ok(links)
}

/// Hands `bin_link` to the deleted task `id` so its restore puts the link back, and drops it when
/// that task is gone.
fn defer_link(txn: &WriteTxn<'_>, id: &str, bin_link: &BinLink) -> DbResult<()> {
    let Some(mut row) =
        txn_read_one::<BinRow>(txn, BIN, id).context("Failed to read the bin row")?
    else {
        return Ok(());
    };
    if row
        .links
        .iter()
        .any(|kept| kept.link.id == bin_link.link.id)
    {
        return Ok(());
    }
    row.links.push(bin_link.clone());
    write_one(txn, BIN, id, &row)
}

/// Puts back each of `links` whose holder and target are both on the board again and that
/// still fits the link rules, and skips the rest. A link whose other task is still in the bin
/// waits in that task's row.
fn restore_links_in(txn: &WriteTxn<'_>, links: &[BinLink], actor: Actor<'_>) -> DbResult<()> {
    let mut tasks = txn
        .open_table(TASKS)
        .context("Failed to open the tasks table")?;
    for bin_link in links {
        let link = &bin_link.link;
        let holder_id = bin_link.holder_id.as_str();
        let holder = task_in(&tasks, holder_id).context("Failed to read the task row")?;
        let target = task_in(&tasks, &link.target_id).context("Failed to read the task row")?;
        let missing_id = if holder.is_none() {
            holder_id
        } else {
            link.target_id.as_str()
        };
        let (Some(mut holder), Some(target)) = (holder, target) else {
            defer_link(txn, missing_id, bin_link).context("Failed to defer the link")?;
            continue;
        };
        let same = |held: &&TaskLink, target_id: &str| {
            held.kind == link.kind && held.target_id == target_id
        };
        let already_linked = holder.links.iter().any(|held| same(&held, &link.target_id))
            || (link.kind == LinkKind::Related
                && target.links.iter().any(|held| same(&held, holder_id)));
        let refused = match link.kind {
            LinkKind::BlockedBy => {
                blocked_by_reaches(&tasks, &link.target_id, holder_id)
                    .context("Failed to check the blocked by links")?
                    || waits_on(txn, &tasks, &link.target_id, holder_id)
                        .context("Failed to check for a cycle through an epic")?
            }
            LinkKind::Parent => {
                holder
                    .links
                    .iter()
                    .any(|held| held.kind == LinkKind::Parent)
                    || target.kind != TaskKind::Epic
                    || parent_chain_reaches(&tasks, &link.target_id, holder_id)
                        .context("Failed to check the parent links")?
                    || waits_on(txn, &tasks, holder_id, &link.target_id)
                        .context("Failed to check for a cycle through an epic")?
            }
            _ => false,
        };
        if already_linked || refused {
            continue;
        }
        let detail = link_event_detail(link, Some(&target.name), |detail| {
            format!("Restored link {detail}")
        });
        holder.links.push(link.clone());
        push_event(&mut holder, HistoryKind::LinkAdded, detail, actor);
        holder.updated_at = Some(chrono::Utc::now().to_rfc3339());
        txn_write_task(txn, &mut tasks, &holder, OverQuota::Allow, actor)
            .context("Failed to write the task row")?;
        mmap_insert(txn, LINKS_BY_TARGET, &link.target_id, holder_id)
            .context("Failed to write the link index row")?;
    }
    Ok(())
}

/// Takes `row` out of the recycle bin in `txn` and its bytes off its account.
fn unbin_in(txn: &WriteTxn<'_>, row: &BinRow) -> DbResult<()> {
    txn_count_usage(
        txn,
        &row.account_id,
        0,
        bin_bytes(row).context("Failed to size the binned task")?,
    )
    .context("Failed to count the bin usage")?;
    let binned = task_row_bytes(row).context("Failed to size the binned task")? + files_bytes(row);
    txn_count_board_usage(txn, &row.board_id, 0, binned)
        .context("Failed to count the board usage")?;
    txn.open_table(BIN)
        .context("Failed to open the bin table")?
        .remove(row.task.id.as_str())
        .context("Failed to remove the bin row")?;
    mmap_remove(txn, BIN_BY_BOARD, &row.board_id, &row.task.id)
        .context("Failed to remove the bin index row")?;
    Ok(())
}

impl Db {
    /// Moves a task, its time entries and its attachments into the recycle bin and takes it off
    /// the board, off every link to or from it and off the timer when it runs on it. Nothing is
    /// deleted: the task and its files stay until it is restored or [`crate::models::BIN_RETENTION_DAYS`] pass.
    /// Returns `false` when the task is unknown.
    pub fn delete_task(&self, id: &str, actor: Actor<'_>) -> DbResult<bool> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        if bin_task_in(&txn, id, actor)
            .context("Failed to bin the task")?
            .is_none()
        {
            return Ok(false);
        }
        txn.commit().context("Failed to commit the transaction")?;
        Ok(true)
    }

    /// Moves each of `ids` into the recycle bin in one write transaction, as [`Db::delete_task`]
    /// does for one. A missing task or a task whose fence is no longer `write.fence` leaves every
    /// task in place, and a discarding write ends the run without a commit.
    pub fn delete_tasks_logged(
        &self,
        ids: &[String],
        write: BulkWrite,
        actor: Actor<'_>,
    ) -> DbResult<BulkDeleted> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        for id in ids {
            let Some(task) =
                txn_read_one::<TaskRow>(&txn, TASKS, id).context("Failed to read the task row")?
            else {
                return Ok(BulkDeleted::NotFound);
            };
            if !task.fence_allows(write.fence) {
                return Ok(BulkDeleted::StaleFence);
            }
            if bin_task_in(&txn, id, actor)
                .context("Failed to bin the task")?
                .is_none()
            {
                return Ok(BulkDeleted::NotFound);
            }
        }
        write
            .commit
            .finish(txn)
            .context("Failed to finish the transaction")?;
        Ok(BulkDeleted::Deleted)
    }

    /// Removes a task its own creation takes back, with whatever reached it meanwhile, leaving
    /// nothing in the recycle bin. Returns `false` when the task is unknown.
    pub fn discard_task(&self, id: &str, actor: Actor<'_>) -> DbResult<bool> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let Some(row) =
            take_task_in(&txn, id, actor).context("Failed to take the task from the board")?
        else {
            return Ok(false);
        };
        unbin_in(&txn, &row).context("Failed to remove the task from the bin")?;
        txn.commit().context("Failed to commit the transaction")?;
        self.files.remove(&attachment_ids_of(&row));
        Ok(true)
    }

    /// Returns the deleted tasks in the recycle bin of `board_id`, newest deletion first.
    pub fn binned_tasks(&self, board_id: &str) -> DbResult<Vec<BinRow>> {
        let txn = self
            .db
            .begin_read()
            .context("Failed to begin a read transaction")?;
        let mut rows = Vec::new();
        for id in index_in(&txn, BIN_BY_BOARD, board_id).context("Failed to list the bin")? {
            if let Some(row) =
                read_in::<BinRow>(&txn, BIN, &id).context("Failed to read the bin row")?
            {
                rows.push(row);
            }
        }
        rows.sort_by(|a, b| {
            b.deleted_at
                .cmp(&a.deleted_at)
                .then_with(|| a.task.id.cmp(&b.task.id))
        });
        Ok(rows)
    }

    /// Puts the deleted task `id` back, with its time entries, as of `now` in Unix seconds. It
    /// returns to its old column and swimlane, or to the board's first column and swimlane when
    /// they are gone, at the end of the cell. With `WipCheck::Enforce` a task whose column or
    /// limit group is at its limit is refused with a [`super::WipRefused`] error and stays in the
    /// bin, unless the board's limit mode is `warn`: then it comes back and the outcome names the
    /// limit.
    pub fn restore_task(
        &self,
        id: &str,
        now: i64,
        wip: WipCheck,
        actor: Actor<'_>,
    ) -> DbResult<RestoreOutcome> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let Some(mut row) =
            txn_read_one::<BinRow>(&txn, BIN, id).context("Failed to read the bin row")?
        else {
            return Ok(RestoreOutcome::NotFound);
        };
        if now >= row.expires_at() {
            return Ok(RestoreOutcome::Expired);
        }
        let row_bytes = task_row_bytes(&row).context("Failed to size the binned task")?;
        let entries = entries_bytes(&row).context("Failed to size the binned entries")?;
        let binned = row_bytes + files_bytes(&row);
        let epics: Vec<String> = row
            .links
            .iter()
            .filter(|bin_link| bin_link.link.kind == LinkKind::Parent)
            .map(|bin_link| bin_link.link.target_id.clone())
            .collect();
        let before = blocked_before(&txn, &epics)
            .context("Failed to read the blocked state of the epics")?;
        let old = read_in::<ColumnRow>(&txn, COLUMNS, &row.task.column_id)
            .context("Failed to read the column row")?
            .filter(|column| column.board_id == row.board_id);
        let column = match old {
            Some(column) => column,
            None => match first_column(&txn, &row.board_id)
                .context("Failed to read the first column of the board")?
            {
                Some(column) => column,
                None => return Ok(RestoreOutcome::NotFound),
            },
        };
        let held = txn_board_task_count(&txn, &row.board_id)
            .context("Failed to count the tasks of the board")?;
        txn_refuse_board_over_quota(&txn, &row.board_id, Quota::TasksPerBoard, held + 1)
            .context("Failed to check the task quota of the board")?;
        let over = if wip == WipCheck::Enforce {
            txn_wip_refusal(&txn, &row.task, &column, None)
                .context("Failed to check the column limit")?
        } else {
            None
        };
        if let Some(refusal) = over
            && txn_limit_mode(&txn, &row.board_id).context("Failed to read the limit mode")?
                == LimitMode::Refuse
        {
            return Err(refusal.into());
        }
        let lane = restore_lane(&txn, &row.board_id, row.task.swimlane_id.as_deref())
            .context("Failed to pick the swimlane of the task")?;
        let color_gone = match row.task.color_id.as_deref() {
            Some(color) => read_in::<ColorRow>(&txn, TASK_COLORS, color)
                .context("Failed to read the color row")?
                .is_none_or(|found| found.board_id != row.board_id),
            None => false,
        };
        if color_gone {
            row.task.color_id = None;
        }
        let target_gone = match row.task.due_target_column_id.as_deref() {
            Some(target) => read_in::<ColumnRow>(&txn, COLUMNS, target)
                .context("Failed to read the column row")?
                .is_none_or(|found| found.board_id != row.board_id),
            None => false,
        };
        if target_gone {
            row.task.due_target_column_id = None;
        }
        let start_gone = match row
            .task
            .due_repeat
            .as_ref()
            .and_then(|repeat| repeat.start_column_id.as_deref())
        {
            Some(start) => read_in::<ColumnRow>(&txn, COLUMNS, start)
                .context("Failed to read the column row")?
                .is_none_or(|found| found.board_id != row.board_id),
            None => false,
        };
        if start_gone && let Some(repeat) = row.task.due_repeat.as_mut() {
            repeat.start_column_id = None;
        }
        let mut last: Option<f64> = None;
        for sibling_id in txn_mmap_get(&txn, TASKS_BY_COLUMN, &column.id)
            .context("Failed to list the tasks of the column")?
        {
            if let Some(sibling) = txn_read_one::<TaskRow>(&txn, TASKS, &sibling_id)
                .context("Failed to read the task row")?
                && sibling.swimlane_id == lane
            {
                last = Some(last.map_or(sibling.position, |held| held.max(sibling.position)));
            }
        }
        txn_count_usage(&txn, &row.account_id, 0, row_bytes + entries)
            .context("Failed to count the bin usage")?;
        txn_count_board_usage(&txn, &row.board_id, 0, binned)
            .context("Failed to count the board usage")?;
        let at = chrono::DateTime::from_timestamp(now, 0)
            .unwrap_or_default()
            .to_rfc3339();
        let detail = format!(
            "Task {} was restored to column {}",
            row.task.name, column.name
        );
        push_column_event(
            &mut row.task,
            HistoryKind::Restored,
            detail,
            actor,
            Some(&column.id),
        );
        let task = &mut row.task;
        task.column_id.clone_from(&column.id);
        task.swimlane_id = lane;
        task.position = last.map_or(0.0, |position| position + 1.0);
        task.column_entered_at = Some(at.clone());
        task.completed_at = column
            .is_done
            .then(|| task.completed_at.clone().unwrap_or_else(|| at.clone()));
        task.updated_at = Some(at);
        {
            let mut tasks = txn
                .open_table(TASKS)
                .context("Failed to open the tasks table")?;
            txn_write_task(&txn, &mut tasks, task, OverQuota::Allow, actor)
                .context("Failed to write the task row")?;
        }
        mmap_insert(&txn, TASKS_BY_COLUMN, &column.id, id)
            .context("Failed to write the column index row")?;
        restore_links_in(&txn, &row.links, actor)
            .context("Failed to restore the links of the task")?;
        bump_flipped(&txn, &before, &[id.to_string()])
            .context("Failed to update the blocked state of the epics")?;

        // Move each dependent the restored blocker holds back to Waiting
        let mut blocking: Vec<&BinLink> = row
            .links
            .iter()
            .filter(|bin_link| bin_link.link.kind.blocks_holder())
            .collect();
        blocking.sort_by_key(|bin_link| (&bin_link.holder_id, &bin_link.link.target_id));
        for bin_link in blocking {
            let only = (bin_link.holder_id != id).then_some(&bin_link.link);
            demote_to_waiting(&txn, &bin_link.holder_id, only)
                .context("Failed to move a dependent back to waiting")?;
        }
        for entry in &row.entries {
            if read_in::<UserRow>(&txn, USERS, &entry.account_id)
                .context("Failed to read the user row")?
                .is_none()
            {
                continue;
            }
            txn_store_entry(&txn, entry, OverQuota::Allow)
                .context("Failed to write the time entry row")?;
            mmap_insert(&txn, ENTRIES_BY_TASK, id, &entry.id)
                .context("Failed to write the task index row")?;
        }
        txn.open_table(BIN)
            .context("Failed to open the bin table")?
            .remove(id)
            .context("Failed to remove the bin row")?;
        mmap_remove(&txn, BIN_BY_BOARD, &row.board_id, id)
            .context("Failed to remove the bin index row")?;
        txn_queue_task_restored(&txn, &row.task, actor)
            .context("Failed to queue the task restoration")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(RestoreOutcome::Restored {
            column_id: column.id,
            column_name: column.name,
            over,
        })
    }

    /// Deletes the deleted task `id` for good when its board allows it, with its files, and takes
    /// its bytes off its account.
    pub fn purge_binned_task(&self, id: &str) -> DbResult<PurgeOutcome> {
        let purged = self
            .purge_bin_where(|txn, binned| {
                if binned.task.id != id {
                    return Ok(false);
                }
                Ok(txn_read_one::<BoardRow>(txn, BOARDS, &binned.board_id)
                    .context("Failed to read the board row")?
                    .is_some_and(|board| board.config_bool(BIN_PERMANENT_DELETE_KEY)))
            })
            .context("Failed to purge the binned task")?;
        if purged > 0 {
            return Ok(PurgeOutcome::Purged);
        }
        let txn = self
            .db
            .begin_read()
            .context("Failed to begin a read transaction")?;
        Ok(
            if read_in::<BinRow>(&txn, BIN, id)
                .context("Failed to read the bin row")?
                .is_some()
            {
                PurgeOutcome::Refused
            } else {
                PurgeOutcome::NotFound
            },
        )
    }

    /// Deletes the tasks of the recycle bin `pick` selects for good, their files with them, and
    /// takes their bytes off their accounts. Returns how many it deleted.
    fn purge_bin_where(
        &self,
        pick: impl Fn(&WriteTxn<'_>, &BinRow) -> DbResult<bool>,
    ) -> DbResult<u64> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let mut rows = Vec::new();
        for item in txn
            .open_table(BIN)
            .context("Failed to open the bin table")?
            .iter()
            .context("Failed to read the bin")?
        {
            let (_, raw) = item.context("Failed to read the bin row")?;
            let row: BinRow =
                serde_json::from_slice(raw.value()).context("Failed to parse the binned task")?;
            if pick(&txn, &row).context("Failed to pick the binned tasks")? {
                rows.push(row);
            }
        }
        let mut attachment_ids = Vec::new();
        for row in &rows {
            attachment_ids.extend(attachment_ids_of(row));
            unbin_in(&txn, row).context("Failed to remove the task from the bin")?;
        }
        txn.commit().context("Failed to commit the transaction")?;
        self.files.remove(&attachment_ids);
        Ok(rows.len() as u64)
    }

    /// Deletes every task in the recycle bin of board `board_id` for good, their files with them,
    /// whatever the board's `bin_permanent_delete` config says. Returns how many it deleted.
    pub fn purge_board_bin(&self, board_id: &str) -> DbResult<u64> {
        self.purge_bin_where(|_, row| Ok(row.board_id == board_id))
    }

    /// Deletes for good the deleted tasks that waited [`crate::models::BIN_RETENTION_DAYS`] in the bin, when
    /// the cleanup has not run for a day before `now`. Returns how many it deleted, [`None`]
    /// when it was not due.
    pub fn purge_bin(&self, now: i64) -> DbResult<Option<u64>> {
        let last: Option<i64> = read_one(&self.db, SETTINGS, BIN_PURGE_KEY)
            .context("Failed to read the bin cleanup time")?;
        if last.is_some_and(|ran| now - ran < SECONDS_PER_DAY) {
            return Ok(None);
        }
        let purged = self
            .purge_bin_where(|_, row| Ok(now >= row.expires_at()))
            .context("Failed to purge the expired bin")?;
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        write_one(&txn, SETTINGS, BIN_PURGE_KEY, &now)
            .context("Failed to write the bin cleanup time")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(Some(purged))
    }
}

/// Returns the ids of the attachments of a binned task.
fn attachment_ids_of(row: &BinRow) -> Vec<String> {
    row.task
        .attachments
        .iter()
        .flat_map(|attachment| attachment.file_ids().map(str::to_string))
        .collect()
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use tempfile::TempDir;

    use super::*;
    use crate::db::support::{assert_counts_match, stored};
    use crate::db::{
        AccountDeleteOutcome, ColorDeleteOutcome, FencedWrite, LinkAddOutcome, NewTimeEntry,
        mmap_get,
    };
    use crate::models::{AccountId, BoardRole, EntryKind, InstanceMode};

    /// An open database with an admin who owns a task on a board and a member on that board.
    struct Fixture {
        /// Keeps the database directory alive.
        _dir: TempDir,
        /// The database.
        db: Db,
        /// The admin, who owns the board and the task.
        admin: AccountId,
        /// The member, who logs time on the task.
        member: AccountId,
        /// The task.
        task: String,
        /// The board.
        board: String,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("bin.redb").to_str().expect("utf8")).expect("db");
        let admin = db.create_user("admin").expect("admin");
        let member = db.create_user("bob").expect("member");
        db.apply_mode(InstanceMode::Multi).expect("mode");
        let board = db.create_board(&admin, "Board").expect("board");
        let column = db.create_column(&board, "Todo", None).expect("column");
        let task = db
            .create_task(&column, None, "Task", 1, None)
            .expect("task");
        db.set_board_member(&board, "bob", BoardRole::Member)
            .expect("join");
        Fixture {
            _dir: dir,
            db,
            admin,
            member,
            task,
            board,
        }
    }

    /// Logs five minutes on `task` for `account` and returns the entry id.
    fn log(db: &Db, task: &str, account: &AccountId) -> String {
        db.create_entry_full(
            account,
            NewTimeEntry {
                task_id: Some(task),
                started_at: "2026-11-10T10:00:00+00:00",
                minutes: 5,
                seconds: 300,
                note: "",
                kind: EntryKind::Manual,
                interrupted: false,
                interrupt_reason: None,
                labels: &[],
                created_by: "",
                activity_id: None,
                role: None,
                token_name: None,
                parent_token: None,
                role_id: None,
                role_name: None,
                cost_micros: None,
                input_tokens: None,
                output_tokens: None,
            },
        )
        .expect("entry")
        .expect("task")
    }

    /// Returns the sorted ids of the time entries on the task.
    #[must_use]
    fn entry_ids(db: &Db, task: &str) -> Vec<String> {
        let mut ids: Vec<String> = db
            .list_entries(task)
            .expect("entries")
            .into_iter()
            .map(|entry| entry.id)
            .collect();
        ids.sort();
        ids
    }

    /// Restores the deleted task as of now.
    fn restore(fx: &Fixture) {
        let outcome = fx
            .db
            .restore_task(
                &fx.task,
                Utc::now().timestamp(),
                WipCheck::Force,
                Actor::SYSTEM,
            )
            .expect("restore");
        assert!(matches!(outcome, RestoreOutcome::Restored { .. }));
    }

    #[test]
    fn restoring_should_drop_the_entries_of_a_deleted_account() {
        let fx = fixture();
        let kept = log(&fx.db, &fx.task, &fx.admin);
        let dropped = log(&fx.db, &fx.task, &fx.member);
        assert!(fx.db.delete_task(&fx.task, Actor::SYSTEM).expect("delete"));
        assert!(matches!(
            fx.db.delete_account(&fx.member).expect("delete account"),
            AccountDeleteOutcome::Deleted { .. }
        ));
        restore(&fx);
        assert_eq!(entry_ids(&fx.db, &fx.task), vec![kept]);
        assert!(fx.db.entry(&dropped).expect("entry").is_none());
        assert_eq!(stored(&fx.db, &fx.member), 0);
        assert_counts_match(&fx.db);
    }

    #[test]
    fn restore_should_keep_account_usage_after_a_gone_color() {
        let base = fixture();

        // Pick a seeded color the task can lose
        let color = base
            .db
            .list_colors(&base.board)
            .expect("colors")
            .into_iter()
            .next_back()
            .expect("a seeded color")
            .id;

        // Make a task that wears that color
        let column = base
            .db
            .task(&base.task)
            .expect("read")
            .expect("task")
            .column_id;
        let colored = base
            .db
            .create_task(&column, None, "Colored", 1, Some(&color))
            .expect("task");
        let fx = Fixture {
            task: colored,
            ..base
        };

        // Bin the task, then delete its color
        assert!(fx.db.delete_task(&fx.task, Actor::SYSTEM).expect("delete"));
        assert!(matches!(
            fx.db.delete_color(&color).expect("delete color"),
            ColorDeleteOutcome::Deleted
        ));

        // Restore it and compare the kept counts with a recount
        restore(&fx);
        let restored = fx.db.task(&fx.task).expect("read").expect("task");
        assert_eq!(restored.color_id, None);
        assert_counts_match(&fx.db);
    }

    #[test]
    fn restoring_should_keep_the_entries_of_live_accounts() {
        let fx = fixture();
        let admin_entry = log(&fx.db, &fx.task, &fx.admin);
        let member_entry = log(&fx.db, &fx.task, &fx.member);
        assert!(fx.db.delete_task(&fx.task, Actor::SYSTEM).expect("delete"));
        restore(&fx);
        let mut expected = vec![admin_entry, member_entry];
        expected.sort();
        assert_eq!(entry_ids(&fx.db, &fx.task), expected);
        assert!(stored(&fx.db, &fx.member) > 0);
        assert_counts_match(&fx.db);
    }

    /// Makes a second task in the column of the fixture's task and returns its id.
    fn other_task(fx: &Fixture, name: &str) -> String {
        let column = fx.db.task(&fx.task).expect("read").expect("task").column_id;
        fx.db
            .create_task(&column, None, name, 1, None)
            .expect("task")
    }

    /// Returns the sorted kind and target of every link `task` shows.
    #[must_use]
    fn links_of(db: &Db, task: &str) -> Vec<(LinkKind, String)> {
        let mut links: Vec<_> = db
            .list_task_links(task)
            .expect("links")
            .expect("task")
            .into_iter()
            .map(|link| (link.kind, link.target_id))
            .collect();
        links.sort_by(|a, b| a.1.cmp(&b.1));
        links
    }

    #[test]
    fn restoring_should_bring_back_the_links_in_both_directions() {
        let fx = fixture();
        let blocker = other_task(&fx, "Blocker");
        let blocked = other_task(&fx, "Blocked");
        let link = |task: &str, kind, target: &str| {
            fx.db
                .add_task_link(task, kind, target, None, Actor::SYSTEM, None)
                .expect("link")
        };
        link(&fx.task, LinkKind::BlockedBy, &blocker);
        link(&blocked, LinkKind::BlockedBy, &fx.task);
        let before = links_of(&fx.db, &fx.task);
        assert_eq!(before.len(), 2);
        assert!(fx.db.delete_task(&fx.task, Actor::SYSTEM).expect("delete"));
        restore(&fx);
        assert_eq!(links_of(&fx.db, &fx.task), before);
        assert_eq!(
            links_of(&fx.db, &blocked),
            vec![(LinkKind::BlockedBy, fx.task.clone())]
        );
        assert_eq!(
            links_of(&fx.db, &blocker),
            vec![(LinkKind::Blocks, fx.task.clone())]
        );
    }

    #[test]
    fn restoring_should_drop_a_link_to_a_purged_task() {
        let fx = fixture();
        let gone = other_task(&fx, "Gone");
        let kept = other_task(&fx, "Kept");
        for target in [&gone, &kept] {
            fx.db
                .add_task_link(
                    &fx.task,
                    LinkKind::Related,
                    target,
                    None,
                    Actor::SYSTEM,
                    None,
                )
                .expect("link");
        }
        assert!(fx.db.delete_task(&fx.task, Actor::SYSTEM).expect("delete"));
        assert!(fx.db.delete_task(&gone, Actor::SYSTEM).expect("delete"));
        let purged = fx
            .db
            .purge_bin_where(|_, row| Ok(row.task.id == gone))
            .expect("purge");
        assert_eq!(purged, 1);
        restore(&fx);
        assert_eq!(
            links_of(&fx.db, &fx.task),
            vec![(LinkKind::Related, kept.clone())]
        );
        assert_eq!(
            links_of(&fx.db, &kept),
            vec![(LinkKind::Related, fx.task.clone())]
        );
    }

    #[test]
    fn restoring_should_keep_a_link_between_two_binned_tasks_in_either_order() {
        for first_is_holder in [true, false] {
            let fx = fixture();
            let other = other_task(&fx, "Other");
            fx.db
                .add_task_link(
                    &fx.task,
                    LinkKind::Related,
                    &other,
                    None,
                    Actor::SYSTEM,
                    None,
                )
                .expect("link");
            assert!(fx.db.delete_task(&fx.task, Actor::SYSTEM).expect("delete"));
            assert!(fx.db.delete_task(&other, Actor::SYSTEM).expect("delete"));
            let order = if first_is_holder {
                [&fx.task, &other]
            } else {
                [&other, &fx.task]
            };
            for id in order {
                let outcome = fx
                    .db
                    .restore_task(id, Utc::now().timestamp(), WipCheck::Force, Actor::SYSTEM)
                    .expect("restore");
                assert!(matches!(outcome, RestoreOutcome::Restored { .. }));
            }
            assert_eq!(
                links_of(&fx.db, &fx.task),
                vec![(LinkKind::Related, other.clone())]
            );
            assert_eq!(
                links_of(&fx.db, &other),
                vec![(LinkKind::Related, fx.task.clone())]
            );
        }
    }

    #[test]
    fn restoring_should_drop_a_link_that_would_close_a_blocked_by_cycle() {
        let fx = fixture();
        let a = other_task(&fx, "A");
        let c = other_task(&fx, "C");
        let link = |task: &str, target: &str| {
            fx.db
                .add_task_link(task, LinkKind::BlockedBy, target, None, Actor::SYSTEM, None)
                .expect("link")
        };
        link(&fx.task, &c);
        link(&a, &fx.task);
        assert!(fx.db.delete_task(&fx.task, Actor::SYSTEM).expect("delete"));
        assert!(matches!(
            link(&c, &a),
            FencedWrite::Written(LinkAddOutcome::Added(_))
        ));
        restore(&fx);
        assert_eq!(
            links_of(&fx.db, &fx.task),
            vec![(LinkKind::BlockedBy, c.clone())]
        );
        assert_eq!(links_of(&fx.db, &a), vec![(LinkKind::Blocks, c.clone())]);
    }

    #[test]
    fn restoring_should_drop_a_parent_link_to_a_task_that_is_no_longer_an_epic() {
        let fx = fixture();
        let umbrella = other_task(&fx, "Umbrella");
        let set_kind = |kind| {
            fx.db
                .apply_task_change(&umbrella, Actor::SYSTEM, |row| {
                    row.kind = kind;
                    ((), true)
                })
                .expect("kind");
        };
        set_kind(TaskKind::Epic);
        fx.db
            .add_task_link(
                &fx.task,
                LinkKind::Parent,
                &umbrella,
                None,
                Actor::SYSTEM,
                None,
            )
            .expect("link");
        assert!(fx.db.delete_task(&fx.task, Actor::SYSTEM).expect("delete"));
        set_kind(TaskKind::Task);
        restore(&fx);
        assert!(links_of(&fx.db, &fx.task).is_empty());
        assert!(links_of(&fx.db, &umbrella).is_empty());
    }

    /// Makes an epic in the column of the fixture's task and returns its id.
    fn epic_task(fx: &Fixture, name: &str) -> String {
        let id = other_task(fx, name);
        fx.db
            .apply_task_change(&id, Actor::SYSTEM, |row| {
                row.kind = TaskKind::Epic;
                ((), true)
            })
            .expect("kind");
        id
    }

    #[test]
    fn restoring_should_drop_a_link_that_would_close_a_loop_through_an_epic() {
        for parent_first in [true, false] {
            let fx = fixture();
            let epic = epic_task(&fx, "Epic");
            let waited_on = other_task(&fx, "Waited on");
            let related = other_task(&fx, "Related");
            let link = |task: &str, kind, target: &str| {
                fx.db
                    .add_task_link(task, kind, target, None, Actor::SYSTEM, None)
                    .expect("link")
            };
            let parent = LinkKind::Parent;
            let blocked_by = LinkKind::BlockedBy;

            // The task holds a parent, a blocked_by and a related link, in either order
            if parent_first {
                link(&fx.task, parent, &epic);
                link(&fx.task, blocked_by, &waited_on);
            } else {
                link(&fx.task, blocked_by, &waited_on);
                link(&fx.task, parent, &epic);
            }
            link(&fx.task, LinkKind::Related, &related);

            // While the task sits in the bin, the card it waits on gets blocked by the epic
            assert!(fx.db.delete_task(&fx.task, Actor::SYSTEM).expect("delete"));
            assert!(matches!(
                link(&waited_on, LinkKind::BlockedBy, &epic),
                FencedWrite::Written(LinkAddOutcome::Added(_))
            ));

            // The restore drops whichever link comes second and keeps the related one
            restore(&fx);
            let mut expected = vec![
                if parent_first {
                    (LinkKind::Parent, epic.clone())
                } else {
                    (LinkKind::BlockedBy, waited_on.clone())
                },
                (LinkKind::Related, related.clone()),
            ];
            expected.sort_by(|a, b| a.1.cmp(&b.1));
            assert_eq!(links_of(&fx.db, &fx.task), expected, "{parent_first}");
        }
    }

    #[test]
    fn a_binned_tasks_links_should_block_nothing_while_it_is_in_the_bin() {
        let fx = fixture();
        let blocked = other_task(&fx, "Blocked");
        fx.db
            .add_task_link(
                &blocked,
                LinkKind::BlockedBy,
                &fx.task,
                None,
                Actor::SYSTEM,
                None,
            )
            .expect("link");
        assert!(fx.db.delete_task(&fx.task, Actor::SYSTEM).expect("delete"));
        let row = fx.db.task(&blocked).expect("read").expect("task");
        assert!(row.links.is_empty());
        assert!(links_of(&fx.db, &blocked).is_empty());
        assert!(
            mmap_get(&fx.db.db, LINKS_BY_TARGET, &fx.task)
                .expect("index")
                .is_empty()
        );
    }
}
