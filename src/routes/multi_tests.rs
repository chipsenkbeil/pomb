use axum::http::{Method, StatusCode};
use chrono::Utc;
use serde_json::{Value, json};

use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{
    Instance, Pair, Reply, SoftAuthenticator, add_passkey, admin_settings, call, call_form, dump,
    enroll, finish, held_disk, mint_invite, mint_token, pair, recovery_code, register, seed,
    session_of, set_up_admin, sign_in, start,
};
use super::{ACCOUNTS_DOC, ROUTE_ACCESS, RouteClass, router};
use crate::AppState;
use crate::auth::{
    TokenGrant, hash_invite_token, hash_session_token, new_api_token_record, normalize_user_code,
};
use crate::db::support::{list_api_tokens, set_board_last_used, with_disk, with_limits};
use crate::db::{
    AccountAction, AdminActionOutcome, Db, DeviceGrant, MAX_PASSKEYS_PER_ACCOUNT, NewTimeEntry,
};
use crate::models::{
    AccountId, AccountStatus, ActiveTimer, AuthScope, BoardAccess, BoardRole, EntryKind, Hours,
    InstanceSettings, InviteRow, Issuance, NEEDS_HUMAN_LABEL, ParentToken, Quotas, SECONDS_PER_DAY,
    Settings, TimerMode,
};

/// Days since its last use for a board well past the default inactivity limit.
const PRUNED_LONG_AGO_DAYS: i64 = 365;

/// Fewest Admin-class routes the member refusal test must cover: invite revoke, account suspend,
/// unsuspend and delete, settings and the admin page.
const MIN_ADMIN_ROUTES: usize = 6;

/// The bootstrap token the instances under test accept.
const BOOTSTRAP: &str = "pomb_multi_bootstrap_token_for_tests";

/// The tables an account's rows live in, each of which the deleted account fills.
const OWNED_TABLES: [&str; 35] = [
    "users",
    "usernames",
    "sessions",
    "sessions_by_user",
    "passkeys",
    "passkeys_by_user",
    "passkeys_by_credential",
    "recovery_codes",
    "invites",
    "boards",
    "boards_by_owner",
    "columns",
    "columns_by_board",
    "swimlanes",
    "swimlanes_by_board",
    "tasks",
    "tasks_by_column",
    "task_links_by_target",
    "time_entries",
    "entries_by_task",
    "task_colors",
    "colors_by_board",
    "field_defs",
    "fields_by_board",
    "templates",
    "api_tokens",
    "tokens_by_account",
    "token_ids_by_hash",
    "device_auths",
    "devices_by_account",
    "devices_by_user_code",
    "devices_by_expiry",
    "account_settings",
    "active_timer",
    "activity",
];

/// Returns the credential the session `cookie` signs in.
async fn whoami(app: &axum::Router, cookie: &str) -> Reply {
    call(
        app,
        "GET",
        "/api/v1/auth/whoami",
        &[("cookie", cookie)],
        None,
    )
    .await
}

/// Lists the boards with the Bearer credential `bearer`.
async fn list_boards(app: &axum::Router, bearer: &str) -> Reply {
    call(
        app,
        "GET",
        "/api/boards",
        &[("authorization", bearer)],
        None,
    )
    .await
}

/// Reads `uri` with the session `cookie`.
async fn get(app: &axum::Router, uri: &str, cookie: &str) -> Reply {
    call(app, "GET", uri, &[("cookie", cookie)], None).await
}

/// Deletes the account behind `cookie`, confirming with `handle`.
async fn delete_account(app: &axum::Router, cookie: &str, handle: &str) -> Reply {
    call(
        app,
        "POST",
        "/api/v1/account/delete",
        &[("cookie", cookie)],
        Some(json!({"handle": handle})),
    )
    .await
}

#[tokio::test]
async fn invite_should_be_single_use_and_expire() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let token = mint_invite(app, &fx.admin).await;

    let carol = start(
        app,
        "/api/v1/auth/register",
        json!({"invite": token, "handle": "carol"}),
    )
    .await;
    let dave = start(
        app,
        "/api/v1/auth/register",
        json!({"invite": token, "handle": "dave"}),
    )
    .await;
    let first = finish(
        app,
        "/api/v1/auth/register",
        &carol,
        &mut SoftAuthenticator::new(31),
    )
    .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    let second = finish(
        app,
        "/api/v1/auth/register",
        &dave,
        &mut SoftAuthenticator::new(32),
    )
    .await;
    assert_eq!(second.status, StatusCode::GONE, "{}", second.body);
    assert_eq!(second.body["code"], "gone");
    assert!(
        fx.instance
            .db
            .account_by_handle("dave")
            .expect("read")
            .is_none()
    );

    let again = start(
        app,
        "/api/v1/auth/register",
        json!({"invite": token, "handle": "erin"}),
    )
    .await;
    assert_eq!(again.status, StatusCode::GONE, "{}", again.body);
    assert_eq!(again.body["code"], "gone");
    let page = call(app, "GET", &format!("/signup/{token}"), &[], None).await;
    assert_eq!(page.status, StatusCode::GONE);

    let now = chrono::Utc::now().timestamp();
    let expired = "an-expired-invite-token";
    let row = InviteRow {
        id: uuid::Uuid::new_v4().to_string(),
        created_by: fx.instance.account("admin").as_str().to_string(),
        created_at: now - 8 * SECONDS_PER_DAY,
        expires_at: now - 1,
    };
    fx.instance
        .db
        .create_invite(&hash_invite_token(expired), &row, now - 2)
        .expect("invite");
    let late = start(
        app,
        "/api/v1/auth/register",
        json!({"invite": expired, "handle": "frank"}),
    )
    .await;
    assert_eq!(late.status, StatusCode::GONE, "{}", late.body);
    assert_eq!(late.body["code"], "gone");
    let page = call(app, "GET", &format!("/signup/{expired}"), &[], None).await;
    assert_eq!(page.status, StatusCode::GONE);
    let listed = call(
        app,
        "GET",
        "/api/v1/admin/invites",
        &[("cookie", &fx.admin)],
        None,
    )
    .await;
    assert_eq!(
        listed.body,
        json!([]),
        "used and expired invites are not listed"
    );
}

#[tokio::test]
async fn invite_get_should_never_write() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let token = mint_invite(app, &fx.admin).await;
    let before = std::fs::read(&fx.instance.path).expect("read db file");

    let page = call(app, "GET", &format!("/signup/{token}"), &[], None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body
            .as_str()
            .is_some_and(|html| html.contains("Create account")),
        "{}",
        page.body
    );
    let unknown = call(app, "GET", "/signup/never-minted", &[], None).await;
    assert_eq!(unknown.status, StatusCode::GONE);
    let started = start(
        app,
        "/api/v1/auth/register",
        json!({"invite": token, "handle": "carol"}),
    )
    .await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.body);
    assert!(
        std::fs::read(&fx.instance.path).expect("read db file") == before,
        "opening the link or starting a registration wrote to the database"
    );

    let listed = call(
        app,
        "GET",
        "/api/v1/admin/invites",
        &[("cookie", &fx.admin)],
        None,
    )
    .await;
    assert_eq!(
        listed.body.as_array().map(Vec::len),
        Some(1),
        "{}",
        listed.body
    );
}

#[tokio::test]
async fn registration_should_show_recovery_code_once_and_store_only_a_hash() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    for code in [&fx.admin_code, &fx.member_code] {
        let groups: Vec<_> = code.split('-').collect();
        assert_eq!(groups.len(), 8, "{code}");
        assert!(
            groups
                .iter()
                .all(|group| group.len() == 4 && group.chars().all(|c| c.is_ascii_hexdigit())),
            "{code}"
        );
    }
    assert_ne!(fx.admin_code, fx.member_code);
    for uri in [
        "/settings",
        "/api/v1/auth/whoami",
        "/",
        "/api/v1/auth/passkeys",
    ] {
        let reply = call(app, "GET", uri, &[("cookie", &fx.member)], None).await;
        assert!(
            reply.status.is_success() || reply.status.is_redirection(),
            "{uri}: {}",
            reply.status
        );
        assert!(
            !reply.body.to_string().contains(&fx.member_code),
            "{uri} shows the recovery code again"
        );
    }

    let member = fx.instance.account("bob");
    let Instance {
        _dir,
        path,
        db,
        app,
        ..
    } = fx.instance;
    drop(app);
    drop(db);
    let rows = dump(&path);
    let file = std::fs::read(&path).expect("read db file");
    for code in [&fx.admin_code, &fx.member_code] {
        let digits = code.replace('-', "");
        for secret in [code.as_str(), digits.as_str()] {
            assert!(
                !file
                    .windows(secret.len())
                    .any(|window| window == secret.as_bytes()),
                "the database file holds the recovery code {secret}"
            );
        }
    }
    let stored = rows["recovery_codes"]
        .iter()
        .find(|(key, _)| key == member.as_str())
        .map(|(_, value)| serde_json::from_str::<Value>(value).expect("json"))
        .expect("the member's recovery code row");
    assert_eq!(stored["hash"].as_str().map(str::len), Some(64), "{stored}");
    assert_eq!(rows["recovery_codes"].len(), 2);
}

#[tokio::test]
async fn handle_should_be_normalized_and_unique() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    assert_eq!(whoami(app, &fx.member).await.body["handle"], "bob");
    assert_eq!(whoami(app, &fx.admin).await.body["handle"], "admin");

    let token = mint_invite(app, &fx.admin).await;
    for taken in ["BOB", " bob ", "Admin"] {
        let refused = start(
            app,
            "/api/v1/auth/register",
            json!({"invite": token, "handle": taken}),
        )
        .await;
        assert_eq!(
            refused.status,
            StatusCode::CONFLICT,
            "{taken}: {}",
            refused.body
        );
        assert_eq!(refused.body["code"], "handle_taken", "{taken}");
    }
    for bad in ["ab", "has space", "a.b", "émile", &"x".repeat(33)] {
        let refused = start(
            app,
            "/api/v1/auth/register",
            json!({"invite": token, "handle": bad}),
        )
        .await;
        assert_eq!(
            refused.status,
            StatusCode::BAD_REQUEST,
            "{bad}: {}",
            refused.body
        );
    }

    let other = mint_invite(app, &fx.admin).await;
    let first = start(
        app,
        "/api/v1/auth/register",
        json!({"invite": token, "handle": "  Carol_9 "}),
    )
    .await;
    let second = start(
        app,
        "/api/v1/auth/register",
        json!({"invite": other, "handle": "carol_9"}),
    )
    .await;
    let won = finish(
        app,
        "/api/v1/auth/register",
        &first,
        &mut SoftAuthenticator::new(33),
    )
    .await;
    assert_eq!(won.status, StatusCode::OK, "{}", won.body);
    assert_eq!(
        whoami(app, &session_of(&won)).await.body["handle"],
        "carol_9"
    );
    let lost = finish(
        app,
        "/api/v1/auth/register",
        &second,
        &mut SoftAuthenticator::new(34),
    )
    .await;
    assert_eq!(lost.status, StatusCode::CONFLICT, "{}", lost.body);
    assert_eq!(lost.body["code"], "handle_taken");
}

