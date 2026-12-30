use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use redb::{
    MultimapTableDefinition, MultimapTableHandle, ReadableDatabase, ReadableMultimapTable,
    ReadableTable, TableDefinition, TableHandle,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

use super::server::{TEST_PUBLIC_URL, passkey_mode, unthrottled_limits};
use super::{RouteClass, router};
use crate::ai::AiClient;
use crate::api_error::ErrorCode;
use crate::auth::{AuthChoice, AuthMode, SignIn, hash_session_token, new_api_token_record};
pub(crate) use crate::db::support::held_disk;
use crate::db::support::{copy_attachments_beside, with_disk, with_limits};
use crate::db::{
    AccountDb, BookmarkAdd, BootstrapToken, Db, ExportTemplateAdd, FeedAdd, FencedWrite,
    FieldCreateOutcome, GroupWrite, LinkAddOutcome, ModeSwitch, NewComment, NewInbound, NewWebhook,
    NewWidget, QuestionGuard, QuestionWrite, WidgetAdded,
};
use crate::models::{
    AccountId, Actor, ActorKind, AuthScope, BIN_PERMANENT_DELETE_KEY, CommentQuestion, DiskLimits,
    ExportTemplate, FieldDefRow, FieldKind, FieldOwner, InstanceMode, InstanceSettings, LimitMode,
    LinkKind, PruneSettings, QuestionChoice, Quotas, RateLimits, ReportBookmark, Seat, SeatSlot,
    SubtaskTemplate, TaskKind, WebhookEvent, WidgetData, WriterKind,
};
use crate::permissions::{Permission, STANDARD_ROLES, StandardRole};
use crate::{AppState, BODY_LIMIT_BYTES};

const RP_ID: &str = "pomb.test";
const FLAG_USER_PRESENT: u8 = 0x01;
const FLAG_USER_VERIFIED: u8 = 0x04;
const FLAG_ATTESTED_DATA: u8 = 0x40;
pub(crate) const TEST_ATTACHMENT_3_MIB_BYTES: usize = 3 * 1024 * 1024;
pub(crate) const TEST_BODY_4_MIB_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const TEST_BODY_16_MIB_BYTES: usize = 16 * 1024 * 1024;
const SEEDED_LABEL: &str = "seeded-label";
pub(crate) const TEST_TODO_COLUMN: &str = "Todo";
pub(crate) const TEST_DOING_COLUMN: &str = "Doing";
pub(crate) const TEST_DONE_COLUMN: &str = "Done";
pub(crate) const TEST_BLOCKED_COLUMN: &str = "Blocked";
pub(crate) const TEST_BACKLOG_COLUMN: &str = "Backlog";
pub(crate) const TEST_READY_COLUMN: &str = "Ready";
pub(crate) const TEST_IN_PROGRESS_COLUMN: &str = "In Progress";
pub(crate) const TEST_IN_REVIEW_COLUMN: &str = "In Review";
pub(crate) const TEST_VERIFY_COLUMN: &str = "Verify";
pub(crate) const TEST_RELEASE_COLUMN: &str = "Release";
pub(crate) const TEST_SHIPPED_COLUMN: &str = "Shipped";

/// A software authenticator holding one P-256 passkey, which speaks WebAuthn's JSON the way the
/// browser script sends it.
pub(crate) struct SoftAuthenticator {
    key: SigningKey,
    credential_id: Vec<u8>,
    pub(crate) user_handle: Vec<u8>,
    counter: u32,
    origin: String,
}

impl SoftAuthenticator {
    pub(crate) fn new(seed: u8) -> Self {
        Self {
            key: SigningKey::from_slice(&[seed; 32]).expect("signing key"),
            credential_id: vec![seed; 16],
            user_handle: Vec::new(),
            counter: 0,
            origin: TEST_PUBLIC_URL.to_string(),
        }
    }

    fn authenticator_data(&self, flags: u8) -> Vec<u8> {
        let mut data = Sha256::digest(RP_ID.as_bytes()).to_vec();
        data.push(flags);
        data.extend_from_slice(&self.counter.to_be_bytes());
        data
    }

    fn client_data(&self, kind: &str, options: &Value) -> Vec<u8> {
        json!({
            "type": kind,
            "challenge": options["publicKey"]["challenge"],
            "origin": self.origin,
            "crossOrigin": false,
        })
        .to_string()
        .into_bytes()
    }

    fn cose_key(&self) -> Vec<u8> {
        let point = self.key.verifying_key().to_sec1_point(false);
        let mut key = vec![0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20];
        key.extend_from_slice(point.x().expect("x"));
        key.extend_from_slice(&[0x22, 0x58, 0x20]);
        key.extend_from_slice(point.y().expect("y"));
        key
    }

    pub(crate) fn register(&mut self, options: &Value) -> Value {
        let user_id = options["publicKey"]["user"]["id"]
            .as_str()
            .expect("user id");
        self.user_handle = URL_SAFE_NO_PAD.decode(user_id).expect("user id base64url");
        let mut auth_data =
            self.authenticator_data(FLAG_USER_PRESENT | FLAG_USER_VERIFIED | FLAG_ATTESTED_DATA);
        auth_data.extend_from_slice(&[0; 16]);
        auth_data.extend_from_slice(&(self.credential_id.len() as u16).to_be_bytes());
        auth_data.extend_from_slice(&self.credential_id);
        auth_data.extend_from_slice(&self.cose_key());

        let mut attestation = vec![0xa3, 0x63];
        attestation.extend_from_slice(b"fmt");
        attestation.push(0x64);
        attestation.extend_from_slice(b"none");
        attestation.push(0x67);
        attestation.extend_from_slice(b"attStmt");
        attestation.push(0xa0);
        attestation.push(0x68);
        attestation.extend_from_slice(b"authData");
        attestation.extend_from_slice(&[0x58, auth_data.len() as u8]);
        attestation.extend_from_slice(&auth_data);

        let id = URL_SAFE_NO_PAD.encode(&self.credential_id);
        json!({
            "id": id,
            "rawId": id,
            "type": "public-key",
            "response": {
                "clientDataJSON": URL_SAFE_NO_PAD.encode(self.client_data("webauthn.create", options)),
                "attestationObject": URL_SAFE_NO_PAD.encode(attestation),
                "transports": ["internal"],
            },
            "extensions": {},
        })
    }

    pub(crate) fn sign_in(&mut self, options: &Value) -> Value {
        self.counter += 1;
        let auth_data = self.authenticator_data(FLAG_USER_PRESENT | FLAG_USER_VERIFIED);
        let client_data = self.client_data("webauthn.get", options);
        let mut signed = auth_data.clone();
        signed.extend_from_slice(&Sha256::digest(&client_data));
        let signature: Signature = self.key.sign(&signed);
        let id = URL_SAFE_NO_PAD.encode(&self.credential_id);
        json!({
            "id": id,
            "rawId": id,
            "type": "public-key",
            "response": {
                "clientDataJSON": URL_SAFE_NO_PAD.encode(client_data),
                "authenticatorData": URL_SAFE_NO_PAD.encode(auth_data),
                "signature": URL_SAFE_NO_PAD.encode(signature.to_der().as_bytes()),
                "userHandle": URL_SAFE_NO_PAD.encode(&self.user_handle),
            },
            "extensions": {},
        })
    }
}

pub(crate) struct Reply {
    pub(crate) status: StatusCode,
    pub(crate) location: Option<String>,
    pub(crate) cookie: Option<String>,
    pub(crate) body: Value,
    /// The error code the response carries, whether or not its body is JSON.
    pub(crate) code: Option<String>,
}

pub(crate) async fn call(
    app: &axum::Router,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> Reply {
    let typed = body.map(|value| ("application/json", value.to_string()));
    call_typed(app, method, uri, headers, typed).await
}

/// Sends `form`, a urlencoded body, as `call` sends a JSON one.
pub(crate) async fn call_form(
    app: &axum::Router,
    uri: &str,
    headers: &[(&str, &str)],
    form: &str,
) -> Reply {
    let typed = Some(("application/x-www-form-urlencoded", form.to_string()));
    call_typed(app, "POST", uri, headers, typed).await
}

async fn call_typed(
    app: &axum::Router,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: Option<(&str, String)>,
) -> Reply {
    let mut builder = axum::http::Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let body = match body {
        Some((content_type, text)) => {
            builder = builder.header("content-type", content_type);
            axum::body::Body::from(text)
        }
        None => axum::body::Body::empty(),
    };
    let response = app
        .clone()
        .oneshot(builder.body(body).expect("request"))
        .await
        .expect("oneshot");
    let header = |name| {
        response
            .headers()
            .get(name)
            .map(|value: &axum::http::HeaderValue| value.to_str().expect("ascii").to_string())
    };
    let location = header("location");
    let cookie = header("set-cookie");
    let status = response.status();
    let tagged = response.extensions().get::<ErrorCode>().copied();
    let bytes = axum::body::to_bytes(response.into_body(), BODY_LIMIT_BYTES)
        .await
        .expect("body");
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
    let code = tagged
        .map(|code| serde_json::to_value(code).expect("code"))
        .or_else(|| body.get("code").cloned())
        .and_then(|code| code.as_str().map(str::to_string));
    Reply {
        status,
        location,
        cookie,
        body,
        code,
    }
}

/// Runs a passkey ceremony pair, the options request then the finish with `authenticator`'s new
/// credential, and returns the finish reply.
pub(crate) async fn enroll(
    app: &axum::Router,
    authenticator: &mut SoftAuthenticator,
    route: &str,
    start: Value,
) -> Reply {
    enroll_named(app, authenticator, route, start, "Passkey").await
}

/// Runs [`enroll`] for a passkey labelled `name`.
pub(crate) async fn enroll_named(
    app: &axum::Router,
    authenticator: &mut SoftAuthenticator,
    route: &str,
    start: Value,
    name: &str,
) -> Reply {
    let started = call(app, "POST", &format!("{route}/options"), &[], Some(start)).await;
    assert_eq!(started.status, StatusCode::OK, "{route}: {}", started.body);
    let credential = authenticator.register(&started.body["options"]);
    let body =
        json!({"ceremony": started.body["ceremony"], "credential": credential, "name": name});
    call(app, "POST", route, &[], Some(body)).await
}

/// Mints an admin-scope API token with the browser session `cookie` and returns it.
pub(crate) async fn mint_token(app: &axum::Router, cookie: &str) -> String {
    let body = json!({"name": "agent", "scopes": ["admin"]});
    let minted = call(
        app,
        "POST",
        "/api/v1/auth/tokens",
        &[("cookie", cookie)],
        Some(body),
    )
    .await;
    assert_eq!(minted.status, StatusCode::OK, "{}", minted.body);
    minted.body["raw_token"]
        .as_str()
        .expect("raw token")
        .to_string()
}

pub(crate) async fn call_bearer(
    app: &axum::Router,
    token: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> Reply {
    let bearer = format!("Bearer {token}");
    call(app, method, uri, &[("authorization", &bearer)], body).await
}

pub(crate) fn none_mode(public_url: Option<&str>) -> SignIn {
    SignIn::new(AuthChoice::Chosen(AuthMode::None), "127.0.0.1", public_url).expect("none mode")
}

pub(crate) fn make_epic(db: &Db, ids: &[&str]) {
    set_kind(db, ids, TaskKind::Epic);
}

pub(crate) fn make_plain(db: &Db, ids: &[&str]) {
    set_kind(db, ids, TaskKind::Task);
}

fn set_kind(db: &Db, ids: &[&str], kind: TaskKind) {
    for id in ids {
        db.apply_task_change(id, Actor::SYSTEM, |row| {
            row.kind = kind;
            ((), true)
        })
        .expect("kind");
    }
}

pub(crate) fn session_of(reply: &Reply) -> String {
    let cookie = reply.cookie.as_deref().expect("set-cookie");
    cookie.split(';').next().expect("cookie pair").to_string()
}

pub(crate) async fn sign_in(
    app: &axum::Router,
    authenticator: &mut SoftAuthenticator,
    headers: &[(&str, &str)],
) -> Reply {
    let started = call(app, "POST", "/api/v1/auth/sign-in/options", headers, None).await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.body);
    let credential = authenticator.sign_in(&started.body["options"]);
    call(
        app,
        "POST",
        "/api/v1/auth/sign-in",
        headers,
        Some(json!({ "ceremony": started.body["ceremony"], "credential": credential })),
    )
    .await
}

pub(crate) async fn add_passkey(
    app: &axum::Router,
    authenticator: &mut SoftAuthenticator,
    headers: &[(&str, &str)],
    name: &str,
) -> Reply {
    let started = call(app, "POST", "/api/v1/auth/passkeys/options", headers, None).await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.body);
    let credential = authenticator.register(&started.body["options"]);
    call(
        app,
        "POST",
        "/api/v1/auth/passkeys",
        headers,
        Some(json!({
            "ceremony": started.body["ceremony"],
            "name": name,
            "credential": credential,
        })),
    )
    .await
}

pub(crate) struct Fixture {
    _dir: tempfile::TempDir,
    pub(crate) app: axum::Router,
    pub(crate) db: Db,
    pub(crate) admin: AccountId,
    token: String,
}

/// The credential a request to a [`ProposalFixture`] carries.
#[derive(Copy, Clone)]
pub(crate) enum ProposalCaller {
    Browser,
    Token,
}

/// One account with a board of two columns, a second board, and a browser and a token credential.
pub(crate) struct ProposalFixture {
    _dir: tempfile::TempDir,
    pub(crate) db: Db,
    pub(crate) state: AppState,
    pub(crate) user_id: AccountId,
    pub(crate) app: axum::Router,
    pub(crate) cookie: String,
    pub(crate) bearer: String,
    pub(crate) board: String,
    pub(crate) todo: String,
    pub(crate) review: String,
    pub(crate) foreign: String,
}

pub(crate) const PROPOSAL_TODO_NAME: &str = "Todo";
pub(crate) const PROPOSAL_REVIEW_NAME: &str = "Review";

/// Builds a [`ProposalFixture`] in `mode`, with `ai` as the instance's AI client.
pub(crate) fn proposal_fixture_with(mode: InstanceMode, ai: Option<AiClient>) -> ProposalFixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("proposals.redb");
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    db.apply_mode(mode).expect("mode");
    let user_id = db.create_user("admin").expect("create user");
    let session = db.create_session(&user_id, "").expect("session");
    let (record, raw) = new_api_token_record(&user_id, "agent-7", AuthScope::Work, None);
    db.create_api_token(&record).expect("token");
    let board_id = db.create_board(&user_id, "Proposals").expect("board");
    let todo = db
        .create_column(&board_id, PROPOSAL_TODO_NAME, None)
        .expect("column");
    let review = db
        .create_column(&board_id, PROPOSAL_REVIEW_NAME, None)
        .expect("column");
    let other = db.create_board(&user_id, "Other").expect("other board");
    let foreign = db.create_column(&other, "Elsewhere", None).expect("column");
    let state = with_limits(
        with_disk(
            AppState::new(db.clone(), None, passkey_mode()),
            held_disk(&db),
        )
        .with_mode(mode)
        .with_ai(ai),
        unthrottled_limits(),
    );
    let app = router(state.clone());
    ProposalFixture {
        _dir: dir,
        db,
        state,
        user_id,
        app,
        cookie: format!("session={session}"),
        bearer: format!("Bearer {raw}"),
        board: board_id,
        todo,
        review,
        foreign,
    }
}

