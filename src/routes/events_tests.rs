use std::collections::BTreeSet;
use std::fs;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use tower::ServiceExt;

use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{Reply, TEST_DONE_COLUMN, TEST_TODO_COLUMN, call, held_disk};
use super::{MAX_EVENTS_PER_REPLY, REQUEST_TIMEOUT_SECS, router};
use crate::auth::new_api_token_record;
use crate::db::support::{with_disk, with_limits};
use crate::db::{AccountSlot, Db, NewTaskPlacement, WipCheck};
use crate::limit::Limits;
use crate::models::{
    API_TOKEN_ACTOR, AccountId, Actor, ActorKind, AuthScope, BoardAccess, InstanceMode,
    ParentToken, RateLimits, RoleStamp,
};
use crate::permissions::Permission;
use crate::{AppState, BODY_LIMIT_BYTES, markdown};

/// Seconds a test waits for a reply that should come at once.
const PROMPT_SECS: u64 = 5;

/// What a wait answered.
struct Answer {
    status: StatusCode,
    body: Value,
}

/// Sends a GET as `token` and returns the answer.
async fn send(app: Router, token: String, uri: String) -> Answer {
    let request = Request::builder()
        .method("GET")
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .expect("request");
    let response = app.oneshot(request).await.expect("oneshot");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), BODY_LIMIT_BYTES)
        .await
        .expect("body");
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Answer { status, body }
}

/// An instance with an admin who owns a board and a member who owns none.
struct Fixture {
    _dir: tempfile::TempDir,
    db: Db,
    app: Router,
    /// The state `app` serves, which shares its wait slots.
    state: AppState,
    admin: AccountId,
    board: String,
    todo: String,
    done: String,
    /// The admin's `work` token, named `agent-1`.
    work: String,
    /// The admin's `read` token.
    read: String,
    /// The member's `work` token.
    member: String,
}

impl Fixture {
    fn new() -> Self {
        Self::with_limits(unthrottled_limits())
    }

    fn with_limits(limits: Limits) -> Self {
        Self::build(limits, None)
    }

    fn throttled(rates: RateLimits) -> Self {
        Self::build(Limits::new(), Some(rates))
    }

    fn build(limits: Limits, rates: Option<RateLimits>) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("events.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        db.apply_mode(InstanceMode::Multi).expect("mode");
        let admin = db.create_user("admin").expect("admin");
        let member = db.create_user("bob").expect("member");
        let token = |account: &AccountId, name: &str, scope: AuthScope| {
            let (record, raw) = new_api_token_record(account, name, scope, None);
            db.create_api_token(&record).expect("token");
            raw
        };
        let board = db.create_board(&admin, "Events").expect("board");
        let todo = db
            .create_column(&board, TEST_TODO_COLUMN, None)
            .expect("column");
        let done = db
            .create_column(&board, TEST_DONE_COLUMN, None)
            .expect("column");
        let state = with_limits(
            with_disk(
                AppState::new(db.clone(), None, passkey_mode()),
                held_disk(&db),
            )
            .with_mode(InstanceMode::Multi),
            limits,
        );
        if let Some(rates) = rates {
            state.limits.apply(&rates);
        }
        Self {
            work: token(&admin, "agent-1", AuthScope::Work),
            read: token(&admin, "reader", AuthScope::Read),
            member: token(&member, "bob-agent", AuthScope::Work),
            app: router(state.clone()),
            state,
            _dir: dir,
            db,
            admin,
            board,
            todo,
            done,
        }
    }

    fn uri(&self, query: &str) -> String {
        format!("/api/boards/{}/events/wait?{query}", self.board)
    }

    /// Waits as `token` in a task of its own.
    fn wait(&self, token: &str, query: &str) -> JoinHandle<Answer> {
        tokio::spawn(send(self.app.clone(), token.to_string(), self.uri(query)))
    }

    /// Waits as `token` and returns the answer.
    async fn get(&self, token: &str, query: &str) -> Answer {
        send(self.app.clone(), token.to_string(), self.uri(query)).await
    }

    /// Writes an event by creating a task as a person, and returns its id.
    fn add_task(&self, name: &str) -> String {
        let person = Actor {
            name: "admin",
            token_name: None,
            kind: ActorKind::User,
            parent_token: None,
            stamp: None,
        };
        let row = Db::new_task_row(&self.todo, None, name, 0, None);
        self.db
            .insert_task_checked(row, NewTaskPlacement::Bottom, person, WipCheck::Force)
            .expect("task")
            .expect("fields")
            .id
    }
}

/// Lets the tasks the test spawned run up to their first wait.
async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

/// Times [`parked`] checks the admin's wait slot before it gives up.
const PARK_POLL_LIMIT: u32 = 500;
/// Milliseconds [`parked`] waits between checks.
const PARK_POLL_EVERY_MS: u64 = 10;

