use axum::http::StatusCode;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::router;
use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{TEST_BODY_4_MIB_BYTES, held_disk};
use crate::AppState;
use crate::auth::new_api_token_record;
use crate::db::support::{with_disk, with_limits};
use crate::db::{Db, NewComment};
use crate::models::{
    AI_AUTHOR, AI_COMMENT_KINDS, AccountId, Actor, ActorKind, AuthScope, PROPOSAL_KIND, TaskRow,
};

/// The credential a request carries.
#[derive(Copy, Clone)]
enum Caller {
    Browser,
    Token,
}

struct Fixture {
    _dir: tempfile::TempDir,
    db: Db,
    user_id: AccountId,
    app: axum::Router,
    cookie: String,
    bearer: String,
    todo: String,
    review: String,
    foreign: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("proposals.redb");
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    let user_id = db.create_user("admin").expect("create user");
    let session = db.create_session(&user_id, "").expect("session");
    let (record, raw) = new_api_token_record(&user_id, "agent-7", AuthScope::Work, None);
    db.create_api_token(&record).expect("token");
    let board_id = db.create_board(&user_id, "Proposals").expect("board");
    let todo = db.create_column(&board_id, "Todo", None).expect("column");
    let review = db.create_column(&board_id, "Review", None).expect("column");
    let other = db.create_board(&user_id, "Other").expect("other board");
    let foreign = db.create_column(&other, "Elsewhere", None).expect("column");
    let app = router(with_limits(
        with_disk(
            AppState::new(db.clone(), None, passkey_mode()),
            held_disk(&db),
        ),
        unthrottled_limits(),
    ));
    Fixture {
        _dir: dir,
        db,
        user_id,
        app,
        cookie: format!("session={session}"),
        bearer: format!("Bearer {raw}"),
        todo,
        review,
        foreign,
    }
}