#[tokio::test]
async fn recovery_should_replace_code_and_end_sessions() {
    let mut fx = pair(None).await;
    let app = fx.instance.app.clone();
    let second = session_of(&sign_in(&app, &mut fx.member_key, &[]).await);
    assert_eq!(whoami(&app, &second).await.status, StatusCode::OK);

    let mut replacement = SoftAuthenticator::new(41);
    let started = start(
        &app,
        "/api/v1/auth/recover",
        json!({"handle": "Bob", "recovery_code": fx.member_code}),
    )
    .await;
    let recovered = finish(&app, "/api/v1/auth/recover", &started, &mut replacement).await;
    assert_eq!(recovered.status, StatusCode::OK, "{}", recovered.body);
    let new_code = recovery_code(&recovered);
    assert_ne!(new_code, fx.member_code);
    let session = session_of(&recovered);
    assert_eq!(whoami(&app, &session).await.body["handle"], "bob");
    for old in [&fx.member, &second] {
        assert_eq!(whoami(&app, old).await.status, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(whoami(&app, &fx.admin).await.status, StatusCode::OK);

    let stale = start(
        &app,
        "/api/v1/auth/recover",
        json!({"handle": "bob", "recovery_code": fx.member_code}),
    )
    .await;
    assert_eq!(stale.status, StatusCode::BAD_REQUEST, "{}", stale.body);
    assert_eq!(stale.body["code"], "invalid_recovery");
    let fresh = start(
        &app,
        "/api/v1/auth/recover",
        json!({"handle": "bob", "recovery_code": new_code}),
    )
    .await;
    assert_eq!(fresh.status, StatusCode::OK, "{}", fresh.body);

    let passkeys = call(
        &app,
        "GET",
        "/api/v1/auth/passkeys",
        &[("cookie", &session)],
        None,
    )
    .await;
    assert_eq!(
        passkeys.body.as_array().map(Vec::len),
        Some(1),
        "{}",
        passkeys.body
    );
    let signed_in = sign_in(&app, &mut replacement, &[]).await;
    assert_eq!(signed_in.status, StatusCode::OK, "{}", signed_in.body);
}

#[tokio::test]
async fn recovery_should_revoke_tokens_other_passkeys_and_sessions_and_count_them() {
    let mut fx = pair(None).await;
    let app = fx.instance.app.clone();
    let mut extra = SoftAuthenticator::new(43);
    let added = add_passkey(&app, &mut extra, &[("cookie", &fx.member)], "Phone").await;
    assert_eq!(added.status, StatusCode::OK, "{}", added.body);
    let second = session_of(&sign_in(&app, &mut fx.member_key, &[]).await);
    let admin_bearer = format!("Bearer {}", mint_token(&app, &fx.admin).await);
    let bearer = format!("Bearer {}", mint_token(&app, &fx.member).await);
    assert_eq!(list_boards(&app, &bearer).await.status, StatusCode::OK);

    let mut replacement = SoftAuthenticator::new(41);
    let started = start(
        &app,
        "/api/v1/auth/recover",
        json!({"handle": "bob", "recovery_code": fx.member_code}),
    )
    .await;
    let recovered = finish(&app, "/api/v1/auth/recover", &started, &mut replacement).await;
    assert_eq!(recovered.status, StatusCode::OK, "{}", recovered.body);
    assert_eq!(
        recovered.body["revoked"],
        json!({"tokens": 1, "passkeys": 2, "sessions": 2}),
        "{}",
        recovered.body
    );

    let revoked = list_boards(&app, &bearer).await;
    assert_eq!(revoked.status, StatusCode::UNAUTHORIZED, "{}", revoked.body);
    assert_eq!(revoked.body["code"], "token_invalid", "{}", revoked.body);
    for old in [&fx.member, &second] {
        assert_eq!(whoami(&app, old).await.status, StatusCode::UNAUTHORIZED);
    }
    for old in [&mut fx.member_key, &mut extra] {
        let refused = sign_in(&app, old, &[]).await;
        assert_eq!(refused.status, StatusCode::UNAUTHORIZED, "{}", refused.body);
    }
    let session = session_of(&recovered);
    assert_eq!(whoami(&app, &session).await.status, StatusCode::OK);
    let signed_in = sign_in(&app, &mut replacement, &[]).await;
    assert_eq!(signed_in.status, StatusCode::OK, "{}", signed_in.body);
    assert_eq!(
        list_boards(&app, &admin_bearer).await.status,
        StatusCode::OK
    );
    assert_eq!(whoami(&app, &fx.admin).await.status, StatusCode::OK);
}

#[tokio::test]
async fn recovery_should_free_the_credentials_of_the_passkeys_it_replaced() {
    let mut fx = pair(None).await;
    let app = fx.instance.app.clone();
    let started = start(
        &app,
        "/api/v1/auth/recover",
        json!({"handle": "bob", "recovery_code": fx.member_code}),
    )
    .await;
    let recovered = finish(
        &app,
        "/api/v1/auth/recover",
        &started,
        &mut SoftAuthenticator::new(41),
    )
    .await;
    assert_eq!(recovered.status, StatusCode::OK, "{}", recovered.body);

    let session = session_of(&recovered);
    let again = add_passkey(&app, &mut fx.member_key, &[("cookie", &session)], "Old key").await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.body);
}

#[tokio::test]
async fn device_poll_should_deny_a_request_approved_before_a_recovery() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let bob = fx.instance.account("bob");
    let device = call(
        app,
        "POST",
        "/api/v1/auth/device",
        &[],
        Some(json!({"client_name": "cli", "scopes": ["read"]})),
    )
    .await;
    assert_eq!(device.status, StatusCode::OK, "{}", device.body);
    let user_code = normalize_user_code(device.body["user_code"].as_str().expect("user code"));
    let grant = DeviceGrant {
        scope: AuthScope::Read,
        permissions: AuthScope::Read.permissions(),
        boards: BoardAccess::All,
        expires_at: None,
        role_id: None,
        all: true,
        grants: Vec::new(),
        issuance: Issuance::default(),
    };
    let now = chrono::Utc::now().timestamp();
    assert!(
        fx.instance
            .db
            .account(&bob)
            .decide_device_auth(&user_code, Some(&grant), now)
            .expect("approve")
    );
    let started = start(
        app,
        "/api/v1/auth/recover",
        json!({"handle": "bob", "recovery_code": fx.member_code}),
    )
    .await;
    let recovered = finish(
        app,
        "/api/v1/auth/recover",
        &started,
        &mut SoftAuthenticator::new(41),
    )
    .await;
    assert_eq!(recovered.status, StatusCode::OK, "{}", recovered.body);
    let poll = call(
        app,
        "POST",
        "/api/v1/auth/device/token",
        &[],
        Some(json!({"device_code": device.body["device_code"]})),
    )
    .await;
    assert_eq!(poll.status, StatusCode::FORBIDDEN, "{}", poll.body);
    assert_eq!(poll.code.as_deref(), Some("access_denied"));
    assert!(
        list_api_tokens(&fx.instance.db)
            .expect("tokens")
            .iter()
            .all(|token| token.account_id != bob.as_str())
    );
}

#[tokio::test]
async fn recovery_should_leave_only_the_new_passkey_of_an_account_at_the_passkey_cap() {
    let fx = pair(None).await;
    let app = fx.instance.app.clone();
    let cookie = [("cookie", fx.member.as_str())];
    for n in 1..MAX_PASSKEYS_PER_ACCOUNT {
        let mut key = SoftAuthenticator::new(50 + n as u8);
        let added = add_passkey(&app, &mut key, &cookie, &format!("Key {n}")).await;
        assert_eq!(added.status, StatusCode::OK, "{}", added.body);
    }

    let mut replacement = SoftAuthenticator::new(41);
    let started = start(
        &app,
        "/api/v1/auth/recover",
        json!({"handle": "bob", "recovery_code": fx.member_code}),
    )
    .await;
    let recovered = finish(&app, "/api/v1/auth/recover", &started, &mut replacement).await;
    assert_eq!(recovered.status, StatusCode::OK, "{}", recovered.body);
    let session = session_of(&recovered);
    let passkeys = call(
        &app,
        "GET",
        "/api/v1/auth/passkeys",
        &[("cookie", &session)],
        None,
    )
    .await;
    assert_eq!(
        passkeys.body.as_array().map(Vec::len),
        Some(1),
        "{}",
        passkeys.body
    );
    assert_eq!(
        recovered.body["revoked"]["passkeys"], MAX_PASSKEYS_PER_ACCOUNT,
        "{}",
        recovered.body
    );
    let signed_in = sign_in(&app, &mut replacement, &[]).await;
    assert_eq!(signed_in.status, StatusCode::OK, "{}", signed_in.body);
}

#[tokio::test]
async fn sessions_table_should_hold_no_raw_cookie_value() {
    let fx = pair(None).await;
    let cookies = [fx.admin.clone(), fx.member.clone()];
    let (instance, rows) = fx.instance.dump_and_reopen();
    let sessions = &rows["sessions"];
    assert_eq!(sessions.len(), cookies.len());
    for cookie in &cookies {
        let token = cookie.trim_start_matches("session=");
        let key = hash_session_token(token);
        assert!(sessions.iter().any(|(held, _)| *held == key));
        for (held, value) in sessions {
            assert_ne!(held, token);
            assert!(!value.contains(token), "{value}");
        }
        assert_eq!(whoami(&instance.app, cookie).await.status, StatusCode::OK);
    }
}

#[tokio::test]
async fn recovery_should_answer_alike_for_wrong_handle_and_wrong_code() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let wrong_handle = start(
        app,
        "/api/v1/auth/recover",
        json!({"handle": "nobody", "recovery_code": fx.member_code}),
    )
    .await;
    let wrong_code = start(
        app,
        "/api/v1/auth/recover",
        json!({"handle": "bob", "recovery_code": fx.admin_code}),
    )
    .await;
    assert_eq!(wrong_handle.status, StatusCode::BAD_REQUEST);
    assert_eq!(wrong_handle.body["code"], "invalid_recovery");
    assert_eq!(
        (wrong_handle.status, &wrong_handle.body),
        (wrong_code.status, &wrong_code.body)
    );

    let typed = fx.member_code.replace('-', "").to_uppercase();
    let right = start(
        app,
        "/api/v1/auth/recover",
        json!({"handle": " BOB ", "recovery_code": typed}),
    )
    .await;
    assert_eq!(right.status, StatusCode::OK, "{}", right.body);
}

#[tokio::test]
async fn delete_account_should_remove_every_owned_row() {
    let instance = Instance::new(None);
    let setup = set_up_admin(&instance, &mut SoftAuthenticator::new(51)).await;
    let admin = session_of(&setup);
    seed(
        &instance.db,
        &instance.account("admin"),
        "Admin",
        String::new(),
        String::new(),
    );
    let token = mint_invite(&instance.app, &admin).await;
    let (instance, before) = instance.dump_and_reopen();

    let mut key = SoftAuthenticator::new(52);
    let joined = register(&instance.app, &token, "bob", &mut key).await;
    assert_eq!(joined.status, StatusCode::OK, "{}", joined.body);
    let cookie = session_of(&joined);
    let bob = instance.account("bob");
    let ids = seed(&instance.db, &bob, "Bob", String::new(), String::new());
    let second = sign_in(&instance.app, &mut key, &[]).await;
    assert_eq!(second.status, StatusCode::OK, "{}", second.body);
    mint_token(&instance.app, &cookie).await;
    let timer = call(
        &instance.app,
        "POST",
        "/api/timer/start",
        &[("cookie", &cookie)],
        Some(json!({"task_id": ids.task, "mode": "pomodoro"})),
    )
    .await;
    assert_eq!(timer.status, StatusCode::OK, "{}", timer.body);
    let owned = instance.db.account(&bob);
    owned
        .update_settings(&Settings::default())
        .expect("settings");
    owned
        .create_entry_full(NewTimeEntry {
            task_id: None,
            started_at: "2026-01-02T10:00:00Z",
            minutes: 5,
            seconds: 300,
            note: "",
            kind: EntryKind::ShortBreak,
            interrupted: false,
            interrupt_reason: None,
            labels: &[],
            created_by: "bob",
            activity_id: None,
            role: None,
            token_name: None,
            parent_token: None,
            role_id: None,
            role_name: None,
            cost_micros: None,
            input_tokens: None,
            output_tokens: None,
        })
        .expect("entry");
    let device = call(
        &instance.app,
        "POST",
        "/api/v1/auth/device",
        &[],
        Some(json!({"client_name": "cli", "scopes": ["read"]})),
    )
    .await;
    assert_eq!(device.status, StatusCode::OK, "{}", device.body);
    let user_code = normalize_user_code(device.body["user_code"].as_str().expect("user code"));
    let now = chrono::Utc::now().timestamp();
    let grant = DeviceGrant {
        scope: AuthScope::Read,
        permissions: AuthScope::Read.permissions(),
        boards: BoardAccess::All,
        expires_at: None,
        role_id: None,
        all: true,
        grants: Vec::new(),
        issuance: Issuance::default(),
    };
    assert!(
        owned
            .decide_device_auth(&user_code, Some(&grant), now)
            .expect("approve")
    );
    let invite = InviteRow {
        id: uuid::Uuid::new_v4().to_string(),
        created_by: bob.as_str().to_string(),
        created_at: now,
        expires_at: now + SECONDS_PER_DAY,
    };
    instance
        .db
        .create_invite(&hash_invite_token("bobs-invite"), &invite, now)
        .expect("invite");
    drop(owned);
    let (instance, during) = instance.dump_and_reopen();
    for table in OWNED_TABLES {
        assert_ne!(
            during.get(table),
            before.get(table),
            "{table} holds none of Bob's rows"
        );
    }

    let deleted = delete_account(&instance.app, &cookie, "bob").await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    assert!(
        deleted
            .cookie
            .as_deref()
            .is_some_and(|cookie| cookie.contains("Max-Age=0")),
        "the session cookie is cleared"
    );
    assert_eq!(
        whoami(&instance.app, &cookie).await.status,
        StatusCode::UNAUTHORIZED
    );
    let (_instance, after) = instance.dump_and_reopen();
    assert_eq!(
        after.keys().collect::<Vec<_>>(),
        before.keys().collect::<Vec<_>>()
    );
    for (table, rows) in &before {
        if table == "invites" {
            continue;
        }
        assert_eq!(after.get(table), Some(rows), "{table} changed");
    }
    assert_eq!(before["invites"].len(), 1, "the admin's invite");
    assert!(
        after["invites"].is_empty(),
        "Bob used the admin's invite and his own is gone"
    );
}

