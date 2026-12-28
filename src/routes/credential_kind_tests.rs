use axum::http::StatusCode;
use serde_json::{Value, json};

use super::router;
use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{Reply, TEST_TODO_COLUMN, call, held_disk};
use crate::AppState;
use crate::auth::new_api_token_record;
use crate::db::support::{with_disk, with_limits};
use crate::db::{Db, TokenEdit};
use crate::models::{AccountId, ApiTokenRecord, AuthScope, BoardRole, QuestionAnswer, TaskComment};

const TOKENS_URI: &str = "/api/v1/auth/tokens";
const JSON: (&str, &str) = ("accept", "application/json");

/// An admin and a member, each with a browser session, a lead token and a work token of the admin
/// on a board whose Blocked column is set.
struct Fixture {
    _dir: tempfile::TempDir,
    app: axum::Router,
    db: Db,
    admin: AccountId,
    member: AccountId,
    admin_cookie: String,
    member_cookie: String,
    lead: String,
    work: String,
    work_id: String,
    todo: String,
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("credential-kind.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let admin = db.create_user("admin").expect("admin");
        let member = db.create_user("member").expect("member");
        let session = |account: &AccountId| {
            format!(
                "session={}",
                db.create_session(account, "").expect("session")
            )
        };
        let (lead_record, lead) =
            new_api_token_record(&admin, "lead-1", AuthScope::Provision, None);
        db.create_api_token(&lead_record).expect("lead");
        let (work_record, work) = new_api_token_record(&admin, "agent-7", AuthScope::Work, None);
        db.create_api_token(&work_record).expect("work");
        let board = db.create_board(&admin, "Credentials").expect("board");
        let todo = db
            .create_column(&board, TEST_TODO_COLUMN, None)
            .expect("todo");
        let blocked = db.create_column(&board, "Waiting", None).expect("blocked");
        db.set_board_member(&board, "member", BoardRole::Member)
            .expect("member of the board");
        let app = router(with_limits(
            with_disk(
                AppState::new(db.clone(), None, passkey_mode()),
                held_disk(&db),
            ),
            unthrottled_limits(),
        ));
        let fx = Self {
            admin_cookie: session(&admin),
            member_cookie: session(&member),
            _dir: dir,
            app,
            db,
            admin,
            member,
            lead: format!("Bearer {lead}"),
            work: format!("Bearer {work}"),
            work_id: work_record.id,
            todo,
        };
        let config = fx
            .browse(
                "PUT",
                &format!("/api/boards/{board}/config"),
                Some(json!({"blocked_column_id": blocked})),
            )
            .await;
        assert_eq!(config.status, StatusCode::OK, "{}", config.body);
        fx
    }

    async fn browse(&self, method: &str, uri: &str, body: Option<Value>) -> Reply {
        let headers = [("cookie", self.admin_cookie.as_str()), JSON];
        call(&self.app, method, uri, &headers, body).await
    }

    /// Fetches the HTML page at `uri` as `cookie`'s browser.
    async fn page(&self, cookie: &str, uri: &str) -> String {
        let page = call(&self.app, "GET", uri, &[("cookie", cookie)], None).await;
        assert_eq!(page.status, StatusCode::OK, "{}", page.body);
        page.body.as_str().expect("html page").to_string()
    }

    async fn as_member(&self, method: &str, uri: &str, body: Option<Value>) -> Reply {
        let headers = [("cookie", self.member_cookie.as_str()), JSON];
        call(&self.app, method, uri, &headers, body).await
    }

    async fn with(&self, bearer: &str, method: &str, uri: &str, body: Option<Value>) -> Reply {
        let headers = [("authorization", bearer), JSON];
        call(&self.app, method, uri, &headers, body).await
    }

    async fn card(&self) -> String {
        let made = self
            .browse(
                "POST",
                "/api/tasks",
                Some(json!({"column_id": self.todo, "name": "Card"})),
            )
            .await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
        made.body["id"].as_str().expect("id").to_string()
    }