/// Waits, in real time, until the admin holds `count` open waits. The handler takes its slot and
/// parks with no await between, so a taken permit means the wait has read once and parked.
async fn parked(fx: &Fixture, count: usize) {
    let slot = fx.state.account_slot(AccountSlot::Wait, fx.admin.as_str());
    for _ in 0..PARK_POLL_LIMIT {
        if AccountSlot::Wait.per_account() - slot.available_permits() >= count {
            return;
        }
        tokio::time::sleep(Duration::from_millis(PARK_POLL_EVERY_MS)).await;
    }
    panic!("{count} waits never parked");
}

/// Returns the answer of `wait`, which must come within [`PROMPT_SECS`].
async fn reply(wait: JoinHandle<Answer>) -> Answer {
    tokio::time::timeout(Duration::from_secs(PROMPT_SECS), wait)
        .await
        .expect("a prompt reply")
        .expect("task")
}

fn kinds(answer: &Answer) -> Vec<&str> {
    answer.body["events"]
        .as_array()
        .expect("events")
        .iter()
        .map(|event| event["kind"].as_str().expect("kind"))
        .collect()
}

#[tokio::test]
async fn a_wait_with_no_after_should_answer_at_once_with_the_current_cursor() {
    let fx = Fixture::new();
    let fresh = reply(fx.wait(&fx.work, "")).await;
    assert_eq!(fresh.status, StatusCode::OK, "{}", fresh.body);
    assert_eq!(fresh.body, json!({"events": [], "cursor": "0"}));
    fx.add_task("One");
    fx.add_task("Two");
    let later = reply(fx.wait(&fx.work, "kinds=task_moved")).await;
    assert_eq!(later.body, json!({"events": [], "cursor": "2"}));
}

#[tokio::test]
async fn a_wait_should_return_at_once_with_events_after_the_cursor() {
    let fx = Fixture::new();
    let task = fx.add_task("One");
    let got = reply(fx.wait(&fx.work, "after=0")).await;
    assert_eq!(got.status, StatusCode::OK, "{}", got.body);
    assert_eq!(got.body["cursor"], "1");
    let event = &got.body["events"][0];
    assert_eq!(event["cursor"], "1");
    assert_eq!(event["kind"], "task_added");
    assert_eq!(event["task_id"], task.as_str());
    assert_eq!(event["column_id"], fx.todo.as_str());
    assert_eq!(event["actor_kind"], "user");
    assert_eq!(event["token_name"], Value::Null);
    assert!(event["at"].as_str().is_some_and(|at| at.contains('T')));
    assert!(event.get("from_column_id").is_none());
}

#[tokio::test]
async fn a_wait_should_wake_when_an_event_is_written() {
    let fx = Fixture::new();
    let waiting = fx.wait(&fx.work, "after=0&timeout=60");
    settle().await;
    assert!(!waiting.is_finished(), "nothing to report yet");
    let task = fx.add_task("Wake");
    let got = reply(waiting).await;
    assert_eq!(got.status, StatusCode::OK, "{}", got.body);
    assert_eq!(kinds(&got), ["task_added"]);
    assert_eq!(got.body["events"][0]["task_id"], task.as_str());
    assert_eq!(got.body["cursor"], "1");
}

#[tokio::test]
async fn a_wait_should_report_a_move_with_the_column_it_left() {
    let fx = Fixture::new();
    let task = fx.add_task("Move");
    let waiting = fx.wait(&fx.work, "after=1&kinds=task_moved");
    settle().await;
    let body = json!({"column_id": fx.done, "position": 0});
    let auth = format!("Bearer {}", fx.work);
    let moved = call(
        &fx.app,
        "POST",
        &format!("/api/tasks/{task}/move"),
        &[("authorization", &auth)],
        Some(body),
    )
    .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    let got = reply(waiting).await;
    let event = &got.body["events"][0];
    assert_eq!(event["kind"], "task_moved");
    assert_eq!(event["from_column_id"], fx.todo.as_str());
    assert_eq!(event["column_id"], fx.done.as_str());
    assert_eq!(event["actor_kind"], "api_token");
    assert_eq!(event["token_name"], "agent-1");
}

#[tokio::test]
async fn a_wait_should_report_a_deleted_task_and_an_edited_comment() {
    let fx = Fixture::new();
    let task = fx.add_task("Talk");
    let auth = format!("Bearer {}", fx.work);
    let posted = call(
        &fx.app,
        "POST",
        &format!("/api/tasks/{task}/comments"),
        &[("authorization", &auth)],
        Some(json!({"body": "hello"})),
    )
    .await;
    assert_eq!(posted.status, StatusCode::OK, "{}", posted.body);

    // Edit the comment, then delete the task
    let comment = posted.body["id"].as_str().expect("comment id");
    let edited = call(
        &fx.app,
        "PATCH",
        &format!("/api/tasks/{task}/comments/{comment}"),
        &[("authorization", &auth)],
        Some(json!({"body": "hello again"})),
    )
    .await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.body);
    let person = Actor {
        name: "admin",
        token_name: None,
        kind: ActorKind::User,
        parent_token: None,
        stamp: None,
    };
    assert!(fx.db.delete_task(&task, person).expect("delete"));

    let got = fx
        .get(&fx.work, "after=2&kinds=comment_edited,task_deleted")
        .await;
    assert_eq!(kinds(&got), ["comment_edited", "task_deleted"]);
    assert_eq!(got.body["events"][0]["comment_id"], comment);
    assert_eq!(got.body["events"][1]["task_id"], task.as_str());
}

