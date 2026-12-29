use axum::http::StatusCode;
use serde_json::{Value, json};

use super::IF_OWNER_FENCE;
use super::test_support::{
    Fixture, Reply, TEST_DOING_COLUMN, TEST_DONE_COLUMN, TEST_TODO_COLUMN, call,
};
use crate::db::support::set_task_due;
use crate::db::{
    BulkDeleted, BulkMove, BulkWrite, ChangeOutcome, Commit, FencedWrite, LinkEdit, LinkedChange,
    MoveOutcome, NewWebhook, WipCheck,
};
use crate::models::{
    Actor, AuthScope, EscalationTier, HistoryKind, LinkKind, NEEDS_HUMAN_LABEL, TaskRow,
    WebhookEvent, color_value_to_size,
};

#[tokio::test]
async fn bulk_move_should_keep_the_given_order_in_the_target_cell() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    fx.task(&columns[0], "b").await;
    let c = fx.task(&columns[0], "c").await;
    fx.task(&columns[1], "d").await;
    fx.task(&columns[1], "e").await;

    let body =
        json!({"task_ids": [c, a], "action": "move", "column_id": columns[1], "position": 1});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["count"], 2);
    assert_eq!(fx.cell(&board, &columns[1]), ["d", "c", "a", "e"]);
    assert_eq!(fx.cell(&board, &columns[0]), ["b"]);
}

#[tokio::test]
async fn bulk_move_should_not_count_tasks_of_the_batch_already_in_the_target_cell() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    fx.task(&columns[0], "b").await;
    let c = fx.task(&columns[0], "c").await;
    fx.task(&columns[0], "d").await;

    let body =
        json!({"task_ids": [c, a], "action": "move", "column_id": columns[0], "position": 2});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(fx.cell(&board, &columns[0]), ["b", "d", "c", "a"]);
}

#[tokio::test]
async fn bulk_move_should_give_each_task_of_a_group_drag_its_own_place_in_the_same_column() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    fx.task(&columns[0], "b").await;
    let c = fx.task(&columns[0], "c").await;
    fx.task(&columns[0], "d").await;

    let body =
        json!({"task_ids": [c, a], "action": "move", "column_id": columns[0], "position": 0});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(fx.cell(&board, &columns[0]), ["c", "a", "b", "d"]);
}

#[tokio::test]
async fn bulk_move_should_write_a_moved_event_for_each_task_that_changes_column() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[1], "b").await;

    let body = json!({"task_ids": [a, b], "action": "move", "column_id": columns[1]});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let details = |id: &str| -> Vec<String> {
        let task = fx.db.task(id).expect("read").expect("task");
        task.history
            .iter()
            .filter(|event| event.kind == HistoryKind::Moved)
            .map(|event| event.detail.clone())
            .collect()
    };
    assert_eq!(
        details(&a),
        [format!(
            "Moved from {} to {}",
            TEST_TODO_COLUMN, TEST_DOING_COLUMN
        )]
    );
    assert!(details(&b).is_empty());
}

#[tokio::test]
async fn bulk_move_should_change_nothing_when_one_task_is_on_another_board() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
    let (other_board, other) = fx.board("Ops", &["Queue"]);
    let a = fx.task(&columns[0], "a").await;
    let x = fx.task(&other[0], "x").await;

    let body = json!({"task_ids": [a, x], "action": "move", "column_id": columns[1]});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    assert_eq!(fx.cell(&board, &columns[0]), ["a"]);
    assert_eq!(fx.cell(&other_board, &other[0]), ["x"]);
}

#[tokio::test]
async fn bulk_move_should_change_nothing_when_a_task_is_missing() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
    let a = fx.task(&columns[0], "a").await;

    let body = json!({"task_ids": [a, "missing"], "action": "move", "column_id": columns[1]});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::NOT_FOUND, "{}", reply.body);
    assert_eq!(fx.cell(&board, &columns[0]), ["a"]);
}

#[tokio::test]
async fn bulk_move_should_take_tasks_to_another_board_in_order() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let (other_board, other) = fx.board("Ops", &["Queue"]);
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    fx.task(&other[0], "x").await;

    let body = json!({"task_ids": [b, a], "action": "move", "column_id": other[0]});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(fx.cell(&other_board, &other[0]), ["x", "b", "a"]);
    assert!(fx.cell(&board, &columns[0]).is_empty());
    let lane = fx.db.list_swimlanes(&other_board).expect("lanes")[0]
        .id
        .clone();
    let moved = fx.db.task(&a).expect("read").expect("task");
    assert_eq!(moved.swimlane_id.as_deref(), Some(lane.as_str()));
}

#[tokio::test]
async fn bulk_move_should_name_both_boards_in_the_board_event() {
    // Two boards with one task on the first
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let (_, other) = fx.board("Ops", &["Queue"]);
    let a = fx.task(&columns[0], "a").await;

    // Move the task across boards
    let body = json!({"task_ids": [a], "action": "move", "column_id": other[0]});
    let reply = fx.bulk(&board, body).await;

    // The board event names both boards
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let task = fx.db.task(&a).expect("read").expect("task");
    let events: Vec<_> = task
        .history
        .iter()
        .filter(|e| e.kind == HistoryKind::BoardUpdated)
        .collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].from.as_deref(), Some("Plans"));
    assert_eq!(events[0].to.as_deref(), Some("Ops"));
    assert_eq!(events[0].detail, "Moved to board Ops");
}

#[tokio::test]
async fn bulk_move_should_stamp_only_the_siblings_whose_position_changes() {
    // Three tasks in the source column, two in the target and one in an untouched column
    let fx = Fixture::new();
    let (board, columns) = fx.board(
        "Plans",
        &[TEST_TODO_COLUMN, TEST_DOING_COLUMN, TEST_DONE_COLUMN],
    );
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    let c = fx.task(&columns[0], "c").await;
    let x = fx.task(&columns[1], "x").await;
    let y = fx.task(&columns[1], "y").await;
    let far = fx.task(&columns[2], "far").await;
    let before = [&a, &b, &c, &x, &y, &far].map(|id| fx.row(id).updated_at);

    // Move the second task to the top of the target column in bulk
    let body = json!({"task_ids": [b], "action": "move", "column_id": columns[1], "position": 0});
    let reply = fx.bulk(&board, body).await;

    // Only the siblings that shifted are stamped
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(fx.cell(&board, &columns[0]), ["a", "c"]);
    assert_eq!(fx.cell(&board, &columns[1]), ["b", "x", "y"]);
    assert_eq!(fx.row(&a).updated_at, before[0]);
    assert!(fx.row(&c).updated_at > before[2]);
    assert!(fx.row(&x).updated_at > before[3]);
    assert!(fx.row(&y).updated_at > before[4]);
    assert_eq!(fx.row(&far).updated_at, before[5]);
}