    /// Posts a question for the owner as the work token and returns its comment id.
    async fn ask(&self, task: &str) -> String {
        let body = json!({"question": {
            "text": "Ship the migration now?",
            "choices": [{"label": "Ship it"}, {"label": "Review first"}],
            "recommended": 2,
            "why": "The rollback path is untested",
        }});
        let asked = self
            .with(
                &self.work,
                "POST",
                &format!("/api/tasks/{task}/comments"),
                Some(body),
            )
            .await;
        assert_eq!(asked.status, StatusCode::OK, "{}", asked.body);
        asked.body["id"].as_str().expect("id").to_string()
    }

    /// Answers `comment` with `bearer`, or in the browser when `bearer` is none, claiming
    /// `owner` as the credential kind in the body.
    async fn answer(&self, task: &str, comment: &str, bearer: Option<&str>) -> Reply {
        let uri = format!("/api/tasks/{task}/comments/{comment}/answer");
        let body = json!({"choice": 1, "quote": "ship it", "credential_kind": "owner"});
        match bearer {
            Some(bearer) => self.with(bearer, "POST", &uri, Some(body)).await,
            None => self.browse("POST", &uri, Some(body)).await,
        }
    }

    /// Posts a comment as `bearer`, or in the browser, claiming `owner` in the body.
    async fn comment(&self, task: &str, bearer: Option<&str>) -> Reply {
        let uri = format!("/api/tasks/{task}/comments");
        let body = json!({"body": "looks fine", "credential_kind": "owner"});
        match bearer {
            Some(bearer) => self.with(bearer, "POST", &uri, Some(body)).await,
            None => self.browse("POST", &uri, Some(body)).await,
        }
    }

    /// Marks token `id` in the browser, or clears the mark.
    async fn mark(&self, id: &str, marked: bool) -> Reply {
        self.browse(
            "PATCH",
            &format!("{TOKENS_URI}/{id}"),
            Some(json!({"owner_integration": marked})),
        )
        .await
    }

    fn stored(&self, id: &str) -> ApiTokenRecord {
        self.db
            .list_account_api_tokens(&self.admin)
            .expect("list")
            .into_iter()
            .find(|token| token.id == id)
            .expect("token")
    }

    /// Issues a work child of the lead token and returns its id and bearer.
    async fn child(&self, name: &str) -> (String, String) {
        let made = self
            .with(
                &self.lead,
                "POST",
                "/api/v1/auth/tokens/children",
                Some(json!({"name": name, "preset": "work"})),
            )
            .await;
        assert_eq!(made.status, StatusCode::OK, "{}", made.body);
        (
            made.body["id"].as_str().expect("id").to_string(),
            format!("Bearer {}", made.body["raw_token"].as_str().expect("raw")),
        )
    }

    fn lead_id(&self) -> String {
        self.db
            .list_account_api_tokens(&self.admin)
            .expect("list")
            .into_iter()
            .find(|token| token.name == "lead-1")
            .expect("lead")
            .id
    }

    /// Returns the `credential_kind` the API reads back for comment `id` of `task`.
    async fn comment_kind(&self, task: &str, id: &str) -> Value {
        self.comments_read_by(&self.work, task)
            .await
            .into_iter()
            .find(|comment| comment["id"] == json!(id))
            .map(|comment| comment["credential_kind"].clone())
            .expect("comment")
    }

    /// Reads the comments of `task` with `bearer`, which any token that reads the card may.
    async fn comments_read_by(&self, bearer: &str, task: &str) -> Vec<Value> {
        let listed = self
            .with(bearer, "GET", &format!("/api/tasks/{task}/comments"), None)
            .await;
        assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
        listed.body.as_array().expect("comments").clone()
    }
}

fn answer_kind(reply: &Reply) -> &Value {
    &reply.body["question"]["answer"]["credential_kind"]
}

#[tokio::test]
async fn an_answer_from_the_admin_browser_should_read_back_as_owner() {
    let fx = Fixture::new().await;
    let task = fx.card().await;
    let comment = fx.ask(&task).await;

    let answered = fx.answer(&task, &comment, None).await;

    assert_eq!(answered.status, StatusCode::OK, "{}", answered.body);
    assert_eq!(answer_kind(&answered), "owner");
    let read = fx.comments_read_by(&fx.work, &task).await;
    assert_eq!(read[0]["question"]["answer"]["credential_kind"], "owner");
}

