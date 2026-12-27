use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;

use chrono::Utc;
use uuid::Uuid;

use super::{
    AGENT_ROLE_GRANTS, AGENT_ROLES, AGENT_ROLES_BY_ACCOUNT, BOARDS, Bound, Db, DbContext, DbResult,
    GRANTS_BY_BOARD, GRANTS_BY_ROLE, IssuedRootRefusal, MAX_AGENT_ROLES_PER_ACCOUNT, OwnedBoard,
    QuotaExceeded, RoleTokenRefusal, WriteTxn, mmap_get, mmap_insert, mmap_remove, read_one,
    txn_account_tokens, txn_check_child_token, txn_check_issued_root_token, txn_create_token,
    txn_mmap_get, txn_read_one, txn_remove_token_from, txn_role_token_ids, write_one,
};
use crate::models::{AgentRoleGrantRow, AgentRoleRow, ApiTokenRecord, BoardRow, Hours, RoleStamp};
use crate::permissions::{Permission, STANDARD_ROLES, StandardKey, StandardRole};

/// Refusal of an agent role whose name another role of the account already holds.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct AgentRoleNameTaken;

impl fmt::Display for AgentRoleNameTaken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("another role of this account has that name")
    }
}

impl Error for AgentRoleNameTaken {}

/// The standard roles of an account after [`Db::ensure_standard_roles`].
#[derive(Clone, Debug)]
pub struct StandardRoles {
    /// The six standard roles, in the order of [`STANDARD_ROLES`].
    pub roles: Vec<AgentRoleRow>,
    /// The names of the roles the call created.
    pub created: Vec<String>,
}

/// Returns the key of the grant of `role_id` on `board_id` in [`AGENT_ROLE_GRANTS`].
fn grant_key(role_id: &str, board_id: &str) -> String {
    format!("{role_id}/{board_id}")
}

/// Refuses with [`AgentRoleNameTaken`] when a role of `account` other than `except` holds `name`,
/// read inside an open write transaction.
fn txn_refuse_taken_name(
    txn: &WriteTxn<'_>,
    account: &str,
    name: &str,
    except: Option<&str>,
) -> DbResult<()> {
    for id in txn_mmap_get(txn, AGENT_ROLES_BY_ACCOUNT, account)
        .context("Failed to list the roles of the account")?
    {
        if except == Some(id.as_str()) {
            continue;
        }
        let taken = txn_read_one::<AgentRoleRow>(txn, AGENT_ROLES, &id)
            .context("Failed to read the agent role")?
            .is_some_and(|role| role.name == name);
        if taken {
            return Err(Box::new(AgentRoleNameTaken));
        }
    }
    Ok(())
}

/// Stores the grant of `role_id` on `board_id` for `account` unless it exists, inside an open write
/// transaction.
fn txn_grant(txn: &WriteTxn<'_>, account: &str, role_id: &str, board_id: &str) -> DbResult<()> {
    let key = grant_key(role_id, board_id);
    if txn_read_one::<AgentRoleGrantRow>(txn, AGENT_ROLE_GRANTS, &key)
        .context("Failed to read the role grant")?
        .is_none()
    {
        let grant = AgentRoleGrantRow {
            account_id: account.to_string(),
            role_id: role_id.to_string(),
            board_id: board_id.to_string(),
        };
        write_one(txn, AGENT_ROLE_GRANTS, &key, &grant)
            .context("Failed to store the role grant")?;
        mmap_insert(txn, GRANTS_BY_BOARD, board_id, role_id)
            .context("Failed to index the grant by board")?;
        mmap_insert(txn, GRANTS_BY_ROLE, role_id, board_id)
            .context("Failed to index the grant by role")?;
    }
    Ok(())
}

