use std::collections::BTreeSet;

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{
    Reply, TEST_DOING_COLUMN, TEST_TODO_COLUMN, call, call_form, drop_seeded_roles, held_disk,
};
use super::{grant_preset, history_actor, router};
use crate::AppState;
use crate::auth::new_api_token_record;
use crate::db::support::{with_disk, with_limits};
use crate::db::{
    ChildTokenRefusal, Db, MAX_AGENT_ROLES_PER_ACCOUNT, MAX_API_TOKENS_PER_ACCOUNT,
    RoleTokenRefusal, TokenEdit, stamp_schema_version,
};
use crate::models::{
    AccountId, AgentRoleRow, ApiTokenRecord, AuthScope, BoardAccess, BoardRole, HistoryKind, Hours,
    RoleStamp,
};
use crate::permissions::{Permission, Preset, STANDARD_ROLES, StandardKey};

/// Two accounts, each with a browser session, a read token and a board.
struct Fixture {
    _dir: tempfile::TempDir,
    app: axum::Router,
    db: Db,
    alice: AccountId,
    bob: AccountId,
    cookies: [String; 2],
    tokens: [String; 2],
    boards: [String; 2],
}

const ALICE: usize = 0;
const BOB: usize = 1;

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("agent-roles.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let alice = db.create_user("alice").expect("alice");
        let bob = db.create_user("bob").expect("bob");
        drop_seeded_roles(&db, &alice);
        drop_seeded_roles(&db, &bob);
        let cookie = |account: &AccountId| {
            format!(
                "session={}",
                db.create_session(account, "").expect("session")
            )
        };
        let token = |account: &AccountId, scope| {
            let (record, raw) = new_api_token_record(account, "agent", scope, None);
            db.create_api_token(&record).expect("token");
            raw
        };
        let cookies = [cookie(&alice), cookie(&bob)];
        let tokens = [
            token(&alice, AuthScope::Admin),
            token(&bob, AuthScope::Read),
        ];
        let boards = [
            db.create_board(&alice, "Alice").expect("board"),
            db.create_board(&bob, "Bob").expect("board"),
        ];
        let app = router(with_limits(
            with_disk(
                AppState::new(db.clone(), None, passkey_mode()),
                held_disk(&db),
            ),
            unthrottled_limits(),
        ));
        Self {
            _dir: dir,
            app,
            db,
            alice,
            bob,
            cookies,
            tokens,
            boards,
        }
    }

    fn reopen_at(self, version: u64) -> Self {
        // Close the fixture so the file can be reopened raw
        let Fixture {
            _dir,
            app,
            db,
            alice,
            bob,
            cookies,
            tokens,
            boards,
        } = self;
        drop(app);
        drop(db);

        // Stamp the file at the given version so the upgrade runs on open
        let file = _dir.path().join("agent-roles.redb");
        let path = file.to_str().expect("utf8 path");
        stamp_schema_version(path, version);

        // Reopen the file and rebuild the app over the upgraded database
        let db = Db::connect(path).expect("reopen");
        let app = router(with_limits(
            with_disk(
                AppState::new(db.clone(), None, passkey_mode()),
                held_disk(&db),
            ),
            unthrottled_limits(),
        ));
        Self {
            _dir,
            app,
            db,
            alice,
            bob,
            cookies,
            tokens,
            boards,
        }
    }

    async fn browse(&self, who: usize, method: &str, uri: &str, body: Option<Value>) -> Reply {
        call(
            &self.app,
            method,
            uri,
            &[("cookie", &self.cookies[who])],
            body,
        )
        .await
    }

    async fn bearer(&self, who: usize, method: &str, uri: &str, body: Option<Value>) -> Reply {
        let bearer = format!("Bearer {}", self.tokens[who]);
        call(&self.app, method, uri, &[("authorization", &bearer)], body).await
    }

    async fn create(&self, who: usize, name: &str) -> Value {
        let body = json!({"name": name, "permissions": ["tasks.read", "tasks.claim"]});
        let made = self
            .browse(who, "POST", "/api/v1/agent-roles", Some(body))
            .await;
        assert_eq!(made.status, StatusCode::OK, "{}", made.body);
        made.body
    }
}

#[tokio::test]
async fn agent_role_create_should_reject_a_bad_name() {
    let fx = Fixture::new();
    let long = "a".repeat(33);
    for name in [
        "",
        "Planner",
        "has space",
        "under_score",
        "dot.name",
        long.as_str(),
    ] {
        let body = json!({"name": name, "permissions": ["tasks.read"]});
        let refused = fx
            .browse(ALICE, "POST", "/api/v1/agent-roles", Some(body))
            .await;
        assert_eq!(
            refused.status,
            StatusCode::BAD_REQUEST,
            "{name:?}: {}",
            refused.body
        );
    }
    for permissions in [json!([]), json!(["no.such"])] {
        let body = json!({"name": "planner", "permissions": permissions});
        let refused = fx
            .browse(ALICE, "POST", "/api/v1/agent-roles", Some(body))
            .await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    }

    let longest = "a".repeat(32);
    for name in ["planner", "agent-2", longest.as_str()] {
        fx.create(ALICE, name).await;
    }
    let body = json!({"name": "planner", "permissions": ["tasks.read"]});
    let taken = fx
        .browse(ALICE, "POST", "/api/v1/agent-roles", Some(body.clone()))
        .await;
    assert_eq!(taken.status, StatusCode::BAD_REQUEST, "{}", taken.body);
    let other = fx
        .browse(BOB, "POST", "/api/v1/agent-roles", Some(body))
        .await;
    assert_eq!(other.status, StatusCode::OK, "{}", other.body);
}

#[tokio::test]
async fn agent_role_rename_should_keep_the_id() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let other = fx.create(ALICE, "reviewer").await;
    let uri = format!("/api/v1/agent-roles/{}", role["id"].as_str().expect("id"));

    let body = json!({"name": "shaper", "permissions": ["tasks.read", "tasks.edit"]});
    let patched = fx.browse(ALICE, "PATCH", &uri, Some(body)).await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
    assert_eq!(patched.body["id"], role["id"]);
    assert_eq!(patched.body["name"], "shaper");
    assert_eq!(
        patched.body["permissions"],
        json!(["tasks.read", "tasks.edit"])
    );
    assert_eq!(patched.body["created_at"], role["created_at"]);

    let renamed = fx
        .browse(ALICE, "PATCH", &uri, Some(json!({"name": "shaper-2"})))
        .await;
    assert_eq!(renamed.body["permissions"], patched.body["permissions"]);
    let fetched = fx.bearer(ALICE, "GET", &uri, None).await;
    assert_eq!(fetched.body["name"], "shaper-2");
    assert_eq!(fetched.body["id"], role["id"]);

    let taken = json!({"name": other["name"]});
    let refused = fx.browse(ALICE, "PATCH", &uri, Some(taken)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    let same = fx
        .browse(ALICE, "PATCH", &uri, Some(json!({"name": "shaper-2"})))
        .await;
    assert_eq!(same.status, StatusCode::OK, "{}", same.body);

    let bad = fx
        .browse(ALICE, "PATCH", &uri, Some(json!({"name": "Bad Name"})))
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST, "{}", bad.body);
    let empty = fx
        .browse(ALICE, "PATCH", &uri, Some(json!({"permissions": []})))
        .await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST, "{}", empty.body);

    let missing = fx
        .browse(
            ALICE,
            "PATCH",
            "/api/v1/agent-roles/missing",
            Some(json!({"name": "x"})),
        )
        .await;
    assert_eq!(
        (missing.status, missing.code.as_deref()),
        (StatusCode::NOT_FOUND, Some("unknown_role"))
    );
}

#[tokio::test]
async fn agent_role_patch_should_refuse_a_bearer_token() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let id = role["id"].as_str().expect("id");
    let uri = format!("/api/v1/agent-roles/{id}");

    let create = json!({"name": "sneaky", "permissions": ["tasks.read"]});
    let made = fx
        .bearer(ALICE, "POST", "/api/v1/agent-roles", Some(create))
        .await;
    assert_eq!(
        (made.status, made.code.as_deref()),
        (StatusCode::FORBIDDEN, Some("session_required")),
        "{}",
        made.body
    );
    for body in [
        json!({"name": "renamed"}),
        json!({"permissions": ["tasks.read", "tokens.issue"]}),
    ] {
        let edited = fx.bearer(ALICE, "PATCH", &uri, Some(body)).await;
        assert_eq!(
            (edited.status, edited.code.as_deref()),
            (StatusCode::FORBIDDEN, Some("session_required")),
            "{}",
            edited.body
        );
    }

    let after = fx.browse(ALICE, "GET", &uri, None).await;
    assert_eq!(after.body, role);
    let roles = fx.bearer(ALICE, "GET", "/api/v1/agent-roles", None).await;
    assert_eq!(roles.body.as_array().expect("list").len(), 1);
}

fn narrow_token(fx: &Fixture, held: &[Permission]) -> String {
    let (mut record, raw) = new_api_token_record(&fx.alice, "narrow", AuthScope::Admin, None);
    record.permissions = Permission::with_required(&held.iter().copied().collect());
    fx.db.create_api_token(&record).expect("token");
    format!("Bearer {raw}")
}

async fn read_with(fx: &Fixture, auth: &str, uri: &str) -> Reply {
    call(&fx.app, "GET", uri, &[("authorization", auth)], None).await
}

#[tokio::test]
async fn roles_read_should_list_roles_without_settings_read() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let id = role["id"].as_str().expect("id");
    let auth = narrow_token(&fx, &[Permission::RolesRead]);
    let listed = read_with(&fx, &auth, "/api/v1/agent-roles").await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    assert_eq!(listed.body.as_array().expect("list").len(), 1);
    let shown = read_with(&fx, &auth, &format!("/api/v1/agent-roles/{id}")).await;
    assert_eq!(shown.status, StatusCode::OK, "{}", shown.body);
    assert_eq!(shown.body["id"], id);
}

#[tokio::test]
async fn settings_read_alone_should_not_read_roles_or_notifications() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let id = role["id"].as_str().expect("id");
    let auth = narrow_token(&fx, &[Permission::SettingsRead]);
    for (uri, permission) in [
        ("/api/v1/agent-roles".to_string(), "roles.read"),
        (format!("/api/v1/agent-roles/{id}"), "roles.read"),
        ("/api/notifications".to_string(), "notifications.read"),
    ] {
        let reply = read_with(&fx, &auth, &uri).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{uri}: {}", reply.body);
        assert_eq!(reply.body["permission"], permission, "{uri}");
    }
}

#[tokio::test]
async fn board_delete_should_drop_role_grants() {
    let fx = Fixture::new();
    let kept = fx.db.create_board(&fx.alice, "Kept").expect("board");
    let role = fx.create(ALICE, "planner").await;
    let id = role["id"].as_str().expect("id");
    for board in [&fx.boards[ALICE], &kept] {
        assert!(
            fx.db
                .grant_agent_role(fx.alice.as_str(), id, board)
                .expect("grant")
        );
    }
    assert!(
        !fx.db
            .grant_agent_role(fx.alice.as_str(), id, &fx.boards[BOB])
            .expect("grant"),
        "a board of another account takes no grant"
    );
    let uri = format!("/api/v1/agent-roles/{id}");
    let mut held = vec![fx.boards[ALICE].clone(), kept.clone()];
    held.sort();
    let before = fx.bearer(ALICE, "GET", &uri, None).await;
    assert_eq!(before.body["boards"], json!(held));

    fx.db.delete_board(&fx.boards[ALICE]).expect("delete");
    let after = fx.bearer(ALICE, "GET", &uri, None).await;
    assert_eq!(after.body["boards"], json!([kept]));
    assert_eq!(
        fx.db
            .revoke_agent_role(fx.alice.as_str(), id, &kept)
            .expect("revoke"),
        Some(0)
    );
    assert_eq!(
        fx.db
            .revoke_agent_role(fx.alice.as_str(), id, &kept)
            .expect("revoke"),
        None
    );
    let revoked = fx.bearer(ALICE, "GET", &uri, None).await;
    assert_eq!(revoked.body["boards"], json!([]));
}

#[tokio::test]
async fn deleting_an_account_should_drop_its_roles_and_grants() {
    let fx = Fixture::new();
    let role = fx.create(BOB, "planner").await;
    let id = role["id"].as_str().expect("id");
    assert!(
        fx.db
            .grant_agent_role(fx.bob.as_str(), id, &fx.boards[BOB])
            .expect("grant")
    );
    fx.db.delete_account(&fx.bob).expect("delete");
    assert!(
        fx.db
            .agent_role(fx.bob.as_str(), id)
            .expect("read")
            .is_none()
    );
    assert!(
        fx.db
            .list_agent_roles(fx.bob.as_str())
            .expect("list")
            .is_empty()
    );
    assert!(fx.db.agent_role_boards(id).expect("boards").is_empty());
}

#[tokio::test]
async fn agent_roles_should_be_scoped_to_their_account() {
    let fx = Fixture::new();
    let alice_role = fx.create(ALICE, "planner").await;
    let bob_role = fx.create(BOB, "reviewer").await;
    let alice_uri = format!(
        "/api/v1/agent-roles/{}",
        alice_role["id"].as_str().expect("id")
    );

    let listed = fx.bearer(BOB, "GET", "/api/v1/agent-roles", None).await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    assert_eq!(listed.body, json!([bob_role]));

    for reply in [
        fx.bearer(BOB, "GET", &alice_uri, None).await,
        fx.browse(BOB, "GET", &alice_uri, None).await,
        fx.browse(BOB, "PATCH", &alice_uri, Some(json!({"name": "taken"})))
            .await,
    ] {
        assert_eq!(
            (reply.status, reply.code.as_deref()),
            (StatusCode::NOT_FOUND, Some("unknown_role")),
            "{}",
            reply.body
        );
    }
    assert!(
        !fx.db
            .grant_agent_role(
                fx.bob.as_str(),
                alice_role["id"].as_str().expect("id"),
                &fx.boards[BOB]
            )
            .expect("grant")
    );
    let intact = fx.browse(ALICE, "GET", &alice_uri, None).await;
    assert_eq!(intact.body, alice_role);
}

#[tokio::test]
async fn board_owner_change_should_drop_role_grants() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let id = role["id"].as_str().expect("id");
    let board = &fx.boards[ALICE];
    assert!(
        fx.db
            .grant_agent_role(fx.alice.as_str(), id, board)
            .expect("grant")
    );
    fx.db
        .set_board_member(board, "bob", BoardRole::Member)
        .expect("join");
    fx.db
        .change_board_owner(board, &fx.alice, "bob")
        .expect("hand over");
    let uri = format!("/api/v1/agent-roles/{id}");
    let after = fx.bearer(ALICE, "GET", &uri, None).await;
    assert_eq!(after.body["boards"], json!([]));
}

#[tokio::test]
async fn agent_role_patch_should_refuse_an_empty_body() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let uri = format!("/api/v1/agent-roles/{}", role["id"].as_str().expect("id"));
    let refused = fx.browse(ALICE, "PATCH", &uri, Some(json!({}))).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    let after = fx.browse(ALICE, "GET", &uri, None).await;
    assert_eq!(after.body, role);
}

fn issuer(fx: &Fixture) -> ApiTokenRecord {
    let held = fx.db.list_account_api_tokens(&fx.alice).expect("list");
    if let Some(found) = held.into_iter().find(|token| token.name == "issuer") {
        return found;
    }
    let (record, _) = new_api_token_record(&fx.alice, "issuer", AuthScope::Provision, None);
    fx.db.create_api_token(&record).expect("issuer");
    record
}

#[must_use]
fn child_record_of(fx: &Fixture, name: &str) -> (ApiTokenRecord, String) {
    let parent = issuer(fx);
    let (mut record, raw) = new_api_token_record(&fx.alice, name, AuthScope::Work, None);
    record.parent_id = Some(parent.id);
    record.parent_name = Some(parent.name);
    (record, raw)
}

fn child_as(fx: &Fixture, name: &str) -> ApiTokenRecord {
    child_record_of(fx, name).0
}

fn issue_as_at(fx: &Fixture, role: &Value, name: &str, now: i64) -> (ApiTokenRecord, String) {
    let (record, raw) = child_record_of(fx, name);
    let role_id = role["id"].as_str().expect("role id");
    let stored = fx
        .db
        .create_api_token_as_role(role_id, record, Hours::DEFAULT, now)
        .expect("issue")
        .expect("role");
    (stored, raw)
}

fn issue_as(fx: &Fixture, role: &Value, name: &str) -> (ApiTokenRecord, String) {
    issue_as_at(fx, role, name, chrono::Utc::now().timestamp())
}

async fn whoami(fx: &Fixture, raw: &str) -> Value {
    let bearer = format!("Bearer {raw}");
    let reply = call(
        &fx.app,
        "GET",
        "/api/v1/auth/whoami",
        &[("authorization", &bearer)],
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    reply.body
}

async fn listed_token(fx: &Fixture, id: &str) -> Value {
    let listed = fx.browse(ALICE, "GET", "/api/v1/auth/tokens", None).await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    listed
        .body
        .as_array()
        .expect("array")
        .iter()
        .find(|token| token["id"] == id)
        .expect("listed")
        .clone()
}

async fn listed_ids(fx: &Fixture, uri: &str) -> Vec<String> {
    let listed = fx.browse(ALICE, "GET", uri, None).await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    listed
        .body
        .as_array()
        .expect("array")
        .iter()
        .map(|token| token["id"].as_str().expect("id").to_string())
        .collect()
}

#[tokio::test]
async fn the_token_list_should_leave_out_expired_tokens_unless_include_expired_is_true() {
    // Issue one expired and one live token
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let past = chrono::Utc::now().timestamp() - 2 * 3600;
    let (live, _) = issue_as(&fx, &role, "fresh");
    let (expired, _) = issue_as_at(&fx, &role, "stale", past);
    assert!(expired.is_expired(chrono::Utc::now().timestamp()));

    // A default list leaves out the expired token
    let default = listed_ids(&fx, "/api/v1/auth/tokens").await;
    assert!(default.contains(&live.id));
    assert!(!default.contains(&expired.id));

    // An explicit false matches the default
    let unset = listed_ids(&fx, "/api/v1/auth/tokens?include_expired=false").await;
    assert_eq!(unset, default);

    // An explicit true adds the expired token
    let all = listed_ids(&fx, "/api/v1/auth/tokens?include_expired=true").await;
    assert!(all.contains(&live.id));
    assert!(all.contains(&expired.id));
    assert_eq!(all.len(), default.len() + 1);
}

#[tokio::test]
async fn the_openapi_spec_should_list_the_include_expired_parameter() {
    let fx = Fixture::new();
    let spec = fx.browse(ALICE, "GET", "/api/v1/openapi.json", None).await;
    let parameters = spec.body["paths"]["/api/v1/auth/tokens"]["get"]["parameters"]
        .as_array()
        .expect("parameters");
    let parameter = parameters
        .iter()
        .find(|parameter| parameter["name"] == "include_expired")
        .expect("include_expired");
    assert_eq!(parameter["in"], "query");
    assert_eq!(parameter["required"], false);
}

#[tokio::test]
async fn token_should_carry_its_role_snapshot() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let (record, _) = issue_as(&fx, &role, "agent-one");

    assert_eq!(record.name, "agent-one");
    assert_eq!(record.stamp.role_id.as_deref(), role["id"].as_str());
    assert_eq!(record.stamp.role_name.as_deref(), Some("planner"));
    assert_eq!(record.stamp.label.as_deref(), Some("agent-1"));
    let stored = fx.db.list_account_api_tokens(&fx.alice).expect("list");
    let stored = stored
        .iter()
        .find(|token| token.id == record.id)
        .expect("stored");
    assert_eq!(stored.stamp, record.stamp);

    let view = listed_token(&fx, &record.id).await;
    assert_eq!(view["name"], "agent-one");
    assert_eq!(view["role_name"], "planner");
    assert_eq!(view["label"], "agent-1");

    let now = chrono::Utc::now().timestamp();
    let refused = fx
        .db
        .create_api_token_as_role("missing", child_as(&fx, "other"), Hours::DEFAULT, now)
        .expect("refuse");
    assert_eq!(refused.map(|_| ()), Err(RoleTokenRefusal::UnknownRole));
    let (mut foreign_record, _) = new_api_token_record(&fx.bob, "bobs", AuthScope::Work, None);
    foreign_record.parent_id = Some("any".to_string());
    let foreign = fx
        .db
        .create_api_token_as_role(
            role["id"].as_str().expect("id"),
            foreign_record,
            Hours::DEFAULT,
            now,
        )
        .expect("refuse");
    assert_eq!(foreign.map(|_| ()), Err(RoleTokenRefusal::UnknownRole));
}

#[tokio::test]
async fn role_rename_should_not_change_a_live_token_snapshot() {
    // Issue a token as a role
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let (record, raw) = issue_as(&fx, &role, "agent-one");
    let uri = format!("/api/v1/agent-roles/{}", role["id"].as_str().expect("id"));

    // Rename the role
    let body = json!({"name": "shaper", "permissions": ["tasks.read"]});
    let patched = fx.browse(ALICE, "PATCH", &uri, Some(body)).await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);

    // The token keeps the role id, name and label from its issue
    let view = listed_token(&fx, &record.id).await;
    assert_eq!(view["role_id"], role["id"]);
    assert_eq!(view["role_name"], "planner");
    assert_eq!(view["label"], "agent-1");
    let who = whoami(&fx, &raw).await;
    assert_eq!(who["role_name"], "planner");

    // A token issued after the rename carries the new name
    let (later, _) = issue_as(&fx, &patched.body, "agent-two");
    assert_eq!(later.stamp.role_name.as_deref(), Some("shaper"));
    assert_eq!(later.stamp.label.as_deref(), Some("agent-2"));
}

#[tokio::test]
async fn role_counter_should_not_reuse_a_label() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let other = fx.create(ALICE, "reviewer").await;
    let mut labels = Vec::new();
    let mut ids = Vec::new();
    for n in 0..10 {
        let (record, _) = issue_as(&fx, &role, &format!("agent-{n}-token"));
        labels.push(record.stamp.label.expect("label"));
        ids.push(record.id);
    }
    let expected: Vec<String> = (1..=10).map(|n| format!("agent-{n}")).collect();
    assert_eq!(labels, expected);

    for id in &ids {
        assert!(fx.db.delete_api_token(&fx.alice, id).expect("revoke"));
    }
    let (next, _) = issue_as(&fx, &role, "agent-next");
    assert_eq!(next.stamp.label.as_deref(), Some("agent-11"));
    let (first_of_other, _) = issue_as(&fx, &other, "other-first");
    assert_eq!(first_of_other.stamp.label.as_deref(), Some("agent-1"));
}

#[tokio::test]
async fn roleless_token_should_report_no_role() {
    let fx = Fixture::new();
    let (record, raw) = new_api_token_record(&fx.alice, "plain", AuthScope::Work, None);
    fx.db.create_api_token(&record).expect("token");

    let view = listed_token(&fx, &record.id).await;
    assert_eq!(view["role_id"], Value::Null);
    assert_eq!(view["role_name"], Value::Null);
    assert_eq!(view["label"], Value::Null);
    let who = whoami(&fx, &raw).await;
    assert_eq!(who["role_name"], Value::Null);
    assert_eq!(who["label"], Value::Null);
    assert_eq!(who["parent_token"], Value::Null);
}

#[tokio::test]
async fn whoami_should_report_role_label_and_issuer() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let (record, raw) = issue_as(&fx, &role, "agent-one");

    let who = whoami(&fx, &raw).await;
    assert_eq!(who["name"], "agent-one");
    assert_eq!(who["role_name"], "planner");
    assert_eq!(who["label"], "agent-1");
    assert_eq!(
        who["parent_token"],
        json!({"id": record.parent_id, "name": "issuer"})
    );
}

#[tokio::test]
async fn role_counter_should_not_advance_when_the_token_store_fails() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let (first, _) = issue_as(&fx, &role, "agent-first");
    assert_eq!(first.stamp.label.as_deref(), Some("agent-1"));

    let now = chrono::Utc::now().timestamp();
    let taken = fx
        .db
        .create_api_token_as_role(
            role["id"].as_str().expect("id"),
            child_as(&fx, "Agent-First"),
            Hours::DEFAULT,
            now,
        )
        .expect("refuse");
    assert_eq!(
        taken.map(|_| ()),
        Err(RoleTokenRefusal::Child(ChildTokenRefusal::NameTaken))
    );
    let (next, _) = issue_as(&fx, &role, "agent-next");
    assert_eq!(next.stamp.label.as_deref(), Some("agent-2"));
}

#[test]
fn rows_from_before_the_role_snapshot_should_read_as_no_role() {
    let (record, _) = new_api_token_record(&AccountId::ownerless(), "old", AuthScope::Work, None);
    let mut token = serde_json::to_value(&record).expect("token json");
    for key in ["role_id", "role_name", "label"] {
        token.as_object_mut().expect("object").remove(key);
    }
    let token: ApiTokenRecord = serde_json::from_value(token).expect("old token");
    assert_eq!(token.stamp, RoleStamp::default());

    let role = json!({
        "id": "r", "account_id": "a", "name": "planner", "permissions": [],
        "created_at": 1, "updated_at": 1,
    });
    let role: AgentRoleRow = serde_json::from_value(role).expect("old role");
    assert_eq!(role.issued, 0);
}

#[test]
fn token_row_with_null_role_fields_should_read_as_no_role() {
    let (record, _) = new_api_token_record(&AccountId::ownerless(), "old", AuthScope::Work, None);
    let mut token = serde_json::to_value(&record).expect("token json");
    for key in ["role_id", "role_name", "label"] {
        token
            .as_object_mut()
            .expect("object")
            .insert(key.to_string(), Value::Null);
    }
    let token: ApiTokenRecord = serde_json::from_value(token).expect("older token");
    assert_eq!(token.stamp, RoleStamp::default());
    assert_eq!(token.name, "old");
}