#[tokio::test]
async fn single_move_should_stamp_siblings_like_a_bulk_move() {
    // Three tasks in the source column, two in the target and one in an untouched column
    let fx = Fixture::new();
    let (board, columns) = fx.board(
        "Plans",
        &[TEST_TODO_COLUMN, TEST_DOING_COLUMN, TEST_DONE_COLUMN],
    );
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    let c = fx.task(&columns[0], "c").await;
    let x = fx.task(&columns[1], "x").await;
    let y = fx.task(&columns[1], "y").await;
    let far = fx.task(&columns[2], "far").await;
    let before = [&a, &b, &c, &x, &y, &far].map(|id| fx.row(id).updated_at);

    // Move the second task to the top of the target column on its own
    let body = json!({"column_id": columns[1], "position": 0});
    let reply = fx
        .send("POST", &format!("/api/tasks/{b}/move"), Some(body))
        .await;

    // The same siblings are stamped as in a bulk move
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(fx.cell(&board, &columns[0]), ["a", "c"]);
    assert_eq!(fx.cell(&board, &columns[1]), ["b", "x", "y"]);
    assert_eq!(fx.row(&a).updated_at, before[0]);
    assert!(fx.row(&c).updated_at > before[2]);
    assert!(fx.row(&x).updated_at > before[3]);
    assert!(fx.row(&y).updated_at > before[4]);
    assert_eq!(fx.row(&far).updated_at, before[5]);
}

#[tokio::test]
async fn bulk_move_should_refuse_no_tasks_and_a_repeated_task() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
    let a = fx.task(&columns[0], "a").await;

    let none = json!({"task_ids": [], "action": "move", "column_id": columns[1]});
    let repeated = json!({"task_ids": [a, a], "action": "move", "column_id": columns[1]});

    assert_eq!(fx.bulk(&board, none).await.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        fx.bulk(&board, repeated).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(fx.cell(&board, &columns[0]), ["a"]);
}

#[tokio::test]
async fn bulk_color_should_recolor_every_task_and_write_an_event_for_each() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    let colors = fx.db.list_colors(&board).expect("colors");
    let red = colors.iter().find(|c| c.value == "red").expect("red");

    let body = json!({"task_ids": [a, b], "action": "color", "color_id": red.id});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    for id in [&a, &b] {
        let task = fx.db.task(id).expect("read").expect("task");
        assert_eq!(task.color_id.as_deref(), Some(red.id.as_str()));
        let events = task
            .history
            .iter()
            .filter(|e| e.kind == HistoryKind::ColorUpdated)
            .count();
        assert_eq!(events, 1);
    }
}

#[tokio::test]
async fn bulk_color_should_change_nothing_for_an_unknown_color() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let before = fx.db.task(&a).expect("read").expect("task").color_id;

    let body = json!({"task_ids": [a], "action": "color", "color_id": "nope"});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    assert_eq!(
        fx.db.task(&a).expect("read").expect("task").color_id,
        before
    );
}

#[tokio::test]
async fn bulk_should_refuse_the_removed_member_actions_and_change_nothing() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let before = fx.db.task(&a).expect("read").expect("task");

    for action in ["members", "unassign_members"] {
        let body =
            json!({"task_ids": [a], "action": action, "add_member_ids": [fx.admin.as_str()]});
        let reply = fx.bulk(&board, body).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{action}: {}",
            reply.body
        );
    }
    let after = fx.db.task(&a).expect("read").expect("task");
    assert_eq!(after.history.len(), before.history.len());
}

#[tokio::test]
async fn bulk_color_should_set_the_size_of_the_color_without_an_estimate_event() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let colors = fx.db.list_colors(&board).expect("colors");
    let red = colors.iter().find(|c| c.value == "red").expect("red");

    let body = json!({"task_ids": [a], "action": "color", "color_id": red.id});
    assert_eq!(fx.bulk(&board, body).await.status, StatusCode::OK);

    let task = fx.db.task(&a).expect("read").expect("task");
    assert_eq!(task.size, color_value_to_size("red"));
    assert!(
        task.history
            .iter()
            .all(|e| e.kind != HistoryKind::EstimateUpdated),
        "{:?}",
        task.history
    );
}

#[tokio::test]
async fn bulk_change_should_write_nothing_when_a_later_task_is_missing() {
    let fx = Fixture::new();
    let (_board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let ids = [a.clone(), "missing".to_string()];

    let outcome = fx
        .db
        .apply_tasks_change(&ids, write_with(None), Actor::SYSTEM, |task, _| {
            task.name = "changed".to_string();
            Ok::<(), ()>(())
        })
        .expect("change");

    assert_eq!(outcome, ChangeOutcome::NotFound);
    assert_eq!(fx.db.task(&a).expect("read").expect("task").name, "a");
}

#[tokio::test]
async fn bulk_change_should_write_nothing_when_a_later_task_is_refused() {
    let fx = Fixture::new();
    let (_board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    let ids = [a.clone(), b.clone()];

    let outcome = fx
        .db
        .apply_tasks_change(&ids, write_with(None), Actor::SYSTEM, |task, _| {
            if task.id == b {
                return Err("refused");
            }
            task.name = "changed".to_string();
            Ok(())
        })
        .expect("change");

    assert_eq!(outcome, ChangeOutcome::Refused("refused"));
    assert_eq!(fx.db.task(&a).expect("read").expect("task").name, "a");
}

#[tokio::test]
async fn bulk_should_refuse_a_color_without_an_id() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;

    let color = json!({"task_ids": [a], "action": "color"});
    assert_eq!(fx.bulk(&board, color).await.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn bulk_color_should_change_nothing_when_a_task_is_on_another_board() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let (_other, other_columns) = fx.board("Other", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let foreign = fx.task(&other_columns[0], "f").await;
    let colors = fx.db.list_colors(&board).expect("colors");
    let red = colors.iter().find(|c| c.value == "red").expect("red");
    let before = fx.db.task(&a).expect("read").expect("task").color_id;

    let body = json!({"task_ids": [a, foreign], "action": "color", "color_id": red.id});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    assert_eq!(
        fx.db.task(&a).expect("read").expect("task").color_id,
        before
    );
}

#[tokio::test]
async fn bulk_color_should_change_nothing_for_a_color_of_another_board() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let (other, _) = fx.board("Other", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let foreign = fx.db.list_colors(&other).expect("colors")[1].id.clone();
    let before = fx.db.task(&a).expect("read").expect("task").color_id;

    let body = json!({"task_ids": [a], "action": "color", "color_id": foreign});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    assert_eq!(
        fx.db.task(&a).expect("read").expect("task").color_id,
        before
    );
}

#[tokio::test]
async fn bulk_move_without_a_position_should_follow_the_new_task_position_setting() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
    fx.task(&columns[1], "d").await;
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    let body = json!({"task_ids": [a, b], "action": "move", "column_id": columns[1]});

    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(fx.cell(&board, &columns[1]), ["d", "a", "b"]);
}

#[tokio::test]
async fn bulk_move_without_a_position_should_go_to_the_top_when_new_tasks_do() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
    fx.top_placement(&board).await;
    fx.task(&columns[1], "d").await;
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    let body = json!({"task_ids": [a, b], "action": "move", "column_id": columns[1]});

    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(fx.cell(&board, &columns[1]), ["a", "b", "d"]);
}

fn labels_of(fx: &Fixture, id: &str) -> Vec<String> {
    fx.db.task(id).expect("read").expect("task").labels
}

async fn labelled(fx: &Fixture, column: &str, name: &str, labels: &[&str]) -> String {
    let body = json!({"column_id": column, "name": name, "labels": labels});
    let reply = fx.send("POST", "/api/tasks", Some(body)).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
    reply.body["id"].as_str().expect("id").to_string()
}

#[tokio::test]
async fn bulk_labels_should_remove_and_add_on_every_task_with_an_event_each() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = labelled(&fx, &columns[0], "a", &["old", "keep"]).await;
    let b = labelled(&fx, &columns[0], "b", &["old"]).await;

    let body = json!({
        "task_ids": [a, b],
        "action": "labels",
        "remove_labels": ["old"],
        "add_labels": [" new ", "keep"],
    });
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["count"], 2);
    assert_eq!(labels_of(&fx, &a), ["keep", "new"]);
    assert_eq!(labels_of(&fx, &b), ["new", "keep"]);
    for id in [&a, &b] {
        let task = fx.db.task(id).expect("read").expect("task");
        let events = task
            .history
            .iter()
            .filter(|e| e.kind == HistoryKind::LabelsUpdated)
            .count();
        assert_eq!(events, 1);
    }
}