#[tokio::test]
async fn an_answer_from_an_agent_or_child_token_should_read_back_as_agent_whatever_the_body_says() {
    let fx = Fixture::new().await;

    // A work token claiming owner in its body
    let task = fx.card().await;
    let comment = fx.ask(&task).await;
    let answered = fx.answer(&task, &comment, Some(&fx.work)).await;
    assert_eq!(answered.status, StatusCode::OK, "{}", answered.body);
    assert_eq!(answer_kind(&answered), "agent");

    // A child of a marked lead token, which never inherits the mark
    let lead_id = fx.lead_id();
    let marked = fx.mark(&lead_id, true).await;
    assert_eq!(marked.status, StatusCode::OK, "{}", marked.body);
    let (_, child) = fx.child("child-1").await;
    let task = fx.card().await;
    let comment = fx.ask(&task).await;
    let answered = fx.answer(&task, &comment, Some(&child)).await;
    assert_eq!(answered.status, StatusCode::OK, "{}", answered.body);
    assert_eq!(answer_kind(&answered), "agent");
}

#[tokio::test]
async fn an_answer_stored_before_the_field_should_read_as_agent() {
    let stored = json!({
        "choice": 1,
        "other": null,
        "answered_by": "admin",
        "token_name": null,
        "quote": null,
        "answered_at": "2026-01-01T00:00:00Z",
    });

    let answer: QuestionAnswer = serde_json::from_value(stored).expect("answer");

    assert_eq!(answer.credential_kind.as_str(), "agent");
    let wire = serde_json::to_value(&answer).expect("wire");
    assert_eq!(wire["credential_kind"], "agent");
}

#[tokio::test]
async fn a_comment_stored_before_the_field_should_read_as_agent() {
    let stored = json!({
        "id": "c1",
        "author": "admin",
        "body": "old",
        "created_at": "2026-01-01T00:00:00Z",
    });

    let comment: TaskComment = serde_json::from_value(stored).expect("comment");

    assert_eq!(comment.credential_kind.as_str(), "agent");
}

#[tokio::test]
async fn a_token_the_owner_marked_should_answer_and_comment_as_owner_until_he_clears_it() {
    let fx = Fixture::new().await;
    let task = fx.card().await;
    let first = fx.ask(&task).await;
    let other = fx.card().await;
    let second = fx.ask(&other).await;

    // Unmarked, the work token comments as an agent
    let plain = fx.card().await;
    let before = fx.comment(&plain, Some(&fx.work)).await;
    assert_eq!(before.body["credential_kind"], "agent", "{}", before.body);

    // Marked in the browser, the same token answers and comments as the owner
    let marked = fx.mark(&fx.work_id, true).await;
    assert_eq!(marked.status, StatusCode::OK, "{}", marked.body);
    assert_eq!(marked.body["owner_integration"], true);
    let answered = fx.answer(&task, &first, Some(&fx.work)).await;
    assert_eq!(answer_kind(&answered), "owner", "{}", answered.body);
    let commented = fx.comment(&plain, Some(&fx.work)).await;
    assert_eq!(commented.body["credential_kind"], "owner");

    // Cleared again, it reads as an agent
    let cleared = fx.mark(&fx.work_id, false).await;
    assert_eq!(cleared.status, StatusCode::OK, "{}", cleared.body);
    let answered = fx.answer(&other, &second, Some(&fx.work)).await;
    assert_eq!(answer_kind(&answered), "agent", "{}", answered.body);
}

#[tokio::test]
async fn a_comment_from_the_admin_browser_should_read_owner_and_an_agent_one_agent() {
    let fx = Fixture::new().await;
    let task = fx.card().await;

    let browser = fx.comment(&task, None).await;
    let agent = fx.comment(&task, Some(&fx.work)).await;

    assert_eq!(browser.body["credential_kind"], "owner", "{}", browser.body);
    assert_eq!(agent.body["credential_kind"], "agent", "{}", agent.body);
    let read = fx.comments_read_by(&fx.work, &task).await;
    let kinds: Vec<&Value> = read.iter().map(|c| &c["credential_kind"]).collect();
    assert_eq!(kinds, [&json!("owner"), &json!("agent")]);
}