#[test]
fn token_row_with_no_role_should_write_no_role_keys() {
    let (record, _) = new_api_token_record(&AccountId::ownerless(), "plain", AuthScope::Work, None);
    let json = serde_json::to_value(&record).expect("token json");
    for key in ["role_id", "role_name", "label"] {
        assert!(json.get(key).is_none(), "{key}");
    }
}

#[test]
fn token_row_with_a_role_stamp_should_keep_the_role_keys_flat() {
    let (mut record, _) =
        new_api_token_record(&AccountId::ownerless(), "new", AuthScope::Work, None);
    record.stamp = RoleStamp {
        role_id: Some("r".to_string()),
        role_name: Some("planner".to_string()),
        label: Some("agent-1".to_string()),
    };
    let json = serde_json::to_value(&record).expect("token json");
    assert_eq!(json["role_id"], "r");
    assert_eq!(json["role_name"], "planner");
    assert_eq!(json["label"], "agent-1");
    assert!(json.get("stamp").is_none());
    let back: ApiTokenRecord = serde_json::from_value(json).expect("token");
    assert_eq!(back.stamp, record.stamp);
}

const STANDARD_ROLES_URI: &str = "/api/v1/agent-roles/standard";

#[must_use]
fn standard_names() -> Vec<&'static str> {
    STANDARD_ROLES
        .iter()
        .map(|standard| standard.name)
        .collect()
}

#[must_use]
fn role_names(roles: &Value) -> Vec<String> {
    roles
        .as_array()
        .expect("array")
        .iter()
        .map(|role| role["name"].as_str().expect("name").to_string())
        .collect()
}

#[must_use]
fn read_perms() -> BTreeSet<Permission> {
    BTreeSet::from([Permission::TasksRead])
}

fn restricted_bearer(fx: &Fixture, boards: &[&str]) -> String {
    let (mut record, raw) = new_api_token_record(&fx.alice, "narrow", AuthScope::Admin, None);
    record.boards = BoardAccess::Only(boards.iter().map(|id| (*id).to_string()).collect());
    fx.db.create_api_token(&record).expect("token");
    format!("Bearer {raw}")
}

#[tokio::test]
async fn standard_roles_should_be_created_once() {
    let fx = Fixture::new();
    let body = json!({"boards": []});
    let reply = fx
        .bearer(ALICE, "POST", STANDARD_ROLES_URI, Some(body))
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["created"], json!(standard_names()));
    assert_eq!(role_names(&reply.body["roles"]), standard_names());
    let listed = fx.bearer(ALICE, "GET", "/api/v1/agent-roles", None).await;
    assert_eq!(listed.body.as_array().expect("list").len(), 6);
    let lead = reply.body["roles"][5]["permissions"]
        .as_array()
        .expect("permissions");
    assert!(lead.contains(&json!("tokens.issue")));
}

#[tokio::test]
async fn standard_roles_call_should_be_idempotent() {
    let fx = Fixture::new();
    let body = json!({"boards": [fx.boards[ALICE]]});
    let first = fx
        .bearer(ALICE, "POST", STANDARD_ROLES_URI, Some(body.clone()))
        .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    let second = fx
        .bearer(ALICE, "POST", STANDARD_ROLES_URI, Some(body))
        .await;
    assert_eq!(second.status, StatusCode::OK, "{}", second.body);
    assert_eq!(second.body["created"], json!([]));
    assert_eq!(second.body["roles"], first.body["roles"]);
}

#[tokio::test]
async fn standard_roles_should_keep_an_edited_template() {
    let fx = Fixture::new();
    let first = fx
        .bearer(
            ALICE,
            "POST",
            STANDARD_ROLES_URI,
            Some(json!({"boards": []})),
        )
        .await;
    let id = first.body["roles"][0]["id"].as_str().expect("id");
    let uri = format!("/api/v1/agent-roles/{id}");
    let edited = fx
        .browse(
            ALICE,
            "PATCH",
            &uri,
            Some(json!({"permissions": ["tasks.read"]})),
        )
        .await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.body);

    let again = fx
        .bearer(
            ALICE,
            "POST",
            STANDARD_ROLES_URI,
            Some(json!({"boards": []})),
        )
        .await;
    assert_eq!(again.body["created"], json!([]));
    assert_eq!(again.body["roles"][0]["permissions"], json!(["tasks.read"]));
    let shown = fx.browse(ALICE, "GET", &uri, None).await;
    assert_eq!(shown.body["permissions"], json!(["tasks.read"]));
}

#[tokio::test]
async fn standard_roles_should_reuse_a_renamed_standard_role() {
    let fx = Fixture::new();
    let first = fx
        .bearer(
            ALICE,
            "POST",
            STANDARD_ROLES_URI,
            Some(json!({"boards": []})),
        )
        .await;
    let id = first.body["roles"][2]["id"].as_str().expect("id");
    let uri = format!("/api/v1/agent-roles/{id}");
    let renamed = fx
        .browse(ALICE, "PATCH", &uri, Some(json!({"name": "checker"})))
        .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.body);

    let again = fx
        .bearer(
            ALICE,
            "POST",
            STANDARD_ROLES_URI,
            Some(json!({"boards": []})),
        )
        .await;
    assert_eq!(again.body["created"], json!([]));
    assert_eq!(again.body["roles"][2]["id"], json!(id));
    let listed = fx.bearer(ALICE, "GET", "/api/v1/agent-roles", None).await;
    assert_eq!(listed.body.as_array().expect("list").len(), 6);
}

#[tokio::test]
async fn agent_role_should_carry_standard_description() {
    // Seed the standard roles, add a custom one and rename the reviewer
    let fx = Fixture::new();
    let seeded = fx
        .bearer(
            ALICE,
            "POST",
            STANDARD_ROLES_URI,
            Some(json!({"boards": []})),
        )
        .await;
    assert_eq!(seeded.status, StatusCode::OK, "{}", seeded.body);
    fx.create(ALICE, "custom").await;
    let id = seeded.body["roles"][2]["id"].as_str().expect("id");
    let uri = format!("/api/v1/agent-roles/{id}");
    let renamed = fx
        .browse(ALICE, "PATCH", &uri, Some(json!({"name": "checker"})))
        .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.body);

    // Check each standard role lists its description, the renamed one included
    let listed = fx.bearer(ALICE, "GET", "/api/v1/agent-roles", None).await;
    let roles = listed.body.as_array().expect("list");
    for standard in STANDARD_ROLES {
        let key = if standard.name == "reviewer" {
            "checker"
        } else {
            standard.name
        };
        let role = roles
            .iter()
            .find(|role| role["name"] == key)
            .expect("standard role");
        assert_eq!(role["description"], json!(standard.description), "{key}");
    }

    // Check the custom role has no description
    let custom = roles
        .iter()
        .find(|role| role["name"] == "custom")
        .expect("custom role");
    assert!(custom["description"].is_null());
}

#[tokio::test]
async fn standard_roles_should_grant_every_listed_board() {
    let fx = Fixture::new();
    let second = fx.db.create_board(&fx.alice, "Second").expect("board");
    let mut held = vec![fx.boards[ALICE].clone(), second.clone()];
    held.sort();
    let body = json!({"boards": [fx.boards[ALICE], second, fx.boards[ALICE]]});
    let reply = fx
        .bearer(ALICE, "POST", STANDARD_ROLES_URI, Some(body))
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    for role in reply.body["roles"].as_array().expect("roles") {
        assert_eq!(role["boards"], json!(held), "{}", role["name"]);
    }
}

#[tokio::test]
async fn standard_roles_should_refuse_a_board_the_caller_lacks() {
    let fx = Fixture::new();
    let second = fx.db.create_board(&fx.alice, "Second").expect("board");
    let narrow = restricted_bearer(&fx, &[&fx.boards[ALICE]]);
    let body = json!({"boards": [fx.boards[ALICE], second]});
    let reply = call(
        &fx.app,
        "POST",
        STANDARD_ROLES_URI,
        &[("authorization", &narrow)],
        Some(body),
    )
    .await;
    assert_eq!(
        (reply.status, reply.code.as_deref()),
        (StatusCode::FORBIDDEN, Some("exceeds_grant")),
        "{}",
        reply.body
    );
    assert!(reply.body.to_string().contains(&second), "{}", reply.body);
    let listed = fx.bearer(ALICE, "GET", "/api/v1/agent-roles", None).await;
    assert_eq!(listed.body, json!([]));

    let foreign = json!({"boards": [fx.boards[BOB]]});
    let reply = fx
        .bearer(ALICE, "POST", STANDARD_ROLES_URI, Some(foreign))
        .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND, "{}", reply.body);
    let listed = fx.bearer(ALICE, "GET", "/api/v1/agent-roles", None).await;
    assert_eq!(listed.body, json!([]));
}

#[tokio::test]
async fn standard_roles_should_refuse_a_joined_board_outside_the_token_set() {
    let fx = Fixture::new();

    // Join a board the token does not hold
    let joined = fx.boards[BOB].clone();
    fx.db
        .set_board_member(&joined, "alice", BoardRole::Member)
        .expect("join");

    // List it in the standard roles through a limited token
    let narrow = restricted_bearer(&fx, &[&fx.boards[ALICE]]);
    let body = json!({"boards": [fx.boards[ALICE], joined]});
    let reply = call(
        &fx.app,
        "POST",
        STANDARD_ROLES_URI,
        &[("authorization", &narrow)],
        Some(body),
    )
    .await;
    assert_eq!(
        (reply.status, reply.code.as_deref()),
        (StatusCode::FORBIDDEN, Some("exceeds_grant")),
        "{}",
        reply.body
    );
    assert!(reply.body.to_string().contains(&joined), "{}", reply.body);

    // The refusal wrote no role
    let listed = fx.bearer(ALICE, "GET", "/api/v1/agent-roles", None).await;
    assert_eq!(listed.body, json!([]));
}

#[tokio::test]
async fn role_grant_should_be_idempotent() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let id = role["id"].as_str().expect("id");
    let uri = format!("/api/v1/agent-roles/{id}/boards/{}", fx.boards[ALICE]);
    for _ in 0..2 {
        let granted = fx.bearer(ALICE, "PUT", &uri, None).await;
        assert_eq!(granted.status, StatusCode::OK, "{}", granted.body);
        assert_eq!(granted.body["boards"], json!([fx.boards[ALICE]]));
    }
    let second = fx.db.create_board(&fx.alice, "Second").expect("board");
    let narrow = restricted_bearer(&fx, &[&fx.boards[ALICE]]);
    let uri = format!("/api/v1/agent-roles/{id}/boards/{second}");
    let refused = call(&fx.app, "PUT", &uri, &[("authorization", &narrow)], None).await;
    assert_eq!(
        (refused.status, refused.code.as_deref()),
        (StatusCode::FORBIDDEN, Some("exceeds_grant")),
        "{}",
        refused.body
    );
    let browsed = fx.browse(ALICE, "PUT", &uri, None).await;
    assert_eq!(browsed.status, StatusCode::OK, "{}", browsed.body);
}

#[tokio::test]
async fn role_grant_of_unknown_board_should_be_not_found() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let id = role["id"].as_str().expect("id");
    let uri = format!("/api/v1/agent-roles/{id}/boards/no-such-board");
    let reply = fx.bearer(ALICE, "PUT", &uri, None).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND, "{}", reply.body);
    let foreign = format!("/api/v1/agent-roles/{id}/boards/{}", fx.boards[BOB]);
    let reply = fx.bearer(ALICE, "PUT", &foreign, None).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND, "{}", reply.body);
    let shown = fx
        .bearer(ALICE, "GET", &format!("/api/v1/agent-roles/{id}"), None)
        .await;
    assert_eq!(shown.body["boards"], json!([]));
}

#[tokio::test]
async fn standard_roles_should_refuse_past_the_role_quota_and_write_nothing() {
    let fx = Fixture::new();
    for n in 0..=(MAX_AGENT_ROLES_PER_ACCOUNT - 5) {
        fx.db
            .create_agent_role(
                fx.alice.as_str(),
                &format!("custom-{n}"),
                read_perms(),
                false,
            )
            .expect("role");
    }
    let held = MAX_AGENT_ROLES_PER_ACCOUNT - 4;
    let body = json!({"boards": [fx.boards[ALICE]]});
    let reply = fx
        .bearer(ALICE, "POST", STANDARD_ROLES_URI, Some(body))
        .await;
    assert_eq!(
        (reply.status, reply.code.as_deref()),
        (StatusCode::CONFLICT, Some("quota_exceeded")),
        "{}",
        reply.body
    );
    let listed = fx.bearer(ALICE, "GET", "/api/v1/agent-roles", None).await;
    assert_eq!(listed.body.as_array().expect("list").len(), held);
    for role in listed.body.as_array().expect("list") {
        assert_eq!(role["boards"], json!([]));
    }
}

#[tokio::test]
async fn standard_roles_should_leave_custom_roles_with_standard_names_alone() {
    let fx = Fixture::new();
    let taken = [
        STANDARD_ROLES[0].name,
        STANDARD_ROLES[STANDARD_ROLES.len() - 1].name,
    ];
    for name in taken {
        fx.db
            .create_agent_role(fx.alice.as_str(), name, read_perms(), false)
            .expect("role");
    }
    let body = json!({"boards": [fx.boards[ALICE]]});
    let reply = fx
        .bearer(ALICE, "POST", STANDARD_ROLES_URI, Some(body))
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let named: Vec<String> = STANDARD_ROLES
        .iter()
        .map(|standard| {
            if taken.contains(&standard.name) {
                format!("{} (standard)", standard.name)
            } else {
                standard.name.to_string()
            }
        })
        .collect();
    assert_eq!(role_names(&reply.body["roles"]), named);
    assert_eq!(reply.body["created"], json!(named));
    assert_eq!(reply.body["roles"][0]["boards"], json!([fx.boards[ALICE]]));
    let listed = fx.bearer(ALICE, "GET", "/api/v1/agent-roles", None).await;
    let listed = listed.body.as_array().expect("list");
    assert_eq!(listed.len(), 8);
    let read_only = listed
        .iter()
        .filter(|role| role["permissions"] == json!(["tasks.read"]))
        .count();
    assert_eq!(read_only, 2);
}

#[tokio::test]
async fn ensure_standard_roles_should_refuse_a_double_name_clash() {
    let fx = Fixture::new();
    for name in ["reviewer", "reviewer (standard)"] {
        fx.db
            .create_agent_role(fx.alice.as_str(), name, read_perms(), false)
            .expect("role");
    }
    let body = json!({"boards": [fx.boards[ALICE]]});
    let reply = fx
        .bearer(ALICE, "POST", STANDARD_ROLES_URI, Some(body))
        .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    let listed = fx.bearer(ALICE, "GET", "/api/v1/agent-roles", None).await;
    let listed = listed.body.as_array().expect("list");
    assert_eq!(listed.len(), 2);
    assert!(
        listed
            .iter()
            .all(|role| role["permissions"] == json!(["tasks.read"]) && role["boards"] == json!([]))
    );
}

const CHILDREN_URI: &str = "/api/v1/auth/tokens/children";

async fn standard_role(fx: &Fixture, name: &str) -> Value {
    let body = json!({"boards": [fx.boards[ALICE]]});
    let reply = fx
        .bearer(ALICE, "POST", STANDARD_ROLES_URI, Some(body))
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    reply.body["roles"]
        .as_array()
        .expect("roles")
        .iter()
        .find(|role| role["name"] == name)
        .expect("role")
        .clone()
}

fn issuer_token(
    fx: &Fixture,
    permissions: Option<&[Permission]>,
    boards: BoardAccess,
    expires_at: Option<i64>,
) -> (ApiTokenRecord, String) {
    let held = live_names(fx);
    let name = (1..)
        .map(|n| {
            if n == 1 {
                "lead".to_string()
            } else {
                format!("lead-{n}")
            }
        })
        .find(|name| !held.contains(name))
        .expect("name");
    let (mut record, raw) = new_api_token_record(&fx.alice, &name, AuthScope::Provision, None);
    if let Some(permissions) = permissions {
        record.permissions = permissions.iter().copied().collect();
    }
    record.boards = boards;
    record.expires_at = expires_at;
    fx.db.create_api_token(&record).expect("lead");
    (record, format!("Bearer {raw}"))
}

async fn issue_child(fx: &Fixture, bearer: &str, body: Value) -> Reply {
    call(
        &fx.app,
        "POST",
        CHILDREN_URI,
        &[("authorization", bearer)],
        Some(body),
    )
    .await
}

#[must_use]
fn permission_names(reply: &Value) -> BTreeSet<String> {
    reply["permissions"]
        .as_array()
        .expect("permissions")
        .iter()
        .map(|name| name.as_str().expect("name").to_string())
        .collect()
}

#[must_use]
fn board_ids(reply: &Value) -> BTreeSet<String> {
    reply["boards"]
        .as_array()
        .expect("boards")
        .iter()
        .map(|board| board["id"].as_str().expect("id").to_string())
        .collect()
}

#[must_use]
fn token_total(fx: &Fixture) -> usize {
    fx.db
        .list_account_api_tokens(&fx.alice)
        .expect("list")
        .len()
}

fn assert_exceeds_grant(reply: &Reply) {
    assert_eq!(
        (reply.status, reply.code.as_deref()),
        (StatusCode::FORBIDDEN, Some("exceeds_grant")),
        "{}",
        reply.body
    );
}

#[tokio::test]
async fn child_token_should_copy_the_role_template() {
    let fx = Fixture::new();
    let role = standard_role(&fx, "implementer").await;
    let (_, lead) = issuer_token(&fx, None, BoardAccess::All, None);

    let body = json!({"name": "impl-one", "role_id": role["id"]});
    let reply = issue_child(&fx, &lead, body).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);

    let template: BTreeSet<String> = permission_names(&role);
    let held: BTreeSet<String> = Preset::Lead
        .permissions()
        .iter()
        .map(|permission| permission.name().to_string())
        .collect();
    let expected: BTreeSet<String> = template.intersection(&held).cloned().collect();
    let granted = permission_names(&reply.body);
    assert_eq!(granted, expected);
    assert!(granted.contains("tasks.claim") && granted.contains("tasks.move"));
    assert!(!granted.contains("subtasks.check") && !granted.contains("tokens.issue"));
    assert_eq!(
        board_ids(&reply.body),
        BTreeSet::from([fx.boards[ALICE].clone()])
    );
    assert_eq!(reply.body["role_name"], "implementer");
    assert_eq!(reply.body["label"], "agent-1");

    let raw = reply.body["raw_token"].as_str().expect("raw");
    let who = whoami(&fx, raw).await;
    assert_eq!(who["role_name"], "implementer");
    assert_eq!(permission_names(&who), granted);
}

#[tokio::test]
async fn child_of_the_lead_role_should_hold_links_delete() {
    // Set up a lead issuer and the standard lead role
    let fx = Fixture::new();
    let role = standard_role(&fx, "lead").await;
    let (_, lead) = issuer_token(&fx, None, BoardAccess::All, None);

    // Issue a child of the lead role and check it holds links.delete
    let body = json!({"name": "lead-child", "role_id": role["id"]});
    let reply = issue_child(&fx, &lead, body).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert!(permission_names(&reply.body).contains("links.delete"));
}

#[tokio::test]
async fn child_of_an_upgraded_lead_role_should_hold_links_delete() {
    // Strip links.delete from the lead role as a version 98 file held it
    let fx = Fixture::new();
    standard_role(&fx, "lead").await;
    let lead = fx
        .db
        .list_agent_roles(fx.alice.as_str())
        .expect("roles")
        .into_iter()
        .find(|role| role.name == "lead")
        .expect("lead");
    let mut held = lead.permissions.clone();
    held.remove(&Permission::LinksDelete);
    held.remove(&Permission::CommentsDecideLocked);
    held.remove(&Permission::EpicsManage);
    fx.db
        .update_agent_role(fx.alice.as_str(), &lead.id, None, Some(held), None)
        .expect("update");

    let fx = fx.reopen_at(98);

    // Check the upgraded role row holds links.delete
    let upgraded = fx
        .db
        .list_agent_roles(fx.alice.as_str())
        .expect("roles")
        .into_iter()
        .find(|role| role.name == "lead")
        .expect("lead");
    assert!(upgraded.permissions.contains(&Permission::LinksDelete));

    // Issue a child of the upgraded role and check it holds links.delete
    let (_, lead_token) = issuer_token(&fx, None, BoardAccess::All, None);
    let body = json!({"name": "lead-child", "role_id": upgraded.id});
    let reply = issue_child(&fx, &lead_token, body).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert!(permission_names(&reply.body).contains("links.delete"));
}

#[tokio::test]
async fn token_as_any_standard_role_should_list_boards_and_read_a_board() {
    let fx = Fixture::new();
    let created = fx
        .bearer(
            ALICE,
            "POST",
            STANDARD_ROLES_URI,
            Some(json!({"boards": [fx.boards[ALICE]]})),
        )
        .await;
    assert_eq!(created.status, StatusCode::OK, "{}", created.body);
    let (_, lead) = issuer_token(&fx, None, BoardAccess::All, None);
    let board = &fx.boards[ALICE];
    for role in created.body["roles"].as_array().expect("roles") {
        let name = role["name"].as_str().expect("name");
        assert!(
            permission_names(role).contains("boards.read"),
            "{name} template"
        );
        let body = json!({"name": format!("run-{name}"), "role_id": role["id"]});
        let issued = issue_child(&fx, &lead, body).await;
        assert_eq!(issued.status, StatusCode::OK, "{name}: {}", issued.body);
        let bearer = format!("Bearer {}", issued.body["raw_token"].as_str().expect("raw"));
        for uri in [
            "/api/boards".to_string(),
            format!("/api/boards/{board}/columns"),
            format!("/api/boards/{board}/colors"),
        ] {
            let reply = call(&fx.app, "GET", &uri, &[("authorization", &bearer)], None).await;
            assert_eq!(reply.status, StatusCode::OK, "{name} {uri}: {}", reply.body);
        }
    }
}

#[tokio::test]
async fn child_role_beyond_the_issuer_should_be_refused() {
    let fx = Fixture::new();
    let role = standard_role(&fx, "implementer").await;
    let (_, lead) = issuer_token(
        &fx,
        Some(&[Permission::TokensIssue, Permission::TasksRead]),
        BoardAccess::All,
        None,
    );
    let before = token_total(&fx);

    let cut = issue_child(&fx, &lead, json!({"name": "cut", "role_id": role["id"]})).await;
    assert_eq!(cut.status, StatusCode::OK, "{}", cut.body);
    assert_eq!(
        permission_names(&cut.body),
        BTreeSet::from(["tasks.read".to_string()])
    );
    assert_eq!(token_total(&fx), before + 1);

    for (name, extra) in [
        ("beyond-issuer", json!({"permissions": ["tasks.claim"]})),
        (
            "beyond-both",
            json!({"permissions": ["tasks.read", "tokens.issue"]}),
        ),
        ("all-boards", json!({"boards": "all"})),
    ] {
        let mut body = json!({"name": name, "role_id": role["id"]});
        body.as_object_mut()
            .expect("object")
            .extend(extra.as_object().expect("extra").clone());
        let refused = issue_child(&fx, &lead, body).await;
        assert_exceeds_grant(&refused);
    }
    assert_eq!(token_total(&fx), before + 1);

    let (_, bare) = issuer_token(
        &fx,
        Some(&[Permission::TokensIssue]),
        BoardAccess::All,
        None,
    );
    let refused = issue_child(&fx, &bare, json!({"name": "empty", "role_id": role["id"]})).await;
    assert_exceeds_grant(&refused);
}

#[tokio::test]
async fn child_boards_should_be_issuer_and_role_grants_overlap() {
    let fx = Fixture::new();
    let role = standard_role(&fx, "implementer").await;
    let role_id = role["id"].as_str().expect("id");
    let second = fx.db.create_board(&fx.alice, "Second").expect("board");
    let third = fx.db.create_board(&fx.alice, "Third").expect("board");
    assert!(
        fx.db
            .grant_agent_role(fx.alice.as_str(), role_id, &second)
            .expect("grant")
    );
    let issuer_boards = BoardAccess::Only(BTreeSet::from([second.clone(), third.clone()]));
    let (_, lead) = issuer_token(&fx, None, issuer_boards, None);

    let (_, apart) = issuer_token(
        &fx,
        None,
        BoardAccess::Only(BTreeSet::from([third.clone()])),
        None,
    );
    let none = issue_child(&fx, &apart, json!({"name": "apart", "role_id": role_id})).await;
    assert_exceeds_grant(&none);

    let made = issue_child(&fx, &lead, json!({"name": "overlap", "role_id": role_id})).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert_eq!(board_ids(&made.body), BTreeSet::from([second.clone()]));

    for beyond in [&third, &fx.boards[ALICE]] {
        let body = json!({"name": "beyond", "role_id": role_id, "boards": [beyond]});
        assert_exceeds_grant(&issue_child(&fx, &lead, body).await);
    }
    let body = json!({"name": "narrowed", "role_id": role_id, "boards": [second]});
    let narrowed = issue_child(&fx, &lead, body).await;
    assert_eq!(narrowed.status, StatusCode::OK, "{}", narrowed.body);
}