#[tokio::test]
async fn bulk_labels_should_drop_the_tier_labels_when_adding_needs_human() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let tier = EscalationTier::Lead.label();
    let a = labelled(&fx, &columns[0], "a", &[tier, "keep"]).await;

    // Add needs:human in bulk
    let body = json!({"task_ids": [a], "action": "labels", "add_labels": [NEEDS_HUMAN_LABEL]});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(fx.row(&a).labels, ["keep", NEEDS_HUMAN_LABEL]);
}

#[tokio::test]
async fn bulk_labels_should_keep_the_tier_label_when_the_task_already_has_needs_human() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let tier = EscalationTier::Lead.label();
    let a = labelled(&fx, &columns[0], "a", &[NEEDS_HUMAN_LABEL]).await;
    let session = fx.db.create_session(&fx.admin, "").expect("session");
    let cookie = format!("session={session}");
    let headers = [
        ("cookie", cookie.as_str()),
        ("sec-fetch-site", "same-origin"),
    ];

    // Add the tier label in bulk as the browser, since a token is refused on a needs:human card
    let uri = format!("/api/boards/{board}/tasks/bulk");
    let body = json!({"task_ids": [a], "action": "labels", "add_labels": [tier]});
    let reply = call(&fx.app, "POST", &uri, &headers, Some(body)).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(fx.row(&a).labels, [NEEDS_HUMAN_LABEL, tier]);
}

#[tokio::test]
async fn bulk_labels_should_refuse_a_request_without_labels() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;

    let body = json!({"task_ids": [a], "action": "labels", "add_labels": [" "]});

    assert_eq!(fx.bulk(&board, body).await.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn bulk_labels_should_change_nothing_for_a_label_past_the_length_cap() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;

    let body = json!({"task_ids": [a], "action": "labels", "add_labels": ["x".repeat(51)]});
    let reply = fx.bulk(&board, body).await;

    assert!(reply.status.is_client_error(), "{}", reply.body);
    assert!(labels_of(&fx, &a).is_empty());
}

#[tokio::test]
async fn bulk_move_dry_run_should_leave_sibling_positions_and_the_outbox_alone() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
    let hook = fx
        .db
        .create_webhook(NewWebhook {
            board_id: board.clone(),
            name: "Hook".to_string(),
            url: "https://example.com/hook".to_string(),
            events: vec![WebhookEvent::TaskChanged],
            column_id: None,
            enabled: true,
        })
        .expect("webhook");
    let a = fx.task(&columns[0], "a").await;
    fx.task(&columns[1], "d").await;
    fx.task(&columns[1], "e").await;
    let positions = || {
        let mut tasks = fx.db.board_tasks(&board).expect("tasks");
        tasks.sort_by(|a, b| a.name.cmp(&b.name));
        tasks
            .into_iter()
            .map(|task| (task.name, task.column_id, task.position))
            .collect::<Vec<_>>()
    };
    let before = positions();
    let queued = fx.db.webhook_outbox(&hook.id).expect("outbox").len();

    let body = json!({"task_ids": [a], "action": "move", "column_id": columns[1], "position": 1, "dry_run": true});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(positions(), before);
    assert_eq!(
        fx.db.webhook_outbox(&hook.id).expect("outbox").len(),
        queued
    );
}

#[tokio::test]
async fn bulk_labels_should_change_nothing_when_the_result_passes_the_label_cap() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let full: Vec<String> = (0..50).map(|n| format!("l{n}")).collect();
    let b = labelled(
        &fx,
        &columns[0],
        "b",
        &full.iter().map(String::as_str).collect::<Vec<_>>(),
    )
    .await;

    let body = json!({"task_ids": [a, b], "action": "labels", "add_labels": ["extra"]});
    let reply = fx.bulk(&board, body).await;

    assert!(reply.status.is_client_error(), "{}", reply.body);
    assert!(labels_of(&fx, &a).is_empty());
}

#[tokio::test]
async fn bulk_dry_run_should_list_old_and_new_labels_and_change_nothing() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = labelled(&fx, &columns[0], "a", &["old"]).await;
    let b = fx.task(&columns[0], "b").await;
    let before = fx.db.task(&a).expect("read").expect("task");

    let body = json!({
        "task_ids": [a, b],
        "action": "labels",
        "remove_labels": ["old"],
        "add_labels": ["new"],
        "dry_run": true,
    });
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["count"], 2);
    assert_eq!(
        reply.body["tasks"],
        json!([
            {"id": a, "name": "a", "before": "old", "after": "new"},
            {"id": b, "name": "b", "before": null, "after": "new"},
        ])
    );
    let after = fx.db.task(&a).expect("read").expect("task");
    assert_eq!(after.labels, before.labels);
    assert_eq!(after.updated_at, before.updated_at);
    assert_eq!(after.history.len(), before.history.len());
    assert!(labels_of(&fx, &b).is_empty());
}

#[tokio::test]
async fn bulk_dry_run_should_list_old_and_new_color_and_change_nothing() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let colors = fx.db.list_colors(&board).expect("colors");
    let red = colors.iter().find(|c| c.value == "red").expect("red");
    let before = fx.db.task(&a).expect("read").expect("task");

    let body = json!({"task_ids": [a], "action": "color", "color_id": red.id, "dry_run": true});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let preview = &reply.body["tasks"][0];
    assert_eq!(preview["id"], json!(a));
    assert_ne!(preview["before"], preview["after"]);
    assert_eq!(preview["after"], json!(red.label.clone()));
    let after = fx.db.task(&a).expect("read").expect("task");
    assert_eq!(after.color_id, before.color_id);
    assert_eq!(after.size, before.size);
    assert_eq!(after.history.len(), before.history.len());
}

#[tokio::test]
async fn bulk_dry_run_should_list_old_and_new_column_and_move_nothing() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
    let (_other, other_columns) = fx.board("Other", &["Review"]);
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[1], "b").await;

    let same =
        json!({"task_ids": [a, b], "action": "move", "column_id": columns[1], "dry_run": true});
    let reply = fx.bulk(&board, same).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(
        reply.body["tasks"],
        json!([
            {"id": a, "name": "a", "before": TEST_TODO_COLUMN, "after": TEST_DOING_COLUMN},
            {"id": b, "name": "b", "before": TEST_DOING_COLUMN, "after": TEST_DOING_COLUMN},
        ])
    );
    let across =
        json!({"task_ids": [a], "action": "move", "column_id": other_columns[0], "dry_run": true});
    let reply = fx.bulk(&board, across).await;
    assert_eq!(reply.body["tasks"][0]["after"], "Other / Review");
    assert_eq!(fx.cell(&board, &columns[0]), ["a"]);
    assert_eq!(fx.cell(&board, &columns[1]), ["b"]);
    let moved = fx.db.task(&a).expect("read").expect("task");
    assert!(
        moved
            .history
            .iter()
            .all(|event| event.kind != HistoryKind::Moved)
    );
}

