use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs::File;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use axum::extract::{FromRequestParts, MatchedPath};
use axum::http::request::Parts;
use axum::response::Response;
use chrono::{Local, Utc};
use redb::{ReadTransaction, ReadableTable};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::sync::watch;

use super::{
    AccountDeleteOutcome, AccountImport, Addressee, AnswerOwner, AppState, BIN, BOARDS,
    BOARDS_BY_OWNER, BoardCopy, BoardImport, BoardMember, BoardSnapshot, BookmarkAdd,
    BookmarkPatch, BulkDeleted, BulkMove, BulkMoved, BulkWrite, COLUMNS, COLUMNS_BY_BOARD, Change,
    ChangeOutcome, ChildLinks, ChildTokenRefusal, ColorDeleteOutcome, ColumnDeleteOutcome,
    ColumnKind, ColumnMove, ColumnPatch, CommentEditor, CommentWrite, Commit, CopiedBoard,
    CopyTasks, Db, DbContext, DbResult, DeviceGrant, EntryEdit, EpicCloseOutcome, EventRead,
    ExportTemplateAdd, ExportTemplatePatch, FIELD_DEFS, FeedAdd, FencedWrite, FieldCreateOutcome,
    GrabRequest, GroupWrite, INBOUND_ADDRESSES, InboundPresets, Incoming, IssuedInbound,
    IssuedRootRefusal, LINKS_BY_TARGET, LabelAdd, LabelRename, LinkAddOutcome, LinkDeleteOutcome,
    LinkEdit, LinkRefusal, LinkRetype, LinkRetypeOutcome, LinkedChange, MemberSet, MoveGuards,
    MoveOutcome, NewComment, NewInbound, NewTaskPlacement, NewTimeEntry, NewWebhook, NewWidget,
    NotificationPage, OpenQuestion, OwnerChange, OwnerOutcome, PasskeyAddOutcome,
    PasskeyDeleteOutcome, ProposalClaim, PurgeOutcome, QuestionGuard, QuestionMove, QuestionReader,
    QuestionWrite, Reads, RestoreOutcome, RoleTokenRefusal, Rows, SWIMLANES, SavedTemplate,
    SessionEndOutcome, SessionListing, SessionToken, StandardRoles, SwimlaneDeleteOutcome,
    SwimlaneMergeOutcome, SwimlanePatch, SwimlaneUpdateOutcome, TASK_COLORS, TASKS,
    TASKS_BY_COLUMN, TIME_ENTRIES, TaskContext, TaskCreated, TemplateDeleteOutcome, TokenEdit,
    UmbrellaChange, WEBHOOKS, WebhookPatch, WidgetAdded, WidgetEdit, WidgetsReordered, WipCheck,
    first_board, index_in, link_event_target, links_blocked_in, no_signed_in_account, read_in,
    redacted_history, role_in, task_role_in,
};
use crate::auth::{
    AuthUser, TokenGrant, account_pending, new_api_token_record, required_permission, required_role,
};
use crate::models::{
    AccountId, AccountStatus, ActiveTimer, Actor, AgentRoleRow, ApiTokenRecord, Avatar, BinRow,
    BoardAccess, BoardRole, BoardRow, BoardTemplateRow, ColorRow, ColumnRow, CommentQuestion,
    CoverChange, DashboardRow, DashboardWidget, DeviceAuthRow, EntryKind, EscalationTier,
    EventKind, ExportTemplate, FieldDefRow, Hours, InboundAddressRow, LimitGroup, LinkKind,
    Numbering, OWNER_ADDRESSEE, OwnerHolder, ParentToken, PasskeyRow, ProposalResolution,
    PruneNotice, QuestionAnswer, RecoveryCodeRow, ReportBookmark, SeatSlot, Settings, SwimlaneRow,
    TaskAttachment, TaskBrief, TaskCard, TaskComment, TaskEvent, TaskHead, TaskLink, TaskRow,
    TimeEntryRow, UserRow, WebhookRow, WriterKind,
};
use crate::permissions::Permission;

/// A board of the account that lies outside the token's assigned set, which the API answers with
/// a 403 `permission_denied` naming the board.
#[derive(Clone, Debug)]
pub struct BoardDenied {
    /// The board the token is not assigned to.
    pub board_id: String,
    /// The permission the refused route needs.
    pub permission: Permission,
}

impl fmt::Display for BoardDenied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "token is not assigned to board {}", self.board_id)
    }
}

impl std::error::Error for BoardDenied {}

/// What a comment id lookup reads of a task row.
#[derive(Deserialize)]
struct CommentIds {
    /// The column the task sits in.
    column_id: String,
    /// The ids of the task's comments.
    #[serde(default)]
    comments: Vec<CommentId>,
}

/// The id of one comment.
#[derive(Deserialize)]
struct CommentId {
    /// The comment id.
    id: String,
}

/// A board the account holds a role on that does not allow the route, which the API answers with
/// a 403.
#[derive(Clone, Debug)]
pub struct RoleDenied {
    /// The board whose role falls short.
    pub board_id: String,
    /// The lowest role the refused route needs.
    pub needs: BoardRole,
}

impl fmt::Display for RoleDenied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "your role on board {} is below the {} role this route needs",
            self.board_id,
            self.needs.as_str()
        )
    }
}

impl std::error::Error for RoleDenied {}

/// A row the bound account owns, checked in the read transaction that loaded it, so a mutation
/// that takes it can only reach that account's data.
#[derive(Clone, Debug)]
pub struct Owned<T>(T);

impl<T> Owned<T> {
    /// Returns the owned row.
    #[must_use]
    pub fn row(&self) -> &T {
        &self.0
    }

    /// Returns the row, giving up the proof.
    #[must_use]
    pub fn into_row(self) -> T {
        self.0
    }
}

/// A board the bound account owns.
pub type OwnedBoard = Owned<BoardRow>;

/// A column on a board the bound account owns.
pub type OwnedColumn = Owned<ColumnRow>;

/// A swimlane on a board the bound account owns.
pub type OwnedSwimlane = Owned<SwimlaneRow>;

/// A task color on a board the bound account owns.
pub type OwnedColor = Owned<ColorRow>;

/// A custom field on a board the bound account owns.
pub type OwnedField = Owned<FieldDefRow>;

/// A webhook on a board the bound account owns.
pub type OwnedWebhook = Owned<WebhookRow>;

/// An inbound address on a board the bound account owns.
pub type OwnedInbound = Owned<InboundAddressRow>;

/// A time entry the bound account logged.
pub type OwnedEntry = Owned<TimeEntryRow>;

/// A dashboard the bound account holds.
pub type OwnedDashboard = Owned<DashboardRow>;

/// A template the bound account may use: a built-in one, or one it saved.
pub type OwnedTemplate = Owned<BoardTemplateRow>;

/// A deleted task in the recycle bin of a board the bound account owns.
#[derive(Clone, Debug)]
pub struct OwnedBinned {
    /// The stored row.
    row: BinRow,
}

impl OwnedBinned {
    /// Returns the task's id.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.row.task.id
    }

    /// Returns the id of the board the task was deleted from.
    #[must_use]
    pub fn board_id(&self) -> &str {
        &self.row.board_id
    }

    /// Returns the task as it was when it was deleted.
    #[must_use]
    pub fn task(&self) -> &TaskRow {
        &self.row.task
    }
}

/// A task on a board the bound account owns, with that board's id.
#[derive(Clone, Debug)]
pub struct OwnedTask {
    /// The task row.
    row: TaskRow,
    /// The board the task sits on.
    board_id: String,
}

impl OwnedTask {
    /// Returns the id of the board the task sits on.
    #[must_use]
    pub fn board_id(&self) -> &str {
        &self.board_id
    }

    /// Returns the owned task row.
    #[must_use]
    pub fn row(&self) -> &TaskRow {
        &self.row
    }

    /// Returns the task row, giving up the proof.
    #[must_use]
    pub fn into_row(self) -> TaskRow {
        self.row
    }
}

/// A child task as its umbrella lists it.
#[derive(Clone, Debug)]
pub struct ChildRef {
    /// The child's id.
    pub id: String,
    /// The child's name.
    pub name: String,
    /// The board the child sits on.
    pub board_id: Option<String>,
    /// The name of that board.
    pub board_name: Option<String>,
    /// The name of the column the child sits in.
    pub column_name: String,
    /// Whether that column is a done column.
    pub done: bool,
    /// The child's legacy size in pomodori.
    pub size: i64,
}

/// A task another task is related to, as the Relations section lists it.
#[derive(Clone, Debug)]
pub struct RelationRef {
    /// The link that relates the two tasks.
    pub link_id: String,
    /// The relation as the listing task sees it.
    pub kind: LinkKind,
    /// The other task's id.
    pub id: String,
    /// The other task's name.
    pub name: String,
    /// The board the other task sits on.
    pub board_id: Option<String>,
    /// The name of the column the other task sits in.
    pub column_name: String,
    /// The id of that column.
    pub column_id: String,
    /// The position of that column on its board.
    pub column_position: i64,
    /// The other task's color id.
    pub color_id: Option<String>,
    /// The other task's legacy size.
    pub size: i64,
}

/// The umbrella a child is part of.
#[derive(Clone, Debug)]
pub struct UmbrellaRef {
    /// The umbrella's id.
    pub id: String,
    /// The umbrella's name.
    pub name: String,
    /// The board the umbrella sits on.
    pub board_id: Option<String>,
    /// The umbrellas from the root down to this one, which comes last.
    pub path: Vec<UmbrellaPart>,
}

/// One umbrella on the path above a child.
#[derive(Clone, Debug)]
pub struct UmbrellaPart {
    /// The umbrella's id.
    pub id: String,
    /// The umbrella's name.
    pub name: String,
    /// The board the umbrella sits on.
    pub board_id: Option<String>,
    /// The name of that board.
    pub board_name: Option<String>,
}

/// Returns the id of the umbrella the `parent` link of `head` names, if it has one.
fn parent_target(head: &TaskHead) -> Option<String> {
    head.links
        .iter()
        .find(|link| link.kind == LinkKind::Parent)
        .map(|link| link.target_id.clone())
}

/// The reads of the tasks links name, made through one read transaction for one request, which
/// read each task, column and board once, however many links name it. Only the tasks and boards
/// the bound account owns and its token reaches are found.
pub struct LinkReads {
    /// The read transaction every read goes through.
    txn: ReadTransaction,
    /// The database, which records that a board was used.
    db: Db,
    /// The account whose tasks and boards are found.
    account: AccountId,
    /// The boards found among the account's.
    access: BoardAccess,
    /// Whether reading a task on a board records that the board was used.
    record_use: bool,
    /// What links read of each task, by task id, absent for a missing task or another account's.
    heads: HashMap<String, Option<TaskHead>>,
    /// The board each column sits on, by column id, absent for another account's.
    boards: HashMap<String, Option<String>>,
    /// The name of each board, by board id, absent for another account's.
    board_names: HashMap<String, Option<String>>,
    /// Whether each task a link names sits in a column that is not done, by task id.
    open: HashMap<String, bool>,
}

impl fmt::Debug for LinkReads {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LinkReads")
            .field("account", &self.account)
            .finish_non_exhaustive()
    }
}

impl LinkReads {
    /// Returns what links read of task `id`, when the account owns its board.
    pub fn head(&mut self, id: &str) -> DbResult<Option<&TaskHead>> {
        if !self.heads.contains_key(id) {
            let head = match read_in::<TaskHead>(&self.txn, TASKS, id)
                .context("Failed to read the task")?
            {
                Some(head)
                    if self
                        .column_board(&head.column_id)
                        .context("Failed to find the board of the column")?
                        .is_some() =>
                {
                    Some(head)
                }
                _ => None,
            };
            self.heads.insert(id.to_string(), head);
        }
        Ok(self.heads.get(id).and_then(Option::as_ref))
    }

    /// Returns every task on board `board_id` read as `T` from this snapshot, in no set order.
    /// Returns none when the account holds no role on the board or the token does not reach it.
    pub fn board_tasks<T: DeserializeOwned>(&self, board_id: &str) -> DbResult<Vec<T>> {
        if !self.access.allows(board_id)
            || role_in(&self.txn, &self.account, board_id)
                .context("Failed to check the board role")?
                .is_none()
        {
            return Ok(Vec::new());
        }
        let mut tasks = Vec::new();
        for column_id in index_in(&self.txn, COLUMNS_BY_BOARD, board_id)
            .context("Failed to list the board columns")?
        {
            for task_id in index_in(&self.txn, TASKS_BY_COLUMN, &column_id)
                .context("Failed to list the column tasks")?
            {
                if let Some(task) =
                    read_in::<T>(&self.txn, TASKS, &task_id).context("Failed to read the task")?
                {
                    tasks.push(task);
                }
            }
        }
        Ok(tasks)
    }

    /// Returns the board column `id` sits on, when the account owns it, and records that the board
    /// was used.
    fn column_board(&mut self, id: &str) -> DbResult<Option<String>> {
        if let Some(board) = self.boards.get(id) {
            return Ok(board.clone());
        }
        let board = match read_in::<ColumnRow>(&self.txn, COLUMNS, id)
            .context("Failed to read the column")?
        {
            Some(column)
                if self.access.allows(&column.board_id)
                    && role_in(&self.txn, &self.account, &column.board_id)
                        .context("Failed to check the board role")?
                        .is_some() =>
            {
                if self.record_use {
                    self.db
                        .touch_board(&column.board_id, Utc::now().timestamp());
                }
                Some(column.board_id)
            }
            _ => None,
        };
        self.boards.insert(id.to_string(), board.clone());
        Ok(board)
    }

    /// Returns the board task `id` sits on, when the account owns it.
    pub fn task_board(&mut self, id: &str) -> DbResult<Option<String>> {
        let Some(column) = self
            .head(id)
            .context("Failed to read the task")?
            .map(|head| head.column_id.clone())
        else {
            return Ok(None);
        };
        self.column_board(&column)
    }

    /// Returns the name of board `id`, when the account owns it.
    pub fn board_name(&mut self, id: &str) -> DbResult<Option<String>> {
        if let Some(name) = self.board_names.get(id) {
            return Ok(name.clone());
        }
        let name = if self.access.allows(id)
            && role_in(&self.txn, &self.account, id)
                .context("Failed to check the board role")?
                .is_some()
        {
            read_in::<BoardRow>(&self.txn, BOARDS, id)
                .context("Failed to read the board")?
                .map(|board| board.name)
        } else {
            None
        };
        self.board_names.insert(id.to_string(), name.clone());
        Ok(name)
    }

    /// Returns the name of board `id` when one is given and the account owns it.
    fn named_board(&mut self, id: Option<&str>) -> DbResult<Option<String>> {
        match id {
            Some(id) => self.board_name(id),
            None => Ok(None),
        }
    }

    /// Returns task `id`'s links as seen from it, as [`Db::list_task_links`] lists them, without
    /// a link to a task outside the token's set. A task the account does not own has none.
    pub fn task_links(&mut self, id: &str) -> DbResult<Vec<TaskLink>> {
        let Some(mut links) = self
            .head(id)
            .context("Failed to read the task")?
            .map(|head| head.links.clone())
        else {
            return Ok(Vec::new());
        };
        for holder_id in
            index_in(&self.txn, LINKS_BY_TARGET, id).context("Failed to list the task links")?
        {
            let Some(holder) = self
                .head(&holder_id)
                .context("Failed to read the linked task")?
            else {
                continue;
            };
            for link in holder.links.iter().filter(|link| link.target_id == id) {
                links.push(TaskLink {
                    kind: link.kind.seen_by_target(),
                    target_id: holder.id.clone(),
                    ..link.clone()
                });
            }
        }
        links.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        for link in &mut links {
            link.board_id = self
                .task_board(&link.target_id)
                .context("Failed to find the board of the task")?;
        }
        links.retain(|link| link.board_id.is_some());
        Ok(links)
    }

    /// Returns whether the token may read `event`: a link event that names a task outside its set
    /// stays hidden.
    fn shows_event(&mut self, event: &TaskEvent) -> DbResult<bool> {
        let Some(target) = link_event_target(event) else {
            return Ok(true);
        };
        if matches!(self.access, BoardAccess::Only(_)) {
            return Ok(self
                .head(target)
                .context("Failed to read the task")?
                .is_some());
        }
        let exists = read_in::<TaskHead>(&self.txn, TASKS, target)
            .context("Failed to read the task")?
            .is_some();
        Ok(!exists
            || self
                .head(target)
                .context("Failed to read the task")?
                .is_some())
    }

    /// Returns whether column `id` sits on a board of the account that lies outside the token's
    /// set. A column that no longer exists counts as outside it.
    fn column_outside_set(&mut self, id: &str) -> DbResult<bool> {
        let Some(column) =
            read_in::<ColumnRow>(&self.txn, COLUMNS, id).context("Failed to read the column")?
        else {
            return Ok(true);
        };
        Ok(!self.access.allows(&column.board_id)
            && role_in(&self.txn, &self.account, &column.board_id)
                .context("Failed to check the board role")?
                .is_some())
    }

    /// Returns how many children of task `id` sit on boards of the account that lie outside the
    /// token's set. It names none of them, and a related or blocking link never counts.
    pub fn hidden_children(&mut self, id: &str) -> DbResult<usize> {
        let mut hidden = 0;
        let holders = index_in(&self.txn, LINKS_BY_TARGET, id)
            .context("Failed to list the tasks that link to the task")?;
        for holder_id in holders {
            let Some(holder) = read_in::<TaskHead>(&self.txn, TASKS, &holder_id)
                .context("Failed to read a task that links to the task")?
            else {
                continue;
            };
            let links = holder
                .links
                .iter()
                .filter(|link| {
                    link.target_id == id && link.kind.seen_by_target() == LinkKind::Child
                })
                .count();
            if links == 0 {
                continue;
            }
            let outside = self
                .column_outside_set(&holder.column_id)
                .context("Failed to check the board of a child")?;
            if outside {
                hidden += links;
            }
        }
        Ok(hidden)
    }

