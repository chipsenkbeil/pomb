use axum::http::StatusCode;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::router;
use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{TEST_DOING_COLUMN, TEST_TODO_COLUMN, held_disk};
use crate::db::support::{with_disk, with_limits};
use crate::db::{BOARD_COPY_TASK_CAP, ColumnPatch, ColumnWatch, Db};
use crate::layouts::{Category, LAYOUTS, YOUR_BOARDS, category_of};
use crate::models::{AccountId, BoardRole, TaskRow};
use crate::{AppState, BODY_LIMIT_BYTES};

struct Fixture {
    app: axum::Router,
    db: Db,
    owner: AccountId,
    cookie: String,
    board_id: String,
    todo: String,
    doing: String,
}

fn fixture() -> (tempfile::TempDir, Fixture) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("boards.redb");
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    let owner = db.create_user("admin").expect("create user");
    let session = db.create_session(&owner, "").expect("session");
    let board_id = db.create_board(&owner, "Source").expect("board");
    let todo = db
        .create_column(&board_id, TEST_TODO_COLUMN, None)
        .expect("column");
    let doing = db
        .create_column(&board_id, TEST_DOING_COLUMN, Some(3))
        .expect("column");
    db.create_swimlane(&board_id, "Team").expect("lane");
    let app = router(with_limits(
        with_disk(
            AppState::new(db.clone(), None, passkey_mode()),
            held_disk(&db),
        ),
        unthrottled_limits(),
    ));
    let fixture = Fixture {
        app,
        db,
        owner,
        cookie: format!("session={session}"),
        board_id,
        todo,
        doing,
    };
    (dir, fixture)
}

async fn create(fx: &Fixture, body: Value) -> (StatusCode, Value) {
    send(fx, "POST", "/api/boards", body).await
}

async fn send(fx: &Fixture, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
    let request = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("accept", "application/json")
        .header("cookie", &fx.cookie)
        .header("content-type", "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .expect("request");
    let response = fx.app.clone().oneshot(request).await.expect("oneshot");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), BODY_LIMIT_BYTES)
        .await
        .expect("body");
    let text = String::from_utf8_lossy(&bytes).into_owned();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

async fn copy(fx: &Fixture, extra: Value) -> String {
    let mut body = json!({"name": "Copy", "copy_board_id": fx.board_id});
    body.as_object_mut()
        .expect("object")
        .extend(extra.as_object().expect("object").clone());
    let (status, made) = create(fx, body).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    made["id"].as_str().expect("id").to_string()
}

fn tasks_of(fx: &Fixture, board_id: &str) -> Vec<TaskRow> {
    fx.db
        .board_task_ids(board_id)
        .expect("ids")
        .iter()
        .map(|id| fx.db.task(id).expect("read").expect("task"))
        .collect()
}

#[tokio::test]
async fn copying_a_board_should_keep_columns_colors_limits_and_swimlanes() {
    let (_dir, fx) = fixture();
    fx.db
        .create_task(&fx.todo, None, "Stays behind", 1, None)
        .expect("task");
    let id = copy(&fx, json!({})).await;

    let columns = fx.db.list_columns(&id).expect("columns");
    let shape: Vec<(&str, Option<i64>)> = columns
        .iter()
        .map(|column| (column.name.as_str(), column.wip_limit))
        .collect();
    assert_eq!(
        shape,
        [(TEST_TODO_COLUMN, None), (TEST_DOING_COLUMN, Some(3))]
    );
    let palette = |board: &str| -> Vec<(String, String, bool, bool)> {
        fx.db
            .list_colors(board)
            .expect("colors")
            .into_iter()
            .map(|color| (color.value, color.label, color.enabled, color.is_default))
            .collect()
    };
    assert!(!palette(&fx.board_id).is_empty());
    assert_eq!(palette(&id), palette(&fx.board_id));
    let lanes = fx.db.list_swimlanes(&id).expect("lanes");
    assert_eq!(lanes.len(), 1);
    assert_eq!(lanes[0].name, "Team");
    assert_eq!(fx.db.board(&id).expect("board").expect("row").name, "Copy");
    assert!(tasks_of(&fx, &id).is_empty());
}

#[tokio::test]
async fn copying_tasks_should_stop_at_the_cap() {
    let (_dir, fx) = fixture();
    for n in 0..BOARD_COPY_TASK_CAP + 5 {
        fx.db
            .create_task(&fx.todo, None, &format!("Task {n}"), 1, None)
            .expect("task");
    }
    let id = copy(&fx, json!({"copy_tasks": true})).await;

    assert_eq!(tasks_of(&fx, &id).len(), BOARD_COPY_TASK_CAP);
    assert_eq!(tasks_of(&fx, &fx.board_id).len(), BOARD_COPY_TASK_CAP + 5);
}

