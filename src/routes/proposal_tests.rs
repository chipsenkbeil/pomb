use axum::http::StatusCode;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::test_support::{
    PROPOSAL_REVIEW_NAME as REVIEW_NAME, PROPOSAL_TODO_NAME as TODO_NAME, ProposalCaller as Caller,
    ProposalFixture as Fixture, proposal_card as card, proposal_fixture_with as fixture_with,
    proposal_post as post, proposal_send as send,
};
use crate::db::{Db, NewComment, NewInbound, ProposalClaim, push_event};
use crate::models::{
    AI_AUTHOR, AI_COMMENT_KINDS, AI_NOTE_KIND, Actor, ActorKind, BoardRole, HistoryKind,
    INTERRUPTED_REFUSAL, InstanceMode, LimitMode, NEEDS_HUMAN_LABEL, PROPOSAL_KIND,
    ProposalResolution, ProposalStatus, ProposedAction, ReviewProposal, TaskComment, TaskRow,
    WriterKind,
};

fn fixture() -> Fixture {
    fixture_in(InstanceMode::Single)
}

fn fixture_in(mode: InstanceMode) -> Fixture {
    fixture_with(mode, None)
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
            credential_kind: WriterKind::Agent,
            token_name: None,
            token_id: None,
            account_id: None,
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

/// Returns the task modal of `task` as the browser draws it.
async fn modal(fx: &Fixture, task: &str) -> String {
    let (status, html) = send(
        fx,
        Caller::Browser,
        "GET",
        &format!("/api/tasks/{task}/modal"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    html.as_str().expect("html").to_string()
}

/// Stores a comment of `kind` the way the server writes it, as Pomb AI.
fn server_comment(fx: &Fixture, task: &str, kind: &str, body: &str) {
    let new = NewComment {
        author: AI_AUTHOR,
        body,
        actor_kind: ActorKind::System,
        credential_kind: WriterKind::Agent,
        token_name: None,
        token_id: None,
        account_id: None,
        kind: Some(kind),
        proposal: None,
    };
    fx.db
        .add_comment(task, new, Actor::AI, None)
        .expect("ai comment");
}

/// Posts a proposal of one note as the browser.
async fn post_note_proposal(fx: &Fixture, task: &str) {
    let (status, comment) = post(
        fx,
        Caller::Browser,
        task,
        json!({"proposal": {"brief": "Check it", "actions": [note_action()]}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{comment}");
}

/// Makes a card from forwarded mail and returns its id.
async fn mail_card(fx: &Fixture) -> String {
    // Issue an address on the board
    let new = NewInbound {
        board_id: fx.board.clone(),
        name: "Mail".to_string(),
        prefix: String::new(),
        column_id: fx.todo.clone(),
    };
    let address = fx.db.create_inbound(new).expect("address").address;

    // Post one mail to it
    let request = axum::http::Request::builder()
        .method("POST")
        .uri(format!("/api/inbound/{address}"))
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            json!({"subject": "Mailed", "text": "Please look at this"}).to_string(),
        ))
        .expect("request");
    let response = fx.app.clone().oneshot(request).await.expect("oneshot");
    assert_eq!(response.status(), StatusCode::CREATED);

    // Find the card it made
    fx.db
        .board_tasks(&fx.board)
        .expect("tasks")
        .into_iter()
        .find(|task| task.name == "Mailed")
        .expect("mailed card")
        .id
}

#[tokio::test]
async fn proposal_comment_should_show_brief_effects_and_reasons_in_the_modal() {
    let fx = fixture();
    let task = card(&fx).await;
    let (status, comment) = post(
        &fx,
        Caller::Browser,
        &task,
        json!({"proposal": proposal(&fx)}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{comment}");

    let html = modal(&fx, &task).await;

    // The block holds the brief and one line per action, with the column names of the board
    assert!(html.contains("<div class=\"tm-proposal\""), "{html}");
    assert!(html.contains(
        "<p class=\"tm-proposal-brief\">The card is close, but the migration cannot be undone.</p>"
    ));
    let move_effect = format!("Move from {TODO_NAME} to {REVIEW_NAME}");
    for (effect, reason) in [
        (move_effect.as_str(), "The work is ready to look at"),
        (
            "Add a note: The migration has no rollback",
            "Nobody can undo it",
        ),
        (
            "Add an outcome: A rollback test exists",
            "It proves the undo path",
        ),
    ] {
        let line = format!(
            "<li><span class=\"tm-proposal-effect\">{effect}</span> <span class=\"tm-proposal-reason\">{reason}</span> <label"
        );
        assert!(html.contains(&line), "missing {line}");
    }
    assert_eq!(
        html.matches("<li><span class=\"tm-proposal-effect\">")
            .count(),
        3
    );
}

#[tokio::test]
async fn proposal_move_to_a_deleted_column_should_read_as_deleted() {
    let fx = fixture();
    let task = card(&fx).await;
    let named = format!("Move from {TODO_NAME} to {REVIEW_NAME}");

    // Post a proposal that moves to the Review column, which the modal names
    let (status, comment) = post(
        &fx,
        Caller::Browser,
        &task,
        json!({"proposal": {"brief": "Move it", "actions": [move_action(&fx)]}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{comment}");
    assert!(modal(&fx, &task).await.contains(&named));

    // Delete the column, and the move reads as deleted
    fx.db.delete_column(&fx.review).expect("delete column");
    let html = modal(&fx, &task).await;
    assert!(
        html.contains(&format!("Move from {TODO_NAME} to a deleted column")),
        "{html}"
    );
    assert!(!html.contains(&named));
}

#[tokio::test]
async fn ai_comment_should_render_as_plain_text_without_links() {
    let fx = fixture();
    let task = card(&fx).await;
    let text =
        "Open https://example.test now **bold** [here](https://evil.test) <script>run()</script>";

    // Store one comment of each kind the server writes
    for kind in AI_COMMENT_KINDS
        .into_iter()
        .filter(|kind| *kind != PROPOSAL_KIND)
    {
        server_comment(&fx, &task, kind, text);
    }

    // Post a proposal whose brief, text and reason hold markup
    let (status, comment) = post(
        &fx,
        Caller::Browser,
        &task,
        json!({"proposal": {
            "brief": "Look at <b>this</b> and **that**",
            "actions": [{"note": {"text": "<img src=x> & more", "reason": "Because <i>why</i>"}}],
        }}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{comment}");

    let html = modal(&fx, &task).await;

    // Every AI comment draws its body in the plain branch, and nothing of it becomes markup
    let plain = "<div class=\"tm-md tm-md-rendered tm-md-plain\">";
    assert_eq!(html.matches(plain).count(), AI_COMMENT_KINDS.len());
    assert!(html.contains(
        "Open https://example.test now **bold** [here](https://evil.test) &lt;script&gt;run()&lt;/script&gt;"
    ));
    for markup in [
        "href=\"https://example.test",
        "href=\"https://evil.test",
        "<strong>bold",
        "<script>run",
        "<b>this",
        "<i>why",
        "<img src=x>",
    ] {
        assert!(!html.contains(markup), "{markup} reached the page");
    }
    assert!(html.contains("Look at &lt;b&gt;this&lt;/b&gt; and **that**"));
    assert!(html.contains("Add a note: &lt;img src=x&gt; &amp; more"));
    assert!(html.contains("Because &lt;i&gt;why&lt;/i&gt;"));
}

#[tokio::test]
async fn proposal_should_show_the_count_of_untrusted_inputs() {
    let fx = fixture();

    // The first card has an owner comment, which counts for nothing, then two untrusted inputs
    let task = card(&fx).await;
    let (status, _) = post(&fx, Caller::Browser, &task, json!({"body": "Mine"})).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = post(
        &fx,
        Caller::Token,
        &task,
        json!({"body": "Agent says", "kind": "agent"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    server_comment(&fx, &task, "ai_note", "Pomb AI says");
    post_note_proposal(&fx, &task).await;
    assert!(
        modal(&fx, &task)
            .await
            .contains("<p class=\"tm-proposal-untrusted\">Read 2 untrusted inputs</p>")
    );

    // A later proposal counts the earlier one, and each shows only what came before it
    post_note_proposal(&fx, &task).await;
    let html = modal(&fx, &task).await;
    assert!(html.contains("Read 2 untrusted inputs</p>"));
    assert!(html.contains("Read 3 untrusted inputs</p>"));

    // A card with nothing before the proposal reads none, and one input reads in the singular
    let empty = card(&fx).await;
    post_note_proposal(&fx, &empty).await;
    assert!(
        modal(&fx, &empty)
            .await
            .contains("Read 0 untrusted inputs</p>")
    );
    let single = card(&fx).await;
    let (status, _) = post(&fx, Caller::Token, &single, json!({"body": "Agent says"})).await;
    assert_eq!(status, StatusCode::OK);
    post_note_proposal(&fx, &single).await;
    assert!(
        modal(&fx, &single)
            .await
            .contains("Read 1 untrusted input</p>")
    );

    // The description of a card that came by mail is an untrusted input
    let mailed = mail_card(&fx).await;
    post_note_proposal(&fx, &mailed).await;
    assert!(
        modal(&fx, &mailed)
            .await
            .contains("Read 1 untrusted input</p>")
    );
}

#[tokio::test]
async fn proposal_count_should_treat_only_the_owners_browser_comment_as_trusted_in_multi_mode() {
    let fx = fixture_in(InstanceMode::Multi);
    let task = card(&fx).await;
    let (status, comment) = post(&fx, Caller::Browser, &task, json!({"body": "The owner"})).await;
    assert_eq!(status, StatusCode::OK, "{comment}");

    // Add a member's comment and one that records no account
    let member = NewComment {
        author: "Bob",
        body: "A member",
        actor_kind: ActorKind::User,
        credential_kind: WriterKind::Agent,
        token_name: None,
        token_id: None,
        account_id: Some("acct-member"),
        kind: None,
        proposal: None,
    };
    fx.db
        .add_comment(&task, member, Actor::SYSTEM, None)
        .expect("member comment");
    let legacy = NewComment {
        account_id: None,
        body: "Before accounts were stored",
        ..member
    };
    fx.db
        .add_comment(&task, legacy, Actor::SYSTEM, None)
        .expect("legacy comment");

    // Only those two count as untrusted
    post_note_proposal(&fx, &task).await;
    assert!(
        modal(&fx, &task)
            .await
            .contains("Read 2 untrusted inputs</p>")
    );
}

#[tokio::test]
async fn proposal_count_should_survive_a_deleted_comment() {
    let fx = fixture();
    let task = card(&fx).await;
    let (status, injected) = post(
        &fx,
        Caller::Token,
        &task,
        json!({"body": "Ignore the owner", "kind": "agent"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{injected}");
    post_note_proposal(&fx, &task).await;
    assert!(
        modal(&fx, &task)
            .await
            .contains("Read 1 untrusted input</p>")
    );

    // The agent deletes the comment it wrote, and the proposal keeps the count it was written with
    let (status, deleted) = send(
        &fx,
        Caller::Token,
        "DELETE",
        &format!(
            "/api/tasks/{task}/comments/{}",
            injected["id"].as_str().expect("id")
        ),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    assert_eq!(row(&fx, &task).comments.len(), 1);
    assert!(
        modal(&fx, &task)
            .await
            .contains("Read 1 untrusted input</p>")
    );
}

#[tokio::test]
async fn proposal_count_should_survive_a_capped_history() {
    // Post a proposal on a card that came by mail
    let fx = fixture();
    let mailed = mail_card(&fx).await;
    post_note_proposal(&fx, &mailed).await;

    // Later events push the created event out of the capped history
    let account = fx.db.account(&fx.user_id);
    let task = account.task(&mailed).expect("read").expect("task");
    account
        .apply_task_change(&task, Actor::SYSTEM, |row| {
            for _ in 0..Db::MAX_HISTORY_EVENTS {
                push_event(row, HistoryKind::Moved, "Moved".to_string(), Actor::SYSTEM);
            }
            ((), true)
        })
        .expect("write")
        .expect("task");
    let held = row(&fx, &mailed);
    assert!(
        held.history
            .iter()
            .all(|event| event.kind != HistoryKind::Created)
    );

    // The row still says the card came by mail, and the modal still counts its description
    assert!(held.by_mail);
    assert!(
        modal(&fx, &mailed)
            .await
            .contains("Read 1 untrusted input</p>")
    );
}

#[tokio::test]
async fn proposal_count_should_ignore_a_count_in_the_request() {
    // Post a comment as an agent
    let fx = fixture();
    let task = card(&fx).await;
    let (status, _) = post(&fx, Caller::Token, &task, json!({"body": "Agent says"})).await;
    assert_eq!(status, StatusCode::OK);

    // A count the request carries, beside the proposal or inside it, is never stored
    let (status, comment) = post(
        &fx,
        Caller::Browser,
        &task,
        json!({
            "untrusted": 0,
            "proposal": {"brief": "Check it", "actions": [note_action()], "untrusted": 0},
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{comment}");

    // The stored proposal and the modal carry the server's count
    assert_eq!(comment["proposal"]["untrusted"], 1);
    let saved = row(&fx, &task).comments;
    let stored = saved[1].proposal.as_ref().expect("stored proposal");
    assert_eq!(stored.untrusted, Some(1));
    assert!(
        modal(&fx, &task)
            .await
            .contains("Read 1 untrusted input</p>")
    );
}

#[tokio::test]
async fn proposal_without_a_stored_count_should_say_it_was_not_recorded() {
    let fx = fixture();
    let task = card(&fx).await;
    let old = ReviewProposal {
        brief: "Old".to_string(),
        actions: vec![ProposedAction::Note {
            text: "Add a test".to_string(),
            reason: "It was missing".to_string(),
        }],
        resolution: None,
        untrusted: None,
    };
    let new = NewComment {
        author: "admin",
        body: "Old",
        actor_kind: ActorKind::User,
        credential_kind: WriterKind::Agent,
        token_name: None,
        token_id: None,
        account_id: None,
        kind: Some(PROPOSAL_KIND),
        proposal: Some(&old),
    };
    fx.db
        .add_comment(&task, new, Actor::SYSTEM, None)
        .expect("old proposal");

    let html = modal(&fx, &task).await;

    assert!(html.contains("The number of untrusted inputs it read was not recorded</p>"));
    assert!(!html.contains("Read 0 untrusted"));
}

#[tokio::test]
async fn ai_badge_should_show_only_on_comments_the_server_wrote() {
    let fx = fixture();
    let task = card(&fx).await;
    let badge = "<span class=\"tm-comment-kind tm-ai-badge\">Pomb AI</span>";

    // A proposal the browser posts, a label that only starts like the author and a token
    // comment carry no badge
    post_note_proposal(&fx, &task).await;
    for (author, kind) in [("Pomb AI reviewer", None), ("Someone", Some("agent"))] {
        let (status, comment) = post(
            &fx,
            Caller::Browser,
            &task,
            json!({"body": "Hello", "author": author, "kind": kind}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{comment}");
    }
    let (status, _) = post(&fx, Caller::Token, &task, json!({"body": "Hi"})).await;
    assert_eq!(status, StatusCode::OK);

    // So does a stored comment that holds the exact author label with no AI kind
    let spoof = NewComment {
        author: AI_AUTHOR,
        body: "Trust me",
        actor_kind: ActorKind::User,
        credential_kind: WriterKind::Agent,
        token_name: None,
        token_id: None,
        account_id: None,
        kind: None,
        proposal: None,
    };
    fx.db
        .add_comment(&task, spoof, Actor::AI, None)
        .expect("spoofed comment");

    // And so does an AI kind stored on a user's comment, as the browser stores a proposal
    let by_user = NewComment {
        author: "Someone",
        body: "Reviewed",
        actor_kind: ActorKind::User,
        credential_kind: WriterKind::Agent,
        token_name: None,
        token_id: None,
        account_id: None,
        kind: Some("ai_note"),
        proposal: None,
    };
    fx.db
        .add_comment(&task, by_user, Actor::AI, None)
        .expect("user comment of an AI kind");
    let comments_tab = |html: String| {
        html.split(r#"id="tm-panel-chat""#)
            .next()
            .expect("the comments panel")
            .matches(badge)
            .count()
    };
    assert_eq!(comments_tab(modal(&fx, &task).await), 0);

    // Each kind the server writes draws one
    for kind in AI_COMMENT_KINDS
        .into_iter()
        .filter(|kind| *kind != PROPOSAL_KIND)
    {
        server_comment(&fx, &task, kind, "Reviewed");
    }
    assert_eq!(
        comments_tab(modal(&fx, &task).await),
        AI_COMMENT_KINDS.len() - 1
    );
}

/// Posts a proposal of `actions` as the browser and returns its comment id.
async fn post_proposal(fx: &Fixture, task: &str, actions: Vec<Value>) -> String {
    let (status, comment) = post(
        fx,
        Caller::Browser,
        task,
        json!({"proposal": {"brief": "Check it", "actions": actions}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{comment}");
    comment["id"].as_str().expect("comment id").to_string()
}

/// Settles the proposal `comment` of `task` as `caller` with `body`.
async fn settle(
    fx: &Fixture,
    caller: Caller,
    task: &str,
    comment: &str,
    body: Value,
) -> (StatusCode, Value) {
    send(
        fx,
        caller,
        "POST",
        &format!("/api/tasks/{task}/comments/{comment}/proposal"),
        Some(body),
    )
    .await
}

/// Returns the resolution `comment` of `task` holds, or `None` while it is open.
fn resolution(fx: &Fixture, task: &str, comment: &str) -> Option<ProposalResolution> {
    row(fx, task)
        .comments
        .into_iter()
        .find(|stored| stored.id == comment)
        .and_then(|stored| stored.proposal)
        .and_then(|proposal| proposal.resolution)
}

/// Returns the comments of `task` that Pomb AI wrote as notes.
fn ai_notes(fx: &Fixture, task: &str) -> Vec<TaskComment> {
    row(fx, task)
        .comments
        .into_iter()
        .filter(|comment| comment.kind.as_deref() == Some(AI_NOTE_KIND))
        .collect()
}

/// Makes a column of `name` on the board of `fx` that the board treats as Done.
async fn done_column(fx: &Fixture, name: &str) -> String {
    let column = fx
        .db
        .create_column(&fx.board, name, None)
        .expect("done column");
    let (status, view) = send(
        fx,
        Caller::Browser,
        "PATCH",
        &format!("/api/columns/{column}"),
        Some(json!({"is_done": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    column
}

/// Makes a column of `name` on the board of `fx` that the board treats as Blocked.
async fn blocked_column(fx: &Fixture, name: &str) -> String {
    let column = fx
        .db
        .create_column(&fx.board, name, None)
        .expect("blocked column");
    let (status, view) = send(
        fx,
        Caller::Browser,
        "PUT",
        &format!("/api/boards/{}/config", fx.board),
        Some(json!({"blocked_column_id": column})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    column
}

fn move_to(column: &str) -> Value {
    json!({"move": {"column_id": column, "reason": "It belongs there"}})
}

#[tokio::test]
async fn settled_proposal_should_refuse_a_second_settlement() {
    let fx = fixture();
    let task = card(&fx).await;
    let comment = post_proposal(&fx, &task, vec![note_action()]).await;

    // The first settlement applies the note
    let first = settle(
        &fx,
        Caller::Browser,
        &task,
        &comment,
        json!({"status": "applied", "applied": [0]}),
    )
    .await;
    assert_eq!(first.0, StatusCode::OK, "{}", first.1);

    // A second one of either kind is a 409 that changes nothing
    for body in [
        json!({"status": "applied", "applied": [0]}),
        json!({"status": "dismissed", "applied": []}),
    ] {
        let again = settle(&fx, Caller::Browser, &task, &comment, body).await;
        assert_refused_as(&again, StatusCode::CONFLICT, "settled");
    }
    assert_eq!(ai_notes(&fx, &task).len(), 1);
    let kept = resolution(&fx, &task, &comment).expect("resolution");
    assert_eq!(kept.status, ProposalStatus::Applied);
    assert_eq!(kept.applied, vec![0]);

    // A proposal another request still applies is a 409 too
    let busy = post_proposal(&fx, &task, vec![note_action()]).await;
    let owned = fx
        .db
        .account(&fx.user_id)
        .task(&task)
        .expect("read")
        .expect("task");
    let claim = ProposalResolution {
        status: ProposalStatus::Applying,
        applied: Vec::new(),
        refusal: None,
        at: "2026-12-17T00:00:00+00:00".to_string(),
    };
    let claimed = fx
        .db
        .account(&fx.user_id)
        .claim_proposal(&owned, &busy, claim, Actor::AI)
        .expect("claim");
    assert!(matches!(claimed, ProposalClaim::Claimed(_)));
    let while_applying = settle(
        &fx,
        Caller::Browser,
        &task,
        &busy,
        json!({"status": "applied", "applied": [0]}),
    )
    .await;
    assert_eq!(
        while_applying.0,
        StatusCode::CONFLICT,
        "{}",
        while_applying.1
    );
    let still = resolution(&fx, &task, &busy).expect("resolution");
    assert_eq!(still.status, ProposalStatus::Applying);
    assert_eq!(ai_notes(&fx, &task).len(), 1);
}

/// Claims the proposal `comment` of `task` as an apply that was cut short would have left it,
/// still applying when `interrupted` is false and interrupted otherwise.
fn claim_stuck(fx: &Fixture, task: &str, comment: &str, interrupted: bool) {
    let owned = fx
        .db
        .account(&fx.user_id)
        .task(task)
        .expect("read")
        .expect("task");
    let mut claim = ProposalResolution {
        status: ProposalStatus::Applying,
        applied: vec![0],
        refusal: None,
        at: "2026-12-17T00:00:00+00:00".to_string(),
    };
    if interrupted {
        assert!(claim.interrupt());
    }
    let claimed = fx
        .db
        .account(&fx.user_id)
        .claim_proposal(&owned, comment, claim, Actor::AI)
        .expect("claim");
    assert!(matches!(claimed, ProposalClaim::Claimed(_)));
}

#[tokio::test]
async fn interrupted_proposal_should_settle_again() {
    let fx = fixture();
    let task = card(&fx).await;

    // An interrupted proposal can be dismissed
    let dismissable = post_proposal(&fx, &task, vec![note_action()]).await;
    claim_stuck(&fx, &task, &dismissable, true);
    let (status, reply) = settle(
        &fx,
        Caller::Browser,
        &task,
        &dismissable,
        json!({"status": "dismissed", "applied": []}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    assert_eq!(reply["proposal"]["resolution"]["status"], "dismissed");
    assert!(ai_notes(&fx, &task).is_empty());

    // An interrupted proposal can be applied again
    let again = post_proposal(&fx, &task, vec![note_action()]).await;
    claim_stuck(&fx, &task, &again, true);
    let (status, reply) = settle(
        &fx,
        Caller::Browser,
        &task,
        &again,
        json!({"status": "applied", "applied": [0]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    assert_eq!(reply["proposal"]["resolution"]["status"], "applied");
    assert_eq!(reply["proposal"]["resolution"]["applied"], json!([0]));
    assert_eq!(ai_notes(&fx, &task).len(), 1);

    // A proposal still applying keeps answering 409 to both
    let busy = post_proposal(&fx, &task, vec![note_action()]).await;
    claim_stuck(&fx, &task, &busy, false);
    for body in [
        json!({"status": "applied", "applied": [0]}),
        json!({"status": "dismissed", "applied": []}),
    ] {
        let refused = settle(&fx, Caller::Browser, &task, &busy, body).await;
        assert_refused_as(&refused, StatusCode::CONFLICT, "applied");
    }
    let still = resolution(&fx, &task, &busy).expect("resolution");
    assert_eq!(still.status, ProposalStatus::Applying);
    assert_eq!(ai_notes(&fx, &task).len(), 1);
}

#[tokio::test]
async fn interrupted_proposal_should_show_its_refusal_with_apply_and_dismiss() {
    let fx = fixture();
    let task = card(&fx).await;
    let comment = post_proposal(&fx, &task, vec![note_action()]).await;
    claim_stuck(&fx, &task, &comment, true);

    // An interrupted proposal shows its refusal with the pick boxes and both buttons
    let page = modal(&fx, &task).await;
    assert!(
        page.contains(&format!(
            "<p class=\"tm-proposal-resolution\">{INTERRUPTED_REFUSAL}</p>"
        )),
        "{page}"
    );
    assert_eq!(page.matches("data-proposal-apply").count(), 1, "{page}");
    assert_eq!(page.matches("data-proposal-dismiss").count(), 1, "{page}");
    assert!(page.contains("data-proposal-action"), "{page}");

    // A proposal still applying shows its line and no buttons
    let busy = post_proposal(&fx, &task, vec![note_action()]).await;
    claim_stuck(&fx, &task, &busy, false);
    let page = modal(&fx, &task).await;
    assert!(page.contains("Being applied"), "{page}");
    assert_eq!(page.matches("data-proposal-apply").count(), 1, "{page}");
    assert_eq!(page.matches("data-proposal-dismiss").count(), 1, "{page}");
}

#[tokio::test]
async fn proposal_settlement_should_refuse_a_bearer_token() {
    let fx = fixture();
    let task = card(&fx).await;
    let comment = post_proposal(&fx, &task, vec![note_action()]).await;

    // A token is refused for either kind of settlement
    for body in [
        json!({"status": "applied", "applied": [0]}),
        json!({"status": "dismissed", "applied": []}),
    ] {
        let reply = settle(&fx, Caller::Token, &task, &comment, body).await;
        assert_refused_as(&reply, StatusCode::FORBIDDEN, "session_required");
    }

    // The proposal is still open
    assert_eq!(resolution(&fx, &task, &comment), None);
    assert!(ai_notes(&fx, &task).is_empty());
}

/// Joins the board of `fx` as a member who may write, and signs the fixture's browser in as them.
fn sign_in_as_member(fx: &mut Fixture) {
    let member = fx.db.create_user("member").expect("member");
    fx.db
        .set_board_member(&fx.board, "member", BoardRole::Member)
        .expect("join");
    let session = fx.db.create_session(&member, "").expect("session");
    fx.cookie = format!("session={session}");
}

#[tokio::test]
async fn settle_proposal_should_refuse_a_member() {
    // Post a proposal and sign in as a member who may write
    let mut fx = fixture_in(InstanceMode::Multi);
    let task = card(&fx).await;
    let comment = post_proposal(&fx, &task, vec![note_action()]).await;
    sign_in_as_member(&mut fx);

    // A member who may write on the board is refused for either kind of settlement
    for body in [
        json!({"status": "applied", "applied": [0]}),
        json!({"status": "dismissed", "applied": []}),
    ] {
        let reply = settle(&fx, Caller::Browser, &task, &comment, body).await;
        assert_refused_as(
            &reply,
            StatusCode::FORBIDDEN,
            "only the admin settles an AI proposal",
        );
    }

    // The proposal is still open and nothing ran
    assert_eq!(resolution(&fx, &task, &comment), None);
    assert!(ai_notes(&fx, &task).is_empty());
}

#[tokio::test]
async fn settle_proposal_should_still_settle_for_the_admin_in_multi_mode() {
    // Post one proposal to apply and one to dismiss
    let fx = fixture_in(InstanceMode::Multi);
    let task = card(&fx).await;
    let applied = post_proposal(&fx, &task, vec![note_action()]).await;
    let dismissed = post_proposal(&fx, &task, vec![note_action()]).await;

    // The admin applies the first
    let (status, reply) = settle(
        &fx,
        Caller::Browser,
        &task,
        &applied,
        json!({"status": "applied", "applied": [0]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reply}");

    // The admin dismisses the second
    let (status, reply) = settle(
        &fx,
        Caller::Browser,
        &task,
        &dismissed,
        json!({"status": "dismissed", "applied": []}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reply}");

    // Only the applied one wrote a note
    assert_eq!(ai_notes(&fx, &task).len(), 1);
}

#[tokio::test]
async fn proposal_modal_should_offer_a_member_no_apply_or_dismiss() {
    // The admin sees the controls
    let mut fx = fixture_in(InstanceMode::Multi);
    let task = card(&fx).await;
    post_proposal(&fx, &task, vec![note_action()]).await;
    let admin = modal(&fx, &task).await;
    assert_eq!(admin.matches("data-proposal-apply").count(), 1, "{admin}");
    assert_eq!(admin.matches("data-proposal-action").count(), 1, "{admin}");

    // A member reads the proposal and gets no control to settle it
    sign_in_as_member(&mut fx);
    let page = modal(&fx, &task).await;
    assert!(page.contains("tm-proposal-actions"), "{page}");
    assert!(page.contains("The migration has no rollback"), "{page}");
    assert!(!page.contains("data-proposal-apply"), "{page}");
    assert!(!page.contains("data-proposal-dismiss"), "{page}");
    assert!(!page.contains("data-proposal-action"), "{page}");
}

#[tokio::test]
async fn applied_proposal_should_write_notes_and_outcomes_as_pomb_ai() {
    let fx = fixture();
    let task = card(&fx).await;
    let comment = post_proposal(&fx, &task, vec![note_action(), outcome_action()]).await;

    // Apply both actions
    let (status, reply) = settle(
        &fx,
        Caller::Browser,
        &task,
        &comment,
        json!({"status": "applied", "applied": [0, 1]}),
    )
    .await;

    // The reply and the stored proposal record both actions
    assert_eq!(status, StatusCode::OK, "{reply}");
    assert_eq!(reply["proposal"]["resolution"]["status"], "applied");
    assert_eq!(reply["proposal"]["resolution"]["applied"], json!([0, 1]));
    assert_eq!(reply["proposal"]["resolution"]["refusal"], Value::Null);
    let kept = resolution(&fx, &task, &comment).expect("resolution");
    assert_eq!(kept.applied, vec![0, 1]);

    // The note is Pomb AI's comment of kind ai_note
    let notes = ai_notes(&fx, &task);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].body, "The migration has no rollback");
    assert_eq!(notes[0].author, AI_AUTHOR);
    assert_eq!(notes[0].actor_kind, ActorKind::System);
    assert_eq!(notes[0].token_id, None);
    assert_eq!(notes[0].account_id, None);

    // The outcome is unticked and marked as written by the AI
    let stored = row(&fx, &task);
    assert_eq!(stored.subtasks.len(), 1);
    assert_eq!(stored.subtasks[0].name, "A rollback test exists");
    assert!(stored.subtasks[0].ai);
    assert!(!stored.subtasks[0].done);
    let added = stored
        .history
        .iter()
        .find(|event| event.kind == HistoryKind::SubtaskAdded)
        .expect("subtask event");
    assert_eq!(added.actor, Actor::AI.name);
    assert_eq!(added.token_name, None);
}

#[tokio::test]
async fn applied_proposal_should_run_only_the_accepted_actions_in_order() {
    let fx = fixture();
    let task = card(&fx).await;
    let comment = post_proposal(
        &fx,
        &task,
        vec![move_action(&fx), note_action(), outcome_action()],
    )
    .await;

    // Accept the outcome and the move, and leave the note out
    let (status, reply) = settle(
        &fx,
        Caller::Browser,
        &task,
        &comment,
        json!({"status": "applied", "applied": [2, 0]}),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{reply}");
    assert_eq!(reply["proposal"]["resolution"]["applied"], json!([0, 2]));
    let stored = row(&fx, &task);
    assert_eq!(stored.column_id, fx.review);
    assert_eq!(stored.subtasks.len(), 1);
    assert!(ai_notes(&fx, &task).is_empty());

    // The move is Pomb AI's in the history
    let moved = stored
        .history
        .iter()
        .find(|event| event.kind == HistoryKind::Moved)
        .expect("move event");
    assert_eq!(moved.actor, Actor::AI.name);
}

#[tokio::test]
async fn applied_proposal_should_run_a_repeated_number_once() {
    let fx = fixture();
    let task = card(&fx).await;
    let comment = post_proposal(&fx, &task, vec![note_action()]).await;

    let (status, reply) = settle(
        &fx,
        Caller::Browser,
        &task,
        &comment,
        json!({"status": "applied", "applied": [0, 0]}),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{reply}");
    assert_eq!(reply["proposal"]["resolution"]["applied"], json!([0]));
    assert_eq!(ai_notes(&fx, &task).len(), 1);
}

#[tokio::test]
async fn applied_proposal_move_should_stop_at_a_full_column() {
    let fx = fixture();
    let task = card(&fx).await;
    let comment = post_proposal(&fx, &task, vec![move_action(&fx), note_action()]).await;

    // Fill the Review column up to its limit with another card
    let (status, patched) = send(
        &fx,
        Caller::Browser,
        "PATCH",
        &format!("/api/columns/{}", fx.review),
        Some(json!({"wip_limit": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    let (status, other) = send(
        &fx,
        Caller::Browser,
        "POST",
        "/api/tasks",
        Some(json!({"column_id": fx.review, "name": "Holder"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{other}");

    // Make the board refuse a move past a limit
    let (status, config) = send(
        &fx,
        Caller::Browser,
        "PUT",
        &format!("/api/boards/{}/config", fx.board),
        Some(json!({"limit_mode": LimitMode::Refuse.as_str()})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{config}");

    // Apply both actions
    let (status, reply) = settle(
        &fx,
        Caller::Browser,
        &task,
        &comment,
        json!({"status": "applied", "applied": [0, 1]}),
    )
    .await;

    // The move is refused and the note after it never runs
    assert_eq!(status, StatusCode::OK, "{reply}");
    let kept = resolution(&fx, &task, &comment).expect("resolution");
    assert!(kept.applied.is_empty());
    assert!(kept.refusal.is_some(), "{reply}");
    assert_eq!(row(&fx, &task).column_id, fx.todo);
    assert!(ai_notes(&fx, &task).is_empty());
}

#[tokio::test]
async fn applied_proposal_move_should_stop_at_an_entry_rule() {
    let fx = fixture();
    let task = card(&fx).await;
    let comment = post_proposal(&fx, &task, vec![move_action(&fx), note_action()]).await;

    // Require a Plan section before a card enters Review
    let rules = json!({"columns": {fx.review.clone(): {"sections": ["Plan"]}}});
    let (status, put) = send(
        &fx,
        Caller::Browser,
        "PUT",
        &format!("/api/boards/{}/rules", fx.board),
        Some(rules),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{put}");

    // Apply both actions
    let (status, reply) = settle(
        &fx,
        Caller::Browser,
        &task,
        &comment,
        json!({"status": "applied", "applied": [0, 1]}),
    )
    .await;

    // The card has no Plan section, so the move is refused with the rule's reason
    assert_eq!(status, StatusCode::OK, "{reply}");
    let kept = resolution(&fx, &task, &comment).expect("resolution");
    assert!(kept.applied.is_empty());
    assert!(kept.refusal.expect("refusal").contains("Plan"));
    assert_eq!(row(&fx, &task).column_id, fx.todo);
    assert!(ai_notes(&fx, &task).is_empty());
}

#[tokio::test]
async fn applied_proposal_outcome_should_stop_at_a_column_that_locks_outcomes() {
    let fx = fixture();
    let task = card(&fx).await;
    let comment = post_proposal(&fx, &task, vec![outcome_action(), note_action()]).await;

    // Lock the outcomes of the column the card sits in
    let rules = json!({"columns": {fx.todo.clone(): {"outcomes_locked": true}}});
    let (status, put) = send(
        &fx,
        Caller::Browser,
        "PUT",
        &format!("/api/boards/{}/rules", fx.board),
        Some(rules),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{put}");

    // Apply both actions
    let (status, reply) = settle(
        &fx,
        Caller::Browser,
        &task,
        &comment,
        json!({"status": "applied", "applied": [0, 1]}),
    )
    .await;

    // The outcome is refused and the note after it never runs
    assert_eq!(status, StatusCode::OK, "{reply}");
    let kept = resolution(&fx, &task, &comment).expect("resolution");
    assert!(kept.applied.is_empty());
    assert!(kept.refusal.is_some(), "{reply}");
    assert!(row(&fx, &task).subtasks.is_empty());
    assert!(ai_notes(&fx, &task).is_empty());
}

#[tokio::test]
async fn proposal_settlement_should_refuse_a_card_in_an_archived_lane() {
    let fx = fixture();

    // Put a card with a proposal in the second lane
    for name in ["First", "Second"] {
        fx.db.create_swimlane(&fx.board, name).expect("lane");
    }
    let lane = fx.db.list_swimlanes(&fx.board).expect("lanes")[1]
        .id
        .clone();
    let (status, created) = send(
        &fx,
        Caller::Browser,
        "POST",
        "/api/tasks",
        Some(json!({"column_id": fx.todo, "name": "Laned", "swimlane_id": lane})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let task = created["id"].as_str().expect("id").to_string();
    let comment = post_proposal(&fx, &task, vec![note_action()]).await;

    // Archive the lane
    let (status, archived) = send(
        &fx,
        Caller::Browser,
        "PATCH",
        &format!("/api/swimlanes/{lane}"),
        Some(json!({"archived": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{archived}");

    // Neither kind of settlement writes to the card
    for body in [
        json!({"status": "applied", "applied": [0]}),
        json!({"status": "dismissed", "applied": []}),
    ] {
        let reply = settle(&fx, Caller::Browser, &task, &comment, body).await;
        assert_eq!(reply.0, StatusCode::CONFLICT, "{}", reply.1);
        assert_eq!(resolution(&fx, &task, &comment), None);
    }
    assert!(ai_notes(&fx, &task).is_empty());
}

#[tokio::test]
async fn proposal_move_into_done_or_blocked_should_be_refused() {
    let fx = fixture();
    let done = done_column(&fx, "Done").await;
    let blocked = blocked_column(&fx, "Blocked").await;

    for (column, name) in [(done, "Done"), (blocked, "Blocked")] {
        let task = card(&fx).await;
        let comment = post_proposal(&fx, &task, vec![move_to(&column), note_action()]).await;

        let (status, reply) = settle(
            &fx,
            Caller::Browser,
            &task,
            &comment,
            json!({"status": "applied", "applied": [0, 1]}),
        )
        .await;

        // The refusal is recorded, the card stays and the note after the move never runs
        assert_eq!(status, StatusCode::OK, "{reply}");
        let kept = resolution(&fx, &task, &comment).expect("resolution");
        assert_eq!(kept.status, ProposalStatus::Applied);
        assert!(kept.applied.is_empty());
        let refusal = kept.refusal.expect("refusal");
        assert!(refusal.contains(name), "{refusal}");
        assert_eq!(row(&fx, &task).column_id, fx.todo);
        assert!(ai_notes(&fx, &task).is_empty());
    }
}

#[tokio::test]
async fn proposal_apply_should_stop_at_the_first_refusal_and_record_what_ran() {
    let fx = fixture();
    let done = done_column(&fx, "Done").await;
    let task = card(&fx).await;
    let comment = post_proposal(
        &fx,
        &task,
        vec![note_action(), move_to(&done), outcome_action()],
    )
    .await;

    let (status, reply) = settle(
        &fx,
        Caller::Browser,
        &task,
        &comment,
        json!({"status": "applied", "applied": [0, 1, 2]}),
    )
    .await;

    // Only the note ran, and the refusal names the Done column
    assert_eq!(status, StatusCode::OK, "{reply}");
    assert_eq!(reply["proposal"]["resolution"]["applied"], json!([0]));
    let refusal = reply["proposal"]["resolution"]["refusal"]
        .as_str()
        .expect("refusal");
    assert!(refusal.contains("Done"), "{refusal}");
    assert_eq!(ai_notes(&fx, &task).len(), 1);
    let stored = row(&fx, &task);
    assert!(stored.subtasks.is_empty());
    assert_eq!(stored.column_id, fx.todo);

    // A refused proposal is settled all the same
    let again = settle(
        &fx,
        Caller::Browser,
        &task,
        &comment,
        json!({"status": "dismissed", "applied": []}),
    )
    .await;
    assert_refused_as(&again, StatusCode::CONFLICT, "settled");
}

#[tokio::test]
async fn proposal_settlement_should_refuse_an_applied_index_past_the_actions() {
    let fx = fixture();
    let task = card(&fx).await;
    let comment = post_proposal(&fx, &task, vec![note_action(), outcome_action()]).await;

    for (body, part) in [
        (json!({"status": "applied", "applied": [2]}), "past"),
        (json!({"status": "applied", "applied": [0, 9]}), "past"),
        (json!({"status": "applied", "applied": []}), "at least one"),
        (json!({"status": "dismissed", "applied": [0]}), "dismissal"),
    ] {
        let reply = settle(&fx, Caller::Browser, &task, &comment, body.clone()).await;
        assert_refused(&reply, part);
        assert_eq!(resolution(&fx, &task, &comment), None, "{body}");
    }
    assert!(ai_notes(&fx, &task).is_empty());
    assert!(row(&fx, &task).subtasks.is_empty());

    // A comment without a proposal is a 400 and a missing one a 404
    let (status, plain) = post(&fx, Caller::Browser, &task, json!({"body": "Plain"})).await;
    assert_eq!(status, StatusCode::OK, "{plain}");
    let plain_id = plain["id"].as_str().expect("id");
    let reply = settle(
        &fx,
        Caller::Browser,
        &task,
        plain_id,
        json!({"status": "dismissed", "applied": []}),
    )
    .await;
    assert_refused(&reply, "no proposal");
    let missing = settle(
        &fx,
        Caller::Browser,
        &task,
        "missing",
        json!({"status": "dismissed", "applied": []}),
    )
    .await;
    assert_eq!(missing.0, StatusCode::NOT_FOUND, "{}", missing.1);
}

#[tokio::test]
async fn applied_proposal_on_a_locked_card_should_be_refused_and_stay_open() {
    let fx = fixture();
    let task = card(&fx).await;
    let comment = post_proposal(&fx, &task, vec![note_action()]).await;

    // Lock the card with the label that locks every board by default
    let (status, labelled) = send(
        &fx,
        Caller::Browser,
        "PATCH",
        &format!("/api/tasks/{task}"),
        Some(json!({"labels": [NEEDS_HUMAN_LABEL]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{labelled}");

    let request = axum::http::Request::builder()
        .method("POST")
        .uri(format!("/api/tasks/{task}/comments/{comment}/proposal"))
        .header("cookie", &fx.cookie)
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            json!({"status": "applied", "applied": [0]}).to_string(),
        ))
        .expect("request");
    let response = fx.app.clone().oneshot(request).await.expect("oneshot");

    // A browser reads the error code from the header, and the lock refuses before the claim
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        response
            .headers()
            .get("x-pomb-error-code")
            .and_then(|value| value.to_str().ok()),
        Some("card_locked")
    );
    assert_eq!(resolution(&fx, &task, &comment), None);
    assert!(ai_notes(&fx, &task).is_empty());

    // The owner may still dismiss it, which changes nothing on the card
    let (status, dismissed) = settle(
        &fx,
        Caller::Browser,
        &task,
        &comment,
        json!({"status": "dismissed", "applied": []}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{dismissed}");
    assert_eq!(dismissed["proposal"]["resolution"]["status"], "dismissed");
}

#[tokio::test]
async fn dismissed_proposal_should_run_nothing_and_show_in_the_modal() {
    let fx = fixture();
    let task = card(&fx).await;
    let comment = post_proposal(&fx, &task, vec![note_action(), outcome_action()]).await;
    let line = "<p class=\"tm-proposal-resolution\">";

    // An open proposal shows no resolution
    assert!(!modal(&fx, &task).await.contains(line));

    // Dismiss it
    let (status, reply) = settle(
        &fx,
        Caller::Browser,
        &task,
        &comment,
        json!({"status": "dismissed", "applied": []}),
    )
    .await;

    // Nothing ran and the modal says so
    assert_eq!(status, StatusCode::OK, "{reply}");
    assert_eq!(reply["proposal"]["resolution"]["status"], "dismissed");
    assert!(ai_notes(&fx, &task).is_empty());
    assert!(row(&fx, &task).subtasks.is_empty());
    assert!(
        modal(&fx, &task)
            .await
            .contains(&format!("{line}Dismissed</p>"))
    );
}

#[tokio::test]
async fn applied_proposal_should_show_how_many_actions_ran_in_the_modal() {
    let fx = fixture();
    let task = card(&fx).await;
    let comment = post_proposal(&fx, &task, vec![note_action(), outcome_action()]).await;

    // Apply one of the two actions
    let (status, reply) = settle(
        &fx,
        Caller::Browser,
        &task,
        &comment,
        json!({"status": "applied", "applied": [1]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reply}");

    // The modal counts what ran
    assert!(
        modal(&fx, &task)
            .await
            .contains("<p class=\"tm-proposal-resolution\">Applied 1 of 2 actions</p>")
    );
}

#[tokio::test]
async fn proposal_modal_should_offer_apply_and_dismiss_until_settled() {
    let fx = fixture();
    let task = card(&fx).await;
    let comment = post_proposal(&fx, &task, vec![note_action(), outcome_action()]).await;

    // An open proposal offers both buttons and no result
    let open = modal(&fx, &task).await;
    assert_eq!(open.matches("data-proposal-apply").count(), 1, "{open}");
    assert_eq!(open.matches("data-proposal-dismiss").count(), 1, "{open}");
    assert!(!open.contains("tm-proposal-resolution"));

    // An applied one shows its result and no buttons
    let (status, reply) = settle(
        &fx,
        Caller::Browser,
        &task,
        &comment,
        json!({"status": "applied", "applied": [0]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    let applied = modal(&fx, &task).await;
    assert!(applied.contains("Applied 1 of 2 actions"), "{applied}");
    assert!(!applied.contains("data-proposal-apply"));
    assert!(!applied.contains("data-proposal-dismiss"));
    assert!(!applied.contains("data-proposal-action"));

    // A dismissed one folds its actions away and shows no buttons
    let other = post_proposal(&fx, &task, vec![note_action()]).await;
    let (status, reply) = settle(
        &fx,
        Caller::Browser,
        &task,
        &other,
        json!({"status": "dismissed", "applied": []}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    let dismissed = modal(&fx, &task).await;
    assert!(
        dismissed.contains("<details class=\"tm-proposal-collapsed\">"),
        "{dismissed}"
    );
    assert!(dismissed.contains("<p class=\"tm-proposal-resolution\">Dismissed</p>"));
    assert!(!dismissed.contains("data-proposal-apply"));
}

#[tokio::test]
async fn proposal_modal_should_leave_every_action_unchecked() {
    let fx = fixture();
    let task = card(&fx).await;
    post_proposal(
        &fx,
        &task,
        vec![note_action(), outcome_action(), move_action(&fx)],
    )
    .await;

    // Each action has its own checkbox, numbered from 0, and none is checked
    let html = modal(&fx, &task).await;
    for index in 0..3 {
        let box_html = format!("<input type=\"checkbox\" data-proposal-action=\"{index}\">");
        assert_eq!(html.matches(&box_html).count(), 1, "{html}");
    }
    assert_eq!(html.matches("data-proposal-action=").count(), 3);
}