#[tokio::test]
async fn role_token_should_always_expire() {
    let fx = Fixture::new();
    let role = standard_role(&fx, "implementer").await;
    let now = chrono::Utc::now().timestamp();
    let (_, lead) = issuer_token(&fx, None, BoardAccess::All, None);
    let near = |token: &Value, hours: i64| {
        let expires = token["expires_at"].as_i64().expect("expires_at");
        (expires - now - hours * 3600).abs() < 120
    };

    let made = issue_child(
        &fx,
        &lead,
        json!({"name": "default", "role_id": role["id"]}),
    )
    .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert!(near(&made.body, 1), "{}", made.body);

    let body = json!({"name": "long", "role_id": role["id"], "expires_in_hours": 8});
    assert_eq!(
        issue_child(&fx, &lead, body.clone()).await.status,
        StatusCode::BAD_REQUEST
    );
    let (mut long_lived, long_raw) =
        new_api_token_record(&fx.alice, "long-lived", AuthScope::Provision, None);
    long_lived.child_lifetime_hours = 8;
    fx.db.create_api_token(&long_lived).expect("long lived");
    let long = issue_child(&fx, &format!("Bearer {long_raw}"), body).await;
    assert_eq!(long.status, StatusCode::OK, "{}", long.body);
    assert!(near(&long.body, 8), "{}", long.body);
    for hours in [0, 9] {
        let body = json!({"name": "bad", "role_id": role["id"], "expires_in_hours": hours});
        let refused = issue_child(&fx, &lead, body).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    }

    let (mut short, raw) = new_api_token_record(&fx.alice, "short", AuthScope::Provision, None);
    short.expires_at = Some(now + 600);
    fx.db.create_api_token(&short).expect("short");
    let capped = issue_child(
        &fx,
        &format!("Bearer {raw}"),
        json!({"name": "capped", "role_id": role["id"]}),
    )
    .await;
    assert_eq!(capped.status, StatusCode::OK, "{}", capped.body);
    assert_eq!(capped.body["expires_at"], now + 600);

    for token in fx.db.list_account_api_tokens(&fx.alice).expect("list") {
        assert!(
            token.stamp.role_id.is_none() || token.expires_at.is_some(),
            "{}",
            token.name
        );
    }
}

#[tokio::test]
async fn template_change_should_not_reach_a_live_child() {
    let fx = Fixture::new();
    let role = standard_role(&fx, "implementer").await;
    let (_, lead) = issuer_token(&fx, None, BoardAccess::All, None);
    let made = issue_child(&fx, &lead, json!({"name": "live", "role_id": role["id"]})).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let issued = permission_names(&made.body);
    let raw = made.body["raw_token"].as_str().expect("raw");

    let uri = format!("/api/v1/agent-roles/{}", role["id"].as_str().expect("id"));
    let patch = json!({"permissions": ["tasks.read"]});
    let edited = fx.browse(ALICE, "PATCH", &uri, Some(patch)).await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.body);

    let who = whoami(&fx, raw).await;
    assert_eq!(permission_names(&who), issued);
    let next = issue_child(&fx, &lead, json!({"name": "later", "role_id": role["id"]})).await;
    assert_eq!(
        permission_names(&next.body),
        BTreeSet::from(["boards.read", "tasks.read"].map(str::to_string))
    );
}

fn child_record(fx: &Fixture, name: &str) -> ApiTokenRecord {
    fx.db
        .list_account_api_tokens(&fx.alice)
        .expect("list")
        .into_iter()
        .find(|token| token.name == name)
        .expect("child")
}

#[tokio::test]
async fn renaming_a_parent_token_should_leave_its_children_unchanged() {
    let fx = Fixture::new();
    let (parent, lead) = issuer_token(&fx, None, BoardAccess::All, None);
    let body = json!({"name": "live", "permissions": ["tasks.read"]});
    let made = issue_child(&fx, &lead, body).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let raw = made.body["raw_token"].as_str().expect("raw").to_string();
    let before = child_record(&fx, "live");

    let edit = TokenEdit {
        name: Some("renamed lead".to_string()),
        owner_integration: None,
    };
    let renamed = fx
        .db
        .account(&fx.alice)
        .edit_api_token(&parent.id, edit)
        .expect("edit")
        .expect("parent");
    assert_eq!(renamed.name, "renamed lead");

    let after = child_record(&fx, "live");
    assert_eq!(after.permissions, before.permissions);
    assert_eq!(after.boards, before.boards);
    assert_eq!(after.expires_at, before.expires_at);
    assert_eq!(after.child_lifetime_hours, before.child_lifetime_hours);
    assert_eq!(after.parent_id, before.parent_id);
    assert_eq!(
        after.parent_name.as_deref(),
        Some("lead"),
        "the child keeps the parent's name from when it was issued"
    );
    assert_eq!(
        permission_names(&whoami(&fx, &raw).await),
        permission_names(&made.body),
        "the child still authenticates with the same permissions"
    );

    let body = json!({"name": "later", "permissions": ["tasks.read"]});
    let next = issue_child(&fx, &lead, body).await;
    assert_eq!(next.status, StatusCode::OK, "{}", next.body);
    assert_eq!(child_record(&fx, "live").parent_id, before.parent_id);
}

#[tokio::test]
async fn unknown_role_should_be_refused_at_issue() {
    let fx = Fixture::new();
    let (_, lead) = issuer_token(&fx, None, BoardAccess::All, None);
    let bobs = fx
        .db
        .create_agent_role(
            fx.bob.as_str(),
            "planner",
            BTreeSet::from([Permission::TasksRead]),
            false,
        )
        .expect("role");
    let before = token_total(&fx);
    for role_id in ["missing", bobs.id.as_str()] {
        let body = json!({"name": "stray", "role_id": role_id});
        let refused = issue_child(&fx, &lead, body).await;
        assert_eq!(
            (refused.status, refused.code.as_deref()),
            (StatusCode::BAD_REQUEST, Some("unknown_role")),
            "{}",
            refused.body
        );
    }
    assert_eq!(token_total(&fx), before);
}

#[tokio::test]
async fn role_child_should_pass_the_child_checks_in_one_write() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let role_id = role["id"].as_str().expect("id");
    let now = chrono::Utc::now().timestamp();
    let issued = || {
        fx.db
            .agent_role(fx.alice.as_str(), role_id)
            .expect("role")
            .expect("row")
            .issued
    };
    issuer(&fx);
    let before = token_total(&fx);

    let mut orphan = child_as(&fx, "orphan");
    orphan.parent_id = Some("gone".to_string());
    let refused = fx
        .db
        .create_api_token_as_role(role_id, orphan, Hours::DEFAULT, now)
        .expect("refuse");
    assert_eq!(
        refused.map(|_| ()),
        Err(RoleTokenRefusal::Child(ChildTokenRefusal::ParentGone))
    );

    let refused = fx
        .db
        .create_api_token_as_role(
            role_id,
            child_as(&fx, "long"),
            Hours::new(2).expect("hours"),
            now,
        )
        .expect("refuse");
    assert_eq!(
        refused.map(|_| ()),
        Err(RoleTokenRefusal::Child(
            ChildTokenRefusal::LifetimeTooLong {
                allowed_hours: Hours::DEFAULT
            }
        ))
    );

    let (parentless, _) = new_api_token_record(&fx.alice, "parentless", AuthScope::Work, None);
    assert!(
        fx.db
            .create_api_token_as_role(role_id, parentless, Hours::DEFAULT, now)
            .is_err()
    );
    assert_eq!((issued(), token_total(&fx)), (0, before));

    let (first, _) = issue_as_at(&fx, &role, "first", now);
    assert_eq!(first.expires_at.map(|at| at - now), Some(3600));
    let refused = fx
        .db
        .create_api_token_as_role(role_id, child_as(&fx, "FIRST"), Hours::DEFAULT, now)
        .expect("refuse");
    assert_eq!(
        refused.map(|_| ()),
        Err(RoleTokenRefusal::Child(ChildTokenRefusal::NameTaken))
    );

    let mut grandchild = child_as(&fx, "grandchild");
    grandchild.parent_id = Some(first.id.clone());
    grandchild.permissions.insert(Permission::TokensIssue);
    let refused = fx
        .db
        .create_api_token_as_role(role_id, grandchild, Hours::DEFAULT, now)
        .expect("refuse");
    assert_eq!(
        refused.map(|_| ()),
        Err(RoleTokenRefusal::Child(ChildTokenRefusal::IssuerIsIssued))
    );
    assert_eq!(issued(), 1);
}

fn acting_task(fx: &Fixture) -> String {
    let column = fx
        .db
        .create_column(&fx.boards[ALICE], TEST_TODO_COLUMN, None)
        .expect("column");
    fx.db
        .create_task(&column, None, "Card", 1, None)
        .expect("task")
}

async fn act(raw: &str, fx: &Fixture, method: &str, uri: &str, body: Value) -> Reply {
    let bearer = format!("Bearer {raw}");
    call(
        &fx.app,
        method,
        uri,
        &[("authorization", &bearer)],
        Some(body),
    )
    .await
}

#[tokio::test]
async fn history_should_show_role_and_label() {
    let fx = Fixture::new();
    let task = acting_task(&fx);
    let role = fx.create(ALICE, "implementer").await;
    let (_, raw) = issue_as(&fx, &role, "impl-one");
    let uri = format!("/api/tasks/{task}/owner");
    let grab = json!({"name": "me", "ttl_seconds": 60});
    let reply = act(&raw, &fx, "POST", &uri, grab).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);

    let row = fx.db.task(&task).expect("read").expect("task");
    let event = row.history.last().expect("event");
    assert_eq!(event.stamp.role_id.as_deref(), role["id"].as_str());
    assert_eq!(event.stamp.role_name.as_deref(), Some("implementer"));
    assert_eq!(event.stamp.label.as_deref(), Some("agent-1"));
    assert_eq!(history_actor(event), "implementer (agent-1)");
    let json = serde_json::to_value(event).expect("json");
    assert_eq!(json["role_name"], "implementer");
    assert_eq!(json["label"], "agent-1");
}

#[tokio::test]
async fn comment_should_record_the_token_snapshot() {
    let fx = Fixture::new();
    let task = acting_task(&fx);
    let role = fx.create(ALICE, "implementer").await;
    let (record, raw) = issue_as(&fx, &role, "impl-one");
    let uri = format!("/api/tasks/{task}/comments");
    let reply = act(&raw, &fx, "POST", &uri, json!({"body": "done"})).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["role_id"], role["id"]);
    assert_eq!(reply.body["role_name"], "implementer");
    assert_eq!(reply.body["label"], "agent-1");

    let row = fx.db.task(&task).expect("read").expect("task");
    let comment = row.comments.last().expect("comment");
    assert_eq!(comment.stamp.role_name.as_deref(), Some("implementer"));
    assert_eq!(comment.stamp.label, record.stamp.label);
    let event = row.history.last().expect("event");
    assert_eq!(event.stamp.role_name.as_deref(), Some("implementer"));

    let modal = fx
        .bearer(ALICE, "GET", &format!("/api/tasks/{task}/modal"), None)
        .await;
    let html = modal.body.as_str().expect("html");
    assert!(html.contains(">via implementer</small>"), "{html}");
    assert!(
        html.contains("title=\"impl-one, agent-1, issued by issuer\""),
        "{html}"
    );
}

#[tokio::test]
async fn ten_implementer_tokens_should_each_comment_as_implementer_with_their_own_label() {
    let fx = Fixture::new();
    let task = acting_task(&fx);
    let role = fx.create(ALICE, "implementer").await;
    let uri = format!("/api/tasks/{task}/comments");
    for number in 1..=10 {
        let (_, raw) = issue_as(&fx, &role, &format!("impl-{number}"));
        let reply = act(&raw, &fx, "POST", &uri, json!({"body": "hi"})).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    }

    let row = fx.db.task(&task).expect("read").expect("task");
    let seen: Vec<(Option<&str>, Option<&str>)> = row
        .comments
        .iter()
        .map(|comment| {
            (
                comment.stamp.role_name.as_deref(),
                comment.stamp.label.as_deref(),
            )
        })
        .collect();
    let expected: Vec<String> = (1..=10).map(|number| format!("agent-{number}")).collect();
    assert_eq!(seen.len(), 10);
    for (found, label) in seen.iter().zip(&expected) {
        assert_eq!(*found, (Some("implementer"), Some(label.as_str())));
    }
}

#[tokio::test]
async fn time_entry_should_store_the_token_role_id() {
    let fx = Fixture::new();
    let task = acting_task(&fx);
    let role = fx.create(ALICE, "implementer").await;
    let (_, raw) = issue_as(&fx, &role, "impl-one");
    let uri = format!("/api/tasks/{task}/time");
    let entry = json!({"minutes": 5, "role": "reviewer"});
    let reply = act(&raw, &fx, "POST", &uri, entry).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let logged = &reply.body[0];
    assert_eq!(logged["role_id"], role["id"]);
    assert_eq!(logged["role_name"], "implementer");
    assert_eq!(logged["role"], "implementer");

    let rows = fx.db.list_entries(&task).expect("entries");
    assert_eq!(rows[0].role_id.as_deref(), role["id"].as_str());
    assert_eq!(rows[0].role_name.as_deref(), Some("implementer"));
}

#[tokio::test]
async fn log_time_should_store_the_reported_cost() {
    let fx = Fixture::new();
    let task = acting_task(&fx);
    let raw = &fx.tokens[ALICE];
    let uri = format!("/api/tasks/{task}/time");

    // Log an entry that reports its cost and tokens
    let entry = json!({
        "minutes": 5,
        "cost_usd": 0.000123,
        "input_tokens": 1200,
        "output_tokens": 3,
    });
    let reply = act(raw, &fx, "POST", &uri, entry).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body[0]["cost_usd"], 0.000123);
    assert_eq!(reply.body[0]["input_tokens"], 1200);
    assert_eq!(reply.body[0]["output_tokens"], 3);

    // The stored row holds the exact micros
    let rows = fx.db.list_entries(&task).expect("entries");
    assert_eq!(rows[0].cost_micros, Some(123));
    assert_eq!(rows[0].input_tokens, Some(1200));
    assert_eq!(rows[0].output_tokens, Some(3));

    // An entry that reports nothing answers none of the keys
    let reply = act(raw, &fx, "POST", &uri, json!({"minutes": 5})).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let plain = fx
        .db
        .list_entries(&task)
        .expect("entries")
        .into_iter()
        .find(|row| row.cost_micros.is_none())
        .expect("entry without a report");
    assert_eq!((plain.input_tokens, plain.output_tokens), (None, None));
    let shown = reply
        .body
        .as_array()
        .expect("entries")
        .iter()
        .find(|item| item["id"] == plain.id)
        .expect("shown");
    for key in ["cost_usd", "input_tokens", "output_tokens"] {
        assert!(shown.get(key).is_none(), "{key}");
    }
}

#[tokio::test]
async fn log_time_should_refuse_a_negative_cost() {
    let fx = Fixture::new();
    let task = acting_task(&fx);
    let raw = &fx.tokens[ALICE];
    let uri = format!("/api/tasks/{task}/time");
    let refused = [
        (
            json!({"minutes": 5, "cost_usd": -0.01}),
            "cost_usd must be between 0 and 10000",
        ),
        (
            json!({"minutes": 5, "cost_usd": 10000.01}),
            "cost_usd must be between 0 and 10000",
        ),
        (
            json!({"minutes": 5, "cost_usd": 0.0000001}),
            "cost_usd must have at most 6 decimal places",
        ),
        (
            json!({"minutes": 5, "input_tokens": -1}),
            "input_tokens must be between 0 and 1000000000000",
        ),
        (
            json!({"minutes": 5, "input_tokens": 1_000_000_000_001_i64}),
            "input_tokens must be between 0 and 1000000000000",
        ),
        (
            json!({"minutes": 5, "output_tokens": -1}),
            "output_tokens must be between 0 and 1000000000000",
        ),
        (
            json!({"minutes": 5, "output_tokens": 1_000_000_000_001_i64}),
            "output_tokens must be between 0 and 1000000000000",
        ),
    ];
    for (body, message) in refused {
        let reply = act(raw, &fx, "POST", &uri, body.clone()).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            reply.body.to_string().contains(message),
            "{body}: {}",
            reply.body
        );
    }
    assert!(fx.db.list_entries(&task).expect("entries").is_empty());

    let edge = json!({
        "minutes": 5,
        "cost_usd": 10000,
        "input_tokens": 1_000_000_000_000_i64,
        "output_tokens": 0,
    });
    let reply = act(raw, &fx, "POST", &uri, edge).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
}

#[tokio::test]
async fn roleless_token_should_keep_the_free_text_role() {
    let fx = Fixture::new();
    let task = acting_task(&fx);
    let raw = &fx.tokens[ALICE];

    let grab = json!({"name": "me", "ttl_seconds": 60, "role": "reviewer"});
    let uri = format!("/api/tasks/{task}/owner");
    let reply = act(raw, &fx, "POST", &uri, grab).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["role"], "reviewer");

    let uri = format!("/api/tasks/{task}/time");
    let reply = act(
        raw,
        &fx,
        "POST",
        &uri,
        json!({"minutes": 5, "role": "tester"}),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body[0]["role"], "tester");
    assert!(reply.body[0].get("role_id").is_none());

    let uri = format!("/api/tasks/{task}/comments");
    let reply = act(raw, &fx, "POST", &uri, json!({"body": "plain"})).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert!(reply.body.get("role_name").is_none());
    assert!(reply.body.get("label").is_none());
    let row = fx.db.task(&task).expect("read").expect("task");
    let event = row.history.last().expect("event");
    assert_eq!(event.stamp.role_name, None);
    assert_eq!(history_actor(event), "api-token (agent)");
}

fn lead_bearer(fx: &Fixture, boards: &[&str]) -> String {
    let (mut record, raw) = new_api_token_record(&fx.alice, "lead", AuthScope::Provision, None);
    record.boards = BoardAccess::Only(boards.iter().map(|id| (*id).to_string()).collect());
    fx.db.create_api_token(&record).expect("token");
    format!("Bearer {raw}")
}

fn issue_on(fx: &Fixture, role: &Value, name: &str, boards: &[&str]) -> ApiTokenRecord {
    let parent = issuer(fx);
    let (mut record, _) = new_api_token_record(&fx.alice, name, AuthScope::Work, None);
    record.parent_id = Some(parent.id);
    record.parent_name = Some(parent.name);
    record.boards = BoardAccess::Only(boards.iter().map(|id| (*id).to_string()).collect());
    let role_id = role["id"].as_str().expect("role id");
    let now = chrono::Utc::now().timestamp();
    fx.db
        .create_api_token_as_role(role_id, record, Hours::DEFAULT, now)
        .expect("issue")
        .expect("role")
}

#[must_use]
fn live_names(fx: &Fixture) -> BTreeSet<String> {
    fx.db
        .list_account_api_tokens(&fx.alice)
        .expect("list")
        .into_iter()
        .map(|token| token.name)
        .collect()
}

struct RoleTokens {
    role_id: String,
    other: String,
}

#[must_use]
fn names(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|name| (*name).to_string()).collect()
}

async fn role_with_tokens(fx: &Fixture) -> RoleTokens {
    let other = fx.db.create_board(&fx.alice, "Other").expect("board");
    let role = fx.create(ALICE, "implementer").await;
    let role_id = role["id"].as_str().expect("id").to_string();
    for board in [&fx.boards[ALICE], &other] {
        assert!(
            fx.db
                .grant_agent_role(fx.alice.as_str(), &role_id, board)
                .expect("grant")
        );
    }
    let first = &fx.boards[ALICE];
    let on_first = issue_on(fx, &role, "on-first", &[first]);
    issue_on(fx, &role, "on-other", &[&other]);
    issue_on(fx, &role, "on-both", &[first, &other]);
    let (mut child, _) = new_api_token_record(&fx.alice, "child", AuthScope::Work, None);
    child.parent_id = Some(on_first.id);
    child.expires_at = on_first.expires_at;
    fx.db.create_api_token(&child).expect("child");
    RoleTokens { role_id, other }
}

#[tokio::test]
async fn grant_revoke_should_end_the_role_tokens_on_that_board_and_their_children() {
    let fx = Fixture::new();
    let held = role_with_tokens(&fx).await;
    let uri = format!(
        "/api/v1/agent-roles/{}/boards/{}",
        held.role_id, fx.boards[ALICE]
    );
    let revoked = fx.browse(ALICE, "DELETE", &uri, None).await;
    assert_eq!(revoked.status, StatusCode::OK, "{}", revoked.body);
    assert_eq!(revoked.body, json!({"revoked": 3}));
    assert_eq!(
        live_names(&fx),
        names(&["agent", "issuer", "on-other"]),
        "only the token on the other board stays"
    );
    let role = fx
        .bearer(
            ALICE,
            "GET",
            &format!("/api/v1/agent-roles/{}", held.role_id),
            None,
        )
        .await;
    assert_eq!(role.body["boards"], json!([held.other]));

    let again = fx.browse(ALICE, "DELETE", &uri, None).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND, "{}", again.body);
}

#[tokio::test]
async fn grant_revoke_by_a_lead_should_reach_only_boards_it_holds() {
    let fx = Fixture::new();
    let held = role_with_tokens(&fx).await;
    let lead = lead_bearer(&fx, &[&fx.boards[ALICE]]);
    let refused = call(
        &fx.app,
        "DELETE",
        &format!("/api/v1/agent-roles/{}/boards/{}", held.role_id, held.other),
        &[("authorization", &lead)],
        None,
    )
    .await;
    assert_exceeds_grant(&refused);
    assert_eq!(
        live_names(&fx),
        names(&[
            "agent", "child", "issuer", "lead", "on-both", "on-first", "on-other"
        ])
    );

    let revoked = call(
        &fx.app,
        "DELETE",
        &format!(
            "/api/v1/agent-roles/{}/boards/{}",
            held.role_id, fx.boards[ALICE]
        ),
        &[("authorization", &lead)],
        None,
    )
    .await;
    assert_eq!(revoked.status, StatusCode::OK, "{}", revoked.body);
    assert_eq!(revoked.body, json!({"revoked": 3}));
}

#[tokio::test]
async fn board_token_revoke_should_keep_the_grant() {
    let fx = Fixture::new();
    let held = role_with_tokens(&fx).await;
    let lead = lead_bearer(&fx, &[&fx.boards[ALICE]]);
    let uri = format!(
        "/api/v1/agent-roles/{}/boards/{}/revoke-tokens",
        held.role_id, fx.boards[ALICE]
    );
    let revoked = call(&fx.app, "POST", &uri, &[("authorization", &lead)], None).await;
    assert_eq!(revoked.status, StatusCode::OK, "{}", revoked.body);
    assert_eq!(revoked.body, json!({"revoked": 3}));
    assert_eq!(
        live_names(&fx),
        names(&["agent", "issuer", "lead", "on-other"])
    );
    let role = fx
        .bearer(
            ALICE,
            "GET",
            &format!("/api/v1/agent-roles/{}", held.role_id),
            None,
        )
        .await;
    assert_eq!(role.body["boards"].as_array().map(Vec::len), Some(2));

    let outside = format!(
        "/api/v1/agent-roles/{}/boards/{}/revoke-tokens",
        held.role_id, held.other
    );
    let refused = call(&fx.app, "POST", &outside, &[("authorization", &lead)], None).await;
    assert_exceeds_grant(&refused);
}

#[tokio::test]
async fn role_wide_revoke_should_end_the_role_tokens_on_the_boards_a_token_holds() {
    let fx = Fixture::new();
    let held = role_with_tokens(&fx).await;
    let lead = lead_bearer(&fx, &[&fx.boards[ALICE], &held.other]);
    let uri = format!("/api/v1/agent-roles/{}/revoke-tokens", held.role_id);

    let revoked = call(&fx.app, "POST", &uri, &[("authorization", &lead)], None).await;

    assert_eq!(revoked.status, StatusCode::OK, "{}", revoked.body);
    assert_eq!(revoked.body, json!({"revoked": 4}));
    assert_eq!(live_names(&fx), names(&["agent", "issuer", "lead"]));
    let role = fx
        .bearer(
            ALICE,
            "GET",
            &format!("/api/v1/agent-roles/{}", held.role_id),
            None,
        )
        .await;
    assert_eq!(role.body["boards"].as_array().map(Vec::len), Some(2));
}

#[tokio::test]
async fn role_wide_revoke_should_leave_tokens_on_boards_the_caller_lacks() {
    let fx = Fixture::new();
    let held = role_with_tokens(&fx).await;
    let lead = lead_bearer(&fx, &[&fx.boards[ALICE]]);
    let uri = format!("/api/v1/agent-roles/{}/revoke-tokens", held.role_id);

    let revoked = call(&fx.app, "POST", &uri, &[("authorization", &lead)], None).await;

    assert_eq!(revoked.status, StatusCode::OK, "{}", revoked.body);
    assert_eq!(revoked.body, json!({"revoked": 3}));
    assert_eq!(
        live_names(&fx),
        names(&["agent", "issuer", "lead", "on-other"]),
        "the token that reaches only the other board stays live"
    );
}

#[tokio::test]
async fn role_wide_revoke_should_refuse_a_token_without_roles_grant() {
    let fx = Fixture::new();
    let held = role_with_tokens(&fx).await;
    let work = work_bearer(&fx);
    let before = live_names(&fx);
    let uri = format!("/api/v1/agent-roles/{}/revoke-tokens", held.role_id);

    let refused = call(&fx.app, "POST", &uri, &[("authorization", &work)], None).await;

    assert_eq!(
        (refused.status, refused.code.as_deref()),
        (StatusCode::FORBIDDEN, Some("permission_denied")),
        "{}",
        refused.body
    );
    assert_eq!(
        refused.body["permission"], "roles.grant",
        "{}",
        refused.body
    );
    assert_eq!(live_names(&fx), before);
}