#[tokio::test]
async fn copying_tasks_should_report_the_tasks_left_out() {
    let (_dir, fx) = fixture();

    // Fill the source past the cap
    for n in 0..BOARD_COPY_TASK_CAP + 5 {
        fx.db
            .create_task(&fx.todo, None, &format!("Task {n}"), 1, None)
            .expect("task");
    }
    let body = json!({"name": "Copy", "copy_board_id": fx.board_id, "copy_tasks": true});
    let (status, made) = create(&fx, body).await;

    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["tasks_left_out"], 5);
}

#[tokio::test]
async fn copying_under_the_cap_should_report_no_tasks_left_out() {
    let (_dir, fx) = fixture();

    // Put one task in the source
    fx.db
        .create_task(&fx.todo, None, "Only one", 1, None)
        .expect("task");
    let body = json!({"name": "Copy", "copy_board_id": fx.board_id, "copy_tasks": true});
    let (status, made) = create(&fx, body).await;

    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["tasks_left_out"], 0);
}

#[tokio::test]
async fn copying_without_tasks_should_report_no_tasks_left_out() {
    let (_dir, fx) = fixture();

    // Fill the source past the cap
    for n in 0..BOARD_COPY_TASK_CAP + 5 {
        fx.db
            .create_task(&fx.todo, None, &format!("Task {n}"), 1, None)
            .expect("task");
    }
    let (status, made) = create(&fx, json!({"name": "Copy", "copy_board_id": fx.board_id})).await;

    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["tasks_left_out"], 0);
}

#[tokio::test]
async fn creating_a_simple_board_should_report_no_tasks_left_out() {
    let (_dir, fx) = fixture();
    let (status, made) = create(&fx, json!({"name": "Plain"})).await;

    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["tasks_left_out"], 0);
}

#[tokio::test]
async fn copying_tasks_should_place_each_in_its_column() {
    let (_dir, fx) = fixture();
    fx.db
        .create_task(&fx.doing, None, "Under way", 1, None)
        .expect("task");
    let id = copy(&fx, json!({"copy_tasks": true})).await;

    let columns = fx.db.list_columns(&id).expect("columns");
    let tasks = tasks_of(&fx, &id);
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].column_id, columns[1].id);
}

#[tokio::test]
async fn copied_clearing_column_should_free_blocked_cards() {
    let (_dir, fx) = fixture();

    // Flag the Doing column and seed two cards
    let clearing = ColumnPatch {
        clears_blockers: Some(true),
        ..ColumnPatch::default()
    };
    assert!(fx.db.update_column(&fx.doing, &clearing).expect("flag"));
    for name in ["Blocker", "Held"] {
        fx.db
            .create_task(&fx.todo, None, name, 1, None)
            .expect("task");
    }
    let id = copy(&fx, json!({"copy_tasks": true})).await;

    // Pair the copied cards
    let tasks = tasks_of(&fx, &id);
    let id_of = |name: &str| {
        tasks
            .iter()
            .find(|task| task.name == name)
            .expect("copied task")
            .id
            .clone()
    };
    let (blocker, held) = (id_of("Blocker"), id_of("Held"));
    let link = json!({"kind": "blocked_by", "target_id": blocker});
    let (status, made) = send(&fx, "POST", &format!("/api/tasks/{held}/links"), link).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let blocked = || async {
        let (_, detail) = send(&fx, "GET", &format!("/api/tasks/{held}"), json!({})).await;
        detail["blocked"].as_bool().expect("blocked")
    };
    assert!(blocked().await, "the blocker is still open");

    // Move the blocker into the copy's clearing column
    let clearing_copy = &fx.db.list_columns(&id).expect("columns")[1].id;
    let body = json!({"column_id": clearing_copy, "position": 0});
    let (status, moved) = send(&fx, "POST", &format!("/api/tasks/{blocker}/move"), body).await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert!(!blocked().await, "the clearing column frees the card");
}

#[tokio::test]
async fn copying_should_refuse_bad_requests() {
    let (_dir, fx) = fixture();
    let held = fx.db.owner_boards(&fx.owner).expect("boards").len();
    let cases = [
        (
            json!({"name": "A", "copy_board_id": fx.board_id, "template_id": "x"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"name": "B", "copy_tasks": true}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"name": "D", "copy_board_id": "missing"}),
            StatusCode::NOT_FOUND,
        ),
    ];
    for (body, expected) in cases {
        let (status, answer) = create(&fx, body.clone()).await;
        assert_eq!(status, expected, "{body}: {answer}");
    }
    assert_eq!(fx.db.owner_boards(&fx.owner).expect("boards").len(), held);
}

