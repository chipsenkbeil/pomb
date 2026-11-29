use axum::http::StatusCode;
use serde_json::{Value, json};

use super::test_support::{Fixture, Reply, TEST_TODO_COLUMN, call_bearer};
use crate::models::AuthScope;

fn provision_token(fx: &Fixture) -> String {
    fx.token_of(AuthScope::Provision)
}

async fn put_mode(fx: &Fixture, token: &str, board: &str, mode: &str) -> Reply {
    call_bearer(
        &fx.app,
        token,
        "PUT",
        &format!("/api/boards/{board}/limit-mode"),
        Some(json!({"limit_mode": mode})),
    )
    .await
}

async fn detail_mode(fx: &Fixture, board: &str) -> Value {
    let detail = fx.send("GET", &format!("/api/boards/{board}"), None).await;
    assert_eq!(detail.status, StatusCode::OK, "{}", detail.body);
    detail.body["limit_mode"].clone()
}

#[tokio::test]
async fn limit_mode_route_should_let_columns_edit_set_refuse() {
    let fx = Fixture::new();
    let (board, _) = fx.board("Work", &[TEST_TODO_COLUMN]);
    let lead = provision_token(&fx);

    let set = put_mode(&fx, &lead, &board, "refuse").await;

    assert_eq!(set.status, StatusCode::OK, "{}", set.body);
    assert_eq!(set.body["limit_mode"], "refuse");
    assert_eq!(detail_mode(&fx, &board).await, "refuse");
}

#[tokio::test]
async fn limit_mode_route_should_refuse_warn_without_boards_configure() {
    let fx = Fixture::new();
    let (board, _) = fx.board("Work", &[TEST_TODO_COLUMN]);
    let lead = provision_token(&fx);
    let set = put_mode(&fx, &lead, &board, "refuse").await;
    assert_eq!(set.status, StatusCode::OK, "{}", set.body);

    let refused = put_mode(&fx, &lead, &board, "warn").await;

    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert_eq!(refused.body["code"], "permission_denied");
    assert_eq!(refused.body["permission"], "boards.configure");
    assert_eq!(detail_mode(&fx, &board).await, "refuse");
}

#[tokio::test]
async fn limit_mode_route_should_let_boards_configure_set_warn() {
    let fx = Fixture::new();
    let (board, _) = fx.board("Work", &[TEST_TODO_COLUMN]);
    let set = put_mode(&fx, fx.token(), &board, "refuse").await;
    assert_eq!(set.status, StatusCode::OK, "{}", set.body);

    let warned = put_mode(&fx, fx.token(), &board, "warn").await;

    assert_eq!(warned.status, StatusCode::OK, "{}", warned.body);
    assert_eq!(warned.body["limit_mode"], "warn");
    assert_eq!(detail_mode(&fx, &board).await, "warn");
}

#[tokio::test]
async fn limit_mode_route_should_refuse_a_token_without_columns_edit() {
    let fx = Fixture::new();
    let (board, _) = fx.board("Work", &[TEST_TODO_COLUMN]);
    let reader = fx.token_of(AuthScope::Read);

    for mode in ["refuse", "warn"] {
        let refused = put_mode(&fx, &reader, &board, mode).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{mode}");
        assert_eq!(refused.body["permission"], "columns.edit", "{mode}");
    }
    assert_eq!(detail_mode(&fx, &board).await, "warn");
}

#[tokio::test]
async fn limit_mode_route_should_refuse_an_unknown_mode() {
    let fx = Fixture::new();
    let (board, _) = fx.board("Work", &[TEST_TODO_COLUMN]);

    let refused = put_mode(&fx, fx.token(), &board, "strict").await;

    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(detail_mode(&fx, &board).await, "warn");
}
