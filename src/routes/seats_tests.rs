use axum::http::StatusCode;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::router;
use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{
    TEST_BODY_4_MIB_BYTES, TEST_TODO_COLUMN, call_bearer, held_disk, unique_token_name,
};
use crate::AppState;
use crate::auth::new_api_token_record;
use crate::db::Db;
use crate::db::support::{with_disk, with_limits};
use crate::models::{AccountId, AuthScope, Seat, SeatSlot};
use crate::permissions::{Permission, STANDARD_ROLES, StandardKey};

struct Fixture {
    db: Db,
    user_id: AccountId,
    app: axum::Router,
    cookie: String,
    board_id: String,
    column_id: String,
}

fn fixture() -> (tempfile::TempDir, Fixture) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("seats.redb");
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    let user_id = db.create_user("admin").expect("create user");
    let session = db.create_session(&user_id, "").expect("session");
    let board_id = db.create_board(&user_id, "Seats").expect("board");
    let column_id = db
        .create_column(&board_id, TEST_TODO_COLUMN, None)
        .expect("column");
    let app = router(with_limits(
        with_disk(
            AppState::new(db.clone(), None, passkey_mode()),
            held_disk(&db),
        ),
        unthrottled_limits(),
    ));
    let fixture = Fixture {
        db,
        user_id,
        app,
        cookie: format!("session={session}"),
        board_id,
        column_id,
    };
    (dir, fixture)
}