#[tokio::test]
async fn bulk_dry_run_should_refuse_what_the_real_request_refuses() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let (_other, other_columns) = fx.board("Other", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let foreign = fx.task(&other_columns[0], "f").await;
    let locked = labelled(&fx, &columns[0], "l", &["needs:human"]).await;

    for ids in [
        json!([a, foreign]),
        json!([a, "missing"]),
        json!([a, locked]),
    ] {
        let body =
            json!({"task_ids": ids, "action": "labels", "add_labels": ["x"], "dry_run": true});
        let reply = fx.bulk(&board, body).await;
        assert!(reply.status.is_client_error(), "{ids}: {}", reply.body);
    }
    assert!(labels_of(&fx, &a).is_empty());
}

#[tokio::test]
async fn bulk_should_refuse_the_whole_request_when_one_task_is_locked() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let locked = labelled(&fx, &columns[0], "l", &["needs:human"]).await;

    let actions = [
        json!({"action": "labels", "add_labels": ["x"]}),
        json!({"action": "move", "column_id": columns[1]}),
    ];
    for action in actions {
        let mut body = action.clone();
        body["task_ids"] = json!([a, locked]);
        let reply = fx.bulk(&board, body).await;
        assert_eq!(
            reply.status,
            StatusCode::FORBIDDEN,
            "{action}: {}",
            reply.body
        );
        assert_eq!(reply.body["code"], "card_locked");
    }
    assert!(labels_of(&fx, &a).is_empty());
    assert_eq!(fx.cell(&board, &columns[0]), ["a", "l"]);
}

#[tokio::test]
async fn bulk_should_refuse_a_task_in_the_recycle_bin() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let gone = fx.task(&columns[0], "gone").await;
    let reply = fx.send("DELETE", &format!("/api/tasks/{gone}"), None).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);

    let body = json!({"task_ids": [a, gone], "action": "labels", "add_labels": ["x"]});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::NOT_FOUND, "{}", reply.body);
    assert!(labels_of(&fx, &a).is_empty());
}

#[tokio::test]
async fn bulk_should_queue_one_webhook_event_for_each_changed_task_and_none_for_a_dry_run() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
    let hook = fx
        .db
        .create_webhook(NewWebhook {
            board_id: board.clone(),
            name: "Hook".to_string(),
            url: "https://example.com/hook".to_string(),
            events: vec![WebhookEvent::TaskChanged],
            column_id: None,
            enabled: true,
        })
        .expect("webhook");
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    let queued = || fx.db.webhook_outbox(&hook.id).expect("outbox").len();
    let base = queued();

    let dry = json!({"task_ids": [a, b], "action": "labels", "add_labels": ["x"], "dry_run": true});
    assert_eq!(fx.bulk(&board, dry).await.status, StatusCode::OK);
    assert_eq!(queued(), base);

    let real = json!({"task_ids": [a, b], "action": "labels", "add_labels": ["x"]});
    assert_eq!(fx.bulk(&board, real).await.status, StatusCode::OK);
    assert_eq!(queued(), base + 2);

    let moved = json!({"task_ids": [a, b], "action": "move", "column_id": columns[1]});
    assert_eq!(fx.bulk(&board, moved).await.status, StatusCode::OK);
    assert_eq!(queued(), base + 4);
}

impl Fixture {
    async fn bulk_as(&self, token: &str, board: &str, body: Value) -> Reply {
        let bearer = format!("Bearer {token}");
        let uri = format!("/api/boards/{board}/tasks/bulk");
        call(
            &self.app,
            "POST",
            &uri,
            &[("authorization", &bearer)],
            Some(body),
        )
        .await
    }

    fn row(&self, id: &str) -> TaskRow {
        self.db.task(id).expect("read").expect("task")
    }

    async fn bin(&self, board: &str) -> Vec<String> {
        let reply = self
            .send("GET", &format!("/api/boards/{board}/bin"), None)
            .await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        let mut ids: Vec<String> = reply.body["tasks"]
            .as_array()
            .expect("tasks")
            .iter()
            .map(|task| task["id"].as_str().expect("id").to_string())
            .collect();
        ids.sort();
        ids
    }
}

fn events_of(task: &TaskRow, kind: HistoryKind) -> usize {
    task.history.iter().filter(|e| e.kind == kind).count()
}

#[tokio::test]
async fn bulk_subtasks_should_append_the_names_to_every_task_with_an_event_each() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    fx.db.add_subtask(&a, "old").expect("subtask");

    let body =
        json!({"task_ids": [a, b], "action": "subtasks", "add_subtasks": ["one", " two ", ""]});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let names = |id: &str| -> Vec<String> {
        fx.row(id)
            .subtasks
            .into_iter()
            .map(|sub| sub.name)
            .collect()
    };
    assert_eq!(names(&a), ["old", "one", "two"]);
    assert_eq!(names(&b), ["one", "two"]);
    assert_eq!(events_of(&fx.row(&a), HistoryKind::SubtaskAdded), 2);
    assert_eq!(events_of(&fx.row(&b), HistoryKind::SubtaskAdded), 2);
}

#[tokio::test]
async fn bulk_subtasks_should_list_the_counts_in_a_dry_run_and_change_nothing() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    fx.db.add_subtask(&a, "old").expect("subtask");

    let body =
        json!({"task_ids": [a], "action": "subtasks", "add_subtasks": ["x", "y"], "dry_run": true});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(
        reply.body["tasks"],
        json!([{"id": a, "name": "a", "before": "1 subtask", "after": "3 subtasks"}])
    );
    assert_eq!(fx.row(&a).subtasks.len(), 1);
}

#[tokio::test]
async fn bulk_subtasks_should_refuse_a_request_without_names() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;

    let body = json!({"task_ids": [a], "action": "subtasks", "add_subtasks": [" "]});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    assert!(fx.row(&a).subtasks.is_empty());
}

fn set_due(fx: &Fixture, id: &str, due: &str) {
    assert!(set_task_due(&fx.db, id, Some(due), None).expect("due"));
}

#[tokio::test]
async fn bulk_due_add_should_skip_a_task_with_a_due_date_unless_told_to_replace() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    set_due(&fx, &b, "2030-01-01T09:00:00+00:00");
    let held = fx.row(&b);

    let body = json!({
        "task_ids": [a, b],
        "action": "due_dates",
        "due_mode": "add",
        "due_at": "2031-02-03T10:00:00+00:00",
        "due_target_column_id": columns[1],
    });
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let first = fx.row(&a);
    assert_eq!(first.due_at.as_deref(), Some("2031-02-03T10:00:00+00:00"));
    assert_eq!(
        first.due_target_column_id.as_deref(),
        Some(columns[1].as_str())
    );
    assert_eq!(events_of(&first, HistoryKind::DueUpdated), 2);
    let second = fx.row(&b);
    assert_eq!(second.due_at, held.due_at);
    assert_eq!(second.updated_at, held.updated_at);
    assert_eq!(second.history.len(), held.history.len());

    let body = json!({
        "task_ids": [a, b],
        "action": "due_dates",
        "due_mode": "add",
        "due_existing": "replace",
        "due_at": "2032-04-05T11:00:00+00:00",
    });
    assert_eq!(fx.bulk(&board, body).await.status, StatusCode::OK);
    for id in [&a, &b] {
        assert_eq!(
            fx.row(id).due_at.as_deref(),
            Some("2032-04-05T11:00:00+00:00")
        );
    }
}