#[tokio::test]
async fn a_wait_should_refuse_an_unknown_kind_and_name_the_new_ones() {
    let fx = Fixture::new();
    let got = fx.get(&fx.work, "kinds=nonsense").await;
    assert_eq!(got.status, StatusCode::BAD_REQUEST, "{}", got.body);
    let text = got.body.to_string();
    assert!(
        text.contains("task_deleted") && text.contains("comment_edited"),
        "{text}"
    );
}

#[tokio::test]
async fn a_wait_should_report_who_commented_and_skip_kinds_it_was_not_asked_for() {
    let fx = Fixture::new();
    let task = fx.add_task("Talk");
    let waiting = fx.wait(&fx.work, "after=1&kinds=comment_added");
    settle().await;
    fx.db
        .set_task_labels(&task, &["urgent".to_string()])
        .expect("labels");
    settle().await;
    assert!(!waiting.is_finished(), "a label change is not a comment");
    let auth = format!("Bearer {}", fx.work);
    let posted = call(
        &fx.app,
        "POST",
        &format!("/api/tasks/{task}/comments"),
        &[("authorization", &auth)],
        Some(json!({"body": "hello"})),
    )
    .await;
    assert_eq!(posted.status, StatusCode::OK, "{}", posted.body);
    let got = reply(waiting).await;
    assert_eq!(kinds(&got), ["comment_added"]);
    let event = &got.body["events"][0];
    assert_eq!(event["comment_id"], posted.body["id"]);
    assert_eq!(event["actor_kind"], "api_token");
    assert_eq!(event["token_name"], "agent-1");
    assert_eq!(got.body["cursor"], "3", "the skipped label event is passed");
}

#[tokio::test]
async fn board_events_should_name_the_parent_token() {
    let fx = Fixture::new();

    // Add one task as a child token and one as a person
    let parent = ParentToken {
        id: "lead-id".to_string(),
        name: "lead".to_string(),
    };
    let child = Actor {
        name: API_TOKEN_ACTOR,
        token_name: Some("kid"),
        kind: ActorKind::ApiToken,
        parent_token: Some(&parent),
        stamp: None,
    };
    let row = Db::new_task_row(&fx.todo, None, "By a child", 0, None);
    fx.db
        .insert_task_checked(row, NewTaskPlacement::Bottom, child, WipCheck::Force)
        .expect("task")
        .expect("fields");
    fx.add_task("By a person");

    // Only the child's event in the wait reply names its parent
    let got = fx.get(&fx.work, "after=0").await;
    assert_eq!(got.status, StatusCode::OK, "{}", got.body);
    let events = got.body["events"].as_array().expect("events");
    assert_eq!(events.len(), 2);
    assert_eq!(
        events[0]["parent_token"],
        json!({"id": "lead-id", "name": "lead"})
    );
    assert!(
        !events[1]
            .as_object()
            .expect("event")
            .contains_key("parent_token"),
        "{}",
        events[1]
    );
}

#[tokio::test]
async fn board_event_should_flatten_the_role_stamp() {
    let fx = Fixture::new();
    let stamp = RoleStamp {
        role_id: Some("role-1".to_string()),
        role_name: Some("Builder".to_string()),
        label: Some("agent-3".to_string()),
    };
    let actor = Actor {
        name: API_TOKEN_ACTOR,
        token_name: Some("kid"),
        kind: ActorKind::ApiToken,
        parent_token: None,
        stamp: Some(&stamp),
    };
    let row = Db::new_task_row(&fx.todo, None, "By a role", 0, None);
    let task = fx
        .db
        .insert_task_checked(row, NewTaskPlacement::Bottom, actor, WipCheck::Force)
        .expect("task")
        .expect("fields");

    let got = fx.get(&fx.work, "after=0").await;
    assert_eq!(got.status, StatusCode::OK, "{}", got.body);
    let event = &got.body["events"][0];
    assert_eq!(
        event,
        &json!({
            "cursor": "1",
            "kind": "task_added",
            "task_id": task.id,
            "column_id": fx.todo,
            "actor_kind": "api_token",
            "token_name": "kid",
            "role_id": "role-1",
            "role_name": "Builder",
            "label": "agent-3",
            "at": event["at"],
        })
    );
}

