use std::collections::BTreeSet;

use axum::http::StatusCode;
use serde_json::{Value, json};
use tokio::sync::OwnedSemaphorePermit;
use tower::ServiceExt;

use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{
    TEST_BODY_4_MIB_BYTES, TEST_DONE_COLUMN, TEST_SHIPPED_COLUMN, TEST_TODO_COLUMN, held_disk,
    refuse_over_limits,
};
use super::{question_age, router};
use crate::AppState;
use crate::auth::new_api_token_record;
use crate::db::support::{with_disk, with_limits};
use crate::db::{
    ColumnKind, Db, GrabRequest, NewComment, NewTaskPlacement, QuestionGuard, QuestionWrite,
};
use crate::models::{
    AccountId, Actor, ActorKind, AuthScope, BoardRole, CommentQuestion, EscalationTier,
    HistoryKind, LimitMode, NEEDS_HUMAN_LABEL, OwnerHolder, TaskRow, WriterKind,
};

const REVIEW_COLUMN: &str = "Review";
const PARKED_COLUMN: &str = "Parked";
const WAITING_COLUMN: &str = "Waiting";
const CLOSED_COLUMN: &str = "Closed";

/// Edits a valid question to drop or break one part.
type Breaker = Box<dyn Fn(&mut Value)>;

/// The credential a request carries.
#[derive(Copy, Clone)]
enum Caller<'a> {
    Browser,
    Token,
    Lead,
    Header(&'a str, &'a str),
}