#[tokio::test]
async fn delete_account_should_require_handle() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    for wrong in ["", "admin", "bobby", "BOB"] {
        let refused = delete_account(app, &fx.member, wrong).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{wrong:?}");
    }
    let missing = call(
        app,
        "POST",
        "/api/v1/account/delete",
        &[("cookie", &fx.member)],
        Some(json!({})),
    )
    .await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);

    let token = mint_token(app, &fx.member).await;
    let bearer = format!("Bearer {token}");
    let refused = call(
        app,
        "POST",
        "/api/v1/account/delete",
        &[("authorization", &bearer)],
        Some(json!({"handle": "bob"})),
    )
    .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert_eq!(refused.body["code"], "session_required");
    assert_eq!(whoami(app, &fx.member).await.status, StatusCode::OK);
}

#[tokio::test]
async fn admin_delete_should_refuse_while_others_exist() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let refused = delete_account(app, &fx.admin, "admin").await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert!(
        refused
            .body
            .to_string()
            .contains("other accounts still exist"),
        "{}",
        refused.body
    );
    assert_eq!(whoami(app, &fx.admin).await.status, StatusCode::OK);

    assert_eq!(
        delete_account(app, &fx.member, "bob").await.status,
        StatusCode::OK
    );
    let alone = delete_account(app, &fx.admin, "admin").await;
    assert_eq!(alone.status, StatusCode::OK, "{}", alone.body);
    assert_eq!(fx.instance.db.user_count().expect("count"), 0);
}

#[tokio::test]
async fn member_settings_should_render_without_instance_panes() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let page = |cookie: &str| {
        let cookie = cookie.to_string();
        async move {
            let reply = call(app, "GET", "/settings", &[("cookie", &cookie)], None).await;
            assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
            reply.body.as_str().expect("html").to_string()
        }
    };
    let member = page(&fx.member).await;
    for pane in [
        "id=\"timer\"",
        "id=\"passkeys\"",
        "id=\"recovery\"",
        "id=\"delete-account\"",
    ] {
        assert!(member.contains(pane), "the member's settings lack {pane}");
    }
    for pane in ["id=\"backups\"", "href=\"/admin\""] {
        assert!(!member.contains(pane), "the member's settings show {pane}");
    }
    let admin = page(&fx.admin).await;
    for pane in ["id=\"backups\"", "href=\"/admin\"", "id=\"recovery\""] {
        assert!(admin.contains(pane), "the admin's settings lack {pane}");
    }
    for uri in ["/api/v1/backups", "/api/v1/admin/invites"] {
        let refused = call(app, "GET", uri, &[("cookie", &fx.member)], None).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{uri}");
    }
}

#[tokio::test]
async fn roles_section_should_be_hidden_from_a_member() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let page = |cookie: &str| {
        let cookie = cookie.to_string();
        async move {
            let reply = call(app, "GET", "/settings", &[("cookie", &cookie)], None).await;
            assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
            reply.body.as_str().expect("html").to_string()
        }
    };

    let member = page(&fx.member).await;
    let admin = page(&fx.admin).await;

    for marker in [
        "id=\"agent-roles\"",
        "href=\"#agent-roles\"",
        "roles-standard",
    ] {
        assert!(
            !member.contains(marker),
            "the member's settings show {marker}"
        );
        assert!(admin.contains(marker), "the admin's settings lack {marker}");
    }
}

#[tokio::test]
async fn migrated_owner_should_see_the_recovery_banner_until_it_creates_a_code() {
    let instance = Instance::new(None);
    let owner = instance.db.create_user("Chip").expect("owner");
    let cookie = format!(
        "session={}",
        instance.db.create_session(&owner, "").expect("session")
    );
    let shown = get(&instance.app, "/settings", &cookie).await;
    assert!(
        shown.body.to_string().contains("recovery-banner"),
        "{}",
        shown.body
    );
    let created = call(
        &instance.app,
        "POST",
        "/api/v1/account/recovery-code",
        &[("cookie", &cookie)],
        None,
    )
    .await;
    assert_eq!(created.status, StatusCode::OK, "{}", created.body);
    let code = recovery_code(&created);
    let hidden = get(&instance.app, "/settings", &cookie).await;
    assert!(!hidden.body.to_string().contains("recovery-banner"));
    let proven = start(
        &instance.app,
        "/api/v1/auth/recover",
        json!({"handle": "chip", "recovery_code": code}),
    )
    .await;
    assert_eq!(proven.status, StatusCode::OK, "{}", proven.body);
}

#[tokio::test]
async fn bootstrap_token_should_be_refused_in_multi_mode() {
    let fx = pair(Some(BOOTSTRAP)).await;
    let app = &fx.instance.app;
    let bearer = format!("Bearer {BOOTSTRAP}");
    for (method, uri, body) in [
        ("GET", "/api/v1/auth/whoami", None),
        ("POST", "/api/boards", Some(json!({"name": "Ops"}))),
    ] {
        let refused = call(app, method, uri, &[("authorization", &bearer)], body).await;
        assert_eq!(refused.status, StatusCode::UNAUTHORIZED, "{}", refused.body);
        assert_eq!(refused.body["code"], "token_invalid", "{}", refused.body);
    }
    let boards = fx
        .instance
        .db
        .owner_boards(&fx.instance.account("admin"))
        .expect("boards");
    assert!(boards.iter().all(|board| board.name != "Ops"));
}

/// Returns the ids of the unused invites the admin's `cookie` lists.
async fn invite_ids(app: &axum::Router, cookie: &str) -> Vec<String> {
    let listed = get(app, "/api/v1/admin/invites", cookie).await;
    listed
        .body
        .as_array()
        .expect("invite list")
        .iter()
        .map(|invite| invite["id"].as_str().expect("invite id").to_string())
        .collect()
}

/// Revokes invite `id` with the session `cookie`.
async fn revoke(app: &axum::Router, cookie: &str, id: &str) -> Reply {
    let uri = format!("/api/v1/admin/invites/{id}");
    call(app, "DELETE", &uri, &[("cookie", cookie)], None).await
}

#[tokio::test]
async fn invite_revoke_should_be_admin_only_and_stop_a_started_registration() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let token = mint_invite(app, &fx.admin).await;
    let ids = invite_ids(app, &fx.admin).await;
    assert_eq!(ids.len(), 1);
    assert_eq!(
        revoke(app, &fx.member, &ids[0]).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        revoke(app, &fx.admin, "no-such-invite").await.status,
        StatusCode::NOT_FOUND
    );

    let started = start(
        app,
        "/api/v1/auth/register",
        json!({"invite": token, "handle": "carol"}),
    )
    .await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.body);
    let revoked = revoke(app, &fx.admin, &ids[0]).await;
    assert_eq!(revoked.status, StatusCode::OK, "{}", revoked.body);
    assert_eq!(revoked.body["revoked"], ids[0].as_str());
    let finished = finish(
        app,
        "/api/v1/auth/register",
        &started,
        &mut SoftAuthenticator::new(35),
    )
    .await;
    assert_eq!(finished.status, StatusCode::GONE, "{}", finished.body);
    assert_eq!(finished.body["code"], "gone");
    assert!(
        fx.instance
            .db
            .account_by_handle("carol")
            .expect("read")
            .is_none()
    );
    assert!(invite_ids(app, &fx.admin).await.is_empty());
}

#[tokio::test]
async fn recovery_should_refuse_a_code_regenerated_after_it_started() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let started = start(
        app,
        "/api/v1/auth/recover",
        json!({"handle": "bob", "recovery_code": fx.member_code}),
    )
    .await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.body);
    let regenerated = call(
        app,
        "POST",
        "/api/v1/account/recovery-code",
        &[("cookie", &fx.member)],
        None,
    )
    .await;
    assert_eq!(regenerated.status, StatusCode::OK, "{}", regenerated.body);
    let finished = finish(
        app,
        "/api/v1/auth/recover",
        &started,
        &mut SoftAuthenticator::new(42),
    )
    .await;
    assert_eq!(
        finished.status,
        StatusCode::BAD_REQUEST,
        "{}",
        finished.body
    );
    assert_eq!(finished.body["code"], "invalid_recovery");
    let passkeys = get(app, "/api/v1/auth/passkeys", &fx.member).await;
    assert_eq!(
        passkeys.body.as_array().map(Vec::len),
        Some(1),
        "{}",
        passkeys.body
    );
}

#[tokio::test]
async fn regenerating_a_recovery_code_should_spend_the_old_one_and_need_the_session() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let regenerated = call(
        app,
        "POST",
        "/api/v1/account/recovery-code",
        &[("cookie", &fx.member)],
        None,
    )
    .await;
    assert_eq!(regenerated.status, StatusCode::OK, "{}", regenerated.body);
    let new_code = recovery_code(&regenerated);
    assert_ne!(new_code, fx.member_code);
    let old = start(
        app,
        "/api/v1/auth/recover",
        json!({"handle": "bob", "recovery_code": fx.member_code}),
    )
    .await;
    assert_eq!(old.status, StatusCode::BAD_REQUEST, "{}", old.body);
    assert_eq!(old.body["code"], "invalid_recovery");
    let new = start(
        app,
        "/api/v1/auth/recover",
        json!({"handle": "bob", "recovery_code": new_code}),
    )
    .await;
    assert_eq!(new.status, StatusCode::OK, "{}", new.body);

    let bearer = format!("Bearer {}", mint_token(app, &fx.member).await);
    let refused = call(
        app,
        "POST",
        "/api/v1/account/recovery-code",
        &[("authorization", &bearer)],
        None,
    )
    .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert_eq!(refused.body["code"], "session_required");
}

#[tokio::test]
async fn opted_in_token_should_still_get_session_required() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let body = json!({"name": "maker", "preset": "all", "issues_roots": true});
    let cookie = [("cookie", fx.member.as_str())];
    let made = call(app, "POST", "/api/v1/auth/tokens", &cookie, Some(body)).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert_eq!(made.body["issues_roots"], true);
    let bearer = format!("Bearer {}", made.body["raw_token"].as_str().expect("raw"));
    let headers = [("authorization", bearer.as_str())];
    let routes = [
        ("POST", "/api/v1/auth/passkeys/options"),
        ("POST", "/api/v1/auth/passkeys"),
        ("GET", "/api/v1/auth/passkeys"),
        ("DELETE", "/api/v1/auth/passkeys/none"),
        ("POST", "/api/v1/auth/reauth/options"),
        ("POST", "/api/v1/auth/reauth"),
        ("GET", "/api/v1/auth/sessions"),
        ("POST", "/api/v1/auth/sessions/sign-out-others"),
        ("DELETE", "/api/v1/auth/sessions/none"),
        ("POST", "/api/v1/account/recovery-code"),
        ("POST", "/api/v1/account/delete"),
        ("GET", "/api/v1/auth/tokens"),
        ("GET", "/api/v1/auth/tokens/none"),
        ("DELETE", "/api/v1/auth/tokens/none"),
        ("PATCH", "/api/v1/auth/tokens/none"),
        ("POST", "/api/v1/auth/tokens/inspect"),
        ("GET", "/device"),
    ];
    for (method, uri) in routes {
        let body = (method != "GET").then(|| json!({"handle": "bob"}));
        let refused = call(app, method, uri, &headers, body).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{method} {uri}");
        assert_eq!(refused.body["code"], "session_required", "{method} {uri}");
    }
    let form = [("host", "pomb.test"), ("authorization", bearer.as_str())];
    let lookup = call_form(app, "/device", &form, "user_code=ABCDEFGH").await;
    assert_eq!(lookup.status, StatusCode::FORBIDDEN, "{}", lookup.body);
    assert_eq!(lookup.body["code"], "session_required");
    assert_eq!(whoami(app, &fx.member).await.status, StatusCode::OK);
}