#[tokio::test]
async fn board_event_should_omit_an_absent_role_stamp() {
    let fx = Fixture::new();
    let actor = Actor {
        name: API_TOKEN_ACTOR,
        token_name: Some("plain"),
        kind: ActorKind::ApiToken,
        parent_token: None,
        stamp: None,
    };
    let row = Db::new_task_row(&fx.todo, None, "By a plain token", 0, None);
    let task = fx
        .db
        .insert_task_checked(row, NewTaskPlacement::Bottom, actor, WipCheck::Force)
        .expect("task")
        .expect("fields");

    let got = fx.get(&fx.work, "after=0").await;
    assert_eq!(got.status, StatusCode::OK, "{}", got.body);
    let event = &got.body["events"][0];
    assert_eq!(
        event,
        &json!({
            "cursor": "1",
            "kind": "task_added",
            "task_id": task.id,
            "column_id": fx.todo,
            "actor_kind": "api_token",
            "token_name": "plain",
            "at": event["at"],
        })
    );
}

#[tokio::test]
async fn a_wait_should_report_what_an_update_changed() {
    let fx = Fixture::new();
    let task = fx.add_task("Old");
    let waiting = fx.wait(&fx.work, "after=1&kinds=task_updated");
    settle().await;
    let auth = format!("Bearer {}", fx.work);
    let patched = call(
        &fx.app,
        "PATCH",
        &format!("/api/tasks/{task}"),
        &[("authorization", &auth)],
        Some(json!({"name": "New", "size": 2, "labels": ["a"]})),
    )
    .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
    let event = reply(waiting).await.body["events"][0].clone();
    assert_eq!(event["kind"], "task_updated");
    assert_eq!(event["name"], "New");
    assert_eq!(event["size"], 2);
    assert_eq!(event["labels_added"], json!(["a"]));
    assert!(event.get("labels_removed").is_none());
    assert_eq!(event["token_name"], "agent-1");
}

#[tokio::test]
async fn a_wait_should_answer_200_with_no_events_when_the_timeout_passes() {
    let fx = Fixture::new();
    fx.add_task("One");
    let started = Instant::now();
    let got = reply(fx.wait(&fx.work, "after=1&timeout=1")).await;
    assert_eq!(got.status, StatusCode::OK, "{}", got.body);
    assert_eq!(got.body, json!({"events": [], "cursor": "1"}));
    assert!(started.elapsed() >= Duration::from_millis(900));
}

#[tokio::test]
async fn a_cursor_the_board_cannot_resume_should_answer_410_with_the_oldest() {
    let fx = Fixture::new();
    fx.add_task("One");
    let gone = fx.get(&fx.work, "after=99").await;
    assert_eq!(gone.status, StatusCode::GONE, "{}", gone.body);
    assert_eq!(gone.body["code"], "cursor_expired");
    assert_eq!(gone.body["oldest_cursor"], "0");
    assert!(gone.body["message"].is_string());
}

#[tokio::test]
async fn a_bad_parameter_should_answer_400() {
    let fx = Fixture::new();
    for query in [
        "after=abc",
        "after=-1",
        "kinds=task_added,nope",
        "timeout=soon",
        "timeout=-5",
    ] {
        let bad = fx.get(&fx.work, query).await;
        assert_eq!(bad.status, StatusCode::BAD_REQUEST, "{query}: {}", bad.body);
        assert_eq!(bad.body["code"], "invalid_request", "{query}");
    }
}

#[tokio::test]
async fn another_accounts_board_should_answer_404() {
    let fx = Fixture::new();
    let other = fx.get(&fx.member, "after=0").await;
    assert_eq!(other.status, StatusCode::NOT_FOUND, "{}", other.body);
    let none = fx.get(&fx.member, "").await;
    assert_eq!(none.status, StatusCode::NOT_FOUND, "{}", none.body);
}

#[tokio::test]
async fn read_and_work_tokens_should_wait() {
    let fx = Fixture::new();
    for token in [&fx.read, &fx.work] {
        let got = fx.get(token, "after=0&timeout=0").await;
        assert_eq!(got.status, StatusCode::OK, "{}", got.body);
    }
}

#[tokio::test]
async fn a_token_should_hold_only_so_many_waits_and_a_hang_up_should_free_one() {
    let fx = Fixture::new();
    let held: Vec<_> = (0..AppState::WAITS_PER_TOKEN_AT_ONCE)
        .map(|_| fx.wait(&fx.work, "after=0&timeout=300"))
        .collect();
    settle().await;
    assert!(held.iter().all(|wait| !wait.is_finished()));
    let refused = fx.get(&fx.work, "after=0&timeout=0").await;
    assert_eq!(
        refused.status,
        StatusCode::TOO_MANY_REQUESTS,
        "{}",
        refused.body
    );
    assert_eq!(refused.body["code"], "too_many_waits");
    let no_start = fx.get(&fx.work, "").await;
    assert_eq!(
        no_start.status,
        StatusCode::OK,
        "a wait that never starts holds no slot"
    );

    held[0].abort();
    settle().await;
    let freed = fx.get(&fx.work, "after=0&timeout=0").await;
    assert_eq!(freed.status, StatusCode::OK, "{}", freed.body);
    for wait in &held {
        wait.abort();
    }
}