#[tokio::test]
async fn bulk_due_change_should_leave_a_task_without_a_due_date() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    set_due(&fx, &a, "2030-01-01T09:00:00+00:00");

    let body = json!({
        "task_ids": [a, b],
        "action": "due_dates",
        "due_mode": "change",
        "due_at": "2031-02-03T10:00:00+00:00",
    });
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(
        fx.row(&a).due_at.as_deref(),
        Some("2031-02-03T10:00:00+00:00")
    );
    assert_eq!(fx.row(&b).due_at, None);
    assert_eq!(reply.body["count"], 2);
}

#[tokio::test]
async fn bulk_due_delete_should_clear_the_date_and_its_target_and_list_it_in_a_dry_run() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    set_due(&fx, &a, "2030-01-01T09:00:00+00:00");
    let patch = json!({"due_target_column_id": columns[1]});
    let reply = fx
        .send("PATCH", &format!("/api/tasks/{a}"), Some(patch))
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);

    let dry =
        json!({"task_ids": [a, b], "action": "due_dates", "due_mode": "delete", "dry_run": true});
    let reply = fx.bulk(&board, dry).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["tasks"][1]["before"], json!(null));
    assert_eq!(reply.body["tasks"][1]["after"], json!(null));
    assert_ne!(reply.body["tasks"][0]["before"], json!(null));
    assert_eq!(reply.body["tasks"][0]["after"], json!(null));
    assert!(fx.row(&a).due_at.is_some());

    let body = json!({"task_ids": [a, b], "action": "due_dates", "due_mode": "delete"});
    assert_eq!(fx.bulk(&board, body).await.status, StatusCode::OK);
    let first = fx.row(&a);
    assert_eq!(first.due_at, None);
    assert_eq!(first.due_target_column_id, None);
    assert_eq!(events_of(&first, HistoryKind::DueUpdated), 2);
}

#[tokio::test]
async fn bulk_due_should_refuse_a_missing_date_and_a_target_on_another_board() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let (_, other) = fx.board("Other", &["Away"]);
    let a = fx.task(&columns[0], "a").await;

    for body in [
        json!({"task_ids": [a], "action": "due_dates", "due_mode": "add"}),
        json!({"task_ids": [a], "action": "due_dates", "due_at": "2031-02-03"}),
        json!({
            "task_ids": [a], "action": "due_dates", "due_mode": "add",
            "due_at": "2031-02-03", "due_target_column_id": other[0],
        }),
        json!({"task_ids": [a], "action": "due_dates", "due_mode": "add", "due_at": "soon"}),
    ] {
        let reply = fx.bulk(&board, body.clone()).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{body}: {}",
            reply.body
        );
    }
    assert_eq!(fx.row(&a).due_at, None);
}

#[tokio::test]
async fn bulk_relations_should_add_and_remove_links_on_every_task() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    let hub = fx.task(&columns[0], "hub").await;
    let old = fx.task(&columns[0], "old").await;
    for id in [&a, &b] {
        fx.db
            .add_task_link(id, LinkKind::Related, &old, None, Actor::SYSTEM, None)
            .expect("link");
    }

    let body = json!({
        "task_ids": [a, b],
        "action": "relations",
        "remove_links": [{"kind": "related", "target_id": old}],
        "add_links": [{"kind": "blocked_by", "target_id": hub}],
    });
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    for id in [&a, &b] {
        let task = fx.row(id);
        let links: Vec<_> = task
            .links
            .iter()
            .map(|link| (link.kind.as_str(), link.target_id.as_str()))
            .collect();
        assert_eq!(links, [("blocked_by", hub.as_str())]);
        assert_eq!(events_of(&task, HistoryKind::LinkRemoved), 1);
        assert_eq!(events_of(&task, HistoryKind::LinkAdded), 2);
    }
}

#[tokio::test]
async fn bulk_relations_dry_run_should_list_the_relations_and_change_nothing() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let hub = fx.epic(&columns[0], "hub").await;
    let old = fx.task(&columns[0], "old").await;
    fx.db
        .add_task_link(&a, LinkKind::Related, &old, None, Actor::SYSTEM, None)
        .expect("link");

    let body = json!({
        "task_ids": [a],
        "action": "relations",
        "dry_run": true,
        "remove_links": [{"kind": "related", "target_id": old}],
        "add_links": [{"kind": "parent", "target_id": hub}],
    });
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(
        reply.body["tasks"],
        json!([{"id": a, "name": "a", "before": "Relates to old", "after": "Part of hub"}])
    );
    assert_eq!(fx.row(&a).links.len(), 1);
    assert_eq!(fx.row(&a).links[0].target_id, old);
}

#[tokio::test]
async fn bulk_relations_should_change_nothing_when_one_task_cannot_take_the_link() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    let hub = fx.task(&columns[0], "hub").await;
    fx.db
        .add_task_link(&b, LinkKind::Related, &hub, None, Actor::SYSTEM, None)
        .expect("link");

    let body = json!({
        "task_ids": [a, b],
        "action": "relations",
        "add_links": [{"kind": "blocked_by", "target_id": hub}],
    });
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    assert!(fx.row(&a).links.is_empty());
    assert_eq!(fx.row(&b).links.len(), 1);
}

#[tokio::test]
async fn bulk_relations_should_refuse_no_links_an_unknown_kind_and_a_target_among_the_tasks() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;

    for body in [
        json!({"task_ids": [a], "action": "relations"}),
        json!({"task_ids": [a], "action": "relations", "add_links": [{"kind": "likes", "target_id": b}]}),
        json!({"task_ids": [a, b], "action": "relations", "add_links": [{"kind": "related", "target_id": b}]}),
    ] {
        let reply = fx.bulk(&board, body.clone()).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{body}: {}",
            reply.body
        );
    }
    assert!(fx.row(&a).links.is_empty());
}

#[tokio::test]
async fn bulk_relations_without_links_delete_should_remove_only_links_the_token_made() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let other = fx.task(&columns[0], "other").await;
    fx.db
        .add_task_link(&a, LinkKind::Related, &other, None, Actor::SYSTEM, None)
        .expect("link");
    let work = fx.token_of(AuthScope::Work);

    let body = json!({
        "task_ids": [a],
        "action": "relations",
        "remove_links": [{"kind": "related", "target_id": other}],
    });
    let reply = fx.bulk_as(&work, &board, body).await;

    assert_eq!(reply.status, StatusCode::FORBIDDEN, "{}", reply.body);
    assert_eq!(reply.body["code"], "permission_denied");
    assert_eq!(fx.row(&a).links.len(), 1);
}

#[tokio::test]
async fn bulk_delete_should_move_every_task_to_the_recycle_bin_with_a_lead_token() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    let keep = fx.task(&columns[0], "keep").await;
    fx.db
        .add_task_link(&a, LinkKind::Related, &keep, None, Actor::SYSTEM, None)
        .expect("link");
    let lead = fx.token_of(AuthScope::Provision);

    let body = json!({"task_ids": [a, b], "action": "delete"});
    let reply = fx.bulk_as(&lead, &board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["count"], 2);
    assert!(fx.db.task(&a).expect("read").is_none());
    assert!(fx.db.task(&b).expect("read").is_none());
    let mut binned = vec![a.clone(), b.clone()];
    binned.sort();
    assert_eq!(fx.bin(&board).await, binned);
    assert!(fx.row(&keep).links.is_empty());
    assert_eq!(fx.cell(&board, &columns[0]), ["keep"]);

    let restore = fx
        .send("POST", &format!("/api/bin/{a}/restore"), None)
        .await;
    assert_eq!(restore.status, StatusCode::OK, "{}", restore.body);
    assert_eq!(fx.cell(&board, &columns[0]), ["keep", "a"]);
}