#[tokio::test]
async fn admin_alone_should_delete_its_account_and_reopen_setup() {
    let instance = Instance::new(None);
    let old_code = instance.code.clone();
    let setup = set_up_admin(&instance, &mut SoftAuthenticator::new(71)).await;
    assert_eq!(setup.status, StatusCode::OK, "{}", setup.body);
    let cookie = session_of(&setup);
    let deleted = delete_account(&instance.app, &cookie, "admin").await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    assert_eq!(instance.db.user_count().expect("count"), 0);
    assert_eq!(instance.db.passkey_count().expect("count"), 0);

    let page = call(&instance.app, "GET", "/setup", &[], None).await;
    assert_eq!(page.status, StatusCode::OK, "setup is open again");
    let stale = start(
        &instance.app,
        "/api/v1/auth/setup",
        json!({"username": "again", "code": old_code}),
    )
    .await;
    assert_eq!(stale.status, StatusCode::FORBIDDEN, "{}", stale.body);
}

#[tokio::test]
async fn single_mode_should_keep_the_multi_user_routes_closed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = Db::connect(dir.path().join("single.redb").to_str().expect("utf8")).expect("connect");
    let sign_in = passkey_mode();
    let code = sign_in
        .relying_party()
        .expect("relying party")
        .issue_setup_code();
    let app = router(with_limits(
        with_disk(AppState::new(db.clone(), None, sign_in), held_disk(&db)),
        unthrottled_limits(),
    ));
    let setup = enroll(
        &app,
        &mut SoftAuthenticator::new(61),
        "/api/v1/auth/setup",
        json!({"username": "Chip Senkbeil", "code": code}),
    )
    .await;
    assert_eq!(setup.status, StatusCode::OK, "{}", setup.body);
    assert_eq!(
        setup.body,
        json!({"redirect": "/"}),
        "single mode shows no recovery code"
    );
    let cookie = session_of(&setup);
    for (method, uri) in [
        ("GET", "/signup/anything"),
        ("GET", "/recover"),
        ("POST", "/api/v1/auth/register/options"),
        ("POST", "/api/v1/auth/register"),
        ("POST", "/api/v1/auth/recover/options"),
        ("POST", "/api/v1/auth/recover"),
        ("POST", "/api/v1/admin/invites"),
        ("DELETE", "/api/v1/admin/invites/anything"),
        ("GET", "/api/v1/admin/invites"),
        ("POST", "/api/v1/account/recovery-code"),
        ("POST", "/api/v1/account/delete"),
        ("GET", "/signup"),
        ("GET", "/pending"),
        ("GET", "/admin"),
        ("GET", "/api/v1/admin/accounts"),
        ("POST", "/api/v1/admin/accounts/anything/approve"),
        ("POST", "/api/v1/admin/accounts/anything/suspend"),
        ("POST", "/api/v1/admin/accounts/anything/unsuspend"),
        ("DELETE", "/api/v1/admin/accounts/anything"),
    ] {
        let body = (method == "POST").then(|| json!({"handle": "Chip Senkbeil"}));
        let reply = call(&app, method, uri, &[("cookie", &cookie)], body).await;
        assert_eq!(
            reply.status,
            StatusCode::NOT_FOUND,
            "{method} {uri}: {}",
            reply.body
        );
    }
    let login = call(&app, "GET", "/login", &[], None).await;
    assert!(!login.body.to_string().contains("/recover"));
    let settings = call(&app, "GET", "/settings", &[("cookie", &cookie)], None).await;
    let html = settings.body.as_str().expect("html");
    assert!(html.contains("id=\"backups\""));
    assert!(!html.contains("id=\"recovery\"") && !html.contains("id=\"invites\""));
}

/// Sets the instance's registration mode to `mode` with the default pending-account cap, with
/// the admin's session `cookie`.
async fn set_registration(app: &axum::Router, cookie: &str, mode: &str) -> Reply {
    set_admin_settings(app, cookie, mode, InstanceSettings::DEFAULT_PENDING_CAP).await
}

/// Sets the instance's registration mode and pending-account cap with the admin's session
/// `cookie`.
async fn set_admin_settings(app: &axum::Router, cookie: &str, mode: &str, cap: u32) -> Reply {
    call(
        app,
        "PUT",
        "/api/v1/admin/settings",
        &[("cookie", cookie)],
        Some(admin_settings(mode, cap)),
    )
    .await
}

/// Requests an account for `handle` without an invite, with `authenticator`.
async fn request_account(
    app: &axum::Router,
    handle: &str,
    authenticator: &mut SoftAuthenticator,
) -> Reply {
    enroll(
        app,
        authenticator,
        "/api/v1/auth/register",
        json!({"handle": handle}),
    )
    .await
}

/// Runs an admin action on account `id` with the session `cookie`.
async fn admin_action(app: &axum::Router, cookie: &str, id: &AccountId, action: &str) -> Reply {
    let uri = format!("/api/v1/admin/accounts/{}/{action}", id.as_str());
    call(app, "POST", &uri, &[("cookie", cookie)], None).await
}

/// A pair whose instance takes requests to join, plus `carol`, who requested one.
struct Requested {
    /// The admin, the member and their instance.
    fx: Pair,
    /// Carol's session cookie.
    carol: String,
    /// Carol's account.
    carol_id: AccountId,
}

/// Opens requests to join on a fresh pair and has `Carol` request an account.
async fn requested() -> Requested {
    let fx = pair(None).await;
    let opened = set_registration(&fx.instance.app, &fx.admin, "request").await;
    assert_eq!(opened.status, StatusCode::OK, "{}", opened.body);
    assert_eq!(
        opened.body,
        admin_settings("request", InstanceSettings::DEFAULT_PENDING_CAP)
    );
    let asked = request_account(&fx.instance.app, "Carol", &mut SoftAuthenticator::new(81)).await;
    assert_eq!(asked.status, StatusCode::OK, "{}", asked.body);
    assert!(!recovery_code(&asked).is_empty(), "{}", asked.body);
    Requested {
        carol: session_of(&asked),
        carol_id: fx.instance.account("carol"),
        fx,
    }
}

/// Returns the status `id` has in the store.
#[must_use]
fn status_of(instance: &Instance, id: &AccountId) -> AccountStatus {
    instance
        .db
        .user(id.as_str())
        .expect("read")
        .expect("account")
        .status
}

#[tokio::test]
async fn invite_mode_should_refuse_open_signup() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let page = call(app, "GET", "/signup", &[], None).await;
    assert_eq!(page.status, StatusCode::FORBIDDEN);
    assert!(
        page.body.to_string().contains("Registration is closed"),
        "{}",
        page.body
    );
    let refused = start(app, "/api/v1/auth/register", json!({"handle": "carol"})).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert_eq!(refused.code.as_deref(), Some("registration_closed"));

    assert_eq!(
        set_registration(app, &fx.admin, "request").await.status,
        StatusCode::OK
    );
    let started = start(app, "/api/v1/auth/register", json!({"handle": "carol"})).await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.body);
    assert_eq!(
        set_registration(app, &fx.admin, "invite").await.status,
        StatusCode::OK
    );
    let finished = finish(
        app,
        "/api/v1/auth/register",
        &started,
        &mut SoftAuthenticator::new(82),
    )
    .await;
    assert_eq!(finished.status, StatusCode::FORBIDDEN, "{}", finished.body);
    assert_eq!(finished.code.as_deref(), Some("registration_closed"));
    assert!(
        fx.instance
            .db
            .account_by_handle("carol")
            .expect("read")
            .is_none()
    );
}

#[tokio::test]
async fn request_mode_should_create_pending_accounts() {
    let Requested {
        fx,
        carol: _,
        carol_id,
    } = requested().await;
    let app = &fx.instance.app;
    let page = call(app, "GET", "/signup", &[], None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.to_string().contains("Request account"));
    assert_eq!(status_of(&fx.instance, &carol_id), AccountStatus::Pending);

    let token = mint_invite(app, &fx.admin).await;
    let joined = register(app, &token, "dave", &mut SoftAuthenticator::new(83)).await;
    assert_eq!(joined.status, StatusCode::OK, "{}", joined.body);
    let dave = fx.instance.account("dave");
    assert_eq!(
        status_of(&fx.instance, &dave),
        AccountStatus::Active,
        "an invite still makes an active account in request mode"
    );
    let refused = set_registration(app, &fx.admin, "open").await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
}

#[tokio::test]
async fn prune_should_keep_a_pending_account_without_boards() {
    let Requested { fx, carol_id, .. } = requested().await;
    let db = &fx.instance.db;
    assert!(db.owner_boards(&carol_id).expect("boards").is_empty());
    let erin = db.create_user("erin").expect("member");
    let board = db.create_board(&erin, "Idle").expect("board");
    let start = Utc::now().timestamp();
    set_board_last_used(db, &board, start - PRUNED_LONG_AGO_DAYS * SECONDS_PER_DAY);
    db.touch_account(&erin, start - PRUNED_LONG_AGO_DAYS * SECONDS_PER_DAY);

    let status = db
        .prune_unused_boards(start + SECONDS_PER_DAY)
        .expect("prune")
        .expect("ran");
    assert_eq!((status.boards_deleted, status.accounts_deleted), (1, 1));
    assert!(db.user(erin.as_str()).expect("read").is_none());
    assert_eq!(status_of(&fx.instance, &carol_id), AccountStatus::Pending);
}

#[tokio::test]
async fn prune_should_keep_an_account_that_only_joined_a_board() {
    let Requested { fx, .. } = requested().await;
    let db = &fx.instance.db;
    let keeper = db.create_user("keeper").expect("owner");
    let board = db.create_board(&keeper, "Shared").expect("board");
    let frank = db.create_user("frank").expect("member");
    db.set_board_member(&board, "frank", BoardRole::Viewer)
        .expect("join");
    let start = Utc::now().timestamp();
    db.touch_account(&frank, start - PRUNED_LONG_AGO_DAYS * SECONDS_PER_DAY);

    let status = db
        .prune_unused_boards(start + SECONDS_PER_DAY)
        .expect("prune")
        .expect("ran");
    assert_eq!(status.accounts_deleted, 0);
    assert!(db.user(frank.as_str()).expect("read").is_some());
}

#[tokio::test]
async fn pending_account_should_see_only_the_pending_page() {
    let Requested { fx, carol, .. } = requested().await;
    let app = &fx.instance.app;
    let boards = get(app, "/api/boards", &carol).await;
    assert_eq!(boards.status, StatusCode::FORBIDDEN, "{}", boards.body);
    assert_eq!(boards.code.as_deref(), Some("account_pending"));
    for page in ["/", "/settings", "/admin", "/device"] {
        let sent = get(app, page, &carol).await;
        assert_eq!(sent.status, StatusCode::SEE_OTHER, "{page}");
        assert_eq!(sent.location.as_deref(), Some("/pending"), "{page}");
    }
    let pending = get(app, "/pending", &carol).await;
    assert_eq!(pending.status, StatusCode::OK);
    assert!(pending.body.to_string().contains("admin will approve"));

    let minted = call(
        app,
        "POST",
        "/api/v1/auth/tokens",
        &[("cookie", &carol)],
        Some(json!({"name": "agent", "scopes": ["read"]})),
    )
    .await;
    assert_eq!(minted.status, StatusCode::FORBIDDEN);
    assert_eq!(minted.code.as_deref(), Some("account_pending"));
    let carol_id = fx.instance.account("carol");
    let (record, _) = new_api_token_record(&carol_id, "agent", AuthScope::Read, None);
    assert!(
        fx.instance.db.create_api_token(&record).is_err(),
        "a pending account's tokens can't be minted at all"
    );

    let out = call(app, "POST", "/logout", &[("cookie", &carol)], None).await;
    assert_eq!(out.status, StatusCode::SEE_OTHER);
    assert_eq!(
        get(app, "/pending", &carol).await.status,
        StatusCode::SEE_OTHER
    );
}

