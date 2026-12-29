use std::collections::BTreeMap;

use axum::Router;
use axum::body::{Body as HttpBody, to_bytes};
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::router;
use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{
    TEST_BACKLOG_COLUMN, TEST_BLOCKED_COLUMN, TEST_DONE_COLUMN, TEST_IN_PROGRESS_COLUMN,
    TEST_IN_REVIEW_COLUMN, TEST_READY_COLUMN, TEST_RELEASE_COLUMN, TEST_VERIFY_COLUMN, held_disk,
};
use crate::AppState;
use crate::auth::new_api_token_record;
use crate::db::support::{with_disk, with_limits};
use crate::db::{
    BootstrapToken, ColumnKind, ColumnPatch, Db, FencedWrite, NewComment, QuestionGuard,
    QuestionWrite,
};
use crate::models::{
    API_TOKEN_ACTOR, AccountId, Actor, ActorKind, AuthScope, ColumnStage, CommentQuestion,
    DECISION_KIND, HistoryKind, NEEDS_HUMAN_LABEL, QuestionChoice, WriterKind,
};
use crate::permissions::{Permission, STANDARD_ROLES};

const MAX_BODY_BYTES: usize = 1 << 22;
const BOOTSTRAP_TOKEN: &str = "boot-secret";

#[derive(Copy, Clone, Debug)]
enum Who {
    Session,
    Token,
    Granted,
    Decider,
    Lead,
    Bootstrap,
    Role(&'static str),
}

enum Body {
    Empty,
    Json(Value),
    Raw(Vec<u8>),
}

struct Fixture {
    _dir: tempfile::TempDir,
    db: Db,
    owner: AccountId,
    app: Router,
    board: String,
    backlog: String,
    ready: String,
    lane: String,
    cookie: String,
    token: String,
    granted_token: String,
    decider_token: String,
    lead_token: String,
    stages: BTreeMap<&'static str, String>,
    role_tokens: BTreeMap<&'static str, String>,
    role_ids: BTreeMap<&'static str, String>,
}

fn parse(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("rules.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let owner = db.create_user("alice").expect("alice");
        let (record, token) = new_api_token_record(&owner, "agent", AuthScope::Admin, None);
        db.create_api_token(&record).expect("token");
        let (mut granted_record, granted_token) =
            new_api_token_record(&owner, "granted", AuthScope::Admin, None);
        granted_record
            .permissions
            .insert(Permission::TasksEditLocked);
        db.create_api_token(&granted_record).expect("granted token");
        let (mut decider_record, decider_token) =
            new_api_token_record(&owner, "decider", AuthScope::Admin, None);
        decider_record
            .permissions
            .insert(Permission::CommentsDecideLocked);
        db.create_api_token(&decider_record).expect("decider token");
        let (lead_record, lead_token) =
            new_api_token_record(&owner, "lead", AuthScope::Provision, None);
        db.create_api_token(&lead_record).expect("lead token");
        let cookie = format!(
            "session={}",
            db.create_session(&owner, "").expect("session")
        );
        let board = db.create_board(&owner, "Rules").expect("board");
        let backlog = db
            .create_column(&board, TEST_BACKLOG_COLUMN, None)
            .expect("backlog");
        let ready = db
            .create_column(&board, TEST_READY_COLUMN, None)
            .expect("ready");
        let lane = db.create_swimlane(&board, "Extra").expect("lane");
        let mut stages = BTreeMap::new();
        let stage_patch = |stage| ColumnPatch {
            stage: Some(Some(stage)),
            ..ColumnPatch::default()
        };
        db.update_column(&ready, &stage_patch(ColumnStage::Ready))
            .expect("stage ready");
        for (key, name, stage) in [
            ("progress", TEST_IN_PROGRESS_COLUMN, ColumnStage::InProgress),
            ("review", TEST_IN_REVIEW_COLUMN, ColumnStage::Review),
            ("verify", TEST_VERIFY_COLUMN, ColumnStage::Verify),
            ("release", TEST_RELEASE_COLUMN, ColumnStage::Release),
        ] {
            let id = db.create_column(&board, name, None).expect(name);
            db.update_column(&id, &stage_patch(stage)).expect(name);
            stages.insert(key, id);
        }
        let done = db
            .create_column_as(&board, TEST_DONE_COLUMN, None, ColumnKind::Done)
            .expect("done");
        stages.insert("done", done);
        let blocked = db
            .create_column(&board, TEST_BLOCKED_COLUMN, None)
            .expect("blocked");
        let mut config = serde_json::Map::new();
        config.insert("blocked_column_id".to_string(), json!(blocked));
        db.set_board_config(&board, &config).expect("config");
        stages.insert("blocked", blocked);
        stages.insert("ready", ready.clone());
        let mut role_tokens = BTreeMap::new();
        let mut role_ids = BTreeMap::new();
        for role in db.list_agent_roles(owner.as_str()).expect("roles") {
            let name = STANDARD_ROLES
                .iter()
                .map(|standard| standard.name)
                .filter(|name| *name != "planner")
                .find(|name| *name == role.name);
            let Some(name) = name else { continue };
            let role_token = format!("{name} role");
            let (record, raw) = new_api_token_record(&owner, &role_token, AuthScope::Admin, None);
            db.create_owner_token_as_role(&role.id, record)
                .expect("issue")
                .expect("role");
            role_tokens.insert(name, raw);
            role_ids.insert(name, role.id);
        }
        let app = router(with_limits(
            with_disk(
                AppState::new(
                    db.clone(),
                    BootstrapToken::new(BOOTSTRAP_TOKEN),
                    passkey_mode(),
                ),
                held_disk(&db),
            ),
            unthrottled_limits(),
        ));
        Self {
            _dir: dir,
            db,
            owner,
            app,
            board,
            backlog,
            ready,
            lane,
            cookie,
            token,
            granted_token,
            decider_token,
            lead_token,
            stages,
            role_tokens,
            role_ids,
        }
    }

    fn issue_role_token(&mut self, key: &'static str, role_id: &str) {
        let (record, raw) = new_api_token_record(&self.owner, key, AuthScope::Admin, None);
        self.db
            .create_owner_token_as_role(role_id, record)
            .expect("issue")
            .expect("role");
        self.role_tokens.insert(key, raw);
    }

    async fn call(&self, who: Who, method: &str, uri: &str, body: Body) -> (StatusCode, String) {
        let (status, bytes) = self.call_bytes(who, method, uri, body).await;
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn call_bytes(
        &self,
        who: Who,
        method: &str,
        uri: &str,
        body: Body,
    ) -> (StatusCode, Vec<u8>) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "pomb.test")
            .header("accept", "application/json");
        builder = match who {
            Who::Token => builder.header("authorization", format!("Bearer {}", self.token)),
            Who::Granted => {
                builder.header("authorization", format!("Bearer {}", self.granted_token))
            }
            Who::Decider => {
                builder.header("authorization", format!("Bearer {}", self.decider_token))
            }
            Who::Lead => builder.header("authorization", format!("Bearer {}", self.lead_token)),
            Who::Bootstrap => builder.header("authorization", format!("Bearer {BOOTSTRAP_TOKEN}")),
            Who::Role(name) => builder.header(
                "authorization",
                format!("Bearer {}", self.role_tokens[name]),
            ),
            Who::Session => builder
                .header("cookie", &self.cookie)
                .header("sec-fetch-site", "same-origin"),
        };
        let body = match body {
            Body::Empty => HttpBody::empty(),
            Body::Json(value) => {
                builder = builder.header("content-type", "application/json");
                HttpBody::from(value.to_string())
            }
            Body::Raw(bytes) => {
                builder = builder.header("content-type", "application/octet-stream");
                HttpBody::from(bytes)
            }
        };
        let response = self
            .app
            .clone()
            .oneshot(builder.body(body).expect("request"))
            .await
            .expect("oneshot");
        let status = response.status();
        let bytes = to_bytes(response.into_body(), MAX_BODY_BYTES)
            .await
            .expect("body");
        (status, bytes.to_vec())
    }

    async fn json(&self, who: Who, method: &str, uri: &str, body: Value) -> (StatusCode, String) {
        self.call(who, method, uri, Body::Json(body)).await
    }

    fn rules_uri(&self) -> String {
        format!("/api/boards/{}/rules", self.board)
    }

    async fn put_rules(&self, rules: Value) -> StatusCode {
        self.json(Who::Session, "PUT", &self.rules_uri(), rules)
            .await
            .0
    }

    async fn require_sections(&self, column: &str, sections: &[&str]) {
        let rules = json!({"columns": {column: {"sections": sections}}});
        assert_eq!(self.put_rules(rules).await, StatusCode::OK);
    }

    async fn create(&self, who: Who, column: &str, extra: Value) -> (StatusCode, String) {
        let mut body = json!({"column_id": column, "name": "Task"});
        for (key, value) in extra.as_object().expect("object") {
            body[key] = value.clone();
        }
        self.json(who, "POST", "/api/tasks", body).await
    }

    async fn task(&self, column: &str, extra: Value) -> String {
        let (status, text) = self.create(Who::Session, column, extra).await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
        parse(&text)["id"].as_str().expect("id").to_string()
    }

    async fn locked_task(&self) -> String {
        self.task(&self.backlog, json!({"labels": [NEEDS_HUMAN_LABEL]}))
            .await
    }

    #[must_use]
    fn question(&self) -> Value {
        json!({"question": {
            "text": "Ship it?",
            "choices": [
                {"label": "Ship", "column_id": self.stages["done"]},
                {"label": "Review", "column_id": self.stages["review"]},
            ],
            "recommended": 2,
            "why": "Because",
        }})
    }
}

mod role_moves {
    use super::*;

    async fn move_to(fx: &Fixture, who: Who, task: &str, stage: &str) -> (StatusCode, String) {
        let uri = format!("/api/tasks/{task}/move");
        fx.json(who, "POST", &uri, json!({"column_id": fx.stages[stage]}))
            .await
    }

    #[tokio::test]
    async fn forbidden_move_should_name_the_rule() {
        let fx = Fixture::new();
        let task = fx.task(&fx.stages["progress"], json!({})).await;
        let (status, text) = move_to(&fx, Who::Role("implementer"), &task, "verify").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        let body = parse(&text);
        assert_eq!(body["code"], "role_move_forbidden", "{text}");
        let message = body["message"].as_str().expect("message");
        for named in ["implementer", TEST_IN_PROGRESS_COLUMN, TEST_VERIFY_COLUMN] {
            assert!(message.contains(named), "{message}");
        }
    }