async fn call(fx: &Fixture, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let mut builder = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("accept", "application/json")
        .header("cookie", &fx.cookie);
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

fn slot(name: &str, role: &str) -> SeatSlot {
    SeatSlot {
        name: name.to_string(),
        role: role.to_string(),
    }
}

fn seats_of(fx: &Fixture, task_id: &str) -> Vec<Seat> {
    fx.db
        .account(&fx.user_id)
        .task(task_id)
        .expect("read")
        .expect("task")
        .row()
        .seats
        .clone()
}

fn names(seats: &[Seat]) -> Vec<&str> {
    seats.iter().map(|seat| seat.name.as_str()).collect()
}

#[tokio::test]
async fn seat_config_should_round_trip_per_board() {
    let (_dir, fx) = fixture();
    let other = fx.db.create_board(&fx.user_id, "Other").expect("board");
    let uri = format!("/api/boards/{}/seats", fx.board_id);
    let (status, body) = call(
        &fx,
        "PUT",
        &uri,
        Some(json!({"seats": [
            {"name": " code ", "role": "reviewer"},
            {"name": "verify", "role": "verifier"},
        ]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let expected = json!({"seats": [
        {"name": "code", "role": "reviewer"},
        {"name": "verify", "role": "verifier"},
    ]});
    assert_eq!(body, expected);
    let (status, body) = call(&fx, "GET", &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, expected);
    let (status, body) = call(&fx, "GET", &format!("/api/boards/{other}/seats"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"seats": []}));
    let stored = fx
        .db
        .account(&fx.user_id)
        .board(&fx.board_id)
        .expect("read")
        .expect("board")
        .row()
        .seats
        .clone();
    assert_eq!(
        stored,
        vec![slot("code", "reviewer"), slot("verify", "verifier")]
    );
}

#[tokio::test]
async fn new_card_should_copy_the_board_seats() {
    let (_dir, fx) = fixture();
    let plain = fx
        .db
        .create_task(&fx.column_id, None, "Plain", 1, None)
        .expect("task");
    assert!(seats_of(&fx, &plain).is_empty());
    let (status, body) = call(
        &fx,
        "PUT",
        &format!("/api/boards/{}/seats", fx.board_id),
        Some(json!({"seats": [
            {"name": "code", "role": "reviewer"},
            {"name": "verify", "role": "verifier"},
        ]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let seated = fx
        .db
        .create_task(&fx.column_id, None, "Seated", 1, None)
        .expect("task");
    assert_eq!(names(&seats_of(&fx, &seated)), ["code", "verify"]);
    assert!(seats_of(&fx, &plain).is_empty());
}

#[tokio::test]
async fn card_should_add_and_drop_a_seat() {
    let (_dir, fx) = fixture();
    let first = fx
        .db
        .create_task(&fx.column_id, None, "First", 1, None)
        .expect("task");
    let second = fx
        .db
        .create_task(&fx.column_id, None, "Second", 1, None)
        .expect("task");
    let uri = format!("/api/tasks/{first}/seats");
    let (status, body) = call(
        &fx,
        "POST",
        &uri,
        Some(json!({"name": "security", "role": "reviewer"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body[0]["name"], "security");
    assert_eq!(body[0]["role"], "reviewer");
    assert_eq!(body[0]["holder"], Value::Null);
    assert_eq!(names(&seats_of(&fx, &first)), ["security"]);
    assert!(seats_of(&fx, &second).is_empty());
    let board = fx
        .db
        .account(&fx.user_id)
        .board(&fx.board_id)
        .expect("read")
        .expect("board");
    assert!(board.row().seats.is_empty());
    let (status, body) = call(
        &fx,
        "POST",
        &uri,
        Some(json!({"name": "Security", "role": "reviewer"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = call(&fx, "DELETE", &format!("{uri}?name=nobody"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = call(&fx, "DELETE", &format!("{uri}?name=security"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!([]));
    assert!(seats_of(&fx, &first).is_empty());
    assert!(seats_of(&fx, &second).is_empty());
}

#[tokio::test]
async fn seat_with_unknown_role_should_be_refused() {
    let (_dir, fx) = fixture();
    let task = fx
        .db
        .create_task(&fx.column_id, None, "Task", 1, None)
        .expect("task");
    let (status, body) = call(
        &fx,
        "PUT",
        &format!("/api/boards/{}/seats", fx.board_id),
        Some(json!({"seats": [{"name": "code", "role": "wizard"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = call(
        &fx,
        "POST",
        &format!("/api/tasks/{task}/seats"),
        Some(json!({"name": "code", "role": "wizard"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(seats_of(&fx, &task).is_empty());
    let board = fx
        .db
        .account(&fx.user_id)
        .board(&fx.board_id)
        .expect("read")
        .expect("board");
    assert!(board.row().seats.is_empty());
}

#[tokio::test]
async fn task_detail_should_list_the_card_seats() {
    let (_dir, fx) = fixture();
    let (status, body) = call(
        &fx,
        "PUT",
        &format!("/api/boards/{}/seats", fx.board_id),
        Some(json!({"seats": [
            {"name": "code", "role": "reviewer"},
            {"name": "verify", "role": "verifier"},
        ]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let task = fx
        .db
        .create_task(&fx.column_id, None, "Detail", 1, None)
        .expect("task");
    let (status, body) = call(&fx, "GET", &format!("/api/tasks/{task}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let seats = body["seats"].as_array().expect("seats array");
    assert_eq!(seats.len(), 2, "{body}");
    for (seat, (name, role)) in seats
        .iter()
        .zip([("code", "reviewer"), ("verify", "verifier")])
    {
        assert_eq!(seat["name"], name);
        assert_eq!(seat["role"], role);
        assert!(seat["holder"].is_null(), "{seat}");
        assert!(seat["lease_expires_at"].is_null(), "{seat}");
        assert!(seat["verdict"].is_null(), "{seat}");
        assert!(seat["revision"].is_null(), "{seat}");
    }
}

#[must_use]
fn role_name(key: StandardKey) -> &'static str {
    STANDARD_ROLES
        .iter()
        .find(|role| role.key == key)
        .expect("standard role")
        .name
}

async fn settings_page(fx: &Fixture) -> String {
    let uri = format!("/b/{}/settings/task-settings", fx.board_id);
    let (status, body) = call(fx, "GET", &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body.as_str().expect("html").to_string()
}

#[tokio::test]
async fn board_settings_should_list_the_review_seats() {
    let (_dir, fx) = fixture();
    let html = settings_page(&fx).await;
    assert!(html.contains("id=\"seat-add\""), "{html}");
    assert!(html.contains("No seats."), "{html}");
    fx.db
        .set_board_seats(
            &fx.board_id,
            vec![
                slot("code", role_name(StandardKey::Reviewer)),
                slot("verify", role_name(StandardKey::Verifier)),
                slot("a\"<b>&", role_name(StandardKey::Reviewer)),
            ],
        )
        .expect("seats");
    let html = settings_page(&fx).await;
    for (name, role) in [
        ("code", role_name(StandardKey::Reviewer)),
        ("verify", role_name(StandardKey::Verifier)),
    ] {
        assert!(
            html.contains(&format!("data-seat-name=\"{name}\"")),
            "{name}: {html}"
        );
        assert!(
            html.contains(&format!("data-seat-role=\"{role}\"")),
            "{role}: {html}"
        );
    }
    assert!(!html.contains("a\"<b>"), "{html}");
    assert!(
        html.contains("existing cards keep the seats they hold"),
        "{html}"
    );
}

fn restricted_token(fx: &Fixture, held: &[Permission]) -> String {
    let (mut record, raw) = new_api_token_record(
        &fx.user_id,
        &unique_token_name(&fx.db, &fx.user_id, "seats"),
        AuthScope::Read,
        None,
    );
    record.permissions = Permission::with_required(&held.iter().copied().collect());
    fx.db.create_api_token(&record).expect("token");
    raw
}

async fn settings_page_as(fx: &Fixture, token: &str) -> String {
    let uri = format!("/b/{}/settings/task-settings", fx.board_id);
    let reply = call_bearer(&fx.app, token, "GET", &uri, None).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    reply.body.as_str().expect("html").to_string()
}

#[tokio::test]
async fn board_settings_should_hide_the_review_seats_without_boards_configure() {
    let (_dir, fx) = fixture();
    let token = restricted_token(&fx, &[Permission::BoardsRead]);
    let html = settings_page_as(&fx, &token).await;
    assert!(!html.contains("id=\"review-seats\""), "{html}");
}

#[tokio::test]
async fn board_settings_should_disable_seat_removal_without_seats_manage() {
    let (_dir, fx) = fixture();
    fx.db
        .set_board_seats(
            &fx.board_id,
            vec![slot("code", role_name(StandardKey::Reviewer))],
        )
        .expect("seats");
    let configure = restricted_token(&fx, &[Permission::BoardsRead, Permission::BoardsConfigure]);
    let html = settings_page_as(&fx, &configure).await;
    assert!(html.contains("id=\"review-seats\""), "{html}");
    assert!(html.contains("seat-remove\" disabled"), "{html}");
    let manage = restricted_token(
        &fx,
        &[
            Permission::BoardsRead,
            Permission::BoardsConfigure,
            Permission::SeatsManage,
        ],
    );
    let html = settings_page_as(&fx, &manage).await;
    assert!(html.contains("seat-remove\">Remove"), "{html}");
}

#[tokio::test]
async fn board_settings_seat_add_should_reach_new_cards() {
    let (_dir, fx) = fixture();
    let uri = format!("/api/boards/{}/seats", fx.board_id);
    let reviewer = role_name(StandardKey::Reviewer);
    let (status, body) = call(
        &fx,
        "PUT",
        &uri,
        Some(json!({"seats": [{"name": "code", "role": reviewer}]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let before = fx
        .db
        .create_task(&fx.column_id, None, "Before", 1, None)
        .expect("task");
    let (status, body) = call(
        &fx,
        "PUT",
        &uri,
        Some(json!({"seats": [
            {"name": "code", "role": reviewer},
            {"name": "test", "role": reviewer},
        ]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = fx
        .db
        .create_task(&fx.column_id, None, "After", 1, None)
        .expect("task");
    assert_eq!(names(&seats_of(&fx, &after)), ["code", "test"]);
    assert_eq!(names(&seats_of(&fx, &before)), ["code"]);
    let html = settings_page(&fx).await;
    assert!(html.contains("data-seat-name=\"test\""), "{html}");
}