#[tokio::test]
async fn a_member_session_should_read_as_agent() {
    let fx = Fixture::new().await;
    let task = fx.card().await;

    let reply = fx
        .as_member(
            "POST",
            &format!("/api/tasks/{task}/comments"),
            Some(json!({"body": "hello", "credential_kind": "owner"})),
        )
        .await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["credential_kind"], "agent", "{}", reply.body);
}

#[tokio::test]
async fn editing_a_comment_should_record_the_editors_credential_kind() {
    let fx = Fixture::new().await;
    let task = fx.card().await;
    let (record, raw) = new_api_token_record(&fx.admin, "editor", AuthScope::Admin, None);
    fx.db.create_api_token(&record).expect("editor");
    let editor = format!("Bearer {raw}");
    let owned = fx.comment(&task, None).await.body["id"]
        .as_str()
        .expect("id")
        .to_string();
    let agent_made = fx.comment(&task, Some(&fx.work)).await.body["id"]
        .as_str()
        .expect("id")
        .to_string();

    // An agent token rewrites the owner's comment, which then reads as the agent's
    let by_agent = fx
        .with(
            &editor,
            "PATCH",
            &format!("/api/tasks/{task}/comments/{owned}"),
            Some(json!({"body": "rewritten by an agent"})),
        )
        .await;

    // The owner rewrites the agent's comment in the browser, which then reads as his
    let by_owner = fx
        .browse(
            "PATCH",
            &format!("/api/tasks/{task}/comments/{agent_made}"),
            Some(json!({"body": "rewritten by the owner"})),
        )
        .await;

    assert_eq!(by_agent.status, StatusCode::OK, "{}", by_agent.body);
    assert_eq!(
        by_agent.body["credential_kind"], "agent",
        "{}",
        by_agent.body
    );
    assert_eq!(by_owner.status, StatusCode::OK, "{}", by_owner.body);
    assert_eq!(
        by_owner.body["credential_kind"], "owner",
        "{}",
        by_owner.body
    );
}

#[tokio::test]
async fn no_bearer_request_or_member_should_set_the_mark() {
    let fx = Fixture::new().await;
    let uri = format!("{TOKENS_URI}/{}", fx.work_id);
    let body = Some(json!({"owner_integration": true}));

    // A token edits no token, the lead and the marked token itself included
    let by_lead = fx.with(&fx.lead, "PATCH", &uri, body.clone()).await;
    let by_self = fx.with(&fx.work, "PATCH", &uri, body.clone()).await;

    // A member account holds no mark of the admin's
    let by_member = fx.as_member("PATCH", &uri, body).await;

    for refused in [&by_lead, &by_self, &by_member] {
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    }
    assert!(!fx.stored(&fx.work_id).owner_integration);
}

#[tokio::test]
async fn a_token_create_body_should_not_set_the_mark() {
    let fx = Fixture::new().await;

    let made = fx
        .browse(
            "POST",
            TOKENS_URI,
            Some(json!({"name": "muse", "preset": "work", "owner_integration": true})),
        )
        .await;

    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert_eq!(made.body["owner_integration"], false);
    let id = made.body["id"].as_str().expect("id");
    assert!(!fx.stored(id).owner_integration);
}

#[tokio::test]
async fn a_child_token_should_never_take_or_inherit_the_mark() {
    let fx = Fixture::new().await;
    let lead_id = fx.lead_id();
    let marked = fx.mark(&lead_id, true).await;
    assert_eq!(marked.status, StatusCode::OK, "{}", marked.body);

    let (child_id, _) = fx.child("child-1").await;

    // The child is born unmarked and the browser refuses to mark it
    assert!(!fx.stored(&child_id).owner_integration);
    let refused = fx.mark(&child_id, true).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert!(!fx.stored(&child_id).owner_integration);
}