#[tokio::test]
async fn role_wide_revoke_should_end_every_role_token_for_the_owner_session_and_keep_the_role() {
    let fx = Fixture::new();
    let held = role_with_tokens(&fx).await;
    let uri = format!("/api/v1/agent-roles/{}/revoke-tokens", held.role_id);

    let foreign = fx.browse(BOB, "POST", &uri, None).await;
    assert_eq!(foreign.status, StatusCode::NOT_FOUND, "{}", foreign.body);
    assert_eq!(
        live_names(&fx),
        names(&[
            "agent", "child", "issuer", "on-both", "on-first", "on-other"
        ])
    );

    let revoked = fx.browse(ALICE, "POST", &uri, None).await;
    assert_eq!(revoked.status, StatusCode::OK, "{}", revoked.body);
    assert_eq!(revoked.body, json!({"revoked": 4}));
    assert_eq!(live_names(&fx), names(&["agent", "issuer"]));
    let role = fx
        .bearer(
            ALICE,
            "GET",
            &format!("/api/v1/agent-roles/{}", held.role_id),
            None,
        )
        .await;
    assert_eq!(role.body["boards"].as_array().map(Vec::len), Some(2));
}

fn work_bearer(fx: &Fixture) -> String {
    let (record, raw) = new_api_token_record(
        &fx.alice,
        &format!("work-{}", uuid::Uuid::new_v4()),
        AuthScope::Work,
        None,
    );
    fx.db.create_api_token(&record).expect("token");
    format!("Bearer {raw}")
}

#[tokio::test]
async fn lead_should_create_standard_roles_and_grant_held_boards() {
    let fx = Fixture::new();
    let lead = lead_bearer(&fx, &[&fx.boards[ALICE]]);
    let body = json!({"boards": [fx.boards[ALICE]]});
    let reply = call(
        &fx.app,
        "POST",
        STANDARD_ROLES_URI,
        &[("authorization", &lead)],
        Some(body),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["created"], json!(standard_names()));
    for role in reply.body["roles"].as_array().expect("roles") {
        assert_eq!(role["boards"], json!([fx.boards[ALICE]]), "{role}");
    }
    let lead_role = reply.body["roles"][STANDARD_ROLES.len() - 1]["permissions"]
        .as_array()
        .expect("permissions");
    assert!(lead_role.contains(&json!("roles.grant")));
}

#[tokio::test]
async fn lead_should_grant_a_held_board_and_not_one_it_lacks() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let id = role["id"].as_str().expect("id");
    let second = fx.db.create_board(&fx.alice, "Second").expect("board");
    let lead = lead_bearer(&fx, &[&fx.boards[ALICE]]);

    let uri = format!("/api/v1/agent-roles/{id}/boards/{}", fx.boards[ALICE]);
    let granted = call(&fx.app, "PUT", &uri, &[("authorization", &lead)], None).await;
    assert_eq!(granted.status, StatusCode::OK, "{}", granted.body);
    assert_eq!(granted.body["boards"], json!([fx.boards[ALICE]]));

    let uri = format!("/api/v1/agent-roles/{id}/boards/{second}");
    let refused = call(&fx.app, "PUT", &uri, &[("authorization", &lead)], None).await;
    assert_exceeds_grant(&refused);
    let after = fx
        .bearer(ALICE, "GET", &format!("/api/v1/agent-roles/{id}"), None)
        .await;
    assert_eq!(after.body["boards"], json!([fx.boards[ALICE]]));
}

#[tokio::test]
async fn work_token_should_be_refused_both_grant_routes_naming_roles_grant() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let id = role["id"].as_str().expect("id");
    let work = work_bearer(&fx);
    let grant = format!("/api/v1/agent-roles/{id}/boards/{}", fx.boards[ALICE]);
    let body = json!({"boards": [fx.boards[ALICE]]});
    for (method, uri, body) in [
        ("POST", STANDARD_ROLES_URI, Some(body)),
        ("PUT", grant.as_str(), None),
    ] {
        let refused = call(&fx.app, method, uri, &[("authorization", &work)], body).await;
        assert_eq!(
            (refused.status, refused.code.as_deref()),
            (StatusCode::FORBIDDEN, Some("permission_denied")),
            "{method} {uri}: {}",
            refused.body
        );
        assert_eq!(
            refused.body["permission"], "roles.grant",
            "{}",
            refused.body
        );
    }
    let after = fx
        .bearer(ALICE, "GET", &format!("/api/v1/agent-roles/{id}"), None)
        .await;
    assert_eq!(after.body["boards"], json!([]));
}

#[tokio::test]
async fn lead_should_not_create_or_edit_a_role() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let uri = format!("/api/v1/agent-roles/{}", role["id"].as_str().expect("id"));
    let lead = lead_bearer(&fx, &[&fx.boards[ALICE]]);
    let create = json!({"name": "sneaky", "permissions": ["tasks.read"]});
    for (method, uri, body) in [
        ("POST", "/api/v1/agent-roles", Some(create)),
        ("PATCH", uri.as_str(), Some(json!({"name": "renamed"}))),
    ] {
        let refused = call(&fx.app, method, uri, &[("authorization", &lead)], body).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{method} {uri}");
    }
    let after = fx.browse(ALICE, "GET", &uri, None).await;
    assert_eq!(after.body, role);
}

#[tokio::test]
async fn role_delete_should_need_the_owner_session_and_remove_the_role_and_its_tokens() {
    let fx = Fixture::new();
    let held = role_with_tokens(&fx).await;
    let uri = format!("/api/v1/agent-roles/{}", held.role_id);
    let lead = lead_bearer(&fx, &[&fx.boards[ALICE]]);
    let by_lead = call(&fx.app, "DELETE", &uri, &[("authorization", &lead)], None).await;
    assert_eq!(
        (by_lead.status, by_lead.code.as_deref()),
        (StatusCode::FORBIDDEN, Some("permission_denied")),
        "{}",
        by_lead.body
    );
    let refused = fx.bearer(ALICE, "DELETE", &uri, None).await;
    assert_eq!(
        (refused.status, refused.code.as_deref()),
        (StatusCode::FORBIDDEN, Some("session_required")),
        "{}",
        refused.body
    );
    assert_eq!(live_names(&fx).len(), 7);

    let foreign = fx.browse(BOB, "DELETE", &uri, None).await;
    assert_eq!(foreign.status, StatusCode::NOT_FOUND, "{}", foreign.body);
    assert_eq!(live_names(&fx).len(), 7);

    let deleted = fx.browse(ALICE, "DELETE", &uri, None).await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    assert_eq!(deleted.body, json!({"deleted": held.role_id, "revoked": 4}));
    assert_eq!(live_names(&fx), names(&["agent", "issuer", "lead"]));
    let gone = fx.bearer(ALICE, "GET", &uri, None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND, "{}", gone.body);
    let again = fx.browse(ALICE, "DELETE", &uri, None).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND, "{}", again.body);
}

#[tokio::test]
async fn role_delete_should_keep_the_role_name_on_history_comments_and_time_entries() {
    let fx = Fixture::new();
    let task = acting_task(&fx);
    let role = fx.create(ALICE, "implementer").await;
    let (_, raw) = issue_as(&fx, &role, "impl-one");
    let grab = json!({"name": "me", "ttl_seconds": 60});
    let grab_uri = format!("/api/tasks/{task}/owner");
    let grabbed = act(&raw, &fx, "POST", &grab_uri, grab).await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    let comment = json!({"body": "done"});
    let comment_uri = format!("/api/tasks/{task}/comments");
    let said = act(&raw, &fx, "POST", &comment_uri, comment).await;
    assert_eq!(said.status, StatusCode::OK, "{}", said.body);
    let entry = json!({"minutes": 5});
    let time_uri = format!("/api/tasks/{task}/time");
    let logged = act(&raw, &fx, "POST", &time_uri, entry).await;
    assert_eq!(logged.status, StatusCode::OK, "{}", logged.body);

    let uri = format!("/api/v1/agent-roles/{}", role["id"].as_str().expect("id"));
    let deleted = fx.browse(ALICE, "DELETE", &uri, None).await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    assert_eq!(deleted.body["revoked"], 1);
    assert!(live_names(&fx).iter().all(|name| name != "impl-one"));

    let row = fx.db.task(&task).expect("read").expect("task");
    let stamped = row
        .history
        .iter()
        .filter(|event| event.stamp.role_name.is_some())
        .count();
    assert!(stamped >= 2, "{stamped}");
    assert!(
        row.history
            .iter()
            .filter(|event| event.stamp.role_name.is_some())
            .all(|event| event.stamp.role_name.as_deref() == Some("implementer"))
    );
    let comment = row.comments.last().expect("comment");
    assert_eq!(comment.stamp.role_name.as_deref(), Some("implementer"));
    let rows = fx.db.list_entries(&task).expect("entries");
    assert_eq!(rows[0].role_name.as_deref(), Some("implementer"));

    let modal = fx
        .bearer(ALICE, "GET", &format!("/api/tasks/{task}/modal"), None)
        .await;
    let html = modal.body.as_str().expect("html");
    assert!(html.contains(">via implementer</small>"), "{html}");
}

#[tokio::test]
async fn create_token_should_refuse_a_name_another_token_holds() {
    let fx = Fixture::new();
    let first = post_token(
        &fx,
        ALICE,
        json!({"name": "lead", "permissions": ["tasks.read"]}),
    )
    .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    let again = post_token(
        &fx,
        ALICE,
        json!({"name": "LEAD", "permissions": ["tasks.read"]}),
    )
    .await;
    assert_eq!(again.status, StatusCode::CONFLICT, "{}", again.body);
    let stored = fx.db.list_account_api_tokens(&fx.alice).expect("list");
    let leads = stored
        .iter()
        .filter(|token| token.name.eq_ignore_ascii_case("lead"))
        .count();
    assert_eq!(leads, 1);
}

#[tokio::test]
async fn create_token_as_role_should_refuse_a_taken_name() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let plain = post_token(
        &fx,
        ALICE,
        json!({"name": "lead", "permissions": ["tasks.read"]}),
    )
    .await;
    assert_eq!(plain.status, StatusCode::OK, "{}", plain.body);
    let clash = post_token(
        &fx,
        ALICE,
        json!({
            "name": "Lead",
            "role_id": role["id"],
            "permissions": ["tasks.read"],
        }),
    )
    .await;
    assert_eq!(clash.status, StatusCode::CONFLICT, "{}", clash.body);
    let made = post_token(
        &fx,
        ALICE,
        json!({
            "name": "planner",
            "role_id": role["id"],
            "permissions": ["tasks.read"],
        }),
    )
    .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
}

#[tokio::test]
async fn token_create_route_should_answer_409_on_a_taken_name() {
    let fx = Fixture::new();
    let first = post_token(
        &fx,
        ALICE,
        json!({"name": "lead", "permissions": ["tasks.read"]}),
    )
    .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    let again = post_token(
        &fx,
        ALICE,
        json!({"name": "lead", "permissions": ["tasks.read"]}),
    )
    .await;
    assert_eq!(again.status, StatusCode::CONFLICT, "{}", again.body);
    let spec = fx.browse(ALICE, "GET", "/api/v1/openapi.json", None).await;
    let responses = &spec.body["paths"]["/api/v1/auth/tokens"]["post"]["responses"];
    assert!(
        responses["409"]["description"]
            .as_str()
            .is_some_and(|text| text.contains("Another token of the account has the name")),
        "{}",
        spec.body
    );
}

#[tokio::test]
async fn browser_token_should_issue_as_a_role_within_its_template() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let body = json!({
        "name": "made",
        "role_id": role["id"],
        "permissions": ["tasks.read"],
    });
    let made = post_token(&fx, ALICE, body).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let token = listed_token(&fx, made.body["id"].as_str().expect("id")).await;
    assert_eq!(token["role_name"], "planner");
    assert_eq!(token["label"], "agent-1");
    let stored = fx.db.list_account_api_tokens(&fx.alice).expect("list");
    let stored = stored
        .iter()
        .find(|record| record.id == made.body["id"])
        .expect("stored");
    assert_eq!(stored.stamp.role_id.as_deref(), role["id"].as_str());

    let whole = post_token(&fx, ALICE, json!({"name": "whole", "role_id": role["id"]})).await;
    assert_eq!(whole.status, StatusCode::OK, "{}", whole.body);
    let mut held: Vec<&str> = whole.body["permissions"]
        .as_array()
        .expect("permissions")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    held.sort_unstable();
    assert_eq!(held, ["boards.read", "tasks.claim", "tasks.read"]);
    assert_eq!(whole.body["label"], "agent-2");
}

#[tokio::test]
async fn browser_token_should_refuse_a_role_it_cannot_honor() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let above = post_token(
        &fx,
        ALICE,
        json!({"name": "above", "role_id": role["id"], "preset": "admin"}),
    )
    .await;
    assert_exceeds_grant(&above);

    for (who, id) in [(ALICE, json!("no-such-role")), (BOB, role["id"].clone())] {
        let unknown = post_token(
            &fx,
            who,
            json!({"name": "stray", "role_id": id, "preset": "read"}),
        )
        .await;
        assert_eq!(
            (unknown.status, unknown.code.as_deref()),
            (StatusCode::BAD_REQUEST, Some("unknown_role")),
            "{}",
            unknown.body
        );
    }
    assert_eq!(token_total(&fx), 1, "only the fixture's own token exists");
}

async fn role_without_boards_read(fx: &Fixture) -> Value {
    let body = json!({"name": "reader", "permissions": ["tasks.read", "comments.read"]});
    let made = fx
        .browse(ALICE, "POST", "/api/v1/agent-roles", Some(body))
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    made.body
}

#[tokio::test]
async fn browser_token_as_a_role_should_always_hold_the_required_permissions() {
    let fx = Fixture::new();
    let role = role_without_boards_read(&fx).await;
    let picker = json!({
        "name": "picked",
        "role_id": role["id"],
        "permissions": ["tasks.read", "comments.read", "boards.read"],
    });
    let made = post_token(&fx, ALICE, picker).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert!(permission_names(&made.body).contains("boards.read"));
    let token = listed_token(&fx, made.body["id"].as_str().expect("id")).await;
    assert_eq!(token["role_name"], "reader");

    let bare = json!({"name": "bare", "role_id": role["id"]});
    let made = post_token(&fx, ALICE, bare).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert_eq!(
        permission_names(&made.body),
        BTreeSet::from(["boards.read", "comments.read", "tasks.read"].map(str::to_string))
    );

    let extra = json!({
        "name": "extra",
        "role_id": role["id"],
        "permissions": ["tasks.read", "boards.read", "tasks.claim"],
    });
    let refused = post_token(&fx, ALICE, extra).await;
    assert_exceeds_grant(&refused);
}

#[tokio::test]
async fn child_as_a_role_should_get_a_required_permission_only_the_issuer_holds() {
    let fx = Fixture::new();
    let role = role_without_boards_read(&fx).await;
    let id = role["id"].as_str().expect("id");
    let uri = format!("/api/v1/agent-roles/{id}/boards/{}", fx.boards[ALICE]);
    let granted = fx.bearer(ALICE, "PUT", &uri, None).await;
    assert_eq!(granted.status, StatusCode::OK, "{}", granted.body);

    let (_, lead) = issuer_token(
        &fx,
        Some(&[
            Permission::TokensIssue,
            Permission::TasksRead,
            Permission::CommentsRead,
            Permission::BoardsRead,
        ]),
        BoardAccess::All,
        None,
    );
    let body = json!({"name": "with", "role_id": role["id"]});
    let child = issue_child(&fx, &lead, body).await;
    assert_eq!(child.status, StatusCode::OK, "{}", child.body);
    assert!(permission_names(&child.body).contains("boards.read"));

    let (_, narrow) = issuer_token(
        &fx,
        Some(&[Permission::TokensIssue, Permission::TasksRead]),
        BoardAccess::All,
        None,
    );
    let body = json!({"name": "without", "role_id": role["id"]});
    let child = issue_child(&fx, &narrow, body).await;
    assert_eq!(child.status, StatusCode::OK, "{}", child.body);
    assert_eq!(
        permission_names(&child.body),
        BTreeSet::from(["tasks.read".to_string()])
    );
    let body = json!({
        "name": "asks",
        "role_id": role["id"],
        "permissions": ["tasks.read", "boards.read"],
    });
    assert_exceeds_grant(&issue_child(&fx, &narrow, body).await);
}

#[tokio::test]
async fn child_as_a_role_should_be_refused_when_the_caller_shares_only_a_required_permission() {
    let fx = Fixture::new();
    let role = role_without_boards_read(&fx).await;
    let id = role["id"].as_str().expect("id");
    let uri = format!("/api/v1/agent-roles/{id}/boards/{}", fx.boards[ALICE]);
    let granted = fx.bearer(ALICE, "PUT", &uri, None).await;
    assert_eq!(granted.status, StatusCode::OK, "{}", granted.body);
    let (_, caller) = issuer_token(
        &fx,
        Some(&[Permission::TokensIssue, Permission::BoardsRead]),
        BoardAccess::All,
        None,
    );
    let before = token_total(&fx);
    let body = json!({"name": "idle", "role_id": role["id"]});
    assert_exceeds_grant(&issue_child(&fx, &caller, body).await);
    assert_eq!(token_total(&fx), before);
}

#[tokio::test]
async fn child_as_a_boards_read_only_role_should_hold_boards_read() {
    let fx = Fixture::new();
    let body = json!({"name": "viewer", "permissions": ["boards.read"]});
    let made = fx
        .browse(ALICE, "POST", "/api/v1/agent-roles", Some(body))
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let id = made.body["id"].as_str().expect("id");
    let uri = format!("/api/v1/agent-roles/{id}/boards/{}", fx.boards[ALICE]);
    let granted = fx.bearer(ALICE, "PUT", &uri, None).await;
    assert_eq!(granted.status, StatusCode::OK, "{}", granted.body);
    let (_, lead) = issuer_token(&fx, None, BoardAccess::All, None);
    let child = issue_child(&fx, &lead, json!({"name": "view", "role_id": id})).await;
    assert_eq!(child.status, StatusCode::OK, "{}", child.body);
    assert_eq!(
        permission_names(&child.body),
        BTreeSet::from(["boards.read".to_string()])
    );
}

#[tokio::test]
async fn child_as_a_role_should_narrow_to_a_listed_required_permission() {
    let fx = Fixture::new();
    let body = json!({"name": "reader", "permissions": ["tasks.read"]});
    let made = fx
        .browse(ALICE, "POST", "/api/v1/agent-roles", Some(body))
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let id = made.body["id"].as_str().expect("id");
    let uri = format!("/api/v1/agent-roles/{id}/boards/{}", fx.boards[ALICE]);
    let granted = fx.bearer(ALICE, "PUT", &uri, None).await;
    assert_eq!(granted.status, StatusCode::OK, "{}", granted.body);
    let (_, caller) = issuer_token(
        &fx,
        Some(&[
            Permission::TokensIssue,
            Permission::TasksRead,
            Permission::BoardsRead,
        ]),
        BoardAccess::All,
        None,
    );
    let body = json!({"name": "narrow", "role_id": id, "permissions": ["boards.read"]});
    let child = issue_child(&fx, &caller, body).await;
    assert_eq!(child.status, StatusCode::OK, "{}", child.body);
    assert_eq!(
        permission_names(&child.body),
        BTreeSet::from(["boards.read".to_string()])
    );
}

#[tokio::test]
async fn child_as_a_role_should_refuse_a_bad_preset_before_an_empty_cut() {
    let fx = Fixture::new();
    let role = role_without_boards_read(&fx).await;
    let (_, caller) = issuer_token(
        &fx,
        Some(&[Permission::TokensIssue, Permission::BoardsRead]),
        BoardAccess::All,
        None,
    );
    let body = json!({"name": "bad", "role_id": role["id"], "preset": "nonsense"});
    let reply = issue_child(&fx, &caller, body).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
}

fn issue_holding(fx: &Fixture, role: &Value, name: &str) -> (ApiTokenRecord, String) {
    let parent = issuer(fx);
    let (mut record, raw) = new_api_token_record(&fx.alice, name, AuthScope::Work, None);
    record.parent_id = Some(parent.id);
    record.parent_name = Some(parent.name);
    record.permissions = permission_names(role)
        .iter()
        .map(|name| Permission::named(name).expect("permission"))
        .collect();
    let role_id = role["id"].as_str().expect("role id");
    let now = chrono::Utc::now().timestamp();
    let stored = fx
        .db
        .create_api_token_as_role(role_id, record, Hours::DEFAULT, now)
        .expect("issue")
        .expect("role");
    (stored, raw)
}

#[must_use]
fn column_of(fx: &Fixture, task: &str) -> String {
    fx.db
        .task(task)
        .expect("read")
        .expect("task")
        .column_id
        .clone()
}

#[must_use]
fn labels_of(fx: &Fixture, task: &str) -> Vec<String> {
    fx.db
        .task(task)
        .expect("read")
        .expect("task")
        .labels
        .clone()
}

#[tokio::test]
async fn implementer_should_escalate_a_card_to_the_lead_in_one_write() {
    let fx = Fixture::new();
    let task = acting_task(&fx);
    let role = standard_role(&fx, "implementer").await;
    let (record, raw) = issue_holding(&fx, &role, "impl-one");
    assert!(!record.permissions.contains(&Permission::TasksEdit));
    fx.db
        .set_task_labels(&task, &["keep".to_string(), "needs:planner".to_string()])
        .expect("labels");
    let before = column_of(&fx, &task);
    let uri = format!("/api/tasks/{task}/escalate");
    let body = json!({"tier": "lead", "reason": "Stuck on the migration"});
    let reply = act(&raw, &fx, "POST", &uri, body).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["kind"], "blocked");
    assert_eq!(reply.body["body"], "Stuck on the migration");
    assert_eq!(reply.body["role_name"], "implementer");

    let row = fx.db.task(&task).expect("read").expect("task");
    assert_eq!(row.labels, ["keep", "needs:lead"]);
    assert_eq!(row.column_id, before);
    assert_eq!(row.comments.len(), 1);
    assert_eq!(row.comments[0].kind.as_deref(), Some("blocked"));
    let events: Vec<_> = row.history.iter().rev().take(2).collect();
    assert_eq!(events[0].kind, HistoryKind::LabelsUpdated);
    assert_eq!(events[1].kind, HistoryKind::CommentAdded);
    assert!(
        events
            .iter()
            .all(|event| event.stamp.role_name.as_deref() == Some("implementer"))
    );
}

#[tokio::test]
async fn escalate_should_set_the_planner_tier_and_drop_the_lead_one() {
    let fx = Fixture::new();
    let task = acting_task(&fx);
    let role = standard_role(&fx, "reviewer").await;
    let (_, raw) = issue_holding(&fx, &role, "rev-one");
    fx.db
        .set_task_labels(&task, &["needs:lead".to_string()])
        .expect("labels");
    let uri = format!("/api/tasks/{task}/escalate");
    let body = json!({"tier": "planner", "reason": "The outcome is wrong"});
    let reply = act(&raw, &fx, "POST", &uri, body).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(labels_of(&fx, &task), ["needs:planner"]);

    let again = json!({"tier": "planner", "reason": "Still wrong"});
    let reply = act(&raw, &fx, "POST", &uri, again).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(labels_of(&fx, &task), ["needs:planner"]);
    let row = fx.db.task(&task).expect("read").expect("task");
    assert_eq!(row.comments.len(), 2);
}

#[tokio::test]
async fn escalate_should_log_one_labels_event_with_the_old_and_new_labels() {
    let fx = Fixture::new();
    let task = acting_task(&fx);
    let role = standard_role(&fx, "reviewer").await;
    let (_, raw) = issue_holding(&fx, &role, "rev-one");
    fx.db
        .set_task_labels(&task, &["needs:lead".to_string()])
        .expect("labels");
    let uri = format!("/api/tasks/{task}/escalate");
    let body = json!({"tier": "planner", "reason": "The outcome is wrong"});
    let reply = act(&raw, &fx, "POST", &uri, body).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);

    let row = fx.db.task(&task).expect("read").expect("task");
    let labels_events: Vec<_> = row
        .history
        .iter()
        .filter(|event| event.kind == HistoryKind::LabelsUpdated)
        .collect();
    assert_eq!(labels_events.len(), 1);
    assert_eq!(labels_events[0].from.as_deref(), Some("needs:lead"));
    assert_eq!(labels_events[0].to.as_deref(), Some("needs:planner"));

    let again = json!({"tier": "planner", "reason": "Still wrong"});
    let reply = act(&raw, &fx, "POST", &uri, again).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let row = fx.db.task(&task).expect("read").expect("task");
    let labels_events = row
        .history
        .iter()
        .filter(|event| event.kind == HistoryKind::LabelsUpdated)
        .count();
    assert_eq!(labels_events, 1);
}

#[tokio::test]
async fn escalate_should_refuse_a_bad_tier_or_reason_and_write_nothing() {
    let fx = Fixture::new();
    let task = acting_task(&fx);
    let role = standard_role(&fx, "implementer").await;
    let (_, raw) = issue_holding(&fx, &role, "impl-one");
    let uri = format!("/api/tasks/{task}/escalate");
    let long = "x".repeat(5001);
    for body in [
        json!({"tier": "human", "reason": "why"}),
        json!({"tier": "Lead", "reason": "why"}),
        json!({"reason": "why"}),
        json!({"tier": "lead"}),
        json!({"tier": "lead", "reason": "  "}),
        json!({"tier": "lead", "reason": long}),
    ] {
        let reply = act(&raw, &fx, "POST", &uri, body.clone()).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{body}: {}",
            reply.body
        );
    }
    let row = fx.db.task(&task).expect("read").expect("task");
    assert!(row.labels.is_empty() && row.comments.is_empty());
}

