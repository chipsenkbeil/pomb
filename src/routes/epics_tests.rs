use axum::http::StatusCode;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{
    TEST_BODY_4_MIB_BYTES, TEST_SHIPPED_COLUMN, TEST_TODO_COLUMN, held_disk, make_plain, move_to,
    refuse_over_limits,
};
use super::{EPIC_TEMPLATE, TimerSession, check_timer_stop_room, log_timer_session, router};
use crate::AppState;
use crate::auth::new_api_token_record;
use crate::db::support::{with_disk, with_limits};
use crate::db::{Db, MAX_ENTRIES_PER_DAY, NewTimeEntry};
use crate::models::{
    AccountId, ActiveTimer, Actor, AuthScope, BoardRole, EntryKind, HistoryKind, InstanceMode,
    TimeEntryRow, TimerMode,
};

struct Fixture {
    db: Db,
    user_id: AccountId,
    app: axum::Router,
    cookie: String,
    board_id: String,
    col_todo: String,
    col_limited: String,
    col_moves: String,
    lane_a: String,
    lane_b: String,
}

fn fixture() -> (tempfile::TempDir, Fixture) {
    fixture_in(InstanceMode::Single)
}

fn fixture_in(mode: InstanceMode) -> (tempfile::TempDir, Fixture) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("epics.redb");
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    db.apply_mode(mode).expect("mode");
    let mut user_id = db.create_user("admin").expect("create user");
    if mode == InstanceMode::Multi {
        user_id = db.create_user("bob").expect("create member");
    }
    let session = db.create_session(&user_id, "").expect("session");
    let board_id = db.create_board(&user_id, "Epics").expect("board");
    let col_todo = db
        .create_column(&board_id, TEST_TODO_COLUMN, None)
        .expect("column");
    let col_limited = db
        .create_column(&board_id, "Limited", Some(1))
        .expect("column");
    let col_moves = db
        .create_column(&board_id, "Moves", Some(2))
        .expect("column");
    let lane_a = db.create_swimlane(&board_id, "A").expect("lane");
    let lane_b = db.create_swimlane(&board_id, "B").expect("lane");
    let app = router(with_limits(
        with_disk(
            AppState::new(db.clone(), None, passkey_mode()).with_mode(mode),
            held_disk(&db),
        ),
        unthrottled_limits(),
    ));
    let user_id = user_id.clone();
    let fixture = Fixture {
        db,
        user_id,
        app,
        cookie: format!("session={session}"),
        board_id,
        col_todo,
        col_limited,
        col_moves,
        lane_a,
        lane_b,
    };
    (dir, fixture)
}

async fn call(fx: &Fixture, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    call_with(fx, ("cookie", &fx.cookie), method, uri, body).await
}

/// Like [`call`], with the credential in the `auth` header.
async fn call_with(
    fx: &Fixture,
    auth: (&str, &str),
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("accept", "application/json")
        .header(auth.0, auth.1);
    let body = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            axum::body::Body::from(value.to_string())
        }
        None => axum::body::Body::empty(),
    };
    let response = fx
        .app
        .clone()
        .oneshot(builder.body(body).expect("request"))
        .await
        .expect("oneshot");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), TEST_BODY_4_MIB_BYTES)
        .await
        .expect("body");
    let text = String::from_utf8_lossy(&bytes).into_owned();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

async fn create(fx: &Fixture, body: Value) -> String {
    let (status, task) = call(fx, "POST", "/api/tasks", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{task}");
    task["id"].as_str().expect("id").to_string()
}

async fn board_page(fx: &Fixture) -> String {
    let (status, page) = call(fx, "GET", &format!("/b/{}", fx.board_id), None).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    page.as_str().expect("html").to_string()
}

fn chunk_of<'a>(page: &'a str, opener: &str, needle: &str) -> &'a str {
    page.split(opener)
        .find(|chunk| chunk.contains(needle))
        .unwrap_or_else(|| panic!("no {opener} holding {needle}"))
}

fn attribute(chunk: &str, name: &str) -> String {
    let start = chunk
        .find(&format!("{name}=\""))
        .unwrap_or_else(|| panic!("no {name}"))
        + name.len()
        + 2;
    let rest = &chunk[start..];
    rest[..rest.find('"').expect("closing quote")].to_string()
}

fn header_chunk<'a>(page: &'a str, column: &str) -> &'a str {
    chunk_of(
        page,
        "<th class=\"columnHeader",
        &format!("data-column-id=\"{column}\""),
    )
}

fn lane_label_chunk<'a>(page: &'a str, lane: &str) -> &'a str {
    chunk_of(
        page,
        "<th class=\"swimlane-label",
        &format!("data-swimlane-id=\"{lane}\""),
    )
}

fn cell_label(page: &str, column: &str, lane: &str) -> (String, bool) {
    let chunk = chunk_of(
        page,
        "<td class=\"board-cell",
        &format!("data-column-id=\"{column}\" data-swimlane-id=\"{lane}\""),
    );
    let at = chunk.find("<span class=\"lane-cellCount").expect("count");
    let span = &chunk[at..];
    let open_end = span.find('>').expect("open tag end");
    let text = &span[open_end + 1..span.find("</span>").expect("close")];
    (text.to_string(), span[..open_end].contains("--over"))
}

#[tokio::test]
async fn the_board_page_should_draw_the_epic_card_and_count_none_in_column_totals() {
    let (_dir, fx) = fixture();
    create(
        &fx,
        json!({
            "column_id": fx.col_limited, "swimlane_id": fx.lane_a, "name": "Epic Card Zed",
            "kind": "epic", "estimate_hours": 10, "due_at": "2020-01-01T10:00:00Z",
        }),
    )
    .await;
    create(
        &fx,
        json!({
            "column_id": fx.col_limited, "swimlane_id": fx.lane_a, "name": "Work Card Zed",
            "estimate_hours": 2,
        }),
    )
    .await;

    let page = board_page(&fx).await;
    assert!(
        page.contains("Work Card Zed"),
        "the board page draws the work card"
    );
    assert!(
        page.contains("Epic Card Zed"),
        "the board page draws the epic card"
    );
    let head = header_chunk(&page, &fx.col_limited);
    assert_eq!(
        attribute(head, "data-task-count"),
        "1",
        "column badge and data-task-count: the column badge counts work only"
    );
    assert_eq!(
        attribute(head, "data-estimate-minutes"),
        "120",
        "Estimated hours: the column hours total sums work only"
    );
    assert_eq!(
        attribute(head, "data-overdue-count"),
        "0",
        "column overdue count skips the overdue epic"
    );
    assert!(
        !head.contains("limitWarning"),
        "column WIP warning compares work only against the limit of 1"
    );
    assert!(head.contains(">1 / 1<"), "column WIP label shows work only");
}