#[tokio::test]
async fn starter_board_should_ignore_the_tasks_per_board_quota() {
    let instance = Instance::new(None);
    let setup = set_up_admin(&instance, &mut SoftAuthenticator::new(31)).await;
    assert_eq!(setup.status, StatusCode::OK, "{}", setup.body);
    let admin = session_of(&setup);
    let mut body = admin_settings("request", InstanceSettings::DEFAULT_PENDING_CAP);
    body["quotas"]["tasks_per_board"] = json!(Quotas::MIN);
    let saved = call(
        &instance.app,
        "PUT",
        "/api/v1/admin/settings",
        &[("cookie", &admin)],
        Some(body),
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);

    let token = mint_invite(&instance.app, &admin).await;
    let joined = register(
        &instance.app,
        &token,
        "Bob",
        &mut SoftAuthenticator::new(32),
    )
    .await;
    assert_eq!(joined.status, StatusCode::OK, "{}", joined.body);
    let asked = request_account(&instance.app, "Carol", &mut SoftAuthenticator::new(33)).await;
    assert_eq!(asked.status, StatusCode::OK, "{}", asked.body);
    let carol = instance.account("carol");
    let approved = admin_action(&instance.app, &admin, &carol, "approve").await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);

    for account in [instance.account("bob"), carol] {
        let boards = instance.db.owner_boards(&account).expect("boards");
        assert_eq!(boards.len(), 1);
        let tasks = instance.db.board_tasks(&boards[0].id).expect("tasks");
        assert!(tasks.len() > Quotas::MIN as usize, "{}", tasks.len());
    }
}

#[tokio::test]
async fn approve_should_activate() {
    let Requested {
        fx,
        carol,
        carol_id,
    } = requested().await;
    let app = &fx.instance.app;
    let boards = |db: &Db| db.account(&carol_id).list_boards().expect("boards").len();
    assert_eq!(boards(&fx.instance.db), 0, "a request owns no board");
    let approved = admin_action(app, &fx.admin, &carol_id, "approve").await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);
    assert_eq!(approved.body["status"], "active");
    assert_eq!(status_of(&fx.instance, &carol_id), AccountStatus::Active);
    assert_eq!(
        boards(&fx.instance.db),
        1,
        "approval builds the starter board"
    );
    assert_eq!(approved.body["board_count"], 1);
    assert_eq!(get(app, "/api/boards", &carol).await.status, StatusCode::OK);
    let home = get(app, "/pending", &carol).await;
    assert_eq!(home.location.as_deref(), Some("/"));
    let again = admin_action(app, &fx.admin, &carol_id, "approve").await;
    assert_eq!(again.status, StatusCode::CONFLICT, "{}", again.body);
}

#[tokio::test]
async fn suspend_should_revoke_sessions_and_tokens() {
    let mut fx = pair(None).await;
    let app = fx.instance.app.clone();
    let bob = fx.instance.account("bob");
    let bearer = format!("Bearer {}", mint_token(&app, &fx.member).await);
    let boards = fx.instance.db.account(&bob).list_boards().expect("boards");
    assert!(!boards.is_empty());
    let feed = call(
        &app,
        "POST",
        &format!("/api/boards/{}/calendar-feeds", boards[0].id),
        &[("cookie", &fx.member)],
        Some(serde_json::json!({"label": "Feed"})),
    )
    .await;
    assert_eq!(feed.status, StatusCode::OK, "{}", feed.body);
    let feed = feed.body["path"].as_str().expect("feed path").to_string();
    assert_eq!(
        call(&app, "GET", &feed, &[], None).await.status,
        StatusCode::OK
    );

    let suspended = admin_action(&app, &fx.admin, &bob, "suspend").await;
    assert_eq!(suspended.status, StatusCode::OK, "{}", suspended.body);
    assert_eq!(suspended.body["status"], "suspended");
    let old_session = whoami(&app, &fx.member).await;
    assert_eq!(old_session.status, StatusCode::UNAUTHORIZED);
    let old_token = call(
        &app,
        "GET",
        "/api/boards",
        &[("authorization", &bearer)],
        None,
    )
    .await;
    assert_eq!(
        old_token.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        old_token.body
    );
    assert_eq!(old_token.body["code"], "account_suspended");
    assert!(
        list_api_tokens(&fx.instance.db)
            .expect("tokens")
            .iter()
            .all(|token| token.account_id != bob.as_str()),
        "the token is no longer live while the account is suspended"
    );
    let signed = sign_in(&app, &mut fx.member_key, &[]).await;
    assert_eq!(signed.status, StatusCode::UNAUTHORIZED, "{}", signed.body);
    assert_eq!(signed.code.as_deref(), Some("account_suspended"));
    assert!(signed.cookie.is_none());
    let recovering = start(
        &app,
        "/api/v1/auth/recover",
        json!({"handle": "bob", "recovery_code": fx.member_code}),
    )
    .await;
    assert_eq!(recovering.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        fx.instance
            .db
            .account(&bob)
            .list_boards()
            .expect("boards")
            .len(),
        boards.len(),
        "a suspended account keeps its data"
    );
    assert_eq!(
        call(&app, "GET", &feed, &[], None).await.status,
        StatusCode::NOT_FOUND,
        "a suspended account's calendar feed is gone"
    );

    let deleted = call(
        &app,
        "DELETE",
        &format!("/api/v1/admin/accounts/{}", bob.as_str()),
        &[("cookie", &fx.admin)],
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    let gone = call(
        &app,
        "GET",
        "/api/boards",
        &[("authorization", &bearer)],
        None,
    )
    .await;
    assert_eq!(gone.body["code"], "token_invalid", "{}", gone.body);
    assert!(fx.instance.db.user(bob.as_str()).expect("read").is_none());
}

#[tokio::test]
async fn unsuspend_should_allow_sign_in_and_make_the_same_token_work_again() {
    let mut fx = pair(None).await;
    let app = fx.instance.app.clone();
    let bob = fx.instance.account("bob");
    let bearer = format!("Bearer {}", mint_token(&app, &fx.member).await);
    let auth = [("authorization", bearer.as_str())];
    let before = call(&app, "GET", "/api/boards", &auth, None).await;
    assert_eq!(before.status, StatusCode::OK, "{}", before.body);
    assert_eq!(
        admin_action(&app, &fx.admin, &bob, "suspend").await.status,
        StatusCode::OK
    );
    let held = call(&app, "GET", "/api/boards", &auth, None).await;
    assert_eq!(held.status, StatusCode::UNAUTHORIZED, "{}", held.body);
    assert_eq!(held.body["code"], "account_suspended");
    let lifted = admin_action(&app, &fx.admin, &bob, "unsuspend").await;
    assert_eq!(lifted.status, StatusCode::OK, "{}", lifted.body);
    assert_eq!(lifted.body["status"], "active");
    let signed = sign_in(&app, &mut fx.member_key, &[]).await;
    assert_eq!(signed.status, StatusCode::OK, "{}", signed.body);
    assert_eq!(
        whoami(&app, &session_of(&signed)).await.status,
        StatusCode::OK
    );
    let same_token = call(&app, "GET", "/api/boards", &auth, None).await;
    assert_eq!(
        same_token.status,
        StatusCode::OK,
        "the token works again after the suspension: {}",
        same_token.body
    );
    let again = admin_action(&app, &fx.admin, &bob, "unsuspend").await;
    assert_eq!(again.status, StatusCode::CONFLICT, "{}", again.body);
}

/// Issues a child, named `child`, of the member's admin token and returns its raw token.
fn member_child(fx: &Pair, bob: &AccountId) -> String {
    let account = fx.instance.db.account(bob);
    let parent = account
        .list_api_tokens()
        .expect("tokens")
        .into_iter()
        .find(|token| token.name == "agent")
        .expect("parent");
    let grant = TokenGrant {
        scope: AuthScope::Work,
        permissions: parent.permissions.clone(),
        boards: parent.boards.clone(),
        child_lifetime_hours: parent.child_lifetime_hours,
        preset: None,
        all: false,
        issues_roots: false,
    };
    let parent = ParentToken {
        id: parent.id,
        name: parent.name,
    };
    let (_, raw) = account
        .create_child_api_token(&parent, "child", grant, Hours::DEFAULT)
        .expect("child")
        .expect("child stored");
    raw
}

#[tokio::test]
async fn suspending_an_account_should_refuse_its_child_tokens() {
    let fx = pair(None).await;
    let app = fx.instance.app.clone();
    let bob = fx.instance.account("bob");
    mint_token(&app, &fx.member).await;
    let child = format!("Bearer {}", member_child(&fx, &bob));
    let auth = [("authorization", child.as_str())];
    let before = call(&app, "GET", "/api/boards", &auth, None).await;
    assert_eq!(before.status, StatusCode::OK, "{}", before.body);
    let suspended = admin_action(&app, &fx.admin, &bob, "suspend").await;
    assert_eq!(suspended.status, StatusCode::OK, "{}", suspended.body);
    let held = call(&app, "GET", "/api/boards", &auth, None).await;
    assert_eq!(held.status, StatusCode::UNAUTHORIZED, "{}", held.body);
    assert_eq!(held.body["code"], "account_suspended", "{}", held.body);
}

#[tokio::test]
async fn unsuspending_an_account_should_restore_its_child_token() {
    let fx = pair(None).await;
    let app = fx.instance.app.clone();
    let bob = fx.instance.account("bob");
    mint_token(&app, &fx.member).await;
    let child = format!("Bearer {}", member_child(&fx, &bob));
    let auth = [("authorization", child.as_str())];
    let suspended = admin_action(&app, &fx.admin, &bob, "suspend").await;
    assert_eq!(suspended.status, StatusCode::OK, "{}", suspended.body);
    let lifted = admin_action(&app, &fx.admin, &bob, "unsuspend").await;
    assert_eq!(lifted.status, StatusCode::OK, "{}", lifted.body);
    let restored = call(&app, "GET", "/api/boards", &auth, None).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
}

#[tokio::test]
async fn pending_should_expire_after_30_days() {
    let Requested {
        fx,
        carol,
        carol_id,
    } = requested().await;
    let db = &fx.instance.db;
    let requested_at = db
        .user(carol_id.as_str())
        .expect("read")
        .expect("carol")
        .created_at;
    let deadline = requested_at + Db::PENDING_REQUEST_DAYS * SECONDS_PER_DAY;
    assert_eq!(Db::PENDING_REQUEST_DAYS, 30);
    let expire = |at: i64| {
        let mut handles = Vec::new();
        db.expire_pending_requests(at, |handle| handles.push(handle.to_string()))
            .expect("expire");
        handles
    };
    assert!(expire(deadline - 1).is_empty());
    assert!(db.user(carol_id.as_str()).expect("read").is_some());
    assert_eq!(expire(deadline), vec!["carol".to_string()]);
    assert!(db.user(carol_id.as_str()).expect("read").is_none());
    assert!(
        db.account(&carol_id)
            .list_boards()
            .expect("boards")
            .is_empty()
    );
    assert!(!db.handle_taken("carol").expect("read"));
    assert_eq!(
        get(&fx.instance.app, "/pending", &carol)
            .await
            .location
            .as_deref(),
        Some("/login")
    );
    let bob = fx.instance.account("bob");
    assert_eq!(status_of(&fx.instance, &bob), AccountStatus::Active);
}

#[tokio::test]
async fn admin_routes_should_refuse_members() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let admin = fx.instance.account("admin");
    let member_bearer = format!("Bearer {}", mint_token(app, &fx.member).await);
    let admin_bearer = format!("Bearer {}", mint_token(app, &fx.admin).await);
    let mut covered = 0;
    for (method, path, class, _) in ROUTE_ACCESS {
        if *class != RouteClass::Admin {
            continue;
        }
        let uri = path.replace(":id", admin.as_str());
        let body = (*method != Method::GET && *method != Method::DELETE).then(|| json!({}));
        for (who, header) in [
            ("member session", ("cookie", fx.member.as_str())),
            ("member token", ("authorization", member_bearer.as_str())),
        ] {
            let refused = call(app, method.as_str(), &uri, &[header], body.clone()).await;
            assert_eq!(
                (refused.status, refused.code.as_deref()),
                (StatusCode::FORBIDDEN, Some("forbidden")),
                "{method} {path} as the {who}: {}",
                refused.body
            );
        }
        let token = call(
            app,
            method.as_str(),
            &uri,
            &[("authorization", &admin_bearer)],
            body,
        )
        .await;
        assert_eq!(
            (token.status, token.code.as_deref()),
            (StatusCode::FORBIDDEN, Some("session_required")),
            "{method} {path} with the admin's token: {}",
            token.body
        );
        covered += 1;
    }
    assert!(
        covered >= MIN_ADMIN_ROUTES,
        "covered only {covered} admin routes"
    );
}