    /// Returns the children named by the `child` links among `links`, in link order. A child the
    /// account does not own is left out.
    pub fn children(&mut self, links: &[TaskLink]) -> DbResult<Vec<ChildRef>> {
        let mut children = Vec::new();
        for link in links.iter().filter(|link| link.kind == LinkKind::Child) {
            let Some(head) = self
                .head(&link.target_id)
                .context("Failed to read the linked task")?
                .cloned()
            else {
                continue;
            };
            let Some(column) = read_in::<ColumnRow>(&self.txn, COLUMNS, &head.column_id)
                .context("Failed to read the column")?
            else {
                continue;
            };
            let board_name = self
                .named_board(link.board_id.as_deref())
                .context("Failed to read the board name")?;
            children.push(ChildRef {
                id: head.id,
                name: head.name,
                board_id: link.board_id.clone(),
                board_name,
                column_name: column.name,
                done: column.is_done,
                size: head.size,
            });
        }
        Ok(children)
    }

    /// Returns the tasks the `blocked_by`, `blocks` and `related` links among `links` name, in
    /// link order. A task the account does not own is left out.
    pub fn relations(&mut self, links: &[TaskLink]) -> DbResult<Vec<RelationRef>> {
        let mut relations = Vec::new();
        for link in links.iter().filter(|link| {
            matches!(
                link.kind,
                LinkKind::BlockedBy | LinkKind::Blocks | LinkKind::Related
            )
        }) {
            let Some(head) = self
                .head(&link.target_id)
                .context("Failed to read the linked task")?
                .cloned()
            else {
                continue;
            };
            let Some(column) = read_in::<ColumnRow>(&self.txn, COLUMNS, &head.column_id)
                .context("Failed to read the column")?
            else {
                continue;
            };
            relations.push(RelationRef {
                link_id: link.id.clone(),
                kind: link.kind,
                id: head.id,
                name: head.name,
                board_id: link.board_id.clone(),
                column_name: column.name,
                column_id: column.id,
                column_position: column.position,
                color_id: head.color_id,
                size: head.size,
            });
        }
        Ok(relations)
    }

    /// Returns the umbrella named by the `parent` link among `links`, when the account owns it.
    pub fn umbrella(&mut self, links: &[TaskLink]) -> DbResult<Option<UmbrellaRef>> {
        let Some(link) = links.iter().find(|link| link.kind == LinkKind::Parent) else {
            return Ok(None);
        };
        let Some(head) = self
            .head(&link.target_id)
            .context("Failed to read the linked task")?
            .cloned()
        else {
            return Ok(None);
        };
        let board_name = self
            .named_board(link.board_id.as_deref())
            .context("Failed to read the board name")?;
        let mut path = vec![UmbrellaPart {
            id: head.id.clone(),
            name: head.name.clone(),
            board_id: link.board_id.clone(),
            board_name,
        }];
        let mut seen = HashSet::from([head.id.clone()]);
        let mut above_id = parent_target(&head);
        while let Some(id) = above_id.take() {
            if !seen.insert(id.clone()) {
                break;
            }
            let Some(ancestor) = self.head(&id).context("Failed to read the task")?.cloned() else {
                break;
            };
            let board_id = self
                .task_board(&id)
                .context("Failed to find the board of the task")?;
            let board_name = self
                .named_board(board_id.as_deref())
                .context("Failed to read the board name")?;
            path.push(UmbrellaPart {
                board_id,
                board_name,
                id: ancestor.id.clone(),
                name: ancestor.name.clone(),
            });
            above_id = parent_target(&ancestor);
        }
        path.reverse();
        Ok(Some(UmbrellaRef {
            id: head.id,
            name: head.name,
            board_id: link.board_id.clone(),
            path,
        }))
    }

    /// Returns true when a `blocked_by` link among `links` names a task in a column that is not
    /// done, or an epic in a done column with an open child.
    pub fn blocked(&mut self, links: &[TaskLink]) -> DbResult<bool> {
        if matches!(self.access, BoardAccess::All) {
            return links_blocked_in(&self.txn, links, &mut self.open);
        }
        let mut visible = Vec::new();
        for link in links {
            if self
                .head(&link.target_id)
                .context("Failed to read the linked task")?
                .is_some()
            {
                visible.push(link.clone());
            }
        }
        links_blocked_in(&self.txn, &visible, &mut self.open)
    }
}

/// Data access bound to one account.
///
/// Every getter checks, in the read transaction that loads the row, that the account owns it, and
/// answers [`None`] for another account's row exactly as for a missing one. A row on a board
/// outside the token's set is refused with [`BoardDenied`]. Lists hold only the account's rows on
/// boards in that set. Every mutation takes an [`Owned`] proof or an [`OwnedTask`].
#[derive(Clone, Debug)]
pub struct AccountDb {
    /// The database the handle reads and writes.
    db: Db,
    /// The account every row the handle loads belongs to.
    account: AccountId,
    /// The boards of the account the handle reaches.
    boards: BoardAccess,
    /// The permission a [`BoardDenied`] names.
    permission: Permission,
    /// The lowest role on a board that the route behind the handle accepts.
    needs: BoardRole,
    /// The API token behind the handle, whose set a board it creates joins.
    token_id: Option<String>,
    /// Serializes this account's timer reads and writes.
    timer_gate: Arc<Mutex<()>>,
}

impl Db {
    /// Returns the handle bound to `account`, which reaches every board it owns.
    #[must_use]
    pub fn account(&self, account: &AccountId) -> AccountDb {
        AccountDb {
            timer_gate: self.timer_gate(account),
            db: self.clone(),
            account: account.clone(),
            boards: BoardAccess::All,
            permission: Permission::BoardsRead,
            needs: BoardRole::Owner,
            token_id: None,
        }
    }

    /// Returns the handle bound to the account of `user`, held to the boards of its credential.
    /// A refusal names `permission`.
    #[must_use]
    pub fn account_of(&self, user: &AuthUser, permission: Permission) -> AccountDb {
        AccountDb {
            boards: user.boards().clone(),
            permission,
            token_id: user.token_id.clone(),
            ..self.account(user.account_id())
        }
    }
}

#[axum::async_trait]
impl FromRequestParts<AppState> for AccountDb {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        match parts.extensions.get::<AuthUser>() {
            Some(user) if user.status == AccountStatus::Active => {
                let matched = parts.extensions.get::<MatchedPath>();
                let permission = matched
                    .and_then(|path| required_permission(&parts.method, path.as_str()))
                    .unwrap_or(Permission::BoardsRead);
                let needs = matched.map_or(BoardRole::Owner, |path| {
                    required_role(&parts.method, path.as_str())
                });
                Ok(state.db.account_of(user, permission).needing(needs))
            }
            Some(_) => Err(account_pending()),
            None => Err(no_signed_in_account()),
        }
    }
}

impl AccountDb {
    /// Maximum stored attachment size: 50 MiB.
    pub const MAX_ATTACHMENT_BYTES: u64 = Db::MAX_ATTACHMENT_BYTES;
    /// Maximum attachment size sent as base64 in a JSON body: 5 MiB.
    pub const MAX_JSON_ATTACHMENT_BYTES: u64 = Db::MAX_JSON_ATTACHMENT_BYTES;
    /// Maximum serialized size of a task's metadata object: 64 KiB.
    pub const MAX_METADATA_BYTES: usize = Db::MAX_METADATA_BYTES;

    /// Returns the most bytes the admin lets one attachment file hold.
    pub fn max_attachment_bytes(&self) -> DbResult<u64> {
        Ok(self
            .db
            .instance_settings()
            .context("Failed to read the instance settings")?
            .disk
            .max_attachment_bytes())
    }

    /// Returns whether the admin turned the first-visit tips off for every account.
    pub fn tips_disabled(&self) -> DbResult<bool> {
        Ok(self
            .db
            .instance_settings()
            .context("Failed to read the instance settings")?
            .disable_tips)
    }

    /// Returns the id of the account the handle is bound to.
    #[must_use]
    pub fn account_id(&self) -> &AccountId {
        &self.account
    }

    /// Returns the handle held to routes that accept `role` and above on a board.
    #[must_use]
    pub fn needing(mut self, role: BoardRole) -> Self {
        self.needs = role;
        self
    }

    /// Returns whether the handle holds its boards to an assigned set.
    pub fn restricted(&self) -> bool {
        matches!(self.boards, BoardAccess::Only(_))
    }

    /// Returns [`BoardDenied`] when board `board_id` lies outside the token's set.
    fn check_granted(&self, board_id: &str) -> DbResult<()> {
        if self.boards.allows(board_id) {
            return Ok(());
        }
        Err(Box::new(BoardDenied {
            board_id: board_id.to_string(),
            permission: self.permission,
        }))
    }

    /// Returns whether the account owns or joined board `board_id`, refusing a board outside the
    /// token's set with [`BoardDenied`] and one where the account's role falls short of the
    /// route's with [`RoleDenied`].
    fn reaches(&self, txn: &ReadTransaction, board_id: &str) -> DbResult<bool> {
        let Some(role) = self
            .role_on(txn, board_id)
            .context("Failed to check the board role")?
        else {
            return Ok(false);
        };
        self.check_role(board_id, role)
            .context("Failed to check the board role")?;
        Ok(true)
    }

    /// Returns the role the account holds on board `board_id` whatever the route needs, refusing
    /// a board outside the token's set with [`BoardDenied`].
    fn role_on(&self, txn: &ReadTransaction, board_id: &str) -> DbResult<Option<BoardRole>> {
        let role =
            role_in(txn, &self.account, board_id).context("Failed to check the board role")?;
        if role.is_some() {
            self.check_granted(board_id)
                .context("Failed to check the board grant")?;
        }
        Ok(role)
    }

    /// Returns [`RoleDenied`] when `role` on board `board_id` falls short of the route's.
    fn check_role(&self, board_id: &str, role: BoardRole) -> DbResult<()> {
        if role >= self.needs {
            return Ok(());
        }
        Err(Box::new(RoleDenied {
            board_id: board_id.to_string(),
            needs: self.needs,
        }))
    }

    /// Returns whether task `id` sits on a board in the token's set.
    fn task_granted_in(&self, txn: &ReadTransaction, id: &str) -> DbResult<bool> {
        let Some(head) = read_in::<TaskHead>(txn, TASKS, id).context("Failed to read the task")?
        else {
            return Ok(false);
        };
        let Some(column) = read_in::<ColumnRow>(txn, COLUMNS, &head.column_id)
            .context("Failed to read the column")?
        else {
            return Ok(false);
        };
        Ok(self.boards.allows(&column.board_id))
    }

    /// Refuses with [`BoardDenied`] when task `id` of the account sits outside the token's set.
    fn check_task_granted(&self, id: &str) -> DbResult<()> {
        if self.restricted() {
            self.owned_head(id).context("Failed to read the task")?;
        }
        Ok(())
    }

    /// Refuses with [`RoleDenied`] when the account's role on the board of task `id` falls short
    /// of the route's, as a write that rewrites the task would otherwise reach a board the
    /// account may only read. A task that is gone or sits on no board is left to the write.
    fn check_linked_role(&self, id: &str) -> DbResult<()> {
        let txn = self
            .db
            .read()
            .context("Failed to begin a read transaction")?;
        let Some(head) = read_in::<TaskHead>(&txn, TASKS, id).context("Failed to read the task")?
        else {
            return Ok(());
        };
        let Some(column) = read_in::<ColumnRow>(&txn, COLUMNS, &head.column_id)
            .context("Failed to read the column")?
        else {
            return Ok(());
        };
        match role_in(&txn, &self.account, &column.board_id)
            .context("Failed to check the board role")?
        {
            Some(role) => self.check_role(&column.board_id, role),
            None => Err(Box::new(RoleDenied {
                board_id: column.board_id,
                needs: self.needs,
            })),
        }
    }

    /// Refuses with [`BoardDenied`] or [`RoleDenied`] when a task among `ids` sits outside the
    /// token's set or on a board where the account's role falls short, as unlinking them from a
    /// task would rewrite them.
    pub fn check_tasks_granted(&self, ids: &[String]) -> DbResult<()> {
        ids.iter().try_for_each(|id| {
            self.check_task_granted(id)
                .context("Failed to check the task grant")?;
            self.check_linked_role(id)
        })
    }

    /// Refuses with [`BoardDenied`] when task `id` links with a task outside the token's set,
    /// which deleting task `id` would rewrite.
    fn check_links_granted(&self, id: &str) -> DbResult<()> {
        if self.restricted() {
            for link in self
                .db
                .list_task_links(id)
                .context("Failed to list the task links")?
                .unwrap_or_default()
            {
                self.check_task_granted(&link.target_id)
                    .context("Failed to check the task grant")?;
            }
        }
        Ok(())
    }

    /// Runs `read` when the account owns board `board_id`, and returns the empty value otherwise.
    fn on_own_board<T: Default>(
        &self,
        board_id: &str,
        read: impl FnOnce() -> DbResult<T>,
    ) -> DbResult<T> {
        let txn = self
            .db
            .read()
            .context("Failed to begin a read transaction")?;
        if self
            .reaches(&txn, board_id)
            .context("Failed to check the board role")?
        {
            read()
        } else {
            Ok(T::default())
        }
    }

    /// Loads a row of a board-scoped table, keeping it only when the account owns its board.
    fn on_owned_board<T>(
        &self,
        table: Rows,
        id: &str,
        board_of: impl Fn(&T) -> &str,
    ) -> DbResult<Option<Owned<T>>>
    where
        T: DeserializeOwned,
    {
        let txn = self
            .db
            .read()
            .context("Failed to begin a read transaction")?;
        let Some(row) = read_in::<T>(&txn, table, id).context("Failed to read the row")? else {
            return Ok(None);
        };
        if !self
            .reaches(&txn, board_of(&row))
            .context("Failed to check the board role")?
        {
            return Ok(None);
        }
        self.mark_used(board_of(&row));
        Ok(Some(Owned(row)))
    }

    /// Records that this request used board `board_id`, which keeps it from being pruned.
    fn mark_used(&self, board_id: &str) {
        self.db.touch_board(board_id, Utc::now().timestamp());
    }

    /// Returns the warning each of the account's boards shows before it is pruned, keyed by board
    /// id. Boards outside the warning window, the admin's boards and single mode have none.
    pub fn prune_notices(&self) -> DbResult<HashMap<String, PruneNotice>> {
        let mut boards = index_in(
            &self
                .db
                .read()
                .context("Failed to begin a read transaction")?,
            BOARDS_BY_OWNER,
            self.account.as_str(),
        )
        .context("Failed to list the boards the account owns")?;
        boards.retain(|id| self.boards.allows(id));
        self.db
            .prune_notices(&self.account, &boards, Utc::now().timestamp())
    }

    /// Returns board `id` when the account owns it, with the warning it showed before this visit,
    /// which counts as a use.
    pub fn visit_board(&self, id: &str) -> DbResult<Option<(OwnedBoard, Option<PruneNotice>)>> {
        let notice = self
            .prune_notices()
            .context("Failed to read the prune notices")?
            .remove(id);
        Ok(self
            .board(id)
            .context("Failed to read the board")?
            .map(|board| (board, notice)))
    }

    /// Returns the account's own user row.
    pub fn user(&self) -> DbResult<Option<UserRow>> {
        self.db.user(self.account.as_str())
    }

    /// Returns the users the account can assign to its tasks: itself.
    pub fn list_users(&self) -> DbResult<Vec<UserRow>> {
        Ok(self
            .user()
            .context("Failed to read the account's user")?
            .into_iter()
            .collect())
    }

    /// Returns the account's settings; defaults when never saved.
    pub fn settings(&self) -> DbResult<Settings> {
        self.db.settings(&self.account)
    }

    /// Returns the templates the account saved with their snapshots, ordered by name. A token
    /// held to a set of boards gets none, as in [`Self::list_templates`].
    pub fn saved_templates(&self) -> DbResult<Vec<SavedTemplate>> {
        if self.restricted() {
            return Ok(Vec::new());
        }
        self.db.owned_templates(&self.account)
    }

    /// Returns the time entries the account logged on no task, oldest first.
    pub fn untied_entries(&self) -> DbResult<Vec<TimeEntryRow>> {
        self.db.untied_entries(&self.account)
    }

    /// Returns the bytes of the account's uploaded avatar image, absent without one.
    pub fn avatar_image(&self) -> DbResult<Option<Vec<u8>>> {
        self.db.avatar_image(&self.account)
    }

    /// Stores `image` as the account's avatar, counted against its stored-bytes quota, and returns
    /// the settings it wrote.
    pub fn set_avatar_image(&self, image: &[u8]) -> DbResult<Settings> {
        self.db.set_avatar_image(&self.account, image)
    }

    /// Edits the account's settings with `edit` and stores them with `avatar` as its text avatar
    /// in one write, deletes its uploaded image and returns what `edit` returns.
    pub fn update_settings_with_text_avatar<R>(
        &self,
        avatar: Avatar,
        edit: impl FnOnce(&mut Settings) -> R,
    ) -> DbResult<R> {
        self.db
            .update_settings_with_text_avatar(&self.account, avatar, edit)
    }

    /// Stores the account's settings, leaving its avatar as stored.
    pub fn update_settings(&self, settings: &Settings) -> DbResult<()> {
        self.db.update_settings(&self.account, settings)
    }

    /// Edits the account's settings with `edit` in one write and returns what `edit` returns.
    pub fn update_settings_with<R>(&self, edit: impl FnOnce(&mut Settings) -> R) -> DbResult<R> {
        self.db.update_settings_with(&self.account, edit)
    }

    /// Returns board `id` when the account owns or joined it.
    pub fn board(&self, id: &str) -> DbResult<Option<OwnedBoard>> {
        let txn = self
            .db
            .read()
            .context("Failed to begin a read transaction")?;
        let Some(board) =
            read_in::<BoardRow>(&txn, BOARDS, id).context("Failed to read the board")?
        else {
            return Ok(None);
        };
        if !self
            .reaches(&txn, id)
            .context("Failed to check the board role")?
        {
            return Ok(None);
        }
        self.mark_used(id);
        Ok(Some(Owned(board)))
    }

    /// Returns a snapshot of board `id` that reads through one transaction, when the account owns
    /// it.
    pub fn board_snapshot(&self, id: &str) -> DbResult<Option<BoardSnapshot>> {
        let snapshot = self
            .search_snapshot(id)
            .context("Failed to read the board snapshot")?;
        if snapshot.is_some() {
            self.mark_used(id);
        }
        Ok(snapshot)
    }