/// The body a refused caller gets, plain text for a cookie and JSON for a Bearer request.
enum Refusal {
    Text(&'static str),
    Code(&'static str),
}

fn assert_refusal(refused: &Value, expected: &Refusal) {
    match expected {
        Refusal::Text(text) => {
            let body = refused.as_str().expect("a cookie caller gets plain text");
            assert!(body.contains(text), "{refused}");
        }
        Refusal::Code(code) => assert_eq!(refused["code"], *code, "{refused}"),
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    db: Db,
    user_id: AccountId,
    state: AppState,
    app: axum::Router,
    cookie: String,
    bearer: String,
    lead: String,
    role_lead: String,
    role_reviewer: String,
    bob: String,
    carol: String,
    board_id: String,
    todo: String,
    blocked: String,
    review: String,
    done: String,
}

fn issue_role_token(db: &Db, user_id: &AccountId, board_id: &str, name: &str) -> String {
    let existing = db
        .list_agent_roles(user_id.as_str())
        .expect("roles")
        .into_iter()
        .find(|role| role.name == name);
    let role = existing.unwrap_or_else(|| {
        db.create_agent_role(user_id.as_str(), name, BTreeSet::new(), false)
            .expect("role")
    });
    db.grant_agent_role(user_id.as_str(), &role.id, board_id)
        .expect("grant");
    let (mut record, raw) = new_api_token_record(user_id, name, AuthScope::Work, None);
    record.stamp.role_id = Some(role.id);
    record.stamp.role_name = Some(name.to_string());
    db.create_api_token(&record).expect("role token");
    format!("Bearer {raw}")
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("questions.redb");
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    let user_id = db.create_user("admin").expect("create user");
    let session = db.create_session(&user_id, "").expect("session");
    let (record, raw) = new_api_token_record(&user_id, "agent-7", AuthScope::Work, None);
    db.create_api_token(&record).expect("token");
    let (record, lead) = new_api_token_record(&user_id, "lead-1", AuthScope::Provision, None);
    db.create_api_token(&record).expect("lead token");
    let board_id = db.create_board(&user_id, "Questions").expect("board");
    let role_lead = issue_role_token(&db, &user_id, &board_id, "lead");
    let role_reviewer = issue_role_token(&db, &user_id, &board_id, "reviewer");
    let bob_id = db.create_user("bob").expect("bob");
    db.set_board_member(&board_id, "bob", BoardRole::Member)
        .expect("member");
    let bob = format!(
        "session={}",
        db.create_session(&bob_id, "").expect("bob session")
    );
    let carol_id = db.create_user("carol").expect("carol");
    let carol = format!(
        "session={}",
        db.create_session(&carol_id, "").expect("carol session")
    );
    db.set_board_member(&board_id, "carol", BoardRole::Viewer)
        .expect("viewer");
    let todo = db
        .create_column(&board_id, TEST_TODO_COLUMN, None)
        .expect("column");
    let blocked = db
        .create_column(&board_id, WAITING_COLUMN, None)
        .expect("column");
    let review = db
        .create_column(&board_id, REVIEW_COLUMN, None)
        .expect("column");
    let done = db
        .create_column(&board_id, TEST_SHIPPED_COLUMN, None)
        .expect("column");
    let state = with_limits(
        with_disk(
            AppState::new(db.clone(), None, passkey_mode()),
            held_disk(&db),
        ),
        unthrottled_limits(),
    );
    let app = router(state.clone());
    Fixture {
        _dir: dir,
        db,
        user_id,
        state,
        app,
        cookie: format!("session={session}"),
        bearer: format!("Bearer {raw}"),
        lead: format!("Bearer {lead}"),
        role_lead,
        role_reviewer,
        bob,
        carol,
        board_id,
        todo,
        blocked,
        review,
        done,
    }
}

async fn send(
    fx: &Fixture,
    as_token: Caller<'_>,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("accept", "application/json");
    builder = match as_token {
        Caller::Token => builder.header("authorization", &fx.bearer),
        Caller::Lead => builder.header("authorization", &fx.lead),
        Caller::Browser => builder.header("cookie", &fx.cookie),
        Caller::Header(name, value) => builder.header(name, value),
    };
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

async fn mark_blocked(fx: &Fixture) {
    let (status, view) = send(
        fx,
        Caller::Browser,
        "PUT",
        &format!("/api/boards/{}/config", fx.board_id),
        Some(json!({"blocked_column_id": fx.blocked})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["blocked_column_id"], json!(fx.blocked));
}

async fn card(fx: &Fixture, body: Value) -> String {
    let mut body = body;
    body["column_id"] = json!(fx.todo);
    body["name"] = json!("Card");
    let (status, task) = send(fx, Caller::Browser, "POST", "/api/tasks", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{task}");
    task["id"].as_str().expect("id").to_string()
}

fn question(fx: &Fixture) -> Value {
    json!({
        "text": "Ship the migration now?",
        "choices": [
            {"label": "Ship it", "column_id": fx.done},
            {"label": "Review first", "column_id": fx.review},
        ],
        "recommended": 2,
        "why": "The rollback path is untested",
    })
}

async fn ask(fx: &Fixture, task: &str, question: Value) -> (StatusCode, Value) {
    send(
        fx,
        Caller::Token,
        "POST",
        &format!("/api/tasks/{task}/comments"),
        Some(json!({"question": question})),
    )
    .await
}

async fn answer(
    fx: &Fixture,
    as_token: Caller<'_>,
    task: &str,
    comment: &str,
    body: Value,
) -> (StatusCode, Value) {
    send(
        fx,
        as_token,
        "POST",
        &format!("/api/tasks/{task}/comments/{comment}/answer"),
        Some(body),
    )
    .await
}

async fn detail(fx: &Fixture, task: &str) -> Value {
    let (status, detail) = send(
        fx,
        Caller::Browser,
        "GET",
        &format!("/api/tasks/{task}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    detail
}

async fn comments(fx: &Fixture, task: &str) -> Vec<Value> {
    let (status, list) = send(
        fx,
        Caller::Browser,
        "GET",
        &format!("/api/tasks/{task}/comments"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    list.as_array().expect("comments").clone()
}

fn row(fx: &Fixture, task: &str) -> TaskRow {
    fx.db
        .account(&fx.user_id)
        .task(task)
        .expect("read")
        .expect("task")
        .row()
        .clone()
}

async fn assert_untouched(fx: &Fixture, task: &str, column: &str) {
    let after = detail(fx, task).await;
    assert_eq!(after["column_id"], json!(column), "{after}");
    assert_eq!(after["labels"], json!([]), "{after}");
    assert!(comments(fx, task).await.is_empty());
}

#[tokio::test]
async fn posting_a_question_should_block_the_card_and_label_it_in_one_write() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({"labels": ["backend"]})).await;

    let (status, comment) = ask(&fx, &task, question(&fx)).await;

    assert_eq!(status, StatusCode::OK, "{comment}");
    assert_eq!(comment["kind"], "question");
    assert_eq!(comment["body"], "Ship the migration now?");
    assert_eq!(comment["token_name"], "agent-7");
    assert_eq!(comment["question"]["recommended"], 2);
    assert_eq!(comment["question"]["why"], "The rollback path is untested");
    assert_eq!(
        comment["question"]["choices"][1]["column_id"],
        json!(fx.review)
    );
    assert_eq!(comment["question"]["answer"], Value::Null);
    let after = detail(&fx, &task).await;
    assert_eq!(after["column_id"], json!(fx.blocked), "{after}");
    assert_eq!(
        after["labels"],
        json!(["backend", "needs:human"]),
        "{after}"
    );
    assert_eq!(comments(&fx, &task).await.len(), 1);
    let kinds: Vec<HistoryKind> = row(&fx, &task)
        .history
        .iter()
        .map(|event| event.kind)
        .collect();
    for kind in [
        HistoryKind::CommentAdded,
        HistoryKind::LabelsUpdated,
        HistoryKind::Moved,
    ] {
        assert!(kinds.contains(&kind), "{kind:?} missing from {kinds:?}");
    }
}

#[tokio::test]
async fn a_question_missing_a_part_should_be_refused_naming_it() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    let other = fx.db.create_board(&fx.user_id, "Other").expect("board");
    let foreign = fx
        .db
        .create_column(&other, "Elsewhere", None)
        .expect("column");
    let cases: Vec<(&str, Breaker, &str)> = vec![
        (
            "no text",
            Box::new(|q| {
                q.as_object_mut().unwrap().remove("text");
            }),
            "question.text is required",
        ),
        (
            "blank text",
            Box::new(|q| q["text"] = json!("  ")),
            "question.text is required",
        ),
        (
            "no choices",
            Box::new(|q| {
                q.as_object_mut().unwrap().remove("choices");
            }),
            "question.choices needs between 2 and 10",
        ),
        (
            "one choice",
            Box::new(|q| {
                q["choices"].as_array_mut().unwrap().pop();
            }),
            "question.choices needs between 2 and 10",
        ),
        (
            "no label",
            Box::new(|q| {
                q["choices"][1].as_object_mut().unwrap().remove("label");
            }),
            "question.choices[2].label is required",
        ),
        (
            "unknown column",
            Box::new(|q| q["choices"][0]["column_id"] = json!("nope")),
            "question.choices[1].column_id names a column that is not on this board",
        ),
        (
            "column of another board",
            Box::new({
                let foreign = foreign.clone();
                move |q| q["choices"][1]["column_id"] = json!(foreign)
            }),
            "question.choices[2].column_id names a column that is not on this board",
        ),
        (
            "no recommended",
            Box::new(|q| {
                q.as_object_mut().unwrap().remove("recommended");
            }),
            "question.recommended is required",
        ),
        (
            "recommended past the choices",
            Box::new(|q| q["recommended"] = json!(3)),
            "question.recommended must be a choice number from 1 to 2",
        ),
        (
            "recommended zero",
            Box::new(|q| q["recommended"] = json!(0)),
            "question.recommended must be a choice number from 1 to 2",
        ),
        (
            "no why",
            Box::new(|q| {
                q.as_object_mut().unwrap().remove("why");
            }),
            "question.why is required",
        ),
    ];
    for (name, break_it, message) in cases {
        let mut broken = question(&fx);
        break_it(&mut broken);
        let (status, body) = ask(&fx, &task, broken).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {body}");
        let text = body["message"].as_str().unwrap_or_default();
        assert!(text.contains(message), "{name}: {body}");
        assert_untouched(&fx, &task, &fx.todo).await;
    }

    let (status, body) = send(
        &fx,
        Caller::Token,
        "POST",
        &format!("/api/tasks/{task}/comments"),
        Some(json!({"question": question(&fx), "kind": "agent"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_untouched(&fx, &task, &fx.todo).await;
}

#[tokio::test]
async fn a_question_on_a_board_without_a_blocked_column_should_be_refused() {
    let fx = fixture();
    let task = card(&fx, json!({})).await;

    let (status, body) = ask(&fx, &task, question(&fx)).await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["message"]
            .as_str()
            .unwrap_or_default()
            .contains("no Blocked column"),
        "{body}"
    );
    assert_untouched(&fx, &task, &fx.todo).await;
}

#[tokio::test]
async fn a_blocked_column_of_another_board_should_be_refused_in_the_config() {
    let fx = fixture();
    let other = fx.db.create_board(&fx.user_id, "Other").expect("board");
    let foreign = fx
        .db
        .create_column(&other, "Elsewhere", None)
        .expect("column");

    let (status, body) = send(
        &fx,
        Caller::Browser,
        "PUT",
        &format!("/api/boards/{}/config", fx.board_id),
        Some(json!({"blocked_column_id": foreign})),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn a_question_into_a_full_blocked_column_should_write_nothing() {
    let fx = fixture();
    let limited = fx
        .db
        .create_column(&fx.board_id, "Held", Some(1))
        .expect("column");
    let (status, view) = send(
        &fx,
        Caller::Browser,
        "PUT",
        &format!("/api/boards/{}/config", fx.board_id),
        Some(json!({"blocked_column_id": limited, "limit_mode": LimitMode::Refuse.as_str()})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let (status, filler) = send(
        &fx,
        Caller::Browser,
        "POST",
        "/api/tasks",
        Some(json!({"column_id": limited, "name": "Filler"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{filler}");
    let task = card(&fx, json!({})).await;

    let (status, body) = ask(&fx, &task, question(&fx)).await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "wip_limit_reached", "{body}");
    assert_untouched(&fx, &task, &fx.todo).await;
}

#[tokio::test]
async fn an_ask_into_a_full_blocked_column_should_move_the_card_on_a_warn_board() {
    let fx = fixture();

    // Point the Blocked column at a limited column on a warn board
    let limited = fx
        .db
        .create_column(&fx.board_id, "Held", Some(1))
        .expect("column");
    let (status, view) = send(
        &fx,
        Caller::Browser,
        "PUT",
        &format!("/api/boards/{}/config", fx.board_id),
        Some(json!({"blocked_column_id": limited})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");

    // Fill the column to its limit
    let (status, filler) = send(
        &fx,
        Caller::Browser,
        "POST",
        "/api/tasks",
        Some(json!({"column_id": limited, "name": "Filler"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{filler}");

    // Ask on a fresh card
    let task = card(&fx, json!({})).await;
    let (status, body) = ask(&fx, &task, question(&fx)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["kind"], "question", "{body}");

    // Read the card back in the full column
    let moved = detail(&fx, &task).await;
    assert_eq!(moved["column_id"], json!(limited), "{moved}");
    assert_eq!(moved["labels"], json!([NEEDS_HUMAN_LABEL]), "{moved}");
    assert_eq!(fx.db.count_tasks_in_column(&limited).expect("count"), 2);
}

#[tokio::test]
async fn an_epic_with_an_open_child_should_refuse_a_limited_blocked_column() {
    let fx = fixture();
    let limited = fx
        .db
        .create_column(&fx.board_id, "Held", Some(5))
        .expect("column");
    let (status, view) = send(
        &fx,
        Caller::Browser,
        "PUT",
        &format!("/api/boards/{}/config", fx.board_id),
        Some(json!({"blocked_column_id": limited})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let epic = card(&fx, json!({"kind": "epic"})).await;
    let child = card(&fx, json!({})).await;
    let (status, linked) = send(
        &fx,
        Caller::Browser,
        "POST",
        &format!("/api/tasks/{child}/links"),
        Some(json!({"kind": "parent", "target_id": epic})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{linked}");

    let (status, body) = ask(&fx, &epic, question(&fx)).await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "epic_has_open_children", "{body}");
    assert_untouched(&fx, &epic, &fx.todo).await;
}

#[tokio::test]
async fn a_question_on_an_epic_should_block_it() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let epic = card(&fx, json!({"kind": "epic"})).await;

    let (status, body) = ask(&fx, &epic, question(&fx)).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    let after = detail(&fx, &epic).await;
    assert_eq!(after["column_id"], json!(fx.blocked), "{after}");
}

#[tokio::test]
async fn an_epic_question_answer_crossing_done_should_need_epics_manage() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let closed = fx
        .db
        .create_column_as(&fx.board_id, CLOSED_COLUMN, None, ColumnKind::Done)
        .expect("column");
    let epic = card(&fx, json!({"kind": "epic"})).await;
    let mut asked = question(&fx);
    asked["choices"][0]["column_id"] = json!(closed);
    let (status, comment) = ask(&fx, &epic, asked).await;
    assert_eq!(status, StatusCode::OK, "{comment}");
    let comment = comment["id"].as_str().expect("id");

    let (status, refused) = answer(
        &fx,
        Caller::Token,
        &epic,
        comment,
        json!({"choice": 1, "quote": "ship it"}),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["code"], "permission_denied", "{refused}");
    assert_eq!(refused["permission"], "epics.manage", "{refused}");
    let held = detail(&fx, &epic).await;
    assert_eq!(held["column_id"], json!(fx.blocked), "{held}");
    assert_eq!(held["labels"], json!(["needs:human"]), "{held}");
    assert_eq!(
        comments(&fx, &epic).await[0]["question"]["answer"],
        Value::Null
    );
    let (status, answered) =
        answer(&fx, Caller::Browser, &epic, comment, json!({"choice": 1})).await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    let moved = detail(&fx, &epic).await;
    assert_eq!(moved["column_id"], json!(closed), "{moved}");
}

#[tokio::test]
async fn the_browser_answer_should_record_the_choice_move_the_card_and_clear_the_label() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({"labels": ["backend"]})).await;
    let (_, asked) = ask(&fx, &task, question(&fx)).await;
    let comment = asked["id"].as_str().expect("id");

    let (status, answered) = answer(
        &fx,
        Caller::Browser,
        &task,
        comment,
        json!({"choice": 1, "quote": "ignored"}),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{answered}");
    let stored = &answered["question"]["answer"];
    assert_eq!(stored["choice"], 1);
    assert_eq!(stored["answered_by"], "admin");
    assert_eq!(stored["token_name"], Value::Null);
    assert_eq!(stored["quote"], Value::Null);
    let after = detail(&fx, &task).await;
    assert_eq!(after["column_id"], json!(fx.done), "{after}");
    assert_eq!(after["labels"], json!(["backend"]), "{after}");
    assert_eq!(
        comments(&fx, &task).await[0]["question"]["answer"]["choice"],
        1
    );
}

#[tokio::test]
async fn a_token_answer_should_need_a_quote_and_be_stored_as_relayed() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    let (_, asked) = ask(&fx, &task, question(&fx)).await;
    let comment = asked["id"].as_str().expect("id");

    for body in [json!({"choice": 2}), json!({"choice": 2, "quote": "   "})] {
        let (status, refused) = answer(&fx, Caller::Token, &task, comment, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert!(
            refused["message"]
                .as_str()
                .unwrap_or_default()
                .contains("quote is required"),
            "{refused}"
        );
    }
    let still = detail(&fx, &task).await;
    assert_eq!(still["column_id"], json!(fx.blocked), "{still}");
    assert_eq!(still["labels"], json!(["needs:human"]), "{still}");

    let (status, relayed) = answer(
        &fx,
        Caller::Token,
        &task,
        comment,
        json!({"choice": 2, "quote": " go review it first "}),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{relayed}");
    let stored = &relayed["question"]["answer"];
    assert_eq!(stored["choice"], 2);
    assert_eq!(stored["token_name"], "agent-7");
    assert_eq!(stored["quote"], "go review it first");
    assert_eq!(stored["answered_by"], "admin");
    let after = detail(&fx, &task).await;
    assert_eq!(after["column_id"], json!(fx.review), "{after}");
    assert_eq!(after["labels"], json!([]), "{after}");

    let (status, second) = answer(&fx, Caller::Browser, &task, comment, json!({"choice": 1})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{second}");
    let (status, second) = answer(
        &fx,
        Caller::Token,
        &task,
        comment,
        json!({"choice": 1, "quote": "again"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{second}");
    let last = detail(&fx, &task).await;
    assert_eq!(last["column_id"], json!(fx.review), "{last}");
}

#[tokio::test]
async fn relayed_answer_should_unlock_a_card_that_refused_the_label_patch() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    let (_, asked) = ask(&fx, &task, question(&fx)).await;
    let comment = asked["id"].as_str().expect("id");

    // A token is refused the labels patch and the card stays locked
    let (status, refused) = send(
        &fx,
        Caller::Token,
        "PATCH",
        &format!("/api/tasks/{task}"),
        Some(json!({"labels": []})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["code"], "card_locked", "{refused}");
    let still = detail(&fx, &task).await;
    assert_eq!(still["labels"], json!(["needs:human"]), "{still}");

    // The relayed answer with a quote frees the card
    let (status, relayed) = answer(
        &fx,
        Caller::Token,
        &task,
        comment,
        json!({"choice": 2, "quote": "review it first"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{relayed}");
    let after = detail(&fx, &task).await;
    assert_eq!(after["labels"], json!([]), "{after}");
    assert_eq!(after["column_id"], json!(fx.review), "{after}");
}

#[tokio::test]
async fn an_answer_with_a_bad_choice_or_on_a_plain_comment_should_be_refused() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    let (_, asked) = ask(&fx, &task, question(&fx)).await;
    let comment = asked["id"].as_str().expect("id");
    let (status, plain) = send(
        &fx,
        Caller::Browser,
        "POST",
        &format!("/api/tasks/{task}/comments"),
        Some(json!({"body": "just a note"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{plain}");

    for body in [json!({}), json!({"choice": 0}), json!({"choice": 3})] {
        let (status, refused) = answer(&fx, Caller::Browser, &task, comment, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {refused}");
    }
    let (status, refused) = answer(
        &fx,
        Caller::Browser,
        &task,
        plain["id"].as_str().expect("id"),
        json!({"choice": 1}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    let (status, refused) =
        answer(&fx, Caller::Browser, &task, "missing", json!({"choice": 1})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{refused}");
    let still = detail(&fx, &task).await;
    assert_eq!(still["column_id"], json!(fx.blocked), "{still}");
    assert_eq!(
        comments(&fx, &task).await[0]["question"]["answer"],
        Value::Null
    );
}

#[tokio::test]
async fn an_answer_should_log_the_same_labels_event_as_a_label_update() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let answered = card(&fx, json!({"labels": ["backend"]})).await;
    let (_, asked) = ask(&fx, &answered, question(&fx)).await;
    let (status, body) = answer(
        &fx,
        Caller::Browser,
        &answered,
        asked["id"].as_str().expect("id"),
        json!({"choice": 1}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let updated = card(&fx, json!({"labels": ["backend"]})).await;
    for labels in [json!(["backend", NEEDS_HUMAN_LABEL]), json!(["backend"])] {
        let (status, body) = send(
            &fx,
            Caller::Browser,
            "PATCH",
            &format!("/api/tasks/{updated}"),
            Some(json!({"labels": labels})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    let last_labels_event = |task: &str| {
        row(&fx, task)
            .history
            .into_iter()
            .rev()
            .find(|event| event.kind == HistoryKind::LabelsUpdated)
            .expect("labels event")
    };
    let answer_event = last_labels_event(&answered);
    let update_event = last_labels_event(&updated);
    assert_eq!(answer_event.detail, "Set labels: backend");
    assert_eq!(
        (answer_event.detail, answer_event.from, answer_event.to),
        (update_event.detail, update_event.from, update_event.to)
    );
}

#[tokio::test]
async fn an_answer_into_a_full_column_should_leave_the_question_open() {
    let fx = fixture();
    mark_blocked(&fx).await;
    refuse_over_limits(&fx.db, &fx.board_id);
    let full = fx
        .db
        .create_column(&fx.board_id, "Tight", Some(1))
        .expect("column");
    let (status, filler) = send(
        &fx,
        Caller::Browser,
        "POST",
        "/api/tasks",
        Some(json!({"column_id": full, "name": "Filler"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{filler}");
    let task = card(&fx, json!({})).await;
    let mut asked = question(&fx);
    asked["choices"][0]["column_id"] = json!(full);
    let (_, posted) = ask(&fx, &task, asked).await;
    let comment = posted["id"].as_str().expect("id");

    let (status, refused) =
        answer(&fx, Caller::Browser, &task, comment, json!({"choice": 1})).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    let still = detail(&fx, &task).await;
    assert_eq!(still["column_id"], json!(fx.blocked), "{still}");
    assert_eq!(still["labels"], json!(["needs:human"]), "{still}");
    assert_eq!(
        comments(&fx, &task).await[0]["question"]["answer"],
        Value::Null
    );
}

#[tokio::test]
async fn an_answer_into_a_full_column_should_move_the_card_on_a_warn_board() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let full = fx
        .db
        .create_column(&fx.board_id, "Tight", Some(1))
        .expect("column");
    let (status, filler) = send(
        &fx,
        Caller::Browser,
        "POST",
        "/api/tasks",
        Some(json!({"column_id": full, "name": "Filler"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{filler}");
    let task = card(&fx, json!({})).await;
    let mut asked = question(&fx);
    asked["choices"][0]["column_id"] = json!(full);
    let (_, posted) = ask(&fx, &task, asked).await;
    let comment = posted["id"].as_str().expect("id");

    let (status, answered) =
        answer(&fx, Caller::Browser, &task, comment, json!({"choice": 1})).await;

    assert_eq!(status, StatusCode::OK, "{answered}");
    let moved = detail(&fx, &task).await;
    assert_eq!(moved["column_id"], json!(full), "{moved}");
}

fn question_without_columns(fx: &Fixture) -> Value {
    let mut asked = question(fx);
    for choice in asked["choices"].as_array_mut().expect("choices") {
        choice.as_object_mut().expect("choice").remove("column_id");
    }
    asked
}

#[tokio::test]
async fn a_choice_without_a_column_should_record_the_answer_and_leave_the_card_in_place() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    let (status, asked) = ask(&fx, &task, question_without_columns(&fx)).await;
    assert_eq!(status, StatusCode::OK, "{asked}");
    assert_eq!(asked["question"]["choices"][0]["column_id"], Value::Null);
    let comment = asked["id"].as_str().expect("id");
    let blocked = detail(&fx, &task).await;
    assert_eq!(blocked["column_id"], json!(fx.blocked), "{blocked}");

    let (status, answered) =
        answer(&fx, Caller::Browser, &task, comment, json!({"choice": 2})).await;

    assert_eq!(status, StatusCode::OK, "{answered}");
    assert_eq!(answered["question"]["answer"]["choice"], 2);
    assert_eq!(answered["question"]["answer"]["other"], Value::Null);
    let after = detail(&fx, &task).await;
    assert_eq!(after["column_id"], json!(fx.blocked), "{after}");
    assert_eq!(after["labels"], json!([]), "{after}");
}

#[tokio::test]
async fn an_other_answer_should_store_its_text_move_no_card_and_clear_the_label() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    let (_, asked) = ask(&fx, &task, question(&fx)).await;
    let comment = asked["id"].as_str().expect("id");

    let (status, answered) = answer(
        &fx,
        Caller::Browser,
        &task,
        comment,
        json!({"other": "  Wait for the next release  "}),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{answered}");
    let stored = &answered["question"]["answer"];
    assert_eq!(stored["other"], "Wait for the next release");
    assert_eq!(stored["choice"], Value::Null);
    let after = detail(&fx, &task).await;
    assert_eq!(after["column_id"], json!(fx.blocked), "{after}");
    assert_eq!(after["labels"], json!([]), "{after}");
}

#[tokio::test]
async fn an_other_answer_from_a_token_should_need_its_quote() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    let (_, asked) = ask(&fx, &task, question(&fx)).await;
    let comment = asked["id"].as_str().expect("id");

    let (status, refused) = answer(
        &fx,
        Caller::Token,
        &task,
        comment,
        json!({"other": "Later"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    let (status, relayed) = answer(
        &fx,
        Caller::Token,
        &task,
        comment,
        json!({"other": "Later", "quote": "do it later"}),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{relayed}");
    assert_eq!(relayed["question"]["answer"]["quote"], "do it later");
    assert_eq!(relayed["question"]["answer"]["other"], "Later");
    assert_eq!(relayed["question"]["answer"]["token_name"], "agent-7");
}

#[tokio::test]
async fn a_bad_other_answer_should_be_refused() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    let (_, asked) = ask(&fx, &task, question(&fx)).await;
    let comment = asked["id"].as_str().expect("id");
    let too_long = "x".repeat(5001);

    for body in [
        json!({"choice": 1, "other": "both"}),
        json!({"other": "   "}),
        json!({"other": too_long}),
    ] {
        let (status, refused) = answer(&fx, Caller::Browser, &task, comment, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {refused}");
    }
    let still = detail(&fx, &task).await;
    assert_eq!(still["column_id"], json!(fx.blocked), "{still}");
    assert_eq!(still["labels"], json!(["needs:human"]), "{still}");
    assert_eq!(
        comments(&fx, &task).await[0]["question"]["answer"],
        Value::Null
    );
}

#[tokio::test]
async fn answering_one_of_two_open_questions_should_keep_the_card_blocked() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    let (_, first) = ask(&fx, &task, question(&fx)).await;
    let (status, second) = send(
        &fx,
        Caller::Browser,
        "POST",
        &format!("/api/tasks/{task}/comments"),
        Some(json!({"question": question(&fx)})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    let first = first["id"].as_str().expect("id");
    let second = second["id"].as_str().expect("id");

    let (status, answered) = answer(&fx, Caller::Browser, &task, first, json!({"choice": 1})).await;

    assert_eq!(status, StatusCode::OK, "{answered}");
    assert_eq!(answered["question"]["answer"]["choice"], 1);
    let held = detail(&fx, &task).await;
    assert_eq!(held["column_id"], json!(fx.blocked), "{held}");
    assert_eq!(held["labels"], json!(["needs:human"]), "{held}");

    let (status, answered) =
        answer(&fx, Caller::Browser, &task, second, json!({"choice": 2})).await;

    assert_eq!(status, StatusCode::OK, "{answered}");
    let freed = detail(&fx, &task).await;
    assert_eq!(freed["column_id"], json!(fx.review), "{freed}");
    assert_eq!(freed["labels"], json!([]), "{freed}");
}

#[tokio::test]
async fn a_plain_comment_of_kind_question_should_be_refused() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;

    for kind in ["question", "Question"] {
        let (status, body) = send(
            &fx,
            Caller::Token,
            "POST",
            &format!("/api/tasks/{task}/comments"),
            Some(json!({"body": "no choices", "kind": kind})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["message"]
                .as_str()
                .unwrap_or_default()
                .contains("needs a question"),
            "{body}"
        );
    }
    assert_untouched(&fx, &task, &fx.todo).await;
}

async fn blocked_flags(fx: &Fixture) -> Vec<(String, bool)> {
    let (status, columns) = send(
        fx,
        Caller::Browser,
        "GET",
        &format!("/api/boards/{}/columns", fx.board_id),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{columns}");
    columns
        .as_array()
        .expect("columns")
        .iter()
        .map(|column| {
            (
                column["id"].as_str().expect("id").to_string(),
                column["is_blocked"].as_bool().expect("is_blocked"),
            )
        })
        .collect()
}

#[tokio::test]
async fn a_lead_token_should_set_and_clear_the_blocked_column() {
    let fx = fixture();
    let uri = |id: &str| format!("/api/columns/{id}");

    assert!(blocked_flags(&fx).await.iter().all(|(_, flag)| !flag));

    let (status, body) = send(
        &fx,
        Caller::Lead,
        "PATCH",
        &uri(&fx.blocked),
        Some(json!({"is_blocked": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let flags = blocked_flags(&fx).await;
    assert!(flags.iter().all(|(id, flag)| *flag == (*id == fx.blocked)));

    let (status, body) = send(
        &fx,
        Caller::Lead,
        "PATCH",
        &uri(&fx.review),
        Some(json!({"is_blocked": false})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        blocked_flags(&fx)
            .await
            .contains(&(fx.blocked.clone(), true))
    );

    let (status, body) = send(
        &fx,
        Caller::Lead,
        "PATCH",
        &uri(&fx.review),
        Some(json!({"is_blocked": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        blocked_flags(&fx)
            .await
            .iter()
            .all(|(id, flag)| *flag == (*id == fx.review))
    );

    let (status, body) = send(
        &fx,
        Caller::Lead,
        "PATCH",
        &uri(&fx.review),
        Some(json!({"is_blocked": false})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(blocked_flags(&fx).await.iter().all(|(_, flag)| !flag));
}

#[tokio::test]
async fn a_work_token_should_be_refused_the_blocked_column() {
    let fx = fixture();

    let (status, body) = send(
        &fx,
        Caller::Token,
        "PATCH",
        &format!("/api/columns/{}", fx.blocked),
        Some(json!({"is_blocked": true})),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "permission_denied", "{body}");
    assert_eq!(body["permission"], "columns.edit", "{body}");
    assert!(blocked_flags(&fx).await.iter().all(|(_, flag)| !flag));
}

#[tokio::test]
async fn a_question_after_setting_the_blocked_column_by_patch_should_move_the_card_there() {
    let fx = fixture();
    let task = card(&fx, json!({})).await;
    let (status, body) = send(
        &fx,
        Caller::Lead,
        "PATCH",
        &format!("/api/columns/{}", fx.blocked),
        Some(json!({"is_blocked": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = ask(&fx, &task, question(&fx)).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(row(&fx, &task).column_id, fx.blocked);
}

#[tokio::test]
async fn question_should_name_held_and_limit_time_with_units_when_an_hours_column_is_full() {
    let fx = fixture();
    let limited = fx
        .db
        .create_column(&fx.board_id, "Held", None)
        .expect("column");
    let (status, patched) = send(
        &fx,
        Caller::Browser,
        "PATCH",
        &format!("/api/columns/{limited}"),
        Some(json!({"wip_limit": 4, "config_json": "{\"wip_limit_type\":\"hours\"}"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    let (status, view) = send(
        &fx,
        Caller::Browser,
        "PUT",
        &format!("/api/boards/{}/config", fx.board_id),
        Some(json!({"blocked_column_id": limited, "limit_mode": LimitMode::Refuse.as_str()})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let (status, filler) = send(
        &fx,
        Caller::Browser,
        "POST",
        "/api/tasks",
        Some(json!({"column_id": limited, "name": "Filler", "estimate_hours": 3.8333333333})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{filler}");
    let task = card(&fx, json!({"estimate_hours": 1})).await;

    let (status, body) = ask(&fx, &task, question(&fx)).await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "wip_limit_reached", "{body}");
    assert_eq!(body["message"], "column WIP limit reached (3h 50m/4h)");
}

async fn locked_card_in(fx: &Fixture, column: &str) -> String {
    let (status, task) = send(
        fx,
        Caller::Browser,
        "POST",
        "/api/tasks",
        Some(json!({"column_id": column, "name": "Locked"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{task}");
    let id = task["id"].as_str().expect("id").to_string();
    fx.db
        .set_task_labels(&id, &[NEEDS_HUMAN_LABEL.to_string()])
        .expect("labels");
    let (status, comment) = send(
        fx,
        Caller::Browser,
        "POST",
        &format!("/api/tasks/{id}/comments"),
        Some(json!({"body": "Hold on"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{comment}");
    id
}

#[tokio::test]
async fn a_token_question_on_a_locked_icebox_card_should_leave_it_in_icebox() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let icebox = fx
        .db
        .create_column(&fx.board_id, "Icebox", None)
        .expect("column");
    let task = locked_card_in(&fx, &icebox).await;
    let before = row(&fx, &task);

    let (status, comment) = ask(&fx, &task, question(&fx)).await;

    assert_eq!(status, StatusCode::OK, "{comment}");
    assert_eq!(comment["kind"], "question");
    let after = row(&fx, &task);
    assert_eq!(after.column_id, icebox);
    assert_eq!(after.position, before.position);
    assert_eq!(after.labels, [NEEDS_HUMAN_LABEL]);
    assert_eq!(after.comments.len(), 2);
    assert!(
        after
            .history
            .iter()
            .all(|event| event.kind != HistoryKind::Moved)
    );
}

#[tokio::test]
async fn a_token_question_on_a_locked_blocked_card_should_keep_its_position() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = locked_card_in(&fx, &fx.blocked).await;
    let before = row(&fx, &task);

    let (status, comment) = ask(&fx, &task, question(&fx)).await;

    assert_eq!(status, StatusCode::OK, "{comment}");
    let after = row(&fx, &task);
    assert_eq!(after.column_id, fx.blocked);
    assert_eq!(after.position, before.position);
    assert_eq!(after.labels, [NEEDS_HUMAN_LABEL]);
    assert_eq!(after.comments.len(), 2);
}

#[tokio::test]
async fn a_token_question_on_an_unlabelled_card_should_still_move_it_to_blocked() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;

    let (status, comment) = ask(&fx, &task, question(&fx)).await;

    assert_eq!(status, StatusCode::OK, "{comment}");
    let after = row(&fx, &task);
    assert_eq!(after.column_id, fx.blocked);
    assert_eq!(after.labels, [NEEDS_HUMAN_LABEL]);
}

#[tokio::test]
async fn a_browser_question_on_a_locked_card_should_still_move_it_to_blocked() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = locked_card_in(&fx, &fx.todo).await;

    let (status, comment) = send(
        &fx,
        Caller::Browser,
        "POST",
        &format!("/api/tasks/{task}/comments"),
        Some(json!({"question": question(&fx)})),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{comment}");
    assert_eq!(row(&fx, &task).column_id, fx.blocked);
}

struct Elsewhere {
    parked: String,
    done: String,
}

fn elsewhere(fx: &Fixture) -> Elsewhere {
    let board = fx.db.create_board(&fx.user_id, "Elsewhere").expect("board");
    let parked = fx
        .db
        .create_column(&board, PARKED_COLUMN, None)
        .expect("column");
    let done = fx
        .db
        .create_column(&board, TEST_SHIPPED_COLUMN, None)
        .expect("column");
    Elsewhere { parked, done }
}

async fn move_to(fx: &Fixture, task: &str, column: &str) {
    let (status, moved) = send(
        fx,
        Caller::Browser,
        "POST",
        &format!("/api/tasks/{task}/move"),
        Some(json!({"column_id": column, "position": 0})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
}

#[tokio::test]
async fn a_moved_card_should_answer_into_the_same_named_column() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let other = elsewhere(&fx);
    let task = card(&fx, json!({})).await;
    let (_, asked) = ask(&fx, &task, question(&fx)).await;
    let comment = asked["id"].as_str().expect("id");
    move_to(&fx, &task, &other.parked).await;

    let (status, answered) =
        answer(&fx, Caller::Browser, &task, comment, json!({"choice": 1})).await;

    assert_eq!(status, StatusCode::OK, "{answered}");
    assert_eq!(
        answered["question"]["choices"][0]["column_id"],
        json!(other.done)
    );
    assert_eq!(row(&fx, &task).column_id, other.done);
}

#[tokio::test]
async fn a_moved_card_without_the_column_should_stay_put() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let other = elsewhere(&fx);
    let task = card(&fx, json!({})).await;
    let (_, asked) = ask(&fx, &task, question(&fx)).await;
    let comment = asked["id"].as_str().expect("id");
    move_to(&fx, &task, &other.parked).await;

    let (status, answered) =
        answer(&fx, Caller::Browser, &task, comment, json!({"choice": 2})).await;

    assert_eq!(status, StatusCode::OK, "{answered}");
    assert_eq!(answered["question"]["answer"]["choice"], 2);
    assert_eq!(answered["question"]["choices"][1]["column_id"], Value::Null);
    assert_eq!(row(&fx, &task).column_id, other.parked);
}

#[tokio::test]
async fn a_choice_column_on_another_board_should_be_refused() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let other = elsewhere(&fx);
    let task = card(&fx, json!({})).await;
    let (_, asked) = ask(&fx, &task, question(&fx)).await;
    let comment = asked["id"].as_str().expect("id");
    let mut stale = row(&fx, &task);
    stale.id = "stale-card".to_string();
    stale.comments[0]
        .question
        .as_mut()
        .expect("question")
        .choices[0]
        .column_id = Some(other.done.clone());
    fx.db
        .insert_task(stale, NewTaskPlacement::Bottom)
        .expect("insert");

    let (status, refused) = answer(
        &fx,
        Caller::Browser,
        "stale-card",
        comment,
        json!({"choice": 1}),
    )
    .await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    let after = row(&fx, "stale-card");
    assert!(
        after.comments[0]
            .question
            .as_ref()
            .expect("question")
            .answer
            .is_none()
    );
    assert_eq!(after.column_id, fx.blocked);
}

fn question_to(fx: &Fixture, addressee: Option<&str>) -> Value {
    let mut asked = question(fx);
    if let Some(addressee) = addressee {
        asked["addressee"] = json!(addressee);
    }
    asked
}

async fn ask_as_browser(fx: &Fixture, task: &str, question: Value) -> Value {
    let (status, comment) = send(
        fx,
        Caller::Browser,
        "POST",
        &format!("/api/tasks/{task}/comments"),
        Some(json!({"question": question})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{comment}");
    comment
}

#[tokio::test]
async fn a_question_should_return_its_trimmed_addressee_or_null_for_the_owner() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let named = card(&fx, json!({})).await;
    let unnamed = card(&fx, json!({})).await;
    let blank = card(&fx, json!({})).await;

    // Ask one question per addressee form
    let (status, with) = ask(&fx, &named, question_to(&fx, Some("  lead "))).await;
    assert_eq!(status, StatusCode::OK, "{with}");
    let (status, without) = ask(&fx, &unnamed, question_to(&fx, None)).await;
    assert_eq!(status, StatusCode::OK, "{without}");
    let (status, empty) = ask(&fx, &blank, question_to(&fx, Some("   "))).await;
    assert_eq!(status, StatusCode::OK, "{empty}");

    // Read the returned and stored addressees
    assert_eq!(with["question"]["addressee"], "lead");
    assert_eq!(without["question"]["addressee"], Value::Null);
    assert_eq!(empty["question"]["addressee"], Value::Null);
    let stored = row(&fx, &named)
        .comments
        .remove(0)
        .question
        .expect("question");
    assert_eq!(stored.addressee.as_deref(), Some("lead"));
}

#[tokio::test]
async fn an_addressee_over_100_characters_should_be_refused_as_too_long() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;

    // Refuse a value over the limit and leave the card untouched
    let (status, refused) = ask(&fx, &task, question_to(&fx, Some(&"a".repeat(101)))).await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(
        refused["message"], "question.addressee is too long (max 100 characters)",
        "{refused}"
    );
    assert_untouched(&fx, &task, &fx.todo).await;

    // Count characters rather than bytes
    let wide = "é".repeat(101);
    let (status, refused) = ask(&fx, &task, question_to(&fx, Some(&wide))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(
        refused["message"], "question.addressee is too long (max 100 characters)",
        "{refused}"
    );
    assert_untouched(&fx, &task, &fx.todo).await;

    // Measure the limit after trimming, so 100 characters pass it and fail as an unknown name
    let padded = format!("   {}   ", "a".repeat(100));
    let (status, refused) = ask(&fx, &task, question_to(&fx, Some(&padded))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .unwrap_or_default()
            .contains("names neither an agent role"),
        "{refused}"
    );
    assert_untouched(&fx, &task, &fx.todo).await;
}

#[tokio::test]
async fn a_member_whose_username_is_100_non_ascii_characters_should_be_addressable() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    let username = "字".repeat(100);
    fx.db.create_user(&username).expect("member");
    fx.db
        .set_board_member(&fx.board_id, &username, BoardRole::Member)
        .expect("member role");

    // Ask the member by name
    let (status, asked) = ask(&fx, &task, question_to(&fx, Some(&username))).await;

    // Read back the answer, the stored question and the card
    assert_eq!(status, StatusCode::OK, "{asked}");
    assert_eq!(asked["question"]["addressee"], json!(username), "{asked}");
    let stored = row(&fx, &task)
        .comments
        .remove(0)
        .question
        .expect("question");
    assert_eq!(stored.addressee.as_deref(), Some(username.as_str()));
    let after = detail(&fx, &task).await;
    assert_eq!(after["column_id"], json!(fx.todo), "{after}");
    assert_eq!(after["labels"], json!([]), "{after}");
}

#[tokio::test]
async fn the_comment_list_addressee_filter_should_return_only_the_matching_questions() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    let lead = ask(&fx, &task, question_to(&fx, Some("lead"))).await.1;
    let owner = ask_as_browser(&fx, &task, question_to(&fx, None)).await;
    let role = ask_as_browser(&fx, &task, question_to(&fx, Some("reviewer"))).await;
    let named_owner = ask_as_browser(&fx, &task, question_to(&fx, Some("owner"))).await;
    let (status, plain) = send(
        &fx,
        Caller::Browser,
        "POST",
        &format!("/api/tasks/{task}/comments"),
        Some(json!({"body": "just a note"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{plain}");

    // Match a named addressee exactly
    assert_eq!(filtered_ids(&fx, &task, "lead").await, [lead["id"].clone()]);
    assert_eq!(
        filtered_ids(&fx, &task, "reviewer").await,
        [role["id"].clone()]
    );

    // Match owner against a null addressee and an addressee named owner
    let owners = [owner["id"].clone(), named_owner["id"].clone()];
    assert_eq!(filtered_ids(&fx, &task, "owner").await, owners);
    assert_eq!(filtered_ids(&fx, &task, "%20owner%20").await, owners);

    // Refuse a partial or differently cased match
    assert!(filtered_ids(&fx, &task, "lea").await.is_empty());
    assert!(filtered_ids(&fx, &task, "Owner").await.is_empty());
    assert!(filtered_ids(&fx, &task, "Lead").await.is_empty());
    assert_eq!(comments(&fx, &task).await.len(), 5);
}

async fn filtered_ids(fx: &Fixture, task: &str, addressee: &str) -> Vec<Value> {
    let (status, list) = send(
        fx,
        Caller::Browser,
        "GET",
        &format!("/api/tasks/{task}/comments?addressee={addressee}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    list.as_array()
        .expect("comments")
        .iter()
        .map(|comment| comment["id"].clone())
        .collect()
}

#[tokio::test]
async fn the_modal_should_show_asks_and_the_addressee_only_on_a_question_that_has_one() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let named = card(&fx, json!({})).await;
    let unnamed = card(&fx, json!({})).await;
    ask(&fx, &named, question_to(&fx, Some("lead"))).await;
    ask(&fx, &unnamed, question_to(&fx, None)).await;

    // Render the modal of each card
    let modal = |task: String| {
        let fx = &fx;
        async move {
            let (_, html) = send(
                fx,
                Caller::Browser,
                "GET",
                &format!("/api/tasks/{task}/modal"),
                None,
            )
            .await;
            html.as_str().expect("html").to_string()
        }
    };
    let with = modal(named).await;
    let without = modal(unnamed).await;

    // Show the name only where a question has one
    assert!(with.contains(">Asks lead</span>"), "{with}");
    assert!(!without.contains(">Asks "), "{without}");
}

async fn question_answer(fx: &Fixture, task: &str, comment: &str) -> Value {
    let comment = comments(fx, task)
        .await
        .into_iter()
        .find(|c| c["id"] == comment)
        .expect("comment");
    comment["question"]["answer"].clone()
}

#[tokio::test]
async fn a_question_for_the_owner_should_block_the_card_whichever_form_names_the_owner() {
    let fx = fixture();
    mark_blocked(&fx).await;

    for addressee in [None, Some("owner"), Some("ADMIN")] {
        let task = card(&fx, json!({})).await;
        let (status, asked) = ask(&fx, &task, question_to(&fx, addressee)).await;

        assert_eq!(status, StatusCode::OK, "{asked}");
        assert_eq!(asked["question"]["addressee"], Value::Null, "{asked}");
        let after = detail(&fx, &task).await;
        assert_eq!(after["column_id"], json!(fx.blocked), "{after}");
        assert_eq!(after["labels"], json!([NEEDS_HUMAN_LABEL]), "{after}");
    }
}

#[tokio::test]
async fn a_question_for_a_role_or_a_member_should_add_no_label_and_move_no_card() {
    let fx = fixture();
    mark_blocked(&fx).await;

    for (addressee, stored) in [("lead", "lead"), ("  LEAD ", "lead"), ("  BOB ", "bob")] {
        let task = card(&fx, json!({})).await;
        let (status, asked) = ask(&fx, &task, question_to(&fx, Some(addressee))).await;

        assert_eq!(status, StatusCode::OK, "{asked}");
        assert_eq!(asked["question"]["addressee"], stored, "{asked}");
        let after = detail(&fx, &task).await;
        assert_eq!(after["column_id"], json!(fx.todo), "{after}");
        assert_eq!(after["labels"], json!([]), "{after}");
        assert_eq!(comments(&fx, &task).await.len(), 1);
    }
}

#[tokio::test]
async fn a_question_for_a_role_or_a_member_should_not_need_a_blocked_column() {
    let fx = fixture();
    let task = card(&fx, json!({})).await;

    let (status, asked) = ask(&fx, &task, question_to(&fx, Some("lead"))).await;

    assert_eq!(status, StatusCode::OK, "{asked}");
    let (status, refused) = ask(&fx, &task, question(&fx)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
}

#[tokio::test]
async fn an_addressee_that_is_no_role_or_member_should_be_refused_naming_both_forms() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    fx.db
        .create_agent_role(fx.user_id.as_str(), "idle", BTreeSet::new(), false)
        .expect("role");

    // Refuse an unknown name, a viewer, a role the board is not granted to and a dev agent name
    for addressee in ["ghost", "carol", "idle", "pomb/lead"] {
        let (status, refused) = ask(&fx, &task, question_to(&fx, Some(addressee))).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{addressee}: {refused}");
        let message = refused["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("agent role that holds this board")
                && message.contains("board member who can write"),
            "{refused}"
        );
    }
    assert_untouched(&fx, &task, &fx.todo).await;
}

#[tokio::test]
async fn only_a_token_of_the_addressed_role_should_answer_a_role_question() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    let (_, asked) = ask(&fx, &task, question_to(&fx, Some("lead"))).await;
    let comment = asked["id"].as_str().expect("id");
    let body = json!({"choice": 2, "quote": "go review it first"});

    // Refuse the owner, a member, a token with no role, a lead-scope token and another role
    let callers = [
        (Caller::Browser, Refusal::Text("only lead answers it")),
        (
            Caller::Header("cookie", &fx.bob),
            Refusal::Text("only lead answers it"),
        ),
        (Caller::Token, Refusal::Code("forbidden")),
        (Caller::Lead, Refusal::Code("forbidden")),
        (
            Caller::Header("authorization", &fx.role_reviewer),
            Refusal::Code("forbidden"),
        ),
    ];
    for (caller, expected) in callers {
        let (status, refused) = answer(&fx, caller, &task, comment, body.clone()).await;

        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_refusal(&refused, &expected);
    }
    assert_eq!(question_answer(&fx, &task, comment).await, Value::Null);
    let still = detail(&fx, &task).await;
    assert_eq!(still["column_id"], json!(fx.todo), "{still}");

    // Accept the addressed role with no quote, as itself rather than as a relay of the owner
    let lead = Caller::Header("authorization", &fx.role_lead);
    let (status, answered) = answer(&fx, lead, &task, comment, json!({"choice": 2})).await;

    assert_eq!(status, StatusCode::OK, "{answered}");
    let stored = &answered["question"]["answer"];
    assert_eq!(stored["choice"], 2);
    assert_eq!(stored["token_name"], "lead");
    assert_eq!(stored["quote"], Value::Null);
    let after = detail(&fx, &task).await;
    assert_eq!(after["column_id"], json!(fx.review), "{after}");
    assert_eq!(after["labels"], json!([]), "{after}");
    let (status, second) = answer(&fx, lead, &task, comment, json!({"choice": 1})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{second}");
}

#[tokio::test]
async fn only_the_addressed_member_should_answer_a_member_question_in_the_browser() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    let (_, asked) = ask(&fx, &task, question_to(&fx, Some("bob"))).await;
    let comment = asked["id"].as_str().expect("id");

    // Refuse the owner and tokens, including a role token that quotes the member
    let callers = [
        (Caller::Browser, Refusal::Text("only bob answers it")),
        (Caller::Token, Refusal::Code("forbidden")),
        (
            Caller::Header("authorization", &fx.role_lead),
            Refusal::Code("forbidden"),
        ),
    ];
    for (caller, expected) in callers {
        let body = json!({"choice": 1, "quote": "bob says so"});
        let (status, refused) = answer(&fx, caller, &task, comment, body).await;

        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_refusal(&refused, &expected);
    }
    assert_eq!(question_answer(&fx, &task, comment).await, Value::Null);

    // Accept the member in the browser with no quote
    let member = Caller::Header("cookie", &fx.bob);
    let (status, answered) = answer(&fx, member, &task, comment, json!({"other": "later"})).await;

    assert_eq!(status, StatusCode::OK, "{answered}");
    let stored = &answered["question"]["answer"];
    assert_eq!(stored["answered_by"], "bob");
    assert_eq!(stored["other"], "later");
    assert_eq!(stored["token_name"], Value::Null);
    assert_eq!(stored["quote"], Value::Null);
}

#[tokio::test]
async fn a_role_should_win_over_a_member_of_the_same_name() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    let bob_role = issue_role_token(&fx.db, &fx.user_id, &fx.board_id, "bob");
    let (_, asked) = ask(&fx, &task, question_to(&fx, Some("bob"))).await;
    let comment = asked["id"].as_str().expect("id");

    // Refuse the member of the same name
    let member = Caller::Header("cookie", &fx.bob);
    let (status, refused) = answer(&fx, member, &task, comment, json!({"choice": 1})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");

    // Accept the role, and keep a quote it sends as given
    let role = Caller::Header("authorization", &bob_role);
    let body = json!({"choice": 1, "quote": "fine"});
    let (status, answered) = answer(&fx, role, &task, comment, body).await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    assert_eq!(answered["question"]["answer"]["quote"], "fine");
}

#[tokio::test]
async fn a_role_named_like_the_owner_should_not_take_the_owners_question() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    issue_role_token(&fx.db, &fx.user_id, &fx.board_id, "admin");

    let (status, asked) = ask(&fx, &task, question_to(&fx, Some("admin"))).await;

    assert_eq!(status, StatusCode::OK, "{asked}");
    assert_eq!(asked["question"]["addressee"], Value::Null, "{asked}");
    let after = detail(&fx, &task).await;
    assert_eq!(after["column_id"], json!(fx.blocked), "{after}");
}

fn store_addressee(fx: &Fixture, task: &str, addressee: &str) {
    fx.db
        .apply_task_change(task, Actor::SYSTEM, |row| {
            for comment in &mut row.comments {
                if let Some(question) = comment.question.as_mut() {
                    question.addressee = Some(addressee.to_string());
                }
            }
            ((), true)
        })
        .expect("change")
        .expect("task");
}

#[tokio::test]
async fn a_free_text_addressee_stored_earlier_should_take_the_owners_answer_rules() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    let (_, asked) = ask(&fx, &task, question(&fx)).await;
    let comment = asked["id"].as_str().expect("id");
    store_addressee(&fx, &task, "pomb/lead");

    // Refuse a token with no quote, as for any owner question
    let (status, refused) = answer(&fx, Caller::Token, &task, comment, json!({"choice": 2})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");

    // Accept a quoting token and free the card, as for any owner question
    let body = json!({"choice": 2, "quote": "review it"});
    let (status, answered) = answer(&fx, Caller::Token, &task, comment, body).await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    let after = detail(&fx, &task).await;
    assert_eq!(after["column_id"], json!(fx.review), "{after}");
    assert_eq!(after["labels"], json!([]), "{after}");
}

#[tokio::test]
async fn the_modal_should_escape_an_addressee_stored_before_addressees_were_checked() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    ask(&fx, &task, question(&fx)).await;
    store_addressee(&fx, &task, "<b>&\"x\"");

    let (status, html) = send(
        &fx,
        Caller::Browser,
        "GET",
        &format!("/api/tasks/{task}/modal"),
        None,
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    let html = html.as_str().expect("html");
    assert!(html.contains(">Asks &"), "{html}");
    assert!(!html.contains("<b>&\"x\""), "{html}");
}

#[tokio::test]
async fn answering_a_role_question_should_leave_an_open_owner_question_blocking_the_card() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    let (_, for_owner) = ask(&fx, &task, question(&fx)).await;
    let (_, for_lead) = ask(&fx, &task, question_to(&fx, Some("lead"))).await;
    let lead = Caller::Header("authorization", &fx.role_lead);

    // Answer the role question while the owner's is open
    let comment = for_lead["id"].as_str().expect("id");
    let (status, answered) = answer(&fx, lead, &task, comment, json!({"choice": 1})).await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    let blocked = detail(&fx, &task).await;
    assert_eq!(blocked["column_id"], json!(fx.blocked), "{blocked}");
    assert_eq!(blocked["labels"], json!([NEEDS_HUMAN_LABEL]), "{blocked}");

    // Answer the owner's question, which frees the card
    let comment = for_owner["id"].as_str().expect("id");
    let (status, answered) =
        answer(&fx, Caller::Browser, &task, comment, json!({"choice": 2})).await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    let freed = detail(&fx, &task).await;
    assert_eq!(freed["column_id"], json!(fx.review), "{freed}");
    assert_eq!(freed["labels"], json!([]), "{freed}");
}

#[tokio::test]
async fn answering_an_owner_question_should_free_the_card_while_a_role_question_is_open() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;

    // Ask the role, then the owner
    let (_, for_lead) = ask(&fx, &task, question_to(&fx, Some("lead"))).await;
    let (_, for_owner) = ask(&fx, &task, question(&fx)).await;

    // Answer the owner's question
    let comment = for_owner["id"].as_str().expect("id");
    let (status, answered) =
        answer(&fx, Caller::Browser, &task, comment, json!({"choice": 2})).await;

    assert_eq!(status, StatusCode::OK, "{answered}");
    let freed = detail(&fx, &task).await;
    assert_eq!(freed["column_id"], json!(fx.review), "{freed}");
    assert_eq!(freed["labels"], json!([]), "{freed}");
    let open = question_answer(&fx, &task, for_lead["id"].as_str().expect("id")).await;
    assert_eq!(open, Value::Null);
}

const LEAD_ROLE: &str = "lead";

#[tokio::test]
async fn an_owner_answer_should_keep_the_card_blocked_while_a_free_text_question_is_open() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;

    // Store a free-text addressee on the first question, then ask the owner
    let (_, free_text) = ask(&fx, &task, question(&fx)).await;
    store_addressee(&fx, &task, "pomb/gone");
    let for_owner = ask_as_browser(&fx, &task, question(&fx)).await;

    // Answer the owner's question while the free-text one waits
    let comment = for_owner["id"].as_str().expect("id");
    let (status, answered) =
        answer(&fx, Caller::Browser, &task, comment, json!({"choice": 2})).await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    let blocked = detail(&fx, &task).await;
    assert_eq!(blocked["column_id"], json!(fx.blocked), "{blocked}");
    assert_eq!(blocked["labels"], json!([NEEDS_HUMAN_LABEL]), "{blocked}");

    // Answer the free-text question, which frees the card
    let comment = free_text["id"].as_str().expect("id");
    let (status, answered) =
        answer(&fx, Caller::Browser, &task, comment, json!({"choice": 2})).await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    let freed = detail(&fx, &task).await;
    assert_eq!(freed["column_id"], json!(fx.review), "{freed}");
    assert_eq!(freed["labels"], json!([]), "{freed}");
}

#[tokio::test]
async fn an_owner_answer_should_keep_the_card_blocked_while_a_revoked_role_question_is_open() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    let (_, for_lead) = ask(&fx, &task, question_to(&fx, Some(LEAD_ROLE))).await;
    let (_, for_owner) = ask(&fx, &task, question(&fx)).await;
    let lead = fx
        .db
        .list_agent_roles(fx.user_id.as_str())
        .expect("roles")
        .into_iter()
        .find(|role| role.name == LEAD_ROLE)
        .expect("lead role");
    fx.db
        .revoke_agent_role(fx.user_id.as_str(), &lead.id, &fx.board_id)
        .expect("revoke")
        .expect("grant");

    // Answer the owner's question while the revoked role's waits
    let comment = for_owner["id"].as_str().expect("id");
    let (status, answered) =
        answer(&fx, Caller::Browser, &task, comment, json!({"choice": 2})).await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    let blocked = detail(&fx, &task).await;
    assert_eq!(blocked["column_id"], json!(fx.blocked), "{blocked}");
    assert_eq!(blocked["labels"], json!([NEEDS_HUMAN_LABEL]), "{blocked}");

    // Answer the revoked role's question in the browser, which frees the card
    let comment = for_lead["id"].as_str().expect("id");
    let (status, answered) =
        answer(&fx, Caller::Browser, &task, comment, json!({"choice": 2})).await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    let freed = detail(&fx, &task).await;
    assert_eq!(freed["column_id"], json!(fx.review), "{freed}");
    assert_eq!(freed["labels"], json!([]), "{freed}");
}

#[tokio::test]
async fn a_role_answer_should_keep_the_card_blocked_while_a_free_text_question_is_open() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;

    // Store a free-text addressee on the first question, then ask the role
    ask(&fx, &task, question(&fx)).await;
    store_addressee(&fx, &task, "pomb/gone");
    let (_, for_lead) = ask(&fx, &task, question_to(&fx, Some(LEAD_ROLE))).await;

    // Answer as the role while the free-text question waits
    let lead = Caller::Header("authorization", &fx.role_lead);
    let comment = for_lead["id"].as_str().expect("id");
    let (status, answered) = answer(&fx, lead, &task, comment, json!({"choice": 1})).await;

    assert_eq!(status, StatusCode::OK, "{answered}");
    let blocked = detail(&fx, &task).await;
    assert_eq!(blocked["column_id"], json!(fx.blocked), "{blocked}");
    assert_eq!(blocked["labels"], json!([NEEDS_HUMAN_LABEL]), "{blocked}");
    assert_ne!(question_answer(&fx, &task, comment).await, Value::Null);
}

#[tokio::test]
async fn a_role_question_on_a_locked_card_should_pass_and_leave_the_card_alone() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = locked_card_in(&fx, &fx.todo).await;

    // Make the newest comment a token's, which refuses a question for the owner
    let (status, noted) = send(
        &fx,
        Caller::Token,
        "POST",
        &format!("/api/tasks/{task}/comments"),
        Some(json!({"body": "Looking"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{noted}");
    let before = row(&fx, &task);
    let (status, refused) = ask(&fx, &task, question(&fx)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");

    // Pass a question for a role, which is a plain comment on a locked card
    let (status, asked) = ask(&fx, &task, question_to(&fx, Some("lead"))).await;

    assert_eq!(status, StatusCode::OK, "{asked}");
    let after = row(&fx, &task);
    assert_eq!(after.column_id, fx.todo);
    assert_eq!(after.position, before.position);
    assert_eq!(after.labels, [NEEDS_HUMAN_LABEL]);
    assert_eq!(after.comments.len(), 3);
}

const OPEN_QUESTIONS: &str = "/api/questions/open";

async fn open_questions(fx: &Fixture, caller: Caller<'_>) -> Vec<Value> {
    let (status, list) = send(fx, caller, "GET", OPEN_QUESTIONS, None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    list.as_array().expect("a list").clone()
}

fn open_task_ids(list: &[Value]) -> Vec<&str> {
    list.iter()
        .map(|item| item["task_id"].as_str().expect("task_id"))
        .collect()
}

#[tokio::test]
async fn the_open_questions_should_hold_only_those_addressed_to_the_caller() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let for_owner = card(&fx, json!({})).await;
    let for_lead = card(&fx, json!({})).await;
    let for_bob = card(&fx, json!({})).await;
    let for_reviewer = card(&fx, json!({})).await;
    ask(&fx, &for_owner, question_to(&fx, None)).await;
    ask(&fx, &for_lead, question_to(&fx, Some("lead"))).await;
    ask(&fx, &for_bob, question_to(&fx, Some("bob"))).await;
    ask(&fx, &for_reviewer, question_to(&fx, Some("reviewer"))).await;
    let lead = Caller::Header("authorization", &fx.role_lead);
    let reviewer = Caller::Header("authorization", &fx.role_reviewer);
    let bob = Caller::Header("cookie", &fx.bob);

    let cases = [
        (Caller::Browser, &for_owner),
        (Caller::Token, &for_owner),
        (Caller::Lead, &for_owner),
        (lead, &for_lead),
        (reviewer, &for_reviewer),
        (bob, &for_bob),
    ];
    for (caller, expected) in cases {
        let list = open_questions(&fx, caller).await;

        assert_eq!(open_task_ids(&list), [expected.as_str()], "{list:?}");
    }
}

#[tokio::test]
async fn an_open_question_row_should_name_its_card_board_column_asker_and_age() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    let (_, asked) = ask(&fx, &task, question_to(&fx, None)).await;
    let lead = card(&fx, json!({})).await;
    ask(&fx, &lead, question_to(&fx, Some("lead"))).await;

    let list = open_questions(&fx, Caller::Browser).await;

    assert_eq!(list.len(), 1, "{list:?}");
    let item = &list[0];
    assert_eq!(item["task_id"], json!(task));
    assert_eq!(item["task_name"], "Card");
    assert_eq!(item["board_id"], json!(fx.board_id));
    assert_eq!(item["board_name"], "Questions");
    assert_eq!(item["column_id"], json!(fx.blocked));
    assert_eq!(item["column_name"], "Waiting");
    assert_eq!(item["comment_id"], asked["id"]);
    assert_eq!(item["question"], "Ship the migration now?");
    assert_eq!(item["asker"], asked["author"]);
    assert_eq!(item["asked_at"], asked["created_at"]);
    assert!(item["age_seconds"].as_i64().is_some(), "{item}");
    let role = open_questions(&fx, Caller::Header("authorization", &fx.role_lead)).await;
    assert_eq!(role[0]["column_name"], TEST_TODO_COLUMN, "{role:?}");
}

#[tokio::test]
async fn an_answered_question_should_drop_out_of_the_open_questions() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let owner = card(&fx, json!({})).await;
    let role = card(&fx, json!({})).await;
    let (_, for_owner) = ask(&fx, &owner, question_to(&fx, None)).await;
    let (_, for_role) = ask(&fx, &role, question_to(&fx, Some("lead"))).await;
    let lead = Caller::Header("authorization", &fx.role_lead);

    let body = json!({"choice": 2});
    let (status, answered) =
        answer(&fx, lead, &role, for_role["id"].as_str().expect("id"), body).await;
    assert_eq!(status, StatusCode::OK, "{answered}");

    assert!(open_questions(&fx, lead).await.is_empty());
    assert_eq!(
        open_task_ids(&open_questions(&fx, Caller::Browser).await),
        [owner.as_str()]
    );
    let body = json!({"choice": 2, "quote": "go review it first"});
    let id = for_owner["id"].as_str().expect("id");
    let (status, answered) = answer(&fx, Caller::Token, &owner, id, body).await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    assert!(open_questions(&fx, Caller::Browser).await.is_empty());
}

#[tokio::test]
async fn a_question_on_a_board_the_caller_cannot_read_should_never_appear() {
    let fx = fixture();
    let other = fx.db.create_board(&fx.user_id, "Other").expect("board");
    let column = fx.db.create_column(&other, "Open", None).expect("column");
    let auditor = issue_role_token(&fx.db, &fx.user_id, &other, "auditor");
    let (status, task) = send(
        &fx,
        Caller::Browser,
        "POST",
        "/api/tasks",
        Some(json!({"column_id": column, "name": "Hidden"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{task}");
    let task = task["id"].as_str().expect("id");
    let mut hidden = question_without_columns(&fx);
    hidden["addressee"] = json!("auditor");
    let (status, asked) = ask(&fx, task, hidden).await;
    assert_eq!(status, StatusCode::OK, "{asked}");

    let own = open_questions(&fx, Caller::Header("authorization", &auditor)).await;
    assert_eq!(open_task_ids(&own), [task], "{own:?}");
    assert_eq!(own[0]["board_name"], "Other");
    for caller in [
        Caller::Header("authorization", &fx.role_lead),
        Caller::Header("cookie", &fx.bob),
        Caller::Browser,
    ] {
        assert!(open_questions(&fx, caller).await.is_empty());
    }
}

#[tokio::test]
async fn a_free_text_addressee_stored_earlier_should_list_for_the_owner_only() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    ask(&fx, &task, question(&fx)).await;
    store_addressee(&fx, &task, "pomb/lead");

    let owner = open_questions(&fx, Caller::Browser).await;

    assert_eq!(open_task_ids(&owner), [task.as_str()], "{owner:?}");
    for caller in [
        Caller::Header("authorization", &fx.role_lead),
        Caller::Header("cookie", &fx.bob),
    ] {
        assert!(open_questions(&fx, caller).await.is_empty());
    }
}

#[tokio::test]
async fn the_open_questions_should_refuse_a_caller_with_no_credentials() {
    let fx = fixture();

    let (status, refused) = send(
        &fx,
        Caller::Header("x-none", "1"),
        "GET",
        OPEN_QUESTIONS,
        None,
    )
    .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED, "{refused}");
}

#[tokio::test]
async fn a_done_card_should_leave_the_open_questions_until_it_moves_out() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    ask(&fx, &task, question(&fx)).await;
    fx.db.set_column_done(&fx.done, true).expect("done column");

    // Move the card into the done column
    move_to(&fx, &task, &fx.done).await;

    // Move it back out
    assert!(open_questions(&fx, Caller::Browser).await.is_empty());
    move_to(&fx, &task, &fx.todo).await;
    let back = open_questions(&fx, Caller::Browser).await;
    assert_eq!(open_task_ids(&back), [task.as_str()], "{back:?}");
}

#[tokio::test]
async fn a_done_column_should_be_found_by_its_flag_and_never_by_its_name() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let flagged = card(&fx, json!({})).await;
    let named = card(&fx, json!({})).await;
    ask(&fx, &flagged, question(&fx)).await;
    ask(&fx, &named, question(&fx)).await;

    // Flag one column done and leave another named Done unflagged
    let called_done = fx
        .db
        .create_column(&fx.board_id, TEST_DONE_COLUMN, None)
        .expect("column");
    fx.db.set_column_done(&fx.done, true).expect("done column");

    // Move one card into each column
    move_to(&fx, &flagged, &fx.done).await;
    move_to(&fx, &named, &called_done).await;

    // Read the list
    let list = open_questions(&fx, Caller::Browser).await;
    assert_eq!(open_task_ids(&list), [named.as_str()], "{list:?}");
}

#[tokio::test]
async fn the_open_questions_description_should_state_the_done_column_rule() {
    let fx = fixture();

    // Fetch the spec
    let (status, spec) = send(&fx, Caller::Browser, "GET", "/api/v1/openapi.json", None).await;

    // Read the description of the list
    assert_eq!(status, StatusCode::OK, "{spec}");
    let description = spec["paths"][OPEN_QUESTIONS]["get"]["description"]
        .as_str()
        .expect("description");
    assert!(
        description.contains("Done column") && description.contains("is_done"),
        "{description}"
    );
}

fn backdate_question(fx: &Fixture, task: &str, created_at: chrono::DateTime<chrono::Utc>) {
    fx.db
        .apply_task_change(task, Actor::SYSTEM, |row| {
            for comment in &mut row.comments {
                comment.created_at = created_at.to_rfc3339();
            }
            ((), true)
        })
        .expect("change")
        .expect("task");
}

#[tokio::test]
async fn the_open_questions_should_list_the_oldest_first_with_their_age() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let newer = card(&fx, json!({})).await;
    let older = card(&fx, json!({})).await;
    ask(&fx, &newer, question_to(&fx, None)).await;
    ask(&fx, &older, question_to(&fx, None)).await;
    let now = chrono::Utc::now();
    backdate_question(&fx, &newer, now - chrono::Duration::hours(1));
    backdate_question(&fx, &older, now - chrono::Duration::hours(3));

    let list = open_questions(&fx, Caller::Browser).await;

    assert_eq!(
        open_task_ids(&list),
        [older.as_str(), newer.as_str()],
        "{list:?}"
    );
    assert!(
        list[0]["age_seconds"].as_i64().expect("age") >= 3 * 3600,
        "{list:?}"
    );
    assert!(
        list[1]["age_seconds"].as_i64().expect("age") >= 3600,
        "{list:?}"
    );
    assert!(
        list[1]["age_seconds"].as_i64().expect("age") < 3 * 3600,
        "{list:?}"
    );
}

#[tokio::test]
async fn a_question_that_names_the_owner_should_list_for_the_owner_only() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    ask(&fx, &task, question_to(&fx, Some("owner"))).await;

    let owner = open_questions(&fx, Caller::Browser).await;

    assert_eq!(open_task_ids(&owner), [task.as_str()], "{owner:?}");
    for caller in [
        Caller::Header("authorization", &fx.role_lead),
        Caller::Header("cookie", &fx.bob),
    ] {
        assert!(open_questions(&fx, caller).await.is_empty());
    }
}

fn with_tier_label(fx: &Fixture, task: &str) {
    fx.db
        .set_task_labels(
            task,
            &["keep".to_string(), EscalationTier::Lead.label().to_string()],
        )
        .expect("labels");
}

fn count_of(task: &TaskRow, kind: HistoryKind) -> usize {
    task.history
        .iter()
        .filter(|event| event.kind == kind)
        .count()
}

#[tokio::test]
async fn a_question_for_the_owner_should_drop_the_tier_labels_in_one_write() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    with_tier_label(&fx, &task);
    let before = row(&fx, &task);

    // Ask the owner a question on the labelled card
    let (status, body) = ask(&fx, &task, question(&fx)).await;

    // Read the card back and count the new events
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = row(&fx, &task);
    assert_eq!(after.labels, ["keep", NEEDS_HUMAN_LABEL]);
    assert_eq!(after.column_id, fx.blocked);
    let labelled = count_of(&after, HistoryKind::LabelsUpdated);
    assert_eq!(labelled, count_of(&before, HistoryKind::LabelsUpdated) + 1);
}

#[tokio::test]
async fn a_question_for_an_agent_role_should_keep_the_tier_label() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    with_tier_label(&fx, &task);

    // Ask the lead role a question on the labelled card
    let (status, body) = ask(&fx, &task, question_to(&fx, Some("lead"))).await;

    // Read the card back
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = row(&fx, &task);
    assert_eq!(after.labels, ["keep", EscalationTier::Lead.label()]);
}

#[tokio::test]
async fn a_question_refused_by_a_wip_limit_should_leave_the_labels() {
    let fx = fixture();

    // Fill the Blocked column to its limit
    let (status, patched) = send(
        &fx,
        Caller::Browser,
        "PATCH",
        &format!("/api/columns/{}", fx.blocked),
        Some(json!({"is_blocked": true, "wip_limit": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    let (status, view) = send(
        &fx,
        Caller::Browser,
        "PUT",
        &format!("/api/boards/{}/config", fx.board_id),
        Some(json!({"limit_mode": LimitMode::Refuse.as_str()})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let (status, filler) = send(
        &fx,
        Caller::Browser,
        "POST",
        "/api/tasks",
        Some(json!({"column_id": fx.blocked, "name": "Filler"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{filler}");

    // Label a card and ask the owner a question the limit refuses
    let task = card(&fx, json!({})).await;
    with_tier_label(&fx, &task);
    let before = row(&fx, &task);
    let (status, body) = ask(&fx, &task, question(&fx)).await;

    // Read the card back
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let after = row(&fx, &task);
    assert_eq!(after.labels, before.labels);
    assert_eq!(after.history.len(), before.history.len());
}

#[tokio::test]
async fn a_question_holding_another_fence_should_leave_the_owner_and_labels() {
    let fx = fixture();

    // Grab a card and build a question guarded by the wrong fence
    let task = card(&fx, json!({})).await;
    with_tier_label(&fx, &task);
    let grab = GrabRequest {
        holder: OwnerHolder::Agent {
            token_id: None,
            name: "agent-7".to_string(),
        },
        ttl_seconds: Some(600),
        take_over: false,
        role: None,
    };
    fx.db.grab_owner(&task, &grab, Actor::SYSTEM).expect("grab");
    let before = row(&fx, &task);
    let new = NewComment {
        author: "agent",
        body: "Ship it?",
        actor_kind: ActorKind::ApiToken,
        credential_kind: WriterKind::Agent,
        token_name: Some("agent-7"),
        token_id: None,
        account_id: None,
        kind: Some("question"),
        proposal: None,
    };
    let asked: CommentQuestion = serde_json::from_value(question(&fx)).expect("question");
    let guard = QuestionGuard {
        fence: Some(before.claim_fence + 1),
        owner_last: false,
        single_mode: false,
    };

    // Post the question
    let written = fx
        .db
        .post_question(&task, new, asked, None, guard, Actor::SYSTEM)
        .expect("post");

    // Read the card back
    assert!(matches!(written, QuestionWrite::StaleFence), "{written:?}");
    let after = row(&fx, &task);
    assert_eq!(after.owner, before.owner);
    assert_eq!(after.claim_fence, before.claim_fence);
    assert_eq!(after.labels, before.labels);
    assert_eq!(after.history.len(), before.history.len());
}

#[tokio::test]
async fn a_labels_write_that_adds_needs_human_should_drop_the_tier_labels() {
    let fx = fixture();
    let task = card(&fx, json!({})).await;
    with_tier_label(&fx, &task);
    let before = row(&fx, &task);

    // Add needs:human with a labels patch
    let (status, body) = send(
        &fx,
        Caller::Browser,
        "PATCH",
        &format!("/api/tasks/{task}"),
        Some(json!({"labels_add": [NEEDS_HUMAN_LABEL]})),
    )
    .await;

    // Read the card back and count the new events
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = row(&fx, &task);
    assert_eq!(after.labels, ["keep", NEEDS_HUMAN_LABEL]);
    let labelled = count_of(&after, HistoryKind::LabelsUpdated);
    assert_eq!(labelled, count_of(&before, HistoryKind::LabelsUpdated) + 1);
}

#[tokio::test]
async fn a_labels_write_that_keeps_needs_human_should_leave_the_tier_label_alone() {
    let fx = fixture();

    // Take a card that already waits on the owner
    let task = card(&fx, json!({})).await;
    fx.db
        .set_task_labels(&task, &[NEEDS_HUMAN_LABEL.to_string()])
        .expect("labels");

    // Replace the labels with a set that keeps needs:human
    let (status, body) = send(
        &fx,
        Caller::Browser,
        "PATCH",
        &format!("/api/tasks/{task}"),
        Some(json!({"labels": [NEEDS_HUMAN_LABEL, EscalationTier::Lead.label()]})),
    )
    .await;

    // Read the card back
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = row(&fx, &task);
    assert_eq!(
        after.labels,
        [NEEDS_HUMAN_LABEL, EscalationTier::Lead.label()]
    );
}

#[tokio::test]
async fn set_task_labels_should_drop_the_tier_labels_only_when_it_adds_needs_human() {
    let fx = fixture();
    let task = card(&fx, json!({})).await;
    with_tier_label(&fx, &task);

    // Swap the tier label, which keeps it
    fx.db
        .set_task_labels(
            &task,
            &[
                "keep".to_string(),
                EscalationTier::Planner.label().to_string(),
            ],
        )
        .expect("labels");
    assert_eq!(
        row(&fx, &task).labels,
        ["keep", EscalationTier::Planner.label()]
    );

    // Add needs:human, which drops it
    fx.db
        .set_task_labels(
            &task,
            &[
                EscalationTier::Planner.label().to_string(),
                NEEDS_HUMAN_LABEL.to_string(),
            ],
        )
        .expect("labels");
    let after = row(&fx, &task);
    assert_eq!(after.labels, [NEEDS_HUMAN_LABEL]);
}

async fn modal_html(fx: &Fixture, caller: Caller<'_>, task: &str) -> String {
    let (status, html) = send(fx, caller, "GET", &format!("/api/tasks/{task}/modal"), None).await;
    assert_eq!(status, StatusCode::OK);
    html.as_str().expect("html").to_string()
}

#[tokio::test]
async fn the_task_modal_should_draw_an_open_question_with_live_choice_buttons() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let for_owner = card(&fx, json!({})).await;
    let for_bob = card(&fx, json!({})).await;
    let for_role = card(&fx, json!({})).await;
    ask(&fx, &for_owner, question_to(&fx, None)).await;
    ask(&fx, &for_bob, question_to(&fx, Some("bob"))).await;
    ask(&fx, &for_role, question_to(&fx, Some("lead"))).await;
    let member = Caller::Header("cookie", &fx.bob);

    // Draw a button per choice for the owner of an owner question, with its column and the star
    let owner_sees = modal_html(&fx, Caller::Browser, &for_owner).await;
    assert_eq!(owner_sees.matches("data-question-choice=").count(), 2);
    assert!(
        owner_sees.contains("data-question-choice=\"1\""),
        "{owner_sees}"
    );
    assert!(owner_sees.contains("&rarr; Review"), "{owner_sees}");
    assert!(owner_sees.contains(">recommended</small>"), "{owner_sees}");
    assert!(owner_sees.contains("data-question-form="), "{owner_sees}");
    assert!(owner_sees.contains("The rollback path is untested"));
    assert!(owner_sees.contains(">For owner</p>"), "{owner_sees}");

    // Draw none for a member the owner's question is not for, and none for the owner on a member's
    let member_sees = modal_html(&fx, member, &for_owner).await;
    assert!(
        !member_sees.contains("data-question-choice="),
        "{member_sees}"
    );
    assert!(member_sees.contains("Ship the migration now?"));
    let owner_on_bobs = modal_html(&fx, Caller::Browser, &for_bob).await;
    assert!(
        !owner_on_bobs.contains("data-question-choice="),
        "{owner_on_bobs}"
    );

    // Draw buttons for the addressed member, and none in a browser for a role's question
    let bob_sees = modal_html(&fx, member, &for_bob).await;
    assert_eq!(bob_sees.matches("data-question-choice=").count(), 2);
    let owner_on_role = modal_html(&fx, Caller::Browser, &for_role).await;
    assert!(
        !owner_on_role.contains("data-question-choice="),
        "{owner_on_role}"
    );
    assert!(
        !owner_on_role.contains("data-question-form="),
        "{owner_on_role}"
    );
}

#[tokio::test]
async fn the_task_modal_should_show_an_answered_question_with_its_answerer_and_no_buttons() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let picked = card(&fx, json!({})).await;
    let typed = card(&fx, json!({})).await;
    let (_, first) = ask(&fx, &picked, question(&fx)).await;
    let (_, second) = ask(&fx, &typed, question(&fx)).await;
    let first = first["id"].as_str().expect("id");
    let second = second["id"].as_str().expect("id");

    // Answer one question with a choice and the other with an Other text
    answer(&fx, Caller::Browser, &picked, first, json!({"choice": 2})).await;
    answer(
        &fx,
        Caller::Browser,
        &typed,
        second,
        json!({"other": "Wait <a week>"}),
    )
    .await;

    // Show the chosen label and the answerer with no buttons
    let chose = modal_html(&fx, Caller::Browser, &picked).await;
    assert!(!chose.contains("data-question-choice="), "{chose}");
    assert!(!chose.contains("data-question-form="), "{chose}");
    assert!(
        chose.contains("Chose: <strong>Review first</strong>"),
        "{chose}"
    );
    assert!(chose.contains("by admin"), "{chose}");

    // Show the Other text escaped, with no buttons
    let other = modal_html(&fx, Caller::Browser, &typed).await;
    assert!(!other.contains("data-question-choice="), "{other}");
    assert!(
        other.contains("Other: <strong>Wait &lt;a week&gt;</strong>"),
        "{other}"
    );
}

#[tokio::test]
async fn the_task_modal_should_draw_no_buttons_for_a_token_or_a_viewer() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    ask(&fx, &task, question_to(&fx, None)).await;

    // Draw buttons for the owner in the browser as the baseline
    let owner = modal_html(&fx, Caller::Browser, &task).await;
    assert!(owner.contains("data-question-choice="), "{owner}");

    // Draw none for a token, and none for a viewer of the board
    let token = modal_html(&fx, Caller::Lead, &task).await;
    assert!(!token.contains("data-question-choice="), "{token}");
    assert!(token.contains("Ship the migration now?"));
    let viewer = modal_html(&fx, Caller::Header("cookie", &fx.carol), &task).await;
    assert!(!viewer.contains("data-question-choice="), "{viewer}");
    assert!(!viewer.contains("data-question-form="), "{viewer}");
    assert!(viewer.contains("Ship the migration now?"));
}

#[tokio::test]
async fn the_task_modal_should_draw_a_choice_with_no_column_without_an_arrow() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;
    let mut asked = question(&fx);
    asked["choices"] =
        json!([{"label": "Leave it be"}, {"label": "Ship it", "column_id": fx.done}]);
    ask(&fx, &task, asked).await;

    let html = modal_html(&fx, Caller::Browser, &task).await;

    assert!(html.contains("1. Leave it be</button>"), "{html}");
    assert_eq!(html.matches("&rarr;").count(), 1, "{html}");
}

async fn questions_html(fx: &Fixture, caller: Caller<'_>) -> String {
    let (status, html) = send(fx, caller, "GET", "/questions", None).await;
    assert_eq!(status, StatusCode::OK, "{html}");
    html.as_str().expect("html").to_string()
}

async fn hold_every_board_slot(fx: &Fixture) -> Vec<OwnedSemaphorePermit> {
    let mut held = Vec::new();
    for _ in 0..AppState::BOARDS_AT_ONCE {
        held.push(fx.state.boards.clone().acquire_owned().await.expect("slot"));
    }
    held
}

#[tokio::test(start_paused = true)]
async fn questions_page_should_answer_busy_while_the_board_slots_are_held() {
    let fx = fixture();

    // Hold every whole-board slot of the server
    let held = hold_every_board_slot(&fx).await;

    // The page finds no free slot and answers busy
    let (status, busy) = send(&fx, Caller::Token, "GET", "/questions", None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{busy}");
    assert_eq!(busy["code"], "busy");

    // Release the slots and see the page served again
    drop(held);
    let html = questions_html(&fx, Caller::Token).await;
    assert!(html.contains("data-page=\"questions\""), "{html}");
    assert_eq!(
        fx.state.boards.available_permits(),
        AppState::BOARDS_AT_ONCE
    );
}

#[tokio::test(start_paused = true)]
async fn the_open_questions_should_answer_busy_while_the_board_slots_are_held() {
    let fx = fixture();

    // Hold every whole-board slot of the server
    let held = hold_every_board_slot(&fx).await;

    // The list finds no free slot and answers busy
    let (status, busy) = send(&fx, Caller::Token, "GET", OPEN_QUESTIONS, None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{busy}");
    assert_eq!(busy["code"], "busy");

    // Release the slots and see the list served again
    drop(held);
    assert!(open_questions(&fx, Caller::Token).await.is_empty());
    assert_eq!(
        fx.state.boards.available_permits(),
        AppState::BOARDS_AT_ONCE
    );
}

#[tokio::test]
async fn questions_page_should_group_open_questions_by_board() {
    let fx = fixture();

    // Ask the owner on this board and on a second board, and ask a role on this board
    mark_blocked(&fx).await;
    let first = card(&fx, json!({})).await;
    ask(&fx, &first, question_to(&fx, None)).await;
    let other = fx.db.create_board(&fx.user_id, "Other").expect("board");
    let column = fx
        .db
        .create_column(&other, "Elsewhere", None)
        .expect("column");
    let (status, config) = send(
        &fx,
        Caller::Browser,
        "PUT",
        &format!("/api/boards/{other}/config"),
        Some(json!({"blocked_column_id": column})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{config}");
    let (status, made) = send(
        &fx,
        Caller::Browser,
        "POST",
        "/api/tasks",
        Some(json!({"column_id": column, "name": "Far card"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let far = made["id"].as_str().expect("id");
    let (status, asked) = ask(&fx, far, question_without_columns(&fx)).await;
    assert_eq!(status, StatusCode::OK, "{asked}");
    let for_lead = card(&fx, json!({})).await;
    ask(&fx, &for_lead, question_to(&fx, Some("lead"))).await;

    let html = questions_html(&fx, Caller::Browser).await;

    // Each board holds its own card, column and question, and none holds the lead's
    let section = |board: &str| {
        let marker = format!("data-questions-board=\"{board}\"");
        let from = html.find(&marker).expect("board section");
        let rest = &html[from..];
        rest[..rest.find("</section>").expect("section end")].to_string()
    };
    assert_eq!(html.matches("data-questions-board=").count(), 2, "{html}");
    assert_eq!(html.matches("data-question-row=").count(), 2, "{html}");
    let own = section(&fx.board_id);
    assert!(
        own.contains(&format!("<a href=\"/t/{first}\">Card</a>")),
        "{own}"
    );
    assert!(own.contains("<td>Waiting</td>"), "{own}");
    assert!(own.contains("Ship the migration now?"), "{own}");
    assert!(own.contains("The rollback path is untested"), "{own}");
    assert!(
        own.contains("2. Review first <small class=\"tm-question-column\">&rarr; Review</small>"),
        "{own}"
    );
    let elsewhere = section(&other);
    assert!(
        elsewhere.contains(&format!("<a href=\"/t/{far}\">Far card</a>")),
        "{elsewhere}"
    );
    assert!(elsewhere.contains("<td>Elsewhere</td>"), "{elsewhere}");
    assert!(!html.contains(&format!("/t/{for_lead}")), "{html}");
    assert!(html.contains("data-page=\"questions\""), "{html}");
    assert!(html.contains("href=\"/questions\""), "{html}");
}

#[test]
fn question_age_should_word_each_bucket_at_its_boundaries() {
    let cases = [
        (0, "just now"),
        (59, "just now"),
        (60, "1m ago"),
        (3599, "59m ago"),
        (3600, "1h ago"),
        (86399, "23h ago"),
        (86400, "1d ago"),
    ];
    for (seconds, words) in cases {
        assert_eq!(question_age(seconds), words, "{seconds}");
    }
}

#[tokio::test]
async fn questions_page_should_show_an_empty_state() {
    let fx = fixture();

    let html = questions_html(&fx, Caller::Browser).await;

    assert!(
        html.contains("<p class=\"settings-hint\" id=\"questions-empty\">No open questions.</p>"),
        "{html}"
    );
    assert!(!html.contains("data-question-row="), "{html}");
}

#[tokio::test]
async fn the_task_modal_should_list_question_addressees() {
    let fx = fixture();
    let task = card(&fx, json!({})).await;
    fx.db
        .create_agent_role(fx.user_id.as_str(), "idle", BTreeSet::new(), false)
        .expect("role with no grant");
    for handle in ["owner", "Reviewer"] {
        fx.db.create_user(handle).expect("member");
        fx.db
            .set_board_member(&fx.board_id, handle, BoardRole::Member)
            .expect("member of the board");
    }

    let html = modal_html(&fx, Caller::Browser, &task).await;

    // List the owner first, then the member who may write, then the roles on the board
    let start = html.find("data-qc-addressee").expect("addressee select");
    let select = &html[start..html[start..].find("</select>").expect("end") + start];
    let options: Vec<&str> = select.split("<option value=\"").skip(1).collect();
    assert_eq!(options.len(), 4, "{select}");
    assert!(options[0].starts_with("owner\">Owner</option>"), "{select}");
    assert!(options[1].starts_with("bob\">bob</option>"), "{select}");
    assert!(options[2].starts_with("lead\">lead</option>"), "{select}");
    assert!(
        options[3].starts_with("reviewer\">reviewer</option>"),
        "{select}"
    );

    // Leave out the viewer, who may not answer
    assert!(!select.contains("carol"), "{select}");

    // Leave out a role with no grant on the board, and a member a name would resolve past
    assert!(!select.contains("idle"), "{select}");
    assert!(!select.contains("Reviewer"), "{select}");
    assert_eq!(select.matches("value=\"owner\"").count(), 1, "{select}");

    // Offer each column of the board for a choice, beside the empty option
    for column in [&fx.todo, &fx.blocked, &fx.review, &fx.done] {
        assert!(
            html.contains(&format!("<option value=\"{column}\">")),
            "{html}"
        );
    }
    assert!(
        html.contains("<option value=\"\">Moves no card</option>"),
        "{html}"
    );
}

#[tokio::test]
async fn question_should_store_the_posting_account() {
    let fx = fixture();
    mark_blocked(&fx).await;
    let task = card(&fx, json!({})).await;

    let (status, asked) = ask(&fx, &task, question(&fx)).await;

    assert_eq!(status, StatusCode::OK, "{asked}");
    assert_eq!(asked["account_id"], fx.user_id.as_str());
}