#[tokio::test]
async fn bulk_delete_should_refuse_a_work_token_even_for_a_dry_run() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    let work = fx.token_of(AuthScope::Work);

    for dry_run in [false, true] {
        let body = json!({"task_ids": [a, b], "action": "delete", "dry_run": dry_run});
        let reply = fx.bulk_as(&work, &board, body).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{}", reply.body);
        assert_eq!(reply.body["code"], "permission_denied");
        assert!(
            reply.body["message"]
                .as_str()
                .expect("message")
                .contains("tasks.bin")
        );
    }
    assert!(fx.bin(&board).await.is_empty());
    assert_eq!(fx.cell(&board, &columns[0]), ["a", "b"]);
    let single = fx
        .bulk_as(
            &work,
            &board,
            json!({"task_ids": [a], "action": "labels", "add_labels": ["ok"]}),
        )
        .await;
    assert_eq!(single.status, StatusCode::OK, "{}", single.body);
}

#[tokio::test]
async fn bulk_delete_dry_run_should_list_the_column_and_delete_nothing() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let before = fx.row(&a);

    let body = json!({"task_ids": [a], "action": "delete", "dry_run": true});
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(
        reply.body["tasks"],
        json!([{"id": a, "name": "a", "before": TEST_TODO_COLUMN, "after": "Recycle bin"}])
    );
    assert_eq!(fx.row(&a).updated_at, before.updated_at);
    assert!(fx.bin(&board).await.is_empty());
}

#[tokio::test]
async fn bulk_delete_should_delete_nothing_when_a_task_is_locked() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let b = labelled(&fx, &columns[0], "b", &["needs:human"]).await;
    let lead = fx.token_of(AuthScope::Provision);
    let body = json!({"task_ids": [a, b], "action": "delete"});
    let reply = fx.bulk_as(&lead, &board, body).await;

    assert_eq!(reply.status, StatusCode::FORBIDDEN, "{}", reply.body);
    assert_eq!(reply.body["code"], "card_locked");
    assert!(fx.bin(&board).await.is_empty());
}

#[tokio::test]
async fn bulk_relations_should_refuse_a_parent_link_to_a_plain_task_as_not_an_epic() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let plain = fx.task(&columns[0], "plain").await;

    let body = json!({
        "task_ids": [a],
        "action": "relations",
        "add_links": [{"kind": "parent", "target_id": plain}],
    });
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    assert_eq!(reply.body["code"], "not_epic", "{}", reply.body);
    assert!(fx.row(&a).links.is_empty());
}

#[tokio::test]
async fn bulk_relations_should_refuse_a_second_child_under_an_umbrella_and_change_nothing() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    let first = fx.epic(&columns[0], "first").await;
    let second = fx.epic(&columns[0], "second").await;
    fx.db
        .add_task_link(&b, LinkKind::Parent, &first, None, Actor::SYSTEM, None)
        .expect("link");

    let body = json!({
        "task_ids": [a, b],
        "action": "relations",
        "add_links": [{"kind": "parent", "target_id": second}],
    });
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    assert!(fx.row(&a).links.is_empty());
    assert_eq!(fx.row(&b).links.len(), 1);
}

#[tokio::test]
async fn bulk_relations_should_change_a_relation_type_by_removing_then_adding_it() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let other = fx.task(&columns[0], "other").await;
    fx.db
        .add_task_link(&a, LinkKind::Related, &other, None, Actor::SYSTEM, None)
        .expect("link");

    let body = json!({
        "task_ids": [a],
        "action": "relations",
        "remove_links": [{"kind": "related", "target_id": other}],
        "add_links": [{"kind": "blocked_by", "target_id": other}],
    });
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let links = fx.row(&a).links;
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].kind, LinkKind::BlockedBy);
}

#[tokio::test]
async fn bulk_relations_should_refuse_a_locked_target() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let locked = labelled(&fx, &columns[0], "l", &["needs:human"]).await;
    let work = fx.token_of(AuthScope::Work);

    let body = json!({
        "task_ids": [a],
        "action": "relations",
        "add_links": [{"kind": "blocks", "target_id": locked}],
    });
    let reply = fx.bulk_as(&work, &board, body).await;

    assert_eq!(reply.status, StatusCode::FORBIDDEN, "{}", reply.body);
    assert_eq!(reply.body["code"], "card_locked");
    assert!(fx.row(&a).links.is_empty());
}

#[tokio::test]
async fn bulk_delete_should_refuse_a_task_linked_to_a_locked_task() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let locked = labelled(&fx, &columns[0], "l", &["needs:human"]).await;
    fx.db
        .add_task_link(&a, LinkKind::Related, &locked, None, Actor::SYSTEM, None)
        .expect("link");
    let lead = fx.token_of(AuthScope::Provision);

    let body = json!({"task_ids": [a], "action": "delete"});
    let reply = fx.bulk_as(&lead, &board, body).await;

    assert_eq!(reply.status, StatusCode::FORBIDDEN, "{}", reply.body);
    assert_eq!(reply.body["code"], "card_locked");
    assert!(fx.bin(&board).await.is_empty());
}

#[tokio::test]
async fn bulk_delete_should_queue_webhook_events_and_none_for_a_dry_run() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let hook = fx
        .db
        .create_webhook(NewWebhook {
            board_id: board.clone(),
            name: "Hook".to_string(),
            url: "https://example.com/hook".to_string(),
            events: vec![WebhookEvent::TaskDeleted],
            column_id: None,
            enabled: true,
        })
        .expect("webhook");
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    let queued = || fx.db.webhook_outbox(&hook.id).expect("outbox").len();
    let base = queued();

    let dry = json!({"task_ids": [a, b], "action": "delete", "dry_run": true});
    assert_eq!(fx.bulk(&board, dry).await.status, StatusCode::OK);
    assert_eq!(queued(), base);

    let real = json!({"task_ids": [a, b], "action": "delete"});
    assert_eq!(fx.bulk(&board, real).await.status, StatusCode::OK);
    assert_eq!(queued(), base + 2);
}

#[tokio::test]
async fn bulk_dry_run_should_return_null_for_a_missing_value() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    assert!(
        fx.db
            .update_task(&a, None, None, None, Some(None))
            .expect("clear")
    );
    assert_eq!(fx.row(&a).color_id, None);
    let colors = fx.db.list_colors(&board).expect("colors");
    let red = colors.iter().find(|c| c.value == "red").expect("red");
    let requests = [
        json!({"action": "color", "color_id": red.id}),
        json!({"action": "labels", "add_labels": ["new"]}),
        json!({"action": "due_dates", "due_mode": "add", "due_at": "2031-02-03T10:00:00+00:00"}),
    ];

    for mut body in requests {
        body["task_ids"] = json!([a]);
        body["dry_run"] = json!(true);
        let reply = fx.bulk(&board, body.clone()).await;

        assert_eq!(reply.status, StatusCode::OK, "{body} {}", reply.body);
        assert_eq!(reply.body["tasks"][0]["before"], json!(null), "{body}");
        assert!(reply.body["tasks"][0]["after"].is_string(), "{body}");
    }
}

#[tokio::test]
async fn bulk_dry_run_should_not_return_the_none_text_for_a_real_value_spelled_none() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = labelled(&fx, &columns[0], "a", &["(none)"]).await;

    let body = json!({
        "task_ids": [a],
        "action": "labels",
        "add_labels": ["other"],
        "dry_run": true,
    });
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["tasks"][0]["before"], "(none)");
    assert_eq!(reply.body["tasks"][0]["after"], "(none), other");
}