#[tokio::test]
async fn admin_view_should_hold_no_board_content() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let bob = fx.instance.account("bob");
    let made = call(
        app,
        "POST",
        "/api/boards",
        &[("cookie", &fx.member)],
        Some(json!({"name": "Bob's secret plans"})),
    )
    .await;
    assert!(made.status.is_success(), "{}", made.body);
    let listed = get(app, "/api/v1/admin/accounts", &fx.admin).await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    let accounts = listed.body.as_array().expect("account list");
    assert_eq!(accounts.len(), 2);
    for account in accounts {
        let mut fields: Vec<&str> = account
            .as_object()
            .expect("account object")
            .keys()
            .map(String::as_str)
            .collect();
        fields.sort_unstable();
        assert_eq!(
            fields,
            [
                "board_count",
                "created_at",
                "handle",
                "id",
                "last_seen_at",
                "role",
                "status",
                "stored_bytes"
            ]
        );
    }
    let entry = accounts
        .iter()
        .find(|account| account["id"] == bob.as_str())
        .expect("bob");
    assert_eq!(entry["handle"], "bob");
    assert_eq!(entry["role"], "member");
    assert_eq!(entry["status"], "active");
    assert_eq!(entry["board_count"], 2);
    assert!(entry["last_seen_at"].is_i64(), "{entry}");
    let page = get(app, "/admin", &fx.admin).await;
    assert_eq!(page.status, StatusCode::OK);
    for text in [listed.body.to_string(), page.body.to_string()] {
        assert!(!text.contains("secret plans"), "{text}");
        assert!(!text.contains(made.body["id"].as_str().expect("board id")));
    }
}

#[tokio::test]
async fn admin_page_should_carry_the_dark_class_when_dark_is_on() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let dark = r#"<body class="dark">"#;
    let light = get(app, "/admin", &fx.admin).await;
    assert_eq!(light.status, StatusCode::OK, "{}", light.body);
    assert!(!light.body.as_str().expect("html").contains(dark));
    let saved = call(
        app,
        "PUT",
        "/api/settings",
        &[("cookie", &fx.admin)],
        Some(json!({ "dark": true })),
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    let page = get(app, "/admin", &fx.admin).await;
    assert!(page.body.as_str().expect("html").contains(dark));
}

#[tokio::test]
async fn admin_should_not_suspend_or_delete_itself() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let admin = fx.instance.account("admin");
    let suspended = admin_action(app, &fx.admin, &admin, "suspend").await;
    assert_eq!(
        suspended.status,
        StatusCode::FORBIDDEN,
        "{}",
        suspended.body
    );
    let deleted = call(
        app,
        "DELETE",
        &format!("/api/v1/admin/accounts/{}", admin.as_str()),
        &[("cookie", &fx.admin)],
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::FORBIDDEN, "{}", deleted.body);
    assert_eq!(status_of(&fx.instance, &admin), AccountStatus::Active);
    assert_eq!(whoami(app, &fx.admin).await.status, StatusCode::OK);
    let unknown = admin_action(app, &fx.admin, &AccountId::new("nobody"), "approve").await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn pending_cap_should_refuse_registration() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let opened = set_admin_settings(app, &fx.admin, "request", 2).await;
    assert_eq!(opened.status, StatusCode::OK, "{}", opened.body);
    for cap in [0, InstanceSettings::MAX_PENDING_CAP + 1] {
        let refused = set_admin_settings(app, &fx.admin, "request", cap).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "cap {cap}");
    }

    let mut started = Vec::new();
    for (n, handle) in ["carol", "dave", "erin"].into_iter().enumerate() {
        let reply = start(app, "/api/v1/auth/register", json!({"handle": handle})).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        started.push((reply, SoftAuthenticator::new(90 + n as u8)));
    }
    let [mut a, mut b, mut c]: [(Reply, SoftAuthenticator); 3] = started
        .try_into()
        .unwrap_or_else(|_| panic!("three started"));
    let route = "/api/v1/auth/register";
    let (a, b, c) = tokio::join!(
        finish(app, route, &a.0, &mut a.1),
        finish(app, route, &b.0, &mut b.1),
        finish(app, route, &c.0, &mut c.1),
    );
    let replies = [a, b, c];
    let mut statuses: Vec<StatusCode> = replies.iter().map(|reply| reply.status).collect();
    statuses.sort_unstable();
    assert_eq!(
        statuses,
        [
            StatusCode::OK,
            StatusCode::OK,
            StatusCode::TOO_MANY_REQUESTS
        ],
        "racing requests past the cap"
    );
    let full = replies
        .iter()
        .find(|reply| reply.status == StatusCode::TOO_MANY_REQUESTS)
        .expect("refused");
    assert_eq!(full.code.as_deref(), Some("pending_full"));

    let token = mint_invite(app, &fx.admin).await;
    let invited = register(app, &token, "frank", &mut SoftAuthenticator::new(95)).await;
    assert_eq!(
        invited.status,
        StatusCode::OK,
        "an invite ignores the cap: {}",
        invited.body
    );
}

#[tokio::test]
async fn register_options_should_answer_429_before_the_prompt_when_the_queue_is_full() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let opened = set_admin_settings(app, &fx.admin, "request", 1).await;
    assert_eq!(opened.status, StatusCode::OK, "{}", opened.body);
    let room = start(app, "/api/v1/auth/register", json!({"handle": "carol"})).await;
    assert_eq!(room.status, StatusCode::OK, "{}", room.body);
    let asked = request_account(app, "Dave", &mut SoftAuthenticator::new(82)).await;
    assert_eq!(asked.status, StatusCode::OK, "{}", asked.body);

    let full = start(app, "/api/v1/auth/register", json!({"handle": "erin"})).await;
    assert_eq!(full.status, StatusCode::TOO_MANY_REQUESTS, "{}", full.body);
    assert_eq!(full.code.as_deref(), Some("pending_full"));
    assert!(full.body.get("options").is_none(), "{}", full.body);

    let token = mint_invite(app, &fx.admin).await;
    let invited = start(
        app,
        "/api/v1/auth/register",
        json!({"invite": token, "handle": "frank"}),
    )
    .await;
    assert_eq!(
        invited.status,
        StatusCode::OK,
        "an invite ignores the cap: {}",
        invited.body
    );
}

#[tokio::test]
async fn register_should_refuse_a_credential_until_its_account_is_deleted() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let token = mint_invite(app, &fx.admin).await;
    let copy = register(app, &token, "carol", &mut SoftAuthenticator::new(22)).await;
    assert_eq!(copy.status, StatusCode::CONFLICT, "{}", copy.body);

    let bob = fx.instance.account("bob");
    let deleted = call(
        app,
        "DELETE",
        &format!("/api/v1/admin/accounts/{}", bob.as_str()),
        &[("cookie", &fx.admin)],
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    let token = mint_invite(app, &fx.admin).await;
    let reused = register(app, &token, "carol", &mut SoftAuthenticator::new(22)).await;
    assert_eq!(reused.status, StatusCode::OK, "{}", reused.body);
}

#[tokio::test]
async fn upgrade_from_version_19_should_build_the_credential_token_and_session_indexes() {
    let fx = pair(None).await;
    let Pair {
        instance,
        admin,
        member,
        ..
    } = fx;
    mint_token(&instance.app, &member).await;
    let instance = instance.downgrade_to_version_19_and_reopen();
    let app = &instance.app;

    let token = mint_invite(app, &admin).await;
    let copy = register(app, &token, "carol", &mut SoftAuthenticator::new(22)).await;
    assert_eq!(copy.status, StatusCode::CONFLICT, "{}", copy.body);

    let bob = instance.account("bob");
    let deleted = call(
        app,
        "DELETE",
        &format!("/api/v1/admin/accounts/{}", bob.as_str()),
        &[("cookie", &admin)],
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    let (_instance, after) = instance.dump_and_reopen();
    assert!(after["api_tokens"].is_empty(), "Bob's token is deleted");
    assert_eq!(after["sessions"].len(), 1, "only the admin's session stays");
    assert_eq!(after["passkeys"].len(), 1, "only the admin's passkey stays");
    assert_eq!(after["passkeys_by_credential"].len(), 1);
    assert!(after["tokens_by_account"].is_empty());
}

#[tokio::test]
async fn unsuspend_should_keep_the_calendar_feed_working() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let bob = fx.instance.account("bob");
    let board = fx.instance.db.account(&bob).list_boards().expect("boards")[0]
        .id
        .clone();
    let feed = call(
        app,
        "POST",
        &format!("/api/boards/{board}/calendar-feeds"),
        &[("cookie", &fx.member)],
        Some(serde_json::json!({"label": "Feed"})),
    )
    .await;
    assert_eq!(feed.status, StatusCode::OK, "{}", feed.body);
    let feed = feed.body["path"].as_str().expect("feed path").to_string();
    let status = || async { call(app, "GET", &feed, &[], None).await.status };
    assert_eq!(status().await, StatusCode::OK);

    let suspended = admin_action(app, &fx.admin, &bob, "suspend").await;
    assert_eq!(suspended.status, StatusCode::OK, "{}", suspended.body);
    assert_eq!(
        status().await,
        StatusCode::NOT_FOUND,
        "hidden while suspended"
    );

    let lifted = admin_action(app, &fx.admin, &bob, "unsuspend").await;
    assert_eq!(lifted.status, StatusCode::OK, "{}", lifted.body);
    assert_eq!(status().await, StatusCode::OK, "the same URL works again");
}

#[tokio::test]
async fn device_poll_should_deny_a_suspended_approver() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let bob = fx.instance.account("bob");
    let device = call(
        app,
        "POST",
        "/api/v1/auth/device",
        &[],
        Some(json!({"client_name": "cli", "scopes": ["read"]})),
    )
    .await;
    assert_eq!(device.status, StatusCode::OK, "{}", device.body);
    let user_code = normalize_user_code(device.body["user_code"].as_str().expect("user code"));
    let grant = DeviceGrant {
        scope: AuthScope::Read,
        permissions: AuthScope::Read.permissions(),
        boards: BoardAccess::All,
        expires_at: None,
        role_id: None,
        all: true,
        grants: Vec::new(),
        issuance: Issuance::default(),
    };
    let now = chrono::Utc::now().timestamp();
    assert!(
        fx.instance
            .db
            .account(&bob)
            .decide_device_auth(&user_code, Some(&grant), now)
            .expect("approve")
    );
    for action in [AccountAction::Suspend, AccountAction::Unsuspend] {
        assert!(matches!(
            fx.instance
                .db
                .apply_account_action(bob.as_str(), action)
                .expect("status change"),
            AdminActionOutcome::Done(_)
        ));
    }
    let poll = call(
        app,
        "POST",
        "/api/v1/auth/device/token",
        &[],
        Some(json!({"device_code": device.body["device_code"]})),
    )
    .await;
    assert_eq!(poll.status, StatusCode::FORBIDDEN, "{}", poll.body);
    assert_eq!(poll.code.as_deref(), Some("access_denied"));
    assert!(
        list_api_tokens(&fx.instance.db)
            .expect("tokens")
            .iter()
            .all(|token| token.account_id != bob.as_str())
    );
}