#[tokio::test]
async fn escalate_should_refuse_a_locked_card_for_a_token() {
    let fx = Fixture::new();
    let task = acting_task(&fx);
    let role = standard_role(&fx, "implementer").await;
    let (_, raw) = issue_holding(&fx, &role, "impl-one");
    fx.db
        .set_task_labels(&task, &["needs:human".to_string()])
        .expect("labels");
    let uri = format!("/api/tasks/{task}/escalate");
    let body = json!({"tier": "lead", "reason": "why"});
    let reply = act(&raw, &fx, "POST", &uri, body).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN, "{}", reply.body);
    assert_eq!(reply.body["code"], "card_locked");
    let row = fx.db.task(&task).expect("read").expect("task");
    assert_eq!(row.labels, ["needs:human"]);
    assert!(row.comments.is_empty());
}

#[tokio::test]
async fn escalate_should_need_comments_write() {
    let fx = Fixture::new();
    let task = acting_task(&fx);
    let (mut record, raw) = new_api_token_record(&fx.alice, "reader", AuthScope::Work, None);
    record.permissions = BTreeSet::from([Permission::TasksRead]);
    fx.db.create_api_token(&record).expect("token");
    let uri = format!("/api/tasks/{task}/escalate");
    let body = json!({"tier": "lead", "reason": "why"});
    let reply = act(&raw, &fx, "POST", &uri, body).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN, "{}", reply.body);
    assert!(labels_of(&fx, &task).is_empty());
}

async fn subtask_call(
    fx: &Fixture,
    raw: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> Reply {
    let bearer = format!("Bearer {raw}");
    call(&fx.app, method, uri, &[("authorization", &bearer)], body).await
}

fn assert_subtasks_delete_denied(reply: &Reply, who: &str) {
    assert_eq!(
        (reply.status, reply.code.as_deref()),
        (StatusCode::FORBIDDEN, Some("permission_denied")),
        "{who}: {}",
        reply.body
    );
    assert!(
        reply.body.to_string().contains("subtasks.delete"),
        "{who}: {}",
        reply.body
    );
}

#[tokio::test]
async fn only_the_lead_role_should_delete_or_convert_a_subtask() {
    let fx = Fixture::new();
    let task = acting_task(&fx);
    let tasks = format!("/api/tasks/{task}/subtasks");
    let (_, issuer) = issuer_token(&fx, None, BoardAccess::All, None);
    let mut raws = Vec::new();
    for name in standard_names() {
        let role = standard_role(&fx, name).await;
        let body = json!({"name": format!("{name}-agent"), "role_id": role["id"]});
        let issued = issue_child(&fx, &issuer, body).await;
        assert_eq!(issued.status, StatusCode::OK, "{}", issued.body);
        let raw = issued.body["raw_token"].as_str().expect("raw").to_string();
        raws.push((name, raw));
    }
    let browser_made = |name: &str| {
        fx.db
            .add_subtask(&task, name)
            .expect("subtask")
            .expect("task")
            .id
    };

    for (name, raw) in &raws {
        if *name == "lead" {
            continue;
        }
        let foreign = browser_made("foreign");
        let uri = format!("{tasks}/{foreign}");
        let reply = subtask_call(&fx, raw, "DELETE", &uri, None).await;
        assert_subtasks_delete_denied(&reply, name);
    }
    let raw_of = |wanted: &str| {
        &raws
            .iter()
            .find(|(name, _)| *name == wanted)
            .expect("role")
            .1
    };
    let planner = raw_of("planner");
    let own = subtask_call(&fx, planner, "POST", &tasks, Some(json!({"name": "own"}))).await;
    assert_eq!(own.status, StatusCode::OK, "{}", own.body);
    let own_uri = format!("{tasks}/{}", own.body["id"].as_str().expect("id"));
    let reply = subtask_call(&fx, planner, "DELETE", &own_uri, None).await;
    assert_subtasks_delete_denied(&reply, "planner own");
    let convert = format!("{own_uri}/convert");
    let reply = subtask_call(&fx, planner, "POST", &convert, Some(json!({}))).await;
    assert_subtasks_delete_denied(&reply, "planner own convert");

    let lead = raw_of("lead");
    let reply = subtask_call(&fx, lead, "DELETE", &own_uri, None).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let foreign = browser_made("foreign");
    let uri = format!("{tasks}/{foreign}");
    let reply = subtask_call(&fx, lead, "DELETE", &uri, None).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let convertible = browser_made("convertible");
    let uri = format!("{tasks}/{convertible}/convert");
    let reply = subtask_call(&fx, lead, "POST", &uri, Some(json!({}))).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
}

async fn assert_lead_runs_the_cards(fx: &Fixture, raw: &str) -> String {
    let board = &fx.boards[ALICE];
    let todo = fx
        .db
        .create_column(board, TEST_TODO_COLUMN, None)
        .expect("column");
    let doing = fx
        .db
        .create_column(board, TEST_DOING_COLUMN, None)
        .expect("column");
    let task = fx.db.create_task(&todo, None, "A", 1, None).expect("task");
    let other = fx.db.create_task(&todo, None, "B", 2, None).expect("task");
    let sub = fx
        .db
        .add_subtask(&task, "step")
        .expect("subtask")
        .expect("task")
        .id;
    let planner = standard_role(fx, "planner").await;
    let call_as = |method: &'static str, uri: String, body: Option<Value>| async move {
        subtask_call(fx, raw, method, &uri, body).await
    };

    let allowed = [
        ("GET", "/api/boards".to_string(), None, StatusCode::OK),
        (
            "GET",
            "/api/v1/agent-roles".to_string(),
            None,
            StatusCode::OK,
        ),
        (
            "POST",
            "/api/tasks".to_string(),
            Some(json!({"column_id": todo, "name": "New"})),
            StatusCode::CREATED,
        ),
        (
            "PATCH",
            format!("/api/tasks/{task}"),
            Some(json!({"name": "Renamed"})),
            StatusCode::OK,
        ),
        (
            "POST",
            format!("/api/tasks/{task}/move"),
            Some(json!({"column_id": doing, "position": 0})),
            StatusCode::OK,
        ),
        (
            "POST",
            format!("/api/tasks/{task}/owner"),
            Some(json!({"name": "me", "ttl_seconds": 60})),
            StatusCode::OK,
        ),
        (
            "POST",
            format!("/api/tasks/{task}/links"),
            Some(json!({"kind": "related", "target_id": other})),
            StatusCode::OK,
        ),
        (
            "PATCH",
            format!("/api/columns/{doing}"),
            Some(json!({"is_blocked": true})),
            StatusCode::OK,
        ),
        (
            "POST",
            format!("/api/tasks/{task}/subtasks"),
            Some(json!({"name": "lead made"})),
            StatusCode::OK,
        ),
        (
            "PATCH",
            format!("/api/tasks/{task}/subtasks/{sub}"),
            Some(json!({"name": "renamed"})),
            StatusCode::OK,
        ),
        (
            "PUT",
            format!(
                "/api/v1/agent-roles/{}/boards/{board}",
                planner["id"].as_str().expect("id")
            ),
            None,
            StatusCode::OK,
        ),
        (
            "DELETE",
            format!("/api/tasks/{other}"),
            None,
            StatusCode::OK,
        ),
    ];
    for (method, uri, body, status) in allowed {
        let reply = call_as(method, uri.clone(), body).await;
        assert_eq!(reply.status, status, "{method} {uri}: {}", reply.body);
    }
    let reply = call_as("DELETE", format!("/api/tasks/{task}/subtasks/{sub}"), None).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    task
}

#[tokio::test]
async fn lead_role_token_should_run_the_cards_and_be_refused_the_board_structure() {
    let fx = Fixture::new();
    let board = &fx.boards[ALICE];
    let (_, issuer) = issuer_token(&fx, None, BoardAccess::All, None);
    let lead = standard_role(&fx, "lead").await;
    let template = permission_names(&lead);
    assert!(template.contains("tokens.issue") && template.contains("roles.grant"));
    let body = json!({"name": "lead-agent", "role_id": lead["id"]});
    let issued = issue_child(&fx, &issuer, body).await;
    assert_eq!(issued.status, StatusCode::OK, "{}", issued.body);
    let raw = issued.body["raw_token"].as_str().expect("raw");
    let task = assert_lead_runs_the_cards(&fx, raw).await;
    let call_as = |method: &'static str, uri: String, body: Option<Value>| {
        let fx = &fx;
        async move { subtask_call(fx, raw, method, &uri, body).await }
    };
    let refused = [
        ("POST", "/api/boards".to_string(), "boards.create"),
        (
            "PUT",
            format!("/api/boards/{board}/config"),
            "boards.configure",
        ),
        ("POST", "/api/swimlanes".to_string(), "swimlanes.create"),
        (
            "POST",
            format!("/api/boards/{board}/colors"),
            "colors.create",
        ),
        (
            "POST",
            format!("/api/boards/{board}/fields"),
            "fields.create",
        ),
        (
            "POST",
            format!("/api/boards/{board}/save-as-template"),
            "templates.save",
        ),
    ];
    for (method, uri, permission) in refused {
        let reply = call_as(method, uri.clone(), Some(json!({}))).await;
        assert_eq!(
            (reply.status, reply.code.as_deref()),
            (StatusCode::FORBIDDEN, Some("permission_denied")),
            "{method} {uri}: {}",
            reply.body
        );
        assert!(
            reply.body.to_string().contains(permission),
            "{uri}: {}",
            reply.body
        );
    }
    let epic_steps = [
        (
            "PATCH",
            format!("/api/tasks/{task}"),
            json!({"kind": "epic"}),
        ),
        ("POST", format!("/api/tasks/{task}/close"), json!({})),
        ("POST", format!("/api/tasks/{task}/reopen"), json!({})),
        (
            "PATCH",
            format!("/api/tasks/{task}"),
            json!({"kind": "task"}),
        ),
    ];
    for (method, uri, body) in epic_steps {
        let reply = call_as(method, uri.clone(), Some(body)).await;
        assert_eq!(
            reply.status,
            StatusCode::OK,
            "{method} {uri}: {}",
            reply.body
        );
    }
}

fn lead_set_issuer(fx: &Fixture) -> String {
    let lead_set: Vec<Permission> = STANDARD_ROLES
        .iter()
        .find(|role| role.name == "lead")
        .expect("lead")
        .permissions()
        .into_iter()
        .collect();
    issuer_token(fx, Some(&lead_set), BoardAccess::All, None).1
}

#[tokio::test]
async fn lead_role_token_should_mint_each_standard_role_with_its_full_set() {
    let fx = Fixture::new();
    let lead_bearer = lead_set_issuer(&fx);
    for standard in STANDARD_ROLES
        .iter()
        .filter(|role| role.key != StandardKey::Lead)
    {
        let name = standard.name;
        let role = standard_role(&fx, name).await;
        let body = json!({"name": name, "role_id": role["id"]});
        let child = issue_child(&fx, &lead_bearer, body).await;
        assert_eq!(child.status, StatusCode::OK, "{name}: {}", child.body);
        assert_eq!(
            permission_names(&child.body),
            permission_names(&role),
            "{name}"
        );
    }
}

#[test]
fn lead_token_test_should_not_list_role_names_by_hand() {
    let source = include_str!("agent_roles_tests.rs");
    let start = source
        .find("async fn lead_role_token_should_mint_each_standard_role_with_its_full_set")
        .expect("lead test");
    let rest = &source[start..];
    let body = &rest[..rest.find("\n}\n").expect("end of lead test")];
    for standard in STANDARD_ROLES {
        let quoted = format!("\"{}\"", standard.name);
        assert!(!body.contains(&quoted), "{quoted} is listed by hand");
    }
}

#[tokio::test]
async fn verifier_child_of_a_lead_role_token_should_tick_a_subtask() {
    let fx = Fixture::new();
    let verifier = standard_role(&fx, "verifier").await;
    let lead_bearer = lead_set_issuer(&fx);
    let body = json!({"name": "verifier", "role_id": verifier["id"]});
    let child = issue_child(&fx, &lead_bearer, body).await;
    assert_eq!(child.status, StatusCode::OK, "{}", child.body);
    let raw = child.body["raw_token"].as_str().expect("raw");

    let task = acting_task(&fx);
    let sub = fx
        .db
        .add_subtask(&task, "tick")
        .expect("subtask")
        .expect("task")
        .id;
    let uri = format!("/api/tasks/{task}/subtasks/{sub}");
    let reply = subtask_call(&fx, raw, "PATCH", &uri, Some(json!({"done": true}))).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
}

#[tokio::test]
async fn token_holding_the_lead_role_set_should_issue_child_tokens_and_grant_boards() {
    let fx = Fixture::new();
    let lead_set: Vec<Permission> = STANDARD_ROLES
        .iter()
        .find(|role| role.name == "lead")
        .expect("lead")
        .permissions()
        .into_iter()
        .collect();
    let (_, lead) = issuer_token(&fx, Some(&lead_set), BoardAccess::All, None);
    let planner = standard_role(&fx, "planner").await;
    let body = json!({"name": "kid", "role_id": planner["id"]});
    let issued = issue_child(&fx, &lead, body).await;
    assert_eq!(issued.status, StatusCode::OK, "{}", issued.body);
    assert_eq!(issued.body["role_name"], "planner");

    let second = fx.db.create_board(&fx.alice, "Second").expect("board");
    let uri = format!(
        "/api/v1/agent-roles/{}/boards/{second}",
        planner["id"].as_str().expect("id")
    );
    let granted = call(&fx.app, "PUT", &uri, &[("authorization", &lead)], None).await;
    assert_eq!(granted.status, StatusCode::OK, "{}", granted.body);
    assert!(
        granted.body["boards"]
            .as_array()
            .expect("boards")
            .contains(&json!(second)),
        "{}",
        granted.body
    );
}

#[tokio::test]
async fn browser_issued_lead_role_token_should_run_the_lead_actions_and_issue_and_grant() {
    let fx = Fixture::new();
    let lead = standard_role(&fx, "lead").await;
    let body = json!({"name": "lead-agent", "role_id": lead["id"]});
    let made = post_token(&fx, ALICE, body).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let held = permission_names(&made.body);
    assert!(held.contains("tokens.issue") && held.contains("roles.grant"));
    let raw = made.body["raw_token"].as_str().expect("raw");
    let bearer = format!("Bearer {raw}");
    assert_lead_runs_the_cards(&fx, raw).await;

    let planner = standard_role(&fx, "planner").await;
    let body = json!({"name": "kid", "role_id": planner["id"]});
    let issued = issue_child(&fx, &bearer, body).await;
    assert_eq!(issued.status, StatusCode::OK, "{}", issued.body);
    assert_eq!(issued.body["role_name"], "planner");

    let second = fx.db.create_board(&fx.alice, "Second").expect("board");
    let uri = format!(
        "/api/v1/agent-roles/{}/boards/{second}",
        planner["id"].as_str().expect("id")
    );
    let granted = call(&fx.app, "PUT", &uri, &[("authorization", &bearer)], None).await;
    assert_eq!(granted.status, StatusCode::OK, "{}", granted.body);
    assert!(
        granted.body["boards"]
            .as_array()
            .expect("boards")
            .contains(&json!(second)),
        "{}",
        granted.body
    );
}

async fn settings_html(fx: &Fixture) -> String {
    let page = fx.browse(ALICE, "GET", "/settings", None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    page.body.as_str().expect("html").to_string()
}

#[must_use]
fn permission_list(role: &Value) -> Vec<String> {
    role["permissions"]
        .as_array()
        .expect("permissions")
        .iter()
        .map(|name| name.as_str().expect("name").to_string())
        .collect()
}

#[tokio::test]
async fn roles_page_should_show_a_drift_line_for_a_standard_role_missing_a_template_permission() {
    let fx = Fixture::new();
    let lead = standard_role(&fx, "lead").await;
    let held: Vec<String> = permission_list(&lead)
        .into_iter()
        .filter(|name| {
            name != Permission::EpicsManage.name() && name != Permission::LinksDelete.name()
        })
        .collect();
    assert_eq!(held.len() + 2, permission_list(&lead).len());
    let patched = fx
        .browse(
            ALICE,
            "PATCH",
            &role_uri(&lead),
            Some(json!({"permissions": held})),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);

    let page = settings_html(&fx).await;
    let pane = roles_pane(&page);

    assert_eq!(
        pane.matches("class=\"settings-hint role-drift\"").count(),
        1
    );
    let missing = pane
        .split("data-missing=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("data-missing");
    let mut names: Vec<&str> = missing.split(',').collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            Permission::EpicsManage.name(),
            Permission::LinksDelete.name()
        ]
    );
    assert!(pane.contains(&format!("Lacks permissions its template holds: {missing}.")));
    assert_eq!(pane.matches("role-add-missing").count(), 1);
}

#[tokio::test]
async fn roles_page_should_show_no_drift_line_for_a_custom_role() {
    let fx = Fixture::new();
    fx.create(ALICE, "planner").await;

    let page = settings_html(&fx).await;
    let pane = roles_pane(&page);

    assert!(pane.contains("data-permissions=\"tasks.read,tasks.claim\""));
    assert!(!pane.contains("role-drift") && !pane.contains("role-add-missing"));
}

#[tokio::test]
async fn roles_page_should_show_no_drift_line_for_a_role_holding_its_template() {
    let fx = Fixture::new();
    let planner = standard_role(&fx, "planner").await;
    let page = settings_html(&fx).await;
    let pane = roles_pane(&page);
    assert!(pane.contains("id=\"role-panel-"));
    assert!(!pane.contains("role-drift") && !pane.contains("role-add-missing"));

    let mut held = permission_list(&planner);
    let extra = Permission::TasksClaim.name().to_string();
    assert!(!held.contains(&extra));
    held.push(extra.clone());
    let patched = fx
        .browse(
            ALICE,
            "PATCH",
            &role_uri(&planner),
            Some(json!({"permissions": held})),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);

    let page = settings_html(&fx).await;
    let pane = roles_pane(&page);
    assert!(pane.contains("data-permissions=\""));
    assert!(pane.contains(&extra));
    assert!(!pane.contains("role-drift") && !pane.contains("role-add-missing"));
}

const SWAPPED_PAGE_ID_LISTS: [&[&str]; 5] = [
    &["token-list", "agent-roles"],
    &["passkey-list", "sessions-table"],
    &["backup-last", "backup-list", "unnamed-files"],
    &["time-format-value", "week-start-value", "account-btn"],
    &["avatar-preview", "account-btn"],
];

#[tokio::test]
async fn swapped_page_ids_should_each_render_once() {
    let fx = Fixture::new();
    fx.create(ALICE, "planner").await;
    let html = settings_html(&fx).await;
    for id in SWAPPED_PAGE_ID_LISTS.iter().copied().flatten() {
        assert_eq!(html.matches(&format!("id=\"{id}\"")).count(), 1, "{id}");
    }
}

#[test]
fn swapped_page_ids_should_match_the_ids_the_settings_script_swaps() {
    for ids in SWAPPED_PAGE_ID_LISTS {
        let listed: Vec<String> = ids.iter().map(|id| format!("'{id}'")).collect();
        let call = format!("presentIds([{}])", listed.join(", "));
        assert!(
            include_str!("../../static/pages.js").contains(&call),
            "{call}"
        );
    }
}

#[tokio::test]
async fn the_settings_page_should_list_only_live_tokens_and_count_the_expired() {
    // A page with no expired token has no toggle
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let (live, _) = issue_as(&fx, &role, "fresh");
    let html = settings_html(&fx).await;
    assert!(html.contains(&format!("data-id=\"{}\"", live.id)), "{html}");
    assert!(!html.contains("id=\"token-expired-toggle\""), "{html}");

    // Two expired tokens leave the list and show as a count
    let past = chrono::Utc::now().timestamp() - 2 * 3600;
    let (first, _) = issue_as_at(&fx, &role, "stale", past);
    let (second, _) = issue_as_at(&fx, &role, "staler", past);
    let (forever, _) = new_api_token_record(&fx.alice, "forever", AuthScope::Read, None);
    fx.db.create_api_token(&forever).expect("token");
    assert_eq!(forever.expires_at, None);
    let html = settings_html(&fx).await;
    assert!(html.contains(&format!("data-id=\"{}\"", live.id)), "{html}");
    assert!(
        !html.contains(&format!("data-id=\"{}\"", first.id)),
        "{html}"
    );
    assert!(
        !html.contains(&format!("data-id=\"{}\"", second.id)),
        "{html}"
    );
    assert!(
        html.contains(&format!("data-id=\"{}\"", forever.id)),
        "{html}"
    );
    assert!(html.contains("data-count=\"2\""), "{html}");
    assert!(html.contains("Show expired (2)"), "{html}");
}

#[must_use]
fn fill_rules(css: &str) -> &str {
    let start = css
        .find("@media (min-width: 700px) {\n  body:has(.bshell-fill)")
        .expect("fill media");
    let rest = &css[start..];
    &rest[..rest.find("\n}\n").expect("media end")]
}

#[tokio::test]
async fn the_settings_card_should_fill_the_window_and_scroll_its_content() {
    let fx = Fixture::new();
    let html = settings_html(&fx).await;
    assert!(html.contains("class=\"bshell bshell-fill\""), "{html}");
    assert_eq!(html.matches("class=\"bshell-content\"").count(), 1);
    let rules = fill_rules(include_str!("../../static/style.css"));
    assert!(rules.contains("height: 100vh; height: 100dvh;"));
    assert!(rules.contains("  .bshell-fill {\n    width: 100%;\n    flex: 1; min-height: 0;"));
}

#[tokio::test]
async fn the_settings_card_should_scroll_its_content_pane() {
    let fx = Fixture::new();
    let html = settings_html(&fx).await;
    assert!(html.contains("<nav class=\"bshell-nav\""));
    let rules = fill_rules(include_str!("../../static/style.css"));
    assert!(rules.contains(".bshell-fill .bshell-nav,\n  .bshell-fill .bshell-content { min-height: 0; overflow-y: auto; }"));
    assert!(
        rules
            .contains(".board-settings-page .bshell-fill .bshell-body { flex: 1; min-height: 0; }")
    );
}

#[tokio::test]
async fn the_timer_pane_should_render_sub_tabs_in_one_form() {
    let fx = Fixture::new();
    let html = settings_html(&fx).await;
    let start = html.find("<div id=\"timer\"").expect("timer pane");
    let pane = &html[start
        ..html[start..]
            .find("<div id=\"notifications\"")
            .expect("end")
            + start];
    assert_eq!(pane.matches("<form").count(), 1, "{pane}");
    assert!(
        pane.contains("class=\"tk-tabs\" role=\"tablist\""),
        "{pane}"
    );
    assert!(pane.contains(">Lengths</button>"), "{pane}");
    assert!(pane.contains(">Interruption reasons</button>"), "{pane}");
    assert_eq!(pane.matches("role=\"tabpanel\"").count(), 2, "{pane}");
    let form_end = pane.find("</form>").expect("form end");
    for field in ["pomodoro_minutes", "interrupt_reasons", "settings-savebar"] {
        assert!(pane.find(field).expect(field) < form_end, "{field}");
    }
    assert!(
        pane.find("Alerts").expect("alerts")
            < pane.find("id=\"timer-panel-reasons\"").expect("reasons")
    );
}

#[tokio::test]
async fn the_passkeys_pane_should_render_three_sub_tabs() {
    let fx = Fixture::new();
    let html = settings_html(&fx).await;
    let start = html.find("<div id=\"passkeys\"").expect("passkeys pane");
    let pane = &html[start..];
    for label in ["Passkeys", "Sessions", "Other browsers"] {
        assert!(pane.contains(&format!(">{label}</button>")), "{label}");
    }
    for id in [
        "passkey-panel-keys",
        "passkey-panel-sessions",
        "passkey-panel-others",
    ] {
        assert!(
            pane.contains(&format!("id=\"{id}\" role=\"tabpanel\"")),
            "{id}"
        );
    }
}

#[tokio::test]
async fn the_timer_form_save_button_should_sit_in_a_savebar() {
    let fx = Fixture::new();
    let html = settings_html(&fx).await;
    assert!(
        html.contains(
            "<div class=\"settings-savebar\">\n      <button type=\"submit\" class=\"kf-btn kf-btn-success\">Save settings</button>"
        ),
        "{html}"
    );
}

#[test]
fn the_savebar_should_stick_to_the_bottom_edge() {
    let css = include_str!("../../static/style.css");
    let rest = &css[css.find("\n.settings-savebar {").expect("rule")..];
    let rule = &rest[..rest.find('}').expect("end")];
    assert!(rule.contains("position: sticky"), "{rule}");
    assert!(rule.contains("bottom: 0"), "{rule}");
    assert!(rule.contains("background: var(--surface-white)"), "{rule}");
    assert!(rule.contains("border-top"), "{rule}");
    assert!(rule.contains("margin: 0.8rem -15px 0"), "{rule}");
}

#[test]
fn the_settings_fill_should_switch_off_on_a_narrow_window() {
    let css = include_str!("../../static/style.css");
    let rules = fill_rules(css);
    assert!(rules.contains("height: 100vh; height: 100dvh;"));
    let outside = css.replace(rules, "");
    assert!(!outside.contains(".bshell-fill"));
}

#[must_use]
fn roles_pane(html: &str) -> &str {
    let pane = html.split("id=\"agent-roles\"").nth(1).expect("roles pane");
    pane.split("class=\"settings-pane\"")
        .nth(1)
        .expect("pane end")
}

#[must_use]
fn role_uri(role: &Value) -> String {
    format!("/api/v1/agent-roles/{}", role["id"].as_str().expect("id"))
}