async fn set_default(fx: &Fixture, body: Value) -> (StatusCode, Value) {
    let uri = format!("/api/boards/{}/config", fx.board_id);
    send(fx, "PUT", &uri, body).await
}

async fn add_task(fx: &Fixture, extra: Value) -> TaskRow {
    let mut body = json!({"column_id": fx.todo, "name": "Fresh"});
    body.as_object_mut()
        .expect("object")
        .extend(extra.as_object().expect("object").clone());
    let (status, made) = send(fx, "POST", "/api/tasks", body).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let id = made["id"].as_str().expect("id");
    fx.db.task(id).expect("read").expect("task")
}

#[tokio::test]
async fn a_board_config_should_offer_no_default_member() {
    let (_dir, fx) = fixture();
    let (status, config) = set_default(&fx, json!({"default_member": "creator"})).await;
    assert_eq!(status, StatusCode::OK, "{config}");
    assert!(config.get("default_member").is_none(), "{config}");

    let task = add_task(&fx, json!({})).await;
    assert!(task.owner.is_none(), "{task:?}");
}

async fn watch(fx: &Fixture, column: &str, watched: bool) -> StatusCode {
    let uri = format!("/api/columns/{column}");
    send(fx, "PATCH", &uri, json!({"watched": watched})).await.0
}