#[tokio::test]
async fn an_account_should_hold_only_so_many_waits_across_its_tokens() {
    let fx = Fixture::new();
    let tokens: Vec<String> = (0..AppState::WAITS_PER_ACCOUNT_AT_ONCE
        / AppState::WAITS_PER_TOKEN_AT_ONCE)
        .map(|n| {
            let (record, raw) =
                new_api_token_record(&fx.admin, &format!("extra-{n}"), AuthScope::Work, None);
            fx.db.create_api_token(&record).expect("token");
            raw
        })
        .collect();
    let mut held = Vec::new();
    for token in &tokens {
        for _ in 0..AppState::WAITS_PER_TOKEN_AT_ONCE {
            held.push(fx.wait(token, "after=0&timeout=300"));
        }
    }
    settle().await;
    assert!(held.iter().all(|wait| !wait.is_finished()));
    let refused = fx.get(&fx.work, "after=0&timeout=0").await;
    assert_eq!(
        refused.status,
        StatusCode::TOO_MANY_REQUESTS,
        "{}",
        refused.body
    );
    assert_eq!(refused.body["code"], "too_many_waits");
    for wait in &held {
        wait.abort();
    }
}

#[tokio::test(start_paused = true)]
async fn a_wait_should_outlast_the_request_timeout_and_end_at_its_own() {
    let fx = Fixture::new();
    let waiting = fx.wait(&fx.work, "after=0&timeout=300");
    settle().await;
    tokio::time::advance(Duration::from_secs(REQUEST_TIMEOUT_SECS + 1)).await;
    settle().await;
    assert!(!waiting.is_finished(), "cut off by the ordinary timeout");
    tokio::time::advance(Duration::from_secs(300)).await;
    let got = reply(waiting).await;
    assert_eq!(got.status, StatusCode::OK, "{}", got.body);
    assert_eq!(got.body, json!({"events": [], "cursor": "0"}));
}

#[tokio::test]
async fn a_move_to_another_board_should_name_the_right_column_on_each_board() {
    let fx = Fixture::new();
    let other = fx.db.create_board(&fx.admin, "Other").expect("board");
    let target = fx
        .db
        .create_column(&other, TEST_TODO_COLUMN, None)
        .expect("column");
    let task = fx.add_task("Travel");
    let uri = |board: &str| format!("/api/boards/{board}/events/wait?after=1&timeout=60");
    let from = tokio::spawn(send(fx.app.clone(), fx.work.clone(), uri(&fx.board)));
    settle().await;
    assert!(!from.is_finished(), "the wait is parked before the move");
    let auth = format!("Bearer {}", fx.work);
    let moved = call(
        &fx.app,
        "POST",
        &format!("/api/tasks/{task}/move"),
        &[("authorization", &auth)],
        Some(json!({"column_id": target, "position": 0})),
    )
    .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    let got = reply(from).await;
    assert_eq!(kinds(&got), ["task_moved"]);
    let left = &got.body["events"][0];
    assert_eq!(left["column_id"], Value::Null);
    assert_eq!(left["from_column_id"], fx.todo.as_str());
    assert_eq!(left["actor_kind"], "api_token");
    let there = send(
        fx.app.clone(),
        fx.work.clone(),
        format!("/api/boards/{other}/events/wait?after=0"),
    )
    .await;
    assert_eq!(kinds(&there), ["task_moved"]);
    let event = &there.body["events"][0];
    assert_eq!(event["column_id"], target.as_str());
    assert_eq!(event["from_column_id"], fx.todo.as_str());
    assert_eq!(event["actor_kind"], "api_token");
    assert_eq!(event["token_name"], "agent-1");
}

#[tokio::test]
async fn a_label_only_edit_by_a_token_should_report_the_token() {
    let fx = Fixture::new();
    let task = fx.add_task("Label");
    let waiting = fx.wait(&fx.work, "after=1&kinds=task_updated");
    settle().await;
    let auth = format!("Bearer {}", fx.work);
    let patched = call(
        &fx.app,
        "PATCH",
        &format!("/api/tasks/{task}"),
        &[("authorization", &auth)],
        Some(json!({"labels": ["urgent"]})),
    )
    .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
    let event = reply(waiting).await.body["events"][0].clone();
    assert_eq!(event["labels_added"], json!(["urgent"]));
    assert_eq!(event["actor_kind"], "api_token");
    assert_eq!(event["token_name"], "agent-1");
}