async fn epic_with_child(fx: &Fixture, column: &str) -> (String, String) {
    let epic = fx.epic(column, "epic").await;
    let child = fx.task(column, "child").await;
    fx.db
        .add_task_link(&child, LinkKind::Parent, &epic, None, Actor::SYSTEM, None)
        .expect("link");
    (epic, child)
}

#[tokio::test]
async fn a_bulk_epic_move_should_pass_with_the_children_first() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DONE_COLUMN]);
    fx.db.set_column_done(&columns[1], true).expect("done");
    let (epic, child) = epic_with_child(&fx, &columns[0]).await;

    let body = json!({
        "task_ids": [child, epic],
        "action": "move",
        "column_id": columns[1],
        "position": 0,
    });
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(fx.cell(&board, &columns[1]), ["child", "epic"]);
    assert!(fx.cell(&board, &columns[0]).is_empty());
}

#[tokio::test]
async fn a_bulk_epic_move_should_pass_with_the_epic_first() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DONE_COLUMN]);
    fx.db.set_column_done(&columns[1], true).expect("done");
    let (epic, child) = epic_with_child(&fx, &columns[0]).await;

    let body = json!({
        "task_ids": [epic, child],
        "action": "move",
        "column_id": columns[1],
        "position": 0,
    });
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(fx.cell(&board, &columns[1]), ["epic", "child"]);
    assert!(fx.cell(&board, &columns[0]).is_empty());
}

#[tokio::test]
async fn a_bulk_epic_move_should_refuse_a_child_left_out() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DONE_COLUMN]);
    fx.db.set_column_done(&columns[1], true).expect("done");
    let (epic, child) = epic_with_child(&fx, &columns[0]).await;

    let body = json!({
        "task_ids": [epic],
        "action": "move",
        "column_id": columns[1],
        "position": 0,
    });
    let reply = fx.bulk(&board, body).await;

    assert_eq!(reply.status, StatusCode::CONFLICT, "{}", reply.body);
    assert_eq!(
        reply.body["code"], "epic_has_open_children",
        "{}",
        reply.body
    );
    assert!(fx.cell(&board, &columns[1]).is_empty());
    assert_eq!(fx.row(&epic).column_id, columns[0]);
    assert_eq!(fx.row(&child).column_id, columns[0]);
}

async fn grab_fence(fx: &Fixture, task: &str) -> u64 {
    let uri = format!("/api/tasks/{task}/owner");
    let body = json!({"name": "me", "ttl_seconds": 600});
    let reply = fx.send("POST", &uri, Some(body)).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    reply.body["fence"].as_u64().expect("fence")
}

async fn fenced_bulk(
    fx: &Fixture,
    board: &str,
    header: &'static str,
    fence: u64,
    body: Value,
) -> Reply {
    let uri = format!("/api/boards/{board}/tasks/bulk");
    let fence = fence.to_string();
    let headers = [
        ("authorization", format!("Bearer {}", fx.token())),
        (header, fence),
    ];
    let headers: Vec<(&str, &str)> = headers
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    call(&fx.app, "POST", &uri, &headers, Some(body)).await
}

#[tokio::test]
async fn bulk_move_should_accept_the_live_owner_fence() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
    fx.db.set_column_wip(&columns[1], Some(1)).expect("limit");
    fx.task(&columns[1], "d").await;
    let a = fx.task(&columns[0], "a").await;
    let fence = grab_fence(&fx, &a).await;

    let body = json!({
        "task_ids": [a],
        "action": "move",
        "column_id": columns[1],
        "force": true,
    });
    let reply = fenced_bulk(&fx, &board, IF_OWNER_FENCE, fence, body).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(fx.cell(&board, &columns[1]), ["d", "a"]);
}

#[tokio::test]
async fn bulk_move_should_refuse_a_stale_owner_fence() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let owner_uri = format!("/api/tasks/{a}/owner");
    let grab = json!({"name": "builder", "ttl_seconds": 600});
    let first = fx.send("POST", &owner_uri, Some(grab.clone())).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    let old = first.body["fence"].as_u64().expect("fence");
    let release = json!({"name": "builder"});
    let bearer = format!("Bearer {}", fx.token());
    let fence = old.to_string();
    let headers = [("authorization", bearer.as_str()), (IF_OWNER_FENCE, &fence)];
    let released = call(
        &fx.app,
        "POST",
        &format!("{owner_uri}/release"),
        &headers,
        Some(release),
    )
    .await;
    assert_eq!(released.status, StatusCode::OK, "{}", released.body);
    let second = fx.send("POST", &owner_uri, Some(grab)).await;
    assert_eq!(second.status, StatusCode::OK, "{}", second.body);
    assert_ne!(second.body["fence"].as_u64().expect("fence"), old);

    let body = json!({"task_ids": [a], "action": "move", "column_id": columns[1]});
    let reply = fenced_bulk(&fx, &board, IF_OWNER_FENCE, old, body).await;

    assert_eq!(reply.status, StatusCode::CONFLICT, "{}", reply.body);
    assert_eq!(reply.body["code"], "stale_fence", "{}", reply.body);
    assert_eq!(fx.cell(&board, &columns[0]), ["a"]);
}

async fn superseded_fence(fx: &Fixture, task: &str) -> u64 {
    let old = grab_fence(fx, task).await;
    let uri = format!("/api/tasks/{task}/owner/release");
    let bearer = format!("Bearer {}", fx.token());
    let fence = old.to_string();
    let headers = [("authorization", bearer.as_str()), (IF_OWNER_FENCE, &fence)];
    let released = call(&fx.app, "POST", &uri, &headers, Some(json!({"name": "me"}))).await;
    assert_eq!(released.status, StatusCode::OK, "{}", released.body);
    let live = grab_fence(fx, task).await;
    assert_ne!(live, old);
    old
}

#[must_use]
fn write_with(fence: Option<u64>) -> BulkWrite {
    BulkWrite {
        commit: Commit::Write,
        fence,
    }
}