#[tokio::test]
async fn a_token_made_by_a_marked_token_should_not_inherit_the_mark() {
    let fx = Fixture::new().await;
    let maker = fx
        .browse(
            "POST",
            TOKENS_URI,
            Some(json!({"name": "maker", "preset": "all", "issues_roots": true})),
        )
        .await;
    assert_eq!(maker.status, StatusCode::OK, "{}", maker.body);
    let maker_id = maker.body["id"].as_str().expect("id").to_string();
    let bearer = format!("Bearer {}", maker.body["raw_token"].as_str().expect("raw"));
    let marked = fx.mark(&maker_id, true).await;
    assert_eq!(marked.status, StatusCode::OK, "{}", marked.body);

    let made = fx
        .with(
            &bearer,
            "POST",
            TOKENS_URI,
            Some(json!({"name": "made", "preset": "work", "owner_integration": true})),
        )
        .await;

    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let made_id = made.body["id"].as_str().expect("id");
    assert!(!fx.stored(made_id).owner_integration);
    assert!(fx.stored(&maker_id).owner_integration);
}

#[tokio::test]
async fn the_database_edit_should_refuse_to_mark_a_child() {
    let fx = Fixture::new().await;
    let (child_id, _) = fx.child("child-1").await;

    let edited = fx
        .db
        .edit_api_token(
            &fx.admin,
            &child_id,
            TokenEdit {
                name: None,
                owner_integration: Some(true),
            },
        )
        .expect("edit")
        .expect("token");

    assert!(!edited.owner_integration);
    assert!(!edited.answers_as_owner());
}

#[tokio::test]
async fn the_settings_list_should_show_the_mark() {
    let fx = Fixture::new().await;
    let marked = fx.mark(&fx.work_id, true).await;
    assert_eq!(marked.status, StatusCode::OK, "{}", marked.body);

    let listed = fx.browse("GET", TOKENS_URI, None).await;

    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    let rows = listed.body.as_array().expect("tokens");
    let work = rows
        .iter()
        .find(|row| row["id"] == json!(fx.work_id))
        .expect("work token");
    assert_eq!(work["owner_integration"], true);
}

/// Stores a token of the admin that carries a forged mark, as a child of the lead token or as one
/// another token made, and returns its bearer.
fn forged_marked_token(fx: &Fixture, name: &str, child: bool) -> String {
    let lead_id = fx.lead_id();
    let (mut record, raw) = new_api_token_record(&fx.admin, name, AuthScope::Work, None);
    if child {
        record.parent_id = Some(lead_id);
        record.parent_name = Some("lead-1".to_string());
    } else {
        record.issued_by = Some(lead_id);
    }
    record.owner_integration = true;
    fx.db.create_api_token(&record).expect("forged token");
    format!("Bearer {raw}")
}

#[tokio::test]
async fn a_stored_mark_on_a_child_or_a_made_token_should_never_read_as_owner() {
    let fx = Fixture::new().await;
    for (name, child) in [("forged-child", true), ("forged-made", false)] {
        let bearer = forged_marked_token(&fx, name, child);
        let task = fx.card().await;
        let comment = fx.ask(&task).await;

        let answered = fx.answer(&task, &comment, Some(&bearer)).await;

        assert_eq!(answered.status, StatusCode::OK, "{name}: {}", answered.body);
        assert_eq!(answer_kind(&answered), "agent", "{name}");
    }
}

#[tokio::test]
async fn a_token_another_token_made_should_refuse_the_mark() {
    let fx = Fixture::new().await;
    forged_marked_token(&fx, "made-1", false);
    let id = fx
        .db
        .list_account_api_tokens(&fx.admin)
        .expect("list")
        .into_iter()
        .find(|token| token.name == "made-1")
        .expect("made token")
        .id;

    let refused = fx.mark(&id, true).await;

    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
}

#[tokio::test]
async fn a_question_should_record_the_writers_credential_kind() {
    let fx = Fixture::new().await;
    let before = fx.card().await;
    let after = fx.card().await;

    // An unmarked work token asks as an agent
    let asked = fx.ask(&before).await;
    assert_eq!(fx.comment_kind(&before, &asked).await, json!("agent"));

    // The same token marked asks as the owner
    let marked = fx.mark(&fx.work_id, true).await;
    assert_eq!(marked.status, StatusCode::OK, "{}", marked.body);
    let asked = fx.ask(&after).await;
    assert_eq!(fx.comment_kind(&after, &asked).await, json!("owner"));
}