#[tokio::test]
async fn settings_should_list_roles_with_boards_and_live_tokens() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    fx.create(ALICE, "reviewer").await;
    let granted = fx
        .browse(
            ALICE,
            "PUT",
            &format!("{}/boards/{}", role_uri(&role), fx.boards[ALICE]),
            None,
        )
        .await;
    assert_eq!(granted.status, StatusCode::OK, "{}", granted.body);
    issue_as(&fx, &role, "agent-a");
    issue_as(&fx, &role, "agent-b");
    let (expired, _) = issue_as_at(&fx, &role, "agent-c", 0);
    assert!(expired.expires_at.is_some());

    let html = settings_html(&fx).await;

    assert!(html.contains("id=\"agent-roles\""), "roles pane");
    assert!(html.contains("planner <span class=\"role-tokens\">2 live tokens</span>"));
    assert!(html.contains("reviewer <span class=\"role-tokens\">0 live tokens</span>"));
    assert!(html.contains("data-boards=\"all\""), "{html}");
    let template: Vec<_> = role["permissions"]
        .as_array()
        .expect("permissions")
        .iter()
        .map(|name| name.as_str().expect("name"))
        .collect();
    assert!(html.contains(&format!("data-permissions=\"{}\"", template.join(","))));
    assert!(html.contains(&format!("data-board-id=\"{}\"", fx.boards[ALICE])));
    assert!(html.contains("data-board-name=\"Alice\" checked"));
    assert!(!html.contains("data-board-name=\"Bob\""));
    assert!(html.contains("only tokens issued afterwards"));
}

#[tokio::test]
async fn agent_roles_should_render_one_tab_per_role() {
    let fx = Fixture::new();
    let planner = fx.create(ALICE, "planner").await;
    let reviewer = fx.create(ALICE, "reviewer").await;

    let html = settings_html(&fx).await;
    let pane = roles_pane(&html);

    assert_eq!(pane.matches("role=\"tablist\"").count(), 1, "{pane}");
    assert_eq!(pane.matches("role=\"tab\"").count(), 3, "{pane}");
    for (role, name, selected) in [
        (&planner, "planner", "true"),
        (&reviewer, "reviewer", "false"),
    ] {
        let id = role["id"].as_str().expect("id");
        assert!(
            pane.contains(&format!("data-role-tab=\"{id}\" aria-controls=\"role-panel-{id}\" aria-selected=\"{selected}\"")),
            "{pane}"
        );
        assert!(pane.contains(&format!(">{name}</button>")), "{pane}");
        assert!(
            pane.contains(&format!("id=\"role-panel-{id}\" role=\"tabpanel\"")),
            "{pane}"
        );
    }
    let first = pane
        .split("class=\"role-card\"")
        .nth(1)
        .expect("first card");
    let second = pane
        .split("class=\"role-card\"")
        .nth(2)
        .expect("second card");
    assert!(
        !first.split('>').next().expect("tag").contains("hidden"),
        "{first}"
    );
    assert!(
        second.split('>').next().expect("tag").contains(" hidden"),
        "{second}"
    );
}

#[tokio::test]
async fn settings_should_offer_a_new_role_tab() {
    let fx = Fixture::new();

    let html = settings_html(&fx).await;
    let pane = roles_pane(&html);

    assert_eq!(pane.matches("role=\"tablist\"").count(), 1, "{pane}");
    assert_eq!(pane.matches("role=\"tab\"").count(), 1, "{pane}");
    assert!(
        pane.contains("data-role-tab=\"new\" aria-controls=\"role-panel-new\" aria-selected=\"true\">New role</button>"),
        "{pane}"
    );
    let panel = pane
        .split("class=\"role-new-card\"")
        .nth(1)
        .expect("new role panel");
    let tag = panel.split('>').next().expect("tag");
    assert!(!tag.contains("hidden"), "{tag}");
    assert!(tag.contains("data-role-id=\"new\""), "{tag}");
    assert!(panel.contains("role-name-input"), "{panel}");
    assert!(panel.contains("perm-picker role-picker"), "{panel}");
    assert!(panel.contains(">Create role</button>"), "{panel}");

    fx.create(ALICE, "planner").await;
    let html = settings_html(&fx).await;
    let pane = roles_pane(&html);
    assert!(
        pane.contains("data-role-tab=\"new\" aria-controls=\"role-panel-new\" aria-selected=\"false\" tabindex=\"-1\">New role</button>"),
        "{pane}"
    );
    let panel = pane
        .split("class=\"role-new-card\"")
        .nth(1)
        .expect("new role panel");
    assert!(
        panel.split('>').next().expect("tag").contains(" hidden"),
        "{panel}"
    );
}

#[tokio::test]
async fn settings_should_show_the_boards_of_a_role_token_limited_to_some_boards() {
    let fx = Fixture::new();
    let other = fx.db.create_board(&fx.alice, "Other").expect("board");
    let role = fx.create(ALICE, "implementer").await;
    let role_id = role["id"].as_str().expect("id").to_string();
    for board in [&fx.boards[ALICE], &other] {
        assert!(
            fx.db
                .grant_agent_role(fx.alice.as_str(), &role_id, board)
                .expect("grant")
        );
    }
    let first = fx.boards[ALICE].clone();
    issue_on(&fx, &role, "on-first", &[&first]);
    issue_on(&fx, &role, "on-both", &[&first, &other]);

    let html = settings_html(&fx).await;
    let pane = roles_pane(&html);

    assert!(pane.contains(&format!("data-boards=\"{first}\"")), "{pane}");
    let mut both = [first.as_str(), other.as_str()];
    both.sort();
    assert!(
        pane.contains(&format!("data-boards=\"{}\"", both.join(","))),
        "{pane}"
    );
    assert!(!pane.contains("data-boards=\"all\""), "{pane}");
}

#[tokio::test]
async fn settings_role_edit_should_save_the_template() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let uri = role_uri(&role);

    let saved = fx
        .browse(
            ALICE,
            "PATCH",
            &uri,
            Some(json!({"name": "architect", "permissions": ["tasks.read"]})),
        )
        .await;

    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    let listed = fx.browse(ALICE, "GET", "/api/v1/agent-roles", None).await;
    assert_eq!(listed.body[0]["name"], "architect");
    assert_eq!(listed.body[0]["permissions"], json!(["tasks.read"]));
    let html = settings_html(&fx).await;
    assert!(html.contains("data-name=\"architect\" data-permissions=\"tasks.read\""));
    assert!(html.contains("class=\"kf-btn kf-btn-success role-save\""));
}

#[tokio::test]
async fn settings_role_board_toggle_should_grant_and_revoke() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let uri = role_uri(&role);
    let board_uri = format!("{uri}/boards/{}", fx.boards[ALICE]);
    issue_as(&fx, &role, "agent-a");
    assert!(
        !settings_html(&fx)
            .await
            .contains("data-board-name=\"Alice\" checked")
    );

    let granted = fx.browse(ALICE, "PUT", &board_uri, None).await;
    assert_eq!(granted.status, StatusCode::OK, "{}", granted.body);
    assert!(
        settings_html(&fx)
            .await
            .contains("data-board-name=\"Alice\" checked")
    );

    let revoked = fx.browse(ALICE, "DELETE", &board_uri, None).await;
    assert_eq!(revoked.status, StatusCode::OK, "{}", revoked.body);
    assert_eq!(revoked.body["revoked"], 1);
    let html = settings_html(&fx).await;
    assert!(!html.contains("data-board-name=\"Alice\" checked"));
    assert!(html.contains("planner <span class=\"role-tokens\">0 live tokens</span>"));
}

#[tokio::test]
async fn settings_standard_roles_button_should_create_the_six() {
    let fx = Fixture::new();
    let html = settings_html(&fx).await;
    assert!(html.contains("id=\"roles-standard\""));
    assert!(html.contains("No agent roles yet."));

    let first = fx
        .browse(
            ALICE,
            "POST",
            "/api/v1/agent-roles/standard",
            Some(json!({"boards": []})),
        )
        .await;
    let second = fx
        .browse(
            ALICE,
            "POST",
            "/api/v1/agent-roles/standard",
            Some(json!({"boards": []})),
        )
        .await;

    assert_eq!(first.body["created"].as_array().expect("created").len(), 6);
    assert_eq!(second.body["created"], json!([]));
    let html = settings_html(&fx).await;
    assert_eq!(html.matches("class=\"role-card\"").count(), 6);
    for role in STANDARD_ROLES {
        let name = role.name;
        assert!(html.contains(&format!("data-name=\"{name}\"")), "{name}");
    }
}

#[tokio::test]
async fn settings_role_delete_should_ask_for_confirmation() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    issue_as(&fx, &role, "agent-a");
    let html = settings_html(&fx).await;
    assert!(html.contains("class=\"kf-btn role-delete\""));
    assert!(html.contains("class=\"kf-btn role-revoke-all\""));
    assert!(html.contains("id=\"confirm-dialog\""));
    let script = include_str!("../../static/pages.js");
    assert!(script.contains("confirmThen('Delete role'"));
    assert!(script.contains("confirmThen('Revoke all tokens'"));

    let revoked = fx
        .browse(
            ALICE,
            "POST",
            &format!("{}/revoke-tokens", role_uri(&role)),
            None,
        )
        .await;
    assert_eq!(revoked.body["revoked"], 1);
    issue_as(&fx, &role, "agent-b");
    let deleted = fx.browse(ALICE, "DELETE", &role_uri(&role), None).await;

    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    assert_eq!(deleted.body["revoked"], 1);
    let listed = fx.browse(ALICE, "GET", "/api/v1/agent-roles", None).await;
    assert_eq!(listed.body, json!([]));
}

#[tokio::test]
async fn settings_should_count_tokens_issued_by_a_role_token() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let (parent, _) = issue_as(&fx, &role, "agent-a");
    let mut child = child_as(&fx, "agent-a-child");
    child.parent_id = Some(parent.id);
    fx.db.create_api_token(&child).expect("child");

    let html = settings_html(&fx).await;

    assert!(html.contains("planner <span class=\"role-tokens\">2 live tokens</span>"));
    let revoked = fx
        .browse(
            ALICE,
            "POST",
            &format!("{}/revoke-tokens", role_uri(&role)),
            None,
        )
        .await;
    assert_eq!(revoked.body["revoked"], 2);
}

fn owner_role_token(fx: &Fixture, role: &Value, name: &str) -> (ApiTokenRecord, String) {
    let id = role["id"].as_str().expect("role id");
    let row = fx
        .db
        .agent_role(fx.alice.as_str(), id)
        .expect("role")
        .expect("exists");
    let (mut record, raw) = new_api_token_record(&fx.alice, name, AuthScope::Work, None);
    record.permissions = Permission::with_required(&row.permissions);
    let stored = fx
        .db
        .create_owner_token_as_role(id, record)
        .expect("issue")
        .expect("role");
    (stored, raw)
}

#[tokio::test]
async fn whoami_should_report_no_drift_for_a_fresh_token() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let (_, raw) = owner_role_token(&fx, &role, "fresh");

    let who = whoami(&fx, &raw).await;

    assert_eq!(who["drift"], json!({"beyond": [], "lacks": []}));

    let patched = fx
        .browse(
            ALICE,
            "PATCH",
            &role_uri(&role),
            Some(json!({"permissions": ["tasks.read", "tasks.edit"]})),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
    let (_, after) = owner_role_token(&fx, &role, "after");
    assert_eq!(
        whoami(&fx, &after).await["drift"],
        json!({"beyond": [], "lacks": []})
    );

    let (plain, plain_raw) = new_api_token_record(&fx.alice, "plain", AuthScope::Work, None);
    fx.db.create_api_token(&plain).expect("token");
    assert_eq!(whoami(&fx, &plain_raw).await["drift"], Value::Null);
}

#[tokio::test]
async fn whoami_should_report_drift_after_a_template_change() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let (_, raw) = owner_role_token(&fx, &role, "old");

    let patched = fx
        .browse(
            ALICE,
            "PATCH",
            &role_uri(&role),
            Some(json!({"permissions": ["tasks.read", "tasks.edit"]})),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);

    let who = whoami(&fx, &raw).await;
    assert_eq!(
        who["drift"],
        json!({"beyond": ["tasks.claim"], "lacks": ["tasks.edit"]})
    );
}

#[tokio::test]
async fn roles_page_should_list_live_tokens_with_issuer_chain() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let lead = issuer(&fx);
    let (mut mid, _) = new_api_token_record(&fx.alice, "mid", AuthScope::Provision, None);
    mid.parent_id = Some(lead.id.clone());
    mid.parent_name = Some(lead.name.clone());
    fx.db.create_api_token(&mid).expect("mid");
    let (mut record, _) = new_api_token_record(&fx.alice, "deep", AuthScope::Work, None);
    record.parent_id = Some(mid.id.clone());
    record.parent_name = Some(mid.name.clone());
    let deep = fx
        .db
        .create_api_token_as_role(
            role["id"].as_str().expect("id"),
            record,
            Hours::DEFAULT,
            chrono::Utc::now().timestamp(),
        )
        .expect("issue")
        .expect("role");
    let (fresh, _) = owner_role_token(&fx, &role, "fresh");
    let (expired, _) = issue_as_at(&fx, &role, "gone", 0);
    assert!(expired.expires_at.is_some());

    let page = settings_html(&fx).await;
    let html = roles_pane(&page);

    assert!(html.contains("<td>deep</td>"), "{html}");
    assert!(html.contains("<td>issuer &gt; mid</td>"));
    assert!(html.contains("<td>agent-1</td>"));
    assert!(html.contains("<td>planner</td>"));
    assert!(html.contains("<td>owner</td>"));
    assert!(html.contains("<strong>Drifted</strong>"));
    assert!(html.contains("beyond: "));
    assert!(!html.contains("<td>gone</td>"));
    assert!(html.contains(&format!(
        "class=\"kf-btn token-revoke\" data-id=\"{}\"",
        deep.id
    )));
    let fresh_row = html.split("<td>fresh</td>").nth(1).expect("fresh row");
    let fresh_row = fresh_row.split("</tr>").next().expect("row end");
    assert!(fresh_row.contains("<td>None</td>"), "{fresh_row}");

    let revoked = fx
        .browse(
            ALICE,
            "DELETE",
            &format!("/api/v1/auth/tokens/{}", fresh.id),
            None,
        )
        .await;
    assert_eq!(revoked.status, StatusCode::OK, "{}", revoked.body);
    let after = settings_html(&fx).await;
    assert!(!roles_pane(&after).contains("<td>fresh</td>"));
}

#[test]
fn drift_should_not_be_computed_by_the_auth_middleware() {
    let auth = include_str!("../auth.rs");
    for forbidden in ["Drift", "drift", "agent_role(", "AgentRoleRow"] {
        assert!(
            !auth.contains(forbidden),
            "src/auth.rs mentions {forbidden}, which the request path must not touch"
        );
    }
}

#[tokio::test]
async fn whoami_should_list_a_narrowed_grant_as_lacking() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let id = role["id"].as_str().expect("role id");
    let (mut record, raw) = new_api_token_record(&fx.alice, "narrow", AuthScope::Work, None);
    record.permissions = Permission::with_required(&BTreeSet::from([Permission::TasksRead]));
    fx.db
        .create_owner_token_as_role(id, record)
        .expect("issue")
        .expect("role");

    let who = whoami(&fx, &raw).await;

    assert_eq!(
        who["drift"],
        json!({"beyond": [], "lacks": ["tasks.claim"]})
    );
}

fn granted_role(fx: &Fixture, name: &str, template: &[Permission]) -> AgentRoleRow {
    let role = fx
        .db
        .create_agent_role(
            fx.alice.as_str(),
            name,
            template.iter().copied().collect(),
            false,
        )
        .expect("role");
    assert!(
        fx.db
            .grant_agent_role(fx.alice.as_str(), &role.id, &fx.boards[ALICE])
            .expect("grant")
    );
    role
}

#[must_use]
fn withheld_of(reply: &Value) -> Vec<(String, String)> {
    reply["withheld"]
        .as_array()
        .expect("withheld")
        .iter()
        .map(|entry| {
            (
                entry["permission"]
                    .as_str()
                    .expect("permission")
                    .to_string(),
                entry["reason"].as_str().expect("reason").to_string(),
            )
        })
        .collect()
}

fn named_reasons(pairs: &[(Permission, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(permission, reason)| (permission.name().to_string(), reason.to_string()))
        .collect()
}

#[tokio::test]
async fn role_child_should_name_what_its_issuer_lacks_and_what_no_child_holds() {
    // Make a role and an issuer that lacks one of its permissions
    let fx = Fixture::new();
    let role = granted_role(
        &fx,
        "writer",
        &[
            Permission::TokensIssue,
            Permission::TasksRead,
            Permission::TasksClaim,
            Permission::TasksMove,
        ],
    );
    let (_, lead) = issuer_token(
        &fx,
        Some(&[
            Permission::TokensIssue,
            Permission::BoardsRead,
            Permission::TasksRead,
            Permission::TasksClaim,
        ]),
        BoardAccess::All,
        None,
    );

    // Issue a child as the role
    let made = issue_child(&fx, &lead, json!({"name": "kid", "role_id": role.id})).await;

    // Check the withheld list in the answer, the grant and whoami
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let expected = named_reasons(&[
        (Permission::TasksMove, "issuer"),
        (Permission::TokensIssue, "child"),
    ]);
    let mut listed = withheld_of(&made.body);
    listed.sort();
    assert_eq!(listed, expected);
    let held = permission_names(&made.body);
    assert!(!held.contains("tasks.move") && !held.contains("tokens.issue"));
    assert!(held.contains("tasks.claim"));
    let who = whoami(&fx, made.body["raw_token"].as_str().expect("raw")).await;
    let mut again = withheld_of(&who);
    again.sort();
    assert_eq!(again, expected);
}

#[tokio::test]
async fn lead_preset_issuer_child_of_the_lead_role_should_lack_issue_and_decide_locked() {
    // Make an issuer holding the lead preset and the standard lead role
    let fx = Fixture::new();
    let role = standard_role(&fx, "lead").await;
    let held: Vec<Permission> = Preset::Lead.permissions().into_iter().collect();
    let (_, lead) = issuer_token(&fx, Some(&held), BoardAccess::All, None);

    // Issue a child as the lead role
    let made = issue_child(&fx, &lead, json!({"name": "kid", "role_id": role["id"]})).await;

    // Check the answer and whoami name both permissions and the child holds neither
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let expected = named_reasons(&[
        (Permission::CommentsDecideLocked, "issuer"),
        (Permission::TokensIssue, "child"),
    ]);
    let mut listed = withheld_of(&made.body);
    listed.sort();
    assert_eq!(listed, expected);
    let granted = permission_names(&made.body);
    assert!(!granted.contains(Permission::CommentsDecideLocked.name()));
    assert!(!granted.contains(Permission::TokensIssue.name()));
    let who = whoami(&fx, made.body["raw_token"].as_str().expect("raw")).await;
    let mut again = withheld_of(&who);
    again.sort();
    assert_eq!(again, expected);
}

#[tokio::test]
async fn all_issuer_child_should_list_a_grant_only_role_permission_as_withheld() {
    // Make a role holding a grant-only permission and an all-grant issuer
    let fx = Fixture::new();
    let role = granted_role(
        &fx,
        "judge",
        &[Permission::TasksRead, Permission::CommentsDecideLocked],
    );
    let all_issuer = format!(
        "Bearer {}",
        browser_token(&fx, json!({"name": "all-issuer", "preset": "all"})).await
    );

    // Issue a child as the role
    let made = issue_child(&fx, &all_issuer, json!({"name": "kid", "role_id": role.id})).await;

    // Check the answer and whoami both list the grant-only permission
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let expected = named_reasons(&[(Permission::CommentsDecideLocked, "issuer")]);
    assert_eq!(withheld_of(&made.body), expected);
    assert!(!permission_names(&made.body).contains(Permission::CommentsDecideLocked.name()));
    let who = whoami(&fx, made.body["raw_token"].as_str().expect("raw")).await;
    assert_eq!(withheld_of(&who), expected);
}

#[tokio::test]
async fn child_with_nothing_withheld_should_answer_an_empty_list() {
    // Make a role its issuer fully covers
    let fx = Fixture::new();
    let role = granted_role(&fx, "reader", &[Permission::TasksRead]);
    let (_, lead) = issuer_token(
        &fx,
        Some(&[
            Permission::TokensIssue,
            Permission::BoardsRead,
            Permission::TasksRead,
        ]),
        BoardAccess::All,
        None,
    );

    // Issue a child as the role and another by permissions
    let by_role = issue_child(&fx, &lead, json!({"name": "by-role", "role_id": role.id})).await;
    let by_preset = issue_child(
        &fx,
        &lead,
        json!({"name": "by-preset", "permissions": ["tasks.read"]}),
    )
    .await;

    // Check both answers, their whoami and a root token's whoami list nothing
    for made in [&by_role, &by_preset] {
        assert_eq!(made.status, StatusCode::OK, "{}", made.body);
        assert_eq!(made.body["withheld"], json!([]));
        let who = whoami(&fx, made.body["raw_token"].as_str().expect("raw")).await;
        assert_eq!(who["withheld"], json!([]));
    }
    let root = browser_token(&fx, json!({"name": "root", "preset": "read"})).await;
    assert_eq!(whoami(&fx, &root).await["withheld"], json!([]));
}

#[tokio::test]
async fn the_openapi_spec_should_name_withheld_and_both_reasons() {
    // Read the spec
    let fx = Fixture::new();
    let spec = fx.browse(ALICE, "GET", "/api/v1/openapi.json", None).await;

    // Check both answers carry the field and the enum holds both reasons
    let schemas = &spec.body["components"]["schemas"];
    for schema in ["CreateTokenResponse", "Whoami"] {
        let text = schemas[schema].to_string();
        assert!(
            text.contains("\"withheld\"") && text.contains("#/components/schemas/Withheld\""),
            "{schema}: {text}"
        );
    }
    assert_eq!(
        schemas["WithheldReason"]["enum"],
        json!(["child", "issuer"])
    );

    // Check both routes describe the field and the reasons
    for (path, method) in [
        ("/api/v1/auth/whoami", "get"),
        ("/api/v1/auth/tokens/children", "post"),
    ] {
        let description = spec.body["paths"][path][method]["description"]
            .as_str()
            .expect("description");
        assert!(
            description.contains("withheld")
                && description.contains("`child`")
                && description.contains("`issuer`"),
            "{path}: {description}"
        );
    }
}

#[tokio::test]
async fn child_token_should_not_gain_edit_locked() {
    let fx = Fixture::new();
    let ask = json!({"name": "locked-writer", "permissions": ["tasks.edit_locked"]});
    let (_, without) = issuer_token(
        &fx,
        Some(&[Permission::TokensIssue, Permission::TasksRead]),
        BoardAccess::All,
        None,
    );
    let refused = issue_child(&fx, &without, ask.clone()).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);

    let (_, with) = issuer_token(
        &fx,
        Some(&[
            Permission::TokensIssue,
            Permission::BoardsRead,
            Permission::TasksEditLocked,
        ]),
        BoardAccess::All,
        None,
    );
    let issued = issue_child(&fx, &with, ask).await;
    assert_eq!(issued.status, StatusCode::OK, "{}", issued.body);
    assert!(permission_names(&issued.body).contains("tasks.edit_locked"));
}

async fn post_token(fx: &Fixture, who: usize, body: Value) -> Reply {
    fx.browse(who, "POST", "/api/v1/auth/tokens", Some(body))
        .await
}

async fn browser_token(fx: &Fixture, body: Value) -> String {
    let made = post_token(fx, ALICE, body).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    made.body["raw_token"].as_str().expect("raw").to_string()
}

#[tokio::test]
async fn whoami_should_name_the_minted_preset() {
    let fx = Fixture::new();
    for preset in ["read", "work", "lead", "admin"] {
        let raw = browser_token(&fx, json!({"name": preset, "preset": preset})).await;
        assert_eq!(whoami(&fx, &raw).await["preset"], preset);
    }
}

#[tokio::test]
async fn whoami_should_return_no_preset_for_custom_permissions() {
    // A token with custom permissions names no preset
    let fx = Fixture::new();
    let custom = browser_token(
        &fx,
        json!({"name": "custom", "permissions": ["tasks.read"]}),
    )
    .await;
    assert_eq!(whoami(&fx, &custom).await["preset"], Value::Null);

    // A token issued as a role names no preset
    let role = standard_role(&fx, "implementer").await;
    let as_role = browser_token(&fx, json!({"name": "as-role", "role_id": role["id"]})).await;
    assert_eq!(whoami(&fx, &as_role).await["preset"], Value::Null);
}

#[test]
fn grant_preset_should_name_the_scope_preset_only_when_no_role_or_permissions_are_set() {
    let role = String::from("lead");
    let permissions = BTreeSet::from([Permission::TasksRead]);
    let scope = AuthScope::Work;
    assert_eq!(
        grant_preset(scope, None::<&String>, None::<&BTreeSet<Permission>>),
        Some(Preset::Work)
    );
    assert_eq!(
        grant_preset(scope, Some(&role), None::<&BTreeSet<Permission>>),
        None
    );
    assert_eq!(
        grant_preset(scope, None::<&String>, Some(&permissions)),
        None
    );
    assert_eq!(grant_preset(scope, Some(&role), Some(&permissions)), None);
}