/// Sends one JSON request to `fx` as `caller` and returns its status and body.
pub(crate) async fn proposal_send(
    fx: &ProposalFixture,
    caller: ProposalCaller,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("accept", "application/json");
    let mut builder = match caller {
        ProposalCaller::Token => builder.header("authorization", &fx.bearer),
        ProposalCaller::Browser => builder.header("cookie", &fx.cookie),
    };
    let body = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    let response = fx
        .app
        .clone()
        .oneshot(builder.body(body).expect("request"))
        .await
        .expect("oneshot");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), TEST_BODY_4_MIB_BYTES)
        .await
        .expect("body");
    let text = String::from_utf8_lossy(&bytes).into_owned();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

/// Creates a card in the Todo column of `fx` and returns its id.
pub(crate) async fn proposal_card(fx: &ProposalFixture) -> String {
    let (status, task) = proposal_send(
        fx,
        ProposalCaller::Browser,
        "POST",
        "/api/tasks",
        Some(json!({"column_id": fx.todo, "name": "Card"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{task}");
    task["id"].as_str().expect("id").to_string()
}

/// Posts `body` as a comment on `task` as `caller`.
pub(crate) async fn proposal_post(
    fx: &ProposalFixture,
    caller: ProposalCaller,
    task: &str,
    body: Value,
) -> (StatusCode, Value) {
    proposal_send(
        fx,
        caller,
        "POST",
        &format!("/api/tasks/{task}/comments"),
        Some(body),
    )
    .await
}

/// Returns a full `PUT /api/v1/admin/settings` body with registration mode `mode`, pending-account
/// cap `cap` and the default quotas and limits.
#[must_use]
pub(crate) fn admin_settings(mode: &str, cap: u32) -> Value {
    json!({
        "registration": mode,
        "pending_cap": cap,
        "quotas": Quotas::default(),
        "limits": RateLimits::default(),
        "disk": DiskLimits::default(),
        "prune": PruneSettings::default(),
        "disable_tips": false,
        "send_floor_kib": InstanceSettings::DEFAULT_SEND_FLOOR_KIB,
    })
}

/// Returns `prefix` with the account's token count appended, a name no token of the account holds.
#[must_use]
pub(crate) fn unique_token_name(db: &Db, account: &AccountId, prefix: &str) -> String {
    let issued = db.list_account_api_tokens(account).expect("tokens").len();
    format!("{prefix}-{issued}")
}

/// Sets the limit mode of `board` to refuse, so a move over a limit gets 409.
pub(crate) fn refuse_over_limits(db: &Db, board: &str) {
    let refuse = json!({"limit_mode": LimitMode::Refuse.as_str()});
    db.set_board_config(board, refuse.as_object().expect("object"))
        .expect("mode");
}

/// Sets the limit mode of `board` to warn, so a move over a limit goes through.
pub(crate) fn warn_over_limits(db: &Db, board: &str) {
    let warn = json!({"limit_mode": LimitMode::Warn.as_str()});
    db.set_board_config(board, warn.as_object().expect("object"))
        .expect("mode");
}

#[must_use]
pub(crate) fn task_snapshot(db: &Db, id: &str) -> Vec<u8> {
    let row = db.task(id).expect("read").expect("task");
    serde_json::to_vec(&row).expect("json")
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("fixture.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let admin = db.create_user("admin").expect("admin");
        let (record, token) = new_api_token_record(&admin, "admin", AuthScope::Admin, None);
        db.create_api_token(&record).expect("token");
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
            admin,
            token,
        }
    }

    pub(crate) fn board(&self, name: &str, columns: &[&str]) -> (String, Vec<String>) {
        let board = self.db.create_board(&self.admin, name).expect("board");
        self.db.create_swimlane(&board, "Lane").expect("lane");
        let ids = columns
            .iter()
            .map(|column| self.db.create_column(&board, column, None).expect("column"))
            .collect();
        (board, ids)
    }

    /// Returns the id of the first swimlane of `board`.
    pub(crate) fn lane(&self, board: &str) -> String {
        let lanes = self.db.list_swimlanes(board).expect("lanes");
        lanes.first().expect("lane").id.clone()
    }

    #[must_use]
    pub(crate) fn token(&self) -> &str {
        &self.token
    }

    pub(crate) fn token_of(&self, scope: AuthScope) -> String {
        let name = format!("scoped-{}", uuid::Uuid::new_v4());
        let (record, raw) = new_api_token_record(&self.admin, &name, scope, None);
        self.db.create_api_token(&record).expect("token");
        raw
    }

    pub(crate) async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> Reply {
        call_bearer(&self.app, &self.token, method, uri, body).await
    }

    pub(crate) async fn task(&self, column: &str, name: &str) -> String {
        let body = json!({"column_id": column, "name": name});
        let reply = self.send("POST", "/api/tasks", Some(body)).await;
        assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
        reply.body["id"].as_str().expect("id").to_string()
    }

    pub(crate) async fn epic(&self, column: &str, name: &str) -> String {
        let body = json!({"column_id": column, "name": name, "kind": "epic"});
        let reply = self.send("POST", "/api/tasks", Some(body)).await;
        assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
        reply.body["id"].as_str().expect("id").to_string()
    }

    pub(crate) async fn bulk(&self, board: &str, body: Value) -> Reply {
        let uri = format!("/api/boards/{board}/tasks/bulk");
        self.send("POST", &uri, Some(body)).await
    }

    pub(crate) async fn top_placement(&self, board: &str) {
        let body = json!({"new_tasks_at_top": true});
        let reply = self
            .send("PUT", &format!("/api/boards/{board}/config"), Some(body))
            .await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    }

    pub(crate) fn cell(&self, board: &str, column: &str) -> Vec<String> {
        let mut tasks: Vec<_> = self
            .db
            .board_tasks(board)
            .expect("tasks")
            .into_iter()
            .filter(|task| task.column_id == column)
            .collect();
        tasks.sort_by(|a, b| a.position.total_cmp(&b.position));
        tasks.into_iter().map(|task| task.name).collect()
    }
}

pub(crate) async fn move_to(app: &axum::Router, cookie: &str, task: &str, column: &str) {
    let reply = call(
        app,
        "POST",
        &format!("/api/tasks/{task}/move"),
        &[("accept", "application/json"), ("cookie", cookie)],
        Some(json!({"column_id": column, "position": 0})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
}

pub(crate) fn chunk_of<'a>(page: &'a str, opener: &str, needle: &str) -> &'a str {
    page.split(opener)
        .find(|chunk| chunk.contains(needle))
        .unwrap_or_else(|| panic!("no {opener} holding {needle}"))
}

pub(crate) fn attribute(chunk: &str, name: &str) -> String {
    let start = chunk
        .find(&format!("{name}=\""))
        .unwrap_or_else(|| panic!("no {name}"))
        + name.len()
        + 2;
    let rest = &chunk[start..];
    rest[..rest.find('"').expect("closing quote")].to_string()
}

pub(crate) fn header_chunk<'a>(page: &'a str, column: &str) -> &'a str {
    chunk_of(
        page,
        "<th class=\"columnHeader",
        &format!("data-column-id=\"{column}\""),
    )
}

pub(crate) fn named_standard_role(name: &str) -> &'static StandardRole {
    STANDARD_ROLES
        .iter()
        .find(|standard| standard.name == name)
        .expect("standard role")
}