    #[tokio::test]
    async fn implementer_should_not_move_to_done() {
        let fx = Fixture::new();
        let task = fx.task(&fx.stages["progress"], json!({})).await;
        let (status, text) = move_to(&fx, Who::Role("implementer"), &task, "done").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        let (status, text) = move_to(&fx, Who::Role("implementer"), &task, "review").await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn verifier_should_move_verify_to_release() {
        let fx = Fixture::new();
        let task = fx.task(&fx.stages["verify"], json!({})).await;
        let (status, text) = move_to(&fx, Who::Role("verifier"), &task, "release").await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let other = fx.task(&fx.stages["verify"], json!({})).await;
        let (status, text) = move_to(&fx, Who::Role("verifier"), &other, "done").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
    }

    #[tokio::test]
    async fn standard_moves_should_follow_a_renamed_standard_role() {
        let mut fx = Fixture::new();
        let reviewer = fx.role_ids["reviewer"].clone();
        fx.db
            .update_agent_role(fx.owner.as_str(), &reviewer, Some("checker"), None, None)
            .expect("rename")
            .expect("role");
        fx.issue_role_token("checker", &reviewer);
        let task = fx.task(&fx.stages["review"], json!({})).await;
        let (status, text) = move_to(&fx, Who::Role("checker"), &task, "done").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert_eq!(parse(&text)["code"], "role_move_forbidden", "{text}");
        let (status, text) = move_to(&fx, Who::Role("checker"), &task, "verify").await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn standard_moves_should_ignore_a_custom_role_with_a_standard_name() {
        let mut fx = Fixture::new();
        let standard = fx.role_ids["implementer"].clone();
        let held = fx
            .db
            .agent_role(fx.owner.as_str(), &standard)
            .expect("read")
            .expect("role")
            .permissions;
        fx.db
            .update_agent_role(fx.owner.as_str(), &standard, Some("worker"), None, None)
            .expect("rename")
            .expect("role");
        let custom = fx
            .db
            .create_agent_role(fx.owner.as_str(), "implementer", held, false)
            .expect("custom");
        fx.issue_role_token("custom", &custom.id);
        let task = fx.task(&fx.stages["progress"], json!({})).await;
        let (status, text) = move_to(&fx, Who::Role("custom"), &task, "done").await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn roleless_token_should_not_be_limited() {
        let fx = Fixture::new();
        let task = fx.task(&fx.stages["progress"], json!({})).await;
        let (status, text) = move_to(&fx, Who::Token, &task, "done").await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let back = fx.task(&fx.stages["progress"], json!({})).await;
        let (status, text) = move_to(&fx, Who::Session, &back, "done").await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let lead = fx.task(&fx.stages["progress"], json!({})).await;
        let (status, text) = move_to(&fx, Who::Role("lead"), &lead, "done").await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn implementer_should_not_reach_done_through_ready() {
        let fx = Fixture::new();
        let task = fx.task(&fx.stages["progress"], json!({})).await;
        let (status, text) = move_to(&fx, Who::Role("implementer"), &task, "ready").await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let (status, text) = move_to(&fx, Who::Role("implementer"), &task, "done").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert_eq!(parse(&text)["code"], "role_move_forbidden", "{text}");
    }

    #[tokio::test]
    async fn implementer_should_not_reach_done_by_answering_a_question() {
        let fx = Fixture::new();
        let task = fx.task(&fx.stages["progress"], json!({})).await;
        let uri = format!("/api/tasks/{task}/comments");
        let (status, text) = fx
            .json(Who::Role("implementer"), "POST", &uri, fx.question())
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let comment = parse(&text)["id"].as_str().expect("id").to_string();
        let uri = format!("/api/tasks/{task}/comments/{comment}/answer");
        let ship = json!({"choice": 1, "quote": "ship it"});
        let (status, text) = fx.json(Who::Role("implementer"), "POST", &uri, ship).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert_eq!(parse(&text)["code"], "role_move_forbidden", "{text}");
    }

    #[tokio::test]
    async fn bulk_move_should_refuse_the_group_when_one_move_is_forbidden() {
        let fx = Fixture::new();
        let task = fx.task(&fx.stages["progress"], json!({})).await;
        let uri = format!("/api/boards/{}/tasks/bulk", fx.board);
        let body = json!({"action": "move", "task_ids": [task], "column_id": fx.stages["done"]});
        let (status, text) = fx.json(Who::Role("implementer"), "POST", &uri, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert_eq!(parse(&text)["code"], "role_move_forbidden", "{text}");
    }

    #[tokio::test]
    async fn stored_moves_should_replace_the_standard_ones() {
        let fx = Fixture::new();
        let implementer = fx.role_ids["implementer"].clone();
        let rules = json!({"role_moves": {(implementer.clone()): {
            (fx.stages["progress"].clone()): [fx.stages["done"].clone()],
        }}});
        assert_eq!(fx.put_rules(rules.clone()).await, StatusCode::OK);
        let (status, text) = fx
            .call(Who::Session, "GET", &fx.rules_uri(), Body::Empty)
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(parse(&text)["role_moves"], rules["role_moves"]);
        let task = fx.task(&fx.stages["progress"], json!({})).await;
        let (status, text) = move_to(&fx, Who::Role("implementer"), &task, "review").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        let (status, text) = move_to(&fx, Who::Role("implementer"), &task, "done").await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn empty_stored_moves_should_limit_no_role() {
        let fx = Fixture::new();
        assert_eq!(
            fx.put_rules(json!({"role_moves": {}})).await,
            StatusCode::OK
        );
        let task = fx.task(&fx.stages["progress"], json!({})).await;
        let (status, text) = move_to(&fx, Who::Role("implementer"), &task, "done").await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn put_should_refuse_moves_for_an_unknown_role_or_column() {
        let fx = Fixture::new();
        let progress = fx.stages["progress"].clone();
        let implementer = fx.role_ids["implementer"].clone();
        let unknown_role = json!({"role_moves": {"nope": {progress.clone(): []}}});
        assert_eq!(fx.put_rules(unknown_role).await, StatusCode::BAD_REQUEST);
        let unknown_column = json!({"role_moves": {implementer: {progress: ["nope"]}}});
        assert_eq!(fx.put_rules(unknown_column).await, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn closed_implementer_should_not_move_ready_into_done() {
        let fx = Fixture::new();
        let implementer = fx.role_ids["implementer"].clone();
        let rules = json!({"role_moves": {}, "closed_roles": [implementer]});
        assert_eq!(fx.put_rules(rules).await, StatusCode::OK);
        let task = fx.task(&fx.stages["ready"], json!({})).await;
        let (status, text) = move_to(&fx, Who::Role("implementer"), &task, "done").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert_eq!(parse(&text)["code"], "role_move_forbidden", "{text}");
        let (status, text) = move_to(&fx, Who::Role("lead"), &task, "done").await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn rules_put_should_store_closed_roles_and_refuse_an_unknown_one() {
        let fx = Fixture::new();
        let implementer = fx.role_ids["implementer"].clone();
        let rules = json!({"closed_roles": [implementer]});
        let (status, text) = fx
            .json(Who::Session, "PUT", &fx.rules_uri(), rules.clone())
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(parse(&text)["closed_roles"], rules["closed_roles"]);
        assert_eq!(
            fx.put_rules(json!({"closed_roles": ["nope"]})).await,
            StatusCode::BAD_REQUEST
        );
    }

    fn role_fieldset<'a>(page: &'a str, role: &str) -> &'a str {
        let marker = format!("<fieldset class=\"br-role\" data-role-id=\"{role}\">");
        let from = page.find(&marker).expect("role fieldset");
        let rest = &page[from..];
        &rest[..rest.find("</fieldset>").expect("end of fieldset")]
    }

    #[tokio::test]
    async fn rules_tab_should_tick_the_switch_of_a_closed_role() {
        let fx = Fixture::new();
        let implementer = fx.role_ids["implementer"].clone();
        let reviewer = fx.role_ids["reviewer"].clone();
        let rules = json!({"closed_roles": [implementer]});
        assert_eq!(fx.put_rules(rules).await, StatusCode::OK);
        let uri = format!("/b/{}/settings/rules", fx.board);
        let (status, text) = fx.call(Who::Session, "GET", &uri, Body::Empty).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let closed = role_fieldset(&text, &implementer);
        assert!(closed.contains("class=\"br-closed\" checked>"), "{closed}");
        assert!(closed.contains("Refuse moves out of every column with no limit"));
        let open = role_fieldset(&text, &reviewer);
        assert!(open.contains("class=\"br-closed\">"), "{open}");
    }

    #[tokio::test]
    async fn restore_standard_moves_should_clear_closed_roles() {
        let fx = Fixture::new();
        let implementer = fx.role_ids["implementer"].clone();
        let rules = json!({"role_moves": {}, "closed_roles": [implementer]});
        assert_eq!(fx.put_rules(rules).await, StatusCode::OK);
        let restore = json!({"locked_labels": [], "columns": {}, "label_moves": []});
        assert_eq!(fx.put_rules(restore).await, StatusCode::OK);
        let (status, text) = fx
            .call(Who::Session, "GET", &fx.rules_uri(), Body::Empty)
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert!(parse(&text)["closed_roles"].is_null(), "{text}");
    }

    #[tokio::test]
    async fn put_rules_should_store_label_moves() {
        let fx = Fixture::new();
        let rule = json!({"from": [fx.ready], "to": [], "into_done": true, "strip": ["needs:*"]});
        let rules = json!({"label_moves": [rule]});
        let (status, text) = fx
            .json(Who::Session, "PUT", &fx.rules_uri(), rules.clone())
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(parse(&text)["label_moves"], rules["label_moves"]);
        let (status, text) = fx
            .call(Who::Session, "GET", &fx.rules_uri(), Body::Empty)
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(parse(&text)["label_moves"], rules["label_moves"]);
        let unknown = json!({"label_moves": [{"to": ["nope"], "strip": ["a"]}]});
        assert_eq!(fx.put_rules(unknown).await, StatusCode::BAD_REQUEST);
        let empty = json!({"label_moves": [{"to": [fx.ready], "strip": []}]});
        assert_eq!(fx.put_rules(empty).await, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn rules_tab_should_list_label_moves() {
        let fx = Fixture::new();
        let rule =
            json!({"from": [fx.ready], "to": [], "into_done": true, "strip": ["needs:*", "hold"]});
        assert_eq!(
            fx.put_rules(json!({"label_moves": [rule]})).await,
            StatusCode::OK
        );
        let uri = format!("/b/{}/settings/rules", fx.board);
        let (status, text) = fx.call(Who::Session, "GET", &uri, Body::Empty).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert!(text.contains("Strip labels on a move"), "{text}");
        assert!(
            text.contains(&format!("<option value=\"{}\" selected>", fx.ready)),
            "{text}"
        );
        assert!(
            text.contains("class=\"br-lm-done\" checked> Into any Done column"),
            "{text}"
        );
        assert!(text.contains(">needs:*\nhold</textarea>"), "{text}");
        assert!(text.contains("id=\"br-lm-blank\""), "{text}");
    }

    #[tokio::test]
    async fn token_should_not_edit_the_moves() {
        let fx = Fixture::new();
        let status = fx
            .json(
                Who::Role("lead"),
                "PUT",
                &fx.rules_uri(),
                json!({"role_moves": {}}),
            )
            .await
            .0;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn settings_page_should_list_the_role_moves() {
        let fx = Fixture::new();
        let uri = format!("/b/{}/settings/rules", fx.board);
        let (status, text) = fx.call(Who::Session, "GET", &uri, Body::Empty).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert!(text.contains("Role moves"), "{text}");
        assert!(text.contains("Limit moves out of In Progress to"), "{text}");
    }
}

const SECTION: &str = "## Done when\n- it ships\n";

const ACCOUNT_BURST_REQUESTS: usize = 1000;
mod rules_api {
    use super::*;

    #[tokio::test]
    async fn get_should_return_the_defaults_for_a_board_without_rules() {
        let fx = Fixture::new();
        let (status, text) = fx
            .call(Who::Token, "GET", &fx.rules_uri(), Body::Empty)
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(
            parse(&text),
            json!({"locked_labels": ["needs:human"], "columns": {}})
        );
    }

    #[tokio::test]
    async fn get_should_return_what_put_stored() {
        let fx = Fixture::new();
        let owner = json!({"key": "owner", "label": "Owner", "kind": "text"});
        let uri = format!("/api/boards/{}/fields", fx.board);
        let (status, text) = fx.json(Who::Session, "POST", &uri, owner).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let rules = json!({
            "locked_labels": ["hold"],
            "columns": {fx.ready.clone(): {
                "sections": ["Done when"],
                "outcomes_min": 1,
                "outcomes_max": 5,
                "outcomes_locked": false,
                "fields": ["owner"],
                "forbidden_fields": [],
            }},
        });
        let (status, text) = fx
            .json(Who::Session, "PUT", &fx.rules_uri(), rules.clone())
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(parse(&text), rules);
        for who in [Who::Token, Who::Session] {
            let (status, text) = fx.call(who, "GET", &fx.rules_uri(), Body::Empty).await;
            assert_eq!(status, StatusCode::OK, "{who:?}: {text}");
            assert_eq!(parse(&text), rules, "{who:?}");
        }
    }

    #[tokio::test]
    async fn put_should_be_refused_for_an_admin_token_and_leave_the_rules_alone() {
        let fx = Fixture::new();
        let rules = json!({"locked_labels": [], "columns": {}});
        let (status, text) = fx.json(Who::Token, "PUT", &fx.rules_uri(), rules).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert_eq!(parse(&text)["code"], "session_required");
        let (_, text) = fx
            .call(Who::Token, "GET", &fx.rules_uri(), Body::Empty)
            .await;
        assert_eq!(parse(&text)["locked_labels"], json!(["needs:human"]));
    }

    #[tokio::test]
    async fn put_should_reject_a_bad_rule() {
        let fx = Fixture::new();
        let ready = fx.ready.clone();
        let too_many: Vec<String> = (0..21).map(|n| format!("label {n}")).collect();
        let cases = [
            json!({"columns": {"nope": {"sections": ["A"]}}}),
            json!({"columns": {ready.clone(): {"fields": ["ghost"]}}}),
            json!({"columns": {ready.clone(): {"outcomes_min": 3, "outcomes_max": 2}}}),
            json!({"columns": {ready.clone(): {"sections": too_many}}}),
            json!({"locked_labels": ["x".repeat(101)]}),
            json!({"locked_labels": [], "surprise": true}),
            json!({"columns": {ready.clone(): {"surprise": true}}}),
        ];
        for rules in cases {
            let (status, text) = fx
                .json(Who::Session, "PUT", &fx.rules_uri(), rules.clone())
                .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{rules}: {text}");
        }
    }

    #[tokio::test]
    async fn put_should_trim_dedupe_and_drop_an_empty_rule() {
        let fx = Fixture::new();
        let rules = json!({
            "locked_labels": [" hold ", "hold", ""],
            "columns": {
                fx.ready.clone(): {"sections": [" A ", "A"]},
                fx.backlog.clone(): {},
            },
        });
        let (status, text) = fx.json(Who::Session, "PUT", &fx.rules_uri(), rules).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(
            parse(&text),
            json!({
                "locked_labels": ["hold"],
                "columns": {fx.ready.clone(): {
                    "sections": ["A"],
                    "outcomes_min": null,
                    "outcomes_max": null,
                    "outcomes_locked": false,
                    "fields": [],
                    "forbidden_fields": [],
                }},
            })
        );
    }

    #[tokio::test]
    async fn settings_page_should_list_the_columns() {
        let fx = Fixture::new();
        let uri = format!("/b/{}/settings/rules", fx.board);
        let (status, text) = fx.call(Who::Session, "GET", &uri, Body::Empty).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert!(text.contains("Column rules"), "{text}");
        assert!(
            text.contains(&format!("data-column-id=\"{}\"", fx.ready)),
            "{text}"
        );
    }
}

mod entry {
    use super::*;

    #[tokio::test]
    async fn create_should_refuse_a_task_missing_a_section_and_name_it() {
        let fx = Fixture::new();
        fx.require_sections(&fx.ready, &["Done when"]).await;
        let (status, text) = fx.create(Who::Session, &fx.ready, json!({})).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert!(text.contains("Done when"), "{text}");
        let (status, text) = fx.create(Who::Token, &fx.ready, json!({})).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert_eq!(parse(&text)["code"], "column_rule");
        assert!(
            parse(&text)["message"]
                .as_str()
                .unwrap()
                .contains("Done when")
        );
    }

    #[tokio::test]
    async fn create_should_accept_a_task_that_meets_the_rule() {
        let fx = Fixture::new();
        fx.require_sections(&fx.ready, &["Done when"]).await;
        let (status, text) = fx
            .create(Who::Token, &fx.ready, json!({"description": SECTION}))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
        let (status, text) = fx.create(Who::Token, &fx.backlog, json!({})).await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
    }

    #[tokio::test]
    async fn move_should_refuse_a_task_missing_a_section_until_it_has_one() {
        let fx = Fixture::new();
        fx.require_sections(&fx.ready, &["Done when"]).await;
        let id = fx.task(&fx.backlog, json!({})).await;
        let uri = format!("/api/tasks/{id}/move");
        let to_ready = json!({"column_id": fx.ready, "position": 0});
        for who in [Who::Session, Who::Token] {
            let (status, text) = fx.json(who, "POST", &uri, to_ready.clone()).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{who:?}: {text}");
            assert!(text.contains("Done when"), "{who:?}: {text}");
        }
        let edit = json!({"description": SECTION});
        let (status, text) = fx
            .json(Who::Session, "PATCH", &format!("/api/tasks/{id}"), edit)
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let (status, text) = fx.json(Who::Token, "POST", &uri, to_ready).await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn bulk_move_should_refuse_the_group_when_one_task_breaks_the_entry_rule() {
        let fx = Fixture::new();
        fx.require_sections(&fx.ready, &["Done when"]).await;
        let ok = fx.task(&fx.backlog, json!({"description": SECTION})).await;
        let bad = fx.task(&fx.backlog, json!({})).await;
        let uri = format!("/api/boards/{}/tasks/bulk", fx.board);
        let body = json!({"task_ids": [ok, bad], "action": "move", "column_id": fx.ready});
        for who in [Who::Session, Who::Token] {
            let (status, text) = fx.json(who, "POST", &uri, body.clone()).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{who:?}: {text}");
            assert!(text.contains("Done when"), "{who:?}: {text}");
        }
        let (status, text) = fx
            .json(
                Who::Token,
                "POST",
                &uri,
                json!({"task_ids": [ok], "action": "move", "column_id": fx.ready}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn move_within_a_column_should_not_check_the_entry_rule() {
        let fx = Fixture::new();
        let id = fx.task(&fx.ready, json!({})).await;
        fx.require_sections(&fx.ready, &["Done when"]).await;
        let body = json!({"column_id": fx.ready, "position": 0});
        let (status, text) = fx
            .json(Who::Session, "POST", &format!("/api/tasks/{id}/move"), body)
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn edit_should_refuse_to_break_the_rule_of_the_column_the_task_sits_in() {
        let fx = Fixture::new();
        fx.require_sections(&fx.ready, &["Done when"]).await;
        let id = fx.task(&fx.ready, json!({"description": SECTION})).await;
        let uri = format!("/api/tasks/{id}");
        let (status, text) = fx
            .json(Who::Session, "PATCH", &uri, json!({"description": "gone"}))
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert!(text.contains("Done when"), "{text}");
        let (status, text) = fx
            .json(Who::Token, "PATCH", &uri, json!({"name": "Renamed"}))
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn edit_should_allow_a_task_that_already_broke_a_new_rule() {
        let fx = Fixture::new();
        let id = fx.task(&fx.ready, json!({})).await;
        fx.require_sections(&fx.ready, &["Done when"]).await;
        let (status, text) = fx
            .json(
                Who::Session,
                "PATCH",
                &format!("/api/tasks/{id}"),
                json!({"name": "Renamed"}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn outcome_range_should_refuse_entry_below_the_minimum() {
        let fx = Fixture::new();
        let rules = json!({"columns": {fx.ready.clone(): {"outcomes_min": 1}}});
        assert_eq!(fx.put_rules(rules).await, StatusCode::OK);
        let id = fx.task(&fx.backlog, json!({})).await;
        let to_ready = json!({"column_id": fx.ready, "position": 0});
        let move_uri = format!("/api/tasks/{id}/move");
        let (status, text) = fx
            .json(Who::Session, "POST", &move_uri, to_ready.clone())
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert!(text.contains("at least 1 outcomes"), "{text}");
        let sub = json!({"name": "Ship it"});
        let (status, text) = fx
            .json(
                Who::Session,
                "POST",
                &format!("/api/tasks/{id}/subtasks"),
                sub,
            )
            .await;
        assert!(status.is_success(), "{text}");
        let (status, text) = fx.json(Who::Session, "POST", &move_uri, to_ready).await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }
}

mod locked {
    use super::*;

    fn assert_locked_refusal(status: StatusCode, text: &str) {
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        let body = parse(text);
        assert_eq!(body["code"], "card_locked", "{text}");
        let message = body["message"].as_str().expect("message");
        assert!(message.contains("tasks.edit_locked"), "{message}");
        assert!(!message.contains("only the owner"), "{message}");
    }

    struct Ids {
        task: String,
        other: String,
        entry: String,
        link: String,
        field: String,
        source: String,
    }

    async fn seed(fx: &Fixture) -> Ids {
        let task = fx.locked_task().await;
        let other = fx.task(&fx.backlog, json!({})).await;
        let manual = json!({"task_id": task, "date": "2020-01-02", "from": "09:00", "to": "09:30"});
        let (status, text) = fx
            .json(Who::Session, "POST", "/api/time/manual", manual)
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let entry = parse(&text)["id"].as_str().expect("entry id").to_string();
        let link = json!({"kind": "related", "target_id": other});
        let uri = format!("/api/tasks/{task}/links");
        let (status, text) = fx.json(Who::Session, "POST", &uri, link).await;
        assert!(status.is_success(), "{text}");
        let link = parse(&text)["id"].as_str().expect("link id").to_string();
        let key = format!("k{}", &task.replace('-', "")[..8]);
        let field = json!({"key": key, "label": "K", "kind": "multiline"});
        let uri = format!("/api/boards/{}/fields", fx.board);
        let (status, text) = fx.json(Who::Session, "POST", &uri, field).await;
        assert!(status.is_success(), "{text}");
        let field = parse(&text)["id"].as_str().expect("field id").to_string();
        let started = json!({"task_id": task, "mode": "stopwatch"});
        let (status, text) = fx
            .json(Who::Session, "POST", "/api/timer/start", started)
            .await;
        assert!(status.is_success(), "{text}");
        let (status, text) = fx
            .json(
                Who::Session,
                "POST",
                "/api/boards",
                json!({"name": "Source"}),
            )
            .await;
        assert!(status.is_success(), "{text}");
        let source = parse(&text)["id"].as_str().expect("board id").to_string();
        Ids {
            task,
            other,
            entry,
            link,
            field,
            source,
        }
    }

    fn cases(fx: &Fixture, ids: &Ids) -> Vec<(&'static str, String, Body)> {
        let task = format!("/api/tasks/{}", ids.task);
        let range = json!({"date": "2020-01-02", "from": "10:00", "to": "10:30"});
        let mut update = range.clone();
        update["task_id"] = json!(ids.task);
        vec![
            (
                "PATCH",
                task.clone(),
                Body::Json(json!({"name": "Renamed"})),
            ),
            (
                "POST",
                format!("{task}/move"),
                Body::Json(json!({"column_id": fx.ready, "position": 0})),
            ),
            ("DELETE", task.clone(), Body::Empty),
            (
                "POST",
                format!("/api/boards/{}/tasks/bulk", fx.board),
                Body::Json(
                    json!({"task_ids": [ids.task], "action": "labels", "add_labels": ["x"]}),
                ),
            ),
            (
                "POST",
                format!("{task}/watch"),
                Body::Json(json!({"watched": true})),
            ),
            (
                "POST",
                format!("{task}/checklist/0"),
                Body::Json(json!({"checked": true, "description_hash": "x"})),
            ),
            (
                "POST",
                format!("{task}/time"),
                Body::Json(json!({"minutes": 5})),
            ),
            (
                "POST",
                format!("{task}/subtasks"),
                Body::Json(json!({"name": "S"})),
            ),
            (
                "PUT",
                format!("{task}/subtasks/order"),
                Body::Json(json!({"order": []})),
            ),
            (
                "PATCH",
                format!("{task}/subtasks/nope"),
                Body::Json(json!({"done": true})),
            ),
            ("DELETE", format!("{task}/subtasks/nope"), Body::Empty),
            ("DELETE", format!("{task}/subtasks"), Body::Empty),
            (
                "POST",
                format!("{task}/subtasks/from-template"),
                Body::Json(json!({"template_id": "nope"})),
            ),
            (
                "POST",
                format!("{task}/subtasks/nope/convert"),
                Body::Json(json!({})),
            ),
            (
                "PATCH",
                format!("{task}/comments/nope"),
                Body::Json(json!({"body": "hi"})),
            ),
            ("DELETE", format!("{task}/comments/nope"), Body::Empty),
            (
                "POST",
                format!("{task}/attachments?name=a.txt"),
                Body::Raw(b"data".to_vec()),
            ),
            (
                "PATCH",
                format!("{task}/attachments/nope"),
                Body::Json(json!({"name": "b.txt"})),
            ),
            ("DELETE", format!("{task}/attachments/nope"), Body::Empty),
            (
                "POST",
                format!("{task}/links"),
                Body::Json(json!({"kind": "related", "target_id": ids.other})),
            ),
            ("DELETE", format!("{task}/links/nope"), Body::Empty),
            ("DELETE", format!("/api/tasks/{}", ids.other), Body::Empty),
            (
                "POST",
                format!("/api/tasks/{}/links", ids.other),
                Body::Json(json!({"kind": "blocks", "target_id": ids.task})),
            ),
            (
                "POST",
                format!("/api/tasks/{}/links", ids.other),
                Body::Json(json!({"kind": "child", "target_id": ids.task})),
            ),
            (
                "PUT",
                format!("/api/tasks/{}/umbrella", ids.other),
                Body::Json(json!({"target_id": ids.task})),
            ),
            (
                "POST",
                "/api/timer/start".to_string(),
                Body::Json(json!({"mode": "stopwatch"})),
            ),
            (
                "POST",
                "/api/timer/start".to_string(),
                Body::Json(json!({"task_id": ids.other, "mode": "stopwatch"})),
            ),
            (
                "DELETE",
                format!("/api/tasks/{}/links/{}", ids.task, ids.link),
                Body::Empty,
            ),
            (
                "PATCH",
                format!("/api/tasks/{}/links/{}", ids.task, ids.link),
                Body::Json(json!({"kind": "blocked_by"})),
            ),
            (
                "PATCH",
                format!("/api/tasks/{}/links/{}", ids.other, ids.link),
                Body::Json(json!({"kind": "blocks"})),
            ),
            (
                "POST",
                format!("{task}/owner/renew"),
                Body::Json(json!({"name": "agent", "ttl_seconds": 60})),
            ),
            (
                "POST",
                format!("{task}/owner/release"),
                Body::Json(json!({"name": "agent"})),
            ),
            ("POST", "/api/timer/stop".to_string(), Body::Json(json!({}))),
            ("DELETE", format!("/api/fields/{}", ids.field), Body::Empty),
            (
                "PATCH",
                format!("/api/fields/{}", ids.field),
                Body::Json(json!({"kind": "multiselect"})),
            ),
            (
                "DELETE",
                format!("/api/boards/{}/colors/nope", fx.board),
                Body::Empty,
            ),
            (
                "POST",
                format!("/api/boards/{}/colors/copy-from", fx.board),
                Body::Json(json!({"source_board_id": ids.source})),
            ),
            (
                "PUT",
                format!("{task}/umbrella"),
                Body::Json(json!({"target_id": ids.other})),
            ),
            (
                "POST",
                format!("{task}/owner"),
                Body::Json(json!({"name": "agent", "ttl_seconds": 60})),
            ),
            (
                "POST",
                "/api/time/manual".to_string(),
                Body::Json(json!({
                    "task_id": ids.task, "date": "2020-01-03", "from": "09:00", "to": "09:30"
                })),
            ),
            (
                "PUT",
                format!("/api/time/entries/{}", ids.entry),
                Body::Json(update),
            ),
            (
                "DELETE",
                format!("/api/time/entries/{}", ids.entry),
                Body::Empty,
            ),
            (
                "POST",
                "/api/timer/start".to_string(),
                Body::Json(json!({"task_id": ids.task, "mode": "stopwatch"})),
            ),
            (
                "POST",
                "/api/timer/retarget".to_string(),
                Body::Json(json!({"task_id": ids.task})),
            ),
            (
                "POST",
                format!("/api/boards/{}/swimlanes/merge", fx.board),
                Body::Empty,
            ),
            ("DELETE", format!("/api/swimlanes/{}", fx.lane), Body::Empty),
            ("DELETE", format!("/api/boards/{}", fx.board), Body::Empty),
        ]
    }

    fn copy(body: &Body) -> Body {
        match body {
            Body::Empty => Body::Empty,
            Body::Json(value) => Body::Json(value.clone()),
            Body::Raw(bytes) => Body::Raw(bytes.clone()),
        }
    }

    #[tokio::test]
    async fn token_should_be_refused_every_write_to_a_locked_task_and_the_session_not() {
        let fx = Fixture::new();
        let count = cases(&fx, &seed(&fx).await).len();
        for index in 0..count {
            let ids = seed(&fx).await;
            let (method, uri, body) = cases(&fx, &ids).swap_remove(index);
            let (status, text) = fx.call(Who::Token, method, &uri, copy(&body)).await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "token {method} {uri}: {text}"
            );
            assert_eq!(
                parse(&text)["code"],
                "card_locked",
                "token {method} {uri}: {text}"
            );

            let ids = seed(&fx).await;
            let (method, uri, body) = cases(&fx, &ids).swap_remove(index);
            let (status, text) = fx.call(Who::Session, method, &uri, body).await;
            assert!(
                status != StatusCode::FORBIDDEN && !status.is_server_error(),
                "session {method} {uri}: {status} {text}"
            );
        }
    }

    #[tokio::test]
    async fn session_should_not_be_rate_limited_by_a_burst_beyond_the_account_bucket() {
        let fx = Fixture::new();
        let uri = fx.rules_uri();
        for _ in 0..ACCOUNT_BURST_REQUESTS {
            let (status, text) = fx.call(Who::Session, "GET", &uri, Body::Empty).await;
            assert_eq!(status, StatusCode::OK, "{text}");
        }
    }

    #[tokio::test]
    async fn token_should_link_blocked_by_a_locked_task() {
        let fx = Fixture::new();
        let locked = fx.locked_task().await;
        for kind in ["blocked_by", "related"] {
            let other = fx.task(&fx.backlog, json!({})).await;
            let uri = format!("/api/tasks/{other}/links");
            let link = json!({"kind": kind, "target_id": locked});
            let (status, text) = fx.json(Who::Token, "POST", &uri, link).await;
            assert_eq!(status, StatusCode::OK, "{kind}: {text}");
        }
    }

    #[tokio::test]
    async fn token_should_still_be_refused_a_link_that_changes_the_locked_card() {
        let fx = Fixture::new();
        let locked = fx.locked_task().await;
        for kind in ["blocks", "parent", "child"] {
            let other = fx.task(&fx.backlog, json!({})).await;
            let uri = format!("/api/tasks/{other}/links");
            let link = json!({"kind": kind, "target_id": locked});
            let (status, text) = fx.json(Who::Token, "POST", &uri, link).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{kind}: {text}");
            assert_eq!(parse(&text)["code"], "card_locked", "{kind}: {text}");
        }
        let other = fx.task(&fx.backlog, json!({})).await;
        for kind in ["blocked_by", "blocks", "related", "parent", "child"] {
            let uri = format!("/api/tasks/{locked}/links");
            let link = json!({"kind": kind, "target_id": other});
            let (status, text) = fx.json(Who::Token, "POST", &uri, link).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{kind}: {text}");
            assert_eq!(parse(&text)["code"], "card_locked", "{kind}: {text}");
        }
    }

    async fn link_to(fx: &Fixture, kind: &str, locked: &str) -> (String, String) {
        let holder = if kind == "child" {
            fx.task(&fx.backlog, json!({"kind": "epic"})).await
        } else {
            fx.task(&fx.backlog, json!({})).await
        };
        let uri = format!("/api/tasks/{holder}/links");
        let link = json!({"kind": kind, "target_id": locked});
        let (status, text) = fx.json(Who::Session, "POST", &uri, link).await;
        assert_eq!(status, StatusCode::OK, "{kind}: {text}");
        let link = parse(&text)["id"].as_str().expect("link id").to_string();
        (holder, link)
    }

    #[tokio::test]
    async fn token_should_be_refused_retyping_a_blocks_link_to_a_locked_task_and_allowed_a_relation()
     {
        let fx = Fixture::new();
        let locked = fx.locked_task().await;
        let (holder, link) = link_to(&fx, "blocks", &locked).await;
        let uri = format!("/api/tasks/{holder}/links/{link}");
        let (status, text) = fx
            .json(Who::Token, "PATCH", &uri, json!({"kind": "related"}))
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert_eq!(parse(&text)["code"], "card_locked", "{text}");

        let (holder, link) = link_to(&fx, "related", &locked).await;
        let uri = format!("/api/tasks/{holder}/links/{link}");
        let (status, text) = fx
            .json(Who::Token, "PATCH", &uri, json!({"kind": "blocked_by"}))
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn token_should_delete_a_blocked_by_link_to_a_locked_task() {
        let fx = Fixture::new();
        let locked = fx.locked_task().await;
        let (holder, link) = link_to(&fx, "blocked_by", &locked).await;
        let uri = format!("/api/tasks/{holder}/links/{link}");
        let (status, text) = fx.call(Who::Token, "DELETE", &uri, Body::Empty).await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn token_should_delete_a_related_link_to_a_locked_task() {
        let fx = Fixture::new();
        let locked = fx.locked_task().await;
        let (holder, link) = link_to(&fx, "related", &locked).await;
        let uri = format!("/api/tasks/{holder}/links/{link}");
        let (status, text) = fx.call(Who::Token, "DELETE", &uri, Body::Empty).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let (holder, _) = link_to(&fx, "related", &locked).await;
        let uri = format!("/api/boards/{}/tasks/bulk", fx.board);
        let body = json!({
            "task_ids": [holder],
            "action": "relations",
            "remove_links": [{"kind": "related", "target_id": locked}],
        });
        let (status, text) = fx.json(Who::Token, "POST", &uri, body).await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn token_should_be_refused_deleting_a_link_held_by_a_locked_task() {
        let fx = Fixture::new();
        let locked = fx.locked_task().await;
        let (holder, link) = link_to(&fx, "related", &locked).await;
        let uri = format!("/api/tasks/{locked}/links/{link}");
        let (status, text) = fx.call(Who::Token, "DELETE", &uri, Body::Empty).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert_eq!(parse(&text)["code"], "card_locked", "{text}");
        let uri = format!("/api/boards/{}/tasks/bulk", fx.board);
        let body = json!({
            "task_ids": [locked],
            "action": "relations",
            "remove_links": [{"kind": "related", "target_id": holder}],
        });
        let (status, text) = fx.json(Who::Token, "POST", &uri, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert_eq!(parse(&text)["code"], "card_locked", "{text}");
    }

    #[tokio::test]
    async fn token_should_be_refused_deleting_a_parent_or_child_link_to_a_locked_task() {
        let fx = Fixture::new();
        let locked = fx.locked_task().await;
        let (holder, link) = link_to(&fx, "child", &locked).await;
        let uri = format!("/api/tasks/{holder}/links/{link}");
        let (status, text) = fx.call(Who::Token, "DELETE", &uri, Body::Empty).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert_eq!(parse(&text)["code"], "card_locked", "{text}");
        let uri = format!("/api/boards/{}/tasks/bulk", fx.board);
        let body = json!({
            "task_ids": [holder],
            "action": "relations",
            "remove_links": [{"kind": "child", "target_id": locked}],
        });
        let (status, text) = fx.json(Who::Token, "POST", &uri, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert_eq!(parse(&text)["code"], "card_locked", "{text}");
    }

    #[tokio::test]
    async fn bulk_relations_should_link_blocked_by_a_locked_task() {
        let fx = Fixture::new();
        let locked = fx.locked_task().await;
        let other = fx.task(&fx.backlog, json!({})).await;
        let uri = format!("/api/boards/{}/tasks/bulk", fx.board);
        let body = json!({
            "task_ids": [other],
            "action": "relations",
            "add_links": [{"kind": "blocked_by", "target_id": locked}],
        });
        let (status, text) = fx.json(Who::Token, "POST", &uri, body).await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn bulk_relations_should_link_related_to_a_locked_task() {
        let fx = Fixture::new();
        let locked = fx.locked_task().await;
        let other = fx.task(&fx.backlog, json!({})).await;
        let uri = format!("/api/boards/{}/tasks/bulk", fx.board);
        let body = json!({
            "task_ids": [other],
            "action": "relations",
            "add_links": [{"kind": "related", "target_id": locked}],
        });
        let (status, text) = fx.json(Who::Token, "POST", &uri, body).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let uri = format!("/api/tasks/{other}/links");
        let (status, text) = fx.call(Who::Token, "GET", &uri, Body::Empty).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let stored = parse(&text)
            .as_array()
            .expect("links")
            .iter()
            .any(|link| link["kind"] == "related" && link["target_id"] == locked.as_str());
        assert!(stored, "{text}");
    }

    #[tokio::test]
    async fn bulk_relations_should_still_refuse_a_link_that_changes_the_locked_card() {
        let fx = Fixture::new();
        let locked = fx.locked_task().await;
        let uri = format!("/api/boards/{}/tasks/bulk", fx.board);
        for kind in ["blocks", "parent", "child"] {
            let other = fx.task(&fx.backlog, json!({})).await;
            let body = json!({
                "task_ids": [other],
                "action": "relations",
                "add_links": [{"kind": kind, "target_id": locked}],
            });
            let (status, text) = fx.json(Who::Token, "POST", &uri, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{kind}: {text}");
            assert_eq!(parse(&text)["code"], "card_locked", "{kind}: {text}");
        }
        let other = fx.task(&fx.backlog, json!({})).await;
        let body = json!({
            "task_ids": [locked],
            "action": "relations",
            "add_links": [{"kind": "related", "target_id": other}],
        });
        let (status, text) = fx.json(Who::Token, "POST", &uri, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert_eq!(parse(&text)["code"], "card_locked", "{text}");
    }

    #[tokio::test]
    async fn token_should_write_an_unlocked_task() {
        let fx = Fixture::new();
        let id = fx.task(&fx.backlog, json!({"labels": ["other"]})).await;
        let (status, text) = fx
            .json(
                Who::Token,
                "PATCH",
                &format!("/api/tasks/{id}"),
                json!({"name": "Renamed"}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn token_with_edit_locked_should_write_a_locked_card() {
        let fx = Fixture::new();
        let id = fx.locked_task().await;
        let (status, text) = fx
            .json(
                Who::Granted,
                "PATCH",
                &format!("/api/tasks/{id}"),
                json!({"name": "Renamed"}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let (status, text) = fx
            .json(
                Who::Granted,
                "POST",
                &format!("/api/tasks/{id}/move"),
                json!({"column_id": fx.ready, "position": 0}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let (status, text) = fx
            .json(
                Who::Granted,
                "POST",
                &format!("/api/tasks/{id}/comments"),
                json!({"body": "Agent note"}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn token_with_edit_locked_should_post_a_question_on_a_locked_card() {
        let fx = Fixture::new();
        let task = fx.locked_task().await;
        let uri = format!("/api/tasks/{task}/comments");
        let (status, text) = fx.json(Who::Granted, "POST", &uri, fx.question()).await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn admin_preset_token_should_still_be_refused_a_locked_card() {
        let fx = Fixture::new();
        let id = fx.locked_task().await;
        let writes = [
            (
                "PATCH",
                format!("/api/tasks/{id}"),
                json!({"name": "Renamed"}),
            ),
            (
                "POST",
                format!("/api/tasks/{id}/move"),
                json!({"column_id": fx.ready, "position": 0}),
            ),
            (
                "POST",
                format!("/api/tasks/{id}/comments"),
                json!({"body": "Agent note", "kind": DECISION_KIND}),
            ),
        ];
        for (method, uri, body) in writes {
            let (status, text) = fx.json(Who::Token, method, &uri, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}: {text}");
            assert_eq!(parse(&text)["code"], "card_locked", "{text}");
        }
    }

    #[tokio::test]
    async fn browser_session_should_write_a_locked_card() {
        let fx = Fixture::new();
        let id = fx.locked_task().await;
        let (status, text) = fx
            .json(
                Who::Session,
                "PATCH",
                &format!("/api/tasks/{id}"),
                json!({"name": "Renamed"}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let (status, text) = fx
            .json(
                Who::Session,
                "POST",
                &format!("/api/tasks/{id}/comments"),
                json!({"body": "Owner note"}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn token_should_post_a_question_when_the_newest_comment_is_the_owners() {
        let fx = Fixture::new();
        let task = fx.locked_task().await;
        let uri = format!("/api/tasks/{task}/comments");
        let (status, text) = fx
            .json(
                Who::Session,
                "POST",
                &uri,
                json!({"body": "Partial answer"}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let (status, text) = fx.json(Who::Token, "POST", &uri, fx.question()).await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn locked_card_should_accept_a_status_comment_from_any_agent() {
        let fx = Fixture::new();
        let task = fx.locked_task().await;
        let uri = format!("/api/tasks/{task}/comments");
        for body in [
            json!({"body": "Agent note"}),
            json!({"body": "Agent note", "kind": "agent"}),
            json!({"body": "Findings", "kind": "status"}),
        ] {
            let (status, text) = fx.json(Who::Token, "POST", &uri, body).await;
            assert_eq!(status, StatusCode::OK, "{text}");
        }
        let row = fx.db.task(&task).expect("read").expect("task");
        assert_eq!(row.comments.len(), 3);
        assert_eq!(row.labels, [NEEDS_HUMAN_LABEL]);
        assert_eq!(row.column_id, fx.backlog);
    }

    #[tokio::test]
    async fn locked_card_should_refuse_a_decision_note_without_decide_locked() {
        let fx = Fixture::new();
        let task = fx.locked_task().await;
        let uri = format!("/api/tasks/{task}/comments");

        // Refuse every spelling of the decision kind
        for kind in [DECISION_KIND, "Decision", " decision "] {
            let body = json!({"body": "Chip chose A", "kind": kind});
            let (status, text) = fx.json(Who::Token, "POST", &uri, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{kind}: {text}");
            assert_eq!(parse(&text)["code"], "card_locked", "{kind}: {text}");
            let message = parse(&text)["message"]
                .as_str()
                .expect("message")
                .to_string();
            assert!(
                message.contains(Permission::CommentsDecideLocked.name()),
                "{message}"
            );
        }

        // Nothing was stored and the card stays locked in its column
        let row = fx.db.task(&task).expect("read").expect("task");
        assert!(row.comments.is_empty());
        assert_eq!(row.labels, [NEEDS_HUMAN_LABEL]);
        assert_eq!(row.column_id, fx.backlog);
    }

    #[tokio::test]
    async fn locked_card_should_accept_a_decision_note_with_decide_locked() {
        let fx = Fixture::new();
        let task = fx.locked_task().await;
        let uri = format!("/api/tasks/{task}/comments");

        // Both holders of a deciding permission add the note
        let body = json!({"body": "Chip chose A", "kind": DECISION_KIND});
        let (status, text) = fx.json(Who::Decider, "POST", &uri, body.clone()).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let (status, text) = fx.json(Who::Granted, "POST", &uri, body).await;
        assert_eq!(status, StatusCode::OK, "{text}");

        // Both notes are stored and the card stays locked in its column
        let row = fx.db.task(&task).expect("read").expect("task");
        assert_eq!(row.comments.len(), 2);
        assert_eq!(row.comments[0].kind.as_deref(), Some(DECISION_KIND));
        assert_eq!(row.labels, [NEEDS_HUMAN_LABEL]);
        assert_eq!(row.column_id, fx.backlog);
    }

    #[tokio::test]
    async fn browser_session_should_add_a_decision_note_to_a_locked_card() {
        let fx = Fixture::new();
        let task = fx.locked_task().await;
        let uri = format!("/api/tasks/{task}/comments");
        let body = json!({"body": "Chip chose A", "kind": DECISION_KIND});
        let (status, text) = fx.json(Who::Session, "POST", &uri, body).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let row = fx.db.task(&task).expect("read").expect("task");
        assert_eq!(row.comments.len(), 1);
        assert_eq!(row.comments[0].kind.as_deref(), Some(DECISION_KIND));
    }

    #[tokio::test]
    async fn unlocked_card_should_accept_a_decision_note_without_decide_locked() {
        let fx = Fixture::new();
        let task = fx.task(&fx.backlog, json!({})).await;
        let uri = format!("/api/tasks/{task}/comments");
        let body = json!({"body": "Chose A", "kind": DECISION_KIND});
        let (status, text) = fx.json(Who::Token, "POST", &uri, body).await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn decide_locked_should_not_move_or_edit_a_locked_card() {
        let fx = Fixture::new();
        let task = fx.locked_task().await;

        // A rename and a move are the writes a decider must still be refused
        let writes = [
            (
                "PATCH",
                format!("/api/tasks/{task}"),
                json!({"name": "Renamed", "labels": []}),
            ),
            (
                "POST",
                format!("/api/tasks/{task}/move"),
                json!({"column_id": fx.ready, "position": 0}),
            ),
        ];
        for (method, uri, body) in writes {
            let (status, text) = fx.json(Who::Decider, method, &uri, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}: {text}");
            assert_eq!(
                parse(&text)["code"],
                "card_locked",
                "{method} {uri}: {text}"
            );
        }

        // The name, label and column are unchanged
        let row = fx.db.task(&task).expect("read").expect("task");
        assert_eq!(row.name, "Task");
        assert_eq!(row.labels, [NEEDS_HUMAN_LABEL]);
        assert_eq!(row.column_id, fx.backlog);
    }

    #[tokio::test]
    async fn token_should_be_refused_a_question_when_the_newest_comment_is_from_a_token() {
        let fx = Fixture::new();
        let task = fx.task(&fx.backlog, json!({})).await;
        let uri = format!("/api/tasks/{task}/comments");
        let (status, text) = fx
            .json(Who::Token, "POST", &uri, json!({"body": "Agent note"}))
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let (status, text) = fx
            .json(
                Who::Session,
                "PATCH",
                &format!("/api/tasks/{task}"),
                json!({"labels": ["needs:human"]}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let (status, text) = fx.json(Who::Token, "POST", &uri, fx.question()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert_eq!(parse(&text)["code"], "card_locked", "{text}");
    }

    #[tokio::test]
    async fn token_should_be_refused_a_question_when_the_newest_comment_is_from_bootstrap() {
        let fx = Fixture::new();
        let task = fx.task(&fx.backlog, json!({})).await;
        let uri = format!("/api/tasks/{task}/comments");
        let (status, text) = fx
            .json(
                Who::Bootstrap,
                "POST",
                &uri,
                json!({"body": "Bootstrap note"}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let stored = fx.db.task(&task).expect("read").expect("task");
        let newest = stored.comments.last().expect("comment");
        assert_eq!(newest.actor_kind, ActorKind::ApiToken);
        assert_eq!(newest.token_id, None);
        let (status, text) = fx
            .json(
                Who::Session,
                "PATCH",
                &format!("/api/tasks/{task}"),
                json!({"labels": ["needs:human"]}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let (status, text) = fx.json(Who::Token, "POST", &uri, fx.question()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert_eq!(parse(&text)["code"], "card_locked", "{text}");
    }

    fn ship_question(fx: &Fixture) -> CommentQuestion {
        CommentQuestion {
            text: "Ship it?".to_string(),
            choices: vec![
                QuestionChoice {
                    label: "Ship".to_string(),
                    column_id: Some(fx.stages["done"].clone()),
                },
                QuestionChoice {
                    label: "Review".to_string(),
                    column_id: Some(fx.stages["review"].clone()),
                },
            ],
            recommended: 2,
            why: "Because".to_string(),
            addressee: None,
            answer: None,
        }
    }

    fn post_owner_last_question(fx: &Fixture, task: &str, single_mode: bool) -> QuestionWrite {
        let new = NewComment {
            author: "agent",
            body: "Ship it?",
            actor_kind: ActorKind::ApiToken,
            credential_kind: WriterKind::Agent,
            token_name: Some("agent"),
            token_id: Some("token-1"),
            account_id: None,
            kind: Some("question"),
            proposal: None,
        };
        let actor = Actor {
            name: "api-token",
            token_name: Some("agent"),
            kind: ActorKind::ApiToken,
            parent_token: None,
            stamp: None,
        };
        let guard = QuestionGuard {
            fence: None,
            owner_last: true,
            single_mode,
        };
        fx.db
            .post_question(task, new, ship_question(fx), None, guard, actor)
            .expect("post")
    }

    #[tokio::test]
    async fn post_question_should_refuse_a_question_when_the_newest_comment_became_a_token_comment()
    {
        let fx = Fixture::new();
        let task = fx.task(&fx.backlog, json!({})).await;
        let uri = format!("/api/tasks/{task}/comments");
        for (who, body) in [(Who::Session, "Partial answer"), (Who::Token, "Agent note")] {
            let (status, text) = fx.json(who, "POST", &uri, json!({"body": body})).await;
            assert_eq!(status, StatusCode::OK, "{text}");
        }
        let before = fx.db.task(&task).expect("read").expect("task");
        let written = post_owner_last_question(&fx, &task, true);
        assert!(matches!(written, QuestionWrite::Locked), "{written:?}");
        let after = fx.db.task(&task).expect("read").expect("task");
        assert_eq!(after.comments.len(), before.comments.len());
        assert_eq!(after.history.len(), before.history.len());
    }

    #[tokio::test]
    async fn post_question_should_accept_a_question_when_the_newest_comment_is_the_owners() {
        let fx = Fixture::new();
        let task = fx.locked_task().await;
        let uri = format!("/api/tasks/{task}/comments");
        let (status, text) = fx
            .json(
                Who::Session,
                "POST",
                &uri,
                json!({"body": "Partial answer"}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let written = post_owner_last_question(&fx, &task, true);
        assert!(matches!(written, QuestionWrite::Done(_)), "{written:?}");
        let after = fx.db.task(&task).expect("read").expect("task");
        assert_eq!(after.comments.len(), 2);
        assert_eq!(after.column_id, fx.backlog);
    }

    fn add_session_comment(fx: &Fixture, task: &str, account: Option<&str>) {
        let new = NewComment {
            author: "someone",
            body: "Partial answer",
            actor_kind: ActorKind::User,
            credential_kind: WriterKind::Agent,
            token_name: None,
            token_id: None,
            account_id: account,
            kind: None,
            proposal: None,
        };
        let written = fx
            .db
            .add_comment(task, new, Actor::SYSTEM, None)
            .expect("comment");
        assert!(matches!(written, FencedWrite::Written(_)));
    }

    #[tokio::test]
    async fn post_question_should_refuse_a_question_when_the_newest_comment_is_a_members_in_multi_mode()
     {
        let fx = Fixture::new();
        let task = fx.locked_task().await;

        // A member's comment is not the owner's
        add_session_comment(&fx, &task, Some("member-id"));
        let written = post_owner_last_question(&fx, &task, false);
        assert!(matches!(written, QuestionWrite::Locked), "{written:?}");

        // A comment with no account is not the owner's in multi mode
        add_session_comment(&fx, &task, None);
        let written = post_owner_last_question(&fx, &task, false);
        assert!(matches!(written, QuestionWrite::Locked), "{written:?}");

        // A comment with no account is the owner's in single mode
        add_session_comment(&fx, &task, None);
        let written = post_owner_last_question(&fx, &task, true);
        assert!(matches!(written, QuestionWrite::Done(_)), "{written:?}");
    }

    #[tokio::test]
    async fn post_question_should_accept_a_question_when_the_newest_comment_is_the_owners_in_multi_mode()
     {
        let fx = Fixture::new();
        let task = fx.locked_task().await;
        add_session_comment(&fx, &task, Some(fx.owner.as_str()));
        let written = post_owner_last_question(&fx, &task, false);
        assert!(matches!(written, QuestionWrite::Done(_)), "{written:?}");
    }

    #[tokio::test]
    async fn labels_only_patch_removing_the_lock_should_be_refused_to_a_token() {
        let fx = Fixture::new();

        // Three locked cards, each with a patch that removes the lock
        let cases = [
            (fx.locked_task().await, json!({"labels": []})),
            (
                fx.task(&fx.ready, json!({"labels": ["needs:human", "keep"]}))
                    .await,
                json!({"labels_remove": ["needs:human"]}),
            ),
            (
                fx.task(&fx.backlog, json!({"labels": ["Needs:Human"]}))
                    .await,
                json!({"labels": []}),
            ),
        ];
        fx.require_sections(&fx.ready, &["Problem"]).await;

        // A token without edit_locked is refused and the labels stay
        for (id, patch) in cases {
            let before = fx.db.task(&id).expect("read").expect("task").labels;
            let (status, text) = fx
                .json(
                    Who::Token,
                    "PATCH",
                    &format!("/api/tasks/{id}"),
                    patch.clone(),
                )
                .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{patch}: {text}");
            assert_eq!(parse(&text)["code"], "card_locked", "{patch}");
            let after = fx.db.task(&id).expect("read").expect("task").labels;
            assert_eq!(after, before, "{patch}");
        }
    }

    #[tokio::test]
    async fn labels_only_patch_removing_the_lock_should_pass_with_edit_locked() {
        for who in [Who::Granted, Who::Session] {
            let fx = Fixture::new();

            // Three locked cards, each with a patch that removes the lock
            let cases = [
                (fx.locked_task().await, json!({"labels": []}), vec![]),
                (
                    fx.task(&fx.ready, json!({"labels": ["needs:human", "keep"]}))
                        .await,
                    json!({"labels_remove": ["needs:human"]}),
                    vec!["keep".to_string()],
                ),
                (
                    fx.task(&fx.backlog, json!({"labels": ["Needs:Human"]}))
                        .await,
                    json!({"labels": []}),
                    vec![],
                ),
            ];
            fx.require_sections(&fx.ready, &["Problem"]).await;

            // The credential that holds the lock grant removes the lock
            for (id, patch, expected) in cases {
                let (status, text) = fx
                    .json(who, "PATCH", &format!("/api/tasks/{id}"), patch.clone())
                    .await;
                assert_eq!(status, StatusCode::OK, "{who:?} {patch}: {text}");
                let after = fx.db.task(&id).expect("read").expect("task").labels;
                assert_eq!(after, expected, "{who:?} {patch}");
            }
        }
    }

    #[tokio::test]
    async fn token_should_reorder_a_locked_task_within_its_column() {
        let fx = Fixture::new();
        let id = fx.locked_task().await;
        let uri = format!("/api/tasks/{id}/move");
        let body = json!({"column_id": fx.backlog, "position": 0});
        let (status, text) = fx.json(Who::Token, "POST", &uri, body).await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn token_should_set_the_size_of_a_locked_task() {
        let fx = Fixture::new();
        let id = fx.locked_task().await;
        let uri = format!("/api/tasks/{id}");
        let (status, text) = fx.json(Who::Token, "PATCH", &uri, json!({"size": 3})).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let after = fx.db.task(&id).expect("read").expect("task");
        assert_eq!(after.labels, [NEEDS_HUMAN_LABEL]);
    }

    #[tokio::test]
    async fn token_should_set_only_the_colour_of_a_locked_task() {
        let fx = Fixture::new();
        let id = fx.locked_task().await;
        let color = fx
            .db
            .list_colors(&fx.board)
            .expect("colors")
            .into_iter()
            .find(|color| !color.is_default)
            .expect("a colour that is not the default");
        let uri = format!("/api/tasks/{id}");
        let (status, text) = fx
            .json(Who::Token, "PATCH", &uri, json!({"color_id": color.id}))
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let after = fx.db.task(&id).expect("read").expect("task");
        assert_eq!(after.color_id.as_deref(), Some(color.id.as_str()));
        assert_eq!(after.labels, [NEEDS_HUMAN_LABEL]);
    }

    #[tokio::test]
    async fn token_should_be_refused_a_locked_task_lane_change() {
        let fx = Fixture::new();
        let id = fx.locked_task().await;
        let before = fx.db.task(&id).expect("read").expect("task");
        let other = fx.db.create_swimlane(&fx.board, "Other").expect("lane");
        let uri = format!("/api/tasks/{id}/move");
        let body = json!({"column_id": fx.backlog, "swimlane_id": other, "position": 0});
        let (status, text) = fx.json(Who::Token, "POST", &uri, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert_eq!(parse(&text)["code"], "card_locked", "{text}");
        let after = fx.db.task(&id).expect("read").expect("task");
        assert_eq!(after.swimlane_id, before.swimlane_id);
    }

    #[tokio::test]
    async fn locked_refusal_should_name_the_permission() {
        let fx = Fixture::new();
        let id = fx.locked_task().await;
        let (status, text) = fx
            .json(
                Who::Token,
                "PATCH",
                &format!("/api/tasks/{id}"),
                json!({"name": "Renamed"}),
            )
            .await;
        assert_locked_refusal(status, &text);
    }

    #[tokio::test]
    async fn locked_lane_refusal_should_name_the_permission() {
        let fx = Fixture::new();
        let (status, text) = fx
            .create(
                Who::Session,
                &fx.backlog,
                json!({"labels": ["needs:human"], "swimlane_id": fx.lane}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
        let uri = format!("/api/swimlanes/{}", fx.lane);
        let (status, text) = fx.call(Who::Token, "DELETE", &uri, Body::Empty).await;
        assert_locked_refusal(status, &text);
    }

    #[tokio::test]
    async fn locked_board_refusal_should_name_the_permission() {
        let fx = Fixture::new();
        fx.locked_task().await;
        let uri = format!("/api/boards/{}", fx.board);
        let (status, text) = fx.call(Who::Token, "DELETE", &uri, Body::Empty).await;
        assert_locked_refusal(status, &text);
    }

    #[tokio::test]
    async fn token_should_be_refused_other_edits_to_a_locked_task() {
        let fx = Fixture::new();
        let id = fx.locked_task().await;
        let writes = [
            (
                "POST",
                format!("/api/tasks/{id}/move"),
                json!({"column_id": fx.ready, "position": 0}),
            ),
            (
                "PATCH",
                format!("/api/tasks/{id}"),
                json!({"name": "Renamed"}),
            ),
            (
                "PATCH",
                format!("/api/tasks/{id}"),
                json!({"size": 3, "name": "Renamed"}),
            ),
        ];
        for (method, uri, body) in writes {
            let (status, text) = fx.json(Who::Token, method, &uri, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}: {text}");
            assert_eq!(parse(&text)["code"], "card_locked", "{method} {uri}");
        }
    }

    #[tokio::test]
    async fn labels_add_or_unrelated_labels_remove_should_be_refused_to_a_token_on_a_locked_task() {
        let fx = Fixture::new();
        let cases = [
            json!({"labels_add": ["extra"]}),
            json!({"labels_remove": ["other"]}),
            json!({"labels_remove": ["needs:human"], "labels_add": ["needs:human"]}),
            json!({"labels_remove": ["needs:human"], "name": "Renamed"}),
        ];
        for patch in cases {
            let id = fx.locked_task().await;
            let (status, text) = fx
                .json(
                    Who::Token,
                    "PATCH",
                    &format!("/api/tasks/{id}"),
                    patch.clone(),
                )
                .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{patch}: {text}");
            assert_eq!(parse(&text)["code"], "card_locked", "{patch}");
        }
    }

    #[tokio::test]
    async fn mixed_or_still_locked_patch_should_be_refused_to_a_token() {
        let fx = Fixture::new();
        let cases = [
            json!({"labels": [], "name": "Renamed"}),
            json!({"labels": ["needs:human", "extra"]}),
        ];
        for patch in cases {
            let id = fx.locked_task().await;
            let (status, text) = fx
                .json(
                    Who::Token,
                    "PATCH",
                    &format!("/api/tasks/{id}"),
                    patch.clone(),
                )
                .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{patch}: {text}");
            assert_eq!(parse(&text)["code"], "card_locked", "{patch}");
        }
    }

    #[tokio::test]
    async fn locked_labels_should_come_from_the_board_rules() {
        let fx = Fixture::new();
        let rules = json!({"locked_labels": ["hold"]});
        assert_eq!(fx.put_rules(rules).await, StatusCode::OK);
        let plain = fx.locked_task().await;
        let held = fx.task(&fx.backlog, json!({"labels": ["hold"]})).await;
        let rename = json!({"name": "Renamed"});
        let (status, text) = fx
            .json(
                Who::Token,
                "PATCH",
                &format!("/api/tasks/{plain}"),
                rename.clone(),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let (status, text) = fx
            .json(Who::Token, "PATCH", &format!("/api/tasks/{held}"), rename)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
    }
}

mod stored {
    use super::*;

    #[tokio::test]
    async fn subtask_changes_should_hold_the_outcome_range_of_the_column() {
        let fx = Fixture::new();
        let id = fx.task(&fx.ready, json!({})).await;
        let subtasks = format!("/api/tasks/{id}/subtasks");
        let (status, text) = fx
            .json(Who::Session, "POST", &subtasks, json!({"name": "One"}))
            .await;
        assert!(status.is_success(), "{text}");
        let one = parse(&text)["id"].as_str().expect("subtask id").to_string();
        let rules = json!({"columns": {fx.ready.clone(): {"outcomes_min": 1, "outcomes_max": 1}}});
        assert_eq!(fx.put_rules(rules).await, StatusCode::OK);

        let (status, text) = fx
            .json(Who::Session, "POST", &subtasks, json!({"name": "Two"}))
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert!(text.contains("at most 1 outcomes"), "{text}");
        let (status, text) = fx
            .call(
                Who::Token,
                "DELETE",
                &format!("{subtasks}/{one}"),
                Body::Empty,
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert_eq!(parse(&text)["code"], "column_rule");
        assert!(text.contains("at least 1 outcomes"), "{text}");
    }

    #[tokio::test]
    async fn delete_all_subtasks_should_hold_the_outcome_minimum_of_the_column() {
        let fx = Fixture::new();
        let id = fx.task(&fx.ready, json!({})).await;
        let subtasks = format!("/api/tasks/{id}/subtasks");
        let (status, text) = fx
            .json(Who::Session, "POST", &subtasks, json!({"name": "One"}))
            .await;
        assert!(status.is_success(), "{text}");
        let rules = json!({"columns": {fx.ready.clone(): {"outcomes_min": 1}}});
        assert_eq!(fx.put_rules(rules).await, StatusCode::OK);

        let (status, text) = fx.call(Who::Token, "DELETE", &subtasks, Body::Empty).await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert_eq!(parse(&text)["code"], "column_rule");
    }

    #[tokio::test]
    async fn adding_from_a_template_should_hold_the_outcome_maximum_of_the_column() {
        let fx = Fixture::new();
        let source = fx.task(&fx.backlog, json!({})).await;
        let source_subtasks = format!("/api/tasks/{source}/subtasks");
        for name in ["One", "Two"] {
            let (status, text) = fx
                .json(
                    Who::Session,
                    "POST",
                    &source_subtasks,
                    json!({"name": name}),
                )
                .await;
            assert!(status.is_success(), "{text}");
        }
        let (status, text) = fx
            .json(
                Who::Session,
                "POST",
                &format!("{source_subtasks}/template"),
                json!({"name": "Pair"}),
            )
            .await;
        assert!(status.is_success(), "{text}");
        let template = parse(&text)["id"]
            .as_str()
            .expect("template id")
            .to_string();
        let target = fx.task(&fx.ready, json!({})).await;
        let rules = json!({"columns": {fx.ready.clone(): {"outcomes_max": 1}}});
        assert_eq!(fx.put_rules(rules).await, StatusCode::OK);

        let (status, text) = fx
            .json(
                Who::Session,
                "POST",
                &format!("/api/tasks/{target}/subtasks/from-template"),
                json!({"template_id": template}),
            )
            .await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert!(text.contains("at most 1 outcomes"), "{text}");
    }

    #[tokio::test]
    async fn convert_should_refuse_a_new_task_the_target_column_refuses() {
        let fx = Fixture::new();
        let id = fx.task(&fx.backlog, json!({})).await;
        let subtasks = format!("/api/tasks/{id}/subtasks");
        let (_, text) = fx
            .json(Who::Session, "POST", &subtasks, json!({"name": "One"}))
            .await;
        let one = parse(&text)["id"].as_str().expect("subtask id").to_string();
        fx.require_sections(&fx.ready, &["Done when"]).await;

        let (status, text) = fx
            .json(
                Who::Session,
                "POST",
                &format!("{subtasks}/{one}/convert"),
                json!({"column_id": fx.ready}),
            )
            .await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert!(text.contains("Done when"), "{text}");
    }

    #[tokio::test]
    async fn convert_should_keep_the_subtask_and_leave_no_task_when_the_parent_column_needs_it() {
        let fx = Fixture::new();
        let id = fx.task(&fx.ready, json!({})).await;
        let subtasks = format!("/api/tasks/{id}/subtasks");
        let (_, text) = fx
            .json(Who::Session, "POST", &subtasks, json!({"name": "One"}))
            .await;
        let one = parse(&text)["id"].as_str().expect("subtask id").to_string();
        let rules = json!({"columns": {fx.ready.clone(): {"outcomes_min": 1}}});
        assert_eq!(fx.put_rules(rules).await, StatusCode::OK);

        let (status, text) = fx
            .json(
                Who::Session,
                "POST",
                &format!("{subtasks}/{one}/convert"),
                json!({"column_id": fx.backlog}),
            )
            .await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert!(text.contains("at least 1 outcomes"), "{text}");
        let (_, text) = fx
            .call(
                Who::Session,
                "GET",
                &format!("/api/tasks?board_id={}", fx.board),
                Body::Empty,
            )
            .await;
        assert!(!text.contains("\"name\":\"One\""), "{text}");
        let (_, text) = fx
            .call(
                Who::Session,
                "GET",
                &format!("/api/tasks/{id}"),
                Body::Empty,
            )
            .await;
        assert_eq!(parse(&text)["subtasks"][0]["id"], one.as_str(), "{text}");
        let (status, text) = fx
            .call(
                Who::Session,
                "GET",
                &format!("/api/boards/{}/bin", fx.board),
                Body::Empty,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert!(!text.contains("\"name\":\"One\""), "{text}");
    }

    #[tokio::test]
    async fn convert_should_fill_the_field_defaults_of_the_board() {
        let fx = Fixture::new();
        let uri = format!("/api/boards/{}/fields", fx.board);
        let owner = json!({"key": "owner", "label": "Owner", "kind": "text", "default": "alice"});
        let (status, text) = fx.json(Who::Session, "POST", &uri, owner).await;
        assert!(status.is_success(), "{text}");
        let id = fx.task(&fx.backlog, json!({})).await;
        let subtasks = format!("/api/tasks/{id}/subtasks");
        let (_, text) = fx
            .json(Who::Session, "POST", &subtasks, json!({"name": "One"}))
            .await;
        let one = parse(&text)["id"].as_str().expect("subtask id").to_string();

        let (status, text) = fx
            .json(
                Who::Session,
                "POST",
                &format!("{subtasks}/{one}/convert"),
                json!({}),
            )
            .await;

        assert_eq!(status, StatusCode::CREATED, "{text}");
        assert_eq!(parse(&text)["fields"]["owner"], "alice", "{text}");
    }

    #[tokio::test]
    async fn deleting_a_field_should_drop_it_from_the_stored_rules() {
        let fx = Fixture::new();
        let uri = format!("/api/boards/{}/fields", fx.board);
        let field = json!({"key": "owner", "label": "Owner", "kind": "text"});
        let (status, text) = fx.json(Who::Session, "POST", &uri, field).await;
        assert!(status.is_success(), "{text}");
        let field_id = parse(&text)["id"].as_str().expect("field id").to_string();
        let rules = json!({
            "columns": {
                fx.ready.clone(): {"fields": ["owner"]},
                fx.backlog.clone(): {"sections": ["Done when"], "fields": ["owner"]},
            },
        });
        assert_eq!(fx.put_rules(rules).await, StatusCode::OK);

        let (status, text) = fx
            .call(
                Who::Session,
                "DELETE",
                &format!("/api/fields/{field_id}"),
                Body::Empty,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let (_, text) = fx
            .call(Who::Session, "GET", &fx.rules_uri(), Body::Empty)
            .await;
        assert_eq!(
            parse(&text)["columns"],
            json!({fx.backlog.clone(): {
                "sections": ["Done when"],
                "outcomes_min": null,
                "outcomes_max": null,
                "outcomes_locked": false,
                "fields": [],
                "forbidden_fields": [],
            }})
        );
    }

    #[tokio::test]
    async fn cross_board_move_should_judge_the_fields_the_task_keeps() {
        let fx = Fixture::new();
        let field = |kind: &str| json!({"key": "owner", "label": "Owner", "kind": kind});
        let uri = format!("/api/boards/{}/fields", fx.board);
        let (status, text) = fx.json(Who::Session, "POST", &uri, field("text")).await;
        assert!(status.is_success(), "{text}");
        let (status, text) = fx
            .json(
                Who::Session,
                "POST",
                "/api/boards",
                json!({"name": "Target"}),
            )
            .await;
        assert!(status.is_success(), "{text}");
        let target = parse(&text)["id"].as_str().expect("board id").to_string();
        let uri = format!("/api/boards/{target}/fields");
        let (status, text) = fx.json(Who::Session, "POST", &uri, field("number")).await;
        assert!(status.is_success(), "{text}");
        let (_, text) = fx
            .call(
                Who::Session,
                "GET",
                &format!("/api/boards/{target}/columns"),
                Body::Empty,
            )
            .await;
        let column = parse(&text)[0]["id"]
            .as_str()
            .expect("column id")
            .to_string();
        let rules = json!({"columns": {column.clone(): {"fields": ["owner"]}}});
        let uri = format!("/api/boards/{target}/rules");
        let (status, text) = fx.json(Who::Session, "PUT", &uri, rules).await;
        assert_eq!(status, StatusCode::OK, "{text}");

        let id = fx
            .task(&fx.backlog, json!({"fields": {"owner": "someone"}}))
            .await;
        let body = json!({"column_id": column, "position": 0});
        let (status, text) = fx
            .json(Who::Session, "POST", &format!("/api/tasks/{id}/move"), body)
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert!(text.contains("owner"), "{text}");
    }

    #[tokio::test]
    async fn archive_import_should_drop_the_stored_rules() {
        let fx = Fixture::new();
        let rules = json!({"locked_labels": ["hold"]});
        assert_eq!(fx.put_rules(rules).await, StatusCode::OK);
        let uri = format!("/api/boards/{}/archive", fx.board);
        let (status, archive) = fx.call_bytes(Who::Session, "GET", &uri, Body::Empty).await;
        assert_eq!(status, StatusCode::OK);
        let (status, bytes) = fx
            .call_bytes(
                Who::Session,
                "POST",
                "/api/boards/import",
                Body::Raw(archive),
            )
            .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&bytes)
        );
        let imported = parse(&String::from_utf8_lossy(&bytes))["id"]
            .as_str()
            .expect("board id")
            .to_string();
        let uri = format!("/api/boards/{imported}/rules");
        let (status, text) = fx.call(Who::Session, "GET", &uri, Body::Empty).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(parse(&text)["locked_labels"], json!(["needs:human"]));
    }
}

mod label_case {
    use super::*;

    #[tokio::test]
    async fn locking_should_ignore_the_case_of_the_label() {
        let fx = Fixture::new();
        for label in ["Needs:Human", "NEEDS:HUMAN", " needs:human "] {
            let id = fx.task(&fx.backlog, json!({"labels": [label]})).await;
            let (status, text) = fx
                .json(
                    Who::Token,
                    "PATCH",
                    &format!("/api/tasks/{id}"),
                    json!({"name": "Renamed"}),
                )
                .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{label}: {text}");
            assert_eq!(parse(&text)["code"], "card_locked", "{label}");
        }
    }

    #[tokio::test]
    async fn custom_locked_label_should_match_a_card_label_ignoring_case() {
        let fx = Fixture::new();
        assert_eq!(
            fx.put_rules(json!({"locked_labels": ["Hold"]})).await,
            StatusCode::OK
        );
        let id = fx.task(&fx.backlog, json!({"labels": ["hold"]})).await;
        let (status, text) = fx
            .json(
                Who::Token,
                "PATCH",
                &format!("/api/tasks/{id}"),
                json!({"name": "Renamed"}),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
    }
}

mod outcomes_lock {
    use super::*;

    async fn locked_card(fx: &Fixture) -> (String, String) {
        let id = fx.task(&fx.ready, json!({})).await;
        let (status, text) = fx
            .json(
                Who::Session,
                "POST",
                &format!("/api/tasks/{id}/subtasks"),
                json!({"name": "One"}),
            )
            .await;
        assert!(status.is_success(), "{text}");
        let sub = parse(&text)["id"].as_str().expect("subtask id").to_string();
        let rules = json!({"columns": {fx.ready.clone(): {"outcomes_locked": true}}});
        assert_eq!(fx.put_rules(rules).await, StatusCode::OK);
        (id, sub)
    }

    #[tokio::test]
    async fn outcomes_lock_should_refuse_subtask_edits_without_the_permission() {
        let fx = Fixture::new();
        let (id, sub) = locked_card(&fx).await;
        let subtasks = format!("/api/tasks/{id}/subtasks");
        for (method, uri, body) in [
            ("POST", subtasks.clone(), Body::Json(json!({"name": "Two"}))),
            (
                "PATCH",
                format!("{subtasks}/{sub}"),
                Body::Json(json!({"name": "Renamed"})),
            ),
            (
                "PUT",
                format!("{subtasks}/order"),
                Body::Json(json!({"order": [sub.clone()]})),
            ),
            ("DELETE", format!("{subtasks}/{sub}"), Body::Empty),
            ("DELETE", subtasks.clone(), Body::Empty),
            (
                "POST",
                format!("{subtasks}/from-template"),
                Body::Json(json!({"template_id": "none"})),
            ),
            (
                "POST",
                format!("{subtasks}/{sub}/convert"),
                Body::Json(json!({})),
            ),
        ] {
            let (status, text) = fx.call(Who::Lead, method, &uri, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}: {text}");
            let body = parse(&text);
            assert_eq!(body["permission"], "outcomes.edit_locked", "{text}");
            let message = body["message"].as_str().expect("message");
            assert!(message.contains("\"Ready\""), "{message}");
        }
        let (status, text) = fx
            .json(
                Who::Lead,
                "POST",
                &format!("/api/boards/{}/tasks/bulk", fx.board),
                json!({"action": "subtasks", "task_ids": [id.clone()], "add_subtasks": ["Two"]}),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        let (_, text) = fx
            .call(
                Who::Session,
                "GET",
                &format!("/api/tasks/{id}"),
                Body::Empty,
            )
            .await;
        assert_eq!(parse(&text)["subtasks"].as_array().map(Vec::len), Some(1));
    }

    #[tokio::test]
    async fn outcomes_lock_should_let_the_owner_and_an_admin_token_edit() {
        let fx = Fixture::new();
        let (id, sub) = locked_card(&fx).await;
        let subtasks = format!("/api/tasks/{id}/subtasks");
        for who in [Who::Session, Who::Token] {
            let (status, text) = fx
                .json(
                    who,
                    "PATCH",
                    &format!("{subtasks}/{sub}"),
                    json!({"name": "Renamed"}),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{who:?}: {text}");
            let (status, text) = fx
                .json(who, "POST", &subtasks, json!({"name": "Extra"}))
                .await;
            assert_eq!(status, StatusCode::OK, "{who:?}: {text}");
            let (status, text) = fx
                .json(
                    who,
                    "POST",
                    &format!("{subtasks}/from-template"),
                    json!({"template_id": "none"}),
                )
                .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{who:?}: {text}");
        }
    }

    #[tokio::test]
    async fn outcomes_lock_should_allow_ticks_and_default_off() {
        let fx = Fixture::new();
        let open = fx.task(&fx.ready, json!({})).await;
        let uri = format!("/api/tasks/{open}/subtasks");
        let (status, text) = fx
            .json(Who::Lead, "POST", &uri, json!({"name": "Free"}))
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");

        let (id, sub) = locked_card(&fx).await;
        let (status, text) = fx
            .json(
                Who::Lead,
                "PATCH",
                &format!("/api/tasks/{id}/subtasks/{sub}"),
                json!({"done": true}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(parse(&text)["done"], true, "{text}");
        let other = fx.task(&fx.backlog, json!({})).await;
        let (status, text) = fx
            .json(
                Who::Lead,
                "POST",
                &format!("/api/tasks/{other}/subtasks"),
                json!({"name": "Elsewhere"}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn outcomes_lock_should_leave_subtask_due_date_open() {
        // Lock the outcomes of a card that holds a subtask
        let fx = Fixture::new();
        let (id, sub) = locked_card(&fx).await;

        // Set the subtask due date through the API
        let uri = format!("/api/tasks/{id}/subtasks/{sub}");
        let (status, text) = fx
            .json(
                Who::Lead,
                "PATCH",
                &uri,
                json!({"due_at": "2030-01-01T10:00:00Z"}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");

        // Read the card back and check the date stuck
        let (_, text) = fx
            .call(
                Who::Session,
                "GET",
                &format!("/api/tasks/{id}"),
                Body::Empty,
            )
            .await;
        let due = parse(&text)["subtasks"][0]["due_at"]
            .as_str()
            .expect("due date")
            .to_string();
        assert!(due.starts_with("2030-01-01T10:00:00"), "{due}");
    }

    #[tokio::test]
    async fn outcomes_lock_should_save_per_column_and_be_served_with_the_rules() {
        let fx = Fixture::new();
        let _ = locked_card(&fx).await;
        let (_, text) = fx
            .call(Who::Lead, "GET", &fx.rules_uri(), Body::Empty)
            .await;
        assert_eq!(parse(&text)["columns"][&fx.ready]["outcomes_locked"], true);
        let uri = format!("/b/{}/settings/rules", fx.board);
        let (_, page) = fx.call(Who::Session, "GET", &uri, Body::Empty).await;
        assert!(page.contains("br-outcomes-locked\" checked"), "{page}");
    }

    #[tokio::test]
    async fn outcomes_locked_hint_should_wrap_the_permission_in_code() {
        let fx = Fixture::new();
        let uri = format!("/b/{}/settings/rules", fx.board);
        let (status, page) = fx.call(Who::Session, "GET", &uri, Body::Empty).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        assert!(page.contains("<code>outcomes.edit_locked</code>"), "{page}");
    }
}

mod label_moves {
    use super::*;

    async fn move_task(fx: &Fixture, who: Who, task: &str, column: &str) {
        let uri = format!("/api/tasks/{task}/move");
        let (status, text) = fx
            .json(who, "POST", &uri, json!({"column_id": column}))
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    fn labels_of(fx: &Fixture, task: &str) -> Vec<String> {
        fx.db.task(task).expect("read").expect("task").labels
    }

    #[tokio::test]
    async fn move_into_done_should_strip_needs_labels() {
        let fx = Fixture::new();
        let rules = json!({"label_moves": [{"into_done": true, "strip": ["needs:*"]}]});
        assert_eq!(fx.put_rules(rules).await, StatusCode::OK);
        let task = fx
            .task(
                &fx.stages["verify"],
                json!({"labels": ["Needs:Lead", "bug"]}),
            )
            .await;
        move_task(&fx, Who::Token, &task, &fx.stages["done"]).await;
        let row = fx.db.task(&task).expect("read").expect("task");
        assert_eq!(row.labels, vec!["bug".to_string()]);
        let event = row.history.last().expect("event");
        assert_eq!(event.kind, HistoryKind::LabelsUpdated);
        assert_eq!(event.from.as_deref(), Some("Needs:Lead, bug"));
        assert_eq!(event.to.as_deref(), Some("bug"));
        assert_eq!(event.actor, API_TOKEN_ACTOR);
    }

    #[tokio::test]
    async fn move_out_of_a_listed_column_should_strip_prefix_labels() {
        let fx = Fixture::new();
        let blocked = &fx.stages["blocked"];
        let rule = json!({"from": [blocked], "strip": ["needs:*"]});
        assert_eq!(
            fx.put_rules(json!({"label_moves": [rule]})).await,
            StatusCode::OK
        );
        for who in [Who::Session, Who::Token] {
            let task = fx
                .task(blocked, json!({"labels": ["needs:planner", "keep"]}))
                .await;
            move_task(&fx, who, &task, &fx.ready).await;
            assert_eq!(labels_of(&fx, &task), vec!["keep".to_string()]);
        }
    }

    #[tokio::test]
    async fn owner_move_out_of_blocked_should_clear_needs_human_under_a_label_move_rule() {
        let fx = Fixture::new();
        let blocked = &fx.stages["blocked"];
        let rule = json!({"from": [blocked], "strip": ["needs:*"]});
        assert_eq!(
            fx.put_rules(json!({"label_moves": [rule]})).await,
            StatusCode::OK
        );
        let held = vec!["needs:human".to_string(), "keep".to_string()];
        let refused = fx.task(blocked, json!({"labels": held})).await;

        // A token is refused the move and the card keeps its labels
        let uri = format!("/api/tasks/{refused}/move");
        let (status, text) = fx
            .json(
                Who::Token,
                "POST",
                &uri,
                json!({"column_id": fx.ready, "position": 0}),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert_eq!(parse(&text)["code"], "card_locked", "{text}");
        let row = fx.db.task(&refused).expect("read").expect("task");
        assert_eq!(row.column_id, *blocked);
        assert_eq!(row.labels, held);

        // The owner browser move strips the needs label
        move_task(&fx, Who::Session, &refused, &fx.ready).await;
        assert_eq!(labels_of(&fx, &refused), vec!["keep".to_string()]);
    }

    #[tokio::test]
    async fn move_should_leave_labels_without_a_matching_rule() {
        let fx = Fixture::new();
        let rule = json!({"from": [fx.stages["blocked"]], "strip": ["needs:*"]});
        assert_eq!(
            fx.put_rules(json!({"label_moves": [rule]})).await,
            StatusCode::OK
        );
        let held = vec!["needs:planner".to_string(), "keep".to_string()];
        let task = fx.task(&fx.backlog, json!({"labels": held})).await;
        let before = fx
            .db
            .task(&task)
            .expect("read")
            .expect("task")
            .history
            .len();
        move_task(&fx, Who::Token, &task, &fx.ready).await;
        move_task(&fx, Who::Token, &task, &fx.ready).await;
        let row = fx.db.task(&task).expect("read").expect("task");
        assert_eq!(row.labels, held);
        assert!(
            row.history
                .iter()
                .skip(before)
                .all(|event| event.kind != HistoryKind::LabelsUpdated)
        );
    }

    #[tokio::test]
    async fn move_within_a_column_should_leave_labels_under_a_matching_rule() {
        let fx = Fixture::new();
        let rule = json!({"from": [fx.ready], "strip": ["needs:*"]});
        assert_eq!(
            fx.put_rules(json!({"label_moves": [rule]})).await,
            StatusCode::OK
        );
        let held = vec!["needs:planner".to_string()];
        let task = fx.task(&fx.ready, json!({"labels": held})).await;
        move_task(&fx, Who::Token, &task, &fx.ready).await;
        assert_eq!(labels_of(&fx, &task), held);
    }

    #[tokio::test]
    async fn move_to_another_board_should_use_only_the_destination_rules() {
        let fx = Fixture::new();
        let rule = json!({"from": [fx.ready], "strip": ["x"]});
        assert_eq!(
            fx.put_rules(json!({"label_moves": [rule]})).await,
            StatusCode::OK
        );
        let other = fx.db.create_board(&fx.owner, "Other").expect("board");
        let column = fx
            .db
            .create_column(&other, TEST_READY_COLUMN, None)
            .expect("column");
        let mut config = serde_json::Map::new();
        let stored = json!({"label_moves": [{"strip": ["y"]}]});
        config.insert("column_rules".to_string(), stored);
        fx.db.set_board_config(&other, &config).expect("config");
        let task = fx.task(&fx.ready, json!({"labels": ["x", "y"]})).await;
        fx.db.move_task(&task, &column, None, 0.0).expect("move");
        assert_eq!(labels_of(&fx, &task), vec!["x".to_string()]);
    }

    #[tokio::test]
    async fn question_should_keep_the_label_it_adds_when_a_rule_strips_the_source_column() {
        let fx = Fixture::new();
        let rule = json!({"from": [fx.ready], "strip": ["needs:*"]});
        assert_eq!(
            fx.put_rules(json!({"label_moves": [rule]})).await,
            StatusCode::OK
        );
        let task = fx.task(&fx.ready, json!({})).await;
        let uri = format!("/api/tasks/{task}/comments");
        let (status, text) = fx.json(Who::Token, "POST", &uri, fx.question()).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let row = fx.db.task(&task).expect("read").expect("task");
        assert_eq!(row.column_id, fx.stages["blocked"]);
        assert_eq!(row.labels, vec!["needs:human".to_string()]);
    }
}

mod forbidden {
    use super::*;
    use crate::models::LinkKind;

    async fn add_field(fx: &Fixture, key: &str, default: Option<&str>) -> String {
        let mut field = json!({"key": key, "label": key, "kind": "text"});
        if let Some(default) = default {
            field["default"] = json!(default);
        }
        let uri = format!("/api/boards/{}/fields", fx.board);
        let (status, text) = fx.json(Who::Session, "POST", &uri, field).await;
        assert!(status.is_success(), "{text}");
        parse(&text)["id"].as_str().expect("field id").to_string()
    }

    async fn forbid_on_ready(fx: &Fixture, key: &str) {
        let rules = json!({"columns": {fx.ready.clone(): {"forbidden_fields": [key]}}});
        assert_eq!(fx.put_rules(rules).await, StatusCode::OK);
    }

    fn assert_refused(status: StatusCode, text: &str, key: &str) {
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert!(text.contains(key), "{text}");
    }

    #[tokio::test]
    async fn forbidden_fields_should_be_validated_and_dropped_with_the_field() {
        let fx = Fixture::new();
        let field_id = add_field(&fx, "action", None).await;

        // Refuses an unknown key and a key that is both required and forbidden
        let ghost = json!({"columns": {fx.ready.clone(): {"forbidden_fields": ["ghost"]}}});
        assert_eq!(fx.put_rules(ghost).await, StatusCode::BAD_REQUEST);
        let both = json!({"columns": {
            fx.ready.clone(): {"fields": ["action"], "forbidden_fields": ["action"]},
        }});
        assert_eq!(fx.put_rules(both).await, StatusCode::BAD_REQUEST);

        // Stores the cleaned list
        let rules = json!({"columns": {
            fx.ready.clone(): {"forbidden_fields": [" action ", "action"]},
            fx.backlog.clone(): {"sections": ["Done when"], "forbidden_fields": ["action"]},
        }});
        assert_eq!(fx.put_rules(rules).await, StatusCode::OK);
        let (_, text) = fx
            .call(Who::Session, "GET", &fx.rules_uri(), Body::Empty)
            .await;
        assert_eq!(
            parse(&text)["columns"][&fx.ready]["forbidden_fields"],
            json!(["action"])
        );

        // Drops the key and the emptied rule with the deleted field
        let (status, text) = fx
            .call(
                Who::Session,
                "DELETE",
                &format!("/api/fields/{field_id}"),
                Body::Empty,
            )
            .await;

        assert_eq!(status, StatusCode::OK, "{text}");
        let (_, text) = fx
            .call(Who::Session, "GET", &fx.rules_uri(), Body::Empty)
            .await;
        assert_eq!(
            parse(&text)["columns"],
            json!({fx.backlog.clone(): {
                "sections": ["Done when"],
                "outcomes_min": null,
                "outcomes_max": null,
                "outcomes_locked": false,
                "fields": [],
                "forbidden_fields": [],
            }})
        );
    }

    #[tokio::test]
    async fn rules_tab_should_tick_only_the_forbidden_field_of_a_column() {
        let fx = Fixture::new();
        add_field(&fx, "action", None).await;
        forbid_on_ready(&fx, "action").await;

        let uri = format!("/b/{}/settings/rules", fx.board);
        let (status, text) = fx.call(Who::Session, "GET", &uri, Body::Empty).await;

        assert_eq!(status, StatusCode::OK, "{text}");
        let marker = format!("data-column-id=\"{}\"", fx.ready);
        let from = text.find(&marker).expect("ready fieldset");
        let rest = &text[from..];
        let ready = &rest[..rest.find("</fieldset>").expect("end of fieldset")];
        assert!(
            ready.contains("class=\"br-forbidden-field\" value=\"action\" checked>"),
            "{ready}"
        );
        assert!(
            ready.contains("class=\"br-field\" value=\"action\">"),
            "{ready}"
        );
    }

    #[tokio::test]
    async fn ready_entry_should_refuse_a_task_with_a_forbidden_field() {
        let fx = Fixture::new();
        add_field(&fx, "action", None).await;
        forbid_on_ready(&fx, "action").await;
        let held = json!({"fields": {"action": "decision"}});

        // Refuses a create with the value and still takes it in Backlog
        for who in [Who::Session, Who::Token] {
            let (status, text) = fx.create(who, &fx.ready, held.clone()).await;
            assert_refused(status, &text, "action");
        }
        let (status, text) = fx.create(Who::Token, &fx.ready, held.clone()).await;
        assert_eq!(parse(&text)["code"], "column_rule", "{status}: {text}");
        let (status, text) = fx.create(Who::Token, &fx.backlog, held.clone()).await;
        assert_eq!(status, StatusCode::CREATED, "{text}");

        // Refuses a move of a task that holds the value and takes one that does not
        let id = fx.task(&fx.backlog, held).await;
        let uri = format!("/api/tasks/{id}/move");
        let to_ready = json!({"column_id": fx.ready, "position": 0});
        for who in [Who::Session, Who::Token] {
            let (status, text) = fx.json(who, "POST", &uri, to_ready.clone()).await;
            assert_refused(status, &text, "action");
        }
        let clean = fx.task(&fx.backlog, json!({})).await;
        let uri = format!("/api/tasks/{clean}/move");
        let (status, text) = fx.json(Who::Token, "POST", &uri, to_ready).await;
        assert_eq!(status, StatusCode::OK, "{text}");

        // Refuses a create whose value comes from the field default
        add_field(&fx, "mode", Some("manual")).await;
        forbid_on_ready(&fx, "mode").await;
        let (status, text) = fx.create(Who::Token, &fx.ready, json!({})).await;
        assert_refused(status, &text, "mode");
        let (status, text) = fx.create(Who::Token, &fx.backlog, json!({})).await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
    }

    #[tokio::test]
    async fn forbidden_field_should_refuse_ready_on_bulk_restore_convert_and_answer() {
        let fx = Fixture::new();
        add_field(&fx, "action", Some("decision")).await;
        forbid_on_ready(&fx, "action").await;

        // Refuses a bulk move
        let bulk = fx.task(&fx.backlog, json!({})).await;
        let uri = format!("/api/boards/{}/tasks/bulk", fx.board);
        let body = json!({"task_ids": [bulk], "action": "move", "column_id": fx.ready});
        let (status, text) = fx.json(Who::Session, "POST", &uri, body).await;
        assert_refused(status, &text, "action");

        // Refuses a subtask conversion
        let parent = fx.task(&fx.backlog, json!({})).await;
        let subtasks = format!("/api/tasks/{parent}/subtasks");
        let (_, text) = fx
            .json(Who::Session, "POST", &subtasks, json!({"name": "One"}))
            .await;
        let one = parse(&text)["id"].as_str().expect("subtask id").to_string();
        let (status, text) = fx
            .json(
                Who::Session,
                "POST",
                &format!("{subtasks}/{one}/convert"),
                json!({"column_id": fx.ready}),
            )
            .await;
        assert_refused(status, &text, "action");

        // Refuses an answer whose choice names Ready
        let asked = fx.task(&fx.backlog, json!({})).await;
        let question = json!({"question": {
            "text": "Start it?",
            "choices": [
                {"label": "Start", "column_id": fx.ready},
                {"label": "Finish", "column_id": fx.stages["done"]},
            ],
            "recommended": 1,
            "why": "Because",
        }});
        let uri = format!("/api/tasks/{asked}/comments");
        let (status, text) = fx.json(Who::Token, "POST", &uri, question).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let comment = parse(&text)["id"].as_str().expect("id").to_string();
        let uri = format!("/api/tasks/{asked}/comments/{comment}/answer");
        let start = json!({"choice": 1, "quote": "start it"});
        let (status, text) = fx.json(Who::Session, "POST", &uri, start).await;
        assert_refused(status, &text, "action");

        // Refuses a restore that falls back to Ready once Backlog is gone
        let binned = fx.task(&fx.backlog, json!({})).await;
        for id in [&bulk, &parent, &binned] {
            let (status, text) = fx
                .call(
                    Who::Session,
                    "DELETE",
                    &format!("/api/tasks/{id}"),
                    Body::Empty,
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{text}");
        }
        let (status, text) = fx
            .call(
                Who::Session,
                "DELETE",
                &format!("/api/columns/{}", fx.backlog),
                Body::Empty,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let (status, text) = fx
            .call(
                Who::Session,
                "POST",
                &format!("/api/bin/{binned}/restore"),
                Body::Empty,
            )
            .await;
        assert_refused(status, &text, "action");
    }

    #[tokio::test]
    async fn forbidden_field_edit_should_refuse_a_task_already_in_ready() {
        let fx = Fixture::new();
        add_field(&fx, "action", None).await;
        let held = fx
            .task(&fx.ready, json!({"fields": {"action": "decision"}}))
            .await;
        let clean = fx.task(&fx.ready, json!({})).await;
        forbid_on_ready(&fx, "action").await;

        // Refuses an edit that sets the field on a task that lacked it
        for who in [Who::Session, Who::Token] {
            let (status, text) = fx
                .json(
                    who,
                    "PATCH",
                    &format!("/api/tasks/{clean}"),
                    json!({"fields": {"action": "decision"}}),
                )
                .await;
            assert_refused(status, &text, "action");
        }

        // Allows edits to a task that already held the value
        let uri = format!("/api/tasks/{held}");
        let (status, text) = fx
            .json(Who::Token, "PATCH", &uri, json!({"name": "Renamed"}))
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let (status, text) = fx
            .json(
                Who::Token,
                "PATCH",
                &uri,
                json!({"fields": {"action": "another"}}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn waiting_task_with_a_forbidden_field_should_stay_in_waiting_when_its_blocker_clears() {
        let fx = Fixture::new();

        // Sets up a Waiting column with one holder that has the field and one that has not
        add_field(&fx, "action", None).await;
        let waiting = fx.db.create_column(&fx.board, "Hold", None).expect("hold");
        let patch = ColumnPatch {
            stage: Some(Some(ColumnStage::Waiting)),
            ..ColumnPatch::default()
        };
        fx.db.update_column(&waiting, &patch).expect("stage");
        let held = fx
            .task(&waiting, json!({"fields": {"action": "decision"}}))
            .await;
        let clean = fx.task(&waiting, json!({})).await;
        forbid_on_ready(&fx, "action").await;
        let blocker = fx.task(&fx.stages["progress"], json!({})).await;
        for holder in [&held, &clean] {
            fx.db
                .add_task_link(
                    holder,
                    LinkKind::BlockedBy,
                    &blocker,
                    None,
                    Actor::SYSTEM,
                    None,
                )
                .expect("link");
        }

        // Promotes only the holder without the field once the blocker is Done
        fx.db
            .move_task(&blocker, &fx.stages["done"], None, 0.0)
            .expect("finish");

        let column_of = |id: &str| fx.db.task(id).expect("read").expect("task").column_id;
        assert_eq!(column_of(&held), waiting);
        assert_eq!(column_of(&clean), fx.ready);
    }
}