/// Removes the grant of `role_id` on `board_id` and its index entries, inside an open write
/// transaction, and returns whether it existed.
fn txn_remove_grant(txn: &WriteTxn<'_>, role_id: &str, board_id: &str) -> DbResult<bool> {
    let removed = txn
        .open_table(AGENT_ROLE_GRANTS)
        .context("Failed to open the role grants table")?
        .remove(grant_key(role_id, board_id).as_str())
        .context("Failed to remove the role grant")?
        .is_some();
    mmap_remove(txn, GRANTS_BY_BOARD, board_id, role_id)
        .context("Failed to remove the role grant from its board index")?;
    mmap_remove(txn, GRANTS_BY_ROLE, role_id, board_id)
        .context("Failed to remove the role grant from its role index")?;
    Ok(removed)
}

/// Deletes the tokens issued as role `role_id` of `account` that reach `board_id`, or every token
/// issued as it when `board_id` is [`None`], with the tokens they issued, found through the role
/// and board index, inside an open write transaction. Returns how many live tokens it deleted.
fn txn_revoke_role_tokens(
    txn: &WriteTxn<'_>,
    account: &str,
    role_id: &str,
    board_id: Option<&str>,
) -> DbResult<u64> {
    let ids = txn_role_token_ids(txn, role_id, board_id)
        .context("Failed to list the tokens of the role")?;
    if ids.is_empty() {
        return Ok(0);
    }
    let tokens =
        txn_account_tokens(txn, account).context("Failed to list the tokens of the account")?;
    let mut removed = 0;
    for id in ids {
        removed += txn_remove_token_from(txn, account, &tokens, &id)
            .context("Failed to remove the token")?;
    }
    Ok(removed)
}

/// Removes every agent role's grant on board `board_id`, inside an open write transaction.
pub(crate) fn txn_remove_grants_of_board(txn: &WriteTxn<'_>, board_id: &str) -> DbResult<()> {
    for role_id in txn_mmap_get(txn, GRANTS_BY_BOARD, board_id)
        .context("Failed to list the grants of the board")?
    {
        txn_remove_grant(txn, &role_id, board_id).context("Failed to remove the role grant")?;
    }
    Ok(())
}

/// Creates every role of [`STANDARD_ROLES`] for `account` when it holds no role, with no board
/// granted, inside an open write transaction.
pub(crate) fn txn_seed_standard_roles(txn: &WriteTxn<'_>, account: &str) -> DbResult<()> {
    if !txn_mmap_get(txn, AGENT_ROLES_BY_ACCOUNT, account)
        .context("Failed to list the roles of the account")?
        .is_empty()
    {
        return Ok(());
    }
    let now = Utc::now().timestamp();
    for standard in STANDARD_ROLES {
        let role = new_agent_role(
            account,
            standard.name,
            standard.permissions(),
            Some(standard.key),
            now,
        );
        txn_insert_role(txn, &role).context("Failed to store the agent role")?;
    }
    Ok(())
}

/// Removes every agent role of `account` with its grants, inside an open write transaction.
pub(crate) fn txn_remove_agent_roles_of(txn: &WriteTxn<'_>, account: &str) -> DbResult<()> {
    for role_id in txn_mmap_get(txn, AGENT_ROLES_BY_ACCOUNT, account)
        .context("Failed to list the roles of the account")?
    {
        for board_id in txn_mmap_get(txn, GRANTS_BY_ROLE, &role_id)
            .context("Failed to list the boards of the role")?
        {
            txn_remove_grant(txn, &role_id, &board_id)
                .context("Failed to remove the role grant")?;
        }
        txn.open_table(AGENT_ROLES)
            .context("Failed to open the agent roles table")?
            .remove(role_id.as_str())
            .context("Failed to remove the agent role")?;
    }
    txn.open_multimap_table(AGENT_ROLES_BY_ACCOUNT)
        .context("Failed to open the roles by account table")?
        .remove_all(account)
        .context("Failed to remove the roles of the account")?;
    Ok(())
}

/// Returns `role` when it belongs to `account`, otherwise [`None`].
#[must_use]
fn owned_role(account: &str, role: Option<AgentRoleRow>) -> Option<AgentRoleRow> {
    role.filter(|role| role.account_id == account)
}

/// Returns agent role `id` when `account` holds it, read inside an open write transaction.
fn txn_owned_role(txn: &WriteTxn<'_>, account: &str, id: &str) -> DbResult<Option<AgentRoleRow>> {
    Ok(owned_role(
        account,
        txn_read_one::<AgentRoleRow>(txn, AGENT_ROLES, id)
            .context("Failed to read the agent role")?,
    ))
}