pub(crate) fn drop_seeded_roles(db: &Db, account: &AccountId) {
    for role in db.list_agent_roles(account.as_str()).expect("roles") {
        db.delete_agent_role(account.as_str(), &role.id)
            .expect("delete");
    }
}

/// The sessions table, which a test rewrites in a closed database file.
pub(crate) const SESSIONS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("sessions");

/// Every row of every table in a closed database file, by table name, as text.
pub(crate) type Dump = BTreeMap<String, Vec<(String, String)>>;

/// Reads every row of every table and multimap in the closed database file at `path`.
#[must_use]
pub(crate) fn dump(path: &Path) -> Dump {
    let db = redb::ReadOnlyDatabase::open(path).expect("read-only open");
    let txn = db.begin_read().expect("read txn");
    let mut tables = Dump::new();
    for handle in txn.list_tables().expect("tables") {
        let name = handle.name().to_string();
        let mut rows = Vec::new();
        if let Ok(tbl) = txn.open_table(TableDefinition::<&str, &[u8]>::new(&name)) {
            for item in tbl.iter().expect("iter") {
                let (key, value) = item.expect("row");
                rows.push((
                    key.value().to_string(),
                    String::from_utf8_lossy(value.value()).into_owned(),
                ));
            }
        } else if let Ok(tbl) = txn.open_table(TableDefinition::<&str, &str>::new(&name)) {
            for item in tbl.iter().expect("iter") {
                let (key, value) = item.expect("row");
                rows.push((key.value().to_string(), value.value().to_string()));
            }
        } else if let Ok(tbl) = txn.open_table(TableDefinition::<&str, u64>::new(&name)) {
            for item in tbl.iter().expect("iter") {
                let (key, value) = item.expect("row");
                rows.push((key.value().to_string(), value.value().to_string()));
            }
        } else {
            let tbl = txn
                .open_table(TableDefinition::<&str, i64>::new(&name))
                .expect("a table of strings, bytes or numbers");
            for item in tbl.iter().expect("iter") {
                let (key, value) = item.expect("row");
                rows.push((key.value().to_string(), value.value().to_string()));
            }
        }
        tables.insert(name, rows);
    }
    for handle in txn.list_multimap_tables().expect("multimaps") {
        let name = handle.name().to_string();
        let mut rows = Vec::new();
        if let Ok(tbl) = txn.open_multimap_table(MultimapTableDefinition::<&str, &str>::new(&name))
        {
            for item in tbl.iter().expect("iter") {
                let (key, values) = item.expect("row");
                for value in values {
                    let value = value.expect("value");
                    rows.push((key.value().to_string(), value.value().to_string()));
                }
            }
        } else {
            let tbl = txn
                .open_multimap_table(MultimapTableDefinition::<i64, &str>::new(&name))
                .expect("a multimap of strings or numbers");
            for item in tbl.iter().expect("iter") {
                let (key, values) = item.expect("row");
                for value in values {
                    let value = value.expect("value");
                    rows.push((key.value().to_string(), value.value().to_string()));
                }
            }
        }
        tables.insert(name, rows);
    }
    tables
}