    /// Returns a snapshot of board `id` for a search, when the account owns it. Unlike
    /// [`AccountDb::board_snapshot`], reading it does not count as a use of the board.
    pub fn search_snapshot(&self, id: &str) -> DbResult<Option<BoardSnapshot>> {
        let txn = self
            .db
            .read()
            .context("Failed to begin a read transaction")?;
        if !self
            .reaches(&txn, id)
            .context("Failed to check the board role")?
        {
            return Ok(None);
        }
        BoardSnapshot::open(
            txn,
            self.db.files.clone(),
            &self.account,
            self.boards.clone(),
            id,
        )
    }

    /// Returns whether the account owns board `id`.
    pub fn board_exists(&self, id: &str) -> DbResult<bool> {
        Ok(self
            .board(id)
            .context("Failed to read the board")?
            .is_some())
    }

    /// Returns whether the account owns or joined board `id` at any role, whatever the route
    /// needs, refusing a board outside the token's set with [`BoardDenied`].
    pub fn holds_board(&self, id: &str) -> DbResult<bool> {
        let txn = self
            .db
            .read()
            .context("Failed to begin a read transaction")?;
        let role = self
            .role_on(&txn, id)
            .context("Failed to read the account's role on the board")?;
        Ok(role.is_some())
    }

    /// Returns the ids among `boards` that name a board the account owns or joined outside the
    /// token's set, which a handle with no set never has.
    pub fn boards_outside_set(&self, boards: &[String]) -> DbResult<Vec<String>> {
        if !self.restricted() {
            return Ok(Vec::new());
        }
        let txn = self
            .db
            .read()
            .context("Failed to begin a read transaction")?;
        let mut outside = Vec::new();
        for id in boards {
            if self.boards.allows(id) {
                continue;
            }
            let role =
                role_in(&txn, &self.account, id).context("Failed to check the board role")?;
            if role.is_some() {
                outside.push(id.clone());
            }
        }
        Ok(outside)
    }

    /// Returns the account's boards in the token's set, ordered by position (then id for
    /// stability).
    pub fn list_boards(&self) -> DbResult<Vec<BoardRow>> {
        let mut boards = self
            .db
            .owner_boards(&self.account)
            .context("Failed to list the boards the account owns")?;
        boards.retain(|board| self.boards.allows(&board.id));
        Ok(boards)
    }

    /// Returns every board in the token's set that the account owns or joined, with its role: the
    /// owned boards by position first, then the joined ones by name.
    pub fn list_reachable_boards(&self) -> DbResult<Vec<(BoardRow, BoardRole)>> {
        let owned = self
            .list_boards()
            .context("Failed to list the boards the token reaches")?
            .into_iter()
            .map(|board| (board, BoardRole::Owner));
        let joined = self
            .db
            .joined_boards(&self.account)
            .context("Failed to list the boards the account joined")?
            .into_iter()
            .filter(|(board, _)| self.boards.allows(&board.id));
        Ok(owned.chain(joined).collect())
    }

    /// Returns every board in the token's set that the account owns or joined, without the roles.
    pub fn list_accessible_boards(&self) -> DbResult<Vec<BoardRow>> {
        Ok(self
            .list_reachable_boards()
            .context("Failed to list the boards the token reaches")?
            .into_iter()
            .map(|(board, _)| board)
            .collect())
    }

    /// Returns the boards in the token's set that the account owns or joined and `names` names,
    /// the owned ones first. A joined board is left out when an owned board has its name, and each
    /// joined board comes with the username of its owner.
    pub fn boards_named(&self, names: &[String]) -> DbResult<Vec<(BoardRow, Option<String>)>> {
        let named: Vec<_> = self
            .list_reachable_boards()
            .context("Failed to list the boards the token reaches")?
            .into_iter()
            .filter(|(board, _)| names.contains(&board.name))
            .collect();
        let owned_names: HashSet<String> = named
            .iter()
            .filter(|(_, role)| role.is_owner())
            .map(|(board, _)| board.name.clone())
            .collect();
        let mut matched = Vec::new();
        for (board, role) in named {
            if role.is_owner() {
                matched.push((board, None));
            } else if !owned_names.contains(&board.name) {
                let owner = self
                    .owner_username(&board.id)
                    .context("Failed to read the board owner")?;
                matched.push((board, owner));
            }
        }
        Ok(matched)
    }

    /// Returns the id and the owner's username of every board in the token's set that the account
    /// joined without owning.
    pub fn joined_board_owners(&self) -> DbResult<Vec<(String, String)>> {
        let mut owners = Vec::new();
        for (board, role) in self
            .list_reachable_boards()
            .context("Failed to list the boards the token reaches")?
        {
            if role.is_owner() {
                continue;
            }
            if let Some(owner) = self
                .owner_username(&board.id)
                .context("Failed to read the board owner")?
            {
                owners.push((board.id, owner));
            }
        }
        Ok(owners)
    }

    /// Returns the username of the owner of board `id`, when the owner's account exists.
    fn owner_username(&self, id: &str) -> DbResult<Option<String>> {
        Ok(self
            .db
            .board_members(id)
            .context("Failed to read the members of the board")?
            .into_iter()
            .find(|member| member.role.is_owner())
            .map(|member| member.user.username))
    }

    /// Returns every account on the board with its role, the owner first.
    pub fn board_members(&self, board: &OwnedBoard) -> DbResult<Vec<BoardMember>> {
        self.db.board_members(&board.row().id)
    }

    /// Gives the account with handle `handle` the role `role` on the board.
    pub fn set_board_member(
        &self,
        board: &OwnedBoard,
        handle: &str,
        role: BoardRole,
    ) -> DbResult<MemberSet> {
        self.db.set_board_member(&board.row().id, handle, role)
    }

    /// Returns the API tokens of the account that owns the board, oldest first.
    pub fn board_owner_api_tokens(&self, board: &OwnedBoard) -> DbResult<Vec<ApiTokenRecord>> {
        self.db
            .list_account_api_tokens(&AccountId::new(board.row().owner_id.as_str()))
    }

    /// Returns the agent roles of the account that owns the board, by name.
    pub fn board_owner_agent_roles(&self, board: &OwnedBoard) -> DbResult<Vec<AgentRoleRow>> {
        self.db.list_agent_roles(&board.row().owner_id)
    }

    /// Hands the board to its member with handle `handle`, and the account stays on it as a
    /// member.
    pub fn change_board_owner(&self, board: &OwnedBoard, handle: &str) -> DbResult<OwnerChange> {
        self.db
            .change_board_owner(&board.row().id, &self.account, handle)
    }

    /// Returns the role the account holds on the board, [`BoardRole::Viewer`] when it holds none.
    pub fn board_role(&self, board: &OwnedBoard) -> DbResult<BoardRole> {
        let held = role_in(
            &self
                .db
                .read()
                .context("Failed to begin a read transaction")?,
            &self.account,
            &board.row().id,
        )
        .context("Failed to check the board role")?;
        Ok(held.unwrap_or(BoardRole::Viewer))
    }

    /// Refuses with [`RoleDenied`] unless the account holds at least `role` on the board.
    pub fn require_role(&self, board: &OwnedBoard, role: BoardRole) -> DbResult<()> {
        let held = role_in(
            &self
                .db
                .read()
                .context("Failed to begin a read transaction")?,
            &self.account,
            &board.row().id,
        )
        .context("Failed to check the board role")?;
        if held.is_some_and(|held| held >= role) {
            return Ok(());
        }
        Err(Box::new(RoleDenied {
            board_id: board.row().id.clone(),
            needs: role,
        }))
    }

    /// Removes the account `member` from the board, and returns whether it held a role there.
    pub fn remove_board_member(&self, board: &OwnedBoard, member: &AccountId) -> DbResult<bool> {
        self.db.remove_board_member(&board.row().id, member)
    }

    /// Returns the id of the lowest-position unarchived board of
    /// [`AccountDb::list_accessible_boards`], or of the lowest-position archived one when every
    /// board is archived.
    pub fn first_board_id(&self) -> DbResult<Option<String>> {
        Ok(first_board(
            &self
                .list_accessible_boards()
                .context("Failed to list the accessible boards")?,
        ))
    }