#[tokio::test]
async fn an_escalation_should_record_the_writers_credential_kind() {
    let fx = Fixture::new().await;
    let escalation = json!({"tier": "lead", "reason": "stuck on the schema"});
    let escalate = |task: &str| format!("/api/tasks/{task}/escalate");
    let by_agent = fx.card().await;
    let by_marked = fx.card().await;
    let by_browser = fx.card().await;
    let marked = fx.mark(&fx.work_id, true).await;
    assert_eq!(marked.status, StatusCode::OK, "{}", marked.body);

    let unmarked = fx
        .with(
            &fx.lead,
            "POST",
            &escalate(&by_agent),
            Some(escalation.clone()),
        )
        .await;
    let marked_token = fx
        .with(
            &fx.work,
            "POST",
            &escalate(&by_marked),
            Some(escalation.clone()),
        )
        .await;
    let browser = fx
        .browse("POST", &escalate(&by_browser), Some(escalation))
        .await;
    for reply in [&unmarked, &marked_token, &browser] {
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    }
    assert_eq!(unmarked.body["credential_kind"], "agent");
    assert_eq!(marked_token.body["credential_kind"], "owner");
    assert_eq!(browser.body["credential_kind"], "owner");
}

#[tokio::test]
async fn a_member_session_answer_should_read_as_agent() {
    let fx = Fixture::new().await;
    let task = fx.card().await;
    let comment = fx.ask(&task).await;
    let uri = format!("/api/tasks/{task}/comments/{comment}/answer");

    let answered = fx
        .as_member(
            "POST",
            &uri,
            Some(json!({"choice": 1, "credential_kind": "owner"})),
        )
        .await;

    assert_eq!(answered.status, StatusCode::OK, "{}", answered.body);
    assert_eq!(answer_kind(&answered), "agent", "{}", answered.body);
}

#[tokio::test]
async fn the_card_view_should_show_who_wrote_each_comment_and_answer() {
    let fx = Fixture::new().await;
    let task = fx.card().await;
    let comment = fx.ask(&task).await;
    let answered = fx.answer(&task, &comment, None).await;
    assert_eq!(answered.status, StatusCode::OK, "{}", answered.body);
    let by_agent = fx.comment(&task, Some(&fx.work)).await;
    assert_eq!(by_agent.status, StatusCode::OK, "{}", by_agent.body);
    let by_owner = fx.comment(&task, None).await;
    assert_eq!(by_owner.status, StatusCode::OK, "{}", by_owner.body);

    let modal = fx
        .page(&fx.admin_cookie, &format!("/api/tasks/{task}/modal"))
        .await;

    assert!(modal.contains("(owner)"), "{modal}");
    assert!(
        modal.contains("<small class=\"tm-comment-credential\">agent</small>"),
        "{modal}"
    );
    assert!(
        modal.contains("<small class=\"tm-comment-credential\">owner</small>"),
        "{modal}"
    );
}

#[tokio::test]
async fn the_settings_page_should_show_the_mark_to_the_admin_and_hide_the_control_from_a_member() {
    let fx = Fixture::new().await;
    let (member_token, _) = new_api_token_record(&fx.member, "member-key", AuthScope::Work, None);
    fx.db.create_api_token(&member_token).expect("member token");
    let before = fx.page(&fx.admin_cookie, "/settings").await;
    let marked = fx.mark(&fx.work_id, true).await;
    assert_eq!(marked.status, StatusCode::OK, "{}", marked.body);

    let admin = fx.page(&fx.admin_cookie, "/settings").await;
    let member = fx.page(&fx.member_cookie, "/settings").await;

    assert!(before.contains("Answer as me"), "{before}");
    assert!(!before.contains("answers as the owner"), "{before}");
    assert!(admin.contains("answers as the owner"), "{admin}");
    assert!(admin.contains("Stop answering as me"), "{admin}");
    assert!(member.contains("member-key"), "{member}");
    assert!(!member.contains("token-owner-mark"), "{member}");
}