/// A multi-mode instance on a database file of its own.
pub(crate) struct Instance {
    /// Keeps the database directory alive.
    pub(crate) _dir: tempfile::TempDir,
    /// The database file.
    pub(crate) path: PathBuf,
    /// The database behind [`Instance::app`].
    pub(crate) db: Db,
    /// The router under test.
    pub(crate) app: axum::Router,
    /// The setup code the first passkey needs.
    pub(crate) code: String,
}

/// Returns a multi-mode router over `db` that accepts `bootstrap`, and its setup code.
fn multi_app(db: &Db, bootstrap: Option<&str>) -> (axum::Router, String) {
    let sign_in = passkey_mode();
    let code = sign_in
        .relying_party()
        .expect("relying party")
        .issue_setup_code();
    let state = with_limits(
        with_disk(
            AppState::new(db.clone(), bootstrap.and_then(BootstrapToken::new), sign_in),
            held_disk(db),
        )
        .with_mode(InstanceMode::Multi)
        .with_public_url(Some(TEST_PUBLIC_URL.to_string())),
        unthrottled_limits(),
    );
    (router(state), code)
}

impl Instance {
    /// Opens a fresh database in multi mode behind a router that accepts `bootstrap`.
    pub(crate) fn new(bootstrap: Option<&str>) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("multi.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        assert_eq!(
            db.apply_mode(InstanceMode::Multi).expect("mode"),
            ModeSwitch::Switched {
                from: InstanceMode::Single
            }
        );
        let (app, code) = multi_app(&db, bootstrap);
        Self {
            _dir: dir,
            path,
            db,
            app,
            code,
        }
    }

    /// Closes the database, reads every row in it, and opens it again behind a fresh router.
    pub(crate) fn downgrade_to_version_19_and_reopen(self) -> Self {
        let Self {
            _dir,
            path,
            code,
            db,
            app,
        } = self;
        drop(app);
        db.flush_activity().expect("flush activity");
        drop(db);
        {
            let raw = redb::Database::create(&path).expect("raw open");
            let txn = raw.begin_write().expect("write txn");
            txn.delete_table(TableDefinition::<&str, &str>::new("passkeys_by_credential"))
                .expect("drop credential index");
            for index in [
                "tokens_by_account",
                "sessions_by_user",
                "devices_by_account",
            ] {
                txn.delete_multimap_table(MultimapTableDefinition::<&str, &str>::new(index))
                    .expect("drop index");
            }
            txn.open_table(TableDefinition::<&str, u64>::new("meta"))
                .expect("meta")
                .insert("schema_version", 19)
                .expect("stamp");
            txn.commit().expect("commit");
        }
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("upgrade");
        let (app, _) = multi_app(&db, None);
        Self {
            _dir,
            path,
            db,
            app,
            code,
        }
    }

    pub(crate) fn dump_and_reopen(self) -> (Self, Dump) {
        let Self {
            _dir,
            path,
            code,
            db,
            app,
        } = self;
        drop(app);
        db.flush_activity().expect("flush activity");
        drop(db);
        let rows = dump(&path);
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("reconnect");
        let (app, _) = multi_app(&db, None);
        (
            Self {
                _dir,
                path,
                db,
                app,
                code,
            },
            rows,
        )
    }

    /// Closes the database, sets the `verified_at` of each session in `edits` in its file, and
    /// opens it again behind a fresh router.
    pub(crate) fn restamp(self, edits: &[(&str, Option<String>)]) -> Self {
        let Self {
            _dir,
            path,
            code,
            db,
            app,
        } = self;
        drop(app);
        db.flush_activity().expect("flush activity");
        drop(db);
        {
            let file = redb::Database::create(&path).expect("open");
            let txn = file.begin_write().expect("write txn");
            {
                let mut sessions = txn.open_table(SESSIONS).expect("sessions");
                for (token, verified_at) in edits {
                    let raw = sessions
                        .get(hash_session_token(token).as_str())
                        .expect("get")
                        .expect("session")
                        .value()
                        .to_vec();
                    let mut row: Value = serde_json::from_slice(&raw).expect("session row");
                    row["verified_at"] = verified_at.clone().map_or(Value::Null, Value::String);
                    let raw = serde_json::to_vec(&row).expect("json");
                    sessions
                        .insert(hash_session_token(token).as_str(), raw.as_slice())
                        .expect("insert");
                }
            }
            txn.commit().expect("commit");
        }
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("reconnect");
        let (app, _) = multi_app(&db, None);
        Self {
            _dir,
            path,
            db,
            app,
            code,
        }
    }

    /// Returns the id of the account with `handle`.
    #[must_use]
    pub(crate) fn account(&self, handle: &str) -> AccountId {
        self.db
            .account_by_handle(handle)
            .expect("read")
            .expect("account")
            .account_id()
    }
}

/// Runs first-run setup for the admin `Admin`, whose handle is stored as `admin`.
pub(crate) async fn set_up_admin(
    instance: &Instance,
    authenticator: &mut SoftAuthenticator,
) -> Reply {
    let start = json!({"username": "Admin", "code": instance.code});
    enroll(&instance.app, authenticator, "/api/v1/auth/setup", start).await
}

/// Mints an invite link with the admin's session `cookie` and returns its token.
pub(crate) async fn mint_invite(app: &axum::Router, cookie: &str) -> String {
    let minted = call(
        app,
        "POST",
        "/api/v1/admin/invites",
        &[("cookie", cookie)],
        Some(json!({})),
    )
    .await;
    assert_eq!(minted.status, StatusCode::OK, "{}", minted.body);
    let url = minted.body["url"].as_str().expect("invite url");
    assert!(url.starts_with("https://pomb.test/signup/"), "{url}");
    url.rsplit('/').next().expect("token").to_string()
}

/// Registers `handle` through the invite `token` with `authenticator`.
pub(crate) async fn register(
    app: &axum::Router,
    token: &str,
    handle: &str,
    authenticator: &mut SoftAuthenticator,
) -> Reply {
    let start = json!({"invite": token, "handle": handle});
    enroll(app, authenticator, "/api/v1/auth/register", start).await
}

/// Starts a ceremony at `route` and returns its options reply.
pub(crate) async fn start(app: &axum::Router, route: &str, body: Value) -> Reply {
    call(app, "POST", &format!("{route}/options"), &[], Some(body)).await
}

/// Finishes the ceremony `started` at `route` with a new credential from `authenticator`.
pub(crate) async fn finish(
    app: &axum::Router,
    route: &str,
    started: &Reply,
    authenticator: &mut SoftAuthenticator,
) -> Reply {
    assert_eq!(started.status, StatusCode::OK, "{}", started.body);
    let credential = authenticator.register(&started.body["options"]);
    let body = json!({"ceremony": started.body["ceremony"], "credential": credential});
    call(app, "POST", route, &[], Some(body)).await
}

/// Returns the recovery code a setup, registration or recovery showed.
#[must_use]
pub(crate) fn recovery_code(reply: &Reply) -> String {
    reply.body["recovery_code"]
        .as_str()
        .unwrap_or_else(|| panic!("no recovery code: {}", reply.body))
        .to_string()
}

/// A multi-mode instance with its admin `admin` and a member `bob`, each signed in.
pub(crate) struct Pair {
    /// The instance.
    pub(crate) instance: Instance,
    /// The admin's session cookie.
    pub(crate) admin: String,
    /// The admin's recovery code.
    pub(crate) admin_code: String,
    /// The admin's passkey.
    pub(crate) admin_key: SoftAuthenticator,
    /// The member's session cookie.
    pub(crate) member: String,
    /// The member's recovery code.
    pub(crate) member_code: String,
    /// The member's passkey.
    pub(crate) member_key: SoftAuthenticator,
}

/// Sets up the admin, then registers `Bob` through an invite link.
pub(crate) async fn pair(bootstrap: Option<&str>) -> Pair {
    let instance = Instance::new(bootstrap);
    let mut admin_key = SoftAuthenticator::new(21);
    let setup = set_up_admin(&instance, &mut admin_key).await;
    assert_eq!(setup.status, StatusCode::OK, "{}", setup.body);
    let admin = session_of(&setup);
    let token = mint_invite(&instance.app, &admin).await;
    let mut member_key = SoftAuthenticator::new(22);
    let joined = register(&instance.app, &token, "Bob", &mut member_key).await;
    assert_eq!(joined.status, StatusCode::OK, "{}", joined.body);
    Pair {
        admin_code: recovery_code(&setup),
        member_code: recovery_code(&joined),
        member: session_of(&joined),
        admin,
        admin_key,
        member_key,
        instance,
    }
}