#[tokio::test]
async fn a_size_only_edit_by_a_token_should_report_the_token() {
    let fx = Fixture::new();
    let task = fx.add_task("Size");
    let waiting = fx.wait(&fx.work, "after=1&kinds=task_updated");
    settle().await;
    let auth = format!("Bearer {}", fx.work);
    let patched = call(
        &fx.app,
        "PATCH",
        &format!("/api/tasks/{task}"),
        &[("authorization", &auth)],
        Some(json!({"size": 4})),
    )
    .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
    let event = reply(waiting).await.body["events"][0].clone();
    assert_eq!(event["size"], 4);
    assert_eq!(event["actor_kind"], "api_token");
    assert_eq!(event["token_name"], "agent-1");
}

#[tokio::test]
async fn zero_timeout_waits_should_never_be_rate_limited() {
    const WAITS: usize = 500;
    let fx = Fixture::throttled(RateLimits {
        token_burst: 100,
        token_per_second: 20,
        ..RateLimits::default()
    });
    fx.add_task("One");
    for round in 0..WAITS {
        let got = fx.get(&fx.work, "after=1&timeout=0").await;
        assert_eq!(got.status, StatusCode::OK, "wait {round}: {}", got.body);
    }
    let auth = format!("Bearer {}", fx.work);
    let mut refused = false;
    for _ in 0..WAITS {
        let read = call(
            &fx.app,
            "GET",
            "/api/v1/auth/whoami",
            &[("authorization", &auth)],
            None,
        )
        .await;
        refused |= read.status == StatusCode::TOO_MANY_REQUESTS;
    }
    assert!(refused, "the limiter still counts other requests");
}

#[tokio::test]
async fn a_browser_edit_should_report_a_user() {
    let fx = Fixture::new();
    let task = fx.add_task("Label");
    let waiting = fx.wait(&fx.work, "after=1&kinds=task_updated");
    settle().await;
    let cookie = format!(
        "session={}",
        fx.db.create_session(&fx.admin, "").expect("session")
    );
    let patched = call(
        &fx.app,
        "PATCH",
        &format!("/api/tasks/{task}"),
        &[("cookie", &cookie)],
        Some(json!({"labels": ["urgent"]})),
    )
    .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
    let event = reply(waiting).await.body["events"][0].clone();
    assert_eq!(event["actor_kind"], "user");
    assert_eq!(event["token_name"], Value::Null);
}

#[tokio::test]
async fn a_wait_should_still_refuse_a_bad_token_when_the_limiter_skips_it() {
    let fx = Fixture::with_limits(Limits::new());
    let invalid = fx.get("pomb_not_a_token", "after=1&timeout=0").await;
    assert_eq!(invalid.status, StatusCode::UNAUTHORIZED, "{}", invalid.body);
    let outsider = fx.get(&fx.member, "after=1&timeout=0").await;
    assert_eq!(outsider.status, StatusCode::NOT_FOUND, "{}", outsider.body);
}

const CHECKLIST: &str = "- [ ] one\n- [ ] two\n";

async fn patch_description(fx: &Fixture, task: &str) -> Reply {
    let auth = format!("Bearer {}", fx.work);
    call(
        &fx.app,
        "PATCH",
        &format!("/api/tasks/{task}"),
        &[("authorization", &auth)],
        Some(json!({"description": CHECKLIST})),
    )
    .await
}

#[tokio::test]
async fn a_description_edit_should_wake_a_task_updated_wait() {
    let fx = Fixture::new();
    let task = fx.add_task("Text");
    let waiting = fx.wait(&fx.work, "after=1&kinds=task_updated");
    settle().await;
    let patched = patch_description(&fx, &task).await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
    let got = reply(waiting).await;
    assert_eq!(kinds(&got), ["task_updated"]);
    let event = &got.body["events"][0];
    assert_eq!(event["task_id"], task.as_str());
    assert!(event.get("name").is_none());
    assert!(event.get("size").is_none());
    assert!(event.get("labels_added").is_none());
    assert_eq!(event["token_name"], "agent-1");
}

