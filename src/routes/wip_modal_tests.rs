use axum::http::StatusCode;
use serde_json::json;

use super::test_support::{
    Fixture, TEST_DOING_COLUMN, TEST_TODO_COLUMN, attribute, header_chunk, refuse_over_limits,
};
use crate::models::{Actor, LinkKind};

#[tokio::test]
async fn bulk_move_should_pass_a_wip_limit_only_when_forced() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
    refuse_over_limits(&fx.db, &board);
    fx.db.set_column_wip(&columns[1], Some(1)).expect("limit");
    fx.task(&columns[1], "d").await;
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;

    let body = json!({"task_ids": [a, b], "action": "move", "column_id": columns[1]});
    let refused = fx.bulk(&board, body).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(fx.cell(&board, &columns[1]), ["d"]);

    let body =
        json!({"task_ids": [a, b], "action": "move", "column_id": columns[1], "force": true});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(fx.cell(&board, &columns[1]), ["d", "a", "b"]);
}

#[tokio::test]
async fn modal_of_a_task_with_no_content_should_be_bare() {
    let fx = Fixture::new();
    let (_, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let id = fx.task(&columns[0], "empty").await;

    let reply = fx
        .send("GET", &format!("/api/tasks/{id}/modal"), None)
        .await;

    assert_eq!(reply.status, StatusCode::OK);
    let html = reply.body.as_str().expect("html");
    assert!(html.contains(" tm-bare\""), "{html}");
}

#[tokio::test]
async fn modal_of_a_task_with_a_label_should_not_be_bare() {
    let fx = Fixture::new();
    let (_, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let id = fx.task(&columns[0], "labelled").await;
    let patch = fx
        .send(
            "PATCH",
            &format!("/api/tasks/{id}"),
            Some(json!({"labels": ["ui"]})),
        )
        .await;
    assert_eq!(patch.status, StatusCode::OK, "{}", patch.body);

    let reply = fx
        .send("GET", &format!("/api/tasks/{id}/modal"), None)
        .await;

    assert_eq!(reply.status, StatusCode::OK);
    let html = reply.body.as_str().expect("html");
    assert!(!html.contains(" tm-bare\""), "{html}");
}

#[tokio::test]
async fn estimated_hours_limit_should_refuse_a_move_past_the_hours_and_show_in_the_header() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
    refuse_over_limits(&fx.db, &board);
    let limit = json!({"wip_limit": 3, "config_json": "{\"wip_limit_type\":\"hours\"}"});
    let reply = fx
        .send(
            "PATCH",
            &format!("/api/columns/{}", columns[1]),
            Some(limit),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let sized = |name: &'static str, hours: f64, column: String| {
        let fx = &fx;
        async move {
            let id = fx.task(&column, name).await;
            let body = json!({"estimate_hours": hours});
            let patch = fx
                .send("PATCH", &format!("/api/tasks/{id}"), Some(body))
                .await;
            assert_eq!(patch.status, StatusCode::OK, "{}", patch.body);
            id
        }
    };
    sized("held", 2.0, columns[1].clone()).await;
    let small = sized("small", 1.0, columns[0].clone()).await;
    let big = sized("big", 1.5, columns[0].clone()).await;
    let to_doing = json!({"column_id": columns[1], "position": 0});

    let refused = fx
        .send(
            "POST",
            &format!("/api/tasks/{big}/move"),
            Some(to_doing.clone()),
        )
        .await;
    let fits = fx
        .send("POST", &format!("/api/tasks/{small}/move"), Some(to_doing))
        .await;

    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(fits.status, StatusCode::OK, "{}", fits.body);
    let page = fx.send("GET", &format!("/b/{board}"), None).await;
    let html = page.body.as_str().expect("html");
    assert!(html.contains(">3h / 3h<"), "{html}");
}

async fn estimate_in_points(fx: &Fixture, board: &str, on: bool) {
    let body = json!({"estimate_in_points": on});
    let reply = fx
        .send("PUT", &format!("/api/boards/{board}/config"), Some(body))
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
}

async fn sized_task(fx: &Fixture, column: &str, name: &str, hours: f64) -> String {
    let id = fx.task(column, name).await;
    let body = json!({"estimate_hours": hours, "points": 3.0});
    let patch = fx
        .send("PATCH", &format!("/api/tasks/{id}"), Some(body))
        .await;
    assert_eq!(patch.status, StatusCode::OK, "{}", patch.body);
    id
}

async fn hours_limited_board(fx: &Fixture, limit: i64) -> (String, Vec<String>) {
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
    let body = json!({"wip_limit": limit, "config_json": "{\"wip_limit_type\":\"hours\"}"});
    let reply = fx
        .send("PATCH", &format!("/api/columns/{}", columns[1]), Some(body))
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    (board, columns)
}

async fn board_html(fx: &Fixture, board: &str) -> String {
    let page = fx.send("GET", &format!("/b/{board}"), None).await;
    page.body.as_str().expect("html").to_string()
}

#[tokio::test]
async fn points_board_should_show_no_hours_limit_in_the_header() {
    let fx = Fixture::new();
    let (board, columns) = hours_limited_board(&fx, 1).await;
    sized_task(&fx, &columns[1], "held", 2.0).await;
    let hours_html = board_html(&fx, &board).await;
    assert!(hours_html.contains(">2h / 1h<"), "{hours_html}");
    assert!(hours_html.contains("columnHeader--limitWarning"));

    estimate_in_points(&fx, &board, true).await;
    let html = board_html(&fx, &board).await;

    assert!(!html.contains("2h / 1h"), "{html}");
    assert!(!html.contains("columnHeader--limitWarning"), "{html}");
    let head = header_chunk(&html, &columns[1]);
    assert_eq!(attribute(head, "data-wip-limit"), "", "{head}");
    assert_eq!(attribute(head, "data-wip-unit"), "count", "{head}");
}

#[tokio::test]
async fn points_board_should_not_refuse_a_move_on_an_hours_limit() {
    let fx = Fixture::new();
    let (board, columns) = hours_limited_board(&fx, 3).await;
    refuse_over_limits(&fx.db, &board);
    sized_task(&fx, &columns[1], "held", 2.0).await;
    let big = sized_task(&fx, &columns[0], "big", 2.0).await;
    let to_doing = json!({"column_id": columns[1], "position": 0});
    let path = format!("/api/tasks/{big}/move");

    let refused = fx.send("POST", &path, Some(to_doing.clone())).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);

    estimate_in_points(&fx, &board, true).await;
    let moved = fx.send("POST", &path, Some(to_doing)).await;

    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    assert!(fx.cell(&board, &columns[1]).contains(&"big".to_string()));
}