/// The ids one account's requests name.
#[derive(Clone, Debug)]
pub(crate) struct Ids {
    /// The account itself.
    pub(crate) account: String,
    /// The account's handle, which names it in a request body.
    pub(crate) handle: String,
    /// The board every other row sits on.
    pub(crate) board: String,
    /// A second board, for routes that name two.
    pub(crate) board2: String,
    /// A column on [`Ids::board`].
    pub(crate) column: String,
    /// A swimlane on [`Ids::board`].
    pub(crate) lane: String,
    /// A task in [`Ids::column`] and [`Ids::lane`].
    pub(crate) task: String,
    /// A second task beside [`Ids::task`].
    pub(crate) task2: String,
    /// A task deleted from [`Ids::column`], waiting in the recycle bin.
    pub(crate) binned: String,
    /// A subtask of [`Ids::task`].
    pub(crate) subtask: String,
    /// A link from [`Ids::task`] to [`Ids::task2`].
    pub(crate) link: String,
    /// A comment on [`Ids::task`].
    pub(crate) comment: String,
    /// A text document on [`Ids::task`].
    pub(crate) attachment: String,
    /// An earlier content of [`Ids::attachment`].
    pub(crate) version: String,
    /// A color in the palette of [`Ids::board`].
    pub(crate) color: String,
    /// A calendar feed of [`Ids::board`].
    pub(crate) feed: String,
    /// A shared report bookmark of [`Ids::board`].
    pub(crate) bookmark: String,
    /// An export template of [`Ids::board`].
    pub(crate) export_template: String,
    /// A limit group on [`Ids::board`].
    pub(crate) limit_group: String,
    /// A custom field on [`Ids::board`].
    pub(crate) field: String,
    /// A webhook on [`Ids::board`].
    pub(crate) webhook: String,
    /// An inbound address on [`Ids::board`].
    pub(crate) inbound: String,
    /// A time entry logged on [`Ids::task`].
    pub(crate) entry: String,
    /// A template saved from [`Ids::board`].
    pub(crate) template: String,
    /// A subtask template in the account's settings.
    pub(crate) subtask_template: String,
    /// A dashboard of the account.
    pub(crate) dashboard: String,
    /// A markdown widget on [`Ids::dashboard`].
    pub(crate) widget: String,
    /// The account's API token.
    pub(crate) token: String,
    /// The account's passkey.
    pub(crate) passkey: String,
}

impl Ids {
    /// Returns every id, for blanking them out of an answer.
    pub(crate) fn all(&self) -> [&str; 28] {
        [
            &self.account,
            &self.board,
            &self.board2,
            &self.column,
            &self.lane,
            &self.task,
            &self.task2,
            &self.binned,
            &self.subtask,
            &self.link,
            &self.comment,
            &self.attachment,
            &self.version,
            &self.color,
            &self.feed,
            &self.bookmark,
            &self.export_template,
            &self.limit_group,
            &self.field,
            &self.webhook,
            &self.inbound,
            &self.entry,
            &self.template,
            &self.subtask_template,
            &self.dashboard,
            &self.widget,
            &self.token,
            &self.passkey,
        ]
    }
}

/// Two accounts on one instance: A owns one of everything, and B attacks with its own token and
/// session.
pub(crate) struct Accounts {
    /// Keeps the database directory alive.
    _dir: tempfile::TempDir,
    /// The database file, compared byte for byte around an attack.
    pub(crate) path: PathBuf,
    /// The database behind [`Accounts::app`].
    pub(crate) db: Db,
    /// The router under test.
    pub(crate) app: axum::Router,
    /// Account A, the victim.
    pub(crate) a: AccountId,
    /// Account B, the attacker.
    pub(crate) b: AccountId,
    /// A's admin-scope API token.
    pub(crate) a_token: String,
    /// B's admin-scope API token.
    pub(crate) b_token: String,
    /// A's session cookie.
    pub(crate) a_cookie: String,
    /// B's session cookie.
    pub(crate) b_cookie: String,
    /// The rows A owns.
    pub(crate) a_ids: Ids,
    /// The rows B owns.
    pub(crate) b_ids: Ids,
    /// The session cookie of an account that waits for approval, in multi mode only.
    pub(crate) pending_cookie: Option<String>,
}