#[tokio::test]
async fn ticking_a_box_should_wake_a_task_updated_wait() {
    let fx = Fixture::new();
    let task = fx.add_task("Plan");
    let patched = patch_description(&fx, &task).await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
    let waiting = fx.wait(&fx.work, "after=2&kinds=task_updated");
    settle().await;
    let auth = format!("Bearer {}", fx.work);
    let ticked = call(
        &fx.app,
        "POST",
        &format!("/api/tasks/{task}/checklist/1"),
        &[("authorization", &auth)],
        Some(json!({"checked": true, "description_hash": markdown::hash(CHECKLIST)})),
    )
    .await;
    assert_eq!(ticked.status, StatusCode::OK, "{}", ticked.body);
    let got = reply(waiting).await;
    assert_eq!(kinds(&got), ["task_updated"]);
    assert_eq!(got.body["events"][0]["task_id"], task.as_str());
    assert!(got.body["events"][0].get("name").is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn a_board_event_wait_should_hold_no_read_transaction() {
    const TASKS: usize = 40;
    const SETTLE_ROUNDS: usize = 6;
    const PARKED_ROUNDS: usize = 18;
    const SLACK_BYTES: u64 = 2 * 1024 * 1024;
    let fx = Fixture::new();
    let file_bytes = || fs::metadata(fx.db.path()).expect("file").len();
    let tasks: Vec<String> = (0..TASKS)
        .map(|index| fx.add_task(&format!("Task {index}")))
        .collect();

    // Rewrite every task with fresh text
    let rewrite = |round: usize| {
        let letter = char::from(b'a' + u8::try_from(round % 26).expect("letter"));
        let text = letter.to_string().repeat(16 * 1024);
        for task in &tasks {
            fx.db
                .update_task(task, None, Some(&text), None, None)
                .expect("edit");
        }
    };

    // Settle the file size before any wait is parked
    for round in 0..SETTLE_ROUNDS {
        rewrite(round);
    }
    let settled = file_bytes();

    // Park a wait for a kind that never fires
    let cursor = fx.get(&fx.work, "").await.body["cursor"]
        .as_str()
        .expect("cursor")
        .to_string();
    let waiting = fx.wait(
        &fx.work,
        &format!("after={cursor}&kinds=comment_added&timeout=60"),
    );
    parked(&fx, 1).await;

    // Rewrite with no await, so the parked wait cannot wake and only its first read pins the file
    for round in SETTLE_ROUNDS..SETTLE_ROUNDS + PARKED_ROUNDS {
        rewrite(round);
    }

    // The file must not have grown past the slack
    let grown = file_bytes();
    assert!(
        grown <= settled + SLACK_BYTES,
        "the file grew from {settled} to {grown} bytes while a wait was parked"
    );
    waiting.abort();
}

/// Renames `task` through the API as the admin's work token.
async fn rename(fx: &Fixture, task: &str, name: &str) {
    let auth = format!("Bearer {}", fx.work);
    let patched = call(
        &fx.app,
        "PATCH",
        &format!("/api/tasks/{task}"),
        &[("authorization", &auth)],
        Some(json!({"name": name})),
    )
    .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
}

/// Writes board events 1 to 5, where task One owns 1, 3 and 5 and task Two owns 2 and 4, and
/// returns the id of One.
async fn interleaved_tasks(fx: &Fixture) -> String {
    let one = fx.add_task("One");
    let two = fx.add_task("Two");
    rename(fx, &one, "One renamed").await;
    rename(fx, &two, "Two renamed").await;
    rename(fx, &one, "One again").await;
    one
}

#[tokio::test]
async fn task_events_should_list_only_its_task() {
    let fx = Fixture::new();
    let one = interleaved_tasks(&fx).await;
    let uri = |query: &str| format!("/api/tasks/{one}/events{query}");
    let all = send(fx.app.clone(), fx.work.clone(), uri("?after=0")).await;
    assert_eq!(all.status, StatusCode::OK, "{}", all.body);
    assert_eq!(kinds(&all), ["task_added", "task_updated", "task_updated"]);
    let cursors: Vec<&str> = all.body["events"]
        .as_array()
        .expect("events")
        .iter()
        .map(|event| event["cursor"].as_str().expect("cursor"))
        .collect();
    assert_eq!(cursors, ["1", "3", "5"]);
    assert_eq!(all.body["cursor"], "5");
    assert!(
        all.body["events"]
            .as_array()
            .expect("events")
            .iter()
            .all(|event| event["task_id"] == one.as_str())
    );
}

#[tokio::test]
async fn task_events_should_resume_from_a_cursor_and_keep_the_board_cursors() {
    let fx = Fixture::new();
    let one = interleaved_tasks(&fx).await;
    let uri = |query: &str| format!("/api/tasks/{one}/events{query}");

    // A cursor resumes after it, and the board route resumes from the same cursor
    let rest = send(fx.app.clone(), fx.work.clone(), uri("?after=3")).await;
    assert_eq!(kinds(&rest), ["task_updated"]);
    assert_eq!(rest.body["cursor"], "5");
    let none = send(fx.app.clone(), fx.work.clone(), uri("?after=5")).await;
    assert_eq!(none.body, json!({"events": [], "cursor": "5"}));
    let board = fx.get(&fx.work, "after=3&timeout=0").await;
    assert_eq!(kinds(&board), ["task_updated", "task_updated"]);

    // A kind filter keeps the cursor of the last event read
    let added = send(
        fx.app.clone(),
        fx.work.clone(),
        uri("?after=0&kinds=task_added"),
    )
    .await;
    assert_eq!(kinds(&added), ["task_added"]);
    assert_eq!(added.body["cursor"], "5");

    // No cursor answers at once with the board's current one
    let fresh = send(fx.app.clone(), fx.work.clone(), uri("")).await;
    assert_eq!(fresh.body, json!({"events": [], "cursor": "5"}));
}

#[tokio::test]
async fn task_events_should_refuse_an_expired_cursor_and_bad_queries() {
    let fx = Fixture::new();
    let one = interleaved_tasks(&fx).await;
    let uri = |query: &str| format!("/api/tasks/{one}/events{query}");

    // A cursor past the log expires, and a bad one is refused
    let gone = send(fx.app.clone(), fx.work.clone(), uri("?after=99")).await;
    assert_eq!(gone.status, StatusCode::GONE, "{}", gone.body);
    assert_eq!(gone.body["code"], "cursor_expired");
    let bad = send(fx.app.clone(), fx.work.clone(), uri("?after=x")).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST, "{}", bad.body);
    let kind = send(fx.app.clone(), fx.work.clone(), uri("?kinds=nonsense")).await;
    assert_eq!(kind.status, StatusCode::BAD_REQUEST, "{}", kind.body);
}

#[tokio::test]
async fn task_events_should_hide_another_accounts_task() {
    let fx = Fixture::new();
    let task = fx.add_task("Private");
    let uri = format!("/api/tasks/{task}/events?after=0");

    // Another account sees the task as missing
    let theirs = send(fx.app.clone(), fx.member.clone(), uri.clone()).await;
    assert_eq!(theirs.status, StatusCode::NOT_FOUND, "{}", theirs.body);

    // An unknown task id is missing too
    let missing = send(
        fx.app.clone(),
        fx.work.clone(),
        "/api/tasks/nope/events?after=0".to_string(),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "{}", missing.body);

    // The owner reads the task's events
    let own = send(fx.app.clone(), fx.work.clone(), uri).await;
    assert_eq!(own.status, StatusCode::OK, "{}", own.body);
    assert_eq!(kinds(&own), ["task_added"]);
}

#[tokio::test]
async fn task_events_should_refuse_a_token_without_tasks_read() {
    let fx = Fixture::new();
    let task = fx.add_task("Guarded");
    let (mut record, raw) = new_api_token_record(&fx.admin, "boards-only", AuthScope::Read, None);
    record.permissions = BTreeSet::from([Permission::BoardsRead]);
    fx.db.create_api_token(&record).expect("token");
    let uri = format!("/api/tasks/{task}/events?after=0");
    let refused = send(fx.app.clone(), raw, uri.clone()).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    let allowed = send(fx.app.clone(), fx.read.clone(), uri).await;
    assert_eq!(allowed.status, StatusCode::OK, "{}", allowed.body);
}

#[tokio::test]
async fn task_events_should_blank_the_column_a_move_left_outside_the_token_set() {
    let fx = Fixture::new();
    let other = fx.db.create_board(&fx.admin, "Other").expect("board");
    let target = fx
        .db
        .create_column(&other, TEST_TODO_COLUMN, None)
        .expect("column");
    let task = fx.add_task("Travel");
    let auth = format!("Bearer {}", fx.work);
    let moved = call(
        &fx.app,
        "POST",
        &format!("/api/tasks/{task}/move"),
        &[("authorization", &auth)],
        Some(json!({"column_id": target, "position": 0})),
    )
    .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    let (mut record, narrow) = new_api_token_record(&fx.admin, "narrow", AuthScope::Work, None);
    record.boards = BoardAccess::Only(BTreeSet::from([other.clone()]));
    fx.db.create_api_token(&record).expect("token");
    let uri = format!("/api/tasks/{task}/events?after=0");

    // The unrestricted token sees the column the task left
    let full = send(fx.app.clone(), fx.work.clone(), uri.clone()).await;
    assert_eq!(kinds(&full), ["task_moved"]);
    assert_eq!(full.body["events"][0]["from_column_id"], fx.todo.as_str());

    // A token limited to the new board does not
    let limited = send(fx.app.clone(), narrow, uri).await;
    assert_eq!(limited.status, StatusCode::OK, "{}", limited.body);
    assert_eq!(kinds(&limited), ["task_moved"]);
    assert!(limited.body["events"][0].get("from_column_id").is_none());
}

#[tokio::test]
async fn task_events_should_cap_a_page_and_resume_from_the_last_event_read() {
    let fx = Fixture::new();
    let one = fx.add_task("One");
    for round in 0..MAX_EVENTS_PER_REPLY {
        rename(&fx, &one, &format!("Round {round}")).await;
    }
    fx.add_task("Two");
    let uri = |after: usize| format!("/api/tasks/{one}/events?after={after}");
    let first = send(fx.app.clone(), fx.work.clone(), uri(0)).await;
    let count = first.body["events"].as_array().expect("events").len();
    assert_eq!(count, MAX_EVENTS_PER_REPLY);
    assert_eq!(first.body["cursor"], MAX_EVENTS_PER_REPLY.to_string());
    let rest = send(fx.app.clone(), fx.work.clone(), uri(MAX_EVENTS_PER_REPLY)).await;
    assert_eq!(kinds(&rest), ["task_updated"]);
    assert_eq!(rest.body["cursor"], (MAX_EVENTS_PER_REPLY + 2).to_string());
}