/// Refuses with [`QuotaExceeded`] when `held` agent roles already reach
/// [`MAX_AGENT_ROLES_PER_ACCOUNT`].
fn refuse_role_count(held: usize) -> DbResult<()> {
    if held >= MAX_AGENT_ROLES_PER_ACCOUNT {
        return Err(Box::new(QuotaExceeded {
            bound: Bound::AgentRoles,
            limit: MAX_AGENT_ROLES_PER_ACCOUNT as u64,
        }));
    }
    Ok(())
}

/// Returns a new agent role of `account` under a fresh id, named `name` and holding `permissions`,
/// with no grants and no issued tokens, and keyed as `standard` when it is a standard role.
#[must_use]
fn new_agent_role(
    account: &str,
    name: &str,
    permissions: BTreeSet<Permission>,
    standard: Option<StandardKey>,
    now: i64,
) -> AgentRoleRow {
    AgentRoleRow {
        id: Uuid::new_v4().to_string(),
        account_id: account.to_string(),
        name: name.to_string(),
        permissions,
        created_at: now,
        updated_at: now,
        issued: 0,
        standard,
        all: false,
    }
}

/// Stores `role` and indexes it under its account, inside an open write transaction.
fn txn_insert_role(txn: &WriteTxn<'_>, role: &AgentRoleRow) -> DbResult<()> {
    write_one(txn, AGENT_ROLES, &role.id, role).context("Failed to store the agent role")?;
    mmap_insert(txn, AGENT_ROLES_BY_ACCOUNT, &role.account_id, &role.id)
}

/// Returns the agent roles `account` holds, read inside an open write transaction.
fn txn_held_roles(txn: &WriteTxn<'_>, account: &str) -> DbResult<Vec<AgentRoleRow>> {
    let mut held = Vec::new();
    for id in txn_mmap_get(txn, AGENT_ROLES_BY_ACCOUNT, account)
        .context("Failed to list the roles of the account")?
    {
        held.extend(
            txn_read_one::<AgentRoleRow>(txn, AGENT_ROLES, &id)
                .context("Failed to read the agent role")?,
        );
    }
    Ok(held)
}

/// Returns each standard role that `held` lacks, in the order of [`STANDARD_ROLES`], with the name
/// its keyed role takes, where " (standard)" is added when another role holds the plain name.
/// Refuses with [`QuotaExceeded`] past [`MAX_AGENT_ROLES_PER_ACCOUNT`] and with
/// [`AgentRoleNameTaken`] when that name is taken, inside an open write transaction, and writes
/// nothing.
fn txn_missing_standard_roles(
    txn: &WriteTxn<'_>,
    account: &str,
    held: &[AgentRoleRow],
) -> DbResult<Vec<(&'static StandardRole, String)>> {
    let mut count = held.len();
    let mut missing = Vec::new();
    for standard in STANDARD_ROLES {
        if held.iter().any(|role| role.standard == Some(standard.key)) {
            continue;
        }
        refuse_role_count(count).context_with_cause("Failed to check the role count")?;
        count += 1;
        let name = if held.iter().any(|role| role.name == standard.name) {
            format!("{} (standard)", standard.name)
        } else {
            standard.name.to_string()
        };
        txn_refuse_taken_name(txn, account, &name, None)
            .context("Failed to check the role name")?;
        missing.push((standard, name));
    }
    Ok(missing)
}

impl Db {
    /// Returns agent role `id` of `account`, or [`None`] when the account holds no such role.
    pub fn agent_role(&self, account: &str, id: &str) -> DbResult<Option<AgentRoleRow>> {
        let role = read_one::<AgentRoleRow>(&self.db, AGENT_ROLES, id)
            .context("Failed to read the agent role")?;
        Ok(owned_role(account, role))
    }

