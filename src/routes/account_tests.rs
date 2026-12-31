use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Barrier};

use axum::body::Body;
use axum::http::{Method, StatusCode};
use axum::routing::get;
use axum::{Json, Router, middleware};
use serde_json::{Value, json};
use tokio::runtime::Handle;
use tower::ServiceExt as _;

use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{Reply, TEST_TODO_COLUMN, call, call_form, held_disk};
use super::{
    MAX_AVATAR_BYTES, ROUTE_ACCESS, RouteClass, Writes, is_slow, router, written_without_hidden,
};
use crate::auth::{auth_middleware, new_api_token_record};
use crate::db::support::{set_task_due, with_disk, with_limits};
use crate::db::{AccountDb, Db, GrabRequest, NewTimeEntry};
use crate::models::{
    AccountId, Actor, AuthScope, AvatarKind, BoardAccess, EntryKind, InstanceMode,
    MAX_LONG_BREAK_EVERY, MAX_TIMER_MINUTES, OwnerHolder, Settings, TimeFormat,
};
use crate::permissions::Permission;
use crate::{AppState, BODY_LIMIT_BYTES};

/// An instance with an `admin` account that owns a board and an `agent-1` token.
struct Fixture {
    _dir: tempfile::TempDir,
    db: Db,
    app: Router,
    admin: AccountId,
    board: String,
    todo: String,
    token: String,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("account.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        db.apply_mode(InstanceMode::Multi).expect("mode");
        let admin = db.create_user("admin").expect("admin");
        let (record, token) = new_api_token_record(&admin, "agent-1", AuthScope::Admin, None);
        db.create_api_token(&record).expect("token");
        let board = db.create_board(&admin, "Work").expect("board");
        let todo = db
            .create_column(&board, TEST_TODO_COLUMN, None)
            .expect("column");
        let state = with_limits(
            with_disk(
                AppState::new(db.clone(), None, passkey_mode()),
                held_disk(&db),
            )
            .with_mode(InstanceMode::Multi),
            unthrottled_limits(),
        );
        Self {
            app: router(state),
            _dir: dir,
            db,
            admin,
            board,
            todo,
            token,
        }
    }

    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> Reply {
        let auth = format!("Bearer {}", self.token);
        call(&self.app, method, uri, &[("authorization", &auth)], body).await
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> Reply {
        let reply = self.call(method, uri, body).await;
        assert_eq!(
            reply.status,
            StatusCode::OK,
            "{method} {uri}: {}",
            reply.body
        );
        reply
    }

    /// Sends `bytes` to `/api/avatar` as `content_type`.
    async fn upload(&self, content_type: &str, bytes: Vec<u8>) -> StatusCode {
        let request = axum::http::Request::builder()
            .method("PUT")
            .uri("/api/avatar")
            .header("authorization", format!("Bearer {}", self.token))
            .header("content-type", content_type)
            .body(Body::from(bytes))
            .expect("request");
        self.app
            .clone()
            .oneshot(request)
            .await
            .expect("oneshot")
            .status()
    }

    /// Returns the status, the content type and the bytes of `GET /api/avatar`.
    async fn avatar(&self) -> (StatusCode, Option<String>, Vec<u8>) {
        let request = axum::http::Request::builder()
            .uri("/api/avatar")
            .header("authorization", format!("Bearer {}", self.token))
            .body(Body::empty())
            .expect("request");
        let response = self.app.clone().oneshot(request).await.expect("oneshot");
        let status = response.status();
        let content_type = response
            .headers()
            .get("content-type")
            .map(|value| value.to_str().expect("ascii").to_string());
        let bytes = axum::body::to_bytes(response.into_body(), BODY_LIMIT_BYTES)
            .await
            .expect("body");
        (status, content_type, bytes.to_vec())
    }

    /// Returns the page at `uri` as text.
    async fn page(&self, uri: &str) -> String {
        let reply = self.send("GET", uri, None).await;
        reply.body.as_str().expect("html").to_string()
    }

    /// Returns the Settings page as the admin's browser session, which a token never reads.
    async fn settings_page(&self) -> String {
        let session = self.db.create_session(&self.admin, "").expect("session");
        let cookie = format!("session={session}");
        let reply = call(&self.app, "GET", "/settings", &[("cookie", &cookie)], None).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        reply.body.as_str().expect("html").to_string()
    }

    /// Returns a task the admin owns.
    fn assigned_task(&self) -> String {
        let task = self
            .db
            .create_task(&self.todo, None, "Write", 1, None)
            .expect("task");
        let request = GrabRequest {
            holder: OwnerHolder::Human {
                id: self.admin.as_str().to_string(),
            },
            ttl_seconds: None,
            take_over: false,
            role: None,
        };
        self.db
            .grab_owner(&task, &request, Actor::SYSTEM)
            .expect("grab");
        task
    }
}

#[tokio::test]
async fn full_name_should_be_trimmed_and_persist() {
    let fx = Fixture::new();
    let saved = fx
        .send(
            "PUT",
            "/api/settings",
            Some(json!({ "full_name": "  Ada Lovelace " })),
        )
        .await;
    assert_eq!(saved.body["full_name"], "Ada Lovelace");
    let read = fx.send("GET", "/api/settings", None).await;
    assert_eq!(read.body["full_name"], "Ada Lovelace");
}

#[tokio::test]
async fn full_name_past_80_characters_should_be_refused() {
    let fx = Fixture::new();
    let reply = fx
        .call(
            "PUT",
            "/api/settings",
            Some(json!({ "full_name": "x".repeat(81) })),
        )
        .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
}

#[tokio::test]
async fn members_should_show_the_full_name_or_the_handle() {
    let fx = Fixture::new();
    let bare = fx.send("GET", "/api/members", None).await;
    assert_eq!(bare.body[0]["display_name"], "admin");
    fx.send(
        "PUT",
        "/api/settings",
        Some(json!({ "full_name": "Ada Lovelace" })),
    )
    .await;
    let named = fx.send("GET", "/api/members", None).await;
    assert_eq!(named.body[0]["display_name"], "Ada Lovelace");
    assert_eq!(named.body[0]["username"], "admin");
    fx.send("PUT", "/api/settings", Some(json!({ "full_name": "" })))
        .await;
    let cleared = fx.send("GET", "/api/members", None).await;
    assert_eq!(cleared.body[0]["display_name"], "admin");
}

#[tokio::test]
async fn card_should_show_the_full_name_and_its_initials_and_modal_only_in_the_owner_row() {
    let fx = Fixture::new();
    let task = fx.assigned_task();
    fx.send(
        "PUT",
        "/api/settings",
        Some(json!({ "full_name": "Ada Lovelace" })),
    )
    .await;
    let card = fx.page(&format!("/api/tasks/{task}/card")).await;
    assert!(card.contains(r#"title="Ada Lovelace""#), "{card}");
    assert!(card.contains(">AL<"), "{card}");
    let modal = fx.page(&format!("/api/tasks/{task}/modal")).await;
    assert_eq!(
        modal.matches(r#"title="Ada Lovelace""#).count(),
        1,
        "{modal}"
    );
    assert!(modal.contains(r#"id="modal-owner""#), "{modal}");
    assert!(!modal.contains("(Responsible)"), "{modal}");
}

#[tokio::test]
async fn board_and_settings_pages_should_show_the_full_name() {
    let fx = Fixture::new();
    fx.send(
        "PUT",
        "/api/settings",
        Some(json!({ "full_name": "Ada Lovelace" })),
    )
    .await;
    let board = fx.page(&format!("/b/{}", fx.board)).await;
    assert!(board.contains(r#"title="Ada Lovelace, owner""#), "{board}");
    let settings = fx.settings_page().await;
    assert!(
        settings.contains(r#"id="profile-full-name""#)
            && settings.contains(r#"value="Ada Lovelace""#),
        "{settings}"
    );
}

#[tokio::test]
async fn board_page_should_carry_the_relation_phrases() {
    let fx = Fixture::new();
    let board = fx.page(&format!("/b/{}", fx.board)).await;
    let start = board
        .find("data-relation-phrases=\"")
        .expect("the attribute");
    let attribute = &board[start..start + board[start..].find("\">").expect("its end")];
    for (kind, phrase) in [
        ("related", "Relates to"),
        ("blocked_by", "Depends on"),
        ("blocks", "Required by"),
        ("parent", "Part of"),
        ("child", "Umbrella of"),
    ] {
        let pair = format!("&quot;{kind}&quot;:&quot;{phrase}&quot;");
        assert!(attribute.contains(&pair), "{pair}: {attribute}");
    }
}

#[tokio::test]
async fn export_page_should_carry_the_relation_phrases() {
    let fx = Fixture::new();
    let export = fx.page(&format!("/b/{}/export", fx.board)).await;
    let start = export
        .find("data-relation-phrases=\"")
        .expect("the attribute");
    let attribute = &export[start..start + export[start..].find("\">").expect("its end")];
    for (kind, phrase) in [
        ("related", "Relates to"),
        ("blocked_by", "Depends on"),
        ("blocks", "Required by"),
        ("parent", "Part of"),
        ("child", "Umbrella of"),
    ] {
        let pair = format!("&quot;{kind}&quot;:&quot;{phrase}&quot;");
        assert!(attribute.contains(&pair), "{pair}: {attribute}");
    }
}

#[tokio::test]
async fn hints_should_show_until_dismissed_for_good() {
    let fx = Fixture::new();
    let uri = format!("/b/{}", fx.board);
    let fresh = fx.page(&uri).await;
    assert!(
        fresh.contains(r#"class="help-tip" data-hint="members""#),
        "{fresh}"
    );
    assert!(
        fresh.contains(r#"class="help-tip" data-hint="timer""#),
        "{fresh}"
    );
    assert!(!fresh.contains("first-hint"), "{fresh}");
    let dismissed = fx
        .send(
            "PUT",
            "/api/settings",
            Some(json!({ "dismiss_hint": "members" })),
        )
        .await;
    assert_eq!(dismissed.body["dismissed_hints"], json!(["members"]));
    let again = fx
        .send(
            "PUT",
            "/api/settings",
            Some(json!({ "dismiss_hint": "members" })),
        )
        .await;
    assert_eq!(again.body["dismissed_hints"], json!(["members"]));
    let after = fx.page(&uri).await;
    assert!(!after.contains(r#"data-hint="members""#), "{after}");
    assert!(
        after.contains(r#"class="help-tip" data-hint="timer""#),
        "{after}"
    );
    fx.send(
        "PUT",
        "/api/settings",
        Some(json!({ "dismiss_hint": "timer" })),
    )
    .await;
    let none = fx.page(&uri).await;
    assert!(!none.contains(r#"data-hint="#), "{none}");
    assert!(!none.contains(r#"id="help-tips""#), "{none}");
}

#[tokio::test]
async fn an_unknown_hint_should_be_refused() {
    let fx = Fixture::new();
    let reply = fx
        .call(
            "PUT",
            "/api/settings",
            Some(json!({ "dismiss_hint": "tour" })),
        )
        .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
}

#[tokio::test]
async fn hints_should_not_carry_to_another_account() {
    let fx = Fixture::new();
    fx.send(
        "PUT",
        "/api/settings",
        Some(json!({ "dismiss_hint": "members" })),
    )
    .await;
    let other = fx.db.create_user("grace").expect("grace");
    let settings = fx.db.settings(&other).expect("settings");
    assert!(settings.dismissed_hints.is_empty());
    assert!(settings.full_name.is_empty());
}

#[tokio::test]
async fn put_settings_should_clamp_the_timer_lengths() {
    let fx = Fixture::new();

    // Read the reasons the account starts with
    let kept = fx.send("GET", "/api/settings", None).await.body["interrupt_reasons"].clone();

    // Send every length out of range and an empty reasons list
    let clamped = fx
        .send(
            "PUT",
            "/api/settings",
            Some(json!({
                "pomodoro_minutes": 0,
                "short_break_minutes": MAX_TIMER_MINUTES + 1,
                "long_break_minutes": 25,
                "long_break_every": MAX_LONG_BREAK_EVERY + 1,
                "interrupt_reasons": ["  ", ""],
            })),
        )
        .await;
    assert_eq!(clamped.body["pomodoro_minutes"], 1);
    assert_eq!(clamped.body["short_break_minutes"], MAX_TIMER_MINUTES);
    assert_eq!(clamped.body["long_break_minutes"], 25);
    assert_eq!(clamped.body["long_break_every"], MAX_LONG_BREAK_EVERY);
    assert_eq!(clamped.body["interrupt_reasons"], kept);

    // Send a break count below the floor
    let low = fx
        .send(
            "PUT",
            "/api/settings",
            Some(json!({ "long_break_every": 0 })),
        )
        .await;
    assert_eq!(low.body["long_break_every"], 1);
}

#[tokio::test]
async fn settings_page_should_refuse_a_form_post() {
    let fx = Fixture::new();

    // Sign in as the browser and read the stored settings
    let session = fx.db.create_session(&fx.admin, "").expect("session");
    let cookie = format!("session={session}");
    let before = fx.send("GET", "/api/settings", None).await.body;

    // Post the form the Timer pane used to send
    let reply = call_form(
        &fx.app,
        "/settings",
        &[("cookie", &cookie)],
        "pomodoro_minutes=99&interrupt_reasons=one",
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::METHOD_NOT_ALLOWED,
        "{}",
        reply.body
    );

    // Confirm the stored settings did not change
    let after = fx.send("GET", "/api/settings", None).await.body;
    assert_eq!(after, before);
}

#[tokio::test]
async fn settings_page_should_wire_the_timer_form_to_its_script() {
    let fx = Fixture::new();
    let page = fx.settings_page().await;
    assert!(page.contains(r#"<form id="timer-form""#), "{page}");
    for name in [
        "pomodoro_minutes",
        "short_break_minutes",
        "long_break_minutes",
        "long_break_every",
        "interrupt_reasons",
    ] {
        assert!(page.contains(&format!(r#"name="{name}""#)), "{name}");
    }
    assert!(
        include_str!("../../static/pages.js")
            .contains("wireTimerForm(document.getElementById('timer-form'), jsonRequest, failed)")
    );
}

/// The first bytes of a PNG, which is all the server reads of an image.
fn png(len: usize) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.resize(len, 7);
    bytes
}

#[tokio::test]
async fn a_text_avatar_should_take_a_text_and_two_colours() {
    let fx = Fixture::new();
    let task = fx.assigned_task();
    let saved = fx
        .send(
            "PUT",
            "/api/settings",
            Some(json!({ "avatar": { "text": "ZZ", "text_color": "#112233", "background": "#ffeedd" } })),
        )
        .await;
    assert_eq!(saved.body["avatar"]["kind"], "text");
    assert_eq!(saved.body["avatar"]["text"], "ZZ");
    assert_eq!(saved.body["avatar"]["text_color"], "#112233");
    assert_eq!(saved.body["avatar"]["background"], "#ffeedd");
    let card = fx.page(&format!("/api/tasks/{task}/card")).await;
    assert!(card.contains("color:#112233;background:#ffeedd;"), "{card}");
    assert!(card.contains(">ZZ<"), "{card}");
    let bar = fx.page(&format!("/b/{}", fx.board)).await;
    assert!(bar.contains("color:#112233;background:#ffeedd;"), "{bar}");
    let members = fx.send("GET", "/api/members", None).await;
    assert_eq!(members.body[0]["avatar"]["text"], "ZZ");
    assert_eq!(
        members.body[0]["avatar"]["style"],
        "color:#112233;background:#ffeedd;"
    );
}

#[tokio::test]
async fn a_text_avatar_should_refuse_a_bad_colour_or_a_long_text() {
    let fx = Fixture::new();
    for avatar in [
        json!({ "text": "AB", "background": "red" }),
        json!({ "text": "AB", "text_color": "#12345" }),
        json!({ "text": "ABCD" }),
    ] {
        let reply = fx
            .call("PUT", "/api/settings", Some(json!({ "avatar": avatar })))
            .await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    }
}

#[tokio::test]
async fn an_uploaded_image_should_show_in_the_top_bar_members_and_cards() {
    let fx = Fixture::new();
    let task = fx.assigned_task();
    let image = png(300);
    assert_eq!(fx.upload("image/png", image.clone()).await, StatusCode::OK);
    let settings = fx.send("GET", "/api/settings", None).await;
    assert_eq!(settings.body["avatar"]["kind"], "image");
    let src = format!(
        r#"<img src="/api/avatar?v={}""#,
        settings.body["avatar"]["image_version"]
    );
    let board = fx.page(&format!("/b/{}", fx.board)).await;
    assert!(board.matches(&src).count() >= 2, "{board}");
    let card = fx.page(&format!("/api/tasks/{task}/card")).await;
    assert!(card.contains(&src), "{card}");
    let modal = fx.page(&format!("/api/tasks/{task}/modal")).await;
    assert_eq!(modal.matches(&src).count(), 1, "{modal}");
    assert!(modal.contains(r#"id="modal-owner""#), "{modal}");
    let members = fx.send("GET", "/api/members", None).await;
    assert!(
        members.body[0]["avatar"]["image"]
            .as_str()
            .is_some_and(|url| src.contains(url)),
        "{}",
        members.body
    );
    let (status, content_type, bytes) = fx.avatar().await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_type.as_deref(), Some("image/png"));
    assert_eq!(bytes, image);
}

#[tokio::test]
async fn an_image_of_another_type_or_over_128_kib_should_be_refused() {
    let fx = Fixture::new();
    assert_eq!(
        fx.upload("image/svg+xml", b"<svg onload=alert(1)/>".to_vec())
            .await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        fx.upload("image/png", b"not an image".to_vec()).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        fx.upload("image/jpeg", png(300)).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        fx.upload("image/png", png(MAX_AVATAR_BYTES + 1)).await,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(fx.avatar().await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        fx.upload("image/png", png(MAX_AVATAR_BYTES)).await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_text_avatar_should_delete_the_uploaded_image() {
    let fx = Fixture::new();
    assert_eq!(fx.upload("image/png", png(300)).await, StatusCode::OK);
    assert_eq!(fx.avatar().await.0, StatusCode::OK);
    fx.send(
        "PUT",
        "/api/settings",
        Some(json!({ "avatar": { "text": "AB" } })),
    )
    .await;
    assert_eq!(fx.avatar().await.0, StatusCode::NOT_FOUND);
    let members = fx.send("GET", "/api/members", None).await;
    assert!(members.body[0]["avatar"]["image"].is_null());
}

#[tokio::test]
async fn deleting_an_account_should_delete_its_avatar_image() {
    let fx = Fixture::new();
    let other = fx.db.create_user("grace").expect("grace");
    fx.db.set_avatar_image(&other, &png(300)).expect("avatar");
    assert!(fx.db.avatar_image(&other).expect("read").is_some());
    assert!(fx.db.avatar_image(&fx.admin).expect("read").is_none());
    fx.db.delete_account(&other).expect("delete");
    assert!(fx.db.avatar_image(&other).expect("read").is_none());
}

#[tokio::test]
async fn date_and_time_should_default_to_12_hours_and_sunday() {
    let fx = Fixture::new();
    let read = fx.send("GET", "/api/settings", None).await;
    assert_eq!(read.body["time_format"], "12h");
    assert_eq!(read.body["week_start"], "sunday");
}

#[tokio::test]
async fn date_and_time_choices_should_persist() {
    let fx = Fixture::new();
    let saved = fx
        .send(
            "PUT",
            "/api/settings",
            Some(json!({ "time_format": "24h", "week_start": "monday" })),
        )
        .await;
    assert_eq!(saved.body["time_format"], "24h");
    assert_eq!(saved.body["week_start"], "monday");
    let read = fx.send("GET", "/api/settings", None).await;
    assert_eq!(read.body["time_format"], "24h");
    assert_eq!(read.body["week_start"], "monday");
}

#[tokio::test]
async fn display_switches_should_persist_and_default_off_except_repeats() {
    let fx = Fixture::new();
    let read = fx.send("GET", "/api/settings", None).await;
    assert_eq!(read.body["dark"], false);
    assert_eq!(read.body["large_names"], false);
    assert_eq!(read.body["calendar_show_repeats"], true);
    let saved = fx
        .send(
            "PUT",
            "/api/settings",
            Some(json!({ "dark": true, "large_names": true, "calendar_show_repeats": false })),
        )
        .await;
    assert_eq!(saved.body["dark"], true);
    let read = fx.send("GET", "/api/settings", None).await;
    assert_eq!(read.body["dark"], true);
    assert_eq!(read.body["large_names"], true);
    assert_eq!(read.body["calendar_show_repeats"], false);
    let spec = fx.send("GET", "/api/v1/openapi.json", None).await;
    let fields = &spec.body["components"]["schemas"]["Settings"]["properties"];
    assert!(fields["dark"].is_object() && fields["calendar_show_repeats"].is_object());
}

#[tokio::test]
async fn settings_pages_should_carry_the_dark_class_when_dark_is_on() {
    let fx = Fixture::new();
    let board_settings = format!("/b/{}/settings", fx.board);
    let dark = r#"<body class="dark">"#;
    assert!(!fx.settings_page().await.contains(dark));
    assert!(!fx.page(&board_settings).await.contains(dark));
    fx.send("PUT", "/api/settings", Some(json!({ "dark": true })))
        .await;
    assert!(fx.settings_page().await.contains(dark));
    assert!(fx.page(&board_settings).await.contains(dark));
}

#[tokio::test]
async fn task_relation_dialog_should_use_the_link_kind_phrases() {
    let fx = Fixture::new();
    let board = fx.page(&format!("/b/{}", fx.board)).await;
    let (_, dialog) = board.split_once(r#"id="rel-kind""#).expect("rel-kind");
    let (select, _) = dialog.split_once("</select>").expect("select end");
    for option in [
        r#"<option value="related">Relates to</option>"#,
        r#"<option value="blocked_by">Depends on</option>"#,
        r#"<option value="blocks">Required by</option>"#,
        r#"<option value="parent">Part of</option>"#,
    ] {
        assert!(select.contains(option), "{option}");
    }
    assert!(!select.contains(r#"value="child""#));
}

#[tokio::test]
async fn bulk_relation_dialog_should_use_the_link_kind_phrases() {
    let fx = Fixture::new();
    let board = fx.page(&format!("/b/{}", fx.board)).await;
    let (_, dialog) = board
        .split_once(r#"id="mu-rel-kind""#)
        .expect("mu-rel-kind");
    let (select, _) = dialog.split_once("</select>").expect("select end");
    for option in [
        r#"<option value="related">Relates to</option>"#,
        r#"<option value="blocked_by">Depends on</option>"#,
        r#"<option value="blocks">Required by</option>"#,
        r#"<option value="parent">Part of</option>"#,
        r#"<option value="child">Umbrella of</option>"#,
    ] {
        assert!(select.contains(option), "{option}");
    }
}

#[tokio::test]
async fn export_page_should_carry_the_confirm_dialog_after_the_wizard() {
    // Fetch the export page
    let fx = Fixture::new();
    let page = fx.page(&format!("/b/{}/export", fx.board)).await;

    // The confirm sits after the wizard and starts hidden
    let wizard = page.find(r#"id="ex-wizard""#).expect("ex-wizard");
    let confirm = page.find(r#"id="confirm-dialog""#).expect("confirm-dialog");
    assert!(wizard < confirm);
    let (_, dialog) = page.split_at(confirm);
    let (opening, _) = dialog.split_once('>').expect("opening tag end");
    assert!(opening.contains("hidden"), "{opening}");

    // The confirm carries its title, message, ok and close hooks
    for needle in [
        r#"id="confirm-title""#,
        r#"id="confirm-message""#,
        r#"id="confirm-ok""#,
        "data-close-dialog",
    ] {
        assert!(dialog.contains(needle), "{needle}");
    }
}

#[tokio::test]
async fn shell_pages_should_carry_the_dark_class_when_dark_is_on() {
    let fx = Fixture::new();
    let pages = [
        "/boards/new".to_string(),
        "/boards/archived".to_string(),
        format!("/b/{}/export", fx.board),
        format!("/b/{}/settings/delete", fx.board),
    ];
    let dark = r#"<body class="dark">"#;
    for page in &pages {
        assert!(!fx.page(page).await.contains(dark), "{page}");
    }
    fx.send("PUT", "/api/settings", Some(json!({ "dark": true })))
        .await;
    for page in &pages {
        assert!(fx.page(page).await.contains(dark), "{page}");
    }
}

#[tokio::test]
async fn unknown_date_and_time_choices_should_be_refused() {
    let fx = Fixture::new();
    for body in [
        json!({ "time_format": "13h" }),
        json!({ "week_start": "friday" }),
    ] {
        let reply = fx.call("PUT", "/api/settings", Some(body)).await;
        assert!(reply.status.is_client_error(), "{}", reply.body);
    }
    let read = fx.send("GET", "/api/settings", None).await;
    assert_eq!(read.body["time_format"], "12h");
}

#[tokio::test]
async fn the_24_hour_clock_should_show_on_the_card_and_modal() {
    let fx = Fixture::new();
    let task = fx.assigned_task();
    let due = (chrono::Utc::now() + chrono::Duration::days(2))
        .format("%Y-%m-%dT15:30:00Z")
        .to_string();
    set_task_due(&fx.db, &task, Some(&due), None).expect("due");
    let card = fx.page(&format!("/api/tasks/{task}/card")).await;
    assert!(card.contains("3:30 PM"), "{card}");
    fx.send(
        "PUT",
        "/api/settings",
        Some(json!({ "time_format": "24h" })),
    )
    .await;
    let card = fx.page(&format!("/api/tasks/{task}/card")).await;
    assert!(card.contains("15:30"), "{card}");
    assert!(!card.contains("3:30 PM"), "{card}");
    let modal = fx.page(&format!("/api/tasks/{task}/modal")).await;
    assert!(modal.contains("15:30"), "{modal}");
    assert!(!modal.contains("3:30 PM"), "{modal}");
}

#[tokio::test]
async fn the_top_bar_should_carry_the_clock_and_week_start() {
    let fx = Fixture::new();
    let board = fx.page(&format!("/b/{}", fx.board)).await;
    assert!(board.contains("data-time-format=\"12h\""), "{board}");
    assert!(board.contains("data-week-start=\"sunday\""), "{board}");
    fx.send(
        "PUT",
        "/api/settings",
        Some(json!({ "time_format": "24h", "week_start": "monday" })),
    )
    .await;
    let board = fx.page(&format!("/b/{}", fx.board)).await;
    assert!(board.contains("data-time-format=\"24h\""), "{board}");
    assert!(board.contains("data-week-start=\"monday\""), "{board}");
}

#[tokio::test]
async fn the_clock_should_belong_to_one_account() {
    let fx = Fixture::new();
    let other = fx.db.create_user("grace").expect("grace");
    fx.send(
        "PUT",
        "/api/settings",
        Some(json!({ "time_format": "24h" })),
    )
    .await;
    assert_eq!(
        fx.db.settings(&other).expect("settings").time_format,
        TimeFormat::Hours12
    );
    assert_eq!(
        fx.db.settings(&fx.admin).expect("settings").time_format,
        TimeFormat::Hours24
    );
}

#[tokio::test]
async fn the_settings_page_should_offer_the_date_and_time_dialogs() {
    let fx = Fixture::new();
    let settings = fx.settings_page().await;
    for needle in [
        "Date &amp; time",
        "Time format",
        "First day of week",
        "Time zone",
    ] {
        assert!(
            settings.contains(needle) || settings.contains(&needle.replace("&amp;", "&")),
            "{needle}: {settings}"
        );
    }
}

#[tokio::test]
async fn a_stale_settings_save_should_keep_the_uploaded_avatar() {
    let fx = Fixture::new();
    let stale = fx.db.settings(&fx.admin).expect("settings");
    assert_eq!(fx.upload("image/png", png(300)).await, StatusCode::OK);
    fx.db.update_settings(&fx.admin, &stale).expect("save");
    assert_eq!(fx.avatar().await.0, StatusCode::OK);
    let kept = fx.db.settings(&fx.admin).expect("settings");
    assert_eq!(kept.avatar.kind, AvatarKind::Image);
    assert_eq!(kept.avatar.image_version, 1);
}

#[tokio::test]
async fn every_page_clock_time_should_carry_its_instant_for_the_browser() {
    let fx = Fixture::new();
    fx.send(
        "PUT",
        "/api/settings",
        Some(json!({ "time_format": "24h" })),
    )
    .await;
    let task = fx.assigned_task();
    let due = "2026-10-01T20:30:00Z";
    set_task_due(&fx.db, &task, Some(due), None).expect("due");
    let started = "2026-10-01T20:30:00Z";
    let comment = fx
        .send(
            "POST",
            &format!("/api/tasks/{task}/comments"),
            Some(json!({ "body": "Seen" })),
        )
        .await;
    assert!(comment.status.is_success());
    let sub = fx
        .db
        .add_subtask(&task, "Step")
        .expect("subtask")
        .expect("task");
    fx.send(
        "PATCH",
        &format!("/api/tasks/{task}/subtasks/{}", sub.id),
        Some(json!({ "due_at": due })),
    )
    .await;
    fx.db
        .add_attachment(&task, "a.png", "image/png", b"png", Actor::SYSTEM)
        .expect("attach")
        .expect("task");
    fx.send(
        "POST",
        &format!("/api/tasks/{task}/time"),
        Some(json!({ "minutes": 25, "started_at": started })),
    )
    .await;

    let card = fx.page(&format!("/api/tasks/{task}/card")).await;
    let modal = fx.page(&format!("/api/tasks/{task}/modal")).await;
    let history = fx.page(&format!("/api/tasks/{task}/history-view")).await;
    let entries = fx.page(&format!("/api/tasks/{task}/time-log-view")).await;
    let attr = |format: &str| {
        format!("data-at=\"2026-10-01T20:30:00Z\" data-fmt=\"{format}\" data-clock=\"24h\"")
    };
    assert!(
        card.contains(&format!(
            "<time class=\"local-time\" datetime=\"{due}\" {}",
            attr("due-card")
        )),
        "{card}"
    );
    assert!(
        card.contains(&format!("{} data-attr=\"title\"", attr("datetime"))),
        "{card}"
    );
    assert!(modal.contains(&attr("due-modal")), "{modal}");
    assert!(
        modal.matches("data-fmt=\"comment\"").count() >= 2,
        "{modal}"
    );
    assert!(modal.contains("data-fmt=\"due-modal\""), "{modal}");
    assert!(
        history.contains("data-fmt=\"datetime\" data-clock=\"24h\""),
        "{history}"
    );
    assert!(
        entries.contains("data-fmt=\"range\" data-clock=\"24h\" data-end=\"2026-10-01T20:55:00Z\""),
        "{entries}"
    );
    assert!(card.contains("UTC</time>"), "{card}");
    let log = fx.send("GET", "/api/timer/log", None).await;
    let first = &log.body["entries"][0];
    assert!(
        first["started_at"]
            .as_str()
            .expect("start")
            .starts_with("2026-10-01T20:30:00")
    );
    assert_eq!(first["ended_at"], "2026-10-01T20:55:00Z");
    fx.send(
        "POST",
        &format!("/api/tasks/{task}/time"),
        Some(json!({ "minutes": 5 })),
    )
    .await;
    let today = fx.send("GET", "/api/timer/today", None).await;
    let session = &today.body[0];
    for key in ["started_at", "ended_at"] {
        let instant = session[key].as_str().expect("instant");
        assert!(
            chrono::DateTime::parse_from_rfc3339(instant).is_ok(),
            "{instant}"
        );
    }
}

#[tokio::test]
async fn tips_should_hide_when_the_account_turns_them_off() {
    let fx = Fixture::new();
    let uri = format!("/b/{}", fx.board);
    let off = fx
        .send("PUT", "/api/settings", Some(json!({ "show_tips": false })))
        .await;
    assert_eq!(off.body["show_tips"], json!(false));
    let hidden = fx.page(&uri).await;
    assert!(!hidden.contains(r#"id="help-tips""#), "{hidden}");
    fx.send("PUT", "/api/settings", Some(json!({ "show_tips": true })))
        .await;
    let back = fx.page(&uri).await;
    assert!(back.contains(r#"data-hint="members""#), "{back}");
}

#[tokio::test]
async fn help_search_should_come_before_the_tips() {
    let fx = Fixture::new();
    let uri = format!("/b/{}", fx.board);
    let page = fx.page(&uri).await;
    let search = page.find(r#"id="help-search""#).expect("search");
    let tips = page.find(r#"id="help-tips""#).expect("tips");
    assert!(search < tips, "{page}");
}

#[tokio::test]
async fn tips_should_hide_for_every_account_when_the_admin_disables_them() {
    let fx = Fixture::new();
    let uri = format!("/b/{}", fx.board);
    fx.db
        .update_instance_settings(|settings| settings.disable_tips = true)
        .expect("disable");
    let disabled = fx.page(&uri).await;
    assert!(!disabled.contains(r#"id="help-tips""#), "{disabled}");
    let own = fx
        .send("PUT", "/api/settings", Some(json!({ "show_tips": true })))
        .await;
    assert_eq!(own.body["show_tips"], json!(true));
    let still = fx.page(&uri).await;
    assert!(!still.contains(r#"id="help-tips""#), "{still}");
    fx.db
        .update_instance_settings(|settings| settings.disable_tips = false)
        .expect("enable");
    let enabled = fx.page(&uri).await;
    assert!(enabled.contains(r#"id="help-tips""#), "{enabled}");
}

#[tokio::test]
async fn tip_switches_should_be_stored() {
    let fx = Fixture::new();
    fx.send("PUT", "/api/settings", Some(json!({ "show_tips": false })))
        .await;
    fx.db
        .update_instance_settings(|settings| settings.disable_tips = true)
        .expect("disable");
    assert!(!fx.db.settings(&fx.admin).expect("settings").show_tips);
    assert!(fx.db.instance_settings().expect("instance").disable_tips);
}

#[tokio::test]
async fn spent_bookmarks_should_persist_and_refuse_past_the_cap() {
    let fx = Fixture::new();
    let filters = json!({"spent-board": "b1", "spent-period": "week"});
    let saved = fx
        .send(
            "PUT",
            "/api/settings",
            Some(json!({"spent_bookmarks": [
                {"name": " Weekly ", "filters": filters},
                {"name": "Weekly", "filters": {}},
                {"name": "  ", "filters": {}},
            ]})),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    let expected = json!([{"name": "Weekly", "filters": filters}]);
    assert_eq!(saved.body["spent_bookmarks"], expected);
    let read = fx.send("GET", "/api/settings", None).await;
    assert_eq!(read.body["spent_bookmarks"], expected);

    let unrelated = fx
        .send("PUT", "/api/settings", Some(json!({"full_name": "Ada"})))
        .await;
    assert_eq!(unrelated.body["spent_bookmarks"], expected);

    let many: Vec<Value> = (0..51)
        .map(|n| json!({"name": format!("b{n}"), "filters": {}}))
        .collect();
    let refused = fx
        .call(
            "PUT",
            "/api/settings",
            Some(json!({"spent_bookmarks": many})),
        )
        .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    let long = fx
        .call(
            "PUT",
            "/api/settings",
            Some(json!({"spent_bookmarks": [{"name": "x".repeat(61), "filters": {}}]})),
        )
        .await;
    assert_eq!(long.status, StatusCode::BAD_REQUEST, "{}", long.body);
    let kept = fx.send("GET", "/api/settings", None).await;
    assert_eq!(kept.body["spent_bookmarks"], expected);
}

#[tokio::test]
async fn spent_bookmark_add_should_keep_a_bookmark_saved_since() {
    let fx = Fixture::new();
    let stale = fx.send("GET", "/api/settings", None).await;
    assert_eq!(stale.body["spent_bookmarks"], json!([]));
    fx.send(
        "POST",
        "/api/settings/spent-bookmarks",
        Some(json!({"name": "Phone", "filters": {"spent-period": "week"}})),
    )
    .await;
    let added = fx
        .send(
            "POST",
            "/api/settings/spent-bookmarks",
            Some(json!({"name": " Laptop ", "filters": {}})),
        )
        .await;
    assert_eq!(
        added.body,
        json!([
            {"name": "Phone", "filters": {"spent-period": "week"}},
            {"name": "Laptop", "filters": {}},
        ])
    );
    let replaced = fx
        .send(
            "POST",
            "/api/settings/spent-bookmarks",
            Some(json!({"name": "Phone", "filters": {"spent-period": "month"}})),
        )
        .await;
    assert_eq!(
        replaced.body,
        json!([
            {"name": "Phone", "filters": {"spent-period": "month"}},
            {"name": "Laptop", "filters": {}},
        ])
    );
    let read = fx.send("GET", "/api/settings", None).await;
    assert_eq!(read.body["spent_bookmarks"], replaced.body);
}

#[tokio::test]
async fn spent_bookmark_remove_should_keep_a_bookmark_saved_since() {
    let fx = Fixture::new();
    fx.send(
        "PUT",
        "/api/settings",
        Some(json!({"spent_bookmarks": [{"name": "Phone", "filters": {}}]})),
    )
    .await;
    fx.send(
        "POST",
        "/api/settings/spent-bookmarks",
        Some(json!({"name": "Laptop", "filters": {}})),
    )
    .await;
    let removed = fx
        .send("DELETE", "/api/settings/spent-bookmarks/Phone", None)
        .await;
    assert_eq!(removed.body, json!([{"name": "Laptop", "filters": {}}]));
    let again = fx
        .send("DELETE", "/api/settings/spent-bookmarks/Phone", None)
        .await;
    assert_eq!(again.body, removed.body);
    let read = fx.send("GET", "/api/settings", None).await;
    assert_eq!(read.body["spent_bookmarks"], removed.body);
}

#[tokio::test]
async fn spent_bookmark_add_should_refuse_past_the_cap() {
    let fx = Fixture::new();
    let full: Vec<Value> = (0..50)
        .map(|n| json!({"name": format!("b{n}"), "filters": {}}))
        .collect();
    fx.send(
        "PUT",
        "/api/settings",
        Some(json!({"spent_bookmarks": full})),
    )
    .await;
    let refused = fx
        .call(
            "POST",
            "/api/settings/spent-bookmarks",
            Some(json!({"name": "extra", "filters": {}})),
        )
        .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    let kept = fx.send("GET", "/api/settings", None).await;
    assert_eq!(kept.body["spent_bookmarks"], json!(full));
}

#[tokio::test]
async fn spent_bookmark_add_should_refuse_an_empty_name() {
    let fx = Fixture::new();
    for name in ["", "   "] {
        let refused = fx
            .call(
                "POST",
                "/api/settings/spent-bookmarks",
                Some(json!({"name": name, "filters": {}})),
            )
            .await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    }
    let kept = fx.send("GET", "/api/settings", None).await;
    assert_eq!(kept.body["spent_bookmarks"], json!([]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn settings_put_should_keep_a_template_saved_in_between() {
    let fx = Fixture::new();
    let task = fx.assigned_task();
    fx.db.add_subtask(&task, "Step").expect("subtask");
    let auth = format!("Bearer {}", fx.token);
    let runtime = Handle::current();
    let mut jobs = Vec::new();
    for round in 0..8 {
        let put_app = fx.app.clone();
        let put_auth = auth.clone();
        let put_runtime = runtime.clone();
        jobs.push(std::thread::spawn(move || {
            put_runtime.block_on(call(
                &put_app,
                "PUT",
                "/api/settings",
                &[("authorization", &put_auth)],
                Some(json!({ "pomodoro_minutes": 20 + round })),
            ))
        }));
        let save_app = fx.app.clone();
        let save_auth = auth.clone();
        let save_runtime = runtime.clone();
        let uri = format!("/api/tasks/{task}/subtasks/template");
        jobs.push(std::thread::spawn(move || {
            save_runtime.block_on(call(
                &save_app,
                "POST",
                &uri,
                &[("authorization", &save_auth)],
                Some(json!({ "name": format!("Template {round}") })),
            ))
        }));
    }
    for job in jobs {
        let reply = job.join().expect("join");
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    }
    let kept = fx.db.settings(&fx.admin).expect("settings");
    assert_eq!(kept.subtask_templates.len(), 8);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_hint_dismissals_should_keep_every_hint() {
    for _ in 0..8 {
        let fx = Fixture::new();
        let auth = format!("Bearer {}", fx.token);
        let runtime = Handle::current();
        let sends = ["members", "timer", "members"];
        let start = Arc::new(Barrier::new(sends.len()));
        let mut jobs = Vec::new();
        for hint in sends {
            let put_app = fx.app.clone();
            let put_auth = auth.clone();
            let put_runtime = runtime.clone();
            let put_start = start.clone();
            jobs.push(std::thread::spawn(move || {
                put_start.wait();
                put_runtime.block_on(call(
                    &put_app,
                    "PUT",
                    "/api/settings",
                    &[("authorization", &put_auth)],
                    Some(json!({ "dismiss_hint": hint })),
                ))
            }));
        }
        for job in jobs {
            let reply = job.join().expect("join");
            assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        }
        let kept = fx.db.settings(&fx.admin).expect("settings");
        let mut hints = kept.dismissed_hints.clone();
        hints.sort();
        assert_eq!(hints, ["members", "timer"]);
    }
}

#[tokio::test]
async fn delete_subtask_template_should_remove_only_that_template() {
    let fx = Fixture::new();
    let task = fx.assigned_task();
    fx.db.add_subtask(&task, "Step").expect("subtask");
    let uri = format!("/api/tasks/{task}/subtasks/template");
    let first = fx
        .send("POST", &uri, Some(json!({ "name": "First" })))
        .await;
    let second = fx
        .send("POST", &uri, Some(json!({ "name": "Second" })))
        .await;
    let id = first.body["id"].as_str().expect("id");
    let removed = fx
        .send("DELETE", &format!("/api/subtasks/templates/{id}"), None)
        .await;
    assert_eq!(removed.body, json!([second.body]));
    let kept = fx.db.settings(&fx.admin).expect("settings");
    assert_eq!(kept.subtask_templates.len(), 1);
    assert_eq!(kept.subtask_templates[0].name, "Second");
}

#[tokio::test]
async fn delete_subtask_template_should_answer_404_for_an_unknown_id() {
    let fx = Fixture::new();
    let missing = fx
        .call("DELETE", "/api/subtasks/templates/nope", None)
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "{}", missing.body);
}

/// Logs `note` as time on no task for `account`, started at `started_at`.
fn log_untied(fx: &Fixture, account: &AccountId, note: &str, started_at: &str) {
    log_untied_on(fx, account, note, started_at, None);
}

/// Logs `note` as time on no task for `account`, started at `started_at`, on the break activity
/// `activity` when there is one.
fn log_untied_on(
    fx: &Fixture,
    account: &AccountId,
    note: &str,
    started_at: &str,
    activity: Option<&str>,
) {
    let entry = NewTimeEntry {
        task_id: None,
        started_at,
        minutes: 10,
        seconds: 600,
        note,
        kind: EntryKind::Manual,
        interrupted: false,
        interrupt_reason: None,
        labels: &[],
        created_by: "test",
        activity_id: activity,
        role: None,
        token_name: None,
        parent_token: None,
        role_id: None,
        role_name: None,
        cost_micros: None,
        input_tokens: None,
        output_tokens: None,
    };
    fx.db
        .account(account)
        .create_entry_full(entry)
        .expect("entry")
        .expect("logged");
}

#[tokio::test]
async fn account_archive_route_should_serve_only_the_callers_data() {
    // Give the admin and a second account each a template, an untied entry and a full name
    let fx = Fixture::new();
    let ann = fx.db.create_user("ann").expect("ann");
    let ann_board = fx.db.create_board(&ann, "Home").expect("board");
    let (record, ann_token) = new_api_token_record(&ann, "ann-bot", AuthScope::Admin, None);
    fx.db.create_api_token(&record).expect("token");
    fx.db
        .save_board_as_template(&fx.admin, &fx.board, "Admin recipe", "")
        .expect("template")
        .expect("board");
    fx.db
        .save_board_as_template(&ann, &ann_board, "Ann recipe", "")
        .expect("template")
        .expect("board");
    log_untied(&fx, &fx.admin, "admin later", "2026-12-01T09:00:00+00:00");
    log_untied(&fx, &fx.admin, "admin hours", "2026-12-01T06:00:00+00:00");
    log_untied(&fx, &ann, "ann hours", "2026-12-01T06:00:00+00:00");
    let task = fx.assigned_task();
    fx.db.create_entry(&task, 5, "on a task").expect("entry");
    fx.send(
        "PUT",
        "/api/settings",
        Some(json!({ "full_name": "Admin Person" })),
    )
    .await;

    // Each token reads its own file
    let admin_file = fx.send("GET", "/api/account/archive", None).await;
    let ann_auth = format!("Bearer {ann_token}");
    let ann_file = call(
        &fx.app,
        "GET",
        "/api/account/archive",
        &[("authorization", &ann_auth)],
        None,
    )
    .await;
    assert_eq!(ann_file.status, StatusCode::OK, "{}", ann_file.body);
    assert_eq!(admin_file.body["format"], "pomb-account-archive");
    assert_eq!(admin_file.body["handle"], "admin");
    assert_eq!(admin_file.body["settings"]["full_name"], "Admin Person");
    assert_eq!(admin_file.body["templates"][0]["name"], "Admin recipe");
    assert_eq!(
        admin_file.body["templates"].as_array().map(Vec::len),
        Some(1)
    );
    assert_eq!(admin_file.body["time_entries"][0]["note"], "admin hours");
    assert_eq!(admin_file.body["time_entries"][1]["note"], "admin later");
    assert_eq!(
        admin_file.body["time_entries"].as_array().map(Vec::len),
        Some(2)
    );
    assert_eq!(ann_file.body["handle"], "ann");
    assert_eq!(ann_file.body["settings"]["full_name"], "");
    assert_eq!(ann_file.body["templates"][0]["name"], "Ann recipe");
    assert_eq!(ann_file.body["time_entries"][0]["note"], "ann hours");

    // Neither file names a row of the other account
    let admin_text = admin_file.body.to_string();
    let ann_text = ann_file.body.to_string();
    for other in ["Ann recipe", "ann hours", "ann-bot"] {
        assert!(!admin_text.contains(other), "{other} in the admin's file");
    }
    for other in ["Admin recipe", "admin hours", "Admin Person", "on a task"] {
        assert!(!ann_text.contains(other), "{other} in ann's file");
    }
}

#[tokio::test]
async fn account_archive_route_should_name_the_download_after_the_handle() {
    let fx = Fixture::new();

    // Download the file with the admin's token
    let request = axum::http::Request::builder()
        .uri("/api/account/archive")
        .header("authorization", format!("Bearer {}", fx.token))
        .body(Body::empty())
        .expect("request");
    let response = fx.app.clone().oneshot(request).await.expect("oneshot");
    assert_eq!(response.status(), StatusCode::OK);

    // The headers name a JSON attachment after the handle
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .map(|value| value.to_str().expect("ascii").to_string())
    };
    assert_eq!(header("content-type").as_deref(), Some("application/json"));
    assert_eq!(
        header("content-disposition").as_deref(),
        Some("attachment; filename=\"pomb-account-admin.json\"")
    );
}

#[tokio::test]
async fn account_archive_route_should_need_settings_read() {
    let fx = Fixture::new();

    // Issue a token without settings.read and one with only it
    let token = |name: &str, held: &[Permission]| {
        let (mut record, raw) = new_api_token_record(&fx.admin, name, AuthScope::Admin, None);
        record.permissions = Permission::with_required(&held.iter().copied().collect());
        fx.db.create_api_token(&record).expect("token");
        format!("Bearer {raw}")
    };
    let denied = token("boards-only", &[Permission::BoardsRead]);
    let allowed = token("settings-only", &[Permission::SettingsRead]);

    // The first is refused naming the permission
    let refused = call(
        &fx.app,
        "GET",
        "/api/account/archive",
        &[("authorization", &denied)],
        None,
    )
    .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert_eq!(refused.body["code"], "permission_denied");
    assert_eq!(refused.body["permission"], "settings.read");

    // The second is served
    let served = call(
        &fx.app,
        "GET",
        "/api/account/archive",
        &[("authorization", &allowed)],
        None,
    )
    .await;
    assert_eq!(served.status, StatusCode::OK, "{}", served.body);
    assert_eq!(served.body["handle"], "admin");
}

#[tokio::test]
async fn account_archive_route_should_leave_templates_out_for_a_board_restricted_token() {
    // Save a template and issue a token held to the account's one board
    let fx = Fixture::new();
    fx.db
        .save_board_as_template(&fx.admin, &fx.board, "Recipe", "")
        .expect("template")
        .expect("board");
    let (mut record, raw) = new_api_token_record(&fx.admin, "narrow", AuthScope::Admin, None);
    record.boards = BoardAccess::Only(BTreeSet::from([fx.board.clone()]));
    fx.db.create_api_token(&record).expect("token");
    let narrow = format!("Bearer {raw}");

    // The unrestricted token sees the template and the restricted one does not
    let full = fx.send("GET", "/api/account/archive", None).await;
    let held = call(
        &fx.app,
        "GET",
        "/api/account/archive",
        &[("authorization", &narrow)],
        None,
    )
    .await;
    assert_eq!(full.body["templates"][0]["name"], "Recipe");
    assert_eq!(held.status, StatusCode::OK, "{}", held.body);
    assert_eq!(held.body["templates"], json!([]));
}

#[tokio::test]
async fn account_archive_settings_should_link_the_download() {
    let fx = Fixture::new();
    let page = fx.settings_page().await;
    let profile = page
        .split_once(r#"id="profile" class="settings-pane""#)
        .and_then(|(_, rest)| rest.split_once(r#"id="date-time""#))
        .map(|(pane, _)| pane)
        .expect("profile pane");
    assert!(
        profile.contains(r#"href="/api/account/archive""#),
        "{profile}"
    );
    assert!(profile.contains("Download account archive"));
}

#[tokio::test]
async fn account_archive_settings_should_offer_the_import() {
    let fx = Fixture::new();
    let page = fx.settings_page().await;
    let profile = page
        .split_once(r#"id="profile" class="settings-pane""#)
        .and_then(|(_, rest)| rest.split_once(r#"id="date-time""#))
        .map(|(pane, _)| pane)
        .expect("profile pane");
    for needle in [
        r#"id="account-import-file""#,
        r#"id="account-import""#,
        "Import account archive",
    ] {
        assert!(profile.contains(needle), "{needle}");
    }
}

/// An account `ann` with its own board and an admin-scope token, whose `Authorization` header
/// value it returns.
fn ann_with_token(fx: &Fixture) -> (AccountId, String, String) {
    let ann = fx.db.create_user("ann").expect("ann");
    let board = fx.db.create_board(&ann, "Home").expect("board");
    let (record, raw) = new_api_token_record(&ann, "ann-bot", AuthScope::Admin, None);
    fx.db.create_api_token(&record).expect("token");
    (ann, board, format!("Bearer {raw}"))
}

/// Seeds the admin's settings, one template and one untied entry on a break activity, and
/// returns the `account.json` the admin downloads.
async fn seeded_export(fx: &Fixture) -> Value {
    fx.send(
        "PUT",
        "/api/settings",
        Some(json!({
            "full_name": "Admin Person",
            "dark": true,
            "break_activities": [
                {"id": "walk", "name": "Walk", "description": "", "daily_goal": 2}
            ],
        })),
    )
    .await;
    fx.db
        .save_board_as_template(&fx.admin, &fx.board, "Recipe", "A recipe")
        .expect("template")
        .expect("board");
    log_untied_on(
        fx,
        &fx.admin,
        "stretch",
        "2026-12-01T09:00:00+00:00",
        Some("walk"),
    );
    fx.send("GET", "/api/account/archive", None).await.body
}

/// Posts `file` to `/api/account/import` with the `Authorization` header value `auth`.
async fn import_as(fx: &Fixture, auth: &str, file: Value) -> Reply {
    call(
        &fx.app,
        "POST",
        "/api/account/import",
        &[("authorization", auth)],
        Some(file),
    )
    .await
}

#[tokio::test]
async fn account_import_should_restore_settings_templates_and_time() {
    // Give ann favorites and an avatar of her own, then export the admin's data
    let fx = Fixture::new();
    let (ann, ann_board, ann_auth) = ann_with_token(&fx);
    fx.db
        .update_settings_with(&ann, |settings| {
            settings.favorite_boards = vec![ann_board.clone()];
            settings
                .remembered_filters
                .insert(ann_board.clone(), "{\"user\":\"timer\"}".to_string());
        })
        .expect("favorites");
    let avatar = call(
        &fx.app,
        "PUT",
        "/api/settings",
        &[("authorization", &ann_auth)],
        Some(json!({"avatar": {"text": "AN"}})),
    )
    .await;
    assert_eq!(avatar.status, StatusCode::OK, "{}", avatar.body);
    let mut file = seeded_export(&fx).await;

    // Make the file name boards, members and a responsible actor of another account
    let admin_id = fx.admin.as_str();
    file["settings"]["spent_bookmarks"] = json!([
        {"name": "Weekly", "filters": {"spent-board": "x", "spent-color": "c", "spent-swimlane": "l", "spent-period": "week"}}
    ]);
    file["templates"][0]["snapshot"] = json!({
        "columns": [{"name": TEST_TODO_COLUMN, "position": 0}],
        "tasks": [{
            "name": "Plan",
            "column": TEST_TODO_COLUMN,
            "member_ids": [admin_id],
            "responsible": {"kind": "member", "id": admin_id},
            "subtasks": [{"id": "s1", "name": "Step", "done": false, "member_ids": [admin_id]}],
        }],
    });
    let settings_keys = file["settings"].as_object().expect("settings").len();

    // Import it as ann
    let reply = import_as(&fx, &ann_auth, file).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(
        reply.body,
        json!({
            "settings": settings_keys,
            "templates": 1,
            "time_entries": 1,
            "dropped_break_activities": 0,
        })
    );

    // Her settings take the file's, except her favorites and her avatar
    let settings = fx.db.settings(&ann).expect("settings");
    assert_eq!(settings.full_name, "Admin Person");
    assert!(settings.dark);
    assert_eq!(settings.break_activities[0].id, "walk");
    assert_eq!(settings.favorite_boards, vec![ann_board.clone()]);
    assert_eq!(
        settings.remembered_filters,
        BTreeMap::from([(ann_board, "{\"user\":\"timer\"}".to_string())]),
        "the import keeps the filters she remembered"
    );
    assert_eq!(settings.avatar.text, "AN");
    assert_eq!(settings.spent_bookmarks.len(), 1);
    assert_eq!(
        serde_json::to_value(&settings.spent_bookmarks[0].filters).expect("filters"),
        json!({"spent-period": "week"})
    );

    // Her template is a new row of hers with no member in its snapshot
    let templates = fx.db.account(&ann).saved_templates().expect("templates");
    assert_eq!(templates.len(), 1);
    assert_eq!(templates[0].row.name, "Recipe");
    assert_eq!(templates[0].row.description, "A recipe");
    assert_eq!(templates[0].row.owner_id.as_deref(), Some(ann.as_str()));
    let task = &templates[0].snapshot.as_ref().expect("snapshot")["tasks"][0];
    assert_eq!(task["name"], "Plan");
    assert!(task.get("member_ids").is_none(), "{task}");
    assert!(task.get("responsible").is_none(), "{task}");
    assert!(task["subtasks"][0].get("member_ids").is_none(), "{task}");

    // Her entry is a new untied one of hers on her copy of the activity
    let entries = fx.db.account(&ann).untied_entries().expect("entries");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].note, "stretch");
    assert!(entries[0].task_id.is_empty());
    assert_eq!(entries[0].account_id, ann.as_str());
    assert_eq!(entries[0].created_by, "ann");
    assert_eq!(entries[0].activity_id.as_deref(), Some("walk"));

    // The admin's own data is as it was
    let admin_templates = fx
        .db
        .account(&fx.admin)
        .saved_templates()
        .expect("templates");
    assert_eq!(admin_templates.len(), 1);
    assert_ne!(admin_templates[0].row.id, templates[0].row.id);
    let admin_entries = fx.db.account(&fx.admin).untied_entries().expect("entries");
    assert_eq!(admin_entries.len(), 1);
    assert_ne!(admin_entries[0].id, entries[0].id);
    assert_eq!(admin_entries[0].created_by, "test");
    assert_eq!(
        fx.db.settings(&fx.admin).expect("settings").full_name,
        "Admin Person"
    );
}

#[tokio::test]
async fn account_import_should_count_the_break_activities_the_settings_do_not_hold() {
    // Export an entry on the activity Walk, then leave Walk out of the file's settings
    let fx = Fixture::new();
    let (ann, _, ann_auth) = ann_with_token(&fx);
    let mut file = seeded_export(&fx).await;
    file["settings"]["break_activities"] = json!([]);

    // The entry is restored without its activity, and the reply counts the drop
    let reply = import_as(&fx, &ann_auth, file).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["dropped_break_activities"], 1);
    let entries = fx.db.account(&ann).untied_entries().expect("entries");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].activity_id, None);
}

#[tokio::test]
async fn account_import_should_round_trip_an_export() {
    // Export the admin's data and import it as ann
    let fx = Fixture::new();
    let (ann, _, ann_auth) = ann_with_token(&fx);
    let first = seeded_export(&fx).await;
    let reply = import_as(&fx, &ann_auth, first.clone()).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);

    // Export ann's data
    let second = call(
        &fx.app,
        "GET",
        "/api/account/archive",
        &[("authorization", &ann_auth)],
        None,
    )
    .await
    .body;

    // Everything but the ids, the author and the dates is the same
    assert_eq!(second["format"], first["format"]);
    assert_eq!(second["handle"], "ann");
    assert_eq!(second["settings"], first["settings"]);
    assert_eq!(second["templates"], first["templates"]);
    let (old, new) = (&first["time_entries"][0], &second["time_entries"][0]);
    assert_eq!(second["time_entries"].as_array().map(Vec::len), Some(1));
    for key in [
        "started_at",
        "minutes",
        "seconds",
        "kind",
        "note",
        "break_activity",
    ] {
        assert_eq!(new[key], old[key], "{key}");
    }
    assert_eq!(new["break_activity"], "Walk");

    // The ids are new
    assert_ne!(new["id"], old["id"]);
    let admin_template = fx
        .db
        .account(&fx.admin)
        .saved_templates()
        .expect("templates");
    let ann_template = fx.db.account(&ann).saved_templates().expect("templates");
    assert_ne!(admin_template[0].row.id, ann_template[0].row.id);

    // Importing the export of the import adds the template and the entry again
    let again = import_as(&fx, &ann_auth, second).await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.body);
    assert_eq!(fx.db.account(&ann).saved_templates().expect("t").len(), 2);
    assert_eq!(fx.db.account(&ann).untied_entries().expect("e").len(), 2);
}

#[tokio::test]
async fn account_import_should_refuse_a_foreign_document() {
    // Keep a settings value that a refused import must not change
    let fx = Fixture::new();
    let (ann, _, ann_auth) = ann_with_token(&fx);
    let file = seeded_export(&fx).await;
    let before = fx.db.settings(&ann).expect("settings");
    type Spoil = fn(&mut Value);
    let cases: [(&str, Spoil); 14] = [
        ("a board archive", |file| {
            file["format"] = json!("pomb-board-archive")
        }),
        ("an empty version", |file| file["pomb_version"] = json!(" ")),
        ("a key of the file", |file| {
            file["token"] = json!("pomb_secret")
        }),
        ("a key of a setting", |file| {
            file["settings"]["api_token"] = json!("x")
        }),
        ("a key of a template", |file| {
            file["templates"][0]["owner"] = json!("x")
        }),
        ("a key of an entry", |file| {
            file["time_entries"][0]["account_id"] = json!("x")
        }),
        ("a role of neither kind", |file| {
            file["role"] = json!("owner")
        }),
        ("a time that is no time", |file| {
            file["exported_at"] = json!("yesterday")
        }),
        ("pinned favorite boards", |file| {
            file["settings"]["favorite_boards"] = json!(["somebody-elses-board"]);
        }),
        ("remembered filters of another instance", |file| {
            file["settings"]["remembered_filters"] =
                json!({"somebody-elses-board": "{\"user\":\"all\"}"});
        }),
        ("a ticking mode no one has", |file| {
            file["settings"]["ticking_mode"] = json!("loud")
        }),
        ("a snapshot that is a number", |file| {
            file["templates"][0]["snapshot"] = json!(7)
        }),
        ("an entry of no kind", |file| {
            file["time_entries"][0]["kind"] = json!("nap")
        }),
        ("a document that is a string", |file| {
            *file = json!("account.json")
        }),
    ];

    let settings_cases: [(&str, Value); 14] = [
        ("pomodoro_minutes", json!(0)),
        ("short_break_minutes", json!(181)),
        ("long_break_minutes", json!(0)),
        ("long_break_every", json!(13)),
        ("alarm_volume", json!(101)),
        ("points_volume", json!(101)),
        ("alarm_sound", json!("kazoo")),
        ("dismissed_hints", json!(["no-such-hint"])),
        (
            "break_activities",
            json!([{"id": "", "name": "Walk", "daily_goal": 1}]),
        ),
        (
            "break_activities",
            json!([{"id": "walk", "name": "Walk", "daily_goal": 0}]),
        ),
        (
            "break_activities",
            json!([
                {"id": "walk", "name": "Walk", "daily_goal": 1},
                {"id": "walk", "name": "Run", "daily_goal": 1}
            ]),
        ),
        (
            "subtask_templates",
            json!([
                {"id": "a", "name": "One", "subtasks": ["x"]},
                {"id": "a", "name": "Two", "subtasks": ["x"]}
            ]),
        ),
        (
            "subtask_templates",
            json!([{"id": "a/b", "name": "One", "subtasks": ["x"]}]),
        ),
        (
            "spent_bookmarks",
            json!([
                {"name": "Weekly", "filters": {}},
                {"name": "Weekly", "filters": {}}
            ]),
        ),
    ];
    let mut spoiled_files = Vec::new();
    for (label, spoil) in cases {
        let mut spoiled = file.clone();
        spoil(&mut spoiled);
        spoiled_files.push((label.to_string(), spoiled));
    }
    for (key, value) in settings_cases {
        let mut spoiled = file.clone();
        spoiled["settings"][key] = value;
        spoiled_files.push((format!("a bad {key}"), spoiled));
    }

    // Each is refused with a 400 and ann's settings, templates and entries stay as they were
    for (label, spoiled) in spoiled_files {
        let refused = import_as(&fx, &ann_auth, spoiled).await;
        assert_eq!(
            refused.status,
            StatusCode::BAD_REQUEST,
            "{label}: {}",
            refused.body
        );
        let settings = fx.db.settings(&ann).expect("settings");
        assert_eq!(settings.full_name, before.full_name, "{label}");
        assert!(
            fx.db.account(&ann).saved_templates().expect("t").is_empty(),
            "{label}"
        );
        assert!(
            fx.db.account(&ann).untied_entries().expect("e").is_empty(),
            "{label}"
        );
    }
}

#[tokio::test]
async fn account_import_should_need_settings_write_at_the_admin_scope() {
    // Issue a token with only settings.read, one with settings.write at the work scope, and
    // one with settings.write at the admin scope
    let fx = Fixture::new();
    let file = seeded_export(&fx).await;
    let token = |name: &str, scope: AuthScope, held: &[Permission]| {
        let (mut record, raw) = new_api_token_record(&fx.admin, name, scope, None);
        record.permissions = Permission::with_required(&held.iter().copied().collect());
        fx.db.create_api_token(&record).expect("token");
        format!("Bearer {raw}")
    };
    let read_only = token("reader", AuthScope::Admin, &[Permission::SettingsRead]);
    let (record, raw) = new_api_token_record(&fx.admin, "worker", AuthScope::Work, None);
    fx.db.create_api_token(&record).expect("token");
    let working = format!("Bearer {raw}");
    let settings_only = token(
        "settings-only",
        AuthScope::Admin,
        &[Permission::SettingsWrite],
    );
    let no_templates = token(
        "no-templates",
        AuthScope::Admin,
        &[Permission::SettingsWrite, Permission::TimeWrite],
    );
    let writer = token(
        "writer",
        AuthScope::Admin,
        &[
            Permission::SettingsWrite,
            Permission::TimeWrite,
            Permission::TemplatesSave,
        ],
    );

    // No credentials are refused
    let anonymous = call(
        &fx.app,
        "POST",
        "/api/account/import",
        &[],
        Some(file.clone()),
    )
    .await;
    assert_eq!(
        anonymous.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        anonymous.body
    );

    // The reader is refused naming the permission
    let refused = import_as(&fx, &read_only, file.clone()).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert_eq!(refused.body["code"], "permission_denied");
    assert_eq!(refused.body["permission"], Permission::SettingsWrite.name());

    // The work scope is refused
    let narrow = import_as(&fx, &working, file.clone()).await;
    assert_eq!(narrow.status, StatusCode::FORBIDDEN, "{}", narrow.body);
    assert_eq!(narrow.body["permission"], Permission::SettingsWrite.name());

    // A token without time.write may not bring entries, and one without templates.save no template
    let no_time = import_as(&fx, &settings_only, file.clone()).await;
    assert_eq!(no_time.status, StatusCode::FORBIDDEN, "{}", no_time.body);
    assert_eq!(no_time.body["permission"], Permission::TimeWrite.name());
    let no_save = import_as(&fx, &no_templates, file.clone()).await;
    assert_eq!(no_save.status, StatusCode::FORBIDDEN, "{}", no_save.body);
    assert_eq!(no_save.body["permission"], Permission::TemplatesSave.name());

    // The same token imports a file that holds only settings
    let mut bare = file.clone();
    bare["templates"] = json!([]);
    bare["time_entries"] = json!([]);
    let bare_import = import_as(&fx, &settings_only, bare).await;
    assert_eq!(bare_import.status, StatusCode::OK, "{}", bare_import.body);

    // Nothing else was written, and the writer's import goes through
    assert_eq!(
        fx.db.account(&fx.admin).saved_templates().expect("t").len(),
        1
    );
    let served = import_as(&fx, &writer, file).await;
    assert_eq!(served.status, StatusCode::OK, "{}", served.body);
    assert_eq!(
        fx.db.account(&fx.admin).saved_templates().expect("t").len(),
        2
    );
}

#[tokio::test]
async fn account_import_should_leave_templates_out_of_a_board_restricted_token() {
    // Issue a token held to the admin's one board
    let fx = Fixture::new();
    let file = seeded_export(&fx).await;
    let (mut record, raw) = new_api_token_record(&fx.admin, "narrow", AuthScope::Admin, None);
    record.boards = BoardAccess::Only(BTreeSet::from([fx.board.clone()]));
    fx.db.create_api_token(&record).expect("token");
    let narrow = format!("Bearer {raw}");

    // A file with a template is refused and writes nothing
    let mut changed = file.clone();
    changed["settings"]["full_name"] = json!("Changed");
    let refused = import_as(&fx, &narrow, changed.clone()).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert_eq!(
        fx.db.settings(&fx.admin).expect("settings").full_name,
        "Admin Person"
    );
    assert_eq!(
        fx.db.account(&fx.admin).saved_templates().expect("t").len(),
        1
    );

    // The same file without templates is restored
    changed["templates"] = json!([]);
    let served = import_as(&fx, &narrow, changed).await;
    assert_eq!(served.status, StatusCode::OK, "{}", served.body);
    assert_eq!(
        fx.db.settings(&fx.admin).expect("settings").full_name,
        "Changed"
    );
    assert_eq!(
        fx.db.account(&fx.admin).saved_templates().expect("t").len(),
        1
    );
}

/// Writes an avatar through [`written_without_hidden`] as a token held to the fixture's board,
/// adding `added` as a favourite with a remembered filter in the middle of the write, and returns
/// the settings the token gets back.
async fn avatar_written_by_a_limited_token(fx: &Fixture, added: String) -> Settings {
    // Issue a token held to the fixture's board
    let (mut record, raw) = new_api_token_record(&fx.admin, "narrow", AuthScope::Admin, None);
    record.boards = BoardAccess::Only(BTreeSet::from([fx.board.clone()]));
    fx.db.create_api_token(&record).expect("token");
    let state = with_limits(
        AppState::new(fx.db.clone(), None, passkey_mode()).with_mode(InstanceMode::Multi),
        unthrottled_limits(),
    );

    // Build a probe route that writes through the auth middleware
    let write = move |account: AccountDb| {
        let added = added.clone();
        async move {
            let settings = written_without_hidden(&account, || {
                account.update_settings_with(|settings| {
                    settings.favorite_boards.push(added.clone());
                    settings.remembered_filters.insert(added, "{}".to_string());
                })?;
                account.set_avatar_image(&png(300))
            })
            .unwrap_or_else(|_| panic!("the write should succeed"));
            Json(settings)
        }
    };
    let probe = Router::new()
        .route("/probe", get(write))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ))
        .with_state(state);

    // Call the probe as the limited token
    let bearer = format!("Bearer {raw}");
    let reply = call(&probe, "GET", "/probe", &[("authorization", &bearer)], None).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    serde_json::from_value(reply.body).expect("settings")
}

#[tokio::test]
async fn written_without_hidden_should_hide_a_favorite_added_during_the_write() {
    let fx = Fixture::new();

    // Add a board outside the token's set
    let outside = fx.db.create_board(&fx.admin, "Outside").expect("board");

    // Write the avatar while a favorite is added
    let settings = avatar_written_by_a_limited_token(&fx, outside.clone()).await;

    // The token sees none of it and the account still stores it
    assert!(settings.favorite_boards.is_empty(), "{settings:?}");
    assert!(settings.remembered_filters.is_empty(), "{settings:?}");
    let stored = fx.db.settings(&fx.admin).expect("settings");
    assert_eq!(stored.favorite_boards, vec![outside]);
}

#[tokio::test]
async fn written_without_hidden_should_keep_the_favorites_the_token_can_see() {
    let fx = Fixture::new();

    // Write the avatar while a favorite inside the token's set is added
    let settings = avatar_written_by_a_limited_token(&fx, fx.board.clone()).await;

    // The token keeps the favorite and its remembered filter
    assert_eq!(settings.favorite_boards, vec![fx.board.clone()]);
    assert!(
        settings.remembered_filters.contains_key(&fx.board),
        "{settings:?}"
    );
}

#[test]
fn account_import_should_get_the_slow_request_timeout() {
    assert!(is_slow(&Method::POST, "/api/account/import"));
    assert!(!is_slow(&Method::GET, "/api/account/import"));
}

#[test]
fn account_import_route_should_be_classified_as_a_write_that_grows_the_database() {
    let entry = ROUTE_ACCESS
        .iter()
        .find(|(method, path, _, _)| *method == Method::POST && *path == "/api/account/import")
        .expect("a ROUTE_ACCESS entry");
    assert_eq!(entry.2, RouteClass::Account);
    assert_eq!(entry.3, Writes::Grows);
}