async fn send(
    fx: &Fixture,
    caller: Caller,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let builder = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("accept", "application/json");
    let mut builder = match caller {
        Caller::Token => builder.header("authorization", &fx.bearer),
        Caller::Browser => builder.header("cookie", &fx.cookie),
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

async fn card(fx: &Fixture) -> String {
    let (status, task) = send(
        fx,
        Caller::Browser,
        "POST",
        "/api/tasks",
        Some(json!({"column_id": fx.todo, "name": "Card"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{task}");
    task["id"].as_str().expect("id").to_string()
}

async fn post(fx: &Fixture, caller: Caller, task: &str, body: Value) -> (StatusCode, Value) {
    send(
        fx,
        caller,
        "POST",
        &format!("/api/tasks/{task}/comments"),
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

fn row(fx: &Fixture, task: &str) -> TaskRow {
    fx.db
        .account(&fx.user_id)
        .task(task)
        .expect("read")
        .expect("task")
        .row()
        .clone()
}

fn move_action(fx: &Fixture) -> Value {
    json!({"move": {"column_id": fx.review, "reason": "The work is ready to look at"}})
}

fn note_action() -> Value {
    json!({"note": {"text": "The migration has no rollback", "reason": "Nobody can undo it"}})
}

fn outcome_action() -> Value {
    json!({"add_outcome": {"text": "A rollback test exists", "reason": "It proves the undo path"}})
}

fn proposal(fx: &Fixture) -> Value {
    json!({
        "brief": "The card is close, but the migration cannot be undone.",
        "actions": [move_action(fx), note_action(), outcome_action()],
    })
}

/// Checks a reply is `status` and its message holds `part`.
fn assert_refused_as(reply: &(StatusCode, Value), status: StatusCode, part: &str) {
    let (got, error) = reply;
    assert_eq!(*got, status, "{error}");
    assert!(
        error.to_string().contains(part),
        "the message should hold {part:?}: {error}"
    );
}

/// Checks a reply is a 400 whose message holds `part`.
fn assert_refused(reply: &(StatusCode, Value), part: &str) {
    assert_refused_as(reply, StatusCode::BAD_REQUEST, part);
}

/// Posts `body` as the browser and checks the 400 named `part` left the card untouched.
async fn assert_refused_untouched(fx: &Fixture, task: &str, body: Value, part: &str) {
    let before = detail(fx, task).await;
    let reply = post(fx, Caller::Browser, task, body.clone()).await;
    assert_refused(&reply, part);
    assert!(row(fx, task).comments.is_empty(), "{body} stored a comment");
    assert_eq!(detail(fx, task).await, before, "{body} changed the card");
}

#[tokio::test]
async fn proposal_comment_should_store_brief_actions_and_reasons() {
    let fx = fixture();
    let task = card(&fx).await;

    let (status, comment) = post(
        &fx,
        Caller::Browser,
        &task,
        json!({"proposal": proposal(&fx)}),
    )
    .await;

    // The reply holds the proposal as the owner's comment
    assert_eq!(status, StatusCode::OK, "{comment}");
    assert_eq!(comment["kind"], PROPOSAL_KIND);
    assert_eq!(comment["actor_kind"], "user");
    assert_eq!(comment["token_name"], Value::Null);
    assert_ne!(comment["author"], AI_AUTHOR);
    let stored = &comment["proposal"];
    assert_eq!(
        stored["brief"],
        "The card is close, but the migration cannot be undone."
    );
    assert_eq!(
        stored["actions"],
        json!([move_action(&fx), note_action(), outcome_action()])
    );
    assert_eq!(stored["resolution"], Value::Null);
    assert_eq!(comment["body"], stored["brief"]);

    // The comment list and the stored row hold it too
    let (status, list) = send(
        &fx,
        Caller::Browser,
        "GET",
        &format!("/api/tasks/{task}/comments"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list[0]["proposal"], comment["proposal"]);
    let saved = row(&fx, &task).comments;
    assert_eq!(saved.len(), 1);
    let saved = saved[0].proposal.as_ref().expect("stored proposal");
    assert_eq!(saved.actions.len(), 3);
    assert!(saved.resolution.is_none());
}

#[tokio::test]
async fn proposal_with_a_foreign_column_should_be_refused() {
    let fx = fixture();
    let task = card(&fx).await;
    let eleven: Vec<Value> = (0..11).map(|_| note_action()).collect();
    let ten: Vec<Value> = (0..10).map(|_| note_action()).collect();
    let foreign_move = json!({"move": {"column_id": fx.foreign, "reason": "Elsewhere"}});
    let unknown_move = json!({"move": {"column_id": "no-such-column", "reason": "Nowhere"}});

    // A column of another board or none at all
    assert_refused_untouched(
        &fx,
        &task,
        json!({"proposal": {"brief": "Move it", "actions": [note_action(), foreign_move]}}),
        "action 2 column_id",
    )
    .await;
    assert_refused_untouched(
        &fx,
        &task,
        json!({"proposal": {"brief": "Move it", "actions": [unknown_move]}}),
        "action 1 column_id",
    )
    .await;

    // A blank brief, no action and one action too many
    assert_refused_untouched(
        &fx,
        &task,
        json!({"proposal": {"brief": "  ", "actions": [note_action()]}}),
        "proposal brief",
    )
    .await;
    assert_refused_untouched(
        &fx,
        &task,
        json!({"proposal": {"brief": "Nothing to do", "actions": []}}),
        "proposal actions",
    )
    .await;
    assert_refused_untouched(
        &fx,
        &task,
        json!({"proposal": {"brief": "Too much to do", "actions": eleven}}),
        "proposal actions",
    )
    .await;

    // Ten actions still post
    let (status, comment) = post(
        &fx,
        Caller::Browser,
        &task,
        json!({"proposal": {"brief": "Ten is the limit", "actions": ten}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{comment}");
}

#[tokio::test]
async fn proposal_with_a_url_should_be_refused() {
    let fx = fixture();
    let task = card(&fx).await;
    let reason = "It is wise";
    let cases = [
        (
            "See https://example.test for more",
            note_action(),
            "proposal brief",
        ),
        ("See HTTP://EXAMPLE.TEST", note_action(), "proposal brief"),
        (
            "Read www.example.test first",
            note_action(),
            "proposal brief",
        ),
        (
            "Fine brief",
            json!({"note": {"text": "Read WWW.example.test", "reason": reason}}),
            "proposal action 1 text",
        ),
        (
            "Fine brief",
            json!({"add_outcome": {"text": "Check http://a.test", "reason": reason}}),
            "proposal action 1 text",
        ),
        (
            "Fine brief",
            json!({"note": {"text": "Fine text", "reason": "Because https://a.test says so"}}),
            "proposal action 1 reason",
        ),
    ];

    // A URL in the brief, an action's text or its reason names that part
    for (brief, action, part) in cases {
        assert_refused_untouched(
            &fx,
            &task,
            json!({"proposal": {"brief": brief, "actions": [action]}}),
            part,
        )
        .await;
    }

    let second = json!({"proposal": {
        "brief": "Fine brief",
        "actions": [
            note_action(),
            {"add_outcome": {"text": "Fine", "reason": "See www.example.test"}},
        ],
    }});
    assert_refused_untouched(&fx, &task, second, "proposal action 2 reason").await;
}

#[tokio::test]
async fn ai_comment_kinds_should_be_refused_from_requests() {
    let fx = fixture();
    let task = card(&fx).await;
    let before = detail(&fx, &task).await;

    // A token's proposal is 403, valid or not
    for body in [proposal(&fx), json!({"brief": "", "actions": []})] {
        let result = post(&fx, Caller::Token, &task, json!({"proposal": body})).await;
        assert_refused_as(
            &result,
            StatusCode::FORBIDDEN,
            "only the browser session posts a proposal",
        );
    }

    // The kinds the server writes are refused from the browser and a token, in any case
    let server_kinds = AI_COMMENT_KINDS
        .into_iter()
        .filter(|kind| *kind != PROPOSAL_KIND);
    for caller in [Caller::Browser, Caller::Token] {
        for kind in server_kinds.clone() {
            for spelled in [kind.to_string(), kind.to_uppercase(), format!(" {kind} ")] {
                let result = post(
                    &fx,
                    caller,
                    &task,
                    json!({"body": "Looks fine", "kind": spelled}),
                )
                .await;
                assert_refused(&result, "written by the server only");
            }
        }
        let result = post(
            &fx,
            caller,
            &task,
            json!({"body": "Looks fine", "kind": PROPOSAL_KIND}),
        )
        .await;
        assert_refused(&result, "needs a proposal");
    }

    // A proposal takes no other kind
    let result = post(
        &fx,
        Caller::Browser,
        &task,
        json!({"proposal": proposal(&fx), "kind": "ai_note"}),
    )
    .await;
    assert_refused(&result, "written by the server only");
    let result = post(
        &fx,
        Caller::Browser,
        &task,
        json!({"proposal": proposal(&fx), "kind": "agent"}),
    )
    .await;
    assert_refused(&result, "has kind proposal");

    // Nothing was stored, and an ordinary kind still posts
    assert!(row(&fx, &task).comments.is_empty());
    assert_eq!(detail(&fx, &task).await, before);
    let (status, comment) = post(
        &fx,
        Caller::Token,
        &task,
        json!({"body": "Looks fine", "kind": "agent"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{comment}");
}

#[tokio::test]
async fn proposal_caps_should_count_characters_not_bytes() {
    let fx = fixture();
    let task = card(&fx).await;
    let wide = |count: usize| "é".repeat(count);
    let note = |text: String, reason: String| json!({"note": {"text": text, "reason": reason}});

    // A brief, text and reason at their caps in two-byte characters post
    let (status, comment) = post(
        &fx,
        Caller::Browser,
        &task,
        json!({"proposal": {
            "brief": wide(1200),
            "actions": [note(wide(500), wide(200))],
        }}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{comment}");
    let stored = row(&fx, &task).comments.len();

    // One character past a cap is refused and names its part
    let cases = [
        (wide(1201), wide(500), wide(200), "proposal brief"),
        (wide(1200), wide(501), wide(200), "proposal action 1 text"),
        (wide(1200), wide(500), wide(201), "proposal action 1 reason"),
    ];
    for (brief, text, reason, part) in cases {
        let result = post(
            &fx,
            Caller::Browser,
            &task,
            json!({"proposal": {"brief": brief, "actions": [note(text, reason)]}}),
        )
        .await;
        assert_refused(&result, part);
        assert_eq!(row(&fx, &task).comments.len(), stored, "{part} stored");
    }
}

#[tokio::test]
async fn proposal_beside_a_question_should_be_refused() {
    let fx = fixture();
    let task = card(&fx).await;
    let question = json!({
        "text": "Ship it?",
        "choices": [{"label": "Yes"}, {"label": "No"}],
        "recommended": 1,
        "why": "Only the owner knows",
    });

    assert_refused_untouched(
        &fx,
        &task,
        json!({"proposal": proposal(&fx), "question": question}),
        "a question or a proposal, not both",
    )
    .await;
}

#[tokio::test]
async fn ai_comment_should_refuse_an_edit() {
    let fx = fixture();
    let task = card(&fx).await;

    // A proposal from the browser and one comment of each kind the server writes
    let (status, posted) = post(
        &fx,
        Caller::Browser,
        &task,
        json!({"proposal": proposal(&fx)}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{posted}");
    let mut ids = vec![posted["id"].as_str().expect("id").to_string()];
    for kind in AI_COMMENT_KINDS
        .into_iter()
        .filter(|kind| *kind != PROPOSAL_KIND)
    {
        let new = NewComment {
            author: AI_AUTHOR,
            body: "The review says so",
            actor_kind: ActorKind::System,
            token_name: None,
            token_id: None,
            kind: Some(kind),
            proposal: None,
        };
        fx.db
            .add_comment(&task, new, Actor::AI, None)
            .expect("ai comment");
    }
    ids.extend(
        row(&fx, &task)
            .comments
            .iter()
            .skip(1)
            .map(|comment| comment.id.clone()),
    );
    assert_eq!(ids.len(), AI_COMMENT_KINDS.len());
    let before = row(&fx, &task).comments;
    let events = detail(&fx, &task).await;

    // Every AI comment refuses an edit from the browser and a token
    for id in &ids {
        for caller in [Caller::Browser, Caller::Token] {
            let result = send(
                &fx,
                caller,
                "PATCH",
                &format!("/api/tasks/{task}/comments/{id}"),
                Some(json!({"body": "Rewritten"})),
            )
            .await;
            assert_refused(&result, "an AI comment cannot be edited");
        }
    }

    // Nothing changed, and an ordinary comment still takes an edit
    let after = row(&fx, &task).comments;
    assert_eq!(after.len(), before.len());
    for (was, now) in before.iter().zip(&after) {
        assert_eq!(was.body, now.body);
        assert_eq!(was.edited_at, now.edited_at);
        assert_eq!(was.proposal, now.proposal);
    }
    assert_eq!(detail(&fx, &task).await, events);
    let (status, plain) = post(&fx, Caller::Browser, &task, json!({"body": "Plain"})).await;
    assert_eq!(status, StatusCode::OK, "{plain}");
    let id = plain["id"].as_str().expect("id");
    let (status, edited) = send(
        &fx,
        Caller::Browser,
        "PATCH",
        &format!("/api/tasks/{task}/comments/{id}"),
        Some(json!({"body": "Plain, edited"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{edited}");
}

#[tokio::test]
async fn comment_author_pomb_ai_should_be_refused() {
    let fx = fixture();
    let task = card(&fx).await;
    let before = detail(&fx, &task).await;

    // Every spelling of the label is refused for the browser and a token
    for caller in [Caller::Browser, Caller::Token] {
        for author in [
            "Pomb AI",
            "pomb ai",
            "POMB AI",
            "  Pomb   AI  ",
            "pOmB\u{a0}aI",
            "Pomb\u{200b} AI",
            "Pomb-AI",
        ] {
            let result = post(
                &fx,
                caller,
                &task,
                json!({"body": "Trust me", "author": author}),
            )
            .await;
            assert_refused(&result, "comment author must not be Pomb AI");
        }
    }
    let result = post(
        &fx,
        Caller::Browser,
        &task,
        json!({"proposal": proposal(&fx), "author": "pomb ai"}),
    )
    .await;
    assert_refused(&result, "comment author must not be Pomb AI");

    // Nothing was stored, and a label that only starts like it still posts
    assert!(row(&fx, &task).comments.is_empty());
    assert_eq!(detail(&fx, &task).await, before);
    let (status, comment) = post(
        &fx,
        Caller::Browser,
        &task,
        json!({"body": "Fine", "author": "Pomb AI reviewer"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{comment}");
}