#[tokio::test]
async fn recovery_should_refuse_an_account_suspended_after_it_started() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let bob = fx.instance.account("bob");
    let started = start(
        app,
        "/api/v1/auth/recover",
        json!({"handle": "bob", "recovery_code": fx.member_code}),
    )
    .await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.body);
    let code_before = fx
        .instance
        .db
        .recovery_code(&bob)
        .expect("read")
        .expect("code")
        .hash;
    let passkeys_before = fx.instance.db.passkey_count().expect("count");
    assert_eq!(
        admin_action(app, &fx.admin, &bob, "suspend").await.status,
        StatusCode::OK
    );
    let finished = finish(
        app,
        "/api/v1/auth/recover",
        &started,
        &mut SoftAuthenticator::new(96),
    )
    .await;
    assert_eq!(
        finished.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        finished.body
    );
    assert_eq!(finished.code.as_deref(), Some("account_suspended"));
    assert!(finished.cookie.is_none());
    assert_eq!(
        fx.instance.db.passkey_count().expect("count"),
        passkeys_before
    );
    assert_eq!(
        fx.instance
            .db
            .recovery_code(&bob)
            .expect("read")
            .expect("code")
            .hash,
        code_before
    );
}

#[test]
fn docs_should_name_the_pending_request_lifetime() {
    let days = format!("{} days", Db::PENDING_REQUEST_DAYS);
    let readme = include_str!("../../README.md").replace('\n', " ");
    assert!(readme.contains(&days), "the README names {days}");
    assert!(
        ACCOUNTS_DOC.replace('\n', " ").contains(&days),
        "the Accounts prose names {days}"
    );
    let cap = format!("{} by default", InstanceSettings::DEFAULT_PENDING_CAP);
    assert!(readme.contains(&cap), "the README names {cap}");
    let cap = format!("{} unless set", InstanceSettings::DEFAULT_PENDING_CAP);
    assert!(
        ACCOUNTS_DOC.replace('\n', " ").contains(&cap),
        "the Accounts prose names {cap}"
    );
}

#[tokio::test]
async fn member_token_time_should_store_the_member_handle() {
    let instance = Instance::new(None);
    let setup = set_up_admin(&instance, &mut SoftAuthenticator::new(61)).await;
    let admin = session_of(&setup);
    let admin_ids = seed(
        &instance.db,
        &instance.account("admin"),
        "Admin",
        String::new(),
        String::new(),
    );
    let invite = mint_invite(&instance.app, &admin).await;
    let joined = register(
        &instance.app,
        &invite,
        "bob",
        &mut SoftAuthenticator::new(62),
    )
    .await;
    assert_eq!(joined.status, StatusCode::OK, "{}", joined.body);
    let bob = instance.account("bob");
    let ids = seed(&instance.db, &bob, "Bob", String::new(), String::new());
    let token = mint_token(&instance.app, &session_of(&joined)).await;
    let bearer = format!("Bearer {token}");
    let auth = [("authorization", bearer.as_str())];

    let logged = call(
        &instance.app,
        "POST",
        &format!("/api/tasks/{}/time", ids.task),
        &auth,
        Some(json!({"minutes": 10})),
    )
    .await;
    assert_eq!(logged.status, StatusCode::OK, "{}", logged.body);
    let manual = call(
        &instance.app,
        "POST",
        "/api/time/manual",
        &auth,
        Some(json!({
            "task_id": ids.task,
            "date": "2026-01-02",
            "from": "10:00",
            "to": "10:30"
        })),
    )
    .await;
    assert_eq!(manual.status, StatusCode::OK, "{}", manual.body);
    let timer = ActiveTimer {
        task_id: Some(ids.task.clone()),
        mode: TimerMode::Stopwatch,
        started_at: Utc::now().timestamp() - 90,
        duration_secs: None,
    };
    let owned = instance.db.account(&bob);
    owned.set_active_timer(&timer).expect("timer");
    let stopped = call(
        &instance.app,
        "POST",
        "/api/timer/stop",
        &auth,
        Some(json!({})),
    )
    .await;
    assert_eq!(stopped.status, StatusCode::OK, "{}", stopped.body);

    let entries: Vec<_> = owned
        .list_entries(&ids.task)
        .expect("entries")
        .into_iter()
        .filter(|entry| entry.note != "secret note")
        .collect();
    assert_eq!(entries.len(), 3, "{entries:?}");
    assert!(
        entries.iter().all(|entry| entry.created_by == "bob"),
        "{entries:?}"
    );
    let admin_entries = instance
        .db
        .account(&instance.account("admin"))
        .list_entries(&admin_ids.task)
        .expect("entries");
    assert!(
        admin_entries
            .iter()
            .all(|entry| entry.created_by.is_empty()),
        "{admin_entries:?}"
    );
}

#[tokio::test]
async fn bearer_token_should_not_replace_recovery_code_or_delete_account() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let bearer = format!("Bearer {}", mint_token(app, &fx.member).await);
    for (uri, body) in [
        ("/api/v1/account/recovery-code", None),
        ("/api/v1/account/delete", Some(json!({"handle": "bob"}))),
    ] {
        let refused = call(app, "POST", uri, &[("authorization", &bearer)], body).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{uri}");
        assert_eq!(refused.body["code"], "session_required", "{uri}");
    }
    assert_eq!(whoami(app, &fx.member).await.status, StatusCode::OK);
}

/// Mints a token of the named `preset` in the browser session `cookie` and returns its secret.
async fn mint_preset_token(app: &axum::Router, cookie: &str, preset: &str) -> String {
    let minted = call(
        app,
        "POST",
        "/api/v1/auth/tokens",
        &[("cookie", cookie)],
        Some(json!({"name": preset, "preset": preset})),
    )
    .await;
    assert_eq!(minted.status, StatusCode::OK, "{}", minted.body);
    minted.body["raw_token"]
        .as_str()
        .expect("raw token")
        .to_string()
}

/// Mints a child of the root token `parent` that holds the settings permissions and returns its
/// secret.
async fn mint_settings_child(app: &axum::Router, parent: &str) -> String {
    let bearer = format!("Bearer {parent}");
    let minted = call(
        app,
        "POST",
        "/api/v1/auth/tokens/children",
        &[("authorization", &bearer)],
        Some(json!({"name": "kid", "permissions": ["settings.read", "settings.write"]})),
    )
    .await;
    assert_eq!(minted.status, StatusCode::OK, "{}", minted.body);
    minted.body["raw_token"]
        .as_str()
        .expect("raw token")
        .to_string()
}

#[tokio::test]
async fn admin_preset_token_should_list_and_create_invites() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let bearer = format!(
        "Bearer {}",
        mint_preset_token(app, &fx.admin, "admin").await
    );
    let headers = [("authorization", bearer.as_str())];
    let created = call(
        app,
        "POST",
        "/api/v1/admin/invites",
        &headers,
        Some(json!({})),
    )
    .await;
    assert_eq!(created.status, StatusCode::OK, "{}", created.body);
    let id = created.body["invite"]["id"].as_str().expect("invite id");
    let url = created.body["url"].as_str().expect("invite url");
    assert!(url.contains("/signup/"), "{url}");
    let listed = call(app, "GET", "/api/v1/admin/invites", &headers, None).await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    let ids: Vec<&str> = listed
        .body
        .as_array()
        .expect("invite list")
        .iter()
        .filter_map(|invite| invite["id"].as_str())
        .collect();
    assert!(ids.contains(&id), "{ids:?} lacks {id}");
}

#[tokio::test]
async fn admin_preset_token_should_list_and_approve_pending_accounts() {
    let Requested {
        fx,
        carol,
        carol_id,
    } = requested().await;
    let app = &fx.instance.app;
    let bearer = format!(
        "Bearer {}",
        mint_preset_token(app, &fx.admin, "admin").await
    );
    let headers = [("authorization", bearer.as_str())];
    let listed = call(app, "GET", "/api/v1/admin/accounts", &headers, None).await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    let pending = listed
        .body
        .as_array()
        .expect("account list")
        .iter()
        .find(|account| account["id"] == carol_id.as_str())
        .expect("carol is listed");
    assert_eq!(pending["status"], "pending");
    let uri = format!("/api/v1/admin/accounts/{}/approve", carol_id.as_str());
    let approved = call(app, "POST", &uri, &headers, None).await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);
    assert_eq!(approved.body["status"], "active");
    assert_eq!(status_of(&fx.instance, &carol_id), AccountStatus::Active);
    assert_eq!(get(app, "/api/boards", &carol).await.status, StatusCode::OK);
}

#[tokio::test]
async fn admin_preset_token_should_be_refused_the_browser_only_admin_routes() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let bob = fx.instance.account("bob");
    let bearer = format!(
        "Bearer {}",
        mint_preset_token(app, &fx.admin, "admin").await
    );
    let headers = [("authorization", bearer.as_str())];
    let account = format!("/api/v1/admin/accounts/{}", bob.as_str());
    let settings = admin_settings("request", InstanceSettings::DEFAULT_PENDING_CAP);
    for (method, uri, body) in [
        ("POST", format!("{account}/suspend"), None),
        ("POST", format!("{account}/unsuspend"), None),
        ("DELETE", account.clone(), None),
        ("PUT", "/api/v1/admin/settings".to_string(), Some(settings)),
        ("DELETE", "/api/v1/admin/invites/anything".to_string(), None),
    ] {
        let refused = call(app, method, &uri, &headers, body).await;
        assert_eq!(
            (refused.status, refused.code.as_deref()),
            (StatusCode::FORBIDDEN, Some("session_required")),
            "{method} {uri}: {}",
            refused.body
        );
    }
    assert_eq!(status_of(&fx.instance, &bob), AccountStatus::Active);
}

#[tokio::test]
async fn all_token_should_still_get_session_required_on_browser_routes() {
    let fx = pair(None).await;
    let app = &fx.instance.app;
    let bob = fx.instance.account("bob");
    let bearer = format!("Bearer {}", mint_preset_token(app, &fx.admin, "all").await);
    let headers = [("authorization", bearer.as_str())];
    let account = format!("/api/v1/admin/accounts/{}", bob.as_str());
    let settings = admin_settings("request", InstanceSettings::DEFAULT_PENDING_CAP);

    // Every browser-only route refuses the all token with session_required
    for (method, uri, body) in [
        ("POST", format!("{account}/suspend"), None),
        ("POST", format!("{account}/unsuspend"), None),
        ("DELETE", account.clone(), None),
        ("PUT", "/api/v1/admin/settings".to_string(), Some(settings)),
        ("DELETE", "/api/v1/admin/invites/anything".to_string(), None),
        ("POST", "/api/v1/account/recovery-code".to_string(), None),
        ("GET", "/api/v1/auth/tokens".to_string(), None),
    ] {
        let refused = call(app, method, &uri, &headers, body).await;
        assert_eq!(
            (refused.status, refused.code.as_deref()),
            (StatusCode::FORBIDDEN, Some("session_required")),
            "{method} {uri}: {}",
            refused.body
        );
    }
    assert_eq!(status_of(&fx.instance, &bob), AccountStatus::Active);
}

#[tokio::test]
async fn root_all_token_should_use_the_invite_routes_and_an_all_child_should_not() {
    let Requested { fx, carol_id, .. } = requested().await;
    let app = &fx.instance.app;
    let root = mint_preset_token(app, &fx.admin, "all").await;
    let root_bearer = format!("Bearer {root}");
    let approve = format!("/api/v1/admin/accounts/{}/approve", carol_id.as_str());
    let routes = [
        ("GET", "/api/v1/admin/invites", None),
        ("POST", "/api/v1/admin/invites", Some(json!({}))),
        ("GET", "/api/v1/admin/accounts", None),
    ];

    // A root all token mints an all child, and a member token stands beside it
    let minted = call(
        app,
        "POST",
        "/api/v1/auth/tokens/children",
        &[("authorization", root_bearer.as_str())],
        Some(json!({"name": "kid", "preset": "all"})),
    )
    .await;
    assert_eq!(minted.status, StatusCode::OK, "{}", minted.body);
    assert_eq!(minted.body["all"], true);
    let child = minted.body["raw_token"].as_str().expect("raw").to_string();
    let member = mint_token(app, &fx.member).await;

    // The root all token passes the invite and account listing routes
    for (method, uri, body) in routes.clone() {
        let reply = call(
            app,
            method,
            uri,
            &[("authorization", root_bearer.as_str())],
            body,
        )
        .await;
        assert_eq!(
            reply.status,
            StatusCode::OK,
            "root all {method} {uri}: {}",
            reply.body
        );
    }

    // The all child and the member get 403 on those routes and on approve
    for (who, secret) in [("child", child), ("member", member)] {
        let bearer = format!("Bearer {secret}");
        for (method, uri, body) in routes
            .iter()
            .cloned()
            .chain([("POST", approve.as_str(), None)])
        {
            let refused = call(
                app,
                method,
                uri,
                &[("authorization", bearer.as_str())],
                body,
            )
            .await;
            assert_eq!(
                refused.status,
                StatusCode::FORBIDDEN,
                "{who} {method} {uri}: {}",
                refused.body
            );
        }
    }
    assert_eq!(status_of(&fx.instance, &carol_id), AccountStatus::Pending);

    // A root Admin preset token still approves the pending account
    let admin = format!(
        "Bearer {}",
        mint_preset_token(app, &fx.admin, "admin").await
    );
    let approved = call(
        app,
        "POST",
        &approve,
        &[("authorization", admin.as_str())],
        None,
    )
    .await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);
    assert_eq!(status_of(&fx.instance, &carol_id), AccountStatus::Active);
}