#[tokio::test]
async fn child_whoami_should_name_its_preset() {
    // A child asked for a preset names it
    let fx = Fixture::new();
    let (_, lead) = issuer_token(&fx, None, BoardAccess::All, None);
    let made = issue_child(&fx, &lead, json!({"name": "kid", "preset": "read"})).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let raw = made.body["raw_token"].as_str().expect("raw");
    assert_eq!(whoami(&fx, raw).await["preset"], "read");

    // A child with custom permissions names no preset
    let custom = issue_child(
        &fx,
        &lead,
        json!({"name": "kid-custom", "permissions": ["tasks.read"]}),
    )
    .await;
    assert_eq!(custom.status, StatusCode::OK, "{}", custom.body);
    let raw = custom.body["raw_token"].as_str().expect("raw");
    assert_eq!(whoami(&fx, raw).await["preset"], Value::Null);

    // A child issued as a role names no preset
    let role = standard_role(&fx, "implementer").await;
    let as_role = issue_child(
        &fx,
        &lead,
        json!({"name": "kid-role", "role_id": role["id"]}),
    )
    .await;
    assert_eq!(as_role.status, StatusCode::OK, "{}", as_role.body);
    let raw = as_role.body["raw_token"].as_str().expect("raw");
    assert_eq!(whoami(&fx, raw).await["preset"], Value::Null);
}

fn join_alice_board(fx: &Fixture, role: BoardRole) {
    fx.db
        .set_board_member(&fx.boards[ALICE], "bob", role)
        .expect("join");
}

async fn bobs_token_on(fx: &Fixture, boards: &[&String]) -> Reply {
    let body = json!({"name": "joined", "preset": Preset::Admin.name(), "boards": boards});
    post_token(fx, BOB, body).await
}

async fn rename_with(fx: &Fixture, auth: &str, uri: &str, name: &str) -> Reply {
    call(
        &fx.app,
        "PATCH",
        uri,
        &[("authorization", auth)],
        Some(json!({"name": name})),
    )
    .await
}

fn bobs_token_total(fx: &Fixture) -> usize {
    fx.db.list_account_api_tokens(&fx.bob).expect("list").len()
}

#[tokio::test]
async fn token_made_in_settings_should_reach_a_joined_board() {
    let fx = Fixture::new();
    let task = acting_task(&fx);
    join_alice_board(&fx, BoardRole::Member);

    // Make a token naming the joined board
    let made = bobs_token_on(&fx, &[&fx.boards[ALICE]]).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let bearer = format!("Bearer {}", made.body["raw_token"].as_str().expect("raw"));

    // The member's token reads the card and writes it
    let uri = format!("/api/tasks/{task}");
    let read = read_with(&fx, &bearer, &uri).await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);
    let rename = call(
        &fx.app,
        "PATCH",
        &uri,
        &[("authorization", &bearer)],
        Some(json!({"name": "Renamed"})),
    )
    .await;
    assert_eq!(rename.status, StatusCode::OK, "{}", rename.body);
    let row = fx.db.task(&task).expect("read").expect("task");
    assert_eq!(row.name, "Renamed");
}

#[tokio::test]
async fn token_on_a_joined_board_should_follow_the_members_role() {
    let fx = Fixture::new();
    let task = acting_task(&fx);

    // Join the board as a member and make a token on it
    join_alice_board(&fx, BoardRole::Member);
    let made = bobs_token_on(&fx, &[&fx.boards[ALICE]]).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let bearer = format!("Bearer {}", made.body["raw_token"].as_str().expect("raw"));
    let uri = format!("/api/tasks/{task}");
    let members = format!("/api/boards/{}/members", fx.boards[ALICE]);
    let change = json!({"username": "alice", "role": BoardRole::Viewer.as_str()});

    // An owner-only route refuses the member's token
    let owner_only = call(
        &fx.app,
        "PUT",
        &members,
        &[("authorization", &bearer)],
        Some(change),
    )
    .await;
    assert_eq!(
        owner_only.status,
        StatusCode::FORBIDDEN,
        "{}",
        owner_only.body
    );
    let message = owner_only.body["message"].as_str().expect("message");
    let owner_role = format!("below the {} role", BoardRole::Owner.as_str());
    assert!(message.contains(&owner_role), "{message}");

    // A viewer's token reads and is refused a write on its role
    join_alice_board(&fx, BoardRole::Viewer);
    let read = read_with(&fx, &bearer, &uri).await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);
    let rename = call(
        &fx.app,
        "PATCH",
        &uri,
        &[("authorization", &bearer)],
        Some(json!({"name": "Renamed"})),
    )
    .await;
    assert_eq!(rename.status, StatusCode::FORBIDDEN, "{}", rename.body);
    let message = rename.body["message"].as_str().expect("message");
    let member_role = format!("below the {} role", BoardRole::Member.as_str());
    assert!(message.contains(&member_role), "{message}");
    let row = fx.db.task(&task).expect("read").expect("task");
    assert_eq!(row.name, "Card");
}

#[tokio::test]
async fn token_naming_a_board_the_member_neither_owns_nor_joined_should_answer_as_unknown() {
    let fx = Fixture::new();
    let before = bobs_token_total(&fx);

    // Name a board of another account and a board that does not exist
    let stranger = bobs_token_on(&fx, &[&fx.boards[ALICE]]).await;
    let missing = bobs_token_on(&fx, &[&"no-such-board".to_string()]).await;

    // Both answer as unknown and no token is made
    assert_eq!(
        stranger.status,
        StatusCode::BAD_REQUEST,
        "{}",
        stranger.body
    );
    assert_eq!(missing.status, StatusCode::BAD_REQUEST, "{}", missing.body);
    let named = |reply: &Reply, id: &str| {
        reply
            .body
            .as_str()
            .is_some_and(|text| text.contains(&format!("unknown board: {id}")))
    };
    assert!(named(&stranger, &fx.boards[ALICE]), "{}", stranger.body);
    assert!(named(&missing, "no-such-board"), "{}", missing.body);
    assert_eq!(bobs_token_total(&fx), before);
}

#[tokio::test]
async fn child_naming_a_board_outside_its_issuers_set_should_stay_refused_as_unreachable() {
    let fx = Fixture::new();

    // Issue from a token whose set holds one board of the account
    let (_, lead) = issuer_token(
        &fx,
        Some(&[Permission::TokensIssue, Permission::TasksRead]),
        BoardAccess::Only(BTreeSet::from([fx.boards[ALICE].clone()])),
        None,
    );
    let before = token_total(&fx);
    let outside = fx
        .db
        .create_board(&fx.alice, "Outside")
        .expect("outside board");

    // A child naming a board outside that set is refused as unreachable
    let refused = issue_child(
        &fx,
        &lead,
        json!({"name": "kid", "permissions": [Permission::TasksRead.name()], "boards": [outside]}),
    )
    .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert_eq!(
        refused.body["message"],
        "the child asks for a board the calling token does not reach"
    );
    assert_eq!(token_total(&fx), before);
}

#[tokio::test]
async fn child_of_a_members_token_on_a_joined_board_should_follow_the_members_role() {
    let fx = Fixture::new();
    let task = acting_task(&fx);

    // Join the board and issue from a member token whose set holds it
    join_alice_board(&fx, BoardRole::Member);
    let (mut record, raw) = new_api_token_record(&fx.bob, "issuer", AuthScope::Provision, None);
    record.permissions = BTreeSet::from([
        Permission::TokensIssue,
        Permission::TasksRead,
        Permission::TasksEdit,
    ]);
    record.boards = BoardAccess::Only(BTreeSet::from([fx.boards[ALICE].clone()]));
    fx.db.create_api_token(&record).expect("issuer");

    // The child names the joined board and holds what the issuer holds
    let made = issue_child(
        &fx,
        &format!("Bearer {raw}"),
        json!({
            "name": "kid",
            "permissions": [Permission::TasksRead.name(), Permission::TasksEdit.name()],
            "boards": [fx.boards[ALICE]],
        }),
    )
    .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let bearer = format!("Bearer {}", made.body["raw_token"].as_str().expect("raw"));
    let uri = format!("/api/tasks/{task}");

    // The child writes while the issuer is a member
    let written = rename_with(&fx, &bearer, &uri, "Renamed").await;
    assert_eq!(written.status, StatusCode::OK, "{}", written.body);

    // After the issuer becomes a viewer the child reads and is refused a write
    join_alice_board(&fx, BoardRole::Viewer);
    let read = read_with(&fx, &bearer, &uri).await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);
    let refused = rename_with(&fx, &bearer, &uri, "Again").await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    let row = fx.db.task(&task).expect("read").expect("task");
    assert_eq!(row.name, "Renamed");
}

#[must_use]
fn all_grant_names() -> BTreeSet<String> {
    Permission::all_grant()
        .iter()
        .map(|permission| permission.name().to_string())
        .collect()
}

#[tokio::test]
async fn all_grant_should_cover_a_permission_added_later() {
    let fx = Fixture::new();
    let task = acting_task(&fx);

    // Store an all token whose list predates every permission but one
    let (mut record, raw) = new_api_token_record(&fx.alice, "all-old", AuthScope::Admin, None);
    record.permissions = BTreeSet::from([Permission::BoardsRead]);
    record.all = true;
    fx.db.create_api_token(&record).expect("token");

    // The check reads the grant, not the stored list
    let held = permission_names(&whoami(&fx, &raw).await);
    assert_eq!(held, all_grant_names());
    let uri = format!("/api/tasks/{task}/comments");
    let written = act(&raw, &fx, "POST", &uri, json!({"body": "added later"})).await;
    assert_eq!(written.status, StatusCode::OK, "{}", written.body);

    // The same list without the flag is refused the permission the list lacks
    let (mut plain, plain_raw) =
        new_api_token_record(&fx.alice, "plain-old", AuthScope::Admin, None);
    plain.permissions = BTreeSet::from([Permission::BoardsRead]);
    fx.db.create_api_token(&plain).expect("token");
    let refused = act(&plain_raw, &fx, "POST", &uri, json!({"body": "refused"})).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
}

#[tokio::test]
async fn all_grant_should_leave_out_the_grant_only_permissions() {
    let fx = Fixture::new();
    let task = acting_task(&fx);
    let raw = browser_token(&fx, json!({"name": "everything", "preset": "all"})).await;

    // The grant lists none of the three grant-only permissions
    let held = permission_names(&whoami(&fx, &raw).await);
    for grant_only in ["tasks.edit_locked", "comments.decide_locked", "bin.empty"] {
        assert!(!held.contains(grant_only), "{grant_only}");
    }

    // A needs:human card refuses the token an escalation and a decision note
    fx.db
        .set_task_labels(&task, &["needs:human".to_string()])
        .expect("labels");
    let escalate = format!("/api/tasks/{task}/escalate");
    let body = json!({"tier": "lead", "reason": "why"});
    let escalated = act(&raw, &fx, "POST", &escalate, body).await;
    assert_eq!(
        escalated.status,
        StatusCode::FORBIDDEN,
        "{}",
        escalated.body
    );
    assert_eq!(escalated.body["code"], "card_locked");
    let comments = format!("/api/tasks/{task}/comments");
    let decided = act(
        &raw,
        &fx,
        "POST",
        &comments,
        json!({"body": "Chip chose A", "kind": "decision"}),
    )
    .await;
    assert_eq!(decided.status, StatusCode::FORBIDDEN, "{}", decided.body);
    assert_eq!(decided.body["code"], "card_locked");
    let row = fx.db.task(&task).expect("read").expect("task");
    assert!(row.comments.is_empty());

    // Emptying the bin is refused for the missing permission
    let bin = format!("/api/boards/{}/bin", fx.boards[ALICE]);
    let emptied = act(&raw, &fx, "DELETE", &bin, json!({})).await;
    assert_eq!(emptied.status, StatusCode::FORBIDDEN, "{}", emptied.body);
    assert_eq!(emptied.body["code"], "permission_denied");
    assert_eq!(emptied.body["permission"], "bin.empty");
}

#[tokio::test]
async fn standard_roles_should_hold_all() {
    let fx = Fixture::new();
    let implementer = standard_role(&fx, "implementer").await;
    let reviewer = standard_role(&fx, "reviewer").await;
    assert_eq!(implementer["all"], false);

    // A role set to all lists the expanded grant and keeps its id
    let uri = format!(
        "/api/v1/agent-roles/{}",
        implementer["id"].as_str().expect("id")
    );
    let patched = fx
        .browse(ALICE, "PATCH", &uri, Some(json!({"all": true})))
        .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
    assert_eq!(patched.body["all"], true);
    assert_eq!(patched.body["id"], implementer["id"]);
    let expanded = permission_names(&patched.body);
    assert!(all_grant_names().is_subset(&expanded), "{expanded:?}");
    assert!(expanded.contains("tokens.issue"));

    // A stored role left alone stays as it was
    let untouched = standard_role(&fx, "reviewer").await;
    assert_eq!(untouched["all"], false);
    assert_eq!(permission_names(&untouched), permission_names(&reviewer));

    // An all issuer and an all role make an all child without tokens.issue
    let all_issuer = format!(
        "Bearer {}",
        browser_token(&fx, json!({"name": "all-issuer", "preset": "all"})).await
    );
    let made = issue_child(
        &fx,
        &all_issuer,
        json!({"name": "all-kid", "role_id": implementer["id"]}),
    )
    .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert_eq!(made.body["all"], true);
    let kid = permission_names(&made.body);
    assert!(
        all_grant_names()
            .difference(&kid)
            .all(|name| name == "tokens.issue")
    );
    assert!(!kid.contains("tokens.issue"));
    assert!(kid.contains("comments.write") && kid.contains("webhooks.manage"));

    // An all issuer and a role that is not all make a child with the role's list
    let plain = issue_child(
        &fx,
        &all_issuer,
        json!({"name": "plain-kid", "role_id": reviewer["id"]}),
    )
    .await;
    assert_eq!(plain.status, StatusCode::OK, "{}", plain.body);
    assert_eq!(plain.body["all"], false);
    let mut role_list = permission_names(&reviewer);
    role_list.remove("tokens.issue");
    assert_eq!(permission_names(&plain.body), role_list);

    // An issuer that is not all and an all role make a child with the issuer's cut and all false
    let (_, lead) = issuer_token(&fx, None, BoardAccess::All, None);
    let cut = issue_child(
        &fx,
        &lead,
        json!({"name": "cut-kid", "role_id": implementer["id"]}),
    )
    .await;
    assert_eq!(cut.status, StatusCode::OK, "{}", cut.body);
    assert_eq!(cut.body["all"], false);
    let held: BTreeSet<String> = Preset::Lead
        .permissions()
        .iter()
        .map(|permission| permission.name().to_string())
        .filter(|name| name != "tokens.issue")
        .collect();
    assert_eq!(permission_names(&cut.body), held);
}

#[tokio::test]
async fn role_tokens_should_carry_no_preset_and_the_next_label_on_every_issue_path() {
    let fx = Fixture::new();
    let role = fx
        .db
        .create_agent_role(
            fx.alice.as_str(),
            "everything",
            Permission::all_grant(),
            true,
        )
        .expect("all role");
    assert!(
        fx.db
            .grant_agent_role(fx.alice.as_str(), &role.id, &fx.boards[ALICE])
            .expect("grant")
    );
    let mut raws = Vec::new();

    // The browser issues the first
    let body = json!({"name": "by-browser", "role_id": role.id});
    raws.push(browser_token(&fx, body).await);

    // An all parent token issues the second as a child
    let parent = browser_token(&fx, json!({"name": "parent", "preset": "all"})).await;
    let body = json!({"name": "by-parent", "role_id": role.id});
    let child = issue_child(&fx, &format!("Bearer {parent}"), body).await;
    assert_eq!(child.status, StatusCode::OK, "{}", child.body);
    raws.push(child.body["raw_token"].as_str().expect("raw").to_string());

    // An opted-in token issues the third
    let (_, maker) = opted_in_maker(&fx, "maker").await;
    let body = json!({"name": "by-maker", "role_id": role.id});
    let made = act(&maker, &fx, "POST", TOKENS_URI, body).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    raws.push(made.body["raw_token"].as_str().expect("raw").to_string());

    // An approved all device request with the role picked issues the fourth when it is polled
    let (code, device) = start_pairing(&fx, "by-device", "all").await;
    let form = format!("user_code={code}&role_id={}", role.id);
    let approved = browser_form(&fx, "/device/approve", &form).await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);
    let polled = poll_pairing(&fx, &device).await;
    assert_eq!(polled.status, StatusCode::OK, "{}", polled.body);
    raws.push(polled.body["token"].as_str().expect("token").to_string());

    for (index, raw) in raws.iter().enumerate() {
        let who = whoami(&fx, raw).await;
        let label = format!("agent-{}", index + 1);
        assert_eq!(who["preset"], Value::Null, "{label}");
        assert_eq!(who["all"], true, "{label}");
        assert_eq!(who["role_name"], "everything", "{label}");
        assert_eq!(who["label"], label.as_str());
    }
}

#[tokio::test]
async fn all_preset_should_be_refused_a_child_of_a_token_that_is_not_all() {
    let fx = Fixture::new();
    let (_, lead) = issuer_token(&fx, None, BoardAccess::All, None);
    let refused = issue_child(&fx, &lead, json!({"name": "wide", "preset": "all"})).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert_eq!(refused.body["code"], "forbidden");
}

#[tokio::test]
async fn whoami_should_report_an_all_grant() {
    let fx = Fixture::new();

    // The create answer, the token list and whoami carry all and the expanded list
    let made = post_token(&fx, ALICE, json!({"name": "everything", "preset": "all"})).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert_eq!(made.body["all"], true);
    assert_eq!(permission_names(&made.body), all_grant_names());
    let raw = made.body["raw_token"].as_str().expect("raw").to_string();
    let id = made.body["id"].as_str().expect("id");
    let listed = listed_token(&fx, id).await;
    assert_eq!(listed["all"], true);
    assert_eq!(permission_names(&listed), all_grant_names());
    let who = whoami(&fx, &raw).await;
    assert_eq!(who["all"], true);
    assert_eq!(who["preset"], "all");
    assert_eq!(permission_names(&who), all_grant_names());

    // A child of it answers all too, without tokens.issue
    let child = issue_child(
        &fx,
        &format!("Bearer {raw}"),
        json!({"name": "all-kid", "preset": "all"}),
    )
    .await;
    assert_eq!(child.status, StatusCode::OK, "{}", child.body);
    assert_eq!(child.body["all"], true);
    let child_raw = child.body["raw_token"].as_str().expect("raw");
    let child_who = whoami(&fx, child_raw).await;
    assert_eq!(child_who["all"], true);
    assert!(!permission_names(&child_who).contains("tokens.issue"));

    // A token that is not all answers false, and so does a role until it is set to all
    let plain = browser_token(&fx, json!({"name": "plain", "preset": "work"})).await;
    assert_eq!(whoami(&fx, &plain).await["all"], false);
    let role = fx.create(ALICE, "everyone").await;
    assert_eq!(role["all"], false);
    let all_role = fx
        .browse(
            ALICE,
            "POST",
            "/api/v1/agent-roles",
            Some(json!({"name": "all-role", "all": true})),
        )
        .await;
    assert_eq!(all_role.status, StatusCode::OK, "{}", all_role.body);
    assert_eq!(all_role.body["all"], true);
    assert!(all_grant_names().is_subset(&permission_names(&all_role.body)));
}

#[tokio::test]
async fn all_root_token_should_manage_agent_roles() {
    let fx = Fixture::new();
    let raw = browser_token(&fx, json!({"name": "everything", "preset": "all"})).await;

    // Create a custom role, and one that holds the all grant
    let create = json!({"name": "planner", "permissions": ["tasks.read", "tasks.claim"]});
    let made = act(&raw, &fx, "POST", "/api/v1/agent-roles", create).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert_eq!(made.body["name"], "planner");
    assert_eq!(made.body["all"], false);
    let uri = role_uri(&made.body);
    let wide = json!({"name": "wide", "all": true});
    let wide = act(&raw, &fx, "POST", "/api/v1/agent-roles", wide).await;
    assert_eq!(wide.status, StatusCode::OK, "{}", wide.body);
    assert_eq!(wide.body["all"], true);

    // Edit the template and the all flag
    let edit = json!({"permissions": ["tasks.read", "tasks.edit"], "all": true});
    let edited = act(&raw, &fx, "PATCH", &uri, edit).await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.body);
    assert_eq!(edited.body["all"], true);
    assert!(all_grant_names().is_subset(&permission_names(&edited.body)));
    let edit = json!({"permissions": ["tasks.read", "tasks.edit"], "all": false});
    let edited = act(&raw, &fx, "PATCH", &uri, edit).await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.body);
    assert_eq!(edited.body["all"], false);
    assert_eq!(
        edited.body["permissions"],
        json!(["tasks.read", "tasks.edit"])
    );

    // Rename it, keeping its id, under the same name rules as the browser
    let renamed = act(&raw, &fx, "PATCH", &uri, json!({"name": "shaper"})).await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.body);
    assert_eq!(renamed.body["name"], "shaper");
    assert_eq!(renamed.body["id"], made.body["id"]);
    for name in ["wide", "Bad Name"] {
        let refused = act(&raw, &fx, "PATCH", &uri, json!({"name": name})).await;
        assert_eq!(
            refused.status,
            StatusCode::BAD_REQUEST,
            "{name}: {}",
            refused.body
        );
    }

    // Delete it
    let deleted = act(&raw, &fx, "DELETE", &uri, json!({})).await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    assert_eq!(deleted.body["deleted"], made.body["id"]);
    let gone = fx.bearer(ALICE, "GET", &uri, None).await;
    assert_eq!(
        (gone.status, gone.code.as_deref()),
        (StatusCode::NOT_FOUND, Some("unknown_role"))
    );
}

#[tokio::test]
async fn all_root_token_should_not_write_another_accounts_role() {
    let fx = Fixture::new();
    let raw = browser_token(&fx, json!({"name": "everything", "preset": "all"})).await;
    let foreign = fx.create(BOB, "planner").await;
    let uri = role_uri(&foreign);

    // Edit and delete the other account's role with an all root token
    let edited = act(&raw, &fx, "PATCH", &uri, json!({"name": "taken-over"})).await;
    let deleted = act(&raw, &fx, "DELETE", &uri, json!({})).await;

    // Both answer as for a missing role
    for refused in [edited, deleted] {
        assert_eq!(
            (refused.status, refused.code.as_deref()),
            (StatusCode::NOT_FOUND, Some("unknown_role")),
            "{}",
            refused.body
        );
    }

    // The role is unchanged
    let after = fx.browse(BOB, "GET", &uri, None).await;
    assert_eq!(after.body, foreign);
}

#[tokio::test]
async fn all_root_token_should_not_write_a_grant_only_permission_into_a_role() {
    let fx = Fixture::new();
    let raw = browser_token(&fx, json!({"name": "everything", "preset": "all"})).await;
    let role = fx.create(ALICE, "planner").await;
    let uri = role_uri(&role);

    // The token holds none of the grant-only permissions, so it cannot write them
    for grant_only in ["tasks.edit_locked", "comments.decide_locked", "bin.empty"] {
        let permissions = json!(["tasks.read", grant_only]);
        let create = json!({"name": "sneaky", "permissions": permissions});
        let made = act(&raw, &fx, "POST", "/api/v1/agent-roles", create).await;
        let edited = act(
            &raw,
            &fx,
            "PATCH",
            &uri,
            json!({"permissions": permissions}),
        )
        .await;
        for refused in [made, edited] {
            assert_eq!(
                (refused.status, refused.code.as_deref()),
                (StatusCode::FORBIDDEN, Some("exceeds_grant")),
                "{grant_only}: {}",
                refused.body
            );
        }
    }

    // The role is unchanged
    let after = fx.browse(ALICE, "GET", &uri, None).await;
    assert_eq!(after.body, role);

    // The browser keeps writing them
    let body = json!({"permissions": ["tasks.read", "bin.empty"]});
    let owner = fx.browse(ALICE, "PATCH", &uri, Some(body)).await;
    assert_eq!(owner.status, StatusCode::OK, "{}", owner.body);
}

#[tokio::test]
async fn role_writes_should_refuse_a_token_without_root_all() {
    let fx = Fixture::new();
    let role = fx.create(ALICE, "planner").await;
    let uri = role_uri(&role);

    // Mint an all child, a root admin token and a root lead token
    let all_root = browser_token(&fx, json!({"name": "everything", "preset": "all"})).await;
    let child = issue_child(
        &fx,
        &format!("Bearer {all_root}"),
        json!({"name": "all-kid", "preset": "all"}),
    )
    .await;
    assert_eq!(child.status, StatusCode::OK, "{}", child.body);
    assert_eq!(child.body["all"], true);
    let child = child.body["raw_token"].as_str().expect("raw").to_string();
    let admin = browser_token(&fx, json!({"name": "admin", "preset": "admin"})).await;
    let lead = browser_token(&fx, json!({"name": "lead", "preset": "lead"})).await;

    // Each token is refused every role write
    let create = json!({"name": "sneaky", "permissions": ["tasks.read"]});
    for (who, raw) in [("child", &child), ("admin", &admin), ("lead", &lead)] {
        for (method, target, body) in [
            ("POST", "/api/v1/agent-roles", create.clone()),
            ("PATCH", uri.as_str(), json!({"name": "renamed"})),
            ("DELETE", uri.as_str(), json!({})),
        ] {
            let refused = act(raw, &fx, method, target, body).await;
            assert_eq!(
                refused.status,
                StatusCode::FORBIDDEN,
                "{who} {method} {target}: {}",
                refused.body
            );
            if who != "lead" {
                assert_eq!(refused.code.as_deref(), Some("session_required"), "{who}");
            }
        }
    }

    // Nothing changed
    let after = fx.browse(ALICE, "GET", &uri, None).await;
    assert_eq!(after.body, role);
    let roles = fx.bearer(ALICE, "GET", "/api/v1/agent-roles", None).await;
    assert_eq!(roles.body.as_array().expect("list").len(), 1);
}

const TOKENS_URI: &str = "/api/v1/auth/tokens";

