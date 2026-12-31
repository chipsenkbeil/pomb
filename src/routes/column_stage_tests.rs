use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::router;
use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{
    TEST_DOING_COLUMN, TEST_SHIPPED_COLUMN, held_disk, make_epic, make_plain,
};
use crate::AppState;
use crate::auth::new_api_token_record;
use crate::db::support::{with_disk, with_limits};
use crate::db::{
    BulkWrite, ChangeOutcome, ColumnKind, ColumnPatch, Commit, Db, EventRead, FencedWrite,
    FieldCreateOutcome, LinkAddOutcome, LinkDeleteOutcome, LinkEdit, RestoreOutcome, WipCheck,
};
use crate::models::{
    AccountId, Actor, ActorKind, AuthScope, BLOCKED_COLUMN_KEY, BoardEventRow, BoardRole,
    ColumnStage, EventKind, FieldDefRow, FieldKind, FieldOwner, HistoryKind, LinkKind,
    NEEDS_HUMAN_LABEL, TaskEvent,
};
use crate::rules::CONFIG_KEY;

const MAX_BODY_BYTES: usize = 1 << 22;

struct Fixture {
    _dir: tempfile::TempDir,
    owner: AccountId,
    db: Db,
    app: Router,
    board: String,
    column: String,
    cookie: String,
    member_token: String,
}

/// The columns a waiting flow runs through on the fixture's board.
struct Flow {
    waiting: String,
    ready: String,
    done: String,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("stage.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let owner = db.create_user("alice").expect("alice");
        let member = db.create_user("bob").expect("bob");
        let (record, member_token) = new_api_token_record(&member, "bob", AuthScope::Admin, None);
        db.create_api_token(&record).expect("token");
        let cookie = format!(
            "session={}",
            db.create_session(&owner, "").expect("session")
        );
        let board = db.create_board(&owner, "Stage").expect("board");
        let column = db
            .create_column(&board, TEST_DOING_COLUMN, None)
            .expect("column");
        db.set_board_member(&board, "bob", BoardRole::Member)
            .expect("join");
        let app = router(with_limits(
            with_disk(
                AppState::new(db.clone(), None, passkey_mode()),
                held_disk(&db),
            ),
            unthrottled_limits(),
        ));
        Self {
            _dir: dir,
            owner,
            db,
            app,
            board,
            column,
            cookie,
            member_token,
        }
    }