#[tokio::test]
async fn points_board_should_restore_the_hours_limit_when_switched_back() {
    let fx = Fixture::new();
    let (board, columns) = hours_limited_board(&fx, 3).await;
    refuse_over_limits(&fx.db, &board);
    sized_task(&fx, &columns[1], "held", 2.0).await;
    let big = sized_task(&fx, &columns[0], "big", 2.0).await;
    estimate_in_points(&fx, &board, true).await;
    estimate_in_points(&fx, &board, false).await;

    let html = board_html(&fx, &board).await;
    let refused = fx
        .send(
            "POST",
            &format!("/api/tasks/{big}/move"),
            Some(json!({"column_id": columns[1], "position": 0})),
        )
        .await;

    assert!(html.contains(">2h / 3h<"), "{html}");
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
}

#[tokio::test]
async fn points_board_should_keep_the_stored_hours_limit_for_the_column_editor() {
    let fx = Fixture::new();
    let (board, columns) = hours_limited_board(&fx, 5).await;
    estimate_in_points(&fx, &board, true).await;

    let html = board_html(&fx, &board).await;

    let head = header_chunk(&html, &columns[1]);
    assert_eq!(attribute(head, "data-stored-wip-limit"), "5", "{head}");
    assert_eq!(attribute(head, "data-wip-limit"), "", "{head}");
    assert!(html.contains("wip_limit_type"), "{html}");
}

#[tokio::test]
async fn epic_should_move_into_a_paused_hours_limit() {
    let fx = Fixture::new();
    let (board, columns) = hours_limited_board(&fx, 3).await;

    // Give the epic an open child
    let epic = fx.epic(&columns[0], "epic").await;
    let child = fx.task(&columns[0], "child").await;
    fx.db
        .add_task_link(&child, LinkKind::Parent, &epic, None, Actor::SYSTEM, None)
        .expect("link");
    let path = format!("/api/tasks/{epic}/move");
    let to_doing = json!({"column_id": columns[1], "position": 0});

    // Refuse the move while the hours limit applies
    let refused = fx.send("POST", &path, Some(to_doing.clone())).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(
        refused.body["code"], "epic_has_open_children",
        "{}",
        refused.body
    );

    // Move after points mode pauses the limit
    estimate_in_points(&fx, &board, true).await;
    let moved = fx.send("POST", &path, Some(to_doing)).await;

    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    assert_eq!(fx.cell(&board, &columns[1]), ["epic"]);
}