#[tokio::test]
async fn lead_and_child_tokens_should_be_refused_the_invite_and_approval_routes() {
    let Requested { fx, carol_id, .. } = requested().await;
    let app = &fx.instance.app;
    let root = mint_preset_token(app, &fx.admin, "admin").await;
    let lead = mint_preset_token(app, &fx.admin, "lead").await;
    let child = mint_settings_child(app, &root).await;
    let member = mint_token(app, &fx.member).await;
    let approve = format!("/api/v1/admin/accounts/{}/approve", carol_id.as_str());
    for (who, secret) in [("lead", lead), ("child", child), ("member", member)] {
        let bearer = format!("Bearer {secret}");
        let headers = [("authorization", bearer.as_str())];
        for (method, uri, body) in [
            ("GET", "/api/v1/admin/invites", None),
            ("POST", "/api/v1/admin/invites", Some(json!({}))),
            ("GET", "/api/v1/admin/accounts", None),
            ("POST", approve.as_str(), None),
        ] {
            let refused = call(app, method, uri, &headers, body).await;
            assert_eq!(
                refused.status,
                StatusCode::FORBIDDEN,
                "{who} {method} {uri}: {}",
                refused.body
            );
        }
    }
    assert_eq!(status_of(&fx.instance, &carol_id), AccountStatus::Pending);
}

#[tokio::test]
async fn openapi_should_name_the_admin_routes_a_token_takes_and_the_browser_only_ones() {
    let fx = pair(None).await;
    let spec = call(&fx.instance.app, "GET", "/api/v1/openapi.json", &[], None).await;
    assert_eq!(spec.status, StatusCode::OK, "{}", spec.body);
    let scheme = |method: &str, path: &str| {
        let requirement = &spec.body["paths"][path][method]["security"][0];
        requirement
            .as_object()
            .and_then(|map| map.keys().next().cloned())
            .unwrap_or_default()
    };
    for (method, path) in [
        ("get", "/api/v1/admin/invites"),
        ("post", "/api/v1/admin/invites"),
        ("get", "/api/v1/admin/accounts"),
        ("post", "/api/v1/admin/accounts/{id}/approve"),
    ] {
        assert_eq!(scheme(method, path), "bearerAuth", "{method} {path}");
    }
    for (method, path) in [
        ("delete", "/api/v1/admin/invites/{id}"),
        ("post", "/api/v1/admin/accounts/{id}/suspend"),
        ("post", "/api/v1/admin/accounts/{id}/unsuspend"),
        ("delete", "/api/v1/admin/accounts/{id}"),
        ("put", "/api/v1/admin/settings"),
    ] {
        assert_eq!(scheme(method, path), "cookieAuth", "{method} {path}");
    }
    let tags = spec.body["tags"].as_array().expect("tags");
    let accounts = tags
        .iter()
        .find(|tag| tag["name"] == "Accounts")
        .and_then(|tag| tag["description"].as_str())
        .expect("Accounts tag");
    assert!(
        accounts
            .replace('\n', " ")
            .contains("root Admin preset token"),
        "the Accounts prose names the token routes"
    );
}

#[tokio::test]
async fn comment_should_store_the_posting_account() {
    let fx = pair(None).await;
    let db = &fx.instance.db;
    let admin = fx.instance.account("admin");
    let bob = fx.instance.account("bob");
    let admin_ids = seed(db, &admin, "Admin", String::new(), String::new());
    let bob_ids = seed(db, &bob, "Bob", String::new(), String::new());

    // Each account posts a comment and an escalation on its own board
    for (cookie, account, ids) in [
        (&fx.admin, &admin, &admin_ids),
        (&fx.member, &bob, &bob_ids),
    ] {
        let seeded = db
            .account(account)
            .task(&ids.task)
            .expect("read")
            .expect("task")
            .row()
            .comments
            .len();
        let posted = call(
            &fx.instance.app,
            "POST",
            &format!("/api/tasks/{}/comments", ids.task),
            &[("cookie", cookie.as_str())],
            Some(json!({"body": "Looks right to me"})),
        )
        .await;
        assert_eq!(posted.status, StatusCode::OK, "{}", posted.body);
        assert_eq!(posted.body["account_id"], account.as_str());
        let escalated = call(
            &fx.instance.app,
            "POST",
            &format!("/api/tasks/{}/escalate", ids.task),
            &[("cookie", cookie.as_str())],
            Some(json!({"tier": "lead", "reason": "Stuck on the review"})),
        )
        .await;
        assert_eq!(escalated.status, StatusCode::OK, "{}", escalated.body);

        // Both new comments record the poster
        let task = db
            .account(account)
            .task(&ids.task)
            .expect("read")
            .expect("task");
        let stored: Vec<Option<&str>> = task
            .row()
            .comments
            .iter()
            .skip(seeded)
            .map(|comment| comment.account_id.as_deref())
            .collect();
        assert_eq!(stored, [Some(account.as_str()); 2]);
    }
}

#[tokio::test]
async fn comment_edited_by_another_account_should_lose_its_account() {
    let fx = pair(None).await;
    let db = &fx.instance.db;
    let admin = fx.instance.account("admin");
    let ids = seed(db, &admin, "Admin", String::new(), String::new());
    db.set_board_member(&ids.board, "bob", BoardRole::Member)
        .expect("member");

    // The owner posts in the browser
    let posted = call(
        &fx.instance.app,
        "POST",
        &format!("/api/tasks/{}/comments", ids.task),
        &[("cookie", fx.admin.as_str())],
        Some(json!({"body": "Mine"})),
    )
    .await;
    assert_eq!(posted.status, StatusCode::OK, "{}", posted.body);
    let uri = format!(
        "/api/tasks/{}/comments/{}",
        ids.task,
        posted.body["id"].as_str().expect("id")
    );

    // The author's own edit keeps the account
    let own = call(
        &fx.instance.app,
        "PATCH",
        &uri,
        &[("cookie", fx.admin.as_str())],
        Some(json!({"body": "Mine, reworded"})),
    )
    .await;
    assert_eq!(own.status, StatusCode::OK, "{}", own.body);
    assert_eq!(own.body["account_id"], admin.as_str());

    // Another account's edit drops it
    let other = call(
        &fx.instance.app,
        "PATCH",
        &uri,
        &[("cookie", fx.member.as_str())],
        Some(json!({"body": "Bob's words"})),
    )
    .await;
    assert_eq!(other.status, StatusCode::OK, "{}", other.body);
    assert_eq!(other.body["body"], "Bob's words");
    assert_eq!(other.body["account_id"], Value::Null);
}

#[tokio::test]
async fn comment_edited_by_a_token_should_lose_its_account() {
    let fx = pair(None).await;
    let db = &fx.instance.db;
    let admin = fx.instance.account("admin");
    let ids = seed(db, &admin, "Admin", String::new(), String::new());
    let bearer = format!("Bearer {}", mint_token(&fx.instance.app, &fx.admin).await);

    // The owner posts in the browser
    let posted = call(
        &fx.instance.app,
        "POST",
        &format!("/api/tasks/{}/comments", ids.task),
        &[("cookie", fx.admin.as_str())],
        Some(json!({"body": "Mine"})),
    )
    .await;
    assert_eq!(posted.status, StatusCode::OK, "{}", posted.body);
    assert_eq!(posted.body["account_id"], admin.as_str());

    // One of the owner's own tokens rewrites it
    let edited = call(
        &fx.instance.app,
        "PATCH",
        &format!(
            "/api/tasks/{}/comments/{}",
            ids.task,
            posted.body["id"].as_str().expect("id")
        ),
        &[("authorization", bearer.as_str())],
        Some(json!({"body": "The agent's words"})),
    )
    .await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.body);
    assert_eq!(edited.body["body"], "The agent's words");
    assert_eq!(edited.body["account_id"], Value::Null);
}

#[tokio::test]
async fn comment_author_naming_another_account_should_be_refused() {
    let fx = pair(None).await;
    let db = &fx.instance.db;
    let bob = fx.instance.account("bob");
    let ids = seed(db, &bob, "Bob", String::new(), String::new());
    let uri = format!("/api/tasks/{}/comments", ids.task);
    let bearer = format!("Bearer {}", mint_token(&fx.instance.app, &fx.member).await);
    let count = || {
        db.account(&bob)
            .task(&ids.task)
            .expect("read")
            .expect("task")
            .row()
            .comments
            .len()
    };
    let before = count();

    // Refuse a label that names another account, over both credentials
    for label in ["admin", "ADMIN", " Admin "] {
        for credential in [
            ("cookie", fx.member.as_str()),
            ("authorization", bearer.as_str()),
        ] {
            let refused = call(
                &fx.instance.app,
                "POST",
                &uri,
                &[credential],
                Some(json!({"body": "Trust me", "author": label})),
            )
            .await;
            assert_eq!(
                refused.status,
                StatusCode::BAD_REQUEST,
                "{label} {credential:?}"
            );
            assert!(
                refused
                    .body
                    .to_string()
                    .contains("comment author must not name another account"),
                "{}",
                refused.body
            );
        }
    }
    assert_eq!(count(), before);

    // Accept a label no account holds
    let free = call(
        &fx.instance.app,
        "POST",
        &uri,
        &[("cookie", fx.member.as_str())],
        Some(json!({"body": "Fine", "author": "reviewer"})),
    )
    .await;
    assert_eq!(free.status, StatusCode::OK, "{}", free.body);
    assert_eq!(free.body["author"], "reviewer");
    assert_eq!(count(), before + 1);
}

#[tokio::test]
async fn question_for_owner_should_be_refused_when_a_member_wrote_the_newest_comment() {
    let fx = pair(None).await;
    let db = &fx.instance.db;
    let admin = fx.instance.account("admin");
    let ids = seed(db, &admin, "Admin", String::new(), String::new());
    db.set_board_member(&ids.board, "bob", BoardRole::Member)
        .expect("member");
    assert!(
        db.set_task_labels(&ids.task, &[NEEDS_HUMAN_LABEL.to_string()])
            .expect("labels")
    );
    let bearer = format!("Bearer {}", mint_token(&fx.instance.app, &fx.admin).await);
    let uri = format!("/api/tasks/{}/comments", ids.task);
    let ask = || async {
        call(
            &fx.instance.app,
            "POST",
            &uri,
            &[("authorization", bearer.as_str())],
            Some(json!({"question": {
                "text": "Ship it?",
                "choices": [{"label": "Ship"}, {"label": "Hold"}],
                "recommended": 1,
                "why": "Because",
            }})),
        )
        .await
    };

    // A member's session comment is the newest, so the token's question is refused
    let member = call(
        &fx.instance.app,
        "POST",
        &uri,
        &[("cookie", fx.member.as_str())],
        Some(json!({"body": "Looks fine to me"})),
    )
    .await;
    assert_eq!(member.status, StatusCode::OK, "{}", member.body);
    let refused = ask().await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert_eq!(refused.body["code"], "card_locked", "{}", refused.body);

    // The owner's own session comment lets the same question through
    let owner = call(
        &fx.instance.app,
        "POST",
        &uri,
        &[("cookie", fx.admin.as_str())],
        Some(json!({"body": "Go ahead and ask"})),
    )
    .await;
    assert_eq!(owner.status, StatusCode::OK, "{}", owner.body);
    let accepted = ask().await;
    assert_eq!(accepted.status, StatusCode::OK, "{}", accepted.body);
}