#[tokio::test]
async fn apply_tasks_change_should_refuse_a_stale_fence_and_write_nothing() {
    let fx = Fixture::new();
    let (_board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    let old = superseded_fence(&fx, &b).await;
    let ids = [a.clone(), b.clone()];

    let outcome = fx
        .db
        .apply_tasks_change(&ids, write_with(Some(old)), Actor::SYSTEM, |task, _| {
            task.name = "changed".to_string();
            Ok::<(), ()>(())
        })
        .expect("change");

    assert_eq!(outcome, ChangeOutcome::StaleFence);
    assert_eq!(fx.row(&a).name, "a");
    assert_eq!(fx.row(&b).name, "b");
}

#[tokio::test]
async fn apply_tasks_change_should_accept_the_live_fence() {
    let fx = Fixture::new();
    let (_board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let live = grab_fence(&fx, &a).await;

    let outcome = fx
        .db
        .apply_tasks_change(
            std::slice::from_ref(&a),
            write_with(Some(live)),
            Actor::SYSTEM,
            |task, _| {
                task.name = "changed".to_string();
                Ok::<(), ()>(())
            },
        )
        .expect("change");

    assert_eq!(outcome, ChangeOutcome::Changed);
    assert_eq!(fx.row(&a).name, "changed");
}

#[tokio::test]
async fn change_links_logged_should_refuse_a_stale_fence_and_write_nothing() {
    let fx = Fixture::new();
    let (_board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    let hub = fx.task(&columns[0], "hub").await;
    let old = superseded_fence(&fx, &b).await;
    let add = [(LinkKind::Related, hub)];
    let edit = LinkEdit {
        remove: &[],
        add: &add,
        token_id: None,
        owner: None,
    };

    let outcome = fx
        .db
        .change_links_logged(
            &[a.clone(), b.clone()],
            &edit,
            write_with(Some(old)),
            Actor::SYSTEM,
        )
        .expect("links");

    assert_eq!(outcome, ChangeOutcome::StaleFence);
    assert!(fx.row(&a).links.is_empty());
    assert!(fx.row(&b).links.is_empty());
}

const CONVERT_RELATIONS: [&str; 4] = [
    "none",
    "related",
    "parent_depends_on_new",
    "parent_required_by_new",
];

#[must_use]
fn conversion_link<'a>(
    relation: &str,
    parent: &'a str,
    new: &'a str,
) -> Option<(&'a str, LinkKind, &'a str)> {
    match relation {
        "related" => Some((parent, LinkKind::Related, new)),
        "parent_depends_on_new" => Some((parent, LinkKind::BlockedBy, new)),
        "parent_required_by_new" => Some((new, LinkKind::BlockedBy, parent)),
        _ => None,
    }
}

#[tokio::test]
async fn convert_subtask_should_leave_the_parent_unchanged_after_a_takeover() {
    let fx = Fixture::new();
    let (_board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    for relation in CONVERT_RELATIONS {
        // A parent whose lease was taken over after the early fence check
        let parent = fx.task(&columns[0], "parent").await;
        let sub = fx
            .db
            .add_subtask(&parent, "step")
            .expect("subtask")
            .expect("parent");
        let new = fx.task(&columns[0], "step").await;
        let old = superseded_fence(&fx, &parent).await;
        let parent_before = fx.row(&parent);
        let new_before = fx.row(&new);
        let link = conversion_link(relation, &parent, &new);

        // The conversion write with the old fence
        let outcome = fx
            .db
            .link_and_change_task(&parent, link, None, Actor::SYSTEM, Some(old), |task| {
                task.subtasks.retain(|held| held.id != sub.id);
                ((), true)
            })
            .expect("write");

        // Both rows stay as they were
        assert!(matches!(outcome, FencedWrite::StaleFence), "{relation}");
        assert_eq!(fx.row(&parent), parent_before, "{relation}");
        assert_eq!(fx.row(&new), new_before, "{relation}");
    }
}

#[tokio::test]
async fn convert_subtask_should_leave_no_link_when_the_removal_is_refused() {
    let fx = Fixture::new();
    let (_board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    for relation in &CONVERT_RELATIONS[1..] {
        // A subtask deleted from the parent after the new task was made
        let parent = fx.task(&columns[0], "parent").await;
        let sub = fx
            .db
            .add_subtask(&parent, "step")
            .expect("subtask")
            .expect("parent");
        let new = fx.task(&columns[0], "step").await;
        assert!(fx.db.remove_subtask(&parent, &sub.id).expect("remove"));
        let parent_before = fx.row(&parent);
        let new_before = fx.row(&new);
        let link = conversion_link(relation, &parent, &new);

        // The conversion write, whose removal finds nothing
        let outcome = fx
            .db
            .link_and_change_task(&parent, link, None, Actor::SYSTEM, None, |task| {
                let Some(index) = task.subtasks.iter().position(|held| held.id == sub.id) else {
                    return ((), false);
                };
                task.subtasks.remove(index);
                ((), true)
            })
            .expect("write");

        // No link is left on either task
        assert!(
            matches!(outcome, FencedWrite::Written(LinkedChange::Unchanged(()))),
            "{relation}"
        );
        assert_eq!(fx.row(&parent), parent_before, "{relation}");
        assert_eq!(fx.row(&new), new_before, "{relation}");
    }
}

#[tokio::test]
async fn link_and_change_task_should_write_nothing_when_the_link_is_refused() {
    let fx = Fixture::new();
    let (_board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);

    // A parent and a link to a task that does not exist
    let parent = fx.task(&columns[0], "parent").await;
    let parent_before = fx.row(&parent);
    let link = Some((parent.as_str(), LinkKind::Related, "missing"));

    // The write whose link is refused
    let outcome = fx
        .db
        .link_and_change_task(&parent, link, None, Actor::SYSTEM, None, |task| {
            task.name = "changed".to_string();
            ((), true)
        })
        .expect("write");

    // Nothing changed on the parent
    assert!(matches!(
        outcome,
        FencedWrite::Written(LinkedChange::LinkFailed)
    ));
    assert_eq!(fx.row(&parent), parent_before);
}

#[tokio::test]
async fn link_and_change_task_should_commit_the_link_and_the_change_together() {
    let fx = Fixture::new();
    let (_board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    for relation in &CONVERT_RELATIONS[1..] {
        // A parent with the live fence
        let parent = fx.task(&columns[0], "parent").await;
        let new = fx.task(&columns[0], "step").await;
        let live = grab_fence(&fx, &parent).await;
        let link = conversion_link(relation, &parent, &new);

        // The conversion write with it
        let outcome = fx
            .db
            .link_and_change_task(&parent, link, None, Actor::SYSTEM, Some(live), |task| {
                task.name = "changed".to_string();
                ((), true)
            })
            .expect("write");

        assert!(
            matches!(outcome, FencedWrite::Written(LinkedChange::Committed(()))),
            "{relation}"
        );

        // The task that holds the link, as the relation says, and the change
        assert_eq!(fx.row(&parent).name, "changed", "{relation}");
        let (holder, other, kind) = match *relation {
            "related" => (&parent, &new, LinkKind::Related),
            "parent_depends_on_new" => (&parent, &new, LinkKind::BlockedBy),
            _ => (&new, &parent, LinkKind::BlockedBy),
        };
        let held = fx.row(holder).links;
        assert_eq!(held.len(), 1, "{relation}");
        assert_eq!(held[0].kind, kind, "{relation}");
        assert_eq!(&held[0].target_id, other, "{relation}");
        assert_eq!(fx.row(other).links.len(), 0, "{relation}");
    }
}

#[tokio::test]
async fn delete_tasks_logged_should_refuse_a_stale_fence_and_leave_the_tasks() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    let old = superseded_fence(&fx, &b).await;

    let outcome = fx
        .db
        .delete_tasks_logged(&[a, b], write_with(Some(old)), Actor::SYSTEM)
        .expect("delete");

    assert_eq!(outcome, BulkDeleted::StaleFence);
    assert_eq!(fx.cell(&board, &columns[0]), ["a", "b"]);
}

#[tokio::test]
async fn move_tasks_logged_should_refuse_a_stale_fence_and_move_nothing() {
    let fx = Fixture::new();
    let (board, columns) = fx.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
    let a = fx.task(&columns[0], "a").await;
    let b = fx.task(&columns[0], "b").await;
    let old = superseded_fence(&fx, &b).await;
    let run = BulkMove {
        write: write_with(Some(old)),
        wip: WipCheck::Enforce,
    };

    let outcome = fx
        .db
        .move_tasks_logged(&[a, b], &columns[1], None, 0.0, run, Actor::SYSTEM)
        .expect("move");

    assert_eq!(outcome.outcome, MoveOutcome::StaleFence);
    assert!(outcome.over.is_empty());
    assert_eq!(fx.cell(&board, &columns[0]), ["a", "b"]);
    assert!(fx.cell(&board, &columns[1]).is_empty());
}