    async fn call(&self, request: Request<Body>) -> (StatusCode, String) {
        let response = self.app.clone().oneshot(request).await.expect("oneshot");
        let status = response.status();
        let bytes = to_bytes(response.into_body(), MAX_BODY_BYTES)
            .await
            .expect("body");
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn patch(&self, member: bool, body: Value) -> (StatusCode, String) {
        let builder = Request::builder()
            .method("PATCH")
            .uri(format!("/api/columns/{}", self.column))
            .header("host", "pomb.test")
            .header("content-type", "application/json");
        let builder = if member {
            builder.header("authorization", format!("Bearer {}", self.member_token))
        } else {
            builder
                .header("cookie", &self.cookie)
                .header("sec-fetch-site", "same-origin")
        };
        self.call(builder.body(Body::from(body.to_string())).expect("request"))
            .await
    }

    async fn get(&self, uri: String) -> (StatusCode, String) {
        let request = Request::builder()
            .uri(uri)
            .header("host", "pomb.test")
            .header("accept", "application/json")
            .header("cookie", &self.cookie)
            .body(Body::empty())
            .expect("request");
        self.call(request).await
    }

    async fn listed_stage(&self) -> Value {
        let (status, text) = self
            .get(format!("/api/boards/{}/columns", self.board))
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let columns: Value = serde_json::from_str(&text).expect("json");
        columns[0]["stage"].clone()
    }

    async fn put_config(&self, body: Value) -> (StatusCode, String) {
        let request = Request::builder()
            .method("PUT")
            .uri(format!("/api/boards/{}/config", self.board))
            .header("host", "pomb.test")
            .header("content-type", "application/json")
            .header("cookie", &self.cookie)
            .header("sec-fetch-site", "same-origin")
            .body(Body::from(body.to_string()))
            .expect("request");
        self.call(request).await
    }

    fn staged_column(&self, board: &str, name: &str, stage: ColumnStage) -> String {
        let id = self.db.create_column(board, name, None).expect(name);
        let patch = ColumnPatch {
            stage: Some(Some(stage)),
            ..ColumnPatch::default()
        };
        self.db.update_column(&id, &patch).expect(name);
        id
    }

    fn flow(&self) -> Flow {
        Flow {
            waiting: self.staged_column(&self.board, "Hold", ColumnStage::Waiting),
            ready: self.staged_column(&self.board, "Up next", ColumnStage::Ready),
            done: self
                .db
                .create_column_as(&self.board, "Finished", None, ColumnKind::Done)
                .expect("done"),
        }
    }

    fn other_board(&self) -> (String, String, String) {
        let board = self.db.create_board(&self.owner, "Other").expect("board");
        let open = self.db.create_column(&board, "Open", None).expect("open");
        let done = self
            .db
            .create_column_as(&board, "End", None, ColumnKind::Done)
            .expect("done");
        (board, open, done)
    }

    fn task(&self, column: &str, name: &str) -> String {
        self.db
            .create_task(column, None, name, 1, None)
            .expect(name)
    }

    fn block(&self, holder: &str, blocker: &str) -> String {
        let outcome = self
            .db
            .add_task_link(
                holder,
                LinkKind::BlockedBy,
                blocker,
                None,
                Actor::SYSTEM,
                None,
            )
            .expect("link");
        let FencedWrite::Written(LinkAddOutcome::Added(link)) = outcome else {
            panic!("link refused: {outcome:?}");
        };
        link.id
    }

    fn column_of(&self, id: &str) -> String {
        self.db.task(id).expect("read").expect("task").column_id
    }

    fn finish(&self, id: &str, flow: &Flow) {
        self.db
            .move_task(id, &flow.done, None, 0.0)
            .expect("finish");
    }

    fn history(&self, id: &str) -> Vec<TaskEvent> {
        self.db.task(id).expect("read").expect("task").history
    }

    fn bounces(&self, id: &str) -> Vec<TaskEvent> {
        self.history(id)
            .into_iter()
            .filter(|event| {
                event.kind == HistoryKind::Moved && event.detail.contains(": blocked by")
            })
            .collect()
    }

    fn moves_of(&self, id: &str) -> Vec<(u64, BoardEventRow)> {
        let read = self
            .db
            .task_events(&self.board, id, 0, &[EventKind::TaskMoved], usize::MAX)
            .expect("events");
        match read {
            EventRead::Page(page) => page.events,
            EventRead::Expired { oldest } => panic!("expired, oldest {oldest}"),
        }
    }

    fn define_stacking_field(&self, key: &str) -> String {
        let field = FieldDefRow {
            id: String::new(),
            board_id: self.board.clone(),
            key: key.to_string(),
            label: "Stacked on".to_string(),
            kind: FieldKind::Text,
            options: Vec::new(),
            columns: Vec::new(),
            default: None,
            required: false,
            owner: FieldOwner::User,
            position: 0,
            created_at: String::new(),
        };
        match self.db.create_field(field).expect("field") {
            FieldCreateOutcome::Created(field) => field.id,
            FieldCreateOutcome::KeyExists => panic!("field key exists"),
        }
    }

    fn set_field(&self, task: &str, key: &str, text: &str) {
        self.db
            .apply_task_change(task, Actor::SYSTEM, |row| {
                row.fields.insert(key.to_string(), json!(text));
                ((), true)
            })
            .expect("change");
    }
}

#[tokio::test]
async fn should_let_the_owner_set_and_clear_a_column_stage() {
    let fx = Fixture::new();
    assert_eq!(fx.listed_stage().await, Value::Null);

    let (status, text) = fx.patch(false, json!({"stage": "in_progress"})).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(fx.listed_stage().await, "in_progress");

    let (status, text) = fx.patch(false, json!({"name": "Working"})).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(fx.listed_stage().await, "in_progress");

    let (status, text) = fx.patch(false, json!({"stage": "blocked"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    assert_eq!(fx.listed_stage().await, "in_progress");

    let (status, text) = fx.patch(true, json!({"stage": "review"})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
    assert_eq!(fx.listed_stage().await, "in_progress");

    let (status, text) = fx.patch(false, json!({"stage": null})).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(fx.listed_stage().await, Value::Null);
}

#[tokio::test]
async fn should_offer_the_stage_select_in_the_edit_column_dialog() {
    let fx = Fixture::new();
    let (status, text) = fx.patch(false, json!({"stage": "verify"})).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let (status, page) = fx.get(format!("/b/{}", fx.board)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("id=\"ec-stage\""));
    for stage in [
        "waiting",
        "ready",
        "in_progress",
        "review",
        "verify",
        "release",
    ] {
        assert!(
            page.contains(&format!("<option value=\"{stage}\">")),
            "{stage}"
        );
    }
    assert!(page.contains("data-stage=\"verify\""));
}

#[tokio::test]
async fn should_offer_the_stacking_field_select_on_the_board_settings_page() {
    let fx = Fixture::new();
    let field = FieldDefRow {
        id: String::new(),
        board_id: fx.board.clone(),
        key: "stack_on".to_string(),
        label: "Stacked on".to_string(),
        kind: FieldKind::Text,
        options: Vec::new(),
        columns: Vec::new(),
        default: None,
        required: false,
        owner: FieldOwner::User,
        position: 0,
        created_at: String::new(),
    };
    fx.db.create_field(field).expect("field");

    // With nothing set, None is selected and the board's field is offered
    let (status, page) = fx.get(format!("/b/{}/settings", fx.board)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("id=\"stacking-field-select\""));
    assert!(page.contains("<option value=\"\" selected>None</option>"));
    assert!(page.contains("<option value=\"stack_on\">Stacked on</option>"));

    // With the field set, it is the selected one
    let (status, text) = fx.put_config(json!({"stacking_field": "stack_on"})).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let (_, page) = fx.get(format!("/b/{}/settings", fx.board)).await;
    assert!(page.contains("<option value=\"stack_on\" selected>Stacked on</option>"));
    assert!(page.contains("<option value=\"\">None</option>"));
}

#[tokio::test]
async fn waiting_stage_should_follow_the_column_setting_and_not_its_name() {
    let fx = Fixture::new();

    // The stage round-trips the column API and survives a rename
    let (status, text) = fx.patch(false, json!({"stage": "waiting"})).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(fx.listed_stage().await, "waiting");
    let (status, text) = fx.patch(false, json!({"name": "Parked"})).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(fx.listed_stage().await, "waiting");

    // A column named Waiting gets no stage from its name
    assert_eq!(ColumnStage::from_legacy_name("Waiting"), None);
    let flow = fx.flow();
    let named = fx
        .db
        .create_column(&fx.board, "Waiting", None)
        .expect("column");
    let blocker = fx.task(&fx.column, "Blocker");
    let holder = fx.task(&named, "Holder");
    fx.block(&holder, &blocker);
    fx.finish(&blocker, &flow);
    assert_eq!(fx.column_of(&holder), named);
}

#[tokio::test]
async fn waiting_task_should_move_to_ready_when_its_last_blocker_clears() {
    let fx = Fixture::new();
    let flow = fx.flow();
    let existing = fx.task(&flow.ready, "Existing");
    let second = fx.task(&flow.ready, "Second");
    let shipped = fx
        .db
        .create_column(&fx.board, TEST_SHIPPED_COLUMN, None)
        .expect("column");
    let clears = ColumnPatch {
        clears_blockers: Some(true),
        ..ColumnPatch::default()
    };
    fx.db.update_column(&shipped, &clears).expect("clears");

    // A blocker reaching Done frees the task at the top of Ready
    let blocker = fx.task(&fx.column, "Done blocker");
    let holder = fx.task(&flow.waiting, "Done holder");
    fx.block(&holder, &blocker);
    assert_eq!(fx.column_of(&holder), flow.waiting);
    fx.finish(&blocker, &flow);
    assert_eq!(fx.column_of(&holder), flow.ready);
    let position = |id: &str| fx.db.task(id).expect("read").expect("task").position;
    assert!(position(&holder) < position(&existing));
    assert!(position(&holder) < position(&second));

    // A blocker reaching a clears-blockers column frees it too
    let blocker = fx.task(&fx.column, "Shipped blocker");
    let holder = fx.task(&flow.waiting, "Shipped holder");
    fx.block(&holder, &blocker);
    fx.db
        .move_task(&blocker, &shipped, None, 0.0)
        .expect("ship");
    assert_eq!(fx.column_of(&holder), flow.ready);

    // Deleting the blocker frees it
    let blocker = fx.task(&fx.column, "Deleted blocker");
    let holder = fx.task(&flow.waiting, "Deleted holder");
    fx.block(&holder, &blocker);
    assert!(fx.db.delete_task(&blocker, Actor::SYSTEM).expect("delete"));
    assert_eq!(fx.column_of(&holder), flow.ready);

    // Losing the link frees it
    let blocker = fx.task(&fx.column, "Unlinked blocker");
    let holder = fx.task(&flow.waiting, "Unlinked holder");
    let link = fx.block(&holder, &blocker);
    let outcome = fx
        .db
        .delete_task_link(&holder, &link, None, Actor::SYSTEM, None)
        .expect("unlink");
    assert!(matches!(
        outcome,
        FencedWrite::Written(LinkDeleteOutcome::Deleted)
    ));
    assert_eq!(fx.column_of(&holder), flow.ready);

    // Another open blocker keeps it waiting
    let first = fx.task(&fx.column, "First blocker");
    let second = fx.task(&fx.column, "Second blocker");
    let holder = fx.task(&flow.waiting, "Held twice");
    fx.block(&holder, &first);
    fx.block(&holder, &second);
    fx.finish(&first, &flow);
    assert_eq!(fx.column_of(&holder), flow.waiting);
    fx.finish(&second, &flow);
    assert_eq!(fx.column_of(&holder), flow.ready);
}

#[tokio::test]
async fn waiting_task_should_move_to_ready_when_its_last_blocker_on_another_board_is_done() {
    let fx = Fixture::new();
    let flow = fx.flow();
    let (_, open, done) = fx.other_board();
    let blocker = fx.task(&open, "Other blocker");
    let holder = fx.task(&flow.waiting, "Holder");
    fx.block(&holder, &blocker);
    assert_eq!(fx.column_of(&holder), flow.waiting);

    fx.db.move_task(&blocker, &done, None, 0.0).expect("finish");
    assert_eq!(fx.column_of(&holder), flow.ready);
}

#[tokio::test]
async fn ready_task_gaining_a_blocker_on_another_board_should_move_to_waiting() {
    let fx = Fixture::new();
    let flow = fx.flow();
    let (_, open, done) = fx.other_board();

    // A Ready task gaining an open blocker on another board moves to Waiting
    let blocker = fx.task(&open, "Open blocker");
    let held = fx.task(&flow.ready, "Held");
    fx.block(&held, &blocker);
    assert_eq!(fx.column_of(&held), flow.waiting);

    // A blocker already done on another board leaves the task in Ready
    let finished = fx.task(&done, "Finished blocker");
    let clear = fx.task(&flow.ready, "Clear");
    fx.block(&clear, &finished);
    assert_eq!(fx.column_of(&clear), flow.ready);
}

#[tokio::test]
async fn waiting_task_should_move_to_ready_when_its_last_blocker_is_discarded() {
    let fx = Fixture::new();
    let flow = fx.flow();
    let (other, open, _) = fx.other_board();
    let blocker = fx.task(&open, "Discarded blocker");
    let holder = fx.task(&flow.waiting, "Holder");
    fx.block(&holder, &blocker);

    // Discarding the last blocker frees the holder
    assert!(
        fx.db
            .discard_task(&blocker, Actor::SYSTEM)
            .expect("discard")
    );
    assert_eq!(fx.column_of(&holder), flow.ready);

    // Nothing lands in the bin and the task is gone
    assert!(fx.db.binned_tasks(&other).expect("bin").is_empty());
    assert!(fx.db.task(&blocker).expect("read").is_none());
}

#[tokio::test]
async fn waiting_task_should_move_to_ready_when_its_cross_board_blocker_is_binned() {
    let fx = Fixture::new();
    let flow = fx.flow();
    let (_, open, _) = fx.other_board();
    let first = fx.task(&open, "First blocker");
    let second = fx.task(&open, "Second blocker");
    let holder = fx.task(&flow.waiting, "Holder");
    fx.block(&holder, &first);
    fx.block(&holder, &second);

    // Another open blocker keeps the holder waiting
    assert!(fx.db.delete_task(&first, Actor::SYSTEM).expect("delete"));
    assert_eq!(fx.column_of(&holder), flow.waiting);

    // Binning the last blocker frees it
    assert!(fx.db.delete_task(&second, Actor::SYSTEM).expect("delete"));
    assert_eq!(fx.column_of(&holder), flow.ready);
}

#[tokio::test]
async fn waiting_promotion_should_record_a_system_move_naming_the_blocker() {
    let fx = Fixture::new();
    let flow = fx.flow();
    let blocker = fx.task(&fx.column, "Schema change");
    let holder = fx.task(&flow.waiting, "Holder");
    fx.block(&holder, &blocker);
    fx.finish(&blocker, &flow);

    // The history names the system and the cleared blocker
    let moved: Vec<TaskEvent> = fx
        .history(&holder)
        .into_iter()
        .filter(|event| event.kind == HistoryKind::Moved)
        .collect();
    assert_eq!(moved.len(), 1, "{moved:?}");
    assert_eq!(moved[0].actor, Actor::SYSTEM.name);
    assert!(moved[0].detail.contains("Schema change"), "{:?}", moved[0]);
    assert_eq!(moved[0].column_id.as_deref(), Some(flow.ready.as_str()));

    // The board feed carries a task move from Waiting to Ready by the system
    let events = fx.moves_of(&holder);
    assert_eq!(events.len(), 1, "{events:?}");
    let event = &events[0].1;
    assert_eq!(event.from_column_id.as_deref(), Some(flow.waiting.as_str()));
    assert_eq!(event.column_id.as_deref(), Some(flow.ready.as_str()));
    assert_eq!(event.actor_kind, ActorKind::System);

    // Deleting the blocker names it too, and a blocker that stays out of the move is not named
    let gone = fx.task(&fx.column, "Retired service");
    let bystander = fx.task(&fx.column, "Bystander");
    let waiting = fx.task(&flow.waiting, "Deleted holder");
    fx.block(&waiting, &gone);
    assert!(fx.db.delete_task(&gone, Actor::SYSTEM).expect("delete"));
    let detail = fx
        .history(&waiting)
        .into_iter()
        .find(|event| event.kind == HistoryKind::Moved)
        .expect("moved")
        .detail;
    assert!(detail.contains("Retired service"), "{detail}");
    assert!(!detail.contains("Bystander"), "{detail}");
    assert_eq!(fx.column_of(&bystander), fx.column);
}

#[tokio::test]
async fn waiting_promotion_should_skip_a_task_with_a_locked_label() {
    let fx = Fixture::new();
    let flow = fx.flow();

    // A locking label keeps the task in Waiting
    let blocker = fx.task(&fx.column, "Locked blocker");
    let locked = fx.task(&flow.waiting, "Locked holder");
    fx.block(&locked, &blocker);
    fx.db
        .set_task_labels(&locked, &[NEEDS_HUMAN_LABEL.to_string()])
        .expect("label");
    fx.finish(&blocker, &flow);
    assert_eq!(fx.column_of(&locked), flow.waiting);

    // A blocked task sitting in Blocked is not promoted
    let parked = fx
        .db
        .create_column(&fx.board, "Parked", None)
        .expect("column");
    let mut config = serde_json::Map::new();
    config.insert(BLOCKED_COLUMN_KEY.to_string(), json!(parked));
    fx.db.set_board_config(&fx.board, &config).expect("config");
    let blocker = fx.task(&fx.column, "Parked blocker");
    let stuck = fx.task(&parked, "Parked holder");
    fx.block(&stuck, &blocker);
    fx.finish(&blocker, &flow);
    assert_eq!(fx.column_of(&stuck), parked);

    // A board with no Ready-stage column keeps its waiting task
    let bare = fx.db.create_board(&fx.owner, "Bare").expect("board");
    let hold = fx.staged_column(&bare, "Hold", ColumnStage::Waiting);
    let open = fx.db.create_column(&bare, "Open", None).expect("column");
    let end = fx
        .db
        .create_column_as(&bare, "End", None, ColumnKind::Done)
        .expect("done");
    let blocker = fx.task(&open, "Bare blocker");
    let waits = fx.task(&hold, "Bare holder");
    fx.block(&waits, &blocker);
    fx.db.move_task(&blocker, &end, None, 0.0).expect("finish");
    assert_eq!(fx.column_of(&waits), hold);

    // An entry rule Ready refuses keeps the task in Waiting
    let rules = json!({"columns": {flow.ready.clone(): {"outcomes_min": 1}}});
    let mut config = serde_json::Map::new();
    config.insert(CONFIG_KEY.to_string(), rules);
    fx.db.set_board_config(&fx.board, &config).expect("rules");
    let blocker = fx.task(&fx.column, "Rule blocker");
    let refused = fx.task(&flow.waiting, "Rule holder");
    fx.block(&refused, &blocker);
    fx.finish(&blocker, &flow);
    assert_eq!(fx.column_of(&refused), flow.waiting);
}

#[tokio::test]
async fn waiting_task_should_stay_put_when_one_link_edit_swaps_its_blocker() {
    let fx = Fixture::new();
    let flow = fx.flow();
    let old = fx.task(&fx.column, "Old blocker");
    let new = fx.task(&fx.column, "New blocker");
    let holder = fx.task(&flow.waiting, "Holder");
    fx.block(&holder, &old);

    // One edit swaps the old blocker for the new one
    let edit = LinkEdit {
        remove: &[(LinkKind::BlockedBy, old)],
        add: &[(LinkKind::BlockedBy, new)],
        token_id: None,
        owner: None,
    };
    let write = BulkWrite {
        commit: Commit::Write,
        fence: None,
    };
    let outcome = fx
        .db
        .change_links_logged(std::slice::from_ref(&holder), &edit, write, Actor::SYSTEM)
        .expect("edit");

    // The task never left Waiting, so no move was recorded
    assert!(matches!(outcome, ChangeOutcome::Changed), "{outcome:?}");
    assert_eq!(fx.column_of(&holder), flow.waiting);
    assert!(fx.moves_of(&holder).is_empty());
}

#[tokio::test]
async fn ready_filter_should_leave_out_a_waiting_task() {
    let fx = Fixture::new();
    let flow = fx.flow();
    let open = fx.task(&flow.ready, "Open");
    let waiting = fx.task(&flow.waiting, "Waiting");
    let (status, text) = fx
        .get(format!("/api/boards/{}/tasks?ready=true", fx.board))
        .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let page: Value = serde_json::from_str(&text).expect("json");
    let ids: Vec<&str> = page["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["id"].as_str())
        .collect();
    assert!(ids.contains(&open.as_str()), "{ids:?}");
    assert!(!ids.contains(&waiting.as_str()), "{ids:?}");
}

#[tokio::test]
async fn ready_task_gaining_a_blocker_should_move_to_waiting_unless_stacked() {
    let fx = Fixture::new();
    let flow = fx.flow();
    let key = "agentctl.stack_on";
    let field = fx.define_stacking_field(key);

    // With no stacking setting nothing counts as stacked, even a task whose field holds the blocker
    let upstream = fx.task(&fx.column, "Upstream of the unset board");
    let unmarked = fx.task(&flow.ready, "Unmarked");
    fx.set_field(&unmarked, key, &upstream);
    fx.block(&unmarked, &upstream);
    assert_eq!(fx.column_of(&unmarked), flow.waiting);

    // The setting round-trips the board API, refuses a key the board lacks and clears
    let (status, text) = fx.put_config(json!({"stacking_field": "nope"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    let (status, text) = fx.put_config(json!({"stacking_field": key})).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let view: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(view["stacking_field"], key);
    let board = fx.db.board(&fx.board).expect("read").expect("board");
    assert_eq!(board.stacking_field().as_deref(), Some(key));

    // A task gaining a blocker moves to Waiting as the system, naming the blocker
    let blocker = fx.task(&fx.column, "Upstream");
    let plain = fx.task(&flow.ready, "Plain");
    fx.block(&plain, &blocker);
    assert_eq!(fx.column_of(&plain), flow.waiting);
    let moved: Vec<TaskEvent> = fx
        .history(&plain)
        .into_iter()
        .filter(|event| event.kind == HistoryKind::Moved)
        .collect();
    assert_eq!(moved.len(), 1, "{moved:?}");
    assert_eq!(moved[0].actor, Actor::SYSTEM.name);
    assert!(moved[0].detail.contains("Upstream"), "{:?}", moved[0]);
    assert_eq!(fx.moves_of(&plain).len(), 1);

    // A task whose stacking field holds the blocker stays in Ready
    let stacked = fx.task(&flow.ready, "Stacked");
    fx.set_field(&stacked, key, &format!(" {} ", &blocker[..8]));
    fx.block(&stacked, &blocker);
    assert_eq!(fx.column_of(&stacked), flow.ready);

    // A field naming another task does not mark it stacked
    let other = fx.task(&flow.ready, "Other");
    fx.set_field(&other, key, "ffffffff");
    fx.block(&other, &blocker);
    assert_eq!(fx.column_of(&other), flow.waiting);

    // A locked task stays, and so does one gaining a blocker that is already done
    let locked = fx.task(&flow.ready, "Locked");
    fx.db
        .set_task_labels(&locked, &[NEEDS_HUMAN_LABEL.to_string()])
        .expect("label");
    fx.block(&locked, &blocker);
    assert_eq!(fx.column_of(&locked), flow.ready);
    let finished = fx.task(&flow.done, "Finished");
    let clear = fx.task(&flow.ready, "Clear");
    fx.block(&clear, &finished);
    assert_eq!(fx.column_of(&clear), flow.ready);

    // Clearing the setting empties it, and a key the board dropped counts as unset
    let (status, text) = fx.put_config(json!({"stacking_field": ""})).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let view: Value = serde_json::from_str(&text).expect("json");
    assert!(view["stacking_field"].is_null());
    let (status, text) = fx.put_config(json!({"stacking_field": key})).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let unset = fx.task(&flow.ready, "Unset");
    fx.set_field(&unset, key, &blocker);
    assert!(fx.db.delete_field(&field).expect("delete field"));
    fx.block(&unset, &blocker);
    assert_eq!(fx.column_of(&unset), flow.waiting);
    let (status, text) = fx.put_config(json!({})).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let view: Value = serde_json::from_str(&text).expect("json");
    assert!(view["stacking_field"].is_null());

    // A board with no Waiting-stage column moves nothing
    let bare = fx.db.create_board(&fx.owner, "Bare").expect("board");
    let ready = fx.staged_column(&bare, "Ready", ColumnStage::Ready);
    let blocker = fx.task(&ready, "Bare blocker");
    let holder = fx.task(&ready, "Bare holder");
    fx.block(&holder, &blocker);
    assert_eq!(fx.column_of(&holder), ready);
}

#[tokio::test]
async fn ready_task_should_move_to_waiting_when_it_is_moved_in_with_an_open_blocker() {
    let fx = Fixture::new();
    let flow = fx.flow();
    let key = "agentctl.stack_on";
    fx.define_stacking_field(key);
    let (status, text) = fx.put_config(json!({"stacking_field": key})).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let blocker = fx.task(&fx.column, "Upstream");

    // A task moved into Ready with an open blocker goes to the bottom of Waiting, naming it
    let resident = fx.task(&flow.waiting, "Resident");
    let holder = fx.task(&fx.column, "Holder");
    fx.block(&holder, &blocker);
    assert_eq!(fx.column_of(&holder), fx.column);
    fx.db
        .move_task(&holder, &flow.ready, None, 0.0)
        .expect("move");
    assert_eq!(fx.column_of(&holder), flow.waiting);
    let bounces = fx.bounces(&holder);
    assert_eq!(bounces.len(), 1, "{bounces:?}");
    assert_eq!(bounces[0].actor, Actor::SYSTEM.name);
    assert!(bounces[0].detail.contains("Upstream"), "{:?}", bounces[0]);
    let moves = fx.moves_of(&holder);
    let last = &moves.last().expect("a move").1;
    assert_eq!(last.from_column_id.as_deref(), Some(flow.ready.as_str()));
    assert_eq!(last.column_id.as_deref(), Some(flow.waiting.as_str()));
    let position = |id: &str| fx.db.task(id).expect("read").expect("task").position;
    assert!(position(&holder) > position(&resident));

    // A task stacked on the blocker stays in Ready
    let stacked = fx.task(&fx.column, "Stacked");
    fx.set_field(&stacked, key, &blocker[..8]);
    fx.block(&stacked, &blocker);
    fx.db
        .move_task(&stacked, &flow.ready, None, 0.0)
        .expect("move");
    assert_eq!(fx.column_of(&stacked), flow.ready);

    // A task stacked on one blocker and held by another open one still goes to Waiting
    let second = fx.task(&fx.column, "Second");
    let mixed = fx.task(&fx.column, "Mixed");
    fx.set_field(&mixed, key, &blocker[..8]);
    fx.block(&mixed, &blocker);
    fx.block(&mixed, &second);
    fx.db
        .move_task(&mixed, &flow.ready, None, 0.0)
        .expect("move");
    assert_eq!(fx.column_of(&mixed), flow.waiting);
    assert!(fx.bounces(&mixed)[0].detail.contains("Second"));

    // A locked task stays, and so does one whose blocker is done
    let locked = fx.task(&fx.column, "Locked");
    fx.block(&locked, &blocker);
    fx.db
        .set_task_labels(&locked, &[NEEDS_HUMAN_LABEL.to_string()])
        .expect("label");
    fx.db
        .move_task(&locked, &flow.ready, None, 0.0)
        .expect("move");
    assert_eq!(fx.column_of(&locked), flow.ready);
    let finished = fx.task(&flow.done, "Finished");
    let clear = fx.task(&fx.column, "Clear");
    fx.block(&clear, &finished);
    fx.db
        .move_task(&clear, &flow.ready, None, 0.0)
        .expect("move");
    assert_eq!(fx.column_of(&clear), flow.ready);

    // A reorder inside Ready leaves a task that stayed there where it is
    fx.db.set_task_labels(&locked, &[]).expect("unlabel");
    fx.db
        .move_task(&locked, &flow.ready, None, 0.0)
        .expect("reorder");
    assert_eq!(fx.column_of(&locked), flow.ready);

    // A board with no Waiting-stage column moves nothing
    let bare = fx.db.create_board(&fx.owner, "Bare").expect("board");
    let ready = fx.staged_column(&bare, "Ready", ColumnStage::Ready);
    let open = fx.db.create_column(&bare, "Open", None).expect("column");
    let upstream = fx.task(&open, "Bare blocker");
    let held = fx.task(&open, "Bare holder");
    fx.block(&held, &upstream);
    fx.db.move_task(&held, &ready, None, 0.0).expect("move");
    assert_eq!(fx.column_of(&held), ready);
}

#[tokio::test]
async fn ready_task_should_move_to_waiting_when_its_blocker_leaves_done() {
    let fx = Fixture::new();
    let flow = fx.flow();
    let shipped = fx
        .db
        .create_column(&fx.board, TEST_SHIPPED_COLUMN, None)
        .expect("column");
    let clears = ColumnPatch {
        clears_blockers: Some(true),
        ..ColumnPatch::default()
    };
    fx.db.update_column(&shipped, &clears).expect("clears");

    // A blocker leaving Done sends its Ready dependent to Waiting, and one elsewhere stays
    let blocker = fx.task(&flow.done, "Reopened");
    let holder = fx.task(&flow.ready, "Ready holder");
    let bystander = fx.task(&fx.column, "Doing holder");
    fx.block(&holder, &blocker);
    fx.block(&bystander, &blocker);
    assert_eq!(fx.column_of(&holder), flow.ready);
    fx.db
        .move_task(&blocker, &fx.column, None, 0.0)
        .expect("reopen");
    assert_eq!(fx.column_of(&holder), flow.waiting);
    assert_eq!(fx.column_of(&bystander), fx.column);
    let bounces = fx.bounces(&holder);
    assert_eq!(bounces.len(), 1, "{bounces:?}");
    assert_eq!(bounces[0].actor, Actor::SYSTEM.name);
    assert!(bounces[0].detail.contains("Reopened"), "{:?}", bounces[0]);

    // A blocker leaving a clears-blockers column does the same
    let blocker = fx.task(&shipped, "Unshipped");
    let holder = fx.task(&flow.ready, "Shipped holder");
    fx.block(&holder, &blocker);
    assert_eq!(fx.column_of(&holder), flow.ready);
    fx.db
        .move_task(&blocker, &fx.column, None, 0.0)
        .expect("unship");
    assert_eq!(fx.column_of(&holder), flow.waiting);

    // A column that loses clears_blockers re-blocks its blockers' dependents
    let blocker = fx.task(&shipped, "Kept shipped");
    let holder = fx.task(&flow.ready, "Kept holder");
    fx.block(&holder, &blocker);
    assert_eq!(fx.column_of(&holder), flow.ready);
    let loses = ColumnPatch {
        clears_blockers: Some(false),
        ..ColumnPatch::default()
    };
    fx.db.update_column(&shipped, &loses).expect("loses");
    assert_eq!(fx.column_of(&holder), flow.waiting);

    // A column that loses is_done does too
    let finished = fx
        .db
        .create_column_as(&fx.board, "Closed out", None, ColumnKind::Done)
        .expect("done");
    let blocker = fx.task(&finished, "Closed blocker");
    let holder = fx.task(&flow.ready, "Closed holder");
    fx.block(&holder, &blocker);
    assert_eq!(fx.column_of(&holder), flow.ready);
    let open = ColumnPatch {
        is_done: Some(false),
        ..ColumnPatch::default()
    };
    fx.db.update_column(&finished, &open).expect("reopen");
    assert_eq!(fx.column_of(&holder), flow.waiting);
}

#[tokio::test]
async fn ready_task_should_move_to_waiting_when_a_blocking_epic_reopens() {
    let fx = Fixture::new();
    let flow = fx.flow();

    // A closed epic that reopens sends its Ready dependent to Waiting
    let epic = fx.task(&fx.column, "Umbrella");
    make_epic(&fx.db, &[&epic]);
    fx.db
        .set_epic_closed(&epic, true, Actor::SYSTEM)
        .expect("close");
    let holder = fx.task(&flow.ready, "Epic holder");
    fx.block(&holder, &epic);
    assert_eq!(fx.column_of(&holder), flow.ready);
    fx.db
        .set_epic_closed(&epic, false, Actor::SYSTEM)
        .expect("reopen");
    assert_eq!(fx.column_of(&holder), flow.waiting);
    let bounces = fx.bounces(&holder);
    assert_eq!(bounces.len(), 1, "{bounces:?}");
    assert!(bounces[0].detail.contains("Umbrella"), "{:?}", bounces[0]);

    // A blocker restored from the bin sends its dependent back to Waiting
    let blocker = fx.task(&fx.column, "Binned blocker");
    let waits = fx.task(&flow.ready, "Binned holder");
    fx.block(&waits, &blocker);
    assert_eq!(fx.column_of(&waits), flow.waiting);
    assert!(fx.db.delete_task(&blocker, Actor::SYSTEM).expect("delete"));
    assert_eq!(fx.column_of(&waits), flow.ready);
    let now = chrono::Utc::now().timestamp();
    let outcome = fx
        .db
        .restore_task(&blocker, now, WipCheck::Force, Actor::SYSTEM)
        .expect("restore");
    assert!(matches!(outcome, RestoreOutcome::Restored { .. }));
    assert_eq!(fx.column_of(&waits), flow.waiting);
    let bounces = fx.bounces(&waits);
    assert_eq!(bounces.len(), 2, "{bounces:?}");
    assert!(
        bounces[1].detail.contains("Binned blocker"),
        "{:?}",
        bounces[1]
    );

    // Restoring a done blocker leaves a dependent that another open blocker holds where it is
    let finished = fx.task(&flow.done, "Finished blocker");
    let stale = fx.task(&flow.ready, "Stale holder");
    let upstream = fx.task(&fx.column, "Unrelated blocker");
    fx.block(&stale, &finished);
    fx.db
        .set_task_labels(&stale, &[NEEDS_HUMAN_LABEL.to_string()])
        .expect("label");
    fx.block(&stale, &upstream);
    fx.db.set_task_labels(&stale, &[]).expect("unlabel");
    assert_eq!(fx.column_of(&stale), flow.ready);
    assert!(fx.db.delete_task(&finished, Actor::SYSTEM).expect("delete"));
    let outcome = fx
        .db
        .restore_task(&finished, now, WipCheck::Force, Actor::SYSTEM)
        .expect("restore");
    assert!(matches!(outcome, RestoreOutcome::Restored { .. }));
    assert_eq!(fx.column_of(&stale), flow.ready);

    // A done epic that gains an open child reopens, and sends its Ready dependent to Waiting
    let done_epic = fx.task(&flow.done, "Done umbrella");
    make_epic(&fx.db, &[&done_epic]);
    let dependent = fx.task(&flow.ready, "Umbrella dependent");
    fx.block(&dependent, &done_epic);
    assert_eq!(fx.column_of(&dependent), flow.ready);
    let child = fx.task(&fx.column, "Late child");
    let outcome = fx
        .db
        .add_task_link(
            &child,
            LinkKind::Parent,
            &done_epic,
            None,
            Actor::SYSTEM,
            None,
        )
        .expect("parent");
    assert!(
        matches!(outcome, FencedWrite::Written(LinkAddOutcome::Added(_))),
        "{outcome:?}"
    );
    assert_eq!(fx.column_of(&dependent), flow.waiting);
}

#[tokio::test]
async fn promoted_task_should_stay_in_ready_after_its_blocker_clears() {
    let fx = Fixture::new();
    let flow = fx.flow();
    let blocker = fx.task(&fx.column, "Upstream");
    let holder = fx.task(&flow.ready, "Holder");

    // The block and the clear each move the task once, and the promotion is not bounced back
    fx.block(&holder, &blocker);
    assert_eq!(fx.column_of(&holder), flow.waiting);
    fx.finish(&blocker, &flow);
    assert_eq!(fx.column_of(&holder), flow.ready);
    let moved: Vec<TaskEvent> = fx
        .history(&holder)
        .into_iter()
        .filter(|event| event.kind == HistoryKind::Moved)
        .collect();
    assert_eq!(moved.len(), 2, "{moved:?}");
    assert!(moved.iter().all(|event| event.actor == Actor::SYSTEM.name));
    let events = fx.moves_of(&holder);
    assert_eq!(events.len(), 2, "{events:?}");
    assert!(
        events
            .iter()
            .all(|(_, event)| event.actor_kind == ActorKind::System)
    );
}

#[tokio::test]
async fn ready_task_should_stay_in_ready_when_the_waiting_column_is_done() {
    let fx = Fixture::new();
    let flow = fx.flow();

    // Give the board a done Waiting column and a clears-blockers column
    let done_waiting = ColumnPatch {
        is_done: Some(true),
        ..ColumnPatch::default()
    };
    fx.db
        .update_column(&flow.waiting, &done_waiting)
        .expect("done");
    let shipped = fx
        .db
        .create_column(&fx.board, TEST_SHIPPED_COLUMN, None)
        .expect("column");
    let clears = ColumnPatch {
        clears_blockers: Some(true),
        ..ColumnPatch::default()
    };
    fx.db.update_column(&shipped, &clears).expect("clears");

    // A child that waits on its own open epic stays in Ready, with no loop through Waiting
    let epic = fx.task(&shipped, "Umbrella");
    make_epic(&fx.db, &[&epic]);
    let child = fx.task(&fx.column, "Child");
    let outcome = fx
        .db
        .add_task_link(&child, LinkKind::Parent, &epic, None, Actor::SYSTEM, None)
        .expect("parent");
    assert!(
        matches!(outcome, FencedWrite::Written(LinkAddOutcome::Added(_))),
        "{outcome:?}"
    );

    // The API refuses this blocker now, so store it while the umbrella is a plain task
    make_plain(&fx.db, &[&epic]);
    fx.block(&child, &epic);
    make_epic(&fx.db, &[&epic]);
    fx.db
        .move_task(&child, &flow.ready, None, 0.0)
        .expect("move");
    assert_eq!(fx.column_of(&child), flow.ready);
    assert!(fx.bounces(&child).is_empty());

    // A task gaining an open blocker on such a board stays in Ready too
    let blocker = fx.task(&fx.column, "Upstream");
    let held = fx.task(&flow.ready, "Held");
    fx.block(&held, &blocker);
    assert_eq!(fx.column_of(&held), flow.ready);
}