/// Credentials a request carries.
#[derive(Copy, Clone, Debug)]
pub(crate) enum Who<'a> {
    /// No credential at all.
    Anonymous,
    /// An API token.
    Token(&'a str),
    /// A session cookie.
    Session(&'a str),
}

/// A request body.
#[derive(Clone, Debug)]
pub(crate) enum Payload {
    /// A JSON body.
    Json(Value),
    /// A URL-encoded form body.
    Form(String),
    /// A raw `application/octet-stream` body.
    Raw(Vec<u8>),
}

/// Links `from` to `to` and returns the link's id.
pub(crate) fn seed_link(owned: &AccountDb, from: &str, to: &str) -> String {
    let from = owned.task(from).expect("read").expect("owned task");
    let to = owned.task(to).expect("read").expect("owned task");
    match owned
        .add_task_link(&from, LinkKind::Related, &to, None, Actor::SYSTEM, None)
        .expect("link")
    {
        FencedWrite::Written(LinkAddOutcome::Added(link)) => link.id,
        other => panic!("link not added: {other:?}"),
    }
}

/// Comments on `task` as `author` and returns the comment's id.
fn seed_comment(owned: &AccountDb, task: &str, author: &str) -> String {
    let task = owned.task(task).expect("read").expect("owned task");
    let comment = NewComment {
        author,
        body: "secret comment",
        actor_kind: ActorKind::User,
        credential_kind: WriterKind::Agent,
        token_name: None,
        token_id: None,
        account_id: None,
        kind: None,
        proposal: None,
    };
    match owned
        .add_comment(&task, comment, Actor::SYSTEM, None)
        .expect("comment")
    {
        FencedWrite::Written(comment) => comment.id,
        other => panic!("comment not written: {other:?}"),
    }
}

/// Asks the owner `text` on `task`, leaving the card where it is.
pub(crate) fn seed_question(owned: &AccountDb, task: &str, text: &str) {
    let task = owned.task(task).expect("read").expect("owned task");
    let comment = NewComment {
        author: "agent",
        body: text,
        actor_kind: ActorKind::User,
        credential_kind: WriterKind::Agent,
        token_name: None,
        token_id: None,
        account_id: None,
        kind: Some("question"),
        proposal: None,
    };
    let question = CommentQuestion {
        text: text.to_string(),
        choices: ["Yes", "No"]
            .map(|label| QuestionChoice {
                label: label.to_string(),
                column_id: None,
            })
            .to_vec(),
        recommended: 1,
        why: "Nothing else decides it".to_string(),
        addressee: None,
        answer: None,
    };
    match owned
        .post_question(
            &task,
            comment,
            question,
            None,
            QuestionGuard::default(),
            Actor::SYSTEM,
        )
        .expect("question")
    {
        QuestionWrite::Done(_) => {}
        other => panic!("question not written: {other:?}"),
    }
}

/// Adds a text document with one earlier content to `task` and returns its id and the version's.
fn seed_attachment(owned: &AccountDb, task: &str) -> (String, String) {
    let task = owned.task(task).expect("read").expect("owned task");
    let document = owned
        .add_document(&task, "a.txt", "secret", Actor::SYSTEM)
        .expect("attachment")
        .expect("task");
    let saved = owned
        .save_document(&task, &document.id, None, "secret", Actor::SYSTEM)
        .expect("save")
        .expect("document");
    (document.id, saved.versions[0].id.clone())
}

/// Adds a text field to `board` and returns the field's id.
fn seed_field(db: &Db, board: &str) -> String {
    let field = FieldDefRow {
        id: String::new(),
        board_id: board.to_string(),
        key: "stage".to_string(),
        label: "Stage".to_string(),
        kind: FieldKind::Text,
        options: Vec::new(),
        columns: Vec::new(),
        default: None,
        required: false,
        owner: FieldOwner::User,
        position: 0,
        created_at: String::new(),
    };
    match db.create_field(field).expect("field") {
        FieldCreateOutcome::Created(field) => field.id,
        FieldCreateOutcome::KeyExists => panic!("field key exists"),
    }
}

/// Adds a shared report bookmark of `account` to `board` and returns its id.
fn seed_bookmark(db: &Db, board: &str, account: &str) -> String {
    let bookmark = ReportBookmark {
        id: uuid::Uuid::new_v4().to_string(),
        owner_id: account.to_string(),
        report: "burndown".to_string(),
        name: "Shared view".to_string(),
        shared: true,
        shortcut: true,
        filters: "{}".to_string(),
    };
    match db.add_report_bookmark(board, bookmark).expect("bookmark") {
        BookmarkAdd::Added(bookmark) => bookmark.id,
        other => panic!("bookmark not added: {other:?}"),
    }
}

/// Adds an export template of `account` to `board` and returns its id.
fn seed_export_template(db: &Db, board: &str, account: &str) -> String {
    let template = ExportTemplate {
        id: uuid::Uuid::new_v4().to_string(),
        owner_id: account.to_string(),
        name: "Weekly".to_string(),
        choices: r#"{"columns":[],"filters":{},"fields":[]}"#.to_string(),
    };
    match db.add_export_template(board, template).expect("template") {
        ExportTemplateAdd::Added(template) => template.id,
        other => panic!("export template not added: {other:?}"),
    }
}

/// Adds a limit group over the first two columns of `board` and returns its id.
fn seed_limit_group(db: &Db, board: &str, column: &str) -> String {
    let second = db.create_column(board, "Second", None).expect("column");
    match db
        .add_limit_group(board, vec![column.to_string(), second], 5)
        .expect("group")
    {
        GroupWrite::Saved(group) => group.id,
        other => panic!("group not added: {other:?}"),
    }
}

/// Adds a calendar feed to `board` and returns its id.
fn seed_feed(db: &Db, board: &str, name: &str) -> String {
    match db
        .add_board_feed(
            board,
            &format!("{name} feed"),
            &format!("{name}-feed-token"),
        )
        .expect("feed")
    {
        FeedAdd::Added(feed) => feed.id,
        other => panic!("feed not added: {other:?}"),
    }
}

fn seed_inbound(db: &Db, board: &str, column: &str) -> String {
    let new = NewInbound {
        board_id: board.to_string(),
        name: "Mail".to_string(),
        prefix: "mail".to_string(),
        column_id: column.to_string(),
    };
    db.create_inbound(new).expect("inbound address").row.id
}

fn seed_webhook(db: &Db, board: &str) -> String {
    let hook = NewWebhook {
        board_id: board.to_string(),
        name: "Notify".to_string(),
        url: "https://example.com/hook".to_string(),
        events: vec![WebhookEvent::TaskCreated],
        column_id: None,
        enabled: true,
    };
    db.create_webhook(hook).expect("webhook").id
}

fn seed_dashboard(db: &Db, account: &AccountId, name: &str) -> (String, String) {
    let dashboard = db
        .create_dashboard(account.as_str(), &format!("{name} dashboard"))
        .expect("dashboard");
    let new = NewWidget {
        name: "Notes".to_string(),
        rows: 1,
        cols: 1,
        data: WidgetData::Markdown {
            text: "secret **note**".to_string(),
        },
    };
    let WidgetAdded::Added(widget) = db.add_widget(&dashboard.id, new).expect("widget") else {
        panic!("the seeded dashboard refused its widget");
    };
    (dashboard.id, widget.id)
}

/// Seeds one of everything for `account`, on two boards, beside its `token` and `passkey`.
pub(crate) fn seed(
    db: &Db,
    account: &AccountId,
    name: &str,
    token: String,
    passkey: String,
) -> Ids {
    let board = db.create_board(account, name).expect("board");
    let board2 = db
        .create_board(account, &format!("{name} 2"))
        .expect("board");
    let column = db
        .create_column(&board, TEST_TODO_COLUMN, None)
        .expect("column");
    db.create_column(&board2, TEST_TODO_COLUMN, None)
        .expect("column");
    let lane = db.create_swimlane(&board, "Lane").expect("lane");
    db.create_swimlane(&board, "Other lane").expect("lane");
    let task = db
        .create_task(&column, Some(&lane), "Task", 1, None)
        .expect("task");
    db.apply_task_change(&task, Actor::SYSTEM, |row| {
        row.seats.push(Seat::open(&SeatSlot {
            name: "review".to_string(),
            role: "reviewer".to_string(),
        }));
        ((), true)
    })
    .expect("seat")
    .expect("task");
    assert!(
        db.set_task_labels(&task, &[SEEDED_LABEL.to_string()])
            .expect("labels")
    );
    let task2 = db
        .create_task(&column, Some(&lane), "Task 2", 1, None)
        .expect("task");
    let binned = db
        .create_task(&column, Some(&lane), "Binned", 1, None)
        .expect("task");
    assert!(db.delete_task(&binned, Actor::SYSTEM).expect("delete"));
    let mut allow = serde_json::Map::new();
    allow.insert(
        BIN_PERMANENT_DELETE_KEY.to_string(),
        serde_json::Value::Bool(true),
    );
    assert!(db.set_board_config(&board, &allow).expect("config"));
    let subtask = db
        .add_subtask(&task, "Sub")
        .expect("subtask")
        .expect("task")
        .id;
    let owned = db.account(account);
    let template = db
        .save_board_as_template(account, &board, &format!("{name} template"), "")
        .expect("template")
        .expect("board");
    let subtask_template = uuid::Uuid::new_v4().to_string();
    let mut settings = db.settings(account).expect("settings");
    settings.subtask_templates.push(SubtaskTemplate {
        id: subtask_template.clone(),
        name: format!("{name} checklist"),
        subtasks: vec!["Step".to_string()],
    });
    db.update_settings(account, &settings).expect("settings");
    let (attachment, version) = seed_attachment(&owned, &task);
    let (dashboard, widget) = seed_dashboard(db, account, name);
    Ids {
        account: account.as_str().to_string(),
        handle: name.to_ascii_lowercase(),
        link: seed_link(&owned, &task, &task2),
        comment: seed_comment(&owned, &task, name),
        attachment,
        version,
        color: db.list_colors(&board).expect("colors")[1].id.clone(),
        feed: seed_feed(db, &board, name),
        bookmark: seed_bookmark(db, &board, account.as_str()),
        export_template: seed_export_template(db, &board, account.as_str()),
        limit_group: seed_limit_group(db, &board, &column),
        field: seed_field(db, &board),
        webhook: seed_webhook(db, &board),
        inbound: seed_inbound(db, &board, &column),
        entry: db.create_entry(&task, 5, "secret note").expect("entry"),
        dashboard,
        widget,
        board,
        board2,
        column,
        lane,
        task,
        task2,
        binned,
        subtask,
        template,
        subtask_template,
        token,
        passkey,
    }
}

/// A closed database file holding the two accounts, which each test copies.
pub(crate) struct Seeded {
    /// Keeps the seeded file's directory alive.
    _dir: tempfile::TempDir,
    /// The seeded file.
    pub(crate) path: PathBuf,
    /// The mode the instance runs in.
    mode: InstanceMode,
    /// Account A, the victim.
    pub(crate) a: AccountId,
    /// Account B, the attacker.
    pub(crate) b: AccountId,
    /// A's handle, board name, token name and passkey name, which B must never see.
    pub(crate) a_secrets: [&'static str; 4],
    /// A's admin-scope API token.
    a_token: String,
    /// B's admin-scope API token.
    b_token: String,
    /// A's session cookie.
    a_cookie: String,
    /// B's session cookie.
    b_cookie: String,
    /// The rows A owns.
    a_ids: Ids,
    /// The rows B owns.
    b_ids: Ids,
    /// The session cookie of a third account that requested to join and waits for approval, in
    /// multi mode only.
    pending_cookie: Option<String>,
}

/// Mints an admin-scope API token named `name` for `account`, with the grant-only `bin.empty` too,
/// and returns its id and raw value.
fn seed_token(db: &Db, account: &AccountId, name: &str) -> (String, String) {
    let (mut record, raw) = new_api_token_record(account, name, AuthScope::Admin, None);
    record.permissions.insert(Permission::BinEmpty);
    db.create_api_token(&record).expect("token");
    (record.id, raw)
}

/// Registers a passkey named `name` through the browser session `cookie` and returns its id.
async fn seed_passkey(
    app: &axum::Router,
    db: &Db,
    account: &AccountId,
    cookie: &str,
    key: u8,
    name: &str,
) -> String {
    let mut authenticator = SoftAuthenticator::new(key);
    let added = add_passkey(app, &mut authenticator, &[("cookie", cookie)], name).await;
    assert_eq!(added.status, StatusCode::OK, "{}", added.body);
    db.passkeys_of(account)
        .expect("passkeys")
        .into_iter()
        .find(|passkey| passkey.name == name)
        .expect("seeded passkey")
        .id
}

/// Seeds the two accounts, A first so it is the instance's admin.
pub(crate) async fn seeded() -> Seeded {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("seed.redb");
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    let a = db.create_user("alice").expect("alice");
    let b = db.create_user("bob").expect("bob");
    let cookie = |account: &AccountId| {
        format!(
            "session={}",
            db.create_session(account, "").expect("session")
        )
    };
    let (a_cookie, b_cookie) = (cookie(&a), cookie(&b));
    let (a_token_id, a_token) = seed_token(&db, &a, "Alice agent");
    let (b_token_id, b_token) = seed_token(&db, &b, "Bob agent");
    let app = router(with_disk(
        AppState::new(db.clone(), None, passkey_mode()),
        held_disk(&db),
    ));
    let a_passkey = seed_passkey(&app, &db, &a, &a_cookie, 7, "Alice laptop").await;
    let b_passkey = seed_passkey(&app, &db, &b, &b_cookie, 8, "Bob laptop").await;
    drop(app);
    let a_ids = seed(&db, &a, "Alice", a_token_id, a_passkey);
    let b_ids = seed(&db, &b, "Bob", b_token_id, b_passkey);
    drop(db);
    Seeded {
        _dir: dir,
        path,
        mode: InstanceMode::Single,
        a,
        b,
        a_token,
        b_token,
        a_cookie,
        b_cookie,
        a_secrets: ["alice", "Alice", "Alice agent", "Alice laptop"],
        a_ids,
        b_ids,
        pending_cookie: None,
    }
}

/// Seeds a multi-mode instance through its real paths: the admin through setup, and a member
/// through an invite link and a software passkey. A is the member and B, the attacker, is the
/// admin.
pub(crate) async fn registered() -> Seeded {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("registered.redb");
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    db.apply_mode(InstanceMode::Multi).expect("multi mode");
    let sign_in = passkey_mode();
    let code = sign_in
        .relying_party()
        .expect("relying party")
        .issue_setup_code();
    let state = with_limits(
        with_disk(AppState::new(db.clone(), None, sign_in), held_disk(&db))
            .with_mode(InstanceMode::Multi),
        unthrottled_limits(),
    );
    let app = router(state);

    let setup = enroll(
        &app,
        &mut SoftAuthenticator::new(11),
        "/api/v1/auth/setup",
        json!({"username": "admin", "code": code}),
    )
    .await;
    assert_eq!(setup.status, StatusCode::OK, "{}", setup.body);
    let b_cookie = session_of(&setup);
    let invite = call(
        &app,
        "POST",
        "/api/v1/admin/invites",
        &[("cookie", &b_cookie)],
        Some(json!({})),
    )
    .await;
    assert_eq!(invite.status, StatusCode::OK, "{}", invite.body);
    let url = invite.body["url"].as_str().expect("invite url");
    let token = url.rsplit('/').next().expect("invite token");
    let joined = enroll_named(
        &app,
        &mut SoftAuthenticator::new(12),
        "/api/v1/auth/register",
        json!({"invite": token, "handle": "Zephyr"}),
        "Zephyr laptop",
    )
    .await;
    assert_eq!(joined.status, StatusCode::OK, "{}", joined.body);
    let a_cookie = session_of(&joined);
    let opened = call(
        &app,
        "PUT",
        "/api/v1/admin/settings",
        &[("cookie", &b_cookie)],
        Some(admin_settings("request", 10)),
    )
    .await;
    assert_eq!(opened.status, StatusCode::OK, "{}", opened.body);
    let requested = enroll(
        &app,
        &mut SoftAuthenticator::new(13),
        "/api/v1/auth/register",
        json!({"handle": "Waiting"}),
    )
    .await;
    assert_eq!(requested.status, StatusCode::OK, "{}", requested.body);
    let pending_cookie = Some(session_of(&requested));

    let a = db
        .account_by_handle("zephyr")
        .expect("read")
        .expect("member")
        .account_id();
    let b = db.owner().expect("read").expect("admin").account_id();
    let passkey_of = |account: &AccountId| {
        db.passkeys_of(account)
            .expect("passkeys")
            .into_iter()
            .next()
            .expect("registered passkey")
            .id
    };
    let (a_token_id, a_token) = seed_token(&db, &a, "Zephyr agent");
    let (b_token_id, b_token) = seed_token(&db, &b, "Admin agent");
    let seeded = Seeded {
        a_ids: seed(&db, &a, "Zephyr", a_token_id, passkey_of(&a)),
        b_ids: seed(&db, &b, "Admin", b_token_id, passkey_of(&b)),
        a_token,
        b_token,
        a_cookie,
        b_cookie,
        _dir: dir,
        path,
        mode: InstanceMode::Multi,
        a,
        b,
        a_secrets: ["zephyr", "Zephyr", "Zephyr agent", "Zephyr laptop"],
        pending_cookie,
    };
    drop(app);
    drop(db);
    seeded
}

/// Opens a fresh copy of the seeded file behind a passkey-mode app.
pub(crate) fn open(seeded: &Seeded) -> Accounts {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("access.redb");
    std::fs::copy(&seeded.path, &path).expect("copy the seeded file");
    copy_attachments_beside(&seeded.path, &path);
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    let state = with_limits(
        with_disk(
            AppState::new(db.clone(), None, passkey_mode()),
            held_disk(&db),
        )
        .with_mode(seeded.mode),
        unthrottled_limits(),
    );
    Accounts {
        _dir: dir,
        path,
        db,
        app: router(state),
        a: seeded.a.clone(),
        b: seeded.b.clone(),
        a_token: seeded.a_token.clone(),
        b_token: seeded.b_token.clone(),
        a_cookie: seeded.a_cookie.clone(),
        b_cookie: seeded.b_cookie.clone(),
        a_ids: seeded.a_ids.clone(),
        b_ids: seeded.b_ids.clone(),
        pending_cookie: seeded.pending_cookie.clone(),
    }
}

/// Sends one request and returns its status and body.
pub(crate) async fn send(
    app: &axum::Router,
    who: Who<'_>,
    method: &Method,
    uri: &str,
    payload: Option<&Payload>,
) -> (StatusCode, String) {
    let mut builder = Request::builder()
        .method(method.clone())
        .uri(uri)
        .header("host", "pomb.test")
        .header("accept", "application/json");
    builder = match who {
        Who::Anonymous => builder,
        Who::Token(token) => builder.header("authorization", format!("Bearer {token}")),
        Who::Session(cookie) => builder
            .header("cookie", cookie)
            .header("sec-fetch-site", "same-origin"),
    };
    let body = match payload {
        Some(Payload::Json(value)) => {
            builder = builder.header("content-type", "application/json");
            Body::from(value.to_string())
        }
        Some(Payload::Form(form)) => {
            builder = builder.header("content-type", "application/x-www-form-urlencoded");
            Body::from(form.clone())
        }
        Some(Payload::Raw(bytes)) => {
            builder = builder.header("content-type", "application/octet-stream");
            Body::from(bytes.clone())
        }
        None => Body::empty(),
    };
    let response = app
        .clone()
        .oneshot(builder.body(body).expect("request"))
        .await
        .expect("oneshot");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), TEST_BODY_16_MIB_BYTES)
        .await
        .expect("body");
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

/// Returns the id a path parameter names on a route of `class`: the route's main id from `main`,
/// and a row inside it from `sub`.
fn param<'a>(class: RouteClass, path: &str, name: &str, main: &'a Ids, sub: &'a Ids) -> &'a str {
    match name {
        "board_id" => &main.board,
        "sub_id" => &sub.subtask,
        "link_id" => &sub.link,
        "comment_id" => &sub.comment,
        "attachment_id" => &sub.attachment,
        "version_id" => &sub.version,
        "color_id" => &sub.color,
        "feed_id" => &sub.feed,
        "bookmark_id" => &sub.bookmark,
        "template_id" => &sub.export_template,
        "group_id" => &sub.limit_group,
        "webhook_id" => &sub.webhook,
        "widget_id" => &sub.widget,
        "column_id" => &sub.column,
        "swimlane_id" => &sub.lane,
        "index" => "0",
        "label" => SEEDED_LABEL,
        "report" => "task-count",
        "id" => match class {
            RouteClass::Board => &main.board,
            RouteClass::Task => &main.task,
            RouteClass::Entity if path.starts_with("/api/bin/") => &main.binned,
            RouteClass::Entity if path.starts_with("/api/columns/") => &main.column,
            RouteClass::Entity if path.starts_with("/api/swimlanes/") => &main.lane,
            RouteClass::Entity if path.starts_with("/api/fields/") => &main.field,
            RouteClass::Entity if path.starts_with("/api/webhooks/") => &main.webhook,
            RouteClass::Entity if path.starts_with("/api/inbound-addresses/") => &main.inbound,
            RouteClass::Entity if path.starts_with("/api/time/entries/") => &main.entry,
            RouteClass::Entity if path.starts_with("/api/templates/") => &main.template,
            RouteClass::Entity
                if path.starts_with("/api/dashboards/") || path.starts_with("/d/") =>
            {
                &main.dashboard
            }
            _ => panic!("{path}: no id for :id on a {class:?} route"),
        },
        _ => panic!("{path}: no id for :{name}"),
    }
}

/// Fills a route pattern's main id from `main` and the ids of rows inside it from `sub`.
pub(crate) fn uri(class: RouteClass, path: &str, main: &Ids, sub: &Ids) -> String {
    path.split('/')
        .map(|segment| match segment.strip_prefix(':') {
            Some(name) => param(class, path, name, main, sub).to_string(),
            None => segment.to_string(),
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Returns a body that passes validation, naming the ids in `body_ids` wherever the body holds
/// one, so a request reaches the row its path names. A write route with none listed sends `{}`.
pub(crate) fn payload(method: &Method, path: &str, body_ids: &Ids) -> Option<Payload> {
    let json = match (method, path) {
        (&Method::PUT, "/api/boards/:id/config") => json!({"legend_visible": true}),
        (&Method::PUT, "/api/boards/:id/limit-mode") => json!({"limit_mode": "refuse"}),
        (&Method::PUT, "/api/boards/:id/members") => {
            json!({"username": body_ids.handle, "role": "viewer"})
        }
        (&Method::POST, "/api/boards/:id/fields") => {
            json!({"key": "new", "label": "New", "kind": "text"})
        }
        (&Method::POST, "/api/boards/:id/webhooks") => {
            json!({"name": "New", "url": "https://example.com/new", "events": ["taskChanged"]})
        }
        (&Method::PATCH, "/api/webhooks/:id") => json!({"name": "Renamed"}),
        (&Method::POST, "/api/boards/:id/inbound-addresses") => {
            json!({"name": "New", "column_id": body_ids.column})
        }
        (&Method::PATCH, "/api/inbound-addresses/:id") => json!({"add_sender": true}),
        (&Method::POST, "/api/boards/:id/save-as-template") => json!({"name": "Saved"}),
        (&Method::POST, "/api/boards/:id/colors") => json!({"value": "yellow"}),
        (&Method::POST, "/api/boards/:id/calendar-feeds") => json!({"label": "Sneak"}),
        (&Method::POST, "/api/boards/:id/report-bookmarks") => {
            json!({"report": "board", "name": "Sneak"})
        }
        (&Method::POST, "/api/boards/:id/export-templates") => {
            json!({"name": "Sneak", "choices": {"columns": [], "filters": {}, "fields": []}})
        }
        (&Method::PATCH, "/api/boards/:id/export-templates/:template_id") => {
            json!({"name": "Renamed"})
        }
        (&Method::POST, "/api/boards/:id/limit-groups") => {
            json!({"column_ids": [body_ids.column], "limit": 1})
        }
        (&Method::PATCH, "/api/boards/:id/report-bookmarks/:bookmark_id") => {
            json!({"name": "Renamed"})
        }
        (&Method::PATCH, "/api/boards/:id/colors/:color_id") => json!({"label": "Renamed"}),
        (&Method::POST, "/api/boards/:id/labels") => json!({"name": "created-label"}),
        (&Method::PATCH, "/api/boards/:id/labels/:label") => json!({"name": "renamed-label"}),
        (&Method::POST, "/api/boards/:id/colors/copy-from") => {
            json!({"source_board_id": body_ids.board2})
        }
        (&Method::PATCH, "/api/tasks/:id") => json!({"name": "Renamed"}),
        (&Method::POST, "/api/tasks/:id/move") => {
            json!({"column_id": body_ids.column, "position": 0})
        }
        (&Method::POST, "/api/tasks/:id/watch") => json!({"watched": true}),
        (&Method::POST, "/api/boards/:id/tasks/bulk") => {
            json!({"task_ids": [body_ids.task], "action": "move", "column_id": body_ids.column})
        }
        (&Method::POST, "/api/boards/:id/import") => json!({"rows": [{"name": "Imported"}]}),
        (&Method::POST, "/api/tasks/:id/checklist/:index") => {
            json!({"checked": true, "description_hash": "x"})
        }
        (&Method::POST, "/api/tasks/:id/time") => json!({"minutes": 5}),
        (&Method::POST, "/api/tasks/:id/subtasks") => json!({"name": "Sub"}),
        (&Method::POST, "/api/tasks/:id/subtasks/template") => json!({"name": "Checklist"}),
        (&Method::POST, "/api/tasks/:id/subtasks/from-template") => {
            json!({"template_id": body_ids.subtask_template})
        }
        (&Method::PUT, "/api/tasks/:id/subtasks/order") => json!({"order": []}),
        (&Method::PATCH, "/api/tasks/:id/subtasks/:sub_id") => json!({"done": true}),
        (&Method::POST, "/api/tasks/:id/subtasks/:sub_id/convert") => {
            json!({"column_id": body_ids.column, "relation": "related"})
        }
        (&Method::POST, "/api/tasks/:id/links") => {
            json!({"kind": "blocks", "target_id": body_ids.task2})
        }
        (&Method::PATCH, "/api/tasks/:id/links/:link_id") => json!({"kind": "related"}),
        (&Method::PUT, "/api/tasks/:id/umbrella") => json!({"target_id": body_ids.task2}),
        (&Method::POST, "/api/tasks/:id/seats") => json!({"name": "qa", "role": "reviewer"}),
        (&Method::PUT, "/api/boards/:id/seats") => json!({"seats": []}),
        (&Method::POST, "/api/tasks/:id/seats/take") => json!({"seat": "review", "name": "agent"}),
        (&Method::POST, "/api/tasks/:id/seats/verdict") => {
            json!({"seat": "review", "name": "agent", "verdict": "approved"})
        }
        (&Method::POST, "/api/tasks/:id/seats/ask-again") => json!({"name": "agent"}),
        (&Method::POST, "/api/tasks/:id/owner" | "/api/tasks/:id/owner/renew") => {
            json!({"name": "agent", "ttl_seconds": 60})
        }
        (&Method::POST, "/api/tasks/:id/owner/release") => json!({"name": "agent"}),
        (&Method::POST, "/api/tasks/:id/comments") => json!({"body": "hello"}),
        (&Method::PATCH, "/api/tasks/:id/comments/:comment_id") => json!({"body": "edited"}),
        (&Method::POST, "/api/tasks/:id/comments/:comment_id/reactions") => {
            json!({"emoji": "\u{1F44D}"})
        }
        (&Method::POST, "/api/tasks/:id/comments/:comment_id/answer") => {
            json!({"choice": 1, "quote": "go"})
        }
        (&Method::POST, "/api/tasks/:id/comments/:comment_id/proposal") => {
            json!({"status": "dismissed", "applied": []})
        }
        (&Method::POST, "/api/tasks/:id/escalate") => {
            json!({"tier": "lead", "reason": "stuck"})
        }
        (&Method::PATCH, "/api/tasks/:id/attachments/:attachment_id") => json!({"name": "b"}),
        (&Method::POST, "/api/tasks/:id/attachments/document") => {
            json!({"name": "notes", "text": "hi"})
        }
        (&Method::PUT, "/api/tasks/:id/attachments/:attachment_id/document") => {
            json!({"text": "hi"})
        }
        (&Method::PUT, "/api/tasks/:id/attachments/:attachment_id/file") => {
            json!({"data": "aGk="})
        }
        (&Method::POST, "/api/tasks/:id/attachments/link") => {
            json!({"name": "b", "url": "https://example.com"})
        }
        (&Method::POST, "/api/tasks/:id/attachments") => {
            json!({"name": "b.txt", "data": "aGk="})
        }
        (&Method::PUT, "/api/time/entries/:id") => json!({
            "task_id": body_ids.task,
            "date": "2020-01-02",
            "from": "10:00",
            "to": "10:30",
        }),
        (&Method::PATCH, "/api/columns/:id" | "/api/swimlanes/:id") => json!({"name": "Renamed"}),
        (&Method::POST, "/api/columns/:id/move" | "/api/swimlanes/:id/move") => {
            json!({"position": 0})
        }
        (&Method::PATCH, "/api/fields/:id") => json!({"label": "Renamed"}),
        (&Method::POST, "/api/dashboards") => json!({"name": "New"}),
        (&Method::PATCH, "/api/dashboards/:id") => json!({"name": "Renamed"}),
        (&Method::PUT, "/api/dashboards/:id/layout") => json!({"order": [body_ids.widget]}),
        (&Method::POST, "/api/dashboards/:id/widgets") => {
            json!({"kind": "markdown", "name": "New", "rows": 1, "cols": 1, "text": "hello"})
        }
        (&Method::PATCH, "/api/dashboards/:id/widgets/:widget_id") => json!({"name": "Renamed"}),
        (&Method::GET | &Method::DELETE, _) => return None,
        _ => json!({}),
    };
    Some(Payload::Json(json))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn call_bearer_should_send_the_token_as_a_bearer_header() {
        let fx = Fixture::new();
        let bare = call(&fx.app, "GET", "/api/notifications", &[], None).await;
        assert_eq!(bare.status, StatusCode::UNAUTHORIZED, "{}", bare.body);
        let reply = call_bearer(&fx.app, &fx.token, "GET", "/api/notifications", None).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    }
}