    /// Trims a board name and checks it is 1-100 characters long.
    pub fn validate_board_name(name: &str) -> Result<&str, &'static str> {
        Db::validate_board_name(name)
    }

    /// Creates a board for the account with the standard color palette, Brown and White off,
    /// which joins the set of the token behind the handle.
    pub fn create_board(&self, name: &str) -> DbResult<String> {
        self.db
            .create_board_by(&self.account, name, self.joining_token())
    }

    /// Returns the id of the token behind the handle, empty when there is none.
    fn joining_token(&self) -> &str {
        self.token_id.as_deref().unwrap_or_default()
    }

    /// Creates a board for the account as a person gets one without picking a template: To-do,
    /// Doing and Done, the standard palette with Brown and White off, which joins the set of the
    /// token behind the handle. The tasks it starts with are `actor`'s.
    pub fn create_simple_board(&self, name: &str, actor: Actor<'_>) -> DbResult<String> {
        self.db
            .create_simple_board_by(&self.account, name, self.joining_token(), actor)
    }

    /// Returns the directory that holds the database file, where an import spools its files.
    #[must_use]
    pub fn data_dir(&self) -> Option<PathBuf> {
        let parent = self.db.path.parent()?;
        Some(if parent.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            parent.to_path_buf()
        })
    }

    /// Stores `import` as a new board of the account, which joins the set of the token behind the
    /// handle, and returns the board's id. A quota or text cap the import breaks refuses all of it
    /// and writes nothing. The tasks are `actor`'s.
    pub fn import_board(&self, import: BoardImport, actor: Actor<'_>) -> DbResult<String> {
        self.db
            .import_board(&self.account, import, self.joining_token(), actor)
    }

    /// Restores `import` into the account: its settings replace the stored ones, which keep their
    /// favorite boards and avatar, and its templates and time entries are added as new rows. A
    /// quota or text cap the import breaks refuses all of it and writes nothing.
    pub fn import_account(&self, import: AccountImport) -> DbResult<()> {
        self.db.import_account(&self.account, import)
    }

    /// Renames a board.
    pub fn rename_board(&self, board: &OwnedBoard, name: &str) -> DbResult<bool> {
        self.db.rename_board(&board.row().id, name)
    }

    /// Merges key/value pairs into a board's config bag, refusing to archive the last active board.
    pub fn set_board_config(
        &self,
        board: &OwnedBoard,
        updates: &serde_json::Map<String, serde_json::Value>,
    ) -> DbResult<bool> {
        self.db.set_board_config(&board.row().id, updates)
    }

    /// Replaces the seats a board offers, as [`Db::set_board_seats`] does.
    pub fn set_board_seats(&self, board: &OwnedBoard, seats: Vec<SeatSlot>) -> DbResult<bool> {
        self.db.set_board_seats(&board.row().id, seats)
    }

    /// Adds a limit group to a board, as [`Db::add_limit_group`] does.
    pub fn add_limit_group(
        &self,
        board: &OwnedBoard,
        column_ids: Vec<String>,
        limit: i64,
    ) -> DbResult<GroupWrite> {
        self.db.add_limit_group(&board.row().id, column_ids, limit)
    }

    /// Changes a limit group of a board, as [`Db::update_limit_group`] does.
    pub fn update_limit_group(
        &self,
        board: &OwnedBoard,
        group_id: &str,
        column_ids: Option<Vec<String>>,
        limit: Option<i64>,
    ) -> DbResult<GroupWrite> {
        self.db
            .update_limit_group(&board.row().id, group_id, column_ids, limit)
    }

    /// Unlinks a limit group of a board, as [`Db::remove_limit_group`] does.
    pub fn remove_limit_group(&self, board: &OwnedBoard, group_id: &str) -> DbResult<bool> {
        self.db.remove_limit_group(&board.row().id, group_id)
    }

    /// Returns how many cards a limit group of a board holds, as [`Db::limit_group_count`] does.
    pub fn limit_group_count(&self, group: &LimitGroup) -> DbResult<usize> {
        self.db.limit_group_count(group)
    }

    /// Gives a board a task numbering, as [`Db::activate_numbering`] does.
    pub fn activate_numbering(
        &self,
        board: &OwnedBoard,
        name: &str,
        prefix: &str,
        start: u64,
    ) -> DbResult<Option<Numbering>> {
        self.db
            .activate_numbering(&board.row().id, name, prefix, start)
    }

    /// Renames a board's numbering or changes its prefix.
    pub fn update_numbering(
        &self,
        board: &OwnedBoard,
        name: Option<&str>,
        prefix: Option<&str>,
    ) -> DbResult<Option<Numbering>> {
        self.db.update_numbering(&board.row().id, name, prefix)
    }

    /// Checks a numbering name and prefix and returns both trimmed, as [`Db::validate_numbering`]
    /// does.
    pub fn validate_numbering(&self, name: &str, prefix: &str) -> Result<(String, String), String> {
        Db::validate_numbering(name, prefix)
    }

    /// Returns the highest number under `prefix` that a task of a board holds.
    pub fn highest_task_number(&self, board: &OwnedBoard, prefix: &str) -> DbResult<u64> {
        self.db.highest_task_number(&board.row().id, prefix)
    }

    /// Removes a board's numbering.
    pub fn delete_numbering(&self, board: &OwnedBoard) -> DbResult<bool> {
        self.db.delete_numbering(&board.row().id)
    }

    /// Adds a calendar feed named `label` with the bearer token `token` to a board.
    pub fn add_board_feed(
        &self,
        board: &OwnedBoard,
        label: &str,
        token: &str,
    ) -> DbResult<FeedAdd> {
        self.db.add_board_feed(&board.row().id, label, token)
    }

    /// Removes a calendar feed from a board, so its URL stops serving at once. Returns false when
    /// the board has no such feed.
    pub fn remove_board_feed(&self, board: &OwnedBoard, feed_id: &str) -> DbResult<bool> {
        self.db.remove_board_feed(&board.row().id, feed_id)
    }

    /// Saves a report bookmark on a board for this account.
    pub fn add_report_bookmark(
        &self,
        board: &OwnedBoard,
        bookmark: ReportBookmark,
    ) -> DbResult<BookmarkAdd> {
        self.db.add_report_bookmark(&board.row().id, bookmark)
    }

    /// Changes a report bookmark this account saved. Returns none when it saved no such bookmark
    /// on the board.
    pub fn update_report_bookmark(
        &self,
        board: &OwnedBoard,
        bookmark_id: &str,
        patch: BookmarkPatch,
    ) -> DbResult<Option<ReportBookmark>> {
        self.db
            .update_report_bookmark(&board.row().id, bookmark_id, self.account.as_str(), patch)
    }

    /// Deletes a report bookmark this account saved. Returns false when it saved no such bookmark
    /// on the board.
    pub fn remove_report_bookmark(&self, board: &OwnedBoard, bookmark_id: &str) -> DbResult<bool> {
        self.db
            .remove_report_bookmark(&board.row().id, bookmark_id, self.account.as_str())
    }

    /// Saves an export template on a board for this account.
    pub fn add_export_template(
        &self,
        board: &OwnedBoard,
        template: ExportTemplate,
    ) -> DbResult<ExportTemplateAdd> {
        self.db.add_export_template(&board.row().id, template)
    }

    /// Changes an export template this account saved. Returns none when it saved no such template
    /// on the board.
    pub fn update_export_template(
        &self,
        board: &OwnedBoard,
        template_id: &str,
        patch: ExportTemplatePatch,
    ) -> DbResult<Option<ExportTemplate>> {
        self.db
            .update_export_template(&board.row().id, template_id, self.account.as_str(), patch)
    }

    /// Deletes an export template this account saved. Returns false when it saved no such
    /// template on the board.
    pub fn delete_export_template(&self, board: &OwnedBoard, template_id: &str) -> DbResult<bool> {
        self.db
            .delete_export_template(&board.row().id, template_id, self.account.as_str())
    }

    /// Deletes a board and everything in it, refusing the account's only or last unarchived board.
    pub fn delete_board(&self, board: &OwnedBoard) -> DbResult<()> {
        if self.restricted() {
            for id in self
                .db
                .board_task_ids(&board.row().id)
                .context("Failed to list the board tasks")?
            {
                self.check_links_granted(&id)
                    .context("Failed to check the task link grants")?;
            }
        }
        self.db.delete_board(&board.row().id)
    }

    /// Gives a board without colors the standard palette.
    pub fn ensure_board_colors(&self, board: &OwnedBoard) -> DbResult<()> {
        self.db.ensure_board_colors(&board.row().id)
    }

    /// Gives a board without swimlanes a "Default" lane.
    pub fn ensure_default_swimlane(&self, board: &OwnedBoard) -> DbResult<()> {
        self.db.ensure_default_swimlane(&board.row().id)
    }

    /// Returns every task on board `board_id` with the account's own minutes filled in, in board
    /// order, and empty for a board the account holds no role on.
    pub fn board_tasks(&self, board_id: &str) -> DbResult<Vec<TaskRow>> {
        let mut tasks = self
            .on_own_board(board_id, || self.db.board_tasks(board_id))
            .context("Failed to list the board tasks")?;
        for task in &mut tasks {
            task.total_minutes = self
                .minutes_on(board_id, &task.id)
                .context("Failed to read the task minutes")?;
        }
        Ok(tasks)
    }

    /// Returns the minutes logged on task `task_id` of board `board_id`: every entry for the
    /// board's owner and only the account's own for anyone else.
    fn minutes_on(&self, board_id: &str, task_id: &str) -> DbResult<i64> {
        if self
            .holds_owner_on(board_id)
            .context("Failed to check the board role")?
        {
            self.db.task_total_minutes(task_id)
        } else {
            self.db.task_minutes_of(&self.account, task_id)
        }
    }

    /// Returns whether the account holds [`BoardRole::Owner`] on board `board_id`.
    fn holds_owner_on(&self, board_id: &str) -> DbResult<bool> {
        let held = role_in(
            &self
                .db
                .read()
                .context("Failed to begin a read transaction")?,
            &self.account,
            board_id,
        )
        .context("Failed to check the board role")?;
        Ok(held == Some(BoardRole::Owner))
    }

    /// Returns the ids of the tasks on board `board_id` in the order of
    /// [`AccountDb::board_tasks`], without holding the board whole; empty for another account's
    /// board.
    pub fn board_task_ids(&self, board_id: &str) -> DbResult<Vec<String>> {
        self.on_own_board(board_id, || self.db.board_task_ids(board_id))
    }

    /// Hands every task on board `board_id` to `visit`, one at a time and in no set order; none
    /// for another account's board.
    pub fn visit_board_tasks<T: DeserializeOwned>(
        &self,
        board_id: &str,
        visit: impl FnMut(T) -> DbResult<()>,
    ) -> DbResult<()> {
        self.on_own_board(board_id, || self.db.visit_board_tasks(board_id, visit))
    }

    /// Hands every task on board `board_id` to `visit` as a [`TaskCard`] with its minutes filled
    /// in, one at a time and in no set order; none for another account's board.
    pub fn visit_board_cards(
        &self,
        board_id: &str,
        mut visit: impl FnMut(TaskCard) -> DbResult<()>,
    ) -> DbResult<()> {
        self.visit_board_tasks(board_id, |mut card: TaskCard| {
            card.total_minutes = self
                .minutes_on(board_id, &card.id)
                .context("Failed to read the task minutes")?;
            visit(card)
        })
    }

    /// Returns task `id` with its minutes filled in, as [`AccountDb::board_tasks`] lists it, or
    /// [`None`] when the account does not own it.
    pub fn board_task(&self, id: &str) -> DbResult<Option<TaskRow>> {
        let Some(task) = self.task(id).context("Failed to read the task")? else {
            return Ok(None);
        };
        let board_id = task.board_id.clone();
        let mut row = task.into_row();
        row.total_minutes = self
            .minutes_on(&board_id, id)
            .context("Failed to read the task minutes")?;
        if self.restricted() {
            let mut reads = self.link_reads().context("Failed to open the link reads")?;
            let mut links = Vec::new();
            for link in row.links {
                if reads
                    .head(&link.target_id)
                    .context("Failed to read the linked task")?
                    .is_some()
                {
                    links.push(link);
                }
            }
            row.links = links;
            row.history = self
                .visible_history(&row.history)
                .context("Failed to read the task history")?;
        }
        Ok(Some(row))
    }

    /// Returns the distinct labels used on board `board_id`, sorted; empty for another account's
    /// board.
    pub fn board_labels(&self, board_id: &str) -> DbResult<Vec<String>> {
        self.on_own_board(board_id, || self.db.board_labels(board_id))
    }

    /// Returns each label of board `board_id` with the number of tasks carrying it, sorted; empty
    /// for another account's board.
    pub fn board_label_counts(&self, board_id: &str) -> DbResult<BTreeMap<String, usize>> {
        self.on_own_board(board_id, || self.db.board_label_counts(board_id))
    }

    /// Renames a label of `board` everywhere the board stores it, as [`Db::rename_board_label`]
    /// does.
    ///
    /// # Errors
    ///
    /// Returns an error when a read or the write fails.
    pub fn rename_board_label(
        &self,
        board: &OwnedBoard,
        old: &str,
        new: &str,
        actor: Actor<'_>,
    ) -> DbResult<LabelRename> {
        self.db.rename_board_label(&board.row().id, old, new, actor)
    }

    /// Adds a label to the added labels of `board`, as [`Db::add_board_label`] does.
    ///
    /// # Errors
    ///
    /// Returns an error when a read or the write fails.
    pub fn add_board_label(&self, board: &OwnedBoard, label: &str) -> DbResult<LabelAdd> {
        self.db.add_board_label(&board.row().id, label)
    }

    /// Deletes a label of `board` everywhere the board stores it, as [`Db::delete_board_label`]
    /// does, and returns false when the board carries no such label.
    ///
    /// # Errors
    ///
    /// Returns an error when a read or the write fails.
    pub fn delete_board_label(
        &self,
        board: &OwnedBoard,
        label: &str,
        actor: Actor<'_>,
    ) -> DbResult<bool> {
        self.db.delete_board_label(&board.row().id, label, actor)
    }

    /// Returns the events of `board` after cursor `after` whose kind is in `kinds`, at most
    /// `limit` of them. A move from a board outside the token's set does not name the column it
    /// left.
    pub fn board_events(
        &self,
        board: &OwnedBoard,
        after: u64,
        kinds: &[EventKind],
        limit: usize,
    ) -> DbResult<EventRead> {
        let read = self
            .db
            .board_events(&board.row().id, after, kinds, limit)
            .context("Failed to list the board events")?;
        self.hide_outside_columns(read)
    }

    /// Returns the events of `task` after cursor `after` whose kind is in `kinds`, at most
    /// `limit` of them, on the board the task sits on, with the cursors of
    /// [`AccountDb::board_events`].
    pub fn task_events(
        &self,
        task: &OwnedTask,
        after: u64,
        kinds: &[EventKind],
        limit: usize,
    ) -> DbResult<EventRead> {
        let read = self
            .db
            .task_events(task.board_id(), &task.row().id, after, kinds, limit)
            .context("Failed to list the task events")?;
        self.hide_outside_columns(read)
    }

    /// Returns `read` with the column a move left blanked when it sits on a board outside the
    /// token's set.
    fn hide_outside_columns(&self, mut read: EventRead) -> DbResult<EventRead> {
        if let (EventRead::Page(page), true) = (&mut read, self.restricted()) {
            let mut reads = self.link_reads().context("Failed to open the link reads")?;
            for (_, event) in &mut page.events {
                let outside = match event.from_column_id.as_deref() {
                    Some(column) => reads
                        .column_outside_set(column)
                        .context("Failed to check the column")?,
                    None => false,
                };
                if outside {
                    event.from_column_id = None;
                }
            }
        }
        Ok(read)
    }

    /// Returns the cursor of the newest event of `board`, or 0 when it has none.
    pub fn board_event_cursor(&self, board: &OwnedBoard) -> DbResult<u64> {
        self.db.board_event_cursor(&board.row().id)
    }

    /// Returns a receiver that sees every commit that wrote events of `board` from now on.
    #[must_use]
    pub fn board_feed(&self, board: &OwnedBoard) -> watch::Receiver<()> {
        self.db.board_feed(&board.row().id)
    }

    /// Replaces the palette of `target` with a copy of the palette of `source`.
    pub fn copy_colors(&self, target: &OwnedBoard, source: &OwnedBoard) -> DbResult<usize> {
        self.db.copy_colors(&target.row().id, &source.row().id)
    }

    /// Returns column `id` when the account owns its board.
    pub fn column(&self, id: &str) -> DbResult<Option<OwnedColumn>> {
        self.on_owned_board(COLUMNS, id, |column: &ColumnRow| &column.board_id)
    }

    /// Returns the columns of board `board_id` in board order; empty for another account's board.
    pub fn list_columns(&self, board_id: &str) -> DbResult<Vec<ColumnRow>> {
        self.on_own_board(board_id, || self.db.list_columns(board_id))
    }

    /// Appends a column to a board.
    pub fn create_column(
        &self,
        board: &OwnedBoard,
        name: &str,
        wip_limit: Option<i64>,
    ) -> DbResult<String> {
        self.db.create_column(&board.row().id, name, wip_limit)
    }

    /// Appends a column of `kind` to a board.
    pub fn create_column_as(
        &self,
        board: &OwnedBoard,
        name: &str,
        wip_limit: Option<i64>,
        kind: ColumnKind,
    ) -> DbResult<String> {
        self.db
            .create_column_as(&board.row().id, name, wip_limit, kind)
    }

    /// Applies every field of `patch` to a column in one transaction.
    pub fn update_column(&self, column: &OwnedColumn, patch: &ColumnPatch<'_>) -> DbResult<bool> {
        self.db.update_column(&column.row().id, patch)
    }

    /// Moves a column within its board.
    pub fn move_column(&self, column: &OwnedColumn, position: i64) -> DbResult<ColumnMove> {
        self.db.move_column(&column.row().id, position)
    }

    /// Deletes a column unless it is its board's last or still holds tasks.
    pub fn delete_column(&self, column: &OwnedColumn) -> DbResult<ColumnDeleteOutcome> {
        self.db.delete_column(&column.row().id)
    }

    /// Returns swimlane `id` when the account owns its board.
    pub fn swimlane(&self, id: &str) -> DbResult<Option<OwnedSwimlane>> {
        self.on_owned_board(SWIMLANES, id, |lane: &SwimlaneRow| &lane.board_id)
    }

    /// Returns the swimlanes of board `board_id` in board order; empty for another account's board.
    pub fn list_swimlanes(&self, board_id: &str) -> DbResult<Vec<SwimlaneRow>> {
        self.on_own_board(board_id, || self.db.list_swimlanes(board_id))
    }

    /// Appends a swimlane to a board.
    pub fn create_swimlane(&self, board: &OwnedBoard, name: &str) -> DbResult<String> {
        self.db.create_swimlane(&board.row().id, name)
    }

    /// Adds a swimlane to a board at `position`, or at the end when none.
    pub fn create_swimlane_at(
        &self,
        board: &OwnedBoard,
        name: &str,
        position: Option<i64>,
    ) -> DbResult<String> {
        self.db.create_swimlane_at(&board.row().id, name, position)
    }

    /// Applies the fields set in `patch` to a swimlane.
    pub fn update_swimlane(
        &self,
        lane: &OwnedSwimlane,
        patch: &SwimlanePatch<'_>,
    ) -> DbResult<SwimlaneUpdateOutcome> {
        self.db.update_swimlane(&lane.row().id, patch)
    }

    /// Merges a board's swimlanes into its main lane, recording `actor` on each moved task.
    pub fn merge_swimlanes(
        &self,
        board: &OwnedBoard,
        actor: Actor<'_>,
    ) -> DbResult<SwimlaneMergeOutcome> {
        self.db.merge_swimlanes(&board.row().id, actor)
    }

    /// Moves a swimlane within its board.
    pub fn move_swimlane(&self, lane: &OwnedSwimlane, position: i64) -> DbResult<bool> {
        self.db.move_swimlane(&lane.row().id, position)
    }

    /// Deletes a swimlane unless it is its board's last, moving its tasks into a neighboring lane.
    pub fn delete_swimlane(&self, lane: &OwnedSwimlane) -> DbResult<SwimlaneDeleteOutcome> {
        self.db.delete_swimlane(&lane.row().id)
    }

    /// Returns color `id` when the account owns its board, with the palette's current hexes.
    pub fn color(&self, id: &str) -> DbResult<Option<OwnedColor>> {
        let color = self
            .on_owned_board(TASK_COLORS, id, |color: &ColorRow| &color.board_id)
            .context("Failed to read the color")?;
        Ok(color.map(|color| Owned(color.into_row().with_palette_hexes())))
    }

    /// Returns the colors of board `board_id` in palette order; empty for another account's board.
    pub fn list_colors(&self, board_id: &str) -> DbResult<Vec<ColorRow>> {
        self.on_own_board(board_id, || self.db.list_colors(board_id))
    }

    /// Returns the default color of board `board_id`; none for a board the account does not own.
    pub fn default_color(&self, board_id: &str) -> DbResult<Option<ColorRow>> {
        self.on_own_board(board_id, || self.db.default_color(board_id))
    }

    /// Checks a color label for create and update.
    pub fn validate_color_label(label: &str) -> Result<(), String> {
        Db::validate_color_label(label)
    }

    /// Checks the hex of a custom color and returns it as lowercase `#rrggbb`.
    pub fn validate_custom_hex(hex: &str) -> Result<String, String> {
        Db::validate_custom_hex(hex)
    }

    /// Adds a custom color with background `hex` to a board.
    pub fn create_custom_color(
        &self,
        board: &OwnedBoard,
        hex: &str,
        label: &str,
        description: Option<&str>,
    ) -> DbResult<String> {
        self.db
            .create_custom_color(&board.row().id, hex, label, description)
    }

    /// Changes the background of a custom color; false for a standard color.
    pub fn set_custom_color_hex(&self, color: &OwnedColor, hex: &str) -> DbResult<bool> {
        self.db.set_custom_color_hex(&color.row().id, hex)
    }

    /// Adds a color slot for a standard value to a board.
    pub fn create_color(
        &self,
        board: &OwnedBoard,
        value: &str,
        label: Option<&str>,
        description: Option<&str>,
    ) -> DbResult<String> {
        self.db
            .create_color(&board.row().id, value, label, description)
    }

    /// Changes a color's label, description, enabled flag or default status in one transaction.
    pub fn update_color(
        &self,
        color: &OwnedColor,
        label: Option<&str>,
        description: Option<&str>,
        enabled: Option<bool>,
        is_default: Option<bool>,
    ) -> DbResult<bool> {
        self.db
            .update_color(&color.row().id, label, description, enabled, is_default)
    }

    /// Moves a color within its board's palette.
    pub fn move_color(&self, color: &OwnedColor, position: i64) -> DbResult<bool> {
        self.db.move_color(&color.row().id, position)
    }

    /// Deletes a color unless it is the default or tasks use it.
    pub fn delete_color(&self, color: &OwnedColor) -> DbResult<ColorDeleteOutcome> {
        self.db.delete_color(&color.row().id)
    }

    /// Returns template `id` when it is built in or the account saved it. A saved template may
    /// hold the structure of any board, so a token with a set sees only built-in ones.
    pub fn template(&self, id: &str) -> DbResult<Option<OwnedTemplate>> {
        let template = self
            .db
            .template(id)
            .context("Failed to read the template")?;
        Ok(template.filter(|t| self.sees_template(t)).map(Owned))
    }

    /// Returns whether the handle sees `template`: a built-in one, or one the account saved when
    /// the token has no set.
    fn sees_template(&self, template: &BoardTemplateRow) -> bool {
        template
            .owner_id
            .as_deref()
            .is_none_or(|owner| owner == self.account.as_str() && !self.restricted())
    }

    /// Returns the column names of a template the handle listed.
    pub fn template_columns(&self, template: &BoardTemplateRow) -> DbResult<Vec<String>> {
        self.db.template_columns(&template.id)
    }

    /// Returns the templates the handle sees, built-ins first, then by name.
    pub fn list_templates(&self) -> DbResult<Vec<BoardTemplateRow>> {
        let mut templates = self
            .db
            .list_templates(&self.account)
            .context("Failed to list the templates")?;
        templates.retain(|template| self.sees_template(template));
        Ok(templates)
    }

    /// Saves a board as a template the account owns.
    pub fn save_board_as_template(
        &self,
        board: &OwnedBoard,
        name: &str,
        description: &str,
    ) -> DbResult<Option<String>> {
        self.db
            .save_board_as_template(&self.account, &board.row().id, name, description)
    }

    /// Builds a new board for the account that copies `source`, which joins the set of the token
    /// behind the handle. The tasks it starts with are `actor`'s.
    pub fn copy_board(
        &self,
        source: &OwnedBoard,
        name: &str,
        tasks: CopyTasks,
        wip: WipCheck,
        actor: Actor<'_>,
    ) -> DbResult<Option<CopiedBoard>> {
        self.db.copy_board_by(
            &self.account,
            &source.row().id,
            name,
            BoardCopy { tasks, wip },
            self.joining_token(),
            actor,
        )
    }

    /// Builds a new board for the account from a template, which joins the set of the token behind
    /// the handle. The tasks it starts with are `actor`'s.
    pub fn apply_template(
        &self,
        template: &OwnedTemplate,
        name: &str,
        wip: WipCheck,
        actor: Actor<'_>,
    ) -> DbResult<Option<String>> {
        self.db.apply_template_by(
            &self.account,
            &template.row().id,
            name,
            self.joining_token(),
            wip,
            actor,
        )
    }

    /// Deletes a template the account saved; built-in ones are refused.
    pub fn delete_template(&self, template: &OwnedTemplate) -> DbResult<TemplateDeleteOutcome> {
        self.db.delete_template(&template.row().id)
    }

    /// Returns task `id` when the account owns its board.
    pub fn task(&self, id: &str) -> DbResult<Option<OwnedTask>> {
        let txn = self
            .db
            .read()
            .context("Failed to begin a read transaction")?;
        let Some(row) = read_in::<TaskRow>(&txn, TASKS, id).context("Failed to read the task")?
        else {
            return Ok(None);
        };
        let Some(column) = read_in::<ColumnRow>(&txn, COLUMNS, &row.column_id)
            .context("Failed to read the column")?
        else {
            return Ok(None);
        };
        if !self
            .reaches(&txn, &column.board_id)
            .context("Failed to check the board role")?
        {
            return Ok(None);
        }
        self.mark_used(&column.board_id);
        let task = OwnedTask {
            row,
            board_id: column.board_id,
        };
        Ok(Some(task))
    }

    /// Returns the board and id of the one task of the account whose id starts with `prefix`, or
    /// [`None`] when none or several do. A task on a board outside the token's set is refused with
    /// [`BoardDenied`].
    pub fn task_by_prefix(&self, prefix: &str) -> DbResult<Option<(String, String)>> {
        let txn = self
            .db
            .read()
            .context("Failed to begin a read transaction")?;
        let tasks = txn.rows(TASKS).context("Failed to open the task table")?;
        let mut found = None;
        for entry in tasks.range(prefix..).context("Failed to scan the tasks")? {
            let (key, value) = entry.context("Failed to read a task row")?;
            if !key.value().starts_with(prefix) {
                break;
            }
            let head: TaskHead =
                serde_json::from_slice(value.value()).context("Failed to parse the task")?;
            let Some(column) = read_in::<ColumnRow>(&txn, COLUMNS, &head.column_id)
                .context("Failed to read the column")?
            else {
                continue;
            };
            let board_id = column.board_id;
            if role_in(&txn, &self.account, &board_id)
                .context("Failed to check the board role")?
                .is_none()
            {
                continue;
            }
            if found.replace((board_id, key.value().to_owned())).is_some() {
                return Ok(None);
            }
        }
        if let Some((board_id, _)) = &found {
            self.check_granted(board_id)
                .context("Failed to check the board grant")?;
            self.mark_used(board_id);
        }
        Ok(found)
    }

    /// Returns the board, task and comment ids of the one comment of the account whose id starts
    /// with `prefix`, or [`None`] when none or several do. A comment on a board the account
    /// does not reach is not counted, and one on a board outside the token's set is refused with
    /// [`BoardDenied`].
    pub fn comment_by_prefix(&self, prefix: &str) -> DbResult<Option<(String, String, String)>> {
        let txn = self
            .db
            .read()
            .context("Failed to begin a read transaction")?;
        let tasks = txn.rows(TASKS).context("Failed to open the task table")?;
        let mut found = None;
        for entry in tasks.iter().context("Failed to scan the tasks")? {
            let (key, value) = entry.context("Failed to read a task row")?;
            let row: CommentIds =
                serde_json::from_slice(value.value()).context("Failed to parse the task")?;
            let mut starts = row
                .comments
                .iter()
                .filter(|comment| comment.id.starts_with(prefix));
            let Some(comment) = starts.next() else {
                continue;
            };
            let twice = starts.next().is_some();
            let Some(column) = read_in::<ColumnRow>(&txn, COLUMNS, &row.column_id)
                .context("Failed to read the column")?
            else {
                continue;
            };
            let board_id = column.board_id;
            if role_in(&txn, &self.account, &board_id)
                .context("Failed to check the board role")?
                .is_none()
            {
                continue;
            }
            let hit = (board_id, key.value().to_owned(), comment.id.clone());
            if twice || found.replace(hit).is_some() {
                return Ok(None);
            }
        }
        if let Some((board_id, _, _)) = &found {
            self.check_granted(board_id)
                .context("Failed to check the board grant")?;
            self.mark_used(board_id);
        }
        Ok(found)
    }

    /// Returns what links read of task `id`, with the board it sits on, when the account owns
    /// that board.
    fn owned_head(&self, id: &str) -> DbResult<Option<(TaskHead, String)>> {
        let txn = self
            .db
            .read()
            .context("Failed to begin a read transaction")?;
        let Some(head) = read_in::<TaskHead>(&txn, TASKS, id).context("Failed to read the task")?
        else {
            return Ok(None);
        };
        let Some(column) = read_in::<ColumnRow>(&txn, COLUMNS, &head.column_id)
            .context("Failed to read the column")?
        else {
            return Ok(None);
        };
        if self
            .role_on(&txn, &column.board_id)
            .context("Failed to check the board role")?
            .is_none()
        {
            return Ok(None);
        }
        self.mark_used(&column.board_id);
        Ok(Some((head, column.board_id)))
    }

    /// Returns what links read of task `id`, when the account owns its board.
    pub fn task_head(&self, id: &str) -> DbResult<Option<TaskHead>> {
        Ok(self
            .owned_head(id)
            .context("Failed to read the task")?
            .map(|(head, _)| head))
    }

    /// Returns task `id` with its total logged minutes, when the account owns its board.
    pub fn task_with_minutes(&self, id: &str) -> DbResult<Option<OwnedTask>> {
        let Some(mut task) = self.task(id).context("Failed to read the task")? else {
            return Ok(None);
        };
        task.row.total_minutes = self
            .minutes_on(&task.board_id, id)
            .context("Failed to read the task minutes")?;
        Ok(Some(task))
    }

    /// Returns a new, unsaved task row in `column`, stamped now.
    #[must_use]
    pub fn new_task_row(
        column: &OwnedColumn,
        swimlane_id: Option<&str>,
        name: &str,
        size: i64,
        color_id: Option<&str>,
    ) -> TaskRow {
        Db::new_task_row(&column.row().id, swimlane_id, name, size, color_id)
    }

    /// Stores a prepared task row in `column`, checking its field values against the board's field
    /// definitions in the same transaction.
    pub fn insert_task_checked(
        &self,
        column: &OwnedColumn,
        row: TaskRow,
        placement: NewTaskPlacement,
        wip: WipCheck,
        actor: Actor<'_>,
    ) -> DbResult<Result<TaskCreated, String>> {
        let row = TaskRow {
            column_id: column.row().id.clone(),
            ..row
        };
        self.db.insert_task_checked(row, placement, actor, wip)
    }

    /// Stores prepared task rows, each in the column it is paired with, in one write transaction
    /// that writes none of them when the board's task quota refuses one. WIP limits are not
    /// checked.
    pub fn insert_tasks_checked(
        &self,
        entries: Vec<(&OwnedColumn, TaskRow)>,
        placement: NewTaskPlacement,
        actor: Actor<'_>,
    ) -> DbResult<Result<Vec<TaskCreated>, String>> {
        let rows = entries
            .into_iter()
            .map(|(column, row)| TaskRow {
                column_id: column.row().id.clone(),
                ..row
            })
            .collect();
        self.db.insert_tasks_checked(rows, placement, actor)
    }

    /// Runs `f` on a task in one write transaction, storing the row when `f` reports a change. Any
    /// board event the change makes is `actor`'s.
    pub fn apply_task_change<R, F>(
        &self,
        task: &OwnedTask,
        actor: Actor<'_>,
        f: F,
    ) -> DbResult<Option<R>>
    where
        F: FnOnce(&mut TaskRow) -> (R, bool),
    {
        self.db.apply_task_change(&task.row().id, actor, f)
    }

    /// Runs `f` on a task with its board context read in the same write transaction.
    pub fn apply_task_change_in_board<R, F>(
        &self,
        task: &OwnedTask,
        children: ChildLinks,
        actor: Actor<'_>,
        f: F,
    ) -> DbResult<Option<R>>
    where
        F: FnOnce(&mut TaskRow, &TaskContext) -> (R, bool),
    {
        self.db
            .apply_task_change_in_board(&task.row().id, children, actor, f)
    }

    /// Moves a task into `column` after the checks in `guards`, all in one write transaction.
    pub fn move_task_logged(
        &self,
        task: &OwnedTask,
        column: &OwnedColumn,
        swimlane_id: Option<&str>,
        position: f64,
        guards: MoveGuards<'_>,
        actor: Actor<'_>,
    ) -> DbResult<MoveOutcome> {
        self.db.move_task_logged(
            &task.row().id,
            &column.row().id,
            swimlane_id,
            position,
            guards,
            actor,
        )
    }

    /// Runs `f` on each of `tasks` in one write transaction, writing nothing when it refuses one
    /// or one is missing. With `Commit::Discard` it writes nothing even when every task changes.
    pub fn apply_tasks_change<E, F>(
        &self,
        tasks: &[OwnedTask],
        write: BulkWrite,
        actor: Actor<'_>,
        f: F,
    ) -> DbResult<ChangeOutcome<E>>
    where
        F: FnMut(&mut TaskRow, &TaskContext) -> Result<(), E>,
    {
        let ids: Vec<String> = tasks.iter().map(|task| task.row().id.clone()).collect();
        self.db.apply_tasks_change(&ids, write, actor, f)
    }

    /// Moves `tasks` into `column` in the order given, all in one write transaction: when any
    /// task is missing, none moves. With `Commit::Discard` it moves none. It names each task that
    /// moved past a limit the board only warns about.
    pub fn move_tasks_logged(
        &self,
        tasks: &[OwnedTask],
        column: &OwnedColumn,
        swimlane_id: Option<&str>,
        position: f64,
        run: BulkMove,
        actor: Actor<'_>,
    ) -> DbResult<BulkMoved> {
        let ids: Vec<String> = tasks.iter().map(|task| task.row().id.clone()).collect();
        self.db
            .move_tasks_logged(&ids, &column.row().id, swimlane_id, position, run, actor)
    }

    /// Moves a task, its time entries and its attachments into the recycle bin and drops its
    /// links.
    pub fn delete_task(&self, task: &OwnedTask, actor: Actor<'_>) -> DbResult<bool> {
        self.check_links_granted(&task.row().id)
            .context("Failed to check the task link grants")?;
        for link in self
            .db
            .list_task_links(&task.row().id)
            .context("Failed to list the task links")?
            .unwrap_or_default()
        {
            self.check_linked_role(&link.target_id)
                .context("Failed to check the linked task role")?;
        }
        self.db.delete_task(&task.row().id, actor)
    }

    /// Moves each of `tasks` into the recycle bin in one write transaction, as
    /// [`AccountDb::delete_task`] does for one. Moves none when any task is missing or its fence
    /// is stale. With [`Commit::Discard`] it moves none.
    pub fn delete_tasks_logged(
        &self,
        tasks: &[OwnedTask],
        write: BulkWrite,
        actor: Actor<'_>,
    ) -> DbResult<BulkDeleted> {
        let mut ids = Vec::with_capacity(tasks.len());
        for task in tasks {
            self.check_links_granted(&task.row().id)
                .context("Failed to check the task link grants")?;
            for link in self
                .db
                .list_task_links(&task.row().id)
                .context("Failed to list the task links")?
                .unwrap_or_default()
            {
                self.check_linked_role(&link.target_id)
                    .context("Failed to check the linked task role")?;
            }
            ids.push(task.row().id.clone());
        }
        self.db.delete_tasks_logged(&ids, write, actor)
    }

    /// Edits the links of each of `tasks` in one write transaction, writing nothing when a change
    /// is refused or a task is missing. A token with a set must reach the other end of every link
    /// it removes. With [`Commit::Discard`] it writes nothing even when every change succeeds.
    pub fn change_links_logged(
        &self,
        tasks: &[OwnedTask],
        edit: &LinkEdit<'_>,
        write: BulkWrite,
        actor: Actor<'_>,
    ) -> DbResult<ChangeOutcome<LinkRefusal>> {
        let mut ids = Vec::with_capacity(tasks.len());
        for task in tasks {
            if self.restricted() {
                for (_, target_id) in edit.remove {
                    self.check_task_granted(target_id)
                        .context("Failed to check the task grant")?;
                }
            }
            for link in self
                .db
                .list_task_links(&task.row().id)
                .context("Failed to list the task links")?
                .unwrap_or_default()
            {
                if edit.remove.contains(&(link.kind, link.target_id.clone())) {
                    self.check_linked_role(&link.target_id)
                        .context("Failed to check the linked task role")?;
                }
            }
            ids.push(task.row().id.clone());
        }
        self.db.change_links_logged(&ids, edit, write, actor)
    }

    /// Removes a task its own creation takes back, leaving nothing in the recycle bin.
    pub fn discard_task(&self, task: &OwnedTask, actor: Actor<'_>) -> DbResult<bool> {
        self.db.discard_task(&task.row().id, actor)
    }

    /// Returns the deleted tasks in the recycle bin of `board`, newest deletion first.
    pub fn binned_tasks(&self, board: &OwnedBoard) -> DbResult<Vec<BinRow>> {
        self.db.binned_tasks(&board.row().id)
    }

    /// Returns the deleted task `id` when the account owns the board it was deleted from.
    pub fn binned_task_board(&self, id: &str) -> DbResult<Option<OwnedBinned>> {
        let txn = self
            .db
            .read()
            .context("Failed to begin a read transaction")?;
        let Some(row) =
            read_in::<BinRow>(&txn, BIN, id).context("Failed to read the binned task")?
        else {
            return Ok(None);
        };
        if !self
            .reaches(&txn, &row.board_id)
            .context("Failed to check the board role")?
        {
            return Ok(None);
        }
        self.mark_used(&row.board_id);
        Ok(Some(OwnedBinned { row }))
    }

    /// Deletes a deleted task for good when its board allows it.
    pub fn purge_binned_task(&self, binned: &OwnedBinned) -> DbResult<PurgeOutcome> {
        self.db.purge_binned_task(binned.id())
    }

    /// Deletes every task in the recycle bin of `board` for good. Returns how many it deleted.
    pub fn purge_board_bin(&self, board: &OwnedBoard) -> DbResult<u64> {
        self.db.purge_board_bin(&board.row().id)
    }

    /// Puts a deleted task back as of `now` in Unix seconds.
    pub fn restore_task(
        &self,
        binned: &OwnedBinned,
        now: i64,
        wip: WipCheck,
        actor: Actor<'_>,
    ) -> DbResult<RestoreOutcome> {
        self.db.restore_task(binned.id(), now, wip, actor)
    }

    /// Notifies the account that `actor` deleted `task`, which is gone from the board by now.
    pub fn notify_task_deleted(&self, task: &OwnedTask, actor: Actor<'_>) -> DbResult<()> {
        self.db.notify(Change::TaskDeleted(task.row()), actor)
    }

    /// Notifies the account that `actor` renamed `column` to `name`.
    pub fn notify_column_renamed(
        &self,
        column: &OwnedColumn,
        name: &str,
        actor: Actor<'_>,
    ) -> DbResult<()> {
        let change = Change::ColumnRenamed {
            column: column.row(),
            name,
        };
        self.db.notify(change, actor)
    }

    /// Notifies the account that `actor` deleted `column`.
    pub fn notify_column_deleted(&self, column: &OwnedColumn, actor: Actor<'_>) -> DbResult<()> {
        self.db.notify(Change::ColumnDeleted(column.row()), actor)
    }

    /// Notifies the account that `actor` deleted `board`.
    pub fn notify_board_deleted(&self, board: &OwnedBoard, actor: Actor<'_>) -> DbResult<()> {
        self.db.notify(Change::BoardDeleted(board.row()), actor)
    }

    /// Returns up to `limit` of the account's notifications, newest first, older than the
    /// sequence number `before` when given.
    pub fn notifications(&self, before: Option<u64>, limit: usize) -> DbResult<NotificationPage> {
        self.db.notifications(&self.account, before, limit)
    }

    /// Marks one of the account's notifications read and returns how many remain unread, or
    /// [`None`] when the account has no such notification.
    pub fn mark_notification_read(&self, seq: u64) -> DbResult<Option<usize>> {
        self.db.mark_notification_read(&self.account, seq)
    }

    /// Marks every notification of the account read.
    pub fn mark_all_notifications_read(&self) -> DbResult<()> {
        self.db.mark_all_notifications_read(&self.account)
    }

    /// Removes one of the account's notifications and returns how many remain unread, or
    /// [`None`] when the account has no such notification.
    pub fn delete_notification(&self, seq: u64) -> DbResult<Option<usize>> {
        self.db.delete_notification(&self.account, seq)
    }

    /// Removes every notification of the account.
    pub fn delete_all_notifications(&self) -> DbResult<()> {
        self.db.delete_all_notifications(&self.account)
    }

    /// Reorders a task's subtasks to the given id sequence. A live owner lease holding a fence
    /// other than `fence` refuses the reorder.
    pub fn reorder_subtasks(
        &self,
        task: &OwnedTask,
        order: &[String],
        fence: Option<u64>,
    ) -> DbResult<FencedWrite<()>> {
        self.db.reorder_subtasks(&task.row().id, order, fence)
    }

    /// Appends a comment and its history event in one write.
    pub fn add_comment(
        &self,
        task: &OwnedTask,
        new: NewComment<'_>,
        actor: Actor<'_>,
        fence: Option<u64>,
    ) -> DbResult<FencedWrite<TaskComment>> {
        self.db.add_comment(&task.row().id, new, actor, fence)
    }

    /// Returns who `name` addresses on the board: the owner for `owner` or the owner's username,
    /// else an agent role of the owner's account that holds the board, else a board member who
    /// may write, so a role wins over a member of the same name. A role name matches in any
    /// case. Returns [`None`] when the name is none of these.
    pub fn resolve_addressee(&self, board: &OwnedBoard, name: &str) -> DbResult<Option<Addressee>> {
        if name == OWNER_ADDRESSEE {
            return Ok(Some(Addressee::Owner));
        }
        let board_id = &board.row().id;
        let members = self
            .db
            .board_members(board_id)
            .context("Failed to list the board members")?;
        let named = members
            .into_iter()
            .find(|member| member.user.username.eq_ignore_ascii_case(name));
        if named.as_ref().is_some_and(|member| member.role.is_owner()) {
            return Ok(Some(Addressee::Owner));
        }
        for role in self
            .db
            .list_agent_roles(&board.row().owner_id)
            .context("Failed to list the owner's agent roles")?
        {
            if role.name.eq_ignore_ascii_case(name)
                && self
                    .db
                    .agent_role_boards(&role.id)
                    .context("Failed to list the boards of an agent role")?
                    .contains(board_id)
            {
                return Ok(Some(Addressee::Role {
                    id: role.id,
                    name: role.name,
                }));
            }
        }
        Ok(named
            .filter(|member| member.role.writes())
            .map(|member| Addressee::Member {
                username: member.user.username,
            }))
    }

    /// Returns who a question on the board can ask: the owner, then the members who may write, then
    /// the owner's agent roles that hold the board.
    pub fn question_addressees(&self, board: &OwnedBoard) -> DbResult<Vec<Addressee>> {
        let board_id = &board.row().id;
        let mut roles = Vec::new();
        for role in self
            .db
            .list_agent_roles(&board.row().owner_id)
            .context("Failed to list the owner's agent roles")?
        {
            let boards = self
                .db
                .agent_role_boards(&role.id)
                .context("Failed to list the boards of an agent role")?;
            if boards.contains(board_id) {
                roles.push(Addressee::Role {
                    id: role.id,
                    name: role.name,
                });
            }
        }
        let mut addressees = vec![Addressee::Owner];
        for member in self
            .db
            .board_members(board_id)
            .context("Failed to list the board members")?
        {
            let username = member.user.username;
            let shadowed = username == OWNER_ADDRESSEE
                || roles.iter().any(|role| {
                    matches!(role, Addressee::Role { name, .. } if name.eq_ignore_ascii_case(&username))
                });
            if member.role.writes() && !member.role.is_owner() && !shadowed {
                addressees.push(Addressee::Member { username });
            }
        }
        addressees.extend(roles);
        Ok(addressees)
    }

    /// Returns the unanswered questions addressed to `reader` on the boards the token reaches,
    /// oldest first. A question with no addressee, or one that names the owner or no role or
    /// member that holds the board, is the owner's, who is the board's owner with no role. A
    /// question for a role is the role's, and one for a member is that member's in the browser.
    /// A question on a card in a column with `is_done` set is left out, and returns when the card
    /// leaves that column.
    ///
    /// # Errors
    ///
    /// Returns an error when a board or its snapshot cannot be read.
    pub fn open_questions(&self, reader: &QuestionReader) -> DbResult<Vec<OpenQuestion>> {
        let mut found = Vec::new();
        for board in self
            .list_accessible_boards()
            .context("Failed to list the accessible boards")?
        {
            let Some(snapshot) = self
                .search_snapshot(&board.id)
                .context("Failed to read the board snapshot")?
            else {
                continue;
            };
            let columns = snapshot
                .columns()
                .context("Failed to list the board columns")?;
            let owner = board.owner_id == self.account.as_str() && reader.role_id.is_none();
            let owned = Owned(board);
            let mut resolved: HashMap<String, Option<Addressee>> = HashMap::new();
            for id in snapshot
                .task_ids()
                .context("Failed to list the board tasks")?
            {
                let Some(task) = snapshot.task(&id).context("Failed to read the task")? else {
                    continue;
                };
                let column = columns.iter().find(|column| column.id == task.column_id);
                if column.is_some_and(|column| column.is_done) {
                    continue;
                }
                let column_name = column.map_or_else(String::new, |column| column.name.clone());
                for comment in task.comments {
                    let Some(question) = comment.question.as_ref() else {
                        continue;
                    };
                    if question.answer.is_some() {
                        continue;
                    }
                    let mine = match question
                        .addressee
                        .as_deref()
                        .filter(|_| !question.for_owner())
                    {
                        None => owner,
                        Some(name) => {
                            let addressee = match resolved.get(name) {
                                Some(addressee) => addressee.clone(),
                                None => {
                                    let addressee = self
                                        .resolve_addressee(&owned, name)
                                        .context("Failed to resolve the addressee")?;
                                    resolved.insert(name.to_string(), addressee.clone());
                                    addressee
                                }
                            };
                            match addressee {
                                Some(Addressee::Role { id, .. }) => {
                                    reader.role_id.as_deref() == Some(id.as_str())
                                }
                                Some(Addressee::Member { username }) => reader
                                    .member
                                    .as_deref()
                                    .is_some_and(|member| member.eq_ignore_ascii_case(&username)),
                                Some(Addressee::Owner) | None => owner,
                            }
                        }
                    };
                    if mine {
                        found.push(OpenQuestion {
                            board_id: owned.row().id.clone(),
                            board_name: owned.row().name.clone(),
                            column_id: task.column_id.clone(),
                            column_name: column_name.clone(),
                            task_id: task.id.clone(),
                            task_name: task.name.clone(),
                            comment,
                        });
                    }
                }
            }
        }
        found.sort_by(|a, b| {
            (&a.comment.created_at, &a.comment.id).cmp(&(&b.comment.created_at, &b.comment.id))
        });
        Ok(found)
    }

    /// Appends a question comment, labels the task `needs:human` when the question asks the owner,
    /// dropping the tier labels, and, with `to`, moves it to the `blocked` column, all in one
    /// write.
    pub fn post_question(
        &self,
        task: &OwnedTask,
        new: NewComment<'_>,
        question: CommentQuestion,
        to: Option<QuestionMove<'_>>,
        guard: QuestionGuard,
        actor: Actor<'_>,
    ) -> DbResult<QuestionWrite> {
        self.db
            .post_question(&task.row().id, new, question, to, guard, actor)
    }

    /// Appends a `blocked` comment and sets the `needs:lead` or `needs:planner` label of `tier`,
    /// dropping the other tier's, all in one write that keeps the task in its column.
    pub fn escalate_task(
        &self,
        task: &OwnedTask,
        new: NewComment<'_>,
        tier: EscalationTier,
        actor: Actor<'_>,
        fence: Option<u64>,
    ) -> DbResult<FencedWrite<TaskComment>> {
        self.db
            .escalate_task(&task.row().id, new, tier, actor, fence)
    }

    /// Records the answer to a question comment, removes `needs:human` when `for_owner` says it
    /// closes a question for the owner and moves the task to the destination of the choice, all in
    /// one write, unless another question for the owner on the task is open. A question whose
    /// addressee resolves to the owner or to nothing counts for the owner, and those addressees are
    /// resolved just before the write, so a role revoked after it is not seen.
    pub fn answer_question(
        &self,
        task: &OwnedTask,
        comment_id: &str,
        answer: QuestionAnswer,
        position: f64,
        for_owner: bool,
        actor: Actor<'_>,
    ) -> DbResult<QuestionWrite> {
        // Read the board the addressees resolve against
        let Some(board) = self
            .board(task.board_id())
            .context("Failed to read the board of the task")?
        else {
            return Ok(QuestionWrite::NotFound);
        };

        // Collect the open questions that still wait on the owner
        let mut waiting_ids = Vec::new();
        for comment in &task.row().comments {
            let Some(question) = comment.question.as_ref() else {
                continue;
            };
            if question.answer.is_some() || comment.id == comment_id {
                continue;
            }
            let Some(name) = question
                .addressee
                .as_deref()
                .filter(|_| !question.for_owner())
            else {
                continue;
            };
            let addressee = self
                .resolve_addressee(&board, name)
                .context("Failed to resolve the addressee")?;
            if matches!(addressee, Some(Addressee::Owner) | None) {
                waiting_ids.push(comment.id.clone());
            }
        }

        // Write the answer with the resolved ids
        let owner = AnswerOwner {
            for_owner,
            waiting_ids: &waiting_ids,
        };
        self.db
            .answer_question(&task.row().id, comment_id, answer, position, owner, actor)
    }

    /// Stores `resolution` on the proposal of comment `comment_id` in one write, unless the
    /// proposal has a resolution already, and an interrupted one counts as none.
    pub fn claim_proposal(
        &self,
        task: &OwnedTask,
        comment_id: &str,
        resolution: ProposalResolution,
        actor: Actor<'_>,
    ) -> DbResult<ProposalClaim> {
        self.db
            .claim_proposal(&task.row().id, comment_id, resolution, actor)
    }

    /// Records what an apply did on the proposal of comment `comment_id` and returns the comment,
    /// when the proposal is still applying.
    pub fn finish_proposal(
        &self,
        task: &OwnedTask,
        comment_id: &str,
        resolution: ProposalResolution,
        actor: Actor<'_>,
    ) -> DbResult<Option<TaskComment>> {
        self.db
            .finish_proposal(&task.row().id, comment_id, resolution, actor)
    }

    /// Deletes a comment from a task, logging the deletion in the same write. With an `owner`,
    /// only a comment that API token wrote may go.
    pub fn delete_comment(
        &self,
        task: &OwnedTask,
        comment_id: &str,
        owner: Option<&str>,
        actor: Actor<'_>,
    ) -> DbResult<CommentWrite<()>> {
        self.db
            .delete_comment(&task.row().id, comment_id, owner, actor)
    }

    /// Replaces the body of a comment, logging the edit in the same write. A comment another
    /// account posted, or that a token edited, loses the account it records, and every edit
    /// records the editor's `credential_kind`. With an `owner`, only a comment that API
    /// token wrote may change.
    pub fn edit_comment(
        &self,
        task: &OwnedTask,
        comment_id: &str,
        body: &str,
        owner: Option<&str>,
        credential_kind: WriterKind,
        actor: Actor<'_>,
    ) -> DbResult<CommentWrite<TaskComment>> {
        let editor = CommentEditor {
            account: self.account.as_str(),
            credential_kind,
        };
        self.db
            .edit_comment(&task.row().id, comment_id, body, owner, editor, actor)
    }

    /// Toggles the `handle` account's `emoji` reaction to a comment.
    pub fn toggle_comment_reaction(
        &self,
        task: &OwnedTask,
        comment_id: &str,
        emoji: &str,
        handle: &str,
        actor: Actor<'_>,
    ) -> DbResult<CommentWrite<TaskComment>> {
        self.db
            .toggle_comment_reaction(&task.row().id, comment_id, emoji, handle, actor)
    }

    /// Links `task` to `target`, both on the account's boards, recording the API `token_id` that
    /// asked. A live owner lease on `task` holding a fence other than `fence` refuses the link.
    /// Only `task` is fenced, never `target`.
    pub fn add_task_link(
        &self,
        task: &OwnedTask,
        kind: LinkKind,
        target: &OwnedTask,
        token_id: Option<&str>,
        actor: Actor<'_>,
        fence: Option<u64>,
    ) -> DbResult<FencedWrite<LinkAddOutcome>> {
        self.db.add_task_link(
            &task.row().id,
            kind,
            &target.row().id,
            token_id,
            actor,
            fence,
        )
    }

    /// Adds `link`, when given, and runs `f` on `task` in one write that commits only when both
    /// succeed. `link` is the holder, the kind and the other task, as [`AccountDb::add_task_link`]
    /// takes them. A live owner lease on `task` holding a fence other than `fence` refuses the
    /// write. Only `task` is fenced, never the other task of the link.
    ///
    /// # Errors
    ///
    /// Returns the database error when a read, the link or the store fails, and writes nothing.
    pub fn link_and_change_task<R, F>(
        &self,
        task: &OwnedTask,
        link: Option<(&OwnedTask, LinkKind, &OwnedTask)>,
        token_id: Option<&str>,
        actor: Actor<'_>,
        fence: Option<u64>,
        f: F,
    ) -> DbResult<FencedWrite<LinkedChange<R>>>
    where
        F: FnOnce(&mut TaskRow) -> (R, bool),
    {
        let link = link.map(|(holder, kind, target)| (&*holder.row().id, kind, &*target.row().id));
        self.db
            .link_and_change_task(&task.row().id, link, token_id, actor, fence, f)
    }

    /// Moves `task` under `umbrella`, both on the account's boards, in one write. A live owner
    /// lease on `task` holding a fence other than `fence` refuses the change. Only `task` is
    /// fenced, never `umbrella`.
    pub fn change_umbrella(
        &self,
        task: &OwnedTask,
        umbrella: &OwnedTask,
        actor: Actor<'_>,
        fence: Option<u64>,
    ) -> DbResult<FencedWrite<UmbrellaChange>> {
        let held = task.row().links.iter();
        if let Some(link) = held.clone().find(|link| link.kind == LinkKind::Parent) {
            self.check_task_granted(&link.target_id)
                .context("Failed to check the task grant")?;
            self.check_linked_role(&link.target_id)
                .context("Failed to check the linked task role")?;
        }
        self.db
            .change_umbrella(&task.row().id, &umbrella.row().id, actor, fence)
    }

    /// Returns the events of `history` the token may read.
    pub fn visible_history(&self, history: &[TaskEvent]) -> DbResult<Vec<TaskEvent>> {
        let mut reads = self.link_reads().context("Failed to open the link reads")?;
        let restricted = self.restricted();
        let mut shown = Vec::new();
        for event in history {
            if reads
                .shows_event(event)
                .context("Failed to check the event")?
            {
                shown.push(event.clone());
            }
        }
        redacted_history(
            shown,
            |_| Ok(true),
            |column| {
                if restricted {
                    reads.column_outside_set(column)
                } else {
                    Ok(false)
                }
            },
        )
    }

    /// Returns a task's links as seen from it, without a link to a task the account holds no role
    /// on or the token's set leaves out. Returns [`None`] when the account does not own the task.
    pub fn list_task_links(&self, task_id: &str) -> DbResult<Option<Vec<TaskLink>>> {
        if self
            .owned_head(task_id)
            .context("Failed to read the task")?
            .is_none()
        {
            return Ok(None);
        }
        Ok(Some(
            self.link_reads()
                .context("Failed to open the link reads")?
                .task_links(task_id)
                .context("Failed to list the task links")?,
        ))
    }

    /// Returns the board a task sits on; [`None`] when the account does not own the task.
    pub fn task_board_id(&self, task_id: &str) -> DbResult<Option<String>> {
        Ok(self
            .owned_head(task_id)
            .context("Failed to read the task")?
            .map(|(_, board_id)| board_id))
    }

    /// Deletes a link listed on a task, whichever task holds it. With an `owner`, only a link that
    /// API token created may go. A token with a set must reach both ends of the link. A live
    /// owner lease on `task` holding a fence other than `fence` refuses the deletion.
    pub fn delete_task_link(
        &self,
        task: &OwnedTask,
        link_id: &str,
        owner: Option<&str>,
        actor: Actor<'_>,
        fence: Option<u64>,
    ) -> DbResult<FencedWrite<LinkDeleteOutcome>> {
        let links = self
            .db
            .list_task_links(&task.row().id)
            .context("Failed to list the task links")?
            .unwrap_or_default();
        if let Some(link) = links.iter().find(|link| link.id == link_id) {
            if self.restricted() {
                self.check_task_granted(&link.target_id)
                    .context("Failed to check the task grant")?;
            }
            self.check_linked_role(&link.target_id)
                .context("Failed to check the linked task role")?;
        }
        self.db
            .delete_task_link(&task.row().id, link_id, owner, actor, fence)
    }

    /// Changes the type of a link listed on a task, whichever task holds it. With an `owner`, only
    /// a link that API token created may change. A token with a set must reach both ends of the
    /// link. A live owner lease on `task` holding a fence other than the retype's refuses the
    /// change.
    pub fn retype_task_link(
        &self,
        task: &OwnedTask,
        link_id: &str,
        retype: LinkRetype<'_>,
        actor: Actor<'_>,
    ) -> DbResult<FencedWrite<LinkRetypeOutcome>> {
        let links = self
            .db
            .list_task_links(&task.row().id)
            .context("Failed to list the task links")?
            .unwrap_or_default();
        if let Some(link) = links.iter().find(|link| link.id == link_id) {
            if self.restricted() {
                self.check_task_granted(&link.target_id)
                    .context("Failed to check the task grant")?;
            }
            self.check_linked_role(&link.target_id)
                .context("Failed to check the linked task role")?;
        }
        self.db
            .retype_task_link(&task.row().id, link_id, retype, actor)
    }

    /// Returns true when a `blocked_by` target of `task` sits in a column that is not done.
    pub fn task_blocked(&self, task: &TaskRow) -> DbResult<bool> {
        self.link_reads()
            .context("Failed to open the link reads")?
            .blocked(&task.links)
    }

    /// Returns a check of whether a `blocked_by` link among the links it is handed names a task in
    /// a column that is not done. The check reads each named task once, however many lists name
    /// it.
    pub fn blocked_check(&self) -> DbResult<impl FnMut(&[TaskLink]) -> DbResult<bool> + use<>> {
        let mut reads = self.link_reads().context("Failed to open the link reads")?;
        Ok(move |links: &[TaskLink]| reads.blocked(links))
    }

    /// Returns [`LinkReads`] that read the token's own boards and record no board as used.
    pub fn unrecorded_link_reads(&self) -> DbResult<LinkReads> {
        Ok(LinkReads {
            record_use: false,
            ..self.link_reads().context("Failed to open the link reads")?
        })
    }

    /// Returns the reads of linked tasks for one request, see [`LinkReads`].
    pub fn link_reads(&self) -> DbResult<LinkReads> {
        Ok(LinkReads {
            txn: self
                .db
                .read()
                .context("Failed to begin a read transaction")?,
            db: self.db.clone(),
            account: self.account.clone(),
            access: self.boards.clone(),
            record_use: true,
            heads: HashMap::new(),
            boards: HashMap::new(),
            board_names: HashMap::new(),
            open: HashMap::new(),
        })
    }

    /// Makes a holder the owner of a task in one write transaction.
    pub fn grab_owner(
        &self,
        task: &OwnedTask,
        request: &GrabRequest,
        actor: Actor<'_>,
    ) -> DbResult<OwnerOutcome> {
        self.db.grab_owner(&task.row().id, request, actor)
    }

    /// Extends the live lease of a holder.
    pub fn renew_owner(
        &self,
        task: &OwnedTask,
        holder: &OwnerHolder,
        fence: u64,
        ttl_seconds: i64,
        role: Option<&str>,
    ) -> DbResult<OwnerOutcome> {
        self.db
            .renew_owner(&task.row().id, holder, fence, ttl_seconds, role)
    }

    /// Ends the live lease of a holder and keeps the name.
    pub fn release_owner(
        &self,
        task: &OwnedTask,
        holder: &OwnerHolder,
        fence: u64,
        actor: Actor<'_>,
    ) -> DbResult<OwnerOutcome> {
        self.db.release_owner(&task.row().id, holder, fence, actor)
    }

    /// Sets or clears an epic's closed flag in one write transaction.
    pub fn set_epic_closed(
        &self,
        task: &OwnedTask,
        closed: bool,
        actor: Actor<'_>,
    ) -> DbResult<EpicCloseOutcome> {
        self.db.set_epic_closed(&task.row().id, closed, actor)
    }

    /// Attaches a file to a task.
    pub fn add_attachment(
        &self,
        task: &OwnedTask,
        name: &str,
        mime: &str,
        bytes: &[u8],
        uploaded_by: Actor<'_>,
    ) -> DbResult<Option<TaskAttachment>> {
        self.db
            .add_attachment(&task.row().id, name, mime, bytes, uploaded_by)
    }

    /// Attaches a link to a task.
    pub fn add_link(
        &self,
        task: &OwnedTask,
        name: &str,
        url: &str,
        uploaded_by: Actor<'_>,
    ) -> DbResult<Option<TaskAttachment>> {
        self.db.add_link(&task.row().id, name, url, uploaded_by)
    }

    /// Makes one of a task's image attachments its cover, or stops it being the cover.
    pub fn set_cover(
        &self,
        task: &OwnedTask,
        attachment_id: &str,
        cover: CoverChange,
        actor: Actor<'_>,
    ) -> DbResult<Option<bool>> {
        self.db
            .set_cover(&task.row().id, attachment_id, cover, actor)
    }

    /// Attaches a text document to a task.
    pub fn add_document(
        &self,
        task: &OwnedTask,
        name: &str,
        text: &str,
        uploaded_by: Actor<'_>,
    ) -> DbResult<Option<TaskAttachment>> {
        self.db
            .add_document(&task.row().id, name, text, uploaded_by)
    }

    /// Saves the content of one of a task's text documents, which keeps the earlier content as
    /// a version.
    pub fn save_document(
        &self,
        task: &OwnedTask,
        attachment_id: &str,
        name: Option<&str>,
        text: &str,
        actor: Actor<'_>,
    ) -> DbResult<Option<TaskAttachment>> {
        self.db
            .save_document(&task.row().id, attachment_id, name, text, actor)
    }

    /// Reads one earlier content of one of a task's text documents. Returns [`None`] when the
    /// task holds no such document or version.
    pub fn read_document_version(
        &self,
        task: &OwnedTask,
        attachment_id: &str,
        version_id: &str,
    ) -> DbResult<Option<Vec<u8>>> {
        let held = task
            .row()
            .attachments
            .iter()
            .any(|a| a.id == attachment_id && a.versions.iter().any(|v| v.id == version_id));
        if !held {
            return Ok(None);
        }
        self.db.read_attachment_data(version_id)
    }

    /// Attaches a received file to a task.
    pub fn add_attachment_file(
        &self,
        task: &OwnedTask,
        name: &str,
        mime: &str,
        upload: &Incoming,
        uploaded_by: Actor<'_>,
    ) -> DbResult<Option<TaskAttachment>> {
        self.db
            .add_attachment_file(&task.row().id, name, mime, upload, uploaded_by)
    }

    /// Replaces the file of one of a task's file attachments with a received file, keeping its id
    /// and name and dropping the old bytes. Returns [`None`] when the task holds no such file
    /// attachment.
    pub fn replace_attachment_file(
        &self,
        task: &OwnedTask,
        attachment_id: &str,
        mime: &str,
        upload: &Incoming,
        actor: Actor<'_>,
    ) -> DbResult<Option<TaskAttachment>> {
        self.db
            .replace_attachment_file(&task.row().id, attachment_id, mime, upload, actor)
    }

    /// Refuses an upload of `bytes` called `name` to `task` that repeats the name of one of its
    /// attachments, or would leave the task past its attachment count or its owner past the
    /// stored-bytes quota.
    pub fn check_attachment_room(&self, task: &OwnedTask, name: &str, bytes: u64) -> DbResult<()> {
        self.db.check_attachment_room(&task.row().id, name, bytes)
    }

    /// Refuses a replacement of `attachment_id` of `task` by a file of `declared` bytes that
    /// would leave the board or the owner past the stored-bytes quota, counting the old file as
    /// freed.
    pub fn check_replace_room(
        &self,
        task: &OwnedTask,
        attachment_id: &str,
        declared: u64,
    ) -> DbResult<()> {
        self.db
            .check_replace_room(&task.row().id, attachment_id, declared)
    }

    /// Starts receiving the bytes of an attachment into a file.
    pub fn receive_attachment(&self) -> DbResult<Incoming> {
        self.db.receive_attachment()
    }

    /// Opens the file of one of a task's attachments and returns it with its length, or [`None`]
    /// when the task holds no such attachment or no file holds it.
    pub fn open_attachment(
        &self,
        task: &OwnedTask,
        attachment_id: &str,
    ) -> DbResult<Option<(File, u64)>> {
        if !task.row().attachments.iter().any(|a| a.id == attachment_id) {
            return Ok(None);
        }
        self.db.open_attachment(attachment_id)
    }

    /// Reads the bytes of one of a task's attachments; [`None`] when the task holds no such
    /// attachment.
    pub fn read_attachment_data(
        &self,
        task: &OwnedTask,
        attachment_id: &str,
    ) -> DbResult<Option<Vec<u8>>> {
        if !task.row().attachments.iter().any(|a| a.id == attachment_id) {
            return Ok(None);
        }
        self.db.read_attachment_data(attachment_id)
    }

    /// Renames one of a task's attachments, which keeps its extension, and returns [`None`] if the
    /// task holds no such attachment.
    pub fn rename_attachment(
        &self,
        task: &OwnedTask,
        attachment_id: &str,
        name: &str,
        actor: Actor<'_>,
    ) -> DbResult<Option<TaskAttachment>> {
        self.db
            .rename_attachment(&task.row().id, attachment_id, name, actor)
    }

    /// Deletes one of a task's attachments.
    pub fn delete_attachment(
        &self,
        task: &OwnedTask,
        attachment_id: &str,
        actor: Actor<'_>,
    ) -> DbResult<bool> {
        self.db
            .delete_attachment(&task.row().id, attachment_id, actor)
    }

    /// Bumps a task's completed-pomodori counter.
    pub fn record_pomodoro_complete(&self, task: &OwnedTask) -> DbResult<()> {
        self.db.record_pomodoro_complete(&task.row().id)
    }

    /// Bumps a task's interruption counter.
    pub fn record_interruption(&self, task: &OwnedTask) -> DbResult<()> {
        self.db.record_interruption(&task.row().id)
    }

    /// Returns field `id` when the account owns its board.
    pub fn field(&self, id: &str) -> DbResult<Option<OwnedField>> {
        self.on_owned_board(FIELD_DEFS, id, |field: &FieldDefRow| &field.board_id)
    }

    /// Returns a board's custom fields in position order; empty for another account's board.
    pub fn list_fields(&self, board_id: &str) -> DbResult<Vec<FieldDefRow>> {
        self.on_own_board(board_id, || self.db.list_fields(board_id))
    }

    /// Stores a new field at the end of a board's list, refusing a key the board already has.
    pub fn create_field(
        &self,
        board: &OwnedBoard,
        field: FieldDefRow,
    ) -> DbResult<FieldCreateOutcome> {
        let field = FieldDefRow {
            board_id: board.row().id.clone(),
            ..field
        };
        self.db.create_field(field)
    }

    /// Runs `f` on a field definition in one write transaction, storing it when `f` reports a
    /// change.
    pub fn apply_field_change<R, F>(&self, field: &OwnedField, f: F) -> DbResult<Option<R>>
    where
        F: FnOnce(&mut FieldDefRow) -> (R, bool),
    {
        self.db.apply_field_change(&field.row().id, f)
    }

    /// Converts a field and its board's values in one write transaction.
    pub fn convert_field<E, F>(
        &self,
        field: &OwnedField,
        f: F,
    ) -> DbResult<Option<Result<FieldDefRow, E>>>
    where
        F: FnOnce(&FieldDefRow, &mut [TaskRow]) -> Result<FieldDefRow, E>,
    {
        self.db.convert_field(&field.row().id, f)
    }

    /// Deletes a field and its value on every task of its board.
    pub fn delete_field(&self, field: &OwnedField) -> DbResult<bool> {
        self.db.delete_field(&field.row().id)
    }

    /// Returns dashboard `id` when the account holds it. A token with a set of boards sees none,
    /// since a dashboard may come to show any board.
    pub fn dashboard(&self, id: &str) -> DbResult<Option<OwnedDashboard>> {
        if self.restricted() {
            return Ok(None);
        }
        Ok(self
            .db
            .dashboard(self.account.as_str(), id)
            .context("Failed to read the dashboard")?
            .map(Owned))
    }

    /// Returns the account's dashboards, oldest first, and none to a token with a set of boards.
    pub fn list_dashboards(&self) -> DbResult<Vec<DashboardRow>> {
        if self.restricted() {
            return Ok(Vec::new());
        }
        self.db.list_dashboards(self.account.as_str())
    }

    /// Stores a new dashboard named `name`, and refuses it while the account holds the most it
    /// may.
    pub fn create_dashboard(&self, name: &str) -> DbResult<DashboardRow> {
        self.db.create_dashboard(self.account.as_str(), name)
    }

    /// Renames `dashboard`. Returns [`None`] when it was deleted meanwhile.
    pub fn rename_dashboard(
        &self,
        dashboard: &OwnedDashboard,
        name: &str,
    ) -> DbResult<Option<DashboardRow>> {
        self.db.rename_dashboard(&dashboard.row().id, name)
    }

    /// Deletes `dashboard` and returns whether it still existed.
    pub fn delete_dashboard(&self, dashboard: &OwnedDashboard) -> DbResult<bool> {
        self.db.delete_dashboard(&dashboard.row().id)
    }

    /// Adds a widget to `dashboard`, and refuses it while the dashboard holds the most it may.
    pub fn add_widget(&self, dashboard: &OwnedDashboard, new: NewWidget) -> DbResult<WidgetAdded> {
        self.db.add_widget(&dashboard.row().id, new)
    }

    /// Applies `edit` to a widget of `dashboard`. Returns [`None`] when it was deleted meanwhile.
    pub fn update_widget(
        &self,
        dashboard: &OwnedDashboard,
        widget_id: &str,
        edit: WidgetEdit,
    ) -> DbResult<Option<DashboardWidget>> {
        self.db.update_widget(&dashboard.row().id, widget_id, edit)
    }

    /// Puts the widgets of `dashboard` in the order of `order`, which must name each one once.
    pub fn reorder_widgets(
        &self,
        dashboard: &OwnedDashboard,
        order: &[String],
    ) -> DbResult<WidgetsReordered> {
        self.db.reorder_widgets(&dashboard.row().id, order)
    }

    /// Removes a widget from `dashboard` and returns whether it still existed.
    pub fn delete_widget(&self, dashboard: &OwnedDashboard, widget_id: &str) -> DbResult<bool> {
        self.db.delete_widget(&dashboard.row().id, widget_id)
    }

    /// Returns agent role `id` of the account.
    pub fn agent_role(&self, id: &str) -> DbResult<Option<AgentRoleRow>> {
        self.db.agent_role(self.account.as_str(), id)
    }

    /// Returns the account's agent roles, by name.
    pub fn list_agent_roles(&self) -> DbResult<Vec<AgentRoleRow>> {
        self.db.list_agent_roles(self.account.as_str())
    }

    /// Returns the ids of the boards `role` is granted on that lie within the token's set.
    pub fn agent_role_boards(&self, role: &AgentRoleRow) -> DbResult<Vec<String>> {
        let mut boards = self
            .db
            .agent_role_boards(&role.id)
            .context("Failed to list the boards of an agent role")?;
        boards.retain(|board_id| self.boards.allows(board_id));
        Ok(boards)
    }

    /// Stores a new agent role, and refuses it while another holds the name or the account holds
    /// the most it may.
    pub fn create_agent_role(
        &self,
        name: &str,
        permissions: BTreeSet<Permission>,
        all: bool,
    ) -> DbResult<AgentRoleRow> {
        self.db
            .create_agent_role(self.account.as_str(), name, permissions, all)
    }

    /// Renames agent role `id` and replaces its template where `name` and `permissions` are set,
    /// and sets or clears its all grant where `all` is set. Returns [`None`] when the account holds
    /// no such role.
    pub fn update_agent_role(
        &self,
        id: &str,
        name: Option<&str>,
        permissions: Option<BTreeSet<Permission>>,
        all: Option<bool>,
    ) -> DbResult<Option<AgentRoleRow>> {
        self.db
            .update_agent_role(self.account.as_str(), id, name, permissions, all)
    }

    /// Grants agent role `role_id` on a board the account owns. Returns `false` when the account
    /// holds no such role.
    pub fn grant_agent_role(&self, role_id: &str, board: &OwnedBoard) -> DbResult<bool> {
        self.db
            .grant_agent_role(self.account.as_str(), role_id, &board.row().id)
    }

    /// Creates the standard roles the account lacks and grants every board in `boards` to all six,
    /// as [`Db::ensure_standard_roles`] does. Returns [`None`], storing nothing, when a board is
    /// gone or no longer owned.
    pub fn ensure_standard_roles(&self, boards: &[OwnedBoard]) -> DbResult<Option<StandardRoles>> {
        self.db.ensure_standard_roles(self.account.as_str(), boards)
    }

    /// Revokes agent role `role_id` on board `board_id` with the tokens issued as it that reach
    /// the board. Returns how many live tokens it deleted, or [`None`] when the account holds no
    /// such role or the role held no such grant.
    pub fn revoke_agent_role(&self, role_id: &str, board_id: &str) -> DbResult<Option<u64>> {
        self.db
            .revoke_agent_role(self.account.as_str(), role_id, board_id)
    }

    /// Deletes the tokens issued as role `role_id` that reach any board in `board_ids`, or every
    /// token issued as it when `board_ids` is [`None`], and keeps the role and its grants. All
    /// boards go in one write, and a token that reaches several boards counts once. Returns how
    /// many live tokens it deleted, or [`None`] when the account holds no such role.
    pub fn revoke_role_tokens(
        &self,
        role_id: &str,
        board_ids: Option<&[&str]>,
    ) -> DbResult<Option<u64>> {
        self.db
            .revoke_role_tokens(self.account.as_str(), role_id, board_ids)
    }

    /// Deletes role `role_id` with its grants and every token issued as it. Returns how many live
    /// tokens it deleted, or [`None`] when the account holds no such role.
    pub fn delete_agent_role(&self, role_id: &str) -> DbResult<Option<u64>> {
        self.db.delete_agent_role(self.account.as_str(), role_id)
    }

    /// Returns webhook `id` when the account owns its board.
    pub fn webhook(&self, id: &str) -> DbResult<Option<OwnedWebhook>> {
        self.on_owned_board(WEBHOOKS, id, |hook: &WebhookRow| &hook.board_id)
    }

    /// Returns a board's webhooks, oldest first, and none for another account's board.
    pub fn list_webhooks(&self, board_id: &str) -> DbResult<Vec<WebhookRow>> {
        self.on_own_board(board_id, || self.db.list_webhooks(board_id))
    }

    /// Stores a new webhook on a board, and refuses it while the board holds the most it may.
    pub fn create_webhook(&self, board: &OwnedBoard, hook: NewWebhook) -> DbResult<WebhookRow> {
        let hook = NewWebhook {
            board_id: board.row().id.clone(),
            ..hook
        };
        self.db.create_webhook(hook)
    }

    /// Applies a patch to a webhook and returns it as stored.
    pub fn update_webhook(
        &self,
        hook: &OwnedWebhook,
        patch: WebhookPatch,
    ) -> DbResult<Option<WebhookRow>> {
        self.db.update_webhook(&hook.row().id, patch)
    }

    /// Deletes a webhook.
    pub fn delete_webhook(&self, hook: &OwnedWebhook) -> DbResult<bool> {
        self.db.delete_webhook(&hook.row().id)
    }

    /// Returns inbound address `id` when the account owns its board.
    pub fn inbound_address(&self, id: &str) -> DbResult<Option<OwnedInbound>> {
        self.on_owned_board(INBOUND_ADDRESSES, id, |address: &InboundAddressRow| {
            &address.board_id
        })
    }

    /// Returns a board's inbound addresses, oldest first, and none for another account's board.
    pub fn list_inbound(&self, board_id: &str) -> DbResult<Vec<InboundAddressRow>> {
        self.on_own_board(board_id, || self.db.list_inbound(board_id))
    }

    /// Stores a new inbound address on a board, and refuses it while the board holds the most it
    /// may.
    pub fn create_inbound(&self, board: &OwnedBoard, new: NewInbound) -> DbResult<IssuedInbound> {
        let new = NewInbound {
            board_id: board.row().id.clone(),
            ..new
        };
        self.db.create_inbound(new)
    }

    /// Gives an inbound address a new secret and returns the new address.
    pub fn rotate_inbound(&self, address: &OwnedInbound) -> DbResult<Option<IssuedInbound>> {
        self.db.rotate_inbound(&address.row().id)
    }

    /// Replaces the presets of an inbound address and returns it, or [`None`] when it is unknown.
    pub fn set_inbound_presets(
        &self,
        address: &OwnedInbound,
        presets: InboundPresets,
    ) -> DbResult<Option<InboundAddressRow>> {
        self.db.set_inbound_presets(&address.row().id, presets)
    }

    /// Deletes an inbound address.
    pub fn delete_inbound(&self, address: &OwnedInbound) -> DbResult<bool> {
        self.db.delete_inbound(&address.row().id)
    }

    /// Returns time entry `id` when the account logged it and still holds a role on the board of
    /// its task, hiding one on a task outside the token's set.
    pub fn entry(&self, id: &str) -> DbResult<Option<OwnedEntry>> {
        let txn = self
            .db
            .read()
            .context("Failed to begin a read transaction")?;
        let entry = read_in::<TimeEntryRow>(&txn, TIME_ENTRIES, id)
            .context("Failed to read the time entry")?
            .filter(|entry| entry.account_id == self.account.as_str());
        if let Some(entry) = &entry
            && read_in::<TaskHead>(&txn, TASKS, &entry.task_id)
                .context("Failed to read the task")?
                .is_some()
            && task_role_in(&txn, &self.account, &entry.task_id)
                .context("Failed to check the task role")?
                .is_none()
        {
            return Ok(None);
        }
        if let Some(entry) = &entry
            && self.restricted()
            && !entry.task_id.is_empty()
            && self
                .owned_head(&entry.task_id)
                .context("Failed to read the task")?
                .is_none()
        {
            return Ok(None);
        }
        Ok(entry.map(Owned))
    }

    /// Drops from `entries` those on a task outside the token's set. Time without a task sits on
    /// no board and stays.
    fn reachable_entries(&self, entries: Vec<TimeEntryRow>) -> DbResult<Vec<TimeEntryRow>> {
        if !self.restricted() {
            return Ok(entries);
        }
        let txn = self
            .db
            .read()
            .context("Failed to begin a read transaction")?;
        let mut reachable = Vec::with_capacity(entries.len());
        for entry in entries {
            if entry.task_id.is_empty()
                || self
                    .task_granted_in(&txn, &entry.task_id)
                    .context("Failed to check the task grant")?
            {
                reachable.push(entry);
            }
        }
        Ok(reachable)
    }

    /// Returns the time entries on a task, newest first: every entry for the board's owner and the
    /// account's own for anyone else; empty for a task on a board the account holds no role on.
    pub fn list_entries(&self, task_id: &str) -> DbResult<Vec<TimeEntryRow>> {
        let Some(task) = self.task(task_id).context("Failed to read the task")? else {
            return Ok(Vec::new());
        };
        let mut entries = self
            .db
            .list_entries(task_id)
            .context("Failed to list the time entries")?;
        if !self
            .holds_owner_on(&task.board_id)
            .context("Failed to check the board role")?
        {
            entries.retain(|entry| entry.account_id == self.account.as_str());
        }
        Ok(entries)
    }

    /// Returns every time entry the account logged that the token reaches, in no set order.
    pub fn all_entries(&self) -> DbResult<Vec<TimeEntryRow>> {
        self.reachable_entries(
            self.db
                .account_entries(&self.account)
                .context("Failed to read the account's time entries")?,
        )
    }

    /// Returns the account's time entries of today that the token reaches, newest first.
    pub fn entries_today(&self) -> DbResult<Vec<TimeEntryRow>> {
        self.reachable_entries(
            self.db
                .entries_today(&self.account, &Local)
                .context("Failed to read the account's time entries of today")?,
        )
    }

    /// Returns what the timer views show of each task among `ids` that sits on one of the
    /// account's boards, keyed by task id. Each task is read once and only for those fields, and
    /// an id of a missing task or another account's is left out.
    pub fn task_briefs<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> DbResult<HashMap<String, TaskBrief>> {
        let txn = self
            .db
            .read()
            .context("Failed to begin a read transaction")?;
        let mut boards: HashMap<String, Option<String>> = HashMap::new();
        let mut seen = HashSet::new();
        let mut out = HashMap::new();
        for id in ids {
            if id.is_empty() || !seen.insert(id) {
                continue;
            }
            let Some(mut brief) =
                read_in::<TaskBrief>(&txn, TASKS, id).context("Failed to read the task")?
            else {
                continue;
            };
            let board = match boards.get(&brief.column_id) {
                Some(board) => board.clone(),
                None => {
                    let column = read_in::<ColumnRow>(&txn, COLUMNS, &brief.column_id)
                        .context("Failed to read the column")?;
                    let board = match column {
                        Some(column)
                            if self.boards.allows(&column.board_id)
                                && role_in(&txn, &self.account, &column.board_id)
                                    .context("Failed to check the board role")?
                                    .is_some() =>
                        {
                            Some(column.board_id)
                        }
                        _ => None,
                    };
                    boards.insert(brief.column_id.clone(), board.clone());
                    board
                }
            };
            if let Some(board_id) = board {
                brief.board_id = board_id;
                out.insert(id.to_string(), brief);
            }
        }
        Ok(out)
    }

    /// Logs `entry` on a task and its history event, reading `detail`, in one write.
    pub fn log_task_time(
        &self,
        task: &OwnedTask,
        entry: NewTimeEntry<'_>,
        detail: &str,
        actor: Actor<'_>,
    ) -> DbResult<Option<String>> {
        self.log_task_time_with(task, entry, detail, actor, Commit::Write)
    }

    /// Logs time as [`AccountDb::log_task_time`] does and ends the write the way `commit` says.
    /// See [`Db::log_task_time_with`].
    pub fn log_task_time_with(
        &self,
        task: &OwnedTask,
        entry: NewTimeEntry<'_>,
        detail: &str,
        actor: Actor<'_>,
        commit: Commit,
    ) -> DbResult<Option<String>> {
        let task_id = Some(task.row().id.as_str());
        self.db.log_task_time_with(
            &self.account,
            NewTimeEntry { task_id, ..entry },
            detail,
            actor,
            commit,
        )
    }

    /// Creates a time entry for the account; [`None`] when its task is gone or another account's.
    pub fn create_entry_full(&self, entry: NewTimeEntry<'_>) -> DbResult<Option<String>> {
        if let Some(task_id) = entry.task_id {
            self.check_task_granted(task_id)
                .context("Failed to check the task grant")?;
            if self
                .task(task_id)
                .context("Failed to read the task")?
                .is_none()
            {
                return Ok(None);
            }
        }
        self.db.create_entry_full(&self.account, entry)
    }

    /// Updates a time entry, moving it to `task` or making it task-less with [`None`].
    pub fn update_entry(
        &self,
        entry: &OwnedEntry,
        task: Option<&OwnedTask>,
        edit: EntryEdit<'_>,
        actor: Actor<'_>,
    ) -> DbResult<bool> {
        let task_id = task.map_or("", |task| task.row().id.as_str());
        self.db.update_entry(&entry.row().id, task_id, edit, actor)
    }

    /// Deletes a time entry and writes its history event in one write.
    pub fn delete_entry(&self, entry: &OwnedEntry, actor: Actor<'_>) -> DbResult<bool> {
        self.db.delete_entry(&entry.row().id, actor)
    }

    /// Deletes every time entry of `task` that the account logged and whose kind is `kind`, each
    /// with its history event, in one write, and returns how many went.
    pub fn delete_task_entries_of_kind(
        &self,
        task: &OwnedTask,
        kind: EntryKind,
        actor: Actor<'_>,
    ) -> DbResult<usize> {
        self.db
            .delete_task_entries_of_kind(&self.account, &task.row().id, kind, actor)
    }

    /// Returns the account's running timer, if one runs, refusing a timer on a task outside the
    /// token's set with [`BoardDenied`], as stopping or replacing it writes to that task.
    pub fn active_timer(&self) -> DbResult<Option<ActiveTimer>> {
        let timer = self
            .db
            .active_timer(&self.account)
            .context("Failed to read the active timer")?;
        if let Some(task_id) = timer.as_ref().and_then(|timer| timer.task_id.as_deref()) {
            self.check_task_granted(task_id)
                .context("Failed to check the task grant")?;
        }
        Ok(timer)
    }

    /// Returns the account's running timer unless it runs on a task outside the token's set, which
    /// reads as no timer.
    pub fn visible_timer(&self) -> DbResult<Option<ActiveTimer>> {
        let timer = self
            .db
            .active_timer(&self.account)
            .context("Failed to read the active timer")?;
        if self.restricted()
            && let Some(task_id) = timer.as_ref().and_then(|timer| timer.task_id.as_deref())
            && !self
                .task_granted_in(
                    &self
                        .db
                        .read()
                        .context("Failed to begin a read transaction")?,
                    task_id,
                )
                .context("Failed to check the task grant")?
        {
            return Ok(None);
        }
        Ok(timer)
    }

    /// Stores the account's running timer.
    pub fn set_active_timer(&self, timer: &ActiveTimer) -> DbResult<()> {
        self.db.set_active_timer(&self.account, timer)
    }

    /// Stops the account's timer without logging it.
    pub fn clear_active_timer(&self) -> DbResult<()> {
        self.db.clear_active_timer(&self.account)
    }

    /// Begins a new timer session and returns its id.
    pub fn begin_session(&self) -> u64 {
        self.db.begin_session(&self.account)
    }

    /// Returns the running session's id; [`None`] when this process did not start it.
    pub fn current_session(&self) -> Option<u64> {
        self.db.current_session(&self.account)
    }

    /// Holds the account's timer gate until dropped, so a start, stop, retarget or status read
    /// sees the stored timer and its session id from one request. Not reentrant; the guard must
    /// not outlive an `.await`.
    pub fn lock_timer(&self) -> MutexGuard<'_, ()> {
        self.timer_gate.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Returns the account's API tokens, oldest first.
    pub fn list_api_tokens(&self) -> DbResult<Vec<ApiTokenRecord>> {
        self.db.list_account_api_tokens(&self.account)
    }

    /// Mints and stores an API token for the account, returning its record and the raw token,
    /// which is never stored.
    pub fn create_api_token(
        &self,
        name: &str,
        grant: TokenGrant,
        expires_at: Option<i64>,
    ) -> DbResult<(ApiTokenRecord, String)> {
        let (mut record, raw) = new_api_token_record(&self.account, name, grant.scope, expires_at);
        grant.apply_to(&mut record);
        self.db
            .create_api_token(&record)
            .context_with_cause("Failed to store the API token")?;
        Ok((record, raw))
    }

    /// Mints and stores an API token for the account as agent role `role_id`, returning its record
    /// and the raw token, or [`None`] when the account holds no such role.
    pub fn create_api_token_as_role(
        &self,
        role_id: &str,
        name: &str,
        grant: TokenGrant,
        expires_at: Option<i64>,
    ) -> DbResult<Option<(ApiTokenRecord, String)>> {
        let (mut record, raw) = new_api_token_record(&self.account, name, grant.scope, expires_at);
        grant.apply_to(&mut record);
        let stored = self
            .db
            .create_owner_token_as_role(role_id, record)
            .context_with_cause("Failed to store the API token")?;
        Ok(stored.map(|record| (record, raw)))
    }

    /// Mints and stores a root API token that the opted-in token `maker` made, returning its record
    /// and the raw token. The token never outlives `maker`. Its child lifetime is `lifetime`, or
    /// the one `maker` holds when that is `None`, and never more than `maker` holds.
    ///
    /// # Errors
    ///
    /// The inner result holds an [`IssuedRootRefusal`] when the database refuses the token:
    /// - [`IssuedRootRefusal::MakerGone`]: `maker` was revoked, never existed on the account or has
    ///   passed its expiry.
    /// - [`IssuedRootRefusal::NotOptedIn`]: `maker` holds no opt-in, or is a child or a made token.
    /// - [`IssuedRootRefusal::ExceedsMaker`]: the token would hold a permission or a board `maker`
    ///   lacks.
    /// - [`IssuedRootRefusal::LifetimeAboveMaker`]: `lifetime` is above the child lifetime of
    ///   `maker`.
    pub fn create_issued_root_token(
        &self,
        maker: &str,
        name: &str,
        grant: TokenGrant,
        lifetime: Option<Hours>,
        expires_at: Option<i64>,
    ) -> DbResult<Result<(ApiTokenRecord, String), IssuedRootRefusal>> {
        let (mut record, raw) = new_api_token_record(&self.account, name, grant.scope, expires_at);
        grant.apply_to(&mut record);
        record.issued_by = Some(maker.to_string());
        let now = Utc::now().timestamp();
        let stored = self
            .db
            .create_issued_root_token(record, lifetime, now)
            .context_with_cause("Failed to store the issued root token")?;
        Ok(stored.map(|record| (record, raw)))
    }

    /// Mints and stores a root API token that the opted-in token `maker` made as agent role
    /// `role_id`, returning its record and the raw token.
    ///
    /// # Errors
    ///
    /// The inner result holds an [`IssuedRootRefusal`], as for
    /// [`AccountDb::create_issued_root_token`], or [`IssuedRootRefusal::UnknownRole`] when the
    /// account holds no such role.
    pub fn create_issued_root_token_as_role(
        &self,
        role_id: &str,
        maker: &str,
        name: &str,
        grant: TokenGrant,
        lifetime: Option<Hours>,
        expires_at: Option<i64>,
    ) -> DbResult<Result<(ApiTokenRecord, String), IssuedRootRefusal>> {
        let (mut record, raw) = new_api_token_record(&self.account, name, grant.scope, expires_at);
        grant.apply_to(&mut record);
        record.issued_by = Some(maker.to_string());
        let now = Utc::now().timestamp();
        let stored = self
            .db
            .create_issued_root_token_as_role(role_id, record, lifetime, now)
            .context_with_cause("Failed to store the issued root token")?;
        Ok(stored.map(|record| (record, raw)))
    }

    /// Builds the unstored record and raw token for a child of token `parent`.
    #[must_use]
    fn child_record(
        &self,
        parent: &ParentToken,
        name: &str,
        grant: TokenGrant,
    ) -> (ApiTokenRecord, String) {
        let (mut record, raw) = new_api_token_record(&self.account, name, grant.scope, None);
        grant.apply_to(&mut record);
        record.parent_id = Some(parent.id.clone());
        record.parent_name = Some(parent.name.clone());
        (record, raw)
    }

    /// Mints and stores a child API token issued by token `parent` that lives `hours`, returning
    /// its record and the raw token.
    ///
    /// # Errors
    ///
    /// The inner result holds a [`ChildTokenRefusal`] when the database refuses the child:
    /// - [`ChildTokenRefusal::ParentGone`]: the issuing token was revoked or never existed on the
    ///   account.
    /// - [`ChildTokenRefusal::ParentExpired`]: the issuing token has passed its expiry.
    /// - [`ChildTokenRefusal::NameTaken`]: another token of the account has the name, whatever its
    ///   letter case.
    /// - [`ChildTokenRefusal::IssuerIsIssued`]: the issuing token was itself issued, so its child
    ///   may not hold `tokens.issue`.
    /// - [`ChildTokenRefusal::LifetimeTooLong`]: `hours` is more than the issuing token allows its
    ///   children.
    pub fn create_child_api_token(
        &self,
        parent: &ParentToken,
        name: &str,
        grant: TokenGrant,
        hours: Hours,
    ) -> DbResult<Result<(ApiTokenRecord, String), ChildTokenRefusal>> {
        let (record, raw) = self.child_record(parent, name, grant);
        let now = Utc::now().timestamp();
        let stored = self
            .db
            .create_child_api_token(record, hours, now)
            .context_with_cause("Failed to store the child API token")?;
        Ok(stored.map(|record| (record, raw)))
    }

    /// Mints and stores a child API token issued by token `parent` as agent role `role_id` that
    /// lives `hours`, returning its record and the raw token.
    ///
    /// # Errors
    ///
    /// The inner result holds a [`RoleTokenRefusal`].
    /// [`RoleTokenRefusal::UnknownRole`] means the account holds no such role.
    /// [`RoleTokenRefusal::Child`] wraps a [`ChildTokenRefusal`]:
    /// - [`ChildTokenRefusal::ParentGone`]: the issuing token was revoked or never existed on the
    ///   account.
    /// - [`ChildTokenRefusal::ParentExpired`]: the issuing token has passed its expiry.
    /// - [`ChildTokenRefusal::NameTaken`]: another token of the account has the name, whatever its
    ///   letter case.
    /// - [`ChildTokenRefusal::IssuerIsIssued`]: the issuing token was itself issued, so its child
    ///   may not hold `tokens.issue`.
    /// - [`ChildTokenRefusal::LifetimeTooLong`]: `hours` is more than the issuing token allows its
    ///   children.
    pub fn create_child_api_token_as_role(
        &self,
        role_id: &str,
        parent: &ParentToken,
        name: &str,
        grant: TokenGrant,
        hours: Hours,
    ) -> DbResult<Result<(ApiTokenRecord, String), RoleTokenRefusal>> {
        let (record, raw) = self.child_record(parent, name, grant);
        let now = Utc::now().timestamp();
        let stored = self
            .db
            .create_api_token_as_role(role_id, record, hours, now)
            .context_with_cause("Failed to store the child API token")?;
        Ok(stored.map(|record| (record, raw)))
    }

    /// Returns the live token `raw` when the account holds it. The bootstrap token has no record,
    /// so it is never found.
    pub fn find_own_token(&self, raw: &str) -> DbResult<Option<ApiTokenRecord>> {
        let token = self
            .db
            .find_api_token(raw)
            .context("Failed to read the API token")?;
        Ok(token.filter(|token| token.account_id == self.account.as_str()))
    }

    /// Revokes one of the account's tokens. Returns false when it holds no such token.
    pub fn delete_api_token(&self, id: &str) -> DbResult<bool> {
        self.db.delete_api_token(&self.account, id)
    }

    /// Lists the live tokens that token `parent` issued, oldest first.
    pub fn list_child_api_tokens(&self, parent: &str) -> DbResult<Vec<ApiTokenRecord>> {
        let tokens = self
            .db
            .list_account_api_tokens(&self.account)
            .context("Failed to list the API tokens")?;
        let now = Utc::now().timestamp();
        Ok(tokens
            .into_iter()
            .filter(|token| token.parent_id.as_deref() == Some(parent) && !token.is_expired(now))
            .collect())
    }

    /// Revokes the tokens that token `parent` issued, or only the one named by `only`, and returns
    /// how many it revoked.
    pub fn delete_child_api_tokens(&self, parent: &str, only: Option<&str>) -> DbResult<u64> {
        self.db.delete_child_api_tokens(&self.account, parent, only)
    }

    /// Applies `edit` to one of the account's tokens without a new secret and without touching its
    /// permissions, boards or expiry. Returns [`None`] when it holds no such token.
    pub fn edit_api_token(&self, id: &str, edit: TokenEdit) -> DbResult<Option<ApiTokenRecord>> {
        self.db.edit_api_token(&self.account, id, edit)
    }

    /// Returns the account's passkeys, oldest first.
    pub fn passkeys(&self) -> DbResult<Vec<PasskeyRow>> {
        self.db.passkeys_of(&self.account)
    }

    /// Stores another passkey for the account, unless its credential is registered already or the
    /// account holds its most passkeys.
    pub fn add_passkey(&self, passkey: &PasskeyRow) -> DbResult<PasskeyAddOutcome> {
        if passkey.user_id != self.account.as_str() {
            return Err("a passkey for another account".into());
        }
        self.db.add_passkey(passkey)
    }

    /// Removes one of the account's passkeys, refusing to remove its last one, and ends every
    /// session of the account except `keep`.
    pub fn delete_passkey(&self, id: &str, keep: Option<&str>) -> DbResult<PasskeyDeleteOutcome> {
        self.db.delete_passkey(&self.account, id, keep)
    }

    /// Lists the account's sessions, newest first, marking the one of the cookie `current`.
    pub fn sessions(&self, current: Option<SessionToken<'_>>) -> DbResult<Vec<SessionListing>> {
        self.db.list_sessions(&self.account, current)
    }

    /// Ends the account's session named `id` in the sessions list, unless it is the one of the
    /// cookie `current`.
    pub fn end_session(
        &self,
        id: &str,
        current: Option<SessionToken<'_>>,
    ) -> DbResult<SessionEndOutcome> {
        self.db.end_session(&self.account, id, current)
    }

    /// Ends every session of the account except `keep`, and returns how many it ended.
    pub fn end_other_sessions(&self, keep: Option<&str>) -> DbResult<u64> {
        self.db.end_other_sessions(&self.account, keep)
    }

    /// Returns the account's recovery code row, absent until it gets one.
    pub fn recovery_code(&self) -> DbResult<Option<RecoveryCodeRow>> {
        self.db.recovery_code(&self.account)
    }

    /// Replaces the account's recovery code.
    pub fn set_recovery_code(&self, row: &RecoveryCodeRow) -> DbResult<()> {
        self.db.set_recovery_code(&self.account, row)
    }

    /// Deletes the account and every row it owns in one transaction, refusing the admin's while
    /// other accounts exist.
    pub fn delete_account(&self) -> DbResult<AccountDeleteOutcome> {
        self.db.delete_account(&self.account)
    }

    /// Returns the live, pending device request with this canonical user code.
    pub fn pending_device_auth(
        &self,
        user_code: &str,
        now: i64,
    ) -> DbResult<Option<DeviceAuthRow>> {
        self.db.pending_device_auth(user_code, now)
    }

    /// Returns whether this canonical user code belongs to a device request that has not expired.
    pub fn device_code_known(&self, user_code: &str, now: i64) -> DbResult<bool> {
        self.db.device_code_known(user_code, now)
    }

    /// Approves a pending device request for the account, or denies it when `grant` is [`None`].
    pub fn decide_device_auth(
        &self,
        user_code: &str,
        grant: Option<&DeviceGrant>,
        now: i64,
    ) -> DbResult<bool> {
        self.db
            .decide_device_auth(&self.account, user_code, grant, now)
    }
}