    /// Returns the agent roles of `account`, by name.
    pub fn list_agent_roles(&self, account: &str) -> DbResult<Vec<AgentRoleRow>> {
        let mut roles = Vec::new();
        for id in mmap_get(&self.db, AGENT_ROLES_BY_ACCOUNT, account)
            .context("Failed to list the roles of the account")?
        {
            roles.extend(
                self.agent_role(account, &id)
                    .context("Failed to read the agent role")?,
            );
        }
        roles.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(roles)
    }

    /// Stores `record`, which names its parent, as a child token issued as agent role `role_id` of
    /// the account it belongs to, living `hours` from `now`, with the role's id and current name
    /// and the next `agent-N` label from the role's counter, and returns it as stored. It runs the
    /// checks of [`Db::create_child_api_token`] in the same write, and returns the refusal,
    /// storing nothing, when that account holds no such role or one of them fails. A failed store
    /// leaves the counter where it was, and a label is never issued twice.
    pub fn create_api_token_as_role(
        &self,
        role_id: &str,
        mut record: ApiTokenRecord,
        hours: Hours,
        now: i64,
    ) -> DbResult<Result<ApiTokenRecord, RoleTokenRefusal>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let Some(mut role) = txn_owned_role(&txn, &record.account_id, role_id)
            .context("Failed to read the agent role")?
        else {
            return Ok(Err(RoleTokenRefusal::UnknownRole));
        };
        if let Err(refusal) = txn_check_child_token(&txn, &mut record, hours, now)
            .context("Failed to check the child token")?
        {
            return Ok(Err(RoleTokenRefusal::Child(refusal)));
        }
        role.issued += 1;
        record.stamp = RoleStamp {
            role_id: Some(role.id.clone()),
            role_name: Some(role.name.clone()),
            label: Some(format!("agent-{}", role.issued)),
        };
        write_one(&txn, AGENT_ROLES, role_id, &role).context("Failed to store the agent role")?;
        txn_create_token(&txn, &record).context_with_cause("Failed to create the token")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(Ok(record))
    }

    /// Stores `record`, a token the account owner made, as issued as agent role `role_id` of the
    /// account it belongs to, with the role's id and current name and the next `agent-N` label from
    /// the role's counter, and returns it as stored. Returns [`None`], storing nothing, when that
    /// account holds no such role. A refused store leaves the counter where it was.
    pub fn create_owner_token_as_role(
        &self,
        role_id: &str,
        mut record: ApiTokenRecord,
    ) -> DbResult<Option<ApiTokenRecord>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let Some(mut role) = txn_owned_role(&txn, &record.account_id, role_id)
            .context("Failed to read the agent role")?
        else {
            return Ok(None);
        };
        role.issued += 1;
        record.stamp = RoleStamp {
            role_id: Some(role.id.clone()),
            role_name: Some(role.name.clone()),
            label: Some(format!("agent-{}", role.issued)),
        };
        write_one(&txn, AGENT_ROLES, role_id, &role).context("Failed to store the agent role")?;
        txn_create_token(&txn, &record).context_with_cause("Failed to create the token")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(Some(record))
    }

    /// Stores `record`, a root token an opted-in token made, as issued as agent role `role_id` of
    /// the account it belongs to, with the role's id and current name and the next `agent-N` label
    /// from the role's counter, and returns it as stored. It runs the checks of
    /// [`Db::create_issued_root_token`] in the same write, and returns the refusal, storing
    /// nothing, when that account holds no such role or one of them fails. A failed store leaves the
    /// counter where it was.
    ///
    /// # Errors
    ///
    /// The inner result holds an [`IssuedRootRefusal`] when the token or the role is refused. The
    /// outer one holds the database error, a name already taken or the token cap.
    pub fn create_issued_root_token_as_role(
        &self,
        role_id: &str,
        mut record: ApiTokenRecord,
        lifetime: Option<Hours>,
        now: i64,
    ) -> DbResult<Result<ApiTokenRecord, IssuedRootRefusal>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let Some(mut role) = txn_owned_role(&txn, &record.account_id, role_id)
            .context("Failed to read the agent role")?
        else {
            return Ok(Err(IssuedRootRefusal::UnknownRole));
        };
        if let Err(refusal) = txn_check_issued_root_token(&txn, &mut record, lifetime, now)
            .context("Failed to check the issued root token")?
        {
            return Ok(Err(refusal));
        }
        role.issued += 1;
        record.stamp = RoleStamp {
            role_id: Some(role.id.clone()),
            role_name: Some(role.name.clone()),
            label: Some(format!("agent-{}", role.issued)),
        };
        write_one(&txn, AGENT_ROLES, role_id, &role).context("Failed to store the agent role")?;
        txn_create_token(&txn, &record).context_with_cause("Failed to store the token")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(Ok(record))
    }

    /// Returns the ids of the boards agent role `id` is granted on, sorted.
    pub fn agent_role_boards(&self, id: &str) -> DbResult<Vec<String>> {
        let mut boards = mmap_get(&self.db, GRANTS_BY_ROLE, id)
            .context("Failed to list the boards of the role")?;
        boards.sort();
        Ok(boards)
    }

    /// Stores a new agent role for `account` under a fresh id, and refuses it with
    /// [`AgentRoleNameTaken`] while another role holds the name, or with [`QuotaExceeded`] while
    /// the account holds [`MAX_AGENT_ROLES_PER_ACCOUNT`]. The role holds the all grant when `all`
    /// is set.
    pub fn create_agent_role(
        &self,
        account: &str,
        name: &str,
        permissions: BTreeSet<Permission>,
        all: bool,
    ) -> DbResult<AgentRoleRow> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        refuse_role_count(
            txn_mmap_get(&txn, AGENT_ROLES_BY_ACCOUNT, account)
                .context("Failed to list the roles of the account")?
                .len(),
        )
        .context_with_cause("Failed to check the role count")?;
        txn_refuse_taken_name(&txn, account, name, None)
            .context("Failed to check the role name")?;
        let mut role = new_agent_role(account, name, permissions, None, Utc::now().timestamp());
        role.all = all;
        txn_insert_role(&txn, &role).context("Failed to store the agent role")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(role)
    }

    /// Renames agent role `id` of `account` and replaces its template where `name` and
    /// `permissions` are set, and returns it as stored, or [`None`] when the account holds no such
    /// role. A name another role holds is refused with [`AgentRoleNameTaken`]. Sets or clears the
    /// all grant where `all` is set.
    pub fn update_agent_role(
        &self,
        account: &str,
        id: &str,
        name: Option<&str>,
        permissions: Option<BTreeSet<Permission>>,
        all: Option<bool>,
    ) -> DbResult<Option<AgentRoleRow>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let Some(mut role) =
            txn_owned_role(&txn, account, id).context("Failed to read the agent role")?
        else {
            return Ok(None);
        };
        if let Some(name) = name {
            txn_refuse_taken_name(&txn, account, name, Some(id))
                .context("Failed to check the role name")?;
            role.name = name.to_string();
        }
        if let Some(permissions) = permissions {
            role.permissions = permissions;
        }
        if let Some(all) = all {
            role.all = all;
        }
        role.updated_at = Utc::now().timestamp();
        write_one(&txn, AGENT_ROLES, id, &role).context("Failed to store the agent role")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(Some(role))
    }

    /// Grants agent role `role_id` of `account` on board `board_id` of the same account, and does
    /// nothing when it holds the grant already. Returns `false` when the account holds no such role
    /// or board.
    pub fn grant_agent_role(&self, account: &str, role_id: &str, board_id: &str) -> DbResult<bool> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let role =
            txn_owned_role(&txn, account, role_id).context("Failed to read the agent role")?;
        let board =
            txn_read_one::<BoardRow>(&txn, BOARDS, board_id).context("Failed to read the board")?;
        if role.is_none() || !board.is_some_and(|board| board.owner_id == account) {
            return Ok(false);
        }
        txn_grant(&txn, account, role_id, board_id)
            .context("Failed to grant the role on the board")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(true)
    }

    /// Creates each standard role `account` lacks a keyed role for, from [`STANDARD_ROLES`], leaves
    /// every role it holds as it is, and grants every board in `boards` to all six, in one
    /// transaction. A custom role that holds a standard name stays as it is, and the keyed role is
    /// named with " (standard)" added. Returns [`None`], storing nothing, when a board is gone or no
    /// longer owned by `account`, as read inside the write transaction. A role count past
    /// [`MAX_AGENT_ROLES_PER_ACCOUNT`] is refused with [`QuotaExceeded`].
    pub fn ensure_standard_roles(
        &self,
        account: &str,
        boards: &[OwnedBoard],
    ) -> DbResult<Option<StandardRoles>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        for board in boards {
            let owned = txn_read_one::<BoardRow>(&txn, BOARDS, &board.row().id)
                .context("Failed to read the board")?
                .is_some_and(|row| row.owner_id == account);
            if !owned {
                return Ok(None);
            }
        }
        let mut stored =
            txn_held_roles(&txn, account).context("Failed to list the roles of the account")?;
        let missing = txn_missing_standard_roles(&txn, account, &stored)
            .context_with_cause("Failed to find the missing standard roles")?;
        let now = Utc::now().timestamp();
        let mut created = Vec::new();
        for (standard, name) in missing {
            let role = new_agent_role(
                account,
                &name,
                standard.permissions(),
                Some(standard.key),
                now,
            );
            txn_insert_role(&txn, &role).context("Failed to store the agent role")?;
            created.push(role.name.clone());
            stored.push(role);
        }
        let roles: Vec<AgentRoleRow> = STANDARD_ROLES
            .iter()
            .filter_map(|standard| {
                stored
                    .iter()
                    .find(|role| role.standard == Some(standard.key))
                    .cloned()
            })
            .collect();
        for role in &roles {
            for board in boards {
                txn_grant(&txn, account, &role.id, &board.row().id)
                    .context("Failed to grant the role on the board")?;
            }
        }
        txn.commit().context("Failed to commit the transaction")?;
        Ok(Some(StandardRoles { roles, created }))
    }

    /// Revokes agent role `role_id` of `account` on board `board_id`, and in the same write
    /// deletes the tokens issued as the role that reach the board and the tokens they issued.
    /// Returns how many live tokens it deleted, or [`None`] when the account holds no such role or
    /// the role held no such grant.
    pub fn revoke_agent_role(
        &self,
        account: &str,
        role_id: &str,
        board_id: &str,
    ) -> DbResult<Option<u64>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let held = txn_owned_role(&txn, account, role_id)
            .context("Failed to read the agent role")?
            .is_some();
        if !held
            || !txn_remove_grant(&txn, role_id, board_id)
                .context("Failed to revoke the role on the board")?
        {
            return Ok(None);
        }
        let removed = txn_revoke_role_tokens(&txn, account, role_id, Some(board_id))
            .context("Failed to revoke the tokens of the role")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(Some(removed))
    }

    /// Deletes the tokens issued as role `role_id` of `account` that reach any board in
    /// `board_ids`, or every token issued as it when `board_ids` is [`None`], with the tokens they
    /// issued, and keeps the role and its grants. All boards go in one write, so a failure on one
    /// deletes nothing. A token that reaches several boards is deleted on the first and counts
    /// once. Returns how many live tokens it deleted, or [`None`] when the account holds no such
    /// role.
    pub fn revoke_role_tokens(
        &self,
        account: &str,
        role_id: &str,
        board_ids: Option<&[&str]>,
    ) -> DbResult<Option<u64>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let held = txn_owned_role(&txn, account, role_id)
            .context("Failed to read the agent role")?
            .is_some();
        if !held {
            return Ok(None);
        }
        let removed = match board_ids {
            Some(board_ids) => {
                let mut removed = 0;
                for board_id in board_ids {
                    removed += txn_revoke_role_tokens(&txn, account, role_id, Some(board_id))
                        .context("Failed to revoke the tokens of the role")?;
                }
                removed
            }
            None => txn_revoke_role_tokens(&txn, account, role_id, None)
                .context("Failed to revoke the tokens of the role")?,
        };
        txn.commit().context("Failed to commit the transaction")?;
        Ok(Some(removed))
    }

    /// Deletes agent role `role_id` of `account` with its grants and index rows, and in the same
    /// write every token issued as it and the tokens they issued. Returns how many live tokens it
    /// deleted, or [`None`] when the account holds no such role.
    pub fn delete_agent_role(&self, account: &str, role_id: &str) -> DbResult<Option<u64>> {
        let txn = self
            .db
            .begin_write()
            .context("Failed to begin a write transaction")?;
        let held = txn_owned_role(&txn, account, role_id)
            .context("Failed to read the agent role")?
            .is_some();
        if !held {
            return Ok(None);
        }
        let removed = txn_revoke_role_tokens(&txn, account, role_id, None)
            .context("Failed to revoke the tokens of the role")?;
        for board_id in txn_mmap_get(&txn, GRANTS_BY_ROLE, role_id)
            .context("Failed to list the boards of the role")?
        {
            txn_remove_grant(&txn, role_id, &board_id)
                .context("Failed to remove the role grant")?;
        }
        txn.open_table(AGENT_ROLES)
            .context("Failed to open the agent roles table")?
            .remove(role_id)
            .context("Failed to remove the agent role")?;
        mmap_remove(&txn, AGENT_ROLES_BY_ACCOUNT, account, role_id)
            .context("Failed to remove the agent role from its account index")?;
        txn.commit().context("Failed to commit the transaction")?;
        Ok(Some(removed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::support::drop_seeded_roles;

    #[test]
    fn ensure_standard_roles_should_leave_a_custom_role_with_a_standard_name_alone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let account = db.create_user("owner").expect("account");
        drop_seeded_roles(&db, &account);
        let held = BTreeSet::from([Permission::TasksRead, Permission::TasksEdit]);
        let custom = db
            .create_agent_role(account.as_str(), "reviewer", held.clone(), false)
            .expect("custom");
        let key = STANDARD_ROLES
            .iter()
            .find(|standard| standard.name == "reviewer")
            .expect("reviewer")
            .key;

        let standard = db
            .ensure_standard_roles(account.as_str(), &[])
            .expect("ensure")
            .expect("no board to recheck");
        assert_eq!(standard.roles.len(), STANDARD_ROLES.len());
        assert_eq!(standard.created.len(), STANDARD_ROLES.len());
        assert!(
            standard
                .created
                .contains(&"reviewer (standard)".to_string())
        );
        assert!(standard.roles.iter().all(|role| role.id != custom.id));
        let keyed = standard
            .roles
            .iter()
            .find(|role| role.standard == Some(key))
            .expect("keyed reviewer");
        assert_eq!(keyed.name, "reviewer (standard)");

        let listed = db.list_agent_roles(account.as_str()).expect("roles");
        let kept = listed
            .iter()
            .find(|role| role.id == custom.id)
            .expect("custom role");
        assert_eq!(kept.name, "reviewer");
        assert_eq!(kept.permissions, held);
        assert!(kept.standard.is_none());

        let again = db
            .ensure_standard_roles(account.as_str(), &[])
            .expect("ensure again")
            .expect("no board to recheck");
        assert!(again.created.is_empty());
        assert!(again.roles.iter().any(|role| role.id == keyed.id));
    }

    #[test]
    fn ensure_standard_roles_should_store_nothing_for_a_board_deleted_after_its_proof() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let account = db.create_user("owner").expect("account");
        let board_id = db.create_board(&account, "gone").expect("board");
        let proof = db
            .account(&account)
            .board(&board_id)
            .expect("read")
            .expect("owned");
        let roles_before = db.list_agent_roles(account.as_str()).expect("roles").len();
        db.delete_board(&board_id).expect("delete");

        let standard = db
            .ensure_standard_roles(account.as_str(), &[proof])
            .expect("ensure");
        assert!(standard.is_none());
        let roles = db.list_agent_roles(account.as_str()).expect("roles");
        assert_eq!(roles.len(), roles_before);
        for role in roles {
            let boards = db.agent_role_boards(&role.id).expect("grants");
            assert!(!boards.contains(&board_id));
        }
    }
}