/// Makes an all token with the opt-in in the browser and returns its id and raw token.
async fn opted_in_maker(fx: &Fixture, name: &str) -> (String, String) {
    let body = json!({"name": name, "preset": "all", "issues_roots": true});
    let made = post_token(fx, ALICE, body).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert_eq!(made.body["issues_roots"], true);
    (
        made.body["id"].as_str().expect("id").to_string(),
        made.body["raw_token"].as_str().expect("raw").to_string(),
    )
}

fn stored_token(fx: &Fixture, id: &str) -> Option<ApiTokenRecord> {
    fx.db
        .list_account_api_tokens(&fx.alice)
        .expect("list")
        .into_iter()
        .find(|token| token.id == id)
}

fn stored_named(fx: &Fixture, name: &str) -> ApiTokenRecord {
    fx.db
        .list_account_api_tokens(&fx.alice)
        .expect("list")
        .into_iter()
        .find(|token| token.name == name)
        .expect("stored token")
}

async fn bearer_form(fx: &Fixture, raw: &str, uri: &str, form: &str) -> Reply {
    let bearer = format!("Bearer {raw}");
    let headers = [("host", "pomb.test"), ("authorization", bearer.as_str())];
    call_form(&fx.app, uri, &headers, form).await
}

async fn browser_form(fx: &Fixture, uri: &str, form: &str) -> Reply {
    let headers = [
        ("host", "pomb.test"),
        ("cookie", fx.cookies[ALICE].as_str()),
        ("sec-fetch-site", "same-origin"),
    ];
    call_form(&fx.app, uri, &headers, form).await
}

/// Starts a device request for `preset` and returns its user code and device code.
async fn start_pairing(fx: &Fixture, name: &str, preset: &str) -> (String, String) {
    let body = json!({"client_name": name, "preset": preset});
    let started = call(&fx.app, "POST", "/api/v1/auth/device", &[], Some(body)).await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.body);
    (
        started.body["user_code"]
            .as_str()
            .expect("code")
            .to_string(),
        started.body["device_code"]
            .as_str()
            .expect("device code")
            .to_string(),
    )
}

async fn poll_pairing(fx: &Fixture, device_code: &str) -> Reply {
    let body = json!({"device_code": device_code});
    let uri = "/api/v1/auth/device/token";
    call(&fx.app, "POST", uri, &[], Some(body)).await
}

#[tokio::test]
async fn opted_in_token_should_issue_root_tokens() {
    let fx = Fixture::new();
    let (maker_id, maker) = opted_in_maker(&fx, "maker").await;

    // Whoami and the token list show the opt-in
    assert_eq!(whoami(&fx, &maker).await["issues_roots"], true);
    assert_eq!(listed_token(&fx, &maker_id).await["issues_roots"], true);

    // The opted-in token creates a root token over Bearer, which names it as its maker
    let body = json!({"name": "made", "preset": "work"});
    let made = act(&maker, &fx, "POST", TOKENS_URI, body).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert_eq!(made.body["issued_by"], maker_id);
    assert_eq!(made.body["issues_roots"], false);
    assert_eq!(made.body["parent_id"], Value::Null);
    let record = stored_named(&fx, "made");
    assert_eq!(record.issued_by.as_deref(), Some(maker_id.as_str()));
    assert_eq!(record.parent_id, None);
    let made_raw = made.body["raw_token"].as_str().expect("raw");
    assert_eq!(whoami(&fx, made_raw).await["issues_roots"], false);

    // A made all token never carries the opt-in
    let body = json!({"name": "wide", "preset": "all"});
    let wide = act(&maker, &fx, "POST", TOKENS_URI, body).await;
    assert_eq!(wide.status, StatusCode::OK, "{}", wide.body);
    assert_eq!(wide.body["all"], true);
    assert_eq!(wide.body["issues_roots"], false);

    // The opted-in token approves a device pairing over Bearer, and the paired token names it
    let (code, device) = start_pairing(&fx, "pairing", "read").await;
    let form = format!("user_code={code}");
    let approved = bearer_form(&fx, &maker, "/device/approve", &form).await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);
    let polled = poll_pairing(&fx, &device).await;
    assert_eq!(polled.status, StatusCode::OK, "{}", polled.body);
    let paired = stored_named(&fx, "pairing");
    assert_eq!(paired.issued_by.as_deref(), Some(maker_id.as_str()));
    assert_eq!(paired.parent_id, None);
    assert!(!paired.issues_roots);

    // It denies one too
    let (code, device) = start_pairing(&fx, "unwanted", "read").await;
    let form = format!("user_code={code}");
    let denied = bearer_form(&fx, &maker, "/device/deny", &form).await;
    assert_eq!(denied.status, StatusCode::OK, "{}", denied.body);
    let polled = poll_pairing(&fx, &device).await;
    assert_eq!(polled.status, StatusCode::FORBIDDEN, "{}", polled.body);
}

#[tokio::test]
async fn made_root_token_should_stay_within_its_maker() {
    let fx = Fixture::new();
    let boards = json!([fx.boards[ALICE]]);
    let body = json!({
        "name": "maker",
        "preset": "all",
        "issues_roots": true,
        "boards": boards,
        "expires_in_days": 1,
    });
    let made = post_token(&fx, ALICE, body).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let maker = made.body["raw_token"].as_str().expect("raw").to_string();
    let ends = made.body["expires_at"].as_i64().expect("expiry");

    // A made token with no expiry gets its maker's, and one that asks for longer does too
    let body = json!({"name": "open", "preset": "read", "boards": boards});
    let open = act(&maker, &fx, "POST", TOKENS_URI, body).await;
    assert_eq!(open.status, StatusCode::OK, "{}", open.body);
    assert_eq!(open.body["expires_at"], ends);
    let body = json!({"name": "long", "preset": "read", "boards": boards, "expires_in_days": 30});
    let long = act(&maker, &fx, "POST", TOKENS_URI, body).await;
    assert_eq!(long.status, StatusCode::OK, "{}", long.body);
    assert_eq!(long.body["expires_at"], ends);

    // A board the maker lacks is refused
    let held = token_total(&fx);
    let body = json!({"name": "wider", "preset": "read", "boards": "all"});
    let wider = act(&maker, &fx, "POST", TOKENS_URI, body).await;
    assert_eq!(
        (wider.status, wider.code.as_deref()),
        (StatusCode::FORBIDDEN, Some("exceeds_grant")),
        "{}",
        wider.body
    );
    assert_eq!(token_total(&fx), held);
}

/// Makes an all token with the opt-in in the browser that lets its children live `hours`.
async fn opted_in_maker_with_lifetime(fx: &Fixture, hours: i64) -> String {
    let body = json!({
        "name": "maker",
        "preset": "all",
        "issues_roots": true,
        "child_lifetime_hours": hours,
    });
    let made = post_token(fx, ALICE, body).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    made.body["raw_token"].as_str().expect("raw").to_string()
}

#[tokio::test]
async fn made_root_token_should_be_refused_a_child_lifetime_above_its_maker() {
    let fx = Fixture::new();

    // A maker that lets its children live 1 hour
    let maker = opted_in_maker_with_lifetime(&fx, 1).await;
    let held = token_total(&fx);

    // A made token that asks for 8 hours is refused
    let body = json!({"name": "greedy", "preset": "all", "child_lifetime_hours": 8});
    let refused = act(&maker, &fx, "POST", TOKENS_URI, body).await;

    // The refusal names the field and nothing is stored
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert!(
        refused
            .body
            .to_string()
            .contains("child_lifetime_hours is above")
    );
    assert_eq!(token_total(&fx), held);
}

#[tokio::test]
async fn made_root_token_should_default_its_child_lifetime_to_its_maker() {
    let fx = Fixture::new();

    // A maker that lets its children live 5 hours
    let maker = opted_in_maker_with_lifetime(&fx, 5).await;

    // A made token that asks for no lifetime
    let body = json!({"name": "plain", "preset": "all"});
    let made = act(&maker, &fx, "POST", TOKENS_URI, body).await;

    // It takes the maker's lifetime, not the default of 1
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert_eq!(made.body["child_lifetime_hours"], 5);
    assert_eq!(stored_named(&fx, "plain").child_lifetime_hours, 5);
}

#[tokio::test]
async fn made_root_token_should_accept_a_child_lifetime_at_or_below_its_maker() {
    let fx = Fixture::new();

    // A maker that lets its children live 5 hours
    let maker = opted_in_maker_with_lifetime(&fx, 5).await;

    // Made tokens that ask for 5 and for 2 hours keep the value sent
    for (name, hours) in [("equal", 5), ("lower", 2)] {
        let body = json!({"name": name, "preset": "all", "child_lifetime_hours": hours});
        let made = act(&maker, &fx, "POST", TOKENS_URI, body).await;
        assert_eq!(made.status, StatusCode::OK, "{}", made.body);
        assert_eq!(stored_named(&fx, name).child_lifetime_hours, hours);
    }
}

#[tokio::test]
async fn browser_made_token_should_keep_the_child_lifetime_range_one_to_eight() {
    let fx = Fixture::new();

    // The ends of the range are accepted as sent
    for (name, hours) in [("low", 1), ("high", 8)] {
        let body = json!({"name": name, "preset": "read", "child_lifetime_hours": hours});
        let made = post_token(&fx, ALICE, body).await;
        assert_eq!(made.status, StatusCode::OK, "{}", made.body);
        assert_eq!(stored_named(&fx, name).child_lifetime_hours, hours);
    }

    // A token that asks for none gets the default of 1 hour
    let body = json!({"name": "unset", "preset": "read"});
    let made = post_token(&fx, ALICE, body).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert_eq!(stored_named(&fx, "unset").child_lifetime_hours, 1);

    // A value outside the range is refused
    for (name, hours) in [("zero", 0), ("nine", 9)] {
        let body = json!({"name": name, "preset": "read", "child_lifetime_hours": hours});
        let refused = post_token(&fx, ALICE, body).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    }
}

#[tokio::test]
async fn made_root_token_as_a_role_should_cap_its_child_lifetime_at_its_maker() {
    let fx = Fixture::new();
    let role = standard_role(&fx, "implementer").await;

    // A maker that lets its children live 5 hours
    let maker = opted_in_maker_with_lifetime(&fx, 5).await;
    let held = token_total(&fx);

    // A role token that asks for 8 hours is refused and nothing is stored
    let body = json!({"name": "high", "role_id": role["id"], "child_lifetime_hours": 8});
    let refused = act(&maker, &fx, "POST", TOKENS_URI, body).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(token_total(&fx), held);

    // One that asks for 2 hours keeps them
    let body = json!({"name": "low", "role_id": role["id"], "child_lifetime_hours": 2});
    let low = act(&maker, &fx, "POST", TOKENS_URI, body).await;
    assert_eq!(low.status, StatusCode::OK, "{}", low.body);
    assert_eq!(stored_named(&fx, "low").child_lifetime_hours, 2);

    // One that asks for none takes the maker's 5
    let body = json!({"name": "unset", "role_id": role["id"]});
    let unset = act(&maker, &fx, "POST", TOKENS_URI, body).await;
    assert_eq!(unset.status, StatusCode::OK, "{}", unset.body);
    assert_eq!(stored_named(&fx, "unset").child_lifetime_hours, 5);
}

#[tokio::test]
async fn opted_in_token_should_make_a_root_token_as_a_role_within_itself() {
    let fx = Fixture::new();
    let role = standard_role(&fx, "implementer").await;
    let (_, maker) = opted_in_maker(&fx, "maker").await;

    // The role's template and board grants stamp the made token
    let body = json!({"name": "impl", "role_id": role["id"]});
    let made = act(&maker, &fx, "POST", TOKENS_URI, body).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert_eq!(made.body["role_name"], "implementer");
    assert_eq!(made.body["parent_id"], Value::Null);
    assert_eq!(made.body["issues_roots"], false);
    assert!(made.body["issued_by"].is_string());
    assert_eq!(permission_names(&made.body), permission_names(&role));

    // A template the maker cannot hold is refused and nothing is made
    let uri = format!("/api/v1/agent-roles/{}", role["id"].as_str().expect("id"));
    let widened = json!({"permissions": ["tasks.read", "tasks.edit_locked"]});
    let patched = fx.browse(ALICE, "PATCH", &uri, Some(widened)).await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
    let held = token_total(&fx);
    let body = json!({"name": "locked", "role_id": role["id"]});
    let refused = act(&maker, &fx, "POST", TOKENS_URI, body).await;
    assert_exceeds_grant(&refused);
    assert_eq!(token_total(&fx), held);
}

#[tokio::test]
async fn paired_token_should_stay_within_the_token_that_approved_it() {
    let fx = Fixture::new();
    let body = json!({
        "name": "maker",
        "preset": "all",
        "issues_roots": true,
        "boards": [fx.boards[ALICE]],
        "expires_in_days": 1,
    });
    let made = post_token(&fx, ALICE, body).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let maker_id = made.body["id"].as_str().expect("id").to_string();
    let maker = made.body["raw_token"].as_str().expect("raw").to_string();
    let ends = made.body["expires_at"].as_i64().expect("expiry");
    fx.db.create_board(&fx.alice, "Second").expect("board");

    // A request for every board is wider than the maker's one board
    let (code, device) = start_pairing(&fx, "wide", "read").await;
    let form = format!("user_code={code}");
    let refused = bearer_form(&fx, &maker, "/device/approve", &form).await;
    assert_eq!(
        (refused.status, refused.code.as_deref()),
        (StatusCode::FORBIDDEN, Some("exceeds_grant")),
        "{}",
        refused.body
    );
    let polled = poll_pairing(&fx, &device).await;
    assert_eq!(polled.status, StatusCode::PRECONDITION_REQUIRED);

    // A request for the maker's board with no expiry gets the maker's expiry
    let body = json!({"client_name": "narrow", "preset": "read", "boards": ["Alice"]});
    let started = call(&fx.app, "POST", "/api/v1/auth/device", &[], Some(body)).await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.body);
    let code = started.body["user_code"].as_str().expect("code");
    let device = started.body["device_code"].as_str().expect("device");
    let form = format!("user_code={code}&expires_in_hours=never");
    let approved = bearer_form(&fx, &maker, "/device/approve", &form).await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);
    assert_eq!(poll_pairing(&fx, device).await.status, StatusCode::OK);
    assert_eq!(stored_named(&fx, "narrow").expires_at, Some(ends));

    // A maker revoked before the poll leaves nothing to pair
    let body = json!({"client_name": "late", "preset": "read", "boards": ["Alice"]});
    let started = call(&fx.app, "POST", "/api/v1/auth/device", &[], Some(body)).await;
    let code = started.body["user_code"].as_str().expect("code");
    let device = started.body["device_code"].as_str().expect("device");
    let form = format!("user_code={code}");
    let approved = bearer_form(&fx, &maker, "/device/approve", &form).await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);
    let uri = format!("{TOKENS_URI}/{maker_id}");
    let revoked = fx.browse(ALICE, "DELETE", &uri, None).await;
    assert_eq!(revoked.status, StatusCode::OK, "{}", revoked.body);
    let polled = poll_pairing(&fx, device).await;
    assert_eq!(polled.status, StatusCode::FORBIDDEN, "{}", polled.body);
    let names: Vec<String> = fx
        .db
        .list_account_api_tokens(&fx.alice)
        .expect("list")
        .into_iter()
        .map(|token| token.name)
        .collect();
    assert!(!names.contains(&"late".to_string()), "{names:?}");
}

#[tokio::test]
async fn made_token_row_should_sit_under_its_maker() {
    let fx = Fixture::new();
    let (maker_id, maker) = opted_in_maker(&fx, "maker").await;

    // The opted-in token makes a root token
    let body = json!({"name": "made", "preset": "work"});
    let made = act(&maker, &fx, "POST", TOKENS_URI, body).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let made_id = made.body["id"].as_str().expect("id");

    // The made row names the maker as its parent and the maker's row has none
    let html = settings_html(&fx).await;
    let row = format!("data-id=\"{made_id}\" data-parent=\"{maker_id}\"");
    assert!(html.contains(&row), "{html}");
    let root = format!("data-id=\"{maker_id}\" data-parent=\"\"");
    assert!(html.contains(&root), "{html}");
}

#[tokio::test]
async fn role_made_token_should_record_its_maker() {
    let fx = Fixture::new();
    let role = standard_role(&fx, "implementer").await;
    let (maker_id, maker) = opted_in_maker(&fx, "maker").await;

    // The opted-in token makes a token as a role
    let body = json!({"name": "impl", "role_id": role["id"]});
    let made = act(&maker, &fx, "POST", TOKENS_URI, body).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);

    // The reply and the stored token both name the maker
    assert_eq!(made.body["issued_by"], maker_id);
    let record = stored_named(&fx, "impl");
    assert_eq!(record.issued_by.as_deref(), Some(maker_id.as_str()));
    assert_eq!(record.parent_id, None);
}

#[tokio::test]
async fn token_edit_should_refuse_the_opt_in_with_session_required() {
    let fx = Fixture::new();
    let (maker_id, _) = opted_in_maker(&fx, "maker").await;
    let uri = format!("{TOKENS_URI}/{maker_id}");

    // An edit that sets the opt-in is refused with the stable code
    let refused = fx
        .browse(ALICE, "PATCH", &uri, Some(json!({"issues_roots": false})))
        .await;
    assert_eq!(
        (refused.status, refused.code.as_deref()),
        (StatusCode::FORBIDDEN, Some("session_required")),
        "{}",
        refused.body
    );

    // The stored opt-in is unchanged
    let kept = stored_token(&fx, &maker_id).expect("maker");
    assert!(kept.issues_roots);
}

#[tokio::test]
async fn device_page_should_offer_the_opt_in_only_for_the_all_grant() {
    let fx = Fixture::new();
    let (code, _) = start_pairing(&fx, "wide", "all").await;
    let page = browser_form(&fx, "/device", &format!("user_code={code}")).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body
            .as_str()
            .expect("html")
            .contains("name=\"issues_roots\"")
    );

    let (code, _) = start_pairing(&fx, "narrow", "read").await;
    let page = browser_form(&fx, "/device", &format!("user_code={code}")).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        !page
            .body
            .as_str()
            .expect("html")
            .contains("name=\"issues_roots\"")
    );
}

#[tokio::test]
async fn made_root_tokens_should_count_toward_the_token_limit() {
    let fx = Fixture::new();
    let (_, maker) = opted_in_maker(&fx, "maker").await;
    for n in token_total(&fx)..MAX_API_TOKENS_PER_ACCOUNT {
        let body = json!({"name": format!("made-{n}"), "preset": "read"});
        let made = act(&maker, &fx, "POST", TOKENS_URI, body).await;
        assert_eq!(made.status, StatusCode::OK, "{n}: {}", made.body);
    }
    let body = json!({"name": "over", "preset": "read"});
    let over = act(&maker, &fx, "POST", TOKENS_URI, body).await;
    assert_eq!(over.status, StatusCode::CONFLICT, "{}", over.body);
    assert_eq!(over.code.as_deref(), Some("quota_exceeded"));
}

#[tokio::test]
async fn root_issue_should_refuse_a_token_without_the_opt_in() {
    let fx = Fixture::new();
    let plain = browser_token(&fx, json!({"name": "everything", "preset": "all"})).await;
    let (maker_id, maker) = opted_in_maker(&fx, "maker").await;

    // Mint a child of the opted-in token, and a root token it made
    let bearer = format!("Bearer {maker}");
    let kid = json!({"name": "kid", "preset": "all"});
    let child = issue_child(&fx, &bearer, kid).await;
    assert_eq!(child.status, StatusCode::OK, "{}", child.body);
    let child = child.body["raw_token"].as_str().expect("raw").to_string();
    let body = json!({"name": "made", "preset": "all"});
    let made = act(&maker, &fx, "POST", TOKENS_URI, body).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let made = made.body["raw_token"].as_str().expect("raw").to_string();
    let admin = fx.tokens[ALICE].clone();
    let held = token_total(&fx);

    // A token without the opt-in, a child and a made token are refused the create and the approval
    let (code, _) = start_pairing(&fx, "pairing", "read").await;
    let form = format!("user_code={code}");
    for (who, raw) in [
        ("plain all", &plain),
        ("child", &child),
        ("made", &made),
        ("admin", &admin),
    ] {
        let body = json!({"name": "sneaky", "preset": "read"});
        let refused = act(raw, &fx, "POST", TOKENS_URI, body).await;
        assert_eq!(
            (refused.status, refused.code.as_deref()),
            (StatusCode::FORBIDDEN, Some("session_required")),
            "{who}: {}",
            refused.body
        );
        for uri in ["/device/approve", "/device/deny"] {
            let refused = bearer_form(&fx, raw, uri, &form).await;
            assert_eq!(
                (refused.status, refused.code.as_deref()),
                (StatusCode::FORBIDDEN, Some("session_required")),
                "{who} {uri}: {}",
                refused.body
            );
        }
    }
    assert_eq!(token_total(&fx), held);

    // No token sets the opt-in, the opted-in one included
    for (who, raw) in [("plain all", &plain), ("opted in", &maker)] {
        let body = json!({"name": "grab", "preset": "all", "issues_roots": true});
        let refused = act(raw, &fx, "POST", TOKENS_URI, body).await;
        assert_eq!(
            (refused.status, refused.code.as_deref()),
            (StatusCode::FORBIDDEN, Some("session_required")),
            "{who}: {}",
            refused.body
        );
    }
    let approve = format!("user_code={code}&issues_roots=on");
    let refused = bearer_form(&fx, &maker, "/device/approve", &approve).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert_eq!(token_total(&fx), held);

    // A token edit cannot set it either
    let edit_uri = format!("{TOKENS_URI}/{maker_id}");
    let edit = json!({"issues_roots": false});
    let edited = fx.browse(ALICE, "PATCH", &edit_uri, Some(edit)).await;
    assert_eq!(edited.status, StatusCode::FORBIDDEN, "{}", edited.body);
    assert!(stored_token(&fx, &maker_id).expect("maker").issues_roots);
    let everything = stored_named(&fx, "everything");
    let edit_uri = format!("{TOKENS_URI}/{}", everything.id);
    let edit = json!({"issues_roots": true});
    let edited = fx.browse(ALICE, "PATCH", &edit_uri, Some(edit)).await;
    assert_eq!(edited.status, StatusCode::FORBIDDEN, "{}", edited.body);
    assert!(
        !stored_token(&fx, &everything.id)
            .expect("token")
            .issues_roots
    );

    // The browser may opt in only a token that holds the all grant
    let narrow = json!({"name": "narrow", "preset": "work", "issues_roots": true});
    let refused = post_token(&fx, ALICE, narrow).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
}

#[tokio::test]
async fn device_approval_should_opt_in_only_a_token_that_holds_all() {
    let fx = Fixture::new();

    // The browser ticks the opt-in for a request of the all grant
    let (code, device) = start_pairing(&fx, "wide", "all").await;
    let form = format!("user_code={code}&issues_roots=on");
    let approved = browser_form(&fx, "/device/approve", &form).await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);
    assert_eq!(poll_pairing(&fx, &device).await.status, StatusCode::OK);
    let wide = stored_named(&fx, "wide");
    assert!(wide.all && wide.issues_roots);
    assert_eq!(wide.issued_by, None);

    // The same tick on a request that is not the all grant is refused and nothing is approved
    let (code, device) = start_pairing(&fx, "narrow", "read").await;
    let form = format!("user_code={code}&issues_roots=on");
    let refused = browser_form(&fx, "/device/approve", &form).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    let polled = poll_pairing(&fx, &device).await;
    assert_eq!(
        polled.status,
        StatusCode::PRECONDITION_REQUIRED,
        "{}",
        polled.body
    );
}

#[tokio::test]
async fn revoking_an_issuer_should_revoke_the_root_tokens_it_made() {
    let fx = Fixture::new();
    let (maker_id, maker) = opted_in_maker(&fx, "maker").await;
    let (other_id, _) = opted_in_maker(&fx, "other").await;

    // The maker makes a root token, which issues a child, and approves a pairing
    let body = json!({"name": "made", "preset": "all"});
    let made = act(&maker, &fx, "POST", TOKENS_URI, body).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let made_id = made.body["id"].as_str().expect("id").to_string();
    let made_raw = made.body["raw_token"].as_str().expect("raw").to_string();
    let bearer = format!("Bearer {made_raw}");
    let kid = json!({"name": "grandchild", "preset": "read"});
    let child = issue_child(&fx, &bearer, kid).await;
    assert_eq!(child.status, StatusCode::OK, "{}", child.body);
    let child_id = child.body["id"].as_str().expect("id").to_string();
    let (code, device) = start_pairing(&fx, "pairing", "read").await;
    let form = format!("user_code={code}");
    let approved = bearer_form(&fx, &maker, "/device/approve", &form).await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);
    assert_eq!(poll_pairing(&fx, &device).await.status, StatusCode::OK);
    let paired = stored_named(&fx, "pairing").id;

    // Revoking the maker revokes every one of them, and only them
    let uri = format!("{TOKENS_URI}/{maker_id}");
    let revoked = fx.browse(ALICE, "DELETE", &uri, None).await;
    assert_eq!(revoked.status, StatusCode::OK, "{}", revoked.body);
    for id in [&maker_id, &made_id, &child_id, &paired] {
        assert!(stored_token(&fx, id).is_none(), "{id} survived");
    }
    assert!(stored_token(&fx, &other_id).is_some());
    let whoami_uri = "/api/v1/auth/whoami";
    let gone = call(
        &fx.app,
        "GET",
        whoami_uri,
        &[("authorization", &bearer)],
        None,
    )
    .await;
    assert_eq!(gone.status, StatusCode::UNAUTHORIZED, "{}", gone.body);
}