async fn watched_flags(fx: &Fixture) -> Vec<(String, bool)> {
    let uri = format!("/api/boards/{}/columns", fx.board_id);
    let (status, columns) = send(fx, "GET", &uri, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{columns}");
    columns
        .as_array()
        .expect("columns")
        .iter()
        .map(|column| {
            (
                column["name"].as_str().expect("name").to_string(),
                column["watched"].as_bool().expect("watched"),
            )
        })
        .collect()
}

#[tokio::test]
async fn board_columns_should_report_limit_unit() {
    let (_dir, fx) = fixture();
    fx.db
        .set_column_config(&fx.doing, r#"{"wip_limit_type":"hours"}"#)
        .expect("config");
    let columns_uri = format!("/api/boards/{}/columns", fx.board_id);
    let detail_uri = format!("/api/boards/{}", fx.board_id);

    let (status, columns) = send(&fx, "GET", &columns_uri, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{columns}");
    assert_eq!(columns[0]["name"], TEST_TODO_COLUMN);
    assert_eq!(columns[0]["limit_unit"], "count");
    assert_eq!(columns[1]["name"], TEST_DOING_COLUMN);
    assert_eq!(columns[1]["limit_unit"], "hours");

    let (status, detail) = send(&fx, "GET", &detail_uri, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["columns"][0]["limit_unit"], "count");
    assert_eq!(detail["columns"][1]["limit_unit"], "hours");
}

#[tokio::test]
async fn watching_a_column_should_show_in_the_api_until_it_is_unwatched() {
    let (_dir, fx) = fixture();
    assert_eq!(
        watched_flags(&fx).await[0],
        (TEST_TODO_COLUMN.to_string(), false)
    );

    assert_eq!(watch(&fx, &fx.todo, true).await, StatusCode::OK);
    assert_eq!(
        watched_flags(&fx).await,
        [
            (TEST_TODO_COLUMN.to_string(), true),
            (TEST_DOING_COLUMN.to_string(), false)
        ]
    );

    assert_eq!(watch(&fx, &fx.todo, true).await, StatusCode::OK);
    let column = fx.db.list_columns(&fx.board_id).expect("columns").remove(0);
    assert_eq!(column.watchers, [fx.owner.as_str()]);

    assert_eq!(watch(&fx, &fx.todo, false).await, StatusCode::OK);
    assert_eq!(
        watched_flags(&fx).await[0],
        (TEST_TODO_COLUMN.to_string(), false)
    );
}

#[tokio::test]
async fn a_watch_should_belong_to_its_account_alone() {
    let (_dir, fx) = fixture();
    fx.db
        .update_column(
            &fx.todo,
            &ColumnPatch {
                watch: Some(ColumnWatch {
                    account: "someone-else",
                    watched: true,
                }),
                ..Default::default()
            },
        )
        .expect("watch");

    assert_eq!(
        watched_flags(&fx).await[0],
        (TEST_TODO_COLUMN.to_string(), false)
    );
    assert_eq!(watch(&fx, &fx.todo, true).await, StatusCode::OK);
    assert_eq!(watch(&fx, &fx.todo, false).await, StatusCode::OK);
    let column = fx.db.list_columns(&fx.board_id).expect("columns").remove(0);
    assert_eq!(column.watchers, ["someone-else"]);
}

#[tokio::test]
async fn a_copied_board_should_not_inherit_column_watches() {
    let (_dir, fx) = fixture();
    watch(&fx, &fx.todo, true).await;
    let id = copy(&fx, json!({})).await;

    let columns = fx.db.list_columns(&id).expect("columns");
    assert!(columns.iter().all(|column| column.watchers.is_empty()));
}

#[tokio::test]
async fn task_create_should_ignore_member_ids() {
    let (_dir, fx) = fixture();
    let body = json!({"column_id": fx.todo, "name": "Fresh", "member_ids": ["stranger"]});
    let (status, made) = send(&fx, "POST", "/api/tasks", body).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert!(made.get("member_ids").is_none(), "{made}");
    let stored = fx
        .db
        .task(made["id"].as_str().expect("id"))
        .expect("read")
        .expect("task");
    assert_eq!(stored.name, "Fresh");
    assert!(stored.owner.is_none(), "{stored:?}");
}

fn member_fixture(fx: &Fixture, handle: &str) -> Fixture {
    let account = fx.db.create_user(handle).expect("member");
    fx.db
        .set_board_member(&fx.board_id, handle, BoardRole::Member)
        .expect("join");
    let session = fx.db.create_session(&account, "").expect("session");
    Fixture {
        app: fx.app.clone(),
        db: fx.db.clone(),
        owner: account,
        cookie: format!("session={session}"),
        board_id: fx.board_id.clone(),
        todo: fx.todo.clone(),
        doing: fx.doing.clone(),
    }
}

#[tokio::test]
async fn two_members_of_a_shared_board_should_watch_the_same_column_apart() {
    let (_dir, fx) = fixture();
    let bob = member_fixture(&fx, "bob");
    let carol = member_fixture(&fx, "carol");

    assert_eq!(watch(&bob, &fx.todo, true).await, StatusCode::OK);
    assert_eq!(watch(&carol, &fx.todo, true).await, StatusCode::OK);
    assert_eq!(
        watched_flags(&bob).await[0],
        (TEST_TODO_COLUMN.to_string(), true)
    );
    assert_eq!(
        watched_flags(&carol).await[0],
        (TEST_TODO_COLUMN.to_string(), true)
    );
    assert_eq!(
        watched_flags(&fx).await[0],
        (TEST_TODO_COLUMN.to_string(), false)
    );

    assert_eq!(watch(&bob, &fx.todo, false).await, StatusCode::OK);
    assert_eq!(
        watched_flags(&bob).await[0],
        (TEST_TODO_COLUMN.to_string(), false)
    );
    assert_eq!(
        watched_flags(&carol).await[0],
        (TEST_TODO_COLUMN.to_string(), true)
    );
    let column = fx.db.list_columns(&fx.board_id).expect("columns").remove(0);
    assert_eq!(column.watchers, [carol.owner.as_str()]);
}

#[tokio::test]
async fn export_data_should_list_only_the_accounts_on_the_board() {
    let (_dir, fx) = fixture();
    let carol = member_fixture(&fx, "carol");
    let bob = member_fixture(&fx, "bob");
    fx.db.create_user("dave").expect("outsider");
    let uri = format!("/api/boards/{}/export-data", fx.board_id);

    for reader in [&fx, &bob, &carol] {
        let (status, data) = send(reader, "GET", &uri, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{data}");
        let names: Vec<&str> = data["users"]
            .as_array()
            .expect("users")
            .iter()
            .map(|user| user["username"].as_str().expect("username"))
            .collect();
        assert_eq!(names, ["admin", "bob", "carol"], "{data}");
    }
}

#[tokio::test]
async fn config_put_should_rename_the_board_and_return_the_new_name() {
    let (_dir, fx) = fixture();
    let uri = format!("/api/boards/{}/config", fx.board_id);
    let (status, view) = send(&fx, "PUT", &uri, json!({"name": "  Renamed  "})).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["name"], "Renamed");
    let stored = fx.db.board(&fx.board_id).expect("read").expect("board");
    assert_eq!(stored.name, "Renamed");
    let (_, again) = send(&fx, "PUT", &uri, json!({"legend_visible": true})).await;
    assert_eq!(again["name"], "Renamed");
}

#[tokio::test]
async fn config_put_should_refuse_a_blank_or_long_name() {
    let (_dir, fx) = fixture();
    let uri = format!("/api/boards/{}/config", fx.board_id);
    for name in ["   ".to_string(), "x".repeat(101)] {
        let (status, body) = send(&fx, "PUT", &uri, json!({"name": name, "archived": true})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body.to_string().contains("name"), "{body}");
    }
    let stored = fx.db.board(&fx.board_id).expect("read").expect("board");
    assert_eq!(stored.name, "Source");
    assert!(!stored.config_bool("archived"));
}

#[tokio::test]
async fn the_board_settings_form_post_should_answer_405() {
    let (_dir, fx) = fixture();
    let uri = format!("/b/{}/settings", fx.board_id);
    let (status, _) = send(&fx, "POST", &uri, json!({"name": "Renamed"})).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn archived_boards_should_render_the_empty_line_hidden_while_rows_exist() {
    let (_dir, fx) = fixture();
    let table = "id=\"archived-table\"";
    let empty = "id=\"archived-empty\"";

    // No archived board hides the table and shows the empty line
    let (status, none) = send(&fx, "GET", "/boards/archived", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{none}");
    let none = none.as_str().expect("html");
    assert_eq!(none.matches(table).count(), 1, "{none}");
    assert_eq!(none.matches(empty).count(), 1, "{none}");
    assert!(none.contains(&format!("{table} hidden")), "{none}");
    assert!(!none.contains(&format!("{empty} hidden")), "{none}");

    // An archived board shows the table and hides the empty line
    let uri = format!("/api/boards/{}/config", fx.board_id);
    let (status, archived) = send(&fx, "PUT", &uri, json!({"archived": true})).await;
    assert_eq!(status, StatusCode::OK, "{archived}");
    let (status, rows) = send(&fx, "GET", "/boards/archived", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{rows}");
    let rows = rows.as_str().expect("html");
    assert_eq!(rows.matches(table).count(), 1, "{rows}");
    assert_eq!(rows.matches(empty).count(), 1, "{rows}");
    assert!(!rows.contains(&format!("{table} hidden")), "{rows}");
    assert!(rows.contains(&format!("{empty} hidden")), "{rows}");
}

#[tokio::test]
async fn new_board_page_should_give_the_checked_simple_radio_its_id() {
    let (_dir, fx) = fixture();
    let (status, page) = send(&fx, "GET", "/boards/new", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let page = page.as_str().expect("html");
    let simple =
        "<input type=\"radio\" name=\"template_id\" value=\"\" id=\"nb-simple-radio\" checked>";
    assert_eq!(page.matches(simple).count(), 1, "{page}");
    assert_eq!(page.matches("id=\"nb-simple-radio\"").count(), 1, "{page}");
}

#[tokio::test]
async fn list_templates_should_report_category_and_columns() {
    let (_dir, fx) = fixture();
    let (status, listed) = send(&fx, "GET", "/api/templates", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let kanban = listed
        .as_array()
        .expect("list")
        .iter()
        .find(|item| item["name"] == Db::KANBAN_BASICS_TEMPLATE_NAME)
        .expect("kanban basics");
    assert_eq!(kanban["category"], Category::General.label());
    assert_eq!(kanban["columns"], json!(["To-do", "In progress", "Done"]));

    let saved = fx
        .db
        .save_board_as_template(&fx.owner, &fx.board_id, "Starter", "")
        .expect("save")
        .expect("board");
    let (status, listed) = send(&fx, "GET", "/api/templates", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let entry = listed
        .as_array()
        .expect("list")
        .iter()
        .find(|item| item["id"] == saved.as_str())
        .expect("saved template");
    assert_eq!(entry["category"], YOUR_BOARDS);
    assert_eq!(entry["columns"], json!([]));
}

#[test]
fn category_of_should_return_none_for_a_template_the_account_saved() {
    assert_eq!(category_of("Starter"), None);
}

#[test]
fn category_of_should_return_the_category_of_a_built_in_template() {
    assert_eq!(
        category_of(Db::KANBAN_BASICS_TEMPLATE_NAME),
        Some(Category::General)
    );
    assert_eq!(
        category_of(Db::BUILTIN_TEMPLATE_NAME),
        Some(Category::PersonalProductivity)
    );
    for layout in &LAYOUTS {
        assert_eq!(
            category_of(layout.name),
            Some(layout.category),
            "{}",
            layout.name
        );
    }
}