#[tokio::test]
async fn the_board_page_should_count_no_epic_in_lane_cells_limits_or_lane_totals() {
    let (_dir, fx) = fixture();
    let limits = json!({"limits": [{"column_id": fx.col_todo, "max": 1}]});
    let (status, patched) = call(
        &fx,
        "PATCH",
        &format!("/api/swimlanes/{}", fx.lane_a),
        Some(limits),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    create(
        &fx,
        json!({"column_id": fx.col_todo, "swimlane_id": fx.lane_a, "name": "Epic", "kind": "epic"}),
    )
    .await;
    create(
        &fx,
        json!({"column_id": fx.col_todo, "swimlane_id": fx.lane_a, "name": "Work"}),
    )
    .await;
    create(
        &fx,
        json!({"column_id": fx.col_limited, "swimlane_id": fx.lane_a, "name": "Epic 2", "kind": "epic"}),
    )
    .await;

    let page = board_page(&fx).await;
    let (label, over) = cell_label(&page, &fx.col_todo, &fx.lane_a);
    assert_eq!(label.trim(), "1 / 1", "lane cell count counts work only");
    assert!(
        !over,
        "lane limit warning compares work only against the lane limit of 1"
    );
    let (label, _) = cell_label(&page, &fx.col_limited, &fx.lane_a);
    assert_eq!(
        label.trim(),
        "",
        "an empty cell with an epic: the lane cell label shows nothing"
    );
    assert_eq!(
        attribute(lane_label_chunk(&page, &fx.lane_a), "data-task-count"),
        "1",
        "lane task count counts work only"
    );
    assert_eq!(
        attribute(lane_label_chunk(&page, &fx.lane_b), "data-task-count"),
        "0",
        "an empty lane task count stays 0"
    );
}

#[tokio::test]
async fn a_move_should_ignore_an_epic_in_the_target_columns_wip_count() {
    let (_dir, fx) = fixture();
    refuse_over_limits(&fx.db, &fx.board_id);
    create(
        &fx,
        json!({"column_id": fx.col_moves, "name": "Epic", "kind": "epic"}),
    )
    .await;
    create(&fx, json!({"column_id": fx.col_moves, "name": "Held"})).await;
    let first = create(&fx, json!({"column_id": fx.col_todo, "name": "First"})).await;
    let second = create(&fx, json!({"column_id": fx.col_todo, "name": "Second"})).await;
    let target = json!({"column_id": fx.col_moves, "position": 0});

    let (status, moved) = call(
        &fx,
        "POST",
        &format!("/api/tasks/{first}/move"),
        Some(target.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "move into a WIP-limited column: the epic is not counted against the limit of 2: {moved}"
    );
    let (status, error) = call(
        &fx,
        "POST",
        &format!("/api/tasks/{second}/move"),
        Some(target),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "move into a WIP-limited column: two work cards fill the limit of 2: {error}"
    );
    assert_eq!(error, "column WIP limit reached (2/2)");
}

#[tokio::test]
async fn every_column_count_should_ignore_an_epic_in_the_column() {
    let (_dir, fx) = fixture();
    refuse_over_limits(&fx.db, &fx.board_id);
    let extra = fx
        .db
        .create_column(&fx.board_id, "Extra", Some(1))
        .expect("column");
    create(
        &fx,
        json!({
            "column_id": extra, "swimlane_id": fx.lane_a, "name": "Epic", "kind": "epic",
            "estimate_hours": 10, "due_at": "2020-01-01T10:00:00Z",
        }),
    )
    .await;
    create(
        &fx,
        json!({
            "column_id": extra, "swimlane_id": fx.lane_a, "name": "Held", "estimate_hours": 2,
        }),
    )
    .await;

    // The board page's column and cell counts leave the epic out
    let page = board_page(&fx).await;
    let head = header_chunk(&page, &extra);
    assert_eq!(
        attribute(head, "data-task-count"),
        "1",
        "the board page's column count leaves the epic out"
    );
    assert_eq!(
        attribute(head, "data-estimate-minutes"),
        "120",
        "the column estimate total leaves the epic out"
    );
    assert_eq!(
        attribute(head, "data-overdue-count"),
        "0",
        "the column overdue count leaves the epic out"
    );
    let (label, _) = cell_label(&page, &extra, &fx.lane_a);
    assert_eq!(label.trim(), "1", "the lane cell count leaves the epic out");

    // The limit group count of the column leaves the epic out
    assert_eq!(fx.db.count_tasks_in_column(&extra).expect("count"), 1);

    // The column delete refusal counts the work task only
    let (status, error) = call(&fx, "DELETE", &format!("/api/columns/{extra}"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert!(
        error
            .as_str()
            .is_some_and(|text| text.contains("1 task(s)")),
        "the column delete refusal leaves the epic out: {error}"
    );

    // The WIP refusal counts the work task only
    let other = create(&fx, json!({"column_id": fx.col_todo, "name": "Other"})).await;
    let (status, error) = call(
        &fx,
        "POST",
        &format!("/api/tasks/{other}/move"),
        Some(json!({"column_id": extra, "position": 0})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    assert_eq!(
        error, "column WIP limit reached (1/1)",
        "the WIP refusal leaves the epic out"
    );
}

#[tokio::test]
async fn a_drop_into_a_done_cell_should_ignore_an_epic_in_its_on_screen_order() {
    let (_dir, fx) = fixture();
    let finished = fx
        .db
        .create_column(&fx.board_id, "Finished", None)
        .expect("column");
    let (status, patched) = call(
        &fx,
        "PATCH",
        &format!("/api/columns/{finished}"),
        Some(json!({"is_done": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    create(
        &fx,
        json!({"column_id": finished, "swimlane_id": fx.lane_a, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let older = create(
        &fx,
        json!({"column_id": finished, "swimlane_id": fx.lane_a, "name": "Older"}),
    )
    .await;
    let (status, patched) = call(
        &fx,
        "PATCH",
        &format!("/api/tasks/{older}"),
        Some(json!({"grouping_date": "2020-01-01"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    let dropped = create(
        &fx,
        json!({"column_id": fx.col_todo, "swimlane_id": fx.lane_a, "name": "Dropped"}),
    )
    .await;

    // The drop index counts the work task on screen, not the epic beside it
    let (status, moved) = call(
        &fx,
        "POST",
        &format!("/api/tasks/{dropped}/move"),
        Some(json!({"column_id": finished, "position": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    let row = fx.db.task(&dropped).expect("read").expect("task");
    assert_eq!(row.position, 1.0, "the card lands above the older group");
}

#[tokio::test]
async fn an_owner_grab_should_refuse_an_epic_with_an_open_child_and_grant_it_once_all_are_done() {
    let (_dir, fx) = fixture();
    let (status, done) = call(
        &fx,
        "PATCH",
        &format!("/api/columns/{}", fx.col_moves),
        Some(json!({"is_done": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let finished = create(&fx, json!({"column_id": fx.col_moves, "name": "Finished"})).await;
    let open = create(&fx, json!({"column_id": fx.col_todo, "name": "Open"})).await;
    adopt(&fx, &finished, &epic).await;
    adopt(&fx, &open, &epic).await;
    let body = json!({"name": "agent", "ttl_seconds": 60});
    let path = format!("/api/tasks/{epic}/owner");

    let modal = modal_of(&fx, &epic).await;
    let owner_group = section(&modal, "tm-group-owner");
    assert!(
        !owner_group.contains(r#"data-owner-act="owner-take""#),
        "{owner_group}"
    );
    assert!(!owner_group.contains("tm-take-menu"), "{owner_group}");
    let (status, error) = call(&fx, "POST", &path, Some(body.clone())).await;
    assert_eq!(status, StatusCode::CONFLICT, "claiming an epic: {error}");
    assert_eq!(
        error,
        "an epic can be claimed once every child is done, and 1 child is still open"
    );

    let (status, moved) = call(
        &fx,
        "POST",
        &format!("/api/tasks/{open}/move"),
        Some(json!({"column_id": fx.col_moves, "position": 0})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    let modal = modal_of(&fx, &epic).await;
    let owner_group = section(&modal, "tm-group-owner");
    assert!(
        owner_group.contains(r#"data-owner-act="owner-take""#),
        "{owner_group}"
    );
    assert!(owner_group.contains("tm-take-menu"), "{owner_group}");
    let (record, raw) = new_api_token_record(&fx.user_id, "grabber", AuthScope::Work, None);
    fx.db.create_api_token(&record).expect("token");
    let bearer = format!("Bearer {raw}");
    let auth = ("authorization", bearer.as_str());
    let (status, grab) = call_with(&fx, auth, "POST", &path, Some(body)).await;
    assert_eq!(status, StatusCode::OK, "grabbing a finished epic: {grab}");
    assert_eq!(grab["holder"]["name"], "agent");
    let modal = modal_of(&fx, &epic).await;
    let owner_group = section(&modal, "tm-group-owner");
    assert!(owner_group.contains("data-live-agent"), "{owner_group}");
}

#[tokio::test]
async fn an_owner_grab_should_still_grant_work() {
    let (_dir, fx) = fixture();
    let work = create(&fx, json!({"column_id": fx.col_todo, "name": "Work"})).await;
    let body = json!({"name": "agent", "ttl_seconds": 60});
    let (status, grab) = call(&fx, "POST", &format!("/api/tasks/{work}/owner"), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "grabbing work: {grab}");
}

#[tokio::test]
async fn ready_listing_should_omit_an_epic_while_the_plain_listing_keeps_it() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let work = create(&fx, json!({"column_id": fx.col_todo, "name": "Work"})).await;
    let waiting = create(&fx, json!({"column_id": fx.col_todo, "name": "Waiting"})).await;
    let (status, linked) = call(
        &fx,
        "POST",
        &format!("/api/tasks/{waiting}/links"),
        Some(json!({"kind": "blocked_by", "target_id": work})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{linked}");
    let base = format!("/api/boards/{}/tasks", fx.board_id);

    let (status, ready) = call(&fx, "GET", &format!("{base}?ready=true"), None).await;
    assert_eq!(status, StatusCode::OK, "{ready}");
    let ready_ids: Vec<&str> = ready["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|task| task["id"].as_str().expect("id"))
        .collect();
    assert_eq!(
        ready_ids,
        [work.as_str()],
        "the ready=true listing leaves the epic out"
    );

    let (status, blocked) = call(&fx, "GET", &format!("{base}?ready=false"), None).await;
    assert_eq!(status, StatusCode::OK, "{blocked}");
    let blocked_ids: Vec<&str> = blocked["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|task| task["id"].as_str().expect("id"))
        .collect();
    assert_eq!(
        blocked_ids,
        [waiting.as_str()],
        "the ready=false listing holds blocked work only, not the epic"
    );

    let (status, all) = call(&fx, "GET", &base, None).await;
    assert_eq!(status, StatusCode::OK, "{all}");
    let listed = all["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|task| task["id"] == epic.as_str())
        .expect("the plain listing keeps the epic");
    assert_eq!(listed["kind"], "epic");
    assert_eq!(listed["closed"], false);
}

#[tokio::test]
async fn an_hours_limited_column_should_not_count_an_epics_estimate() {
    let (_dir, fx) = fixture();
    refuse_over_limits(&fx.db, &fx.board_id);
    let limit = json!({"wip_limit": 3, "config_json": "{\"wip_limit_type\":\"hours\"}"});
    let (status, patched) = call(
        &fx,
        "PATCH",
        &format!("/api/columns/{}", fx.col_limited),
        Some(limit),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    create(
        &fx,
        json!({"column_id": fx.col_limited, "name": "Epic", "kind": "epic", "estimate_hours": 10}),
    )
    .await;
    let first = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "First", "estimate_hours": 2}),
    )
    .await;
    let second = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Second", "estimate_hours": 2}),
    )
    .await;
    let target = json!({"column_id": fx.col_limited, "position": 0});

    let (status, moved) = call(
        &fx,
        "POST",
        &format!("/api/tasks/{first}/move"),
        Some(target.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "move into an hours-limited column ignores the epic's 10h: {moved}"
    );
    let (status, error) = call(
        &fx,
        "POST",
        &format!("/api/tasks/{second}/move"),
        Some(target),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "move into an hours-limited column refuses 4h of work against 3h: {error}"
    );
}

async fn cell_order(fx: &Fixture, lane: &str, column: &str) -> Vec<String> {
    let (status, page) = call(
        fx,
        "GET",
        &format!(
            "/api/boards/{}/tasks?column_id={column}&swimlane_id={lane}",
            fx.board_id
        ),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    page["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|task| task["name"].as_str().expect("name").to_string())
        .collect()
}

#[tokio::test]
async fn a_drop_should_count_its_position_among_work_cards_only() {
    let (_dir, fx) = fixture();
    let cell = |name: &str, kind: &str| json!({"column_id": fx.col_todo, "swimlane_id": fx.lane_a, "name": name, "kind": kind});
    create(&fx, cell("E", "epic")).await;
    create(&fx, cell("A", "task")).await;
    create(&fx, cell("B", "task")).await;
    let dropped = create(
        &fx,
        json!({"column_id": fx.col_moves, "swimlane_id": fx.lane_a, "name": "C"}),
    )
    .await;

    let target = json!({
        "column_id": fx.col_todo, "swimlane_id": fx.lane_a, "position": 1,
    });
    let (status, moved) = call(
        &fx,
        "POST",
        &format!("/api/tasks/{dropped}/move"),
        Some(target),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    let order = cell_order(&fx, &fx.lane_a, &fx.col_todo).await;
    let work: Vec<&str> = order
        .iter()
        .map(String::as_str)
        .filter(|name| *name != "E")
        .collect();
    assert_eq!(
        work,
        ["A", "C", "B"],
        "a drop at index 1 among the visible cards lands below A, not below the hidden epic"
    );

    let target = json!({"column_id": fx.col_todo, "swimlane_id": fx.lane_a, "position": 0});
    let (status, moved) = call(
        &fx,
        "POST",
        &format!("/api/tasks/{dropped}/move"),
        Some(target),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    let order = cell_order(&fx, &fx.lane_a, &fx.col_todo).await;
    let work: Vec<&str> = order
        .iter()
        .map(String::as_str)
        .filter(|name| *name != "E")
        .collect();
    assert_eq!(
        work,
        ["C", "A", "B"],
        "a same-cell reorder to index 0 among the visible cards"
    );
}

#[tokio::test]
async fn board_page_should_draw_the_epics_button_right_after_the_filter_button() {
    let (_dir, fx) = fixture();
    let page = board_page(&fx).await;
    let filter = page.find("id=\"filter-btn\"").expect("filter button");
    let filter_end =
        filter + page[filter..].find("</button>").expect("filter close") + "</button>".len();
    let epics_id = page.find("id=\"epics-btn\"").expect("epics button");
    let epics_tag = page[..epics_id].rfind("<button").expect("epics tag");
    assert!(filter_end <= epics_tag);
    assert_eq!(page[filter_end..epics_tag].trim(), "");
}

#[tokio::test]
async fn board_page_should_draw_a_hidden_empty_epics_panel_before_the_filter_panel() {
    let (_dir, fx) = fixture();
    let page = board_page(&fx).await;
    let panel = page.find("id=\"epics-panel\"").expect("epics panel");
    let filter_panel = page.find("id=\"filter-panel\"").expect("filter panel");
    assert!(panel < filter_panel);
    let tag_start = page[..panel].rfind("<aside").expect("aside");
    let tag_end = panel + page[panel..].find('>').expect("tag end");
    assert!(page[tag_start..tag_end].contains("hidden"));
    assert!(page.contains("id=\"epics-body\""));
    assert!(page.contains("id=\"epics-close\""));
}

async fn modal_of(fx: &Fixture, id: &str) -> String {
    let (status, modal) = call(fx, "GET", &format!("/api/tasks/{id}/modal"), None).await;
    assert_eq!(status, StatusCode::OK, "{modal}");
    modal.as_str().expect("html").to_string()
}

async fn adopt(fx: &Fixture, child: &str, epic: &str) {
    let (status, linked) = call(
        fx,
        "POST",
        &format!("/api/tasks/{child}/links"),
        Some(json!({"kind": "parent", "target_id": epic})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{linked}");
}

fn section<'a>(modal: &'a str, id: &str) -> &'a str {
    let start = modal
        .find(&format!("id=\"{id}\""))
        .unwrap_or_else(|| panic!("no section {id}"));
    let rest = &modal[start..];
    &rest[..rest.find("</section>").expect("section close")]
}

#[tokio::test]
async fn an_epics_modal_should_tab_description_its_cards_comments_relations_attachments_and_history()
 {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let modal = modal_of(&fx, &epic).await;

    let tab = |name: &str| {
        modal
            .find(&format!("id=\"tm-tab-{name}\""))
            .unwrap_or_else(|| panic!("no tab {name}: {modal}"))
    };
    let order = [
        "description",
        "children",
        "subtasks",
        "comments",
        "relations",
        "attachments",
        "history",
    ];
    for pair in order.windows(2) {
        assert!(
            tab(pair[0]) < tab(pair[1]),
            "{} before {}",
            pair[0],
            pair[1]
        );
    }
    assert!(modal.contains(">Cards &middot; 0/0</button>"), "{modal}");
    assert!(!modal.contains(">About</h3>"), "{modal}");
    assert!(
        modal.contains("class=\"task-modal taskColorVars-"),
        "{modal}"
    );
    assert!(modal.contains(" tm-epic\""), "{modal}");
    assert!(modal.contains("role=\"tablist\""), "{modal}");
}

#[tokio::test]
async fn an_epics_hidden_panels_should_each_have_a_tab_that_can_open_them() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let modal = modal_of(&fx, &epic).await;

    for name in [
        "children",
        "subtasks",
        "comments",
        "relations",
        "attachments",
        "history",
    ] {
        let panel = &modal[modal
            .find(&format!("id=\"tm-panel-{name}\""))
            .expect("panel")..];
        let panel = &panel[..panel.find('>').expect("tag end")];
        assert!(panel.contains("hidden"), "{panel}");
        assert!(
            panel.contains(&format!("aria-labelledby=\"tm-tab-{name}\"")),
            "{panel}"
        );
        assert!(
            modal.contains(&format!(
                "data-tm-tab=\"{name}\" aria-controls=\"tm-panel-{name}\""
            )),
            "no tab for {name}: {modal}"
        );
    }
}

#[tokio::test]
async fn an_epics_acceptance_tab_should_hide_while_empty_and_show_its_items() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let empty = modal_of(&fx, &epic).await;
    let tag = |modal: &str| {
        let start = modal
            .find("id=\"tm-tab-subtasks\"")
            .expect("acceptance tab");
        let rest = &modal[start..];
        rest[..rest.find('>').expect("tag end")].to_string()
    };
    assert!(tag(&empty).contains(" hidden"), "{empty}");

    let (status, sub) = call(
        &fx,
        "POST",
        &format!("/api/tasks/{epic}/subtasks"),
        Some(json!({"name": "Ship it"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sub}");
    let filled = modal_of(&fx, &epic).await;
    assert!(!tag(&filled).contains(" hidden"), "{filled}");
    assert!(
        filled.contains("Acceptance &middot; <span id=\"modal-subtask-tabcount\">1</span>"),
        "{filled}"
    );
    let panel = section(&filled, "tm-panel-subtasks");
    assert!(panel.contains(">Acceptance <span"), "{panel}");
    assert!(panel.contains("Ship it"), "{panel}");
    assert!(panel.contains("id=\"modal-subtask-input\""), "{panel}");
    assert!(panel.contains("tm-subtask-check"), "{panel}");
}

#[tokio::test]
async fn epic_modal_should_label_acceptance() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let (status, sub) = call(
        &fx,
        "POST",
        &format!("/api/tasks/{epic}/subtasks"),
        Some(json!({"name": "Ship it"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sub}");
    let modal = modal_of(&fx, &epic).await;
    assert!(modal.contains("Acceptance &middot; <span"), "{modal}");
    assert!(modal.contains(">Acceptance <span"), "{modal}");
    assert!(
        modal.contains("&#9744;</span>Acceptance item</button>"),
        "{modal}"
    );
}

#[tokio::test]
async fn plain_modal_should_keep_subtasks_label() {
    let (_dir, fx) = fixture();
    let task = create(&fx, json!({"column_id": fx.col_todo, "name": "Plain"})).await;
    let modal = modal_of(&fx, &task).await;
    assert!(modal.contains(">Subtasks <span"), "{modal}");
    assert!(modal.contains("&#9744;</span>Subtask</button>"), "{modal}");
    assert!(!modal.contains("Acceptance"), "{modal}");
}

#[tokio::test]
async fn an_epics_about_should_start_from_the_template_headings_and_stay_editable() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let modal = modal_of(&fx, &epic).await;
    let about = section(&modal, "tm-panel-description");

    for heading in ["Problem", "Goal", "Approach", "Out of scope"] {
        assert!(about.contains(&format!(">{heading}</h2>")), "{about}");
    }
    assert!(
        about.contains(
            "data-description=\"## Problem\n\n## Goal\n\n## Approach\n\n## Out of scope\""
        ),
        "{about}"
    );
    assert!(about.contains("id=\"modal-description-text\""), "{about}");
    assert!(about.contains("aria-label=\"Edit about\""), "{about}");

    let (status, patched) = call(
        &fx,
        "PATCH",
        &format!("/api/tasks/{epic}"),
        Some(json!({"description": "Just one line"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    let modal = modal_of(&fx, &epic).await;
    let about = section(&modal, "tm-panel-description");
    assert!(about.contains("Just one line"), "{about}");
    assert!(!about.contains("Problem"), "{about}");
}

#[tokio::test]
async fn an_epics_modal_should_show_the_progress_as_n_of_m_done() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let modal = modal_of(&fx, &epic).await;
    assert!(modal.contains("0 of 0 done"), "{modal}");
    assert!(modal.contains("aria-valuemax=\"0\""), "{modal}");
    assert!(modal.contains("style=\"width: 0%\""), "{modal}");

    let (status, done) = call(
        &fx,
        "PATCH",
        &format!("/api/columns/{}", fx.col_moves),
        Some(json!({"is_done": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    for (name, column) in [
        ("One", &fx.col_todo),
        ("Two", &fx.col_todo),
        ("Three", &fx.col_moves),
        ("Four", &fx.col_moves),
    ] {
        let child = create(&fx, json!({"column_id": column, "name": name})).await;
        adopt(&fx, &child, &epic).await;
    }
    let modal = modal_of(&fx, &epic).await;
    assert!(modal.contains("2 of 4 done"), "{modal}");
    assert!(modal.contains("style=\"width: 50%\""), "{modal}");
}

#[tokio::test]
async fn an_epics_cards_should_list_each_with_its_column_a_done_mark_and_a_foreign_board_name() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let near = create(&fx, json!({"column_id": fx.col_todo, "name": "Near card"})).await;
    adopt(&fx, &near, &epic).await;
    let other = fx.db.create_board(&fx.user_id, "Elsewhere").expect("board");
    let shipped = fx
        .db
        .create_column(&other, TEST_SHIPPED_COLUMN, None)
        .expect("column");
    let (status, done) = call(
        &fx,
        "PATCH",
        &format!("/api/columns/{shipped}"),
        Some(json!({"is_done": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    let far = fx
        .db
        .create_task(&shipped, None, "Far card", 1, None)
        .expect("task");
    adopt(&fx, &far, &epic).await;

    let modal = modal_of(&fx, &epic).await;
    let cards = section(&modal, "tm-panel-children");
    let near_row = chunk_of(cards, "<li ", "Near card");
    assert!(near_row.contains("Todo</span>"), "{near_row}");
    assert!(!near_row.contains("tm-relation-board"), "{near_row}");
    assert!(!near_row.contains("&#10003;"), "{near_row}");
    let far_row = chunk_of(cards, "<li ", "Far card");
    assert!(far_row.contains("tm-child-done"), "{far_row}");
    assert!(
        far_row.contains("class=\"tm-relation-board\">Elsewhere<"),
        "{far_row}"
    );
    assert!(
        far_row.contains(&format!("&#10003; {TEST_SHIPPED_COLUMN}</span>")),
        "{far_row}"
    );
    assert!(
        far_row.contains(&format!("data-open-task=\"{far}\"")),
        "{far_row}"
    );
}

#[tokio::test]
async fn epic_children_in_the_task_api_should_carry_their_board_name() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let near = create(&fx, json!({"column_id": fx.col_todo, "name": "Near card"})).await;
    adopt(&fx, &near, &epic).await;
    let other = fx.db.create_board(&fx.user_id, "Elsewhere").expect("board");
    let shipped = fx
        .db
        .create_column(&other, TEST_SHIPPED_COLUMN, None)
        .expect("column");
    let far = fx
        .db
        .create_task(&shipped, None, "Far card", 1, None)
        .expect("task");
    adopt(&fx, &far, &epic).await;

    let (status, detail) = call(&fx, "GET", &format!("/api/tasks/{epic}"), None).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    let children = detail["children"].as_array().expect("children");
    let far_child = children
        .iter()
        .find(|child| child["id"] == json!(far))
        .expect("far child");
    assert_eq!(far_child["board_name"], json!("Elsewhere"), "{detail}");
    let near_child = children
        .iter()
        .find(|child| child["id"] == json!(near))
        .expect("near child");
    assert_eq!(near_child["board_name"], json!("Epics"), "{detail}");
}

#[tokio::test]
async fn child_on_an_archived_board_should_keep_its_board_name() {
    let (_dir, fx) = fixture();

    // Put a child from a second board under the epic
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let other = fx.db.create_board(&fx.user_id, "Elsewhere").expect("board");
    let shipped = fx
        .db
        .create_column(&other, TEST_SHIPPED_COLUMN, None)
        .expect("column");
    let far = fx
        .db
        .create_task(&shipped, None, "Far card", 1, None)
        .expect("task");
    adopt(&fx, &far, &epic).await;

    // Archive the second board
    let (status, archived) = call(
        &fx,
        "PUT",
        &format!("/api/boards/{other}/config"),
        Some(json!({"archived": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{archived}");

    // Read the epic and check the child's board name
    let (status, detail) = call(&fx, "GET", &format!("/api/tasks/{epic}"), None).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    let children = detail["children"].as_array().expect("children");
    let far_child = children
        .iter()
        .find(|child| child["id"] == json!(far))
        .expect("far child");
    assert_eq!(far_child["board_name"], json!("Elsewhere"), "{detail}");
}

#[tokio::test]
async fn the_epics_list_should_name_other_board_children_for_an_owner_and_a_member() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let near = create(&fx, json!({"column_id": fx.col_todo, "name": "Near card"})).await;
    adopt(&fx, &near, &epic).await;
    let other = fx.db.create_board(&fx.user_id, "Elsewhere").expect("board");
    let shipped = fx
        .db
        .create_column(&other, TEST_SHIPPED_COLUMN, None)
        .expect("column");
    let (status, done) = call(
        &fx,
        "PATCH",
        &format!("/api/columns/{shipped}"),
        Some(json!({"is_done": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    let waiting = fx
        .db
        .create_column(&other, "Waiting", None)
        .expect("column");

    // Adopt a done and an open card from the other board
    let mut far_ids = Vec::new();
    for (name, column) in [("Far one", &shipped), ("Far two", &waiting)] {
        let far = fx
            .db
            .create_task(column, None, name, 1, None)
            .expect("task");
        adopt(&fx, &far, &epic).await;
        far_ids.push(far);
    }

    // Read the epic as the owner, a member of both boards and a member of one
    let carol = viewer_of(&fx, "carol", &[&fx.board_id, &other]);
    let dave = viewer_of(&fx, "dave", &[&fx.board_id]);

    let owner_view = epic_entry(&fx, &epic).await;
    let member_view = epic_entry(&carol, &epic).await;
    let restricted_view = epic_entry(&dave, &epic).await;
    assert_eq!(owner_view["children_total"], json!(3), "{owner_view}");
    let listed = owner_view["other_board_children"]
        .as_array()
        .expect("other board children");
    let listed_ids: Vec<&str> = listed
        .iter()
        .map(|child| child["id"].as_str().expect("id"))
        .collect();
    assert_eq!(listed_ids, far_ids, "{owner_view}");
    for child in listed {
        assert_eq!(child["board_id"], json!(other), "{child}");
        assert_eq!(child["board_name"], json!("Elsewhere"), "{child}");
    }
    assert_eq!(listed[0]["column_name"], json!(TEST_SHIPPED_COLUMN));
    assert_eq!(listed[0]["done"], json!(true), "{listed:?}");
    assert_eq!(listed[1]["column_name"], json!("Waiting"));
    assert_eq!(listed[1]["done"], json!(false), "{listed:?}");
    assert_eq!(
        member_view["other_board_children"], owner_view["other_board_children"],
        "{member_view}"
    );
    assert_eq!(
        restricted_view["children_total"],
        json!(1),
        "{restricted_view}"
    );
    assert_eq!(
        restricted_view["other_board_children"],
        json!([]),
        "{restricted_view}"
    );
}

fn viewer_of(fx: &Fixture, handle: &str, boards: &[&str]) -> Fixture {
    let account = fx.db.create_user(handle).expect("member");
    for board in boards {
        fx.db
            .set_board_member(board, handle, BoardRole::Member)
            .expect("join");
    }
    let session = fx.db.create_session(&account, "").expect("session");
    Fixture {
        app: fx.app.clone(),
        db: fx.db.clone(),
        user_id: account,
        cookie: format!("session={session}"),
        board_id: fx.board_id.clone(),
        col_todo: fx.col_todo.clone(),
        col_limited: fx.col_limited.clone(),
        col_moves: fx.col_moves.clone(),
        lane_a: fx.lane_a.clone(),
        lane_b: fx.lane_b.clone(),
    }
}

#[tokio::test]
async fn an_empty_epic_should_still_show_its_cards_with_an_empty_note() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let modal = modal_of(&fx, &epic).await;
    let cards = section(&modal, "tm-panel-children");
    assert!(modal.contains(">Cards &middot; 0/0</button>"), "{modal}");
    assert!(cards.contains("tm-children-empty"), "{cards}");
    assert!(!cards.contains("<li "), "{cards}");
    assert!(!cards.contains("data-children-hide-done"), "{cards}");
    assert!(
        cards.contains("id=\"tm-children-note\" hidden"),
        "the all-done note stays hidden: {cards}"
    );
}

#[tokio::test]
async fn an_epics_modal_should_omit_the_size_colour_pomodori_and_time_controls() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let modal = modal_of(&fx, &epic).await;
    for gone in [
        "data-cell=\"color\"",
        "data-tm-act=\"pick-color\"",
        "id=\"modal-color-picker\"",
        "data-cell=\"time-spent\"",
        "data-tm-act=\"start-pomodoro\"",
        "data-tm-act=\"start-stopwatch\"",
        "data-tm-act=\"estimate\"",
        "data-tm-act=\"manual-time\"",
        "data-cell=\"estimate\"",
        "tm-timer-menu",
        "tm-pomodori",
    ] {
        assert!(!modal.contains(gone), "{gone} in an epic's modal");
    }
    assert!(
        !modal.contains("tm-pill-closed"),
        "an open epic shows no Closed pill"
    );
}

#[tokio::test]
async fn a_closed_epic_should_show_a_closed_pill() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let (status, closed) = call(&fx, "POST", &format!("/api/tasks/{epic}/close"), None).await;
    assert_eq!(status, StatusCode::OK, "{closed}");
    let modal = modal_of(&fx, &epic).await;
    assert!(
        modal.contains("<span class=\"tm-pill tm-pill-closed\">Closed</span>"),
        "{modal}"
    );
}

#[tokio::test]
async fn a_plain_cards_modal_should_keep_its_controls_and_show_no_about() {
    let (_dir, fx) = fixture();
    let card = create(&fx, json!({"column_id": fx.col_todo, "name": "Card"})).await;
    let modal = modal_of(&fx, &card).await;
    for kept in [
        "data-cell=\"color\"",
        "data-tm-act=\"pick-color\"",
        "id=\"modal-color-picker\"",
        "data-cell=\"time-spent\"",
        "data-tm-act=\"start-pomodoro\"",
        "data-tm-act=\"estimate\"",
        "data-cell=\"estimate\"",
        "tm-timer-menu",
        "role=\"tablist\"",
        "id=\"tm-tab-description\"",
    ] {
        assert!(
            modal.contains(kept),
            "{kept} missing from a plain card's modal"
        );
    }
    for absent in [
        ">About</h3>",
        ">Cards &middot;",
        " tm-epic\"",
        "tm-pill-closed",
        "id=\"tm-panel-children\"",
    ] {
        assert!(!modal.contains(absent), "{absent} in a plain card's modal");
    }
    assert!(modal.contains("Add description"), "{modal}");
}

#[tokio::test]
async fn an_epics_menus_should_offer_the_entries_its_tabs_have_panels_for() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let card = create(&fx, json!({"column_id": fx.col_todo, "name": "Card"})).await;
    let entries = [
        "data-tm-act=\"add-subtask\"",
        "data-tm-act=\"add-attachment\"",
        "data-tm-act=\"add-relation\"",
        "data-tm-act=\"history\"",
    ];

    let modal = modal_of(&fx, &epic).await;
    for entry in entries {
        assert!(
            action_menus(&modal).contains(entry),
            "{entry} missing from an epic's menus"
        );
    }
    let modal = modal_of(&fx, &card).await;
    for entry in entries {
        assert!(
            action_menus(&modal).contains(entry),
            "{entry} missing from a plain card's menus"
        );
    }
}

fn action_menus(modal: &str) -> &str {
    let start = modal.find("id=\"tm-add-menu\"").expect("add menu");
    let end = modal.find("id=\"tm-more-menu\"").expect("more menu");
    &modal[start..end]
}

#[tokio::test]
async fn a_plain_cards_details_and_more_menu_should_not_offer_link_a_child() {
    let (_dir, fx) = fixture();
    let card = create(&fx, json!({"column_id": fx.col_todo, "name": "Card"})).await;
    let modal = modal_of(&fx, &card).await;
    for absent in [
        "Link a child",
        "data-tm-act=\"link-child\"",
        "data-link-open=\"child\"",
        "data-new-child-open",
        "Add existing",
    ] {
        assert!(!modal.contains(absent), "{absent} in a plain card's modal");
    }
}

#[tokio::test]
async fn a_plain_card_with_children_should_list_them_without_offering_to_add_more() {
    let (_dir, fx) = fixture();
    let parent = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Parent", "kind": "epic"}),
    )
    .await;
    let child = create(&fx, json!({"column_id": fx.col_todo, "name": "Child"})).await;
    adopt(&fx, &child, &parent).await;
    make_plain(&fx.db, &[&parent]);
    let modal = modal_of(&fx, &parent).await;
    let children = section(&modal, "tm-panel-children");
    assert!(children.contains("data-child-id"), "{children}");
    for absent in [
        "Link a child",
        "data-link-open=\"child\"",
        "data-new-child-open",
    ] {
        assert!(!modal.contains(absent), "{absent} in {modal}");
    }
}

#[tokio::test]
async fn epic_modal_should_label_its_tab_cards() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let child = create(&fx, json!({"column_id": fx.col_todo, "name": "Child"})).await;
    adopt(&fx, &child, &epic).await;
    let modal = modal_of(&fx, &epic).await;
    assert!(modal.contains(">Cards &middot; 0/1</button>"), "{modal}");
    assert!(!modal.contains(">Children &middot;"), "{modal}");
}

#[tokio::test]
async fn parent_modal_should_keep_children_tab() {
    let (_dir, fx) = fixture();
    let parent = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Parent", "kind": "epic"}),
    )
    .await;
    let child = create(&fx, json!({"column_id": fx.col_todo, "name": "Child"})).await;
    adopt(&fx, &child, &parent).await;
    make_plain(&fx.db, &[&parent]);
    let modal = modal_of(&fx, &parent).await;
    assert!(modal.contains(">Children &middot; 0/1</button>"), "{modal}");
    assert!(!modal.contains(">Cards &middot;"), "{modal}");
}

#[tokio::test]
async fn an_epics_cards_head_should_offer_add_existing_and_new_child() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let modal = modal_of(&fx, &epic).await;
    let cards = section(&modal, "tm-panel-children");
    assert!(
        cards.contains("data-link-open=\"child\">+ Add existing</button>"),
        "{cards}"
    );
    assert!(
        cards.contains("data-new-child-open>+ New child</button>"),
        "{cards}"
    );
    for hooks in [
        "data-new-child-row",
        "data-new-child-input",
        "data-new-child-create",
        "data-new-child-cancel",
    ] {
        assert!(cards.contains(hooks), "{hooks} missing from {cards}");
    }
    assert!(!modal.contains("Link a child"), "{modal}");
    assert!(!modal.contains("data-tm-act=\"link-child\""), "{modal}");
}

#[tokio::test]
async fn an_epics_modal_should_carry_its_own_column_for_a_new_child() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let modal = modal_of(&fx, &epic).await;
    assert!(
        modal.contains(&format!("data-column-id=\"{}\"", fx.col_todo)),
        "{modal}"
    );
}

async fn post_task(fx: &Fixture, accept: Option<&str>) -> (StatusCode, String) {
    let mut builder = axum::http::Request::builder()
        .method("POST")
        .uri("/api/tasks")
        .header("cookie", &fx.cookie)
        .header("content-type", "application/json");
    if let Some(accept) = accept {
        builder = builder.header("accept", accept);
    }
    let body = json!({"column_id": fx.col_todo, "name": "Made"}).to_string();
    let response = fx
        .app
        .clone()
        .oneshot(builder.body(axum::body::Body::from(body)).expect("request"))
        .await
        .expect("oneshot");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), TEST_BODY_4_MIB_BYTES)
        .await
        .expect("body");
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
async fn creating_a_task_as_the_session_user_should_return_json_only_when_asked_for_json() {
    let (_dir, fx) = fixture();
    let (status, body) = post_task(&fx, Some("application/json")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task: Value = serde_json::from_str(&body).expect("json body");
    assert!(
        task["id"].as_str().is_some_and(|id| !id.is_empty()),
        "{body}"
    );

    let (status, body) = post_task(&fx, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(serde_json::from_str::<Value>(&body).is_err(), "{body}");
    assert!(body.contains("Made"), "{body}");
    assert!(body.trim_start().starts_with('<'), "{body}");
}

#[tokio::test]
async fn board_page_should_hand_the_epic_template_to_the_epics_panel() {
    let (_dir, fx) = fixture();
    let page = board_page(&fx).await;
    let panel = page.find("id=\"epics-panel\"").expect("epics panel");
    let tag = &page[page[..panel].rfind("<aside").expect("aside")..];
    let tag = &tag[..tag.find('>').expect("tag end")];
    assert_eq!(attribute(tag, "data-epic-template"), EPIC_TEMPLATE);
}

fn more_menu(modal: &str) -> &str {
    let start = modal.find("id=\"tm-more-menu\"").expect("more menu");
    let rest = &modal[start..];
    &rest[..rest.find("\n        </div>").expect("menu close")]
}

fn iconbar_delete(modal: &str) -> &str {
    let start = modal
        .find("class=\"tm-icon-btn\" data-tm-act=\"delete\"")
        .expect("iconbar delete");
    let rest = &modal[start..];
    &rest[..rest.find("</button>").expect("button close")]
}

#[tokio::test]
async fn an_open_epics_more_menu_should_offer_close_delete_and_make_it_a_card() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let modal = modal_of(&fx, &epic).await;
    let menu = more_menu(&modal);
    for shown in [
        "data-tm-act=\"close-epic\">Close epic<",
        "data-tm-act=\"delete\">Delete epic<",
        "data-tm-act=\"make-card\">Make it a card<",
        "data-tm-act=\"task-url\"",
        "data-tm-act=\"shortcuts\"",
    ] {
        assert!(menu.contains(shown), "{shown} missing from {menu}");
    }
    for hidden in [
        "reopen-epic",
        "Reopen epic",
        "tm-watch-btn",
        "data-tm-act=\"watch\"",
        "data-tm-act=\"copy\"",
        "Copy task",
        "Link a child",
    ] {
        assert!(!menu.contains(hidden), "{hidden} in {menu}");
    }
}

#[tokio::test]
async fn a_closed_epics_more_menu_should_offer_reopen_instead_of_close() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let (status, closed) = call(&fx, "POST", &format!("/api/tasks/{epic}/close"), None).await;
    assert_eq!(status, StatusCode::OK, "{closed}");
    let modal = modal_of(&fx, &epic).await;
    let menu = more_menu(&modal);
    assert!(
        menu.contains("data-tm-act=\"reopen-epic\">Reopen epic<"),
        "{menu}"
    );
    assert!(!menu.contains("close-epic"), "{menu}");
    assert!(menu.contains("Delete epic") && menu.contains("Make it a card"));
}

#[tokio::test]
async fn an_epics_modal_should_label_the_iconbar_delete_delete_epic() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let modal = modal_of(&fx, &epic).await;
    let button = iconbar_delete(&modal);
    assert!(button.contains("aria-label=\"Delete epic\""), "{button}");
    assert!(
        button.contains("<span class=\"tm-icon-label\">Delete epic</span>"),
        "{button}"
    );
}

#[tokio::test]
async fn an_epics_modal_should_carry_its_child_counts_for_the_close_warning() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let child = create(&fx, json!({"column_id": fx.col_todo, "name": "Child"})).await;
    adopt(&fx, &child, &epic).await;
    let modal = modal_of(&fx, &epic).await;
    assert!(
        modal.contains("data-children-done=\"0\" data-children-total=\"1\""),
        "{modal}"
    );
}

#[tokio::test]
async fn a_plain_cards_more_menu_should_keep_watch_and_copy_and_no_epic_actions() {
    let (_dir, fx) = fixture();
    let card = create(&fx, json!({"column_id": fx.col_todo, "name": "Card"})).await;
    let modal = modal_of(&fx, &card).await;
    let menu = more_menu(&modal);
    for shown in [
        "id=\"tm-watch-btn\"",
        "data-tm-act=\"task-url\"",
        "data-tm-act=\"copy\">Copy task<",
        "data-tm-act=\"shortcuts\"",
    ] {
        assert!(menu.contains(shown), "{shown} missing from {menu}");
    }
    for hidden in ["close-epic", "reopen-epic", "Delete epic", "make-card"] {
        assert!(!modal.contains(hidden), "{hidden} in a plain card's modal");
    }
    let button = iconbar_delete(&modal);
    assert!(button.contains("aria-label=\"Delete\""), "{button}");
    assert!(
        button.contains("<span class=\"tm-icon-label\">Delete</span>"),
        "{button}"
    );
    assert!(!modal.contains("data-children-total"), "{modal}");
}

fn context_menu(page: &str) -> &str {
    let start = page.find("id=\"card-ctx-menu\"").expect("card menu");
    let rest = &page[start..];
    &rest[..rest.find("</div>").expect("menu close")]
}

#[tokio::test]
async fn a_plain_cards_more_menu_should_offer_make_it_an_epic() {
    let (_dir, fx) = fixture();
    let card = create(&fx, json!({"column_id": fx.col_todo, "name": "Card"})).await;
    let modal = modal_of(&fx, &card).await;
    let menu = more_menu(&modal);
    assert!(
        menu.contains("data-tm-act=\"make-epic\">Make it an epic<"),
        "{menu}"
    );
}

#[tokio::test]
async fn an_epics_more_menu_should_not_offer_make_it_an_epic() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let modal = modal_of(&fx, &epic).await;
    assert!(!modal.contains("make-epic"), "{modal}");
    assert!(!modal.contains("Make it an epic"), "{modal}");
}

#[tokio::test]
async fn the_board_card_menu_and_dialog_should_offer_make_it_an_epic() {
    let (_dir, fx) = fixture();
    let page = board_page(&fx).await;
    let menu = context_menu(&page);
    assert!(
        menu.contains("data-card-act=\"make-epic\">"),
        "make-epic missing from {menu}"
    );
    assert!(menu.contains("</span>Make it an epic</button>"), "{menu}");
    for id in [
        "id=\"make-epic-dialog\"",
        "id=\"make-epic-message\"",
        "id=\"make-epic-subtasks\"",
        "id=\"make-epic-list\"",
        "id=\"make-epic-ok\"",
    ] {
        assert!(page.contains(id), "{id} missing from the board page");
    }
}

#[tokio::test]
async fn the_board_card_menu_should_offer_add_to_epic_beside_make_it_an_epic() {
    let (_dir, fx) = fixture();
    let page = board_page(&fx).await;
    let menu = context_menu(&page);
    assert!(
        menu.contains("data-card-act=\"add-to-epic\" aria-haspopup=\"menu\">"),
        "add-to-epic missing from {menu}"
    );
    assert!(
        menu.contains("</span>Add to epic <span class=\"menu-arrow\""),
        "{menu}"
    );
    let make = menu.find("data-card-act=\"make-epic\"").expect("make-epic");
    let add = menu
        .find("data-card-act=\"add-to-epic\"")
        .expect("add-to-epic");
    assert!(make < add, "{menu}");
    assert!(page.contains("id=\"card-ctx-submenu\""), "submenu missing");
}

#[tokio::test]
async fn a_cards_more_menu_should_offer_add_to_epic_with_a_hidden_epic_list() {
    let (_dir, fx) = fixture();
    let card = create(&fx, json!({"column_id": fx.col_todo, "name": "Card"})).await;
    let modal = modal_of(&fx, &card).await;
    let menu = more_menu(&modal);
    assert!(
        menu.contains(
            "data-tm-act=\"add-to-epic\" aria-haspopup=\"menu\" aria-expanded=\"false\">Add to epic"
        ),
        "{menu}"
    );
    assert!(
        menu.contains("id=\"tm-epic-list\" class=\"tm-menu-sub\" hidden"),
        "{menu}"
    );
    assert!(menu.contains("data-tm-act=\"shortcuts\""), "{menu}");
}

#[tokio::test]
async fn an_epics_more_menu_should_offer_add_to_epic_to_nest_it() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let modal = modal_of(&fx, &epic).await;
    let menu = more_menu(&modal);
    assert!(menu.contains("data-tm-act=\"add-to-epic\""), "{menu}");
    assert!(menu.contains("id=\"tm-epic-list\""), "{menu}");
    assert!(menu.contains("data-tm-act=\"make-card\""), "{menu}");
}

#[tokio::test]
async fn making_a_card_an_epic_should_turn_its_ticked_subtasks_into_the_epics_cards() {
    let (_dir, fx) = fixture();
    let card = create(&fx, json!({"column_id": fx.col_todo, "name": "Card"})).await;
    let mut subs = Vec::new();
    for name in ["Ticked", "Left alone"] {
        let (status, sub) = call(
            &fx,
            "POST",
            &format!("/api/tasks/{card}/subtasks"),
            Some(json!({"name": name})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{sub}");
        subs.push(sub["id"].as_str().expect("sub id").to_string());
    }
    let (status, made) = call(
        &fx,
        "PATCH",
        &format!("/api/tasks/{card}"),
        Some(json!({"kind": "epic"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let (status, converted) = call(
        &fx,
        "POST",
        &format!("/api/tasks/{card}/subtasks/{}/convert", subs[0]),
        Some(json!({"relation": "none"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{converted}");
    assert_eq!(converted["column_id"], fx.col_todo.as_str(), "{converted}");
    let new_card = converted["id"].as_str().expect("new id").to_string();
    let (status, linked) = call(
        &fx,
        "POST",
        &format!("/api/tasks/{card}/links"),
        Some(json!({"kind": "child", "target_id": new_card})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{linked}");

    let modal = modal_of(&fx, &card).await;
    let cards = section(&modal, "tm-panel-children");
    assert!(
        cards.contains(&format!("data-child-id=\"{new_card}\"")),
        "{cards}"
    );
    assert!(cards.contains("Ticked"), "{cards}");
    let (status, epic) = call(&fx, "GET", &format!("/api/tasks/{card}"), None).await;
    assert_eq!(status, StatusCode::OK, "{epic}");
    let left: Vec<&str> = epic["subtasks"]
        .as_array()
        .expect("subtasks")
        .iter()
        .filter_map(|sub| sub["name"].as_str())
        .collect();
    assert_eq!(left, ["Left alone"], "{epic}");
}

#[tokio::test]
async fn the_epic_card_toggle_should_draw_the_panel_funnel_icon() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic Funnel", "kind": "epic"}),
    )
    .await;
    let page = board_page(&fx).await;
    let card = epic_card(&page, &epic);
    let script = include_str!("../../static/app.js");
    let panel = &script[script
        .find("'board-bar-btn epic-funnel'")
        .expect("panel funnel")..];
    let panel_path = &panel[panel.find("<path d=\"").expect("panel path")..];
    let panel_path = &panel_path[..panel_path.find("\"/>").expect("panel path end")];
    assert!(
        card.contains(panel_path),
        "{panel_path} missing from {card}"
    );
    assert!(
        card.contains("title=\"Filter the board to this epic\""),
        "{card}"
    );
    assert!(
        card.contains("aria-label=\"Filter the board to this epic\""),
        "{card}"
    );
}

fn epic_card<'a>(page: &'a str, id: &str) -> &'a str {
    let at = page
        .find(&format!("data-task-id=\"{id}\""))
        .expect("epic card");
    let from = page[..at].rfind("<article").expect("card open");
    let rest = &page[from..];
    &rest[..rest.find("</article>").expect("card close")]
}

#[tokio::test]
async fn an_epic_should_draw_as_a_white_card_with_its_label_toggle_and_done_bar() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic Draw", "kind": "epic"}),
    )
    .await;
    let child = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Child", "size": 3}),
    )
    .await;
    adopt(&fx, &child, &epic).await;
    let page = board_page(&fx).await;
    let card = epic_card(&page, &epic);
    assert!(card.contains("task-card-epic"), "{card}");
    assert!(!card.contains("taskColor-"), "{card}");
    assert!(card.contains("class=\"epic-card-label\">Epic<"), "{card}");
    assert!(card.contains("card-epic-toggle"), "{card}");
    assert!(card.contains("0 of 1 done"), "{card}");
    assert!(card.contains("about 3 Pomodori in its cards"), "{card}");
    assert!(
        !card.contains("epic-card-chip"),
        "no acceptance items, no chip: {card}"
    );
}

#[tokio::test]
async fn epic_chip_should_read_acceptance() {
    let (_dir, fx) = fixture();
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic Chip", "kind": "epic", "size": 2}),
    )
    .await;
    let (status, sub) = call(
        &fx,
        "POST",
        &format!("/api/tasks/{epic}/subtasks"),
        Some(json!({"name": "Try it live"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sub}");
    let page = board_page(&fx).await;
    let card = epic_card(&page, &epic);
    assert!(card.contains("epic-card-chip"), "{card}");
    assert!(card.contains("Acceptance &middot; 2"), "{card}");
    assert!(card.contains("2 Pomodori"), "{card}");
}

#[tokio::test]
async fn an_epic_with_a_highlighted_label_should_show_its_stripe_flag_and_column_chip() {
    let (_dir, fx) = fixture();
    let (status, text) = call(
        &fx,
        "PUT",
        &format!("/api/boards/{}/label-settings", fx.board_id),
        Some(json!({"highlights": [{"label": "hot", "color": "#b8461f"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic Hot", "kind": "epic", "labels": ["hot"]}),
    )
    .await;
    let page = board_page(&fx).await;
    let card = epic_card(&page, &epic);
    assert!(card.contains("--hl-stripe: #b8461f"), "{card}");
    assert!(card.contains("data-flag-label=\"hot\""), "{card}");
    let head = header_chunk(&page, &fx.col_todo);
    assert!(
        head.contains("<span class=\"columnHeader-markCount\">1</span>"),
        "{head}"
    );
}

#[tokio::test]
async fn epic_list_should_carry_highlighted_labels() {
    let (_dir, fx) = fixture();
    let (status, text) = call(
        &fx,
        "PUT",
        &format!("/api/boards/{}/label-settings", fx.board_id),
        Some(json!({"highlights": [
            {"label": "hot", "color": "#b8461f"},
            {"label": "cold", "color": "#2d6cc0"},
        ]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let flagged = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Flagged", "kind": "epic", "labels": ["cold", "plain", "hot"]}),
    )
    .await;
    let bare = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Bare", "kind": "epic", "labels": ["plain"]}),
    )
    .await;
    assert_eq!(
        epic_entry(&fx, &flagged).await["flags"],
        json!([
            {"label": "hot", "color": "#b8461f"},
            {"label": "cold", "color": "#2d6cc0"},
        ])
    );
    assert_eq!(epic_entry(&fx, &bare).await["flags"], json!([]));
}

async fn mark_done_column(fx: &Fixture, column: &str) {
    let (status, done) = call(
        fx,
        "PATCH",
        &format!("/api/columns/{column}"),
        Some(json!({"is_done": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
}

async fn block_on(fx: &Fixture, dependent: &str, target: &str) {
    let (status, linked) = call(
        fx,
        "POST",
        &format!("/api/tasks/{dependent}/links"),
        Some(json!({"kind": "blocked_by", "target_id": target})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{linked}");
}

async fn is_blocked(fx: &Fixture, id: &str) -> bool {
    let (status, task) = call(fx, "GET", &format!("/api/tasks/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{task}");
    task["blocked"].as_bool().expect("blocked")
}

async fn epic_entry(fx: &Fixture, epic: &str) -> Value {
    let (status, epics) = call(
        fx,
        "GET",
        &format!("/api/boards/{}/epics", fx.board_id),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{epics}");
    epics
        .as_array()
        .expect("epics")
        .iter()
        .find(|entry| entry["id"] == epic)
        .expect("epic entry")
        .clone()
}

#[tokio::test]
async fn epic_in_done_column_with_an_open_child_should_block_its_dependents() {
    let (_dir, fx) = fixture();
    mark_done_column(&fx, &fx.col_moves).await;
    let epic = create(
        &fx,
        json!({"column_id": fx.col_moves, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let waiting = create(&fx, json!({"column_id": fx.col_todo, "name": "Waiting"})).await;
    block_on(&fx, &waiting, &epic).await;
    assert!(
        !is_blocked(&fx, &waiting).await,
        "a Done epic with no child is met"
    );

    let child = create(&fx, json!({"column_id": fx.col_todo, "name": "Child"})).await;
    adopt(&fx, &child, &epic).await;
    assert!(
        is_blocked(&fx, &waiting).await,
        "an open child holds the dependent back"
    );

    move_to(&fx.app, &fx.cookie, &child, &fx.col_moves).await;
    assert!(
        !is_blocked(&fx, &waiting).await,
        "the dependent is ready once the child is Done"
    );
}

#[tokio::test]
async fn epic_card_should_show_open_work_flag_in_a_done_column() {
    let (_dir, fx) = fixture();
    mark_done_column(&fx, &fx.col_moves).await;
    let epic = create(
        &fx,
        json!({"column_id": fx.col_moves, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let child = create(&fx, json!({"column_id": fx.col_todo, "name": "Child"})).await;
    let page = board_page(&fx).await;
    assert!(!epic_card(&page, &epic).contains("Open work"));

    adopt(&fx, &child, &epic).await;
    let page = board_page(&fx).await;
    assert!(epic_card(&page, &epic).contains("Open work"));
    assert_eq!(epic_entry(&fx, &epic).await["open_work"], true);

    move_to(&fx.app, &fx.cookie, &child, &fx.col_moves).await;
    let page = board_page(&fx).await;
    assert!(!epic_card(&page, &epic).contains("Open work"));
    assert_eq!(epic_entry(&fx, &epic).await["open_work"], false);
}

#[tokio::test]
async fn epic_outside_a_done_column_should_show_no_open_work_flag() {
    let (_dir, fx) = fixture();
    mark_done_column(&fx, &fx.col_moves).await;
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let child = create(&fx, json!({"column_id": fx.col_todo, "name": "Child"})).await;
    adopt(&fx, &child, &epic).await;
    let page = board_page(&fx).await;
    assert!(!epic_card(&page, &epic).contains("Open work"));
    assert_eq!(epic_entry(&fx, &epic).await["open_work"], false);
}

#[tokio::test]
async fn closed_epic_in_a_done_column_should_stay_a_met_blocker_whatever_its_children() {
    let (_dir, fx) = fixture();
    mark_done_column(&fx, &fx.col_moves).await;
    let epic = create(
        &fx,
        json!({"column_id": fx.col_moves, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let child = create(&fx, json!({"column_id": fx.col_todo, "name": "Child"})).await;
    adopt(&fx, &child, &epic).await;
    let waiting = create(&fx, json!({"column_id": fx.col_todo, "name": "Waiting"})).await;
    block_on(&fx, &waiting, &epic).await;
    assert!(is_blocked(&fx, &waiting).await);

    let (status, closed) = call(&fx, "POST", &format!("/api/tasks/{epic}/close"), None).await;
    assert_eq!(status, StatusCode::OK, "{closed}");
    assert!(!is_blocked(&fx, &waiting).await);
    let page = board_page(&fx).await;
    assert!(!epic_card(&page, &epic).contains("Open work"));
}

fn stamp_of(fx: &Fixture, id: &str) -> String {
    let task = fx.db.task(id).expect("read").expect("task");
    task.updated_at.expect("updated_at")
}

fn pause() {
    std::thread::sleep(std::time::Duration::from_millis(5));
}

async fn done_epic_with_dependent(fx: &Fixture) -> (String, String) {
    mark_done_column(fx, &fx.col_moves).await;
    let epic = create(
        fx,
        json!({"column_id": fx.col_moves, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let waiting = create(fx, json!({"column_id": fx.col_todo, "name": "Waiting"})).await;
    block_on(fx, &waiting, &epic).await;
    (epic, waiting)
}

async fn open_child_of(fx: &Fixture, epic: &str) -> String {
    let child = create(fx, json!({"column_id": fx.col_todo, "name": "Child"})).await;
    adopt(fx, &child, epic).await;
    child
}

#[tokio::test]
async fn done_epic_dependents_should_be_stamped_when_a_child_opens() {
    let (_dir, fx) = fixture();
    let (epic, waiting) = done_epic_with_dependent(&fx).await;
    let before = stamp_of(&fx, &waiting);
    pause();
    open_child_of(&fx, &epic).await;
    assert!(is_blocked(&fx, &waiting).await);
    assert!(stamp_of(&fx, &waiting) > before);
}

#[tokio::test]
async fn done_epic_dependents_should_be_stamped_when_a_child_closes() {
    let (_dir, fx) = fixture();
    let (epic, waiting) = done_epic_with_dependent(&fx).await;
    let child = open_child_of(&fx, &epic).await;
    let before = stamp_of(&fx, &waiting);
    pause();
    move_to(&fx.app, &fx.cookie, &child, &fx.col_moves).await;
    assert!(!is_blocked(&fx, &waiting).await);
    assert!(stamp_of(&fx, &waiting) > before);
}

#[tokio::test]
async fn done_epic_dependents_should_be_stamped_when_the_last_child_goes() {
    let (_dir, fx) = fixture();
    let (epic, waiting) = done_epic_with_dependent(&fx).await;
    let child = open_child_of(&fx, &epic).await;
    let before = stamp_of(&fx, &waiting);
    pause();
    let link = fx.db.task(&child).expect("read").expect("task").links[0]
        .id
        .clone();
    let (status, gone) = call(
        &fx,
        "DELETE",
        &format!("/api/tasks/{child}/links/{link}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{gone}");
    assert!(!is_blocked(&fx, &waiting).await);
    let unlinked = stamp_of(&fx, &waiting);
    assert!(unlinked > before, "unlinking stamps the dependent");

    let child = open_child_of(&fx, &epic).await;
    let before = stamp_of(&fx, &waiting);
    pause();
    let (status, gone) = call(&fx, "DELETE", &format!("/api/tasks/{child}"), None).await;
    assert_eq!(status, StatusCode::OK, "{gone}");
    assert!(!is_blocked(&fx, &waiting).await);
    assert!(stamp_of(&fx, &waiting) > before, "deleting stamps it too");
}

#[tokio::test]
async fn done_epic_dependents_should_stay_unstamped_when_open_state_is_unchanged() {
    let (_dir, fx) = fixture();
    let (epic, waiting) = done_epic_with_dependent(&fx).await;
    let child = open_child_of(&fx, &epic).await;
    let other = open_child_of(&fx, &epic).await;
    let before = stamp_of(&fx, &waiting);
    pause();
    move_to(&fx.app, &fx.cookie, &child, &fx.col_limited).await;
    move_to(&fx.app, &fx.cookie, &other, &fx.col_moves).await;
    assert!(is_blocked(&fx, &waiting).await);
    assert_eq!(stamp_of(&fx, &waiting), before);
}

#[tokio::test]
async fn done_epic_dependents_should_be_stamped_when_the_last_open_child_moves_to_another_epic() {
    let (_dir, fx) = fixture();
    let (epic, waiting) = done_epic_with_dependent(&fx).await;
    let child = open_child_of(&fx, &epic).await;
    let other = create(
        &fx,
        json!({"column_id": fx.col_moves, "name": "Other", "kind": "epic"}),
    )
    .await;
    let before = stamp_of(&fx, &waiting);
    pause();
    let (status, moved) = call(
        &fx,
        "PUT",
        &format!("/api/tasks/{child}/umbrella"),
        Some(json!({"target_id": other})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert!(!is_blocked(&fx, &waiting).await);
    assert!(stamp_of(&fx, &waiting) > before);
}

#[tokio::test]
async fn done_epic_dependents_should_be_stamped_when_a_restored_child_reopens_it() {
    let (_dir, fx) = fixture();
    let (epic, waiting) = done_epic_with_dependent(&fx).await;

    let done = create(
        &fx,
        json!({"column_id": fx.col_moves, "name": "Done child"}),
    )
    .await;
    adopt(&fx, &done, &epic).await;
    let (status, gone) = call(&fx, "DELETE", &format!("/api/tasks/{done}"), None).await;
    assert_eq!(status, StatusCode::OK, "{gone}");
    let before = stamp_of(&fx, &waiting);
    let (status, back) = call(&fx, "POST", &format!("/api/bin/{done}/restore"), None).await;
    assert_eq!(status, StatusCode::OK, "{back}");
    assert!(!is_blocked(&fx, &waiting).await);
    assert_eq!(stamp_of(&fx, &waiting), before);

    let child = open_child_of(&fx, &epic).await;
    let (status, gone) = call(&fx, "DELETE", &format!("/api/tasks/{child}"), None).await;
    assert_eq!(status, StatusCode::OK, "{gone}");
    assert!(!is_blocked(&fx, &waiting).await);
    let before = stamp_of(&fx, &waiting);
    pause();
    let (status, back) = call(&fx, "POST", &format!("/api/bin/{child}/restore"), None).await;
    assert_eq!(status, StatusCode::OK, "{back}");
    assert!(is_blocked(&fx, &waiting).await);
    assert!(stamp_of(&fx, &waiting) > before);
}

#[tokio::test]
async fn kind_changed_detail_should_name_the_json_kind() {
    let (_dir, fx) = fixture();
    let card = create(&fx, json!({"column_id": fx.col_todo, "name": "Card"})).await;
    let (status, made) = call(
        &fx,
        "PATCH",
        &format!("/api/tasks/{card}"),
        Some(json!({"kind": "epic"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let kind = made["kind"].as_str().expect("kind");
    let row = fx.db.task(&card).expect("read").expect("task");
    let details: Vec<String> = row
        .history
        .iter()
        .filter(|event| event.kind == HistoryKind::KindChanged)
        .map(|event| event.detail.clone())
        .collect();
    assert_eq!(details, [format!("Changed the kind to {kind}")]);
}

#[tokio::test]
async fn a_timer_start_on_an_epic_should_be_refused_and_keep_the_running_timer() {
    let (_dir, fx) = fixture();

    // Create an epic and an ordinary card
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let card = create(&fx, json!({"column_id": fx.col_todo, "name": "Card"})).await;

    // Start a stopwatch on the card and snapshot it
    let (status, started) = call(
        &fx,
        "POST",
        "/api/timer/start",
        Some(json!({"task_id": card, "mode": "stopwatch"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");
    let (_, before) = call(&fx, "GET", "/api/timer/status", None).await;

    // Refuse a pomodoro on the epic
    let (status, refused) = call(
        &fx,
        "POST",
        "/api/timer/start",
        Some(json!({"task_id": epic, "mode": "pomodoro"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(
        refused
            .as_str()
            .is_some_and(|message| message.contains("epic")),
        "{refused}"
    );

    // Check the running timer kept its task, mode and start
    let (_, after) = call(&fx, "GET", "/api/timer/status", None).await;
    assert_eq!(after["task_id"], card.as_str(), "{after}");
    assert_eq!(after["mode"], before["mode"], "{after}");
    assert_eq!(after["started_at"], before["started_at"], "{after}");
}

#[tokio::test]
async fn a_timer_retarget_to_an_epic_should_be_refused_and_keep_the_old_task() {
    let (_dir, fx) = fixture();

    // Create an epic and an ordinary card
    let epic = create(
        &fx,
        json!({"column_id": fx.col_todo, "name": "Epic", "kind": "epic"}),
    )
    .await;
    let card = create(&fx, json!({"column_id": fx.col_todo, "name": "Card"})).await;

    // Start a stopwatch on the card and snapshot it
    let (status, started) = call(
        &fx,
        "POST",
        "/api/timer/start",
        Some(json!({"task_id": card, "mode": "stopwatch"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");
    let (_, before) = call(&fx, "GET", "/api/timer/status", None).await;

    // Refuse retargeting the timer to the epic
    let (status, refused) = call(
        &fx,
        "POST",
        "/api/timer/retarget",
        Some(json!({"task_id": epic})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(
        refused
            .as_str()
            .is_some_and(|message| message.contains("epic")),
        "{refused}"
    );

    // Check the running timer kept its task, mode and start
    let (_, after) = call(&fx, "GET", "/api/timer/status", None).await;
    assert_eq!(after["task_id"], card.as_str(), "{after}");
    assert_eq!(after["mode"], before["mode"], "{after}");
    assert_eq!(after["started_at"], before["started_at"], "{after}");
}

#[tokio::test]
async fn a_timer_on_an_ordinary_task_should_start_and_retarget() {
    let (_dir, fx) = fixture();

    // Create two ordinary cards
    let first = create(&fx, json!({"column_id": fx.col_todo, "name": "First"})).await;
    let second = create(&fx, json!({"column_id": fx.col_todo, "name": "Second"})).await;

    // Start a stopwatch on the first card
    let (status, started) = call(
        &fx,
        "POST",
        "/api/timer/start",
        Some(json!({"task_id": first, "mode": "stopwatch"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");

    // Retarget the running timer to the second card
    let (status, moved) = call(
        &fx,
        "POST",
        "/api/timer/retarget",
        Some(json!({"task_id": second})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(moved["task_id"], second.as_str(), "{moved}");
}

#[tokio::test]
async fn a_running_timer_should_stop_and_keep_its_entry_when_its_card_becomes_an_epic() {
    let (_dir, fx) = fixture();

    // Create a card and start a stopwatch on it
    let card = create(&fx, json!({"column_id": fx.col_todo, "name": "Card"})).await;
    let (status, started) = call(
        &fx,
        "POST",
        "/api/timer/start",
        Some(json!({"task_id": card, "mode": "stopwatch"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");

    // Backdate the session so it runs past the 20 second floor and is logged
    fx.db
        .account(&fx.user_id)
        .set_active_timer(&ActiveTimer {
            task_id: Some(card.clone()),
            mode: TimerMode::Stopwatch,
            started_at: chrono::Utc::now().timestamp() - 600,
            duration_secs: None,
        })
        .expect("timer");

    // Make the card an epic
    let (status, made) = call(
        &fx,
        "PATCH",
        &format!("/api/tasks/{card}"),
        Some(json!({"kind": "epic"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");

    // The timer is stopped and its session is kept as an entry on the card
    let (_, after) = call(&fx, "GET", "/api/timer/status", None).await;
    assert!(after["task_id"].is_null(), "{after}");
    assert!(
        fx.db
            .account(&fx.user_id)
            .active_timer()
            .expect("timer")
            .is_none()
    );
    let entries = fx.db.list_entries(&card).expect("entries");
    assert_eq!(entries.len(), 1, "the session is recorded");
    assert!(entries[0].minutes >= 10, "{}", entries[0].minutes);
}

#[tokio::test]
async fn a_refused_timer_stop_should_leave_the_card_a_task_with_its_timer_running() {
    let (_dir, fx) = fixture();

    // Create a card and start a stopwatch on it
    let card = create(&fx, json!({"column_id": fx.col_todo, "name": "Card"})).await;
    let (status, started) = call(
        &fx,
        "POST",
        "/api/timer/start",
        Some(json!({"task_id": card, "mode": "stopwatch"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");

    // Backdate the session to a fixed past day and fill that day for the account
    let day_start = 1_577_959_200;
    let timer = ActiveTimer {
        task_id: Some(card.clone()),
        mode: TimerMode::Stopwatch,
        started_at: day_start,
        duration_secs: None,
    };
    fx.db
        .account(&fx.user_id)
        .set_active_timer(&timer)
        .expect("timer");
    for _ in 0..MAX_ENTRIES_PER_DAY {
        fx.db
            .create_entry_full(
                &fx.user_id,
                NewTimeEntry {
                    task_id: None,
                    started_at: "2020-01-02T10:00:00+00:00",
                    minutes: 1,
                    seconds: 60,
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
            .expect("under the cap");
    }

    // Make the card an epic, which the full day refuses
    let (status, refused) = call(
        &fx,
        "PATCH",
        &format!("/api/tasks/{card}"),
        Some(json!({"kind": "epic"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert!(
        refused
            .as_str()
            .is_some_and(|message| message.contains("time entries started per day")),
        "{refused}"
    );

    // The card is still a task and its timer is unchanged
    let (_, shown) = call(&fx, "GET", &format!("/api/tasks/{card}"), None).await;
    assert_eq!(shown["kind"], "task", "{shown}");
    let running = fx
        .db
        .account(&fx.user_id)
        .active_timer()
        .expect("timer")
        .expect("still running");
    assert_eq!(running.task_id.as_deref(), Some(card.as_str()));
    assert_eq!(running.started_at, day_start);
}

#[tokio::test]
async fn a_refused_kind_change_should_keep_the_timer_running() {
    let (_dir, fx) = fixture();

    // Create a card and start a stopwatch on it, backdated so a stop would log it
    let card = create(&fx, json!({"column_id": fx.col_todo, "name": "Card"})).await;
    let (status, started) = call(
        &fx,
        "POST",
        "/api/timer/start",
        Some(json!({"task_id": card, "mode": "stopwatch"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");
    let started_at = chrono::Utc::now().timestamp() - 600;
    fx.db
        .account(&fx.user_id)
        .set_active_timer(&ActiveTimer {
            task_id: Some(card.clone()),
            mode: TimerMode::Stopwatch,
            started_at,
            duration_secs: None,
        })
        .expect("timer");

    // Make the card an epic with a color that is not on the board
    let (status, refused) = call(
        &fx,
        "PATCH",
        &format!("/api/tasks/{card}"),
        Some(json!({"kind": "epic", "color_id": "no-such-color"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");

    // The card is still a task, its timer runs on and no entry was logged
    let (_, shown) = call(&fx, "GET", &format!("/api/tasks/{card}"), None).await;
    assert_eq!(shown["kind"], "task", "{shown}");
    let running = fx
        .db
        .account(&fx.user_id)
        .active_timer()
        .expect("timer")
        .expect("still running");
    assert_eq!(running.task_id.as_deref(), Some(card.as_str()));
    assert_eq!(running.started_at, started_at);
    assert!(fx.db.list_entries(&card).expect("entries").is_empty());
}

#[tokio::test]
async fn a_stop_refused_for_stored_bytes_should_leave_the_card_a_task_with_its_timer_running() {
    let (_dir, fx) = fixture_in(InstanceMode::Multi);

    // Create a card with a timer backdated so a stop would log it
    let card = create(&fx, json!({"column_id": fx.col_todo, "name": "Card"})).await;
    let (status, started) = call(
        &fx,
        "POST",
        "/api/timer/start",
        Some(json!({"task_id": card, "mode": "stopwatch"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");
    let started_at = chrono::Utc::now().timestamp() - 600;
    fx.db
        .account(&fx.user_id)
        .set_active_timer(&ActiveTimer {
            task_id: Some(card.clone()),
            mode: TimerMode::Stopwatch,
            started_at,
            duration_secs: None,
        })
        .expect("timer");

    // Store more than a timer session may overshoot, then lower the quota under it
    fx.db
        .update_instance_settings(|settings| settings.quotas.stored_mib_per_account = 1024)
        .expect("quotas");
    for (index, fill) in [1_u8, 2, 3].into_iter().enumerate() {
        fx.db
            .add_attachment(
                &card,
                &format!("file{index}.bin"),
                "application/octet-stream",
                &vec![fill; 900 * 1024],
                Actor::SYSTEM,
            )
            .expect("attach")
            .expect("task");
    }
    fx.db
        .update_instance_settings(|settings| settings.quotas.stored_mib_per_account = 1)
        .expect("quotas");

    // Make the card an epic, which the stored-bytes quota refuses for the session's entry
    let (status, refused) = call(
        &fx,
        "PATCH",
        &format!("/api/tasks/{card}"),
        Some(json!({"kind": "epic"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");

    // The card is still a task, its timer runs on and no entry was logged
    let (_, shown) = call(&fx, "GET", &format!("/api/tasks/{card}"), None).await;
    assert_eq!(shown["kind"], "task", "{shown}");
    let running = fx
        .db
        .account(&fx.user_id)
        .active_timer()
        .expect("timer")
        .expect("still running");
    assert_eq!(running.task_id.as_deref(), Some(card.as_str()));
    assert_eq!(running.started_at, started_at);
    assert!(fx.db.list_entries(&card).expect("entries").is_empty());
}

#[tokio::test]
async fn a_stop_at_the_bytes_margin_should_leave_the_card_a_task() {
    let (_dir, fx) = fixture_in(InstanceMode::Multi);

    // Create a card with a stopwatch backdated so a stop would log it
    let card = create(&fx, json!({"column_id": fx.col_todo, "name": "Card"})).await;
    let (status, started) = call(
        &fx,
        "POST",
        "/api/timer/start",
        Some(json!({"task_id": card, "mode": "stopwatch"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");
    let started_at = chrono::Utc::now().timestamp() - 600;
    fx.db
        .account(&fx.user_id)
        .set_active_timer(&ActiveTimer {
            task_id: Some(card.clone()),
            mode: TimerMode::Stopwatch,
            started_at,
            duration_secs: None,
        })
        .expect("timer");

    // Size the entry the stop stores
    let entry = TimeEntryRow {
        id: "0".repeat(36),
        task_id: card.clone(),
        minutes: 10,
        seconds: 600,
        note: String::new(),
        started_at: chrono::DateTime::from_timestamp(started_at, 0)
            .expect("instant")
            .to_rfc3339(),
        kind: EntryKind::Stopwatch.as_str().to_string(),
        interrupted: false,
        interrupt_reason: None,
        labels: Vec::new(),
        created_by: "bob".to_string(),
        activity_id: None,
        account_id: fx.user_id.as_str().to_string(),
        role: None,
        token_name: None,
        parent_token: None,
        role_id: None,
        role_name: None,
        cost_micros: None,
        input_tokens: None,
        output_tokens: None,
    };
    let entry_bytes = serde_json::to_vec(&entry).expect("entry").len() as i64;

    // Fill the account to 30 bytes short of that entry past a 1 MiB quota and its 1 MiB overage,
    // which leaves room for an entry with no id, task or author but not for the real one
    let usage = || {
        fx.db
            .stored_bytes_by_account()
            .expect("usage")
            .get(fx.user_id.as_str())
            .copied()
            .unwrap_or(0) as i64
    };
    let attach = |name: &str, len: usize, fill: u8| {
        fx.db
            .add_attachment(
                &card,
                name,
                "application/octet-stream",
                &vec![fill; len],
                Actor::SYSTEM,
            )
            .expect("attach")
            .expect("task");
    };
    fx.db
        .update_instance_settings(|settings| settings.quotas.stored_mib_per_account = 1024)
        .expect("quotas");
    const CEILING_BYTES: i64 = 2 * 1024 * 1024;
    const MARGIN_BYTES: i64 = 30;
    const TOLERANCE_BYTES: i64 = 8;
    let room = entry_bytes - MARGIN_BYTES;
    let before = usage();
    attach("probe0.bin", 1000, 9);
    let overhead = usage() - before - 1000;
    let fill = CEILING_BYTES - room - usage();
    let first = (fill / 3 - overhead) as usize;
    let started = usage();
    attach("fill_0.bin", first, 1);
    let big_overhead = usage() - started - first as i64;
    attach("fill_1.bin", first, 2);
    let last = (CEILING_BYTES - room - usage() - big_overhead) as usize;
    attach("fill_2.bin", last, 3);
    fx.db
        .update_instance_settings(|settings| settings.quotas.stored_mib_per_account = 1)
        .expect("quotas");
    let left = CEILING_BYTES - usage();
    assert!(
        (left - room).abs() <= TOLERANCE_BYTES,
        "room {left}, wanted {room}"
    );

    // The pre-check refuses the stop, and the stop itself is refused and leaves its timer running
    let account = fx.db.account(&fx.user_id);
    let timer = account
        .active_timer()
        .expect("timer")
        .expect("still running");
    let session = TimerSession {
        claimed_completed: false,
        reason: Some("Card became an epic"),
        activity_id: None,
        created_by: "bob",
        actor: Actor::SYSTEM,
    };
    assert!(check_timer_stop_room(&account, &timer, session).is_err());
    assert!(log_timer_session(&account, &timer, session).is_err());
    let running = account
        .active_timer()
        .expect("timer")
        .expect("still running");
    assert_eq!(running.started_at, started_at);
    assert!(fx.db.list_entries(&card).expect("entries").is_empty());

    // An entry as small as the one the old pre-check sized still fits the room
    fx.db
        .create_entry_full(
            &fx.user_id,
            NewTimeEntry {
                task_id: None,
                started_at: &entry.started_at,
                minutes: 10,
                seconds: 600,
                note: "",
                kind: EntryKind::Stopwatch,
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
        .expect("a smaller entry fits");
}

#[tokio::test]
async fn a_timer_on_another_card_should_keep_running_when_a_card_becomes_an_epic() {
    let (_dir, fx) = fixture();

    // Create two cards and start a stopwatch on the first
    let running = create(&fx, json!({"column_id": fx.col_todo, "name": "Running"})).await;
    let other = create(&fx, json!({"column_id": fx.col_todo, "name": "Other"})).await;
    let (status, started) = call(
        &fx,
        "POST",
        "/api/timer/start",
        Some(json!({"task_id": running, "mode": "stopwatch"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");

    // Make the other card an epic
    let (status, made) = call(
        &fx,
        "PATCH",
        &format!("/api/tasks/{other}"),
        Some(json!({"kind": "epic"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");

    // The timer on the first card keeps running
    let (_, after) = call(&fx, "GET", "/api/timer/status", None).await;
    assert_eq!(after["task_id"], running.as_str(), "{after}");
}
