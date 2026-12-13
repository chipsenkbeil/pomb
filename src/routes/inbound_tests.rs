use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use axum::http::StatusCode;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::router;
use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{Reply, call, call_bearer, held_disk, none_mode};
use crate::auth::{hash_inbound_address, new_api_token_record};
use crate::db::support::{with_disk, with_limits};
use crate::db::{
    AccountAction, AccountSlot, AdminActionOutcome, ColorDeleteOutcome, Db, InboundPresets,
    MAX_INBOUND_PER_BOARD, NewInbound, NewTaskPlacement, OwnerChange,
};
use crate::disk::{DiskGuard, DiskProbe};
use crate::limit::Limits;
use crate::models::{AccountId, AuthScope, BoardRole, HistoryKind, InstanceMode, TaskRow};
use crate::{AppState, BODY_LIMIT_BYTES};

/// The description cap the API documents, 64 KiB.
const DESCRIPTION_CAP_BYTES: usize = 64 * 1024;

struct Fixture {
    _dir: tempfile::TempDir,
    app: axum::Router,
    state: AppState,
    db: Db,
    admin: AccountId,
    token: String,
    work_token: String,
    board: String,
    column: String,
}

impl Fixture {
    fn new() -> Self {
        Self::with_limits(unthrottled_limits())
    }

    fn with_limits(limits: Limits) -> Self {
        Self::open(limits, None)
    }

    fn with_disk(disk: DiskGuard) -> Self {
        Self::open(unthrottled_limits(), Some(disk))
    }

    fn open(limits: Limits, disk: Option<DiskGuard>) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("inbound.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let admin = db.create_user("admin").expect("admin");
        let (record, token) = new_api_token_record(&admin, "admin", AuthScope::Admin, None);
        db.create_api_token(&record).expect("token");
        let (record, work_token) = new_api_token_record(&admin, "work", AuthScope::Work, None);
        db.create_api_token(&record).expect("token");
        let board = db.create_board(&admin, "Mail").expect("board");
        let column = db.create_column(&board, "Inbox", None).expect("column");
        let state = with_limits(AppState::new(db.clone(), None, passkey_mode()), limits);
        let state = match disk {
            Some(disk) => with_disk(state, disk),
            None => with_disk(state, held_disk(&db)),
        };
        let app = router(state.clone());
        Self {
            _dir: dir,
            app,
            state,
            db,
            admin,
            token,
            work_token,
            board,
            column,
        }
    }

    async fn send(&self, token: &str, method: &str, uri: &str, body: Option<Value>) -> Reply {
        call_bearer(&self.app, token, method, uri, body).await
    }

    async fn admin(&self, method: &str, uri: &str, body: Option<Value>) -> Reply {
        self.send(&self.token, method, uri, body).await
    }

    async fn create(&self, body: Value) -> Reply {
        let uri = format!("/api/boards/{}/inbound-addresses", self.board);
        self.admin("POST", &uri, Some(body)).await
    }

    async fn list(&self) -> Reply {
        let uri = format!("/api/boards/{}/inbound-addresses", self.board);
        self.admin("GET", &uri, None).await
    }

    async fn rotate(&self, id: &str) -> Reply {
        self.admin("POST", &format!("/api/inbound-addresses/{id}/rotate"), None)
            .await
    }

    fn address(&self, name: &str) -> Value {
        json!({"name": name, "column_id": self.column})
    }
}

fn with(mut body: Value, key: &str, value: Value) -> Value {
    body[key] = value;
    body
}

fn text<'a>(reply: &'a Reply, key: &str) -> &'a str {
    reply.body[key].as_str().expect(key)
}

#[tokio::test]
async fn address_should_be_created_listed_rotated_and_deleted() {
    let fx = Fixture::new();
    let created = fx
        .create(with(fx.address(" Support "), "prefix", json!("help")))
        .await;
    assert_eq!(created.status, StatusCode::OK, "{}", created.body);
    let id = text(&created, "id").to_string();
    assert_eq!(created.body["name"], "Support");
    assert_eq!(created.body["prefix"], "help");
    assert_eq!(created.body["column_id"], json!(fx.column));
    assert_eq!(created.body["board_id"], json!(fx.board));
    let address = text(&created, "address").to_string();
    assert_eq!(text(&created, "path"), format!("/api/inbound/{address}"));

    let listed = fx.list().await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    assert_eq!(listed.body.as_array().expect("array").len(), 1);
    assert_eq!(listed.body[0]["id"], json!(id));

    let rotated = fx.rotate(&id).await;
    assert_eq!(rotated.status, StatusCode::OK, "{}", rotated.body);
    assert_eq!(rotated.body["id"], json!(id));
    assert_ne!(text(&rotated, "address"), address);

    let deleted = fx
        .admin("DELETE", &format!("/api/inbound-addresses/{id}"), None)
        .await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    assert!(fx.list().await.body.as_array().expect("array").is_empty());
    let again = fx
        .admin("DELETE", &format!("/api/inbound-addresses/{id}"), None)
        .await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn inbound_address_should_store_and_return_its_presets() {
    let fx = Fixture::new();
    let created = fx.create(fx.address("Presets")).await;
    let id = text(&created, "id").to_string();
    assert_eq!(created.body["color_id"], Value::Null);
    assert_eq!(created.body["member_id"], Value::Null);
    assert_eq!(created.body["labels"], json!([]));
    assert_eq!(created.body["subtasks"], json!([]));
    assert_eq!(created.body["add_sender"], json!(false));

    // Store every preset in one patch
    let color = fx.db.list_colors(&fx.board).expect("colors")[0].id.clone();
    let uri = format!("/api/inbound-addresses/{id}");
    let patched = fx
        .admin(
            "PATCH",
            &uri,
            Some(json!({
                "color_id": color,
                "member_id": fx.admin.as_str(),
                "labels": ["mail", "triage"],
                "subtasks": ["Reply", "File"],
                "add_sender": true,
            })),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
    let expected = json!({
        "color_id": color,
        "member_id": fx.admin.as_str(),
        "labels": ["mail", "triage"],
        "subtasks": ["Reply", "File"],
        "add_sender": true,
    });
    for key in expected.as_object().expect("object").keys() {
        assert_eq!(patched.body[key], expected[key], "{key}");
    }

    // The list and rotate views return them
    let listed = fx.list().await;
    for key in expected.as_object().expect("object").keys() {
        assert_eq!(listed.body[0][key], expected[key], "{key}");
    }
    let rotated = fx.rotate(&id).await;
    for key in expected.as_object().expect("object").keys() {
        assert_eq!(rotated.body[key], expected[key], "{key}");
    }

    // A patch that names one field keeps the rest
    let renamed = fx
        .admin("PATCH", &uri, Some(json!({"labels": ["only"]})))
        .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.body);
    assert_eq!(renamed.body["labels"], json!(["only"]));
    assert_eq!(renamed.body["color_id"], json!(color));
    assert_eq!(renamed.body["subtasks"], json!(["Reply", "File"]));
    assert_eq!(renamed.body["add_sender"], json!(true));

    // A null color and member clear them
    let cleared = fx
        .admin(
            "PATCH",
            &uri,
            Some(json!({"color_id": null, "member_id": null})),
        )
        .await;
    assert_eq!(cleared.status, StatusCode::OK, "{}", cleared.body);
    assert_eq!(cleared.body["color_id"], Value::Null);
    assert_eq!(cleared.body["member_id"], Value::Null);
    assert_eq!(cleared.body["labels"], json!(["only"]));

    // An unknown address answers 404
    let missing = fx
        .admin(
            "PATCH",
            "/api/inbound-addresses/nope",
            Some(json!({"add_sender": true})),
        )
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn inbound_preset_update_should_refuse_an_unknown_color_member_or_label() {
    let fx = Fixture::new();
    let created = fx.create(fx.address("Strict")).await;
    let id = text(&created, "id").to_string();
    let uri = format!("/api/inbound-addresses/{id}");
    let other = fx.db.create_board(&fx.admin, "Other").expect("board");
    let foreign = fx.db.list_colors(&other).expect("colors")[0].id.clone();
    let stranger = fx.db.create_user("stranger").expect("stranger");
    let many: Vec<String> = (0..51).map(|n| format!("label-{n}")).collect();
    let refused = [
        json!({"color_id": "nope"}),
        json!({"color_id": foreign}),
        json!({"member_id": stranger.as_str()}),
        json!({"labels": ["x".repeat(51)]}),
        json!({"labels": many}),
        json!({"subtasks": vec!["x"; 201]}),
        json!({"subtasks": ["y".repeat(501)]}),
        json!({"add_sender": true, "labels": ["x".repeat(51)]}),
    ];

    // Every bad body answers 400
    for body in refused {
        let reply = fx.admin("PATCH", &uri, Some(body.clone())).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{body}: {}",
            reply.body
        );
    }

    // None of them stored anything
    let listed = fx.list().await;
    assert_eq!(listed.body[0]["color_id"], Value::Null);
    assert_eq!(listed.body[0]["member_id"], Value::Null);
    assert_eq!(listed.body[0]["labels"], json!([]));
    assert_eq!(listed.body[0]["subtasks"], json!([]));
    assert_eq!(listed.body[0]["add_sender"], json!(false));
}

#[tokio::test]
async fn inbound_preset_update_should_accept_the_limits_and_drop_blank_entries() {
    let fx = Fixture::new();
    let created = fx.create(fx.address("Limits")).await;
    let uri = format!("/api/inbound-addresses/{}", text(&created, "id"));
    let labels: Vec<String> = (0..49).map(|n| format!("label-{n}")).collect();
    let mut at_limit = labels.clone();
    at_limit.push("x".repeat(50));
    let mut names = vec!["y".repeat(500)];
    names.extend((1..200).map(|n| format!("step {n}")));

    // The most labels and subtasks of the longest names are stored
    let full = fx
        .admin(
            "PATCH",
            &uri,
            Some(json!({"labels": at_limit, "subtasks": names})),
        )
        .await;
    assert_eq!(full.status, StatusCode::OK, "{}", full.body);
    assert_eq!(full.body["labels"].as_array().expect("labels").len(), 50);
    assert_eq!(
        full.body["subtasks"].as_array().expect("subtasks").len(),
        200
    );

    // Blanks, padding and repeats are cleaned away
    let cleaned = fx
        .admin(
            "PATCH",
            &uri,
            Some(json!({"labels": [" mail ", "", "mail"], "subtasks": ["", " Reply "]})),
        )
        .await;
    assert_eq!(cleaned.status, StatusCode::OK, "{}", cleaned.body);
    assert_eq!(cleaned.body["labels"], json!(["mail"]));
    assert_eq!(cleaned.body["subtasks"], json!(["Reply"]));
}

#[tokio::test]
async fn inbound_address_should_store_its_attachment_filters_and_html_switches() {
    // Create an address that starts with no filters
    let fx = Fixture::new();
    let created = fx.create(fx.address("Filters")).await;
    let id = text(&created, "id").to_string();
    assert_eq!(created.body["attachment_allow"], json!([]));
    assert_eq!(created.body["attachment_deny"], json!([]));
    assert_eq!(created.body["html_line_breaks"], json!(false));
    assert_eq!(created.body["html_over_text"], json!(false));

    // Store every filter and switch in one patch, cleaned the way labels are
    let uri = format!("/api/inbound-addresses/{id}");
    let patched = fx
        .admin(
            "PATCH",
            &uri,
            Some(json!({
                "attachment_allow": [" *.pdf ", "", "*.pdf", "report-*"],
                "attachment_deny": ["*.exe"],
                "html_line_breaks": true,
                "html_over_text": true,
            })),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
    let expected = json!({
        "attachment_allow": ["*.pdf", "report-*"],
        "attachment_deny": ["*.exe"],
        "html_line_breaks": true,
        "html_over_text": true,
    });
    for key in expected.as_object().expect("object").keys() {
        assert_eq!(patched.body[key], expected[key], "{key}");
    }

    // The list and rotate views return them
    let listed = fx.list().await;
    for key in expected.as_object().expect("object").keys() {
        assert_eq!(listed.body[0][key], expected[key], "{key}");
    }
    let rotated = fx.rotate(&id).await;
    for key in expected.as_object().expect("object").keys() {
        assert_eq!(rotated.body[key], expected[key], "{key}");
    }

    // A patch that names one field keeps the rest
    let kept = fx
        .admin("PATCH", &uri, Some(json!({"attachment_deny": []})))
        .await;
    assert_eq!(kept.status, StatusCode::OK, "{}", kept.body);
    assert_eq!(kept.body["attachment_deny"], json!([]));
    assert_eq!(kept.body["attachment_allow"], expected["attachment_allow"]);
    assert_eq!(kept.body["html_line_breaks"], json!(true));
    assert_eq!(kept.body["html_over_text"], json!(true));

    // The switches turn off again
    let off = fx
        .admin(
            "PATCH",
            &uri,
            Some(json!({"html_line_breaks": false, "html_over_text": false})),
        )
        .await;
    assert_eq!(off.status, StatusCode::OK, "{}", off.body);
    assert_eq!(off.body["html_line_breaks"], json!(false));
    assert_eq!(off.body["html_over_text"], json!(false));
    assert_eq!(off.body["attachment_allow"], expected["attachment_allow"]);
}

#[tokio::test]
async fn inbound_filter_update_should_refuse_too_many_or_too_long_patterns() {
    // Store one pattern and a label to check against later
    let fx = Fixture::new();
    let created = fx.create(fx.address("Capped")).await;
    let uri = format!("/api/inbound-addresses/{}", text(&created, "id"));
    let kept = fx
        .admin(
            "PATCH",
            &uri,
            Some(json!({"attachment_allow": ["*.pdf"], "labels": ["kept"]})),
        )
        .await;
    assert_eq!(kept.status, StatusCode::OK, "{}", kept.body);
    let many: Vec<String> = (0..21).map(|n| format!("file-{n}-*")).collect();
    let refused = [
        ("attachment_allow", json!(many)),
        ("attachment_deny", json!(many)),
        ("attachment_allow", json!(["x".repeat(101)])),
        ("attachment_deny", json!(["x".repeat(101)])),
    ];

    // Every bad list answers 400 and names its field, with the rest of the body unstored
    for (field, list) in refused {
        let body = json!({
            field: list,
            "labels": ["changed"],
            "add_sender": true,
            "html_over_text": true,
        });
        let reply = fx.admin("PATCH", &uri, Some(body)).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{field}: {}",
            reply.body
        );
        let message = reply.body["message"].as_str().expect("message");
        assert!(message.starts_with(field), "{field}: {message}");
    }
    let listed = fx.list().await;
    assert_eq!(listed.body[0]["attachment_allow"], json!(["*.pdf"]));
    assert_eq!(listed.body[0]["attachment_deny"], json!([]));
    assert_eq!(listed.body[0]["labels"], json!(["kept"]));
    assert_eq!(listed.body[0]["add_sender"], json!(false));
    assert_eq!(listed.body[0]["html_over_text"], json!(false));

    // The most patterns of the longest length are stored
    let at_limit: Vec<String> = (0..20)
        .map(|n| format!("{n:02}{}", "x".repeat(98)))
        .collect();
    let full = fx
        .admin(
            "PATCH",
            &uri,
            Some(json!({"attachment_allow": at_limit, "attachment_deny": at_limit})),
        )
        .await;
    assert_eq!(full.status, StatusCode::OK, "{}", full.body);
    assert_eq!(full.body["attachment_allow"], json!(at_limit));
    assert_eq!(full.body["attachment_deny"], json!(at_limit));
}

#[tokio::test]
async fn copying_a_palette_should_move_the_preset_color_to_the_new_color() {
    let fx = Fixture::new();

    // Set a palette color on a new address
    let created = fx.create(fx.address("Copied")).await;
    let uri = format!("/api/inbound-addresses/{}", text(&created, "id"));
    let old = fx.db.list_colors(&fx.board).expect("colors")[0].clone();
    let set = fx
        .admin("PATCH", &uri, Some(json!({"color_id": old.id})))
        .await;
    assert_eq!(set.status, StatusCode::OK, "{}", set.body);
    let source = fx.db.create_board(&fx.admin, "Source").expect("board");

    // Copy the palette of another board over this one
    let copy_uri = format!("/api/boards/{}/colors/copy-from", fx.board);
    let copied = fx
        .admin("POST", &copy_uri, Some(json!({"source_board_id": source})))
        .await;
    assert_eq!(copied.status, StatusCode::OK, "{}", copied.body);

    // The address names the new color of the same value
    let listed = fx.list().await;
    let now = listed.body[0]["color_id"].as_str().expect("color_id");
    let renewed = fx
        .db
        .list_colors(&fx.board)
        .expect("colors")
        .into_iter()
        .find(|color| color.id == now)
        .expect("the preset color is in the palette");
    assert_ne!(renewed.id, old.id);
    assert_eq!(renewed.value, old.value);
}

#[tokio::test]
async fn deleting_a_preset_color_should_clear_it_from_the_address() {
    let fx = Fixture::new();
    let created = fx.create(fx.address("Colored")).await;
    let uri = format!("/api/inbound-addresses/{}", text(&created, "id"));
    let color = fx
        .db
        .list_colors(&fx.board)
        .expect("colors")
        .into_iter()
        .find(|color| !color.is_default)
        .expect("a color that is not the default");

    // Set a palette color on the address
    let set = fx
        .admin("PATCH", &uri, Some(json!({"color_id": color.id})))
        .await;
    assert_eq!(set.status, StatusCode::OK, "{}", set.body);

    // Delete the color
    let deleted = fx.db.delete_color(&color.id).expect("delete");
    assert!(matches!(deleted, ColorDeleteOutcome::Deleted));

    // The address no longer names it
    let listed = fx.list().await;
    assert_eq!(listed.body[0]["color_id"], Value::Null);
}

#[tokio::test]
async fn address_should_hold_at_least_128_bits_of_randomness_after_its_prefix() {
    let fx = Fixture::new();
    let plain = fx.create(fx.address("Plain")).await;
    let plain = text(&plain, "address");
    assert!(plain.len() >= 32, "{plain}");
    assert!(plain.chars().all(|c| c.is_ascii_hexdigit()), "{plain}");
    let prefixed = fx
        .create(with(fx.address("Prefixed"), "prefix", json!("team-a")))
        .await;
    let prefixed = text(&prefixed, "address");
    let secret = prefixed.strip_prefix("team-a-").expect("prefix");
    assert!(secret.len() >= 32, "{secret}");
    assert!(secret.chars().all(|c| c.is_ascii_hexdigit()), "{secret}");
    let other = fx.create(fx.address("Other")).await;
    assert_ne!(text(&other, "address"), plain);
}

#[tokio::test]
async fn address_should_be_stored_only_as_a_hash() {
    let fx = Fixture::new();
    let created = fx.create(fx.address("Hashed")).await;
    let id = text(&created, "id");
    let address = text(&created, "address");
    let stored = fx.db.inbound_address(id).expect("read").expect("address");
    assert_eq!(stored.token_hash, hash_inbound_address(address));
    assert!(
        !serde_json::to_string(&stored)
            .expect("json")
            .contains(address)
    );
    assert!(!format!("{stored:?}").contains(&stored.token_hash));
    let found = fx.db.inbound_by_address(address).expect("lookup");
    assert_eq!(found.map(|row| row.id), Some(id.to_string()));
    assert!(fx.db.inbound_by_address("nope").expect("lookup").is_none());
}

#[tokio::test]
async fn address_should_appear_only_in_the_create_and_rotate_responses() {
    let fx = Fixture::new();
    let created = fx.create(fx.address("Once")).await;
    let id = text(&created, "id");
    let address = text(&created, "address");
    assert!(!fx.list().await.body.to_string().contains(address));
    let page = fx
        .admin(
            "GET",
            &format!("/b/{}/settings/add-from-email", fx.board),
            None,
        )
        .await;
    assert!(!page.body.to_string().contains(address));
    let rotated = fx.rotate(id).await;
    let fresh = text(&rotated, "address");
    assert!(!fx.list().await.body.to_string().contains(fresh));
}

#[tokio::test]
async fn rotated_address_should_stop_working_at_once() {
    let fx = Fixture::new();
    let created = fx.create(fx.address("Rotating")).await;
    let id = text(&created, "id").to_string();
    let old = text(&created, "address").to_string();
    assert!(fx.db.inbound_by_address(&old).expect("lookup").is_some());
    let rotated = fx.rotate(&id).await;
    let fresh = text(&rotated, "address").to_string();
    assert!(fx.db.inbound_by_address(&old).expect("lookup").is_none());
    let found = fx.db.inbound_by_address(&fresh).expect("lookup");
    assert_eq!(found.map(|row| row.id), Some(id));
}

#[tokio::test]
async fn rotating_should_keep_the_prefix() {
    let fx = Fixture::new();
    let created = fx
        .create(with(fx.address("Kept"), "prefix", json!("sales")))
        .await;
    let rotated = fx.rotate(text(&created, "id")).await;
    assert!(text(&rotated, "address").starts_with("sales-"));
    assert_eq!(rotated.body["prefix"], "sales");
}

#[tokio::test]
async fn deleted_address_should_stop_working() {
    let fx = Fixture::new();
    let created = fx.create(fx.address("Doomed")).await;
    let address = text(&created, "address").to_string();
    fx.admin(
        "DELETE",
        &format!("/api/inbound-addresses/{}", text(&created, "id")),
        None,
    )
    .await;
    assert!(
        fx.db
            .inbound_by_address(&address)
            .expect("lookup")
            .is_none()
    );
}

#[tokio::test]
async fn twenty_first_address_should_be_refused_and_the_twentieth_accepted() {
    let fx = Fixture::new();
    for n in 0..MAX_INBOUND_PER_BOARD {
        let reply = fx.create(fx.address(&format!("Address {n}"))).await;
        assert_eq!(reply.status, StatusCode::OK, "address {n}: {}", reply.body);
    }
    let refused = fx.create(fx.address("One too many")).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(refused.code.as_deref(), Some("quota_exceeded"));
    let other = fx.db.create_board(&fx.admin, "Other").expect("board");
    let column = fx.db.create_column(&other, "Inbox", None).expect("column");
    let apart = fx
        .admin(
            "POST",
            &format!("/api/boards/{other}/inbound-addresses"),
            Some(json!({"name": "Apart", "column_id": column})),
        )
        .await;
    assert_eq!(apart.status, StatusCode::OK, "{}", apart.body);
}

#[tokio::test]
async fn invalid_input_should_be_refused_with_a_400() {
    let fx = Fixture::new();
    let long_name = "n".repeat(101);
    let long_prefix = "p".repeat(33);
    for body in [
        json!({"column_id": fx.column}),
        fx.address("   "),
        fx.address(&long_name),
        json!({"name": "No column"}),
        with(fx.address("Upper"), "prefix", json!("Help")),
        with(fx.address("Space"), "prefix", json!("a b")),
        with(fx.address("Dot"), "prefix", json!("a.b")),
        with(fx.address("Lead"), "prefix", json!("-a")),
        with(fx.address("Trail"), "prefix", json!("a-")),
        with(fx.address("Long"), "prefix", json!(long_prefix)),
        with(fx.address("Unknown"), "column_id", json!("nope")),
    ] {
        let reply = fx.create(body.clone()).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{body}: {}",
            reply.body
        );
    }
    assert!(fx.list().await.body.as_array().expect("array").is_empty());
}

#[tokio::test]
async fn empty_or_null_prefix_should_mean_none() {
    let fx = Fixture::new();
    for prefix in [json!(""), Value::Null] {
        let reply = fx.create(with(fx.address("None"), "prefix", prefix)).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        assert_eq!(reply.body["prefix"], "");
    }
}

#[tokio::test]
async fn column_of_another_board_should_look_like_a_missing_column() {
    let fx = Fixture::new();
    let other = fx.db.create_board(&fx.admin, "Other").expect("board");
    let foreign = fx.db.create_column(&other, "Inbox", None).expect("column");
    let foreign = fx
        .create(with(fx.address("X"), "column_id", json!(foreign)))
        .await;
    let missing = fx
        .create(with(fx.address("X"), "column_id", json!("absent")))
        .await;
    assert_eq!(foreign.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        (foreign.status, &foreign.body),
        (missing.status, &missing.body)
    );
}

#[tokio::test]
async fn missing_board_and_address_should_be_404() {
    let fx = Fixture::new();
    let created = fx
        .admin(
            "POST",
            "/api/boards/absent/inbound-addresses",
            Some(fx.address("Lost")),
        )
        .await;
    assert_eq!(created.status, StatusCode::NOT_FOUND);
    let listed = fx
        .admin("GET", "/api/boards/absent/inbound-addresses", None)
        .await;
    assert_eq!(listed.status, StatusCode::NOT_FOUND);
    assert_eq!(fx.rotate("absent").await.status, StatusCode::NOT_FOUND);
    let deleted = fx
        .admin("DELETE", "/api/inbound-addresses/absent", None)
        .await;
    assert_eq!(deleted.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn addresses_should_need_the_inbound_manage_permission() {
    let fx = Fixture::new();
    let created = fx.create(fx.address("Guarded")).await;
    let id = text(&created, "id");
    let address = text(&created, "address").to_string();
    let board_uri = format!("/api/boards/{}/inbound-addresses", fx.board);
    let rotate_uri = format!("/api/inbound-addresses/{id}/rotate");
    let delete_uri = format!("/api/inbound-addresses/{id}");
    for (method, uri, body) in [
        ("GET", board_uri.as_str(), None),
        ("POST", board_uri.as_str(), Some(fx.address("Sneaky"))),
        ("POST", rotate_uri.as_str(), None),
        (
            "PATCH",
            delete_uri.as_str(),
            Some(json!({"add_sender": true})),
        ),
        ("DELETE", delete_uri.as_str(), None),
    ] {
        let reply = fx.send(&fx.work_token, method, uri, body).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{method} {uri}");
        assert_eq!(reply.code.as_deref(), Some("permission_denied"));
        assert_eq!(reply.body["permission"], "inbound.manage");
    }
    assert!(
        fx.db
            .inbound_by_address(&address)
            .expect("lookup")
            .is_some()
    );
    assert_eq!(fx.list().await.body.as_array().expect("array").len(), 1);
    assert_eq!(fx.list().await.body[0]["add_sender"], json!(false));
}

#[tokio::test]
async fn deleting_a_board_should_remove_its_addresses_and_their_lookups() {
    let fx = Fixture::new();
    let doomed = fx.create(fx.address("Doomed")).await;
    let address = text(&doomed, "address").to_string();
    let id = text(&doomed, "id").to_string();
    let spared_board = fx.db.create_board(&fx.admin, "Spared").expect("board");
    let spared_column = fx
        .db
        .create_column(&spared_board, "In", None)
        .expect("column");
    let spared = fx
        .admin(
            "POST",
            &format!("/api/boards/{spared_board}/inbound-addresses"),
            Some(json!({"name": "Kept", "column_id": spared_column})),
        )
        .await;
    let spared_address = text(&spared, "address").to_string();

    let deleted = fx
        .admin("DELETE", &format!("/api/boards/{}", fx.board), None)
        .await;
    assert!(deleted.status.is_success(), "{}", deleted.body);
    assert!(fx.db.inbound_address(&id).expect("read").is_none());
    assert!(
        fx.db
            .inbound_by_address(&address)
            .expect("lookup")
            .is_none()
    );
    assert!(
        fx.db
            .inbound_by_address(&spared_address)
            .expect("lookup")
            .is_some()
    );
}

#[tokio::test]
async fn deleting_a_column_should_delete_the_addresses_that_name_it() {
    let fx = Fixture::new();
    let doomed = fx
        .db
        .create_column(&fx.board, "Doomed", None)
        .expect("column");
    let lost = fx
        .create(with(fx.address("Lost"), "column_id", json!(doomed)))
        .await;
    let kept = fx.create(fx.address("Kept")).await;
    let deleted = fx
        .admin("DELETE", &format!("/api/columns/{doomed}"), None)
        .await;
    assert!(deleted.status.is_success(), "{}", deleted.body);
    let lost_address = text(&lost, "address");
    assert!(
        fx.db
            .inbound_by_address(lost_address)
            .expect("lookup")
            .is_none()
    );
    assert!(
        fx.db
            .inbound_address(text(&lost, "id"))
            .expect("read")
            .is_none()
    );
    assert!(
        fx.db
            .inbound_by_address(text(&kept, "address"))
            .expect("lookup")
            .is_some()
    );
}

#[tokio::test]
async fn addresses_should_not_appear_in_the_board_archive() {
    let fx = Fixture::new();
    let created = fx.create(fx.address("Private")).await;
    let address = text(&created, "address");
    let hash = hash_inbound_address(address);
    let archive = fx
        .admin(
            "GET",
            &format!("/api/boards/{}/export-data", fx.board),
            None,
        )
        .await;
    assert_eq!(archive.status, StatusCode::OK, "{}", archive.body);
    let body = archive.body.to_string();
    assert!(!body.contains(address));
    assert!(!body.contains(&hash));
}

#[tokio::test]
async fn addresses_should_count_toward_the_account_stored_bytes() {
    let fx = Fixture::new();
    let held = |fx: &Fixture| fx.db.stored_bytes_by_account().expect("usage")[fx.admin.as_str()];
    let before = held(&fx);
    let created = fx.create(fx.address("Counted")).await;
    assert!(held(&fx) > before);
    fx.admin(
        "DELETE",
        &format!("/api/inbound-addresses/{}", text(&created, "id")),
        None,
    )
    .await;
    assert_eq!(held(&fx), before);
}

struct Browser {
    _dir: tempfile::TempDir,
    app: axum::Router,
    db: Db,
    owner: AccountId,
    board: String,
    column: String,
}

impl Browser {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("browser.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let owner = db.ensure_owner("owner").expect("owner").account_id();
        let board = db.create_board(&owner, "Mail").expect("board");
        let column = db.create_column(&board, "Inbox", None).expect("column");
        let state = with_limits(
            with_disk(
                AppState::new(db.clone(), None, none_mode(None)),
                held_disk(&db),
            ),
            unthrottled_limits(),
        );
        Self {
            _dir: dir,
            app: router(state),
            db,
            owner,
            board,
            column,
        }
    }

    async fn page(&self) -> Reply {
        let uri = format!("/b/{}/settings/add-from-email", self.board);
        call(&self.app, "GET", &uri, &[], None).await
    }
}

#[tokio::test]
async fn settings_tab_should_list_each_address_with_its_prefix_and_column() {
    let fx = Browser::new();
    let issued = fx
        .db
        .create_inbound(NewInbound {
            board_id: fx.board.clone(),
            name: "Support".to_string(),
            prefix: "help".to_string(),
            column_id: fx.column.clone(),
        })
        .expect("address");
    let page = fx.page().await;
    assert_eq!(page.status, StatusCode::OK);
    let html = page.body.as_str().expect("html");
    assert!(html.contains(&format!("data-inbound-id=\"{}\"", issued.row.id)));
    assert!(html.contains("Support"));
    assert!(html.contains("<code>help</code>"));
    assert!(html.contains("Inbox"));
    assert!(html.contains("id=\"ib-form\""));
    assert!(html.contains("data-page=\"board-settings-inbound\""));
    assert!(!html.contains(&issued.address));
}

#[tokio::test]
async fn settings_tab_should_show_the_empty_state_and_not_the_unsupported_notice() {
    let fx = Browser::new();
    let page = fx.page().await;
    let html = page.body.as_str().expect("html");
    assert!(!html.contains("does not support creating tasks by email"));
    assert!(html.contains("id=\"ib-empty\""));
    assert!(html.contains("No inbound addresses yet."));
    assert!(!html.contains("class=\"inbound-row\""));
}

#[tokio::test]
async fn settings_tab_should_offer_the_task_settings_of_each_address() {
    let fx = Browser::new();
    let stranger = fx.db.create_user("guest").expect("second user");

    // Store one address with every preset and one with none
    let mut seed = Db::new_task_row(&fx.column, None, "Seed", 1, None);
    seed.labels = vec!["mail".to_string(), "triage".to_string()];
    fx.db
        .insert_task(seed, NewTaskPlacement::Bottom)
        .expect("seed");
    let color = fx.db.list_colors(&fx.board).expect("colors")[0].clone();
    fx.db
        .create_inbound(NewInbound {
            board_id: fx.board.clone(),
            name: "Plain".to_string(),
            prefix: String::new(),
            column_id: fx.column.clone(),
        })
        .expect("address");
    let issued = fx
        .db
        .create_inbound(NewInbound {
            board_id: fx.board.clone(),
            name: "Support".to_string(),
            prefix: String::new(),
            column_id: fx.column.clone(),
        })
        .expect("address");
    fx.db
        .set_inbound_presets(
            &issued.row.id,
            InboundPresets {
                color_id: Some(color.id.clone()),
                member_id: Some(fx.owner.as_str().to_string()),
                labels: vec!["triage".to_string(), "gone".to_string()],
                subtasks: vec!["Reply".to_string(), "Tom & Jerry".to_string()],
                add_sender: true,
                attachment_allow: Vec::new(),
                attachment_deny: Vec::new(),
                html_line_breaks: false,
                html_over_text: false,
            },
        )
        .expect("store")
        .expect("address");

    // Open the settings page
    let page = fx.page().await;
    assert_eq!(page.status, StatusCode::OK);
    let html = page.body.as_str().expect("html");

    // The rows carry their presets, escaped, and each has a button that opens the dialog
    assert_eq!(html.matches("class=\"kf-btn ib-settings\"").count(), 2);
    assert!(html.contains(&format!("data-color-id=\"{}\"", color.id)));
    assert!(html.contains(&format!("data-member-id=\"{}\"", fx.owner.as_str())));
    assert!(html.contains("data-labels=\"[&quot;triage&quot;,&quot;gone&quot;]\""));
    assert!(html.contains("data-subtasks=\"[&quot;Reply&quot;,&quot;Tom &amp; Jerry&quot;]\""));
    assert!(html.contains("data-add-sender=\"true\""));
    assert!(html.contains(
        "data-color-id=\"\" data-member-id=\"\" data-labels=\"[]\" data-subtasks=\"[]\" data-add-sender=\"false\""
    ));

    // The dialog offers the board's colors and labels and only the account as a member
    assert!(html.contains("id=\"ib-settings-overlay\""));
    assert!(html.contains(&format!("<option value=\"{}\">", color.id)));
    assert!(html.contains("<option value=\"\">None (board default)</option>"));
    assert!(html.contains(&format!("<option value=\"{}\">", fx.owner.as_str())));
    assert!(!html.contains(&format!("<option value=\"{}\">", stranger.as_str())));
    assert!(html.contains("<option value=\"mail\">mail</option>"));
    assert!(html.contains("<option value=\"triage\">triage</option>"));
    assert!(html.contains("id=\"ib-settings-subtasks\""));
    assert!(html.contains("id=\"ib-settings-sender\""));
    assert!(html.contains("id=\"ib-settings-save\""));
}

#[tokio::test]
async fn settings_tab_should_offer_the_advanced_inbound_settings() {
    let fx = Browser::new();

    // Store one address with no settings and one with the advanced settings
    fx.db
        .create_inbound(NewInbound {
            board_id: fx.board.clone(),
            name: "Plain".to_string(),
            prefix: String::new(),
            column_id: fx.column.clone(),
        })
        .expect("address");
    let issued = fx
        .db
        .create_inbound(NewInbound {
            board_id: fx.board.clone(),
            name: "Support".to_string(),
            prefix: String::new(),
            column_id: fx.column.clone(),
        })
        .expect("address");
    fx.db
        .set_inbound_presets(
            &issued.row.id,
            InboundPresets {
                color_id: None,
                member_id: None,
                labels: Vec::new(),
                subtasks: Vec::new(),
                add_sender: false,
                attachment_allow: vec!["*.pdf".to_string(), "Tom & Jerry*".to_string()],
                attachment_deny: vec!["*.exe".to_string()],
                html_line_breaks: true,
                html_over_text: false,
            },
        )
        .expect("store")
        .expect("address");

    // Open the settings page
    let page = fx.page().await;
    assert_eq!(page.status, StatusCode::OK);
    let html = page.body.as_str().expect("html");

    // The rows carry their lists, escaped, and their switches
    assert!(html.contains(
        "data-attachment-allow=\"[&quot;*.pdf&quot;,&quot;Tom &amp; Jerry*&quot;]\" data-attachment-deny=\"[&quot;*.exe&quot;]\" data-html-line-breaks=\"true\" data-html-over-text=\"false\""
    ));
    assert!(html.contains(
        "data-attachment-allow=\"[]\" data-attachment-deny=\"[]\" data-html-line-breaks=\"false\" data-html-over-text=\"false\""
    ));

    // The dialog has an Advanced section with the four controls
    assert!(html.contains("<h3>Advanced</h3>"));
    assert!(html.contains("<textarea id=\"ib-settings-allow\""));
    assert!(html.contains("<textarea id=\"ib-settings-deny\""));
    assert!(html.contains("Attachment whitelist"));
    assert!(html.contains("Attachment blacklist"));
    assert!(html.contains("<input type=\"checkbox\" id=\"ib-settings-line-breaks\">"));
    assert!(html.contains("<input type=\"checkbox\" id=\"ib-settings-html-first\">"));
}

struct Sent {
    status: StatusCode,
    retry_after: Option<String>,
    error_code: Option<String>,
    body: Value,
}

async fn post_mail(
    app: &axum::Router,
    address: &str,
    content_type: Option<&str>,
    body: Vec<u8>,
) -> Sent {
    let mut builder = axum::http::Request::builder()
        .method("POST")
        .uri(format!("/api/inbound/{address}"));
    if let Some(content_type) = content_type {
        builder = builder.header("content-type", content_type);
    }
    let response = app
        .clone()
        .oneshot(builder.body(axum::body::Body::from(body)).expect("request"))
        .await
        .expect("oneshot");
    let status = response.status();
    let retry_after = response
        .headers()
        .get("retry-after")
        .map(|value| value.to_str().expect("ascii").to_string());
    let error_code = response
        .headers()
        .get("x-pomb-error-code")
        .map(|value| value.to_str().expect("ascii").to_string());
    let bytes = axum::body::to_bytes(response.into_body(), BODY_LIMIT_BYTES)
        .await
        .expect("body");
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
    Sent {
        status,
        retry_after,
        error_code,
        body,
    }
}

async fn post_json(app: &axum::Router, address: &str, mail: &Value) -> Sent {
    post_mail(
        app,
        address,
        Some("application/json"),
        mail.to_string().into_bytes(),
    )
    .await
}

impl Fixture {
    async fn issue(&self) -> String {
        let created = self.create(self.address("Mail")).await;
        assert_eq!(created.status, StatusCode::OK, "{}", created.body);
        text(&created, "address").to_string()
    }

    fn tasks(&self) -> Vec<TaskRow> {
        self.db.board_tasks(&self.board).expect("tasks")
    }

    fn stored_address(&self) -> String {
        let new = NewInbound {
            board_id: self.board.clone(),
            name: "Mail".to_string(),
            prefix: String::new(),
            column_id: self.column.clone(),
        };
        self.db.create_inbound(new).expect("address").address
    }
}

#[tokio::test]
async fn post_should_create_one_task_in_the_column_with_the_subject_and_text() {
    let fx = Fixture::new();
    let address = fx.issue().await;
    let sent = post_json(
        &fx.app,
        &address,
        &json!({"subject": "  Fix the printer ", "text": "It jams.\nAgain."}),
    )
    .await;
    assert_eq!(sent.status, StatusCode::CREATED, "{}", sent.body);
    let tasks = fx.tasks();
    assert_eq!(tasks.len(), 1);
    assert_eq!(sent.body["task_id"], json!(tasks[0].id));
    assert_eq!(tasks[0].name, "Fix the printer");
    assert_eq!(tasks[0].description, "It jams.\nAgain.");
    assert_eq!(tasks[0].column_id, fx.column);
    assert_eq!(tasks[0].history[0].actor, "email");
}

impl Fixture {
    async fn issue_with(&self, patch: Value) -> (String, String) {
        let created = self.create(self.address("Mail")).await;
        let id = text(&created, "id").to_string();
        let uri = format!("/api/inbound-addresses/{id}");
        let patched = self.admin("PATCH", &uri, Some(patch)).await;
        assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
        (id, text(&created, "address").to_string())
    }

    fn seed_labels(&self, labels: &[&str]) {
        let mut row = Db::new_task_row(&self.column, None, "Seed", 1, None);
        row.labels = labels.iter().map(ToString::to_string).collect();
        self.db
            .insert_task(row, NewTaskPlacement::Bottom)
            .expect("seed");
    }

    fn described(&self, subject: &str) -> String {
        self.tasks()
            .into_iter()
            .find(|task| task.name == subject)
            .expect("task")
            .description
    }

    fn mailed(&self) -> Vec<TaskRow> {
        let mut tasks = self.tasks();
        tasks.retain(|task| task.name != "Seed");
        tasks
    }
}

#[tokio::test]
async fn post_should_apply_the_presets_to_the_new_task() {
    // Store every preset on an address, with labels the board holds
    let fx = Fixture::new();
    fx.seed_labels(&["mail", "triage"]);
    let color = fx
        .db
        .list_colors(&fx.board)
        .expect("colors")
        .into_iter()
        .find(|color| !color.is_default)
        .expect("a color that is not the default");
    let (_, address) = fx
        .issue_with(json!({
            "color_id": color.id,
            "member_id": fx.admin.as_str(),
            "labels": ["triage", "mail"],
            "subtasks": ["Reply", "File"],
        }))
        .await;

    // Two mails each get the presets, with subtask ids of their own
    for subject in ["One", "Two"] {
        let sent = post_json(&fx.app, &address, &json!({"subject": subject})).await;
        assert_eq!(sent.status, StatusCode::CREATED, "{}", sent.body);
    }
    let tasks = fx.mailed();
    assert_eq!(tasks.len(), 2);
    for task in &tasks {
        assert_eq!(task.color_id.as_deref(), Some(color.id.as_str()));
        assert_eq!(task.member_ids, [fx.admin.as_str()]);
        assert_eq!(task.labels, ["triage", "mail"]);
        let names: Vec<_> = task.subtasks.iter().map(|sub| sub.name.as_str()).collect();
        assert_eq!(names, ["Reply", "File"]);
        assert!(
            task.subtasks
                .iter()
                .all(|sub| !sub.done && !sub.id.is_empty())
        );
    }
    let ids: Vec<_> = tasks
        .iter()
        .flat_map(|task| task.subtasks.iter().map(|sub| sub.id.as_str()))
        .collect();
    let unique: HashSet<_> = ids.iter().collect();
    assert_eq!(unique.len(), ids.len());
}

#[tokio::test]
async fn post_should_join_the_preset_member_to_the_default_members_once() {
    let fx = Fixture::new();
    let (_, address) = fx.issue_with(json!({"member_id": fx.admin.as_str()})).await;
    let config = format!("/api/boards/{}/config", fx.board);
    let set = fx
        .admin("PUT", &config, Some(json!({"default_member": "creator"})))
        .await;
    assert_eq!(set.status, StatusCode::OK, "{}", set.body);
    let sent = post_json(&fx.app, &address, &json!({"subject": "Owned"})).await;
    assert_eq!(sent.status, StatusCode::CREATED, "{}", sent.body);
    assert_eq!(fx.mailed()[0].member_ids, [fx.admin.as_str()]);
}

#[tokio::test]
async fn post_should_add_the_sender_only_when_the_switch_is_on() {
    let fx = Fixture::new();
    let (id, address) = fx.issue_with(json!({"add_sender": false})).await;
    let cap = DESCRIPTION_CAP_BYTES;

    // With the switch off the sender is absent
    let off = post_json(
        &fx.app,
        &address,
        &json!({"subject": "Off", "text": "Hi", "from": "ann@example.com"}),
    )
    .await;
    assert_eq!(off.status, StatusCode::CREATED, "{}", off.body);
    let described = |subject: &str| {
        let tasks = fx.mailed();
        let task = tasks
            .iter()
            .find(|task| task.name == subject)
            .expect(subject);
        task.description.clone()
    };
    assert_eq!(described("Off"), "Hi");

    // With it on every alias ends the description with the cleaned sender
    let uri = format!("/api/inbound-addresses/{id}");
    let on = fx
        .admin("PATCH", &uri, Some(json!({"add_sender": true})))
        .await;
    assert_eq!(on.status, StatusCode::OK, "{}", on.body);
    let long = "s".repeat(400);
    let cut = format!("Hi\n\nFrom: {}", "s".repeat(320));
    let cases = [
        (
            "Plain",
            json!({"text": "Hi", "from": "ann@example.com"}),
            "Hi\n\nFrom: ann@example.com",
        ),
        (
            "Postmark",
            json!({"text": "Hi", "From": " bob\u{7}@example.com\n"}),
            "Hi\n\nFrom: bob@example.com",
        ),
        (
            "Mailgun",
            json!({"text": "Hi", "sender": "cy@example.com"}),
            "Hi\n\nFrom: cy@example.com",
        ),
        (
            "Capital",
            json!({"text": "Hi", "Sender": "di@example.com"}),
            "Hi\n\nFrom: di@example.com",
        ),
        ("Blank", json!({"text": "Hi", "from": "  \u{7} "}), "Hi"),
        ("Absent", json!({"text": "Hi"}), "Hi"),
        (
            "Bodiless",
            json!({"from": "ed@example.com"}),
            "From: ed@example.com",
        ),
        ("Long", json!({"text": "Hi", "from": long}), cut.as_str()),
    ];
    for (subject, mail, expected) in cases {
        let sent = post_json(&fx.app, &address, &with(mail, "subject", json!(subject))).await;
        assert_eq!(sent.status, StatusCode::CREATED, "{subject}: {}", sent.body);
        assert_eq!(described(subject), expected, "{subject}");
    }

    // A body at the cap and one past it are cut so the description stays within the cap
    let line = "\n\nFrom: ann@example.com";
    for (subject, body) in [("AtCap", "a".repeat(cap)), ("PastCap", "é".repeat(40_000))] {
        let mail = json!({"subject": subject, "text": body, "from": "ann@example.com"});
        let sent = post_json(&fx.app, &address, &mail).await;
        assert_eq!(sent.status, StatusCode::CREATED, "{subject}: {}", sent.body);
        let description = described(subject);
        assert!(description.len() <= cap, "{subject}: {}", description.len());
        assert!(
            description.len() >= cap - 1,
            "{subject}: {}",
            description.len()
        );
        assert!(description.ends_with(line), "{subject}");
    }
}

#[tokio::test]
async fn post_should_ignore_presets_the_board_no_longer_has() {
    // Store a label the board lacks beside one it has
    let fx = Fixture::new();
    fx.seed_labels(&["kept"]);
    let (id, address) = fx
        .issue_with(json!({
            "labels": ["gone", "kept"],
            "subtasks": ["Reply"],
            "add_sender": true,
        }))
        .await;
    let held = fx.db.inbound_address(&id).expect("read").expect("address");
    let stranger = fx.db.create_user("stranger").expect("stranger");

    // A member of another account cannot be set through the route, so store it directly
    for member in ["deleted-member", stranger.as_str()] {
        let stale = InboundPresets {
            color_id: None,
            member_id: Some(member.to_string()),
            labels: held.labels.clone(),
            subtasks: held.subtasks.clone(),
            add_sender: held.add_sender,
            attachment_allow: held.attachment_allow.clone(),
            attachment_deny: held.attachment_deny.clone(),
            html_line_breaks: held.html_line_breaks,
            html_over_text: held.html_over_text,
        };
        fx.db
            .set_inbound_presets(&id, stale)
            .expect("store")
            .expect("address");

        // The task still arrives with the presets that remain
        let mail = json!({"subject": member, "text": "Hi", "from": "ann@example.com"});
        let sent = post_json(&fx.app, &address, &mail).await;
        assert_eq!(sent.status, StatusCode::CREATED, "{member}: {}", sent.body);
    }
    let tasks = fx.mailed();
    assert_eq!(tasks.len(), 2);
    for task in &tasks {
        assert_eq!(task.labels, ["kept"], "{}", task.name);
        assert!(task.member_ids.is_empty(), "{}", task.name);
        let names: Vec<_> = task.subtasks.iter().map(|sub| sub.name.as_str()).collect();
        assert_eq!(names, ["Reply"], "{}", task.name);
        assert_eq!(task.description, "Hi\n\nFrom: ann@example.com");
    }
}

#[tokio::test]
async fn post_should_take_the_field_names_of_the_common_mail_services() {
    let fx = Fixture::new();
    let address = fx.issue().await;
    for mail in [
        json!({"From": "a@example.com", "Subject": "Postmark", "TextBody": "one"}),
        json!({"sender": "a@example.com", "subject": "Mailgun", "body-plain": "two"}),
        json!({"sender": "a@example.com", "subject": "Snake", "text_body": "three"}),
    ] {
        let sent = post_json(&fx.app, &address, &mail).await;
        assert_eq!(sent.status, StatusCode::CREATED, "{}", sent.body);
    }
    let mut found: Vec<_> = fx
        .tasks()
        .into_iter()
        .map(|task| (task.name, task.description))
        .collect();
    found.sort();
    assert_eq!(
        found,
        [
            ("Mailgun".to_string(), "two".to_string()),
            ("Postmark".to_string(), "one".to_string()),
            ("Snake".to_string(), "three".to_string()),
        ]
    );
}

#[tokio::test]
async fn post_should_use_the_text_of_the_html_body_when_there_is_no_text_body() {
    let fx = Fixture::new();
    let address = fx.issue().await;
    let html = "<style>p{color:red}</style><p>Hello <b>there</b> &amp; welcome</p><SCRIPT>alert(1)</SCRIPT><br>Bye";
    let sent = post_json(&fx.app, &address, &json!({"subject": "Html", "html": html})).await;
    assert_eq!(sent.status, StatusCode::CREATED, "{}", sent.body);
    let tasks = fx.tasks();
    let description = &tasks[0].description;
    for expected in ["Hello", "there", "& welcome", "Bye"] {
        assert!(description.contains(expected), "{description}");
    }
    for refused in ["alert", "color", "<", "&amp;"] {
        assert!(!description.contains(refused), "{description}");
    }
}

#[tokio::test]
async fn post_with_html_line_breaks_should_keep_paragraphs_on_their_own_lines() {
    let fx = Fixture::new();
    let (_, address) = fx.issue_with(json!({"html_line_breaks": true})).await;
    let plain = fx.issue().await;

    // Paragraphs, list items, divisions and every br form each end a line
    let html = "<p>One</p><p>Two</p><UL><li>A</li><li>B</li></UL>a<br>b<br/>c<BR /><DIV>d</DIV>e";

    // Other tags and near misses of the break tags stay a space
    let near = "<pre>x</pre>y</divx>z<p:x>w</p:x>u</br>v";

    // Post each mail to the address with the switch on, and the last to a default address
    let mails = [
        (&address, "Breaks", html),
        (&address, "Near", near),
        (&plain, "Off", html),
    ];
    for (to, subject, body) in mails {
        let sent = post_json(&fx.app, to, &json!({"subject": subject, "html": body})).await;
        assert_eq!(sent.status, StatusCode::CREATED, "{subject}: {}", sent.body);
    }

    // The switch keeps the lines, and an address without it joins them as before
    assert_eq!(fx.described("Breaks"), "One\nTwo\nA\nB\na\nb\nc\nd\ne");
    assert_eq!(fx.described("Near"), "x y z w u v");
    assert_eq!(fx.described("Off"), "One  Two   A  B  a b c  d e");
}

#[tokio::test]
async fn post_with_html_over_text_should_use_the_html_body_despite_a_text_body() {
    let fx = Fixture::new();
    let (_, address) = fx.issue_with(json!({"html_over_text": true})).await;
    let plain = fx.issue().await;

    // Mails with both bodies, and one whose html holds no text of its own
    let rich = json!({"subject": "Rich", "text": "Plain", "html": "<p>Rich</p>"});
    let empty = json!({"subject": "Empty", "text": "Plain", "html": "<br><p></p>"});
    let off = json!({"subject": "Off", "text": "Plain", "html": "<p>Rich</p>"});

    // Post each mail to the address with the switch on, and the last to a default address
    for (to, mail) in [(&address, rich), (&address, empty), (&plain, off)] {
        let sent = post_json(&fx.app, to, &mail).await;
        assert_eq!(sent.status, StatusCode::CREATED, "{}", sent.body);
    }

    // The html wins unless it is empty, and an address without the switch keeps the text
    assert_eq!(fx.described("Rich"), "Rich");
    assert_eq!(fx.described("Empty"), "Plain");
    assert_eq!(fx.described("Off"), "Plain");
}

#[tokio::test]
async fn post_with_an_unclosed_script_should_not_take_quadratic_time() {
    let fx = Fixture::new();
    let address = fx.issue().await;
    let html = "<script>".repeat(100_000);
    let started = Instant::now();
    let sent = post_json(&fx.app, &address, &json!({"subject": "Slow", "html": html})).await;
    assert_eq!(sent.status, StatusCode::CREATED, "{}", sent.body);
    assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
}

#[tokio::test]
async fn post_should_name_a_task_without_a_subject_and_cut_a_long_one() {
    let fx = Fixture::new();
    let address = fx.issue().await;
    for mail in [
        json!({"text": "body only"}),
        json!({"subject": "   ", "text": "blank"}),
        json!({"subject": "First line\nSecond line", "text": "lines"}),
        json!({"subject": "x".repeat(900), "text": "long"}),
    ] {
        let sent = post_json(&fx.app, &address, &mail).await;
        assert_eq!(sent.status, StatusCode::CREATED, "{}", sent.body);
    }
    let mut names: Vec<_> = fx.tasks().into_iter().map(|task| task.name).collect();
    names.sort_by_key(|name| name.chars().count());
    assert_eq!(names[0], "First line");
    assert_eq!(names[1], "(no subject)");
    assert_eq!(names[2], "(no subject)");
    assert_eq!(names[3].chars().count(), 500);
}

#[tokio::test]
async fn post_should_cut_a_long_body_at_a_character_boundary() {
    let fx = Fixture::new();
    let address = fx.issue().await;
    let body = "é".repeat(40_000);
    let sent = post_json(&fx.app, &address, &json!({"subject": "Long", "text": body})).await;
    assert_eq!(sent.status, StatusCode::CREATED, "{}", sent.body);
    let description = &fx.tasks()[0].description;
    assert!(description.len() <= 64 * 1024, "{}", description.len());
    assert!(description.len() > 64 * 1024 - 4);
    assert!(description.chars().all(|c| c == 'é'));
}

#[tokio::test]
async fn post_to_a_wrong_rotated_or_deleted_secret_should_create_nothing_and_answer_alike() {
    let fx = Fixture::new();
    let created = fx.create(fx.address("Mail")).await;
    let id = text(&created, "id").to_string();
    let old = text(&created, "address").to_string();
    let rotated = fx.rotate(&id).await;
    let current = text(&rotated, "address").to_string();
    let mail = json!({"subject": "Nope", "text": "nope"});
    let mut flipped = current.clone();
    flipped.replace_range(..1, if current.starts_with('0') { "1" } else { "0" });
    let unknown = post_json(&fx.app, "never-issued", &mail).await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    for address in [old.as_str(), flipped.as_str(), &"a".repeat(5000)] {
        let sent = post_json(&fx.app, address, &mail).await;
        assert_eq!(sent.status, unknown.status, "{address}");
        assert_eq!(sent.body, unknown.body, "{address}");
    }
    assert!(fx.tasks().is_empty());
    let deleted = fx
        .admin("DELETE", &format!("/api/inbound-addresses/{id}"), None)
        .await;
    assert_eq!(deleted.status, StatusCode::OK);
    let sent = post_json(&fx.app, &current, &mail).await;
    assert_eq!(sent.status, StatusCode::NOT_FOUND);
    assert_eq!(sent.body, unknown.body);
    assert!(fx.tasks().is_empty());
}

#[tokio::test]
async fn post_to_an_address_of_a_deleted_column_should_look_missing() {
    let fx = Fixture::new();
    let address = fx.issue().await;
    fx.db
        .create_column(&fx.board, "Other", None)
        .expect("second column");
    let deleted = fx
        .admin("DELETE", &format!("/api/columns/{}", fx.column), None)
        .await;
    assert!(deleted.status.is_success(), "{}", deleted.body);
    let sent = post_json(&fx.app, &address, &json!({"subject": "Gone"})).await;
    assert_eq!(sent.status, StatusCode::NOT_FOUND);
    assert!(fx.tasks().is_empty());
}

#[tokio::test]
async fn posts_to_missing_addresses_should_be_limited_per_client_with_retry_after() {
    let start = Instant::now();
    let fx = Fixture::with_limits(Limits::with_clock(Arc::new(move || start)));
    let address = fx.issue().await;
    let mail = json!({"subject": "Miss"});
    let mut limited = None;
    for _ in 0..40 {
        let sent = post_json(&fx.app, "never-issued", &mail).await;
        if sent.status == StatusCode::TOO_MANY_REQUESTS {
            limited = Some(sent);
            break;
        }
        assert_eq!(sent.status, StatusCode::NOT_FOUND);
    }
    let limited = limited.expect("a 429 within 40 misses");
    assert!(limited.retry_after.is_some());
    assert_eq!(limited.body["code"], "rate_limited");
    let hit = post_json(&fx.app, &address, &mail).await;
    assert_eq!(hit.status, StatusCode::CREATED, "{}", hit.body);
}

#[tokio::test]
async fn posts_past_the_rate_of_one_address_should_get_429_with_retry_after() {
    let start = Instant::now();
    let fx = Fixture::with_limits(Limits::with_clock(Arc::new(move || start)));
    let busy = fx.issue().await;
    let quiet = fx.issue().await;
    let mail = json!({"subject": "Burst"});
    for _ in 0..Limits::INBOUND_BURST {
        let sent = post_json(&fx.app, &busy, &mail).await;
        assert_eq!(sent.status, StatusCode::CREATED, "{}", sent.body);
    }
    let refused = post_json(&fx.app, &busy, &mail).await;
    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(refused.body["code"], "rate_limited");
    assert!(refused.retry_after.is_some());
    assert_eq!(fx.tasks().len(), Limits::INBOUND_BURST as usize);
    let other = post_json(&fx.app, &quiet, &mail).await;
    assert_eq!(other.status, StatusCode::CREATED, "{}", other.body);
}

#[tokio::test]
async fn post_over_the_body_cap_should_get_413_and_create_nothing() {
    let fx = Fixture::new();
    let address = fx.issue().await;
    let big = json!({"subject": "Big", "text": "x".repeat(8 * 1024 * 1024 + 1)});
    let sent = post_json(&fx.app, &address, &big).await;
    assert_eq!(sent.status, StatusCode::PAYLOAD_TOO_LARGE, "{}", sent.body);
    assert!(fx.tasks().is_empty());
    let padded = format!(
        "{{\"subject\":\"Big\",\"text\":\"{}\"}}",
        "x".repeat(9 * 1024 * 1024)
    );
    let sent = post_mail(
        &fx.app,
        &address,
        Some("application/json"),
        padded.into_bytes(),
    )
    .await;
    assert_eq!(sent.status, StatusCode::PAYLOAD_TOO_LARGE, "{}", sent.body);
    assert!(fx.tasks().is_empty());
}

#[tokio::test]
async fn post_with_a_bad_content_type_or_body_should_create_nothing() {
    let fx = Fixture::new();
    let address = fx.issue().await;
    let body = br#"{"subject":"Plain"}"#.to_vec();
    let sent = post_mail(&fx.app, &address, Some("text/plain"), body.clone()).await;
    assert_eq!(sent.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let sent = post_mail(&fx.app, &address, None, body).await;
    assert_eq!(sent.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    for broken in ["not json", "[1,2]", "{\"subject\": 5}"] {
        let sent = post_mail(&fx.app, &address, Some("application/json"), broken.into()).await;
        assert_eq!(
            sent.status,
            StatusCode::BAD_REQUEST,
            "{broken}: {}",
            sent.body
        );
    }
    assert!(fx.tasks().is_empty());
}

#[tokio::test]
async fn post_should_need_no_credential_and_ignore_a_bearer_token() {
    let fx = Fixture::new();
    let address = fx.issue().await;
    let uri = format!("/api/inbound/{address}");
    let reply = call(&fx.app, "POST", &uri, &[], Some(json!({"subject": "Open"}))).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
    let bearer = format!("Bearer {}", fx.work_token);
    let reply = call(
        &fx.app,
        "POST",
        &uri,
        &[("authorization", &bearer)],
        Some(json!({"subject": "Again"})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
    assert_eq!(fx.tasks().len(), 2);
}

#[tokio::test]
async fn post_from_another_site_in_a_browser_should_be_refused() {
    let fx = Fixture::new();
    let address = fx.issue().await;
    let uri = format!("/api/inbound/{address}");
    let reply = call(
        &fx.app,
        "POST",
        &uri,
        &[("sec-fetch-site", "cross-site")],
        Some(json!({"subject": "Forged"})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN, "{}", reply.body);
    assert!(fx.tasks().is_empty());
}

#[tokio::test]
async fn post_should_place_the_task_like_a_browser_task_with_the_board_defaults() {
    let fx = Fixture::new();
    let address = fx.issue().await;
    let lane = fx.db.list_swimlanes(&fx.board).expect("lanes");
    let sent = post_json(&fx.app, &address, &json!({"subject": "Lane"})).await;
    assert_eq!(sent.status, StatusCode::CREATED, "{}", sent.body);
    let task = &fx.tasks()[0];
    assert_eq!(task.swimlane_id, lane.first().map(|lane| lane.id.clone()));
    assert_eq!(task.history.len(), 1);
    assert_eq!(task.history[0].kind, HistoryKind::Created);
}

#[tokio::test]
async fn post_with_a_declared_length_over_the_cap_should_get_413_before_the_body_is_read() {
    let fx = Fixture::new();
    let address = fx.issue().await;
    let request = axum::http::Request::builder()
        .method("POST")
        .uri(format!("/api/inbound/{address}"))
        .header("content-type", "application/json")
        .header("content-length", (9 * 1024 * 1024).to_string())
        .body(axum::body::Body::from("{}"))
        .expect("request");
    let response = fx.app.clone().oneshot(request).await.expect("oneshot");
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(fx.tasks().is_empty());
}

#[tokio::test]
async fn post_between_the_browser_body_limit_and_the_inbound_cap_should_create_a_task() {
    let fx = Fixture::new();
    let address = fx.issue().await;
    let mail = json!({"subject": "Medium", "text": "x".repeat(4 * 1024 * 1024)});
    let sent = post_json(&fx.app, &address, &mail).await;
    assert_eq!(sent.status, StatusCode::CREATED, "{}", sent.body);
    assert_eq!(fx.tasks().len(), 1);
}

/// Returns the attachment of a mail that carries `bytes` as `name`.
fn file(name: &str, bytes: &[u8]) -> Value {
    json!({"name": name, "content": STANDARD.encode(bytes)})
}

impl Fixture {
    /// Returns the names and bytes of the files on the only task a mail made.
    fn stored_files(&self) -> Vec<(String, Vec<u8>)> {
        let tasks = self.tasks();
        assert_eq!(tasks.len(), 1);
        tasks[0]
            .attachments
            .iter()
            .map(|attachment| {
                let bytes = self
                    .db
                    .read_attachment_data(&attachment.id)
                    .expect("read")
                    .expect("bytes");
                (attachment.name.clone(), bytes)
            })
            .collect()
    }
}

#[tokio::test]
async fn post_should_add_the_attachments_the_filters_let_through() {
    // Store an allow list and a deny list on the address
    let fx = Fixture::new();
    let (_, address) = fx
        .issue_with(json!({
            "attachment_allow": ["*.pdf", "report-*"],
            "attachment_deny": ["*SECRET*"],
        }))
        .await;

    // Post two files that pass, one in the field names of another service, and two that do not
    let named_otherwise = json!({
        "FileName": "report-1.txt",
        "Content": STANDARD.encode(b"report bytes"),
        "mime": "text/plain",
    });
    let mail = json!({
        "subject": "Files",
        "attachments": [
            file("Invoice.PDF", b"invoice bytes"),
            named_otherwise,
            file("notes.txt", b"not on the allow list"),
            file("secret.pdf", b"on the deny list"),
        ],
    });
    let sent = post_json(&fx.app, &address, &mail).await;
    assert_eq!(sent.status, StatusCode::CREATED, "{}", sent.body);

    // Only the two that pass are on the task, with their bytes and types, added by the email actor
    let tasks = fx.tasks();
    assert_eq!(sent.body["task_id"], json!(tasks[0].id));
    assert_eq!(
        fx.stored_files(),
        vec![
            ("Invoice.PDF".to_string(), b"invoice bytes".to_vec()),
            ("report-1.txt".to_string(), b"report bytes".to_vec()),
        ]
    );
    let mimes: Vec<&str> = tasks[0]
        .attachments
        .iter()
        .map(|attachment| attachment.mime.as_str())
        .collect();
    assert_eq!(mimes, ["application/octet-stream", "text/plain"]);
    assert!(
        tasks[0]
            .attachments
            .iter()
            .all(|attachment| attachment.uploaded_by == "email")
    );
}

#[tokio::test]
async fn post_should_skip_an_oversized_or_unwanted_attachment_and_still_create_the_task() {
    // Deny executables on the address
    let fx = Fixture::new();
    let (_, address) = fx.issue_with(json!({"attachment_deny": ["*.exe"]})).await;

    // Post a good file, then one of each kind that cannot be taken, then a good file again
    let past_the_json_cap = vec![0_u8; 5 * 1024 * 1024 + 1];
    let mail = json!({
        "subject": "Mixed",
        "attachments": [
            file("first.txt", b"first"),
            file("setup.EXE", b"filtered"),
            file("huge.bin", &past_the_json_cap),
            {"name": "broken.txt", "content": "@@ not base64 @@"},
            file("first.txt", b"a duplicate name"),
            file("   ", b"a blank name"),
            {"name": "empty.txt"},
            file("last.txt", b"last"),
        ],
    });
    let sent = post_json(&fx.app, &address, &mail).await;

    // The mail still made its task, and only the two good files are on it
    assert_eq!(sent.status, StatusCode::CREATED, "{}", sent.body);
    assert_eq!(sent.body["task_id"], json!(fx.tasks()[0].id));
    assert_eq!(
        fx.stored_files(),
        vec![
            ("first.txt".to_string(), b"first".to_vec()),
            ("last.txt".to_string(), b"last".to_vec()),
        ]
    );
}

#[tokio::test]
async fn post_with_more_attachments_than_a_task_may_hold_should_get_400_and_create_nothing() {
    // Post a list one past the most attachments a task may hold, each entry empty
    let fx = Fixture::new();
    let address = fx.issue().await;
    let entries = vec!["{}"; 1001].join(",");
    let body = format!("{{\"subject\":\"Many\",\"attachments\":[{entries}]}}");
    let sent = post_mail(
        &fx.app,
        &address,
        Some("application/json"),
        body.into_bytes(),
    )
    .await;
    assert_eq!(sent.status, StatusCode::BAD_REQUEST, "{}", sent.body);
    assert!(fx.tasks().is_empty());

    // The list at the limit is taken
    let entries = vec!["{}"; 1000].join(",");
    let body = format!("{{\"subject\":\"Many\",\"attachments\":[{entries}]}}");
    let sent = post_mail(
        &fx.app,
        &address,
        Some("application/json"),
        body.into_bytes(),
    )
    .await;
    assert_eq!(sent.status, StatusCode::CREATED, "{}", sent.body);
    assert_eq!(fx.tasks().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn post_should_get_503_and_create_nothing_while_the_owner_holds_every_upload_slot() {
    // Hold every upload slot of the address's owner
    let fx = Fixture::new();
    let address = fx.issue().await;
    let _held = fx
        .state
        .account_slot(AccountSlot::Upload, fx.admin.as_str())
        .acquire_many_owned(AppState::UPLOADS_PER_ACCOUNT_AT_ONCE as u32)
        .await
        .expect("slot");

    // A post waits for a slot, then is refused as busy before anything is created
    let sent = post_json(&fx.app, &address, &json!({"subject": "Waiting"})).await;
    assert_eq!(
        sent.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        sent.body
    );
    assert!(fx.tasks().is_empty());
}

#[tokio::test]
async fn post_should_skip_a_file_over_the_instance_attachment_limit_and_still_create_the_task() {
    // Lower the instance's attachment limit to 1 MiB, under the 5 MiB JSON cap
    let fx = Fixture::new();
    let address = fx.issue().await;
    fx.db
        .update_instance_settings(|settings| settings.disk.max_attachment_mib = 1)
        .expect("settings");

    // A file just over the limit is skipped and one at the limit is stored
    let mail = json!({
        "subject": "Limit",
        "attachments": [
            file("over.bin", &vec![1_u8; 1024 * 1024 + 1]),
            file("at.bin", &vec![2_u8; 1024 * 1024]),
        ],
    });
    let sent = post_json(&fx.app, &address, &mail).await;
    assert_eq!(sent.status, StatusCode::CREATED, "{}", sent.body);
    let files = fx.stored_files();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].0, "at.bin");
}

#[tokio::test]
async fn post_attachments_should_count_toward_the_owner_storage_quota() {
    // Give a member an address on an instance that holds each member to 1 MiB
    let fx = Fixture::new();
    let member = fx.db.create_user("bob").expect("member");
    let board = fx.db.create_board(&member, "Bob mail").expect("board");
    let column = fx.db.create_column(&board, "Inbox", None).expect("column");
    let account = fx.db.account(&member);
    let address = account
        .create_inbound(
            &account.board(&board).expect("read").expect("board"),
            NewInbound {
                board_id: board.clone(),
                name: "Bob".to_string(),
                prefix: String::new(),
                column_id: column,
            },
        )
        .expect("address")
        .address;
    fx.db
        .update_instance_settings(|settings| {
            settings.mode = InstanceMode::Multi;
            settings.quotas.stored_mib_per_account = 1;
        })
        .expect("settings");
    let held = || fx.db.stored_bytes_by_account().expect("usage")[member.as_str()];

    // A mail with no files sets the base the next mail grows from
    let sent = post_json(&fx.app, &address, &json!({"subject": "Bare"})).await;
    assert_eq!(sent.status, StatusCode::CREATED, "{}", sent.body);
    let before = held();

    // A file that fits is stored, a second one that would pass 1 MiB is skipped, and a small one
    // after it is stored
    let mail = json!({
        "subject": "Files",
        "attachments": [
            file("fits.bin", &vec![1_u8; 600 * 1024]),
            file("too-much.bin", &vec![2_u8; 600 * 1024]),
            file("small.txt", b"small"),
        ],
    });
    let sent = post_json(&fx.app, &address, &mail).await;
    assert_eq!(sent.status, StatusCode::CREATED, "{}", sent.body);
    let task = fx
        .db
        .board_tasks(&board)
        .expect("tasks")
        .into_iter()
        .find(|task| task.name == "Files")
        .expect("task");
    let names: Vec<&str> = task
        .attachments
        .iter()
        .map(|attachment| attachment.name.as_str())
        .collect();
    assert_eq!(names, ["fits.bin", "small.txt"]);

    // The stored bytes grew by at least the two stored files and stay within the quota
    let stored = 600 * 1024 + "small".len() as u64;
    let after = held();
    assert!(
        after >= before + stored,
        "{before} bytes grew to {after}, less than the {stored} the files hold"
    );
    assert!(after <= 1024 * 1024, "{after} bytes passed the 1 MiB quota");
}

#[tokio::test]
async fn post_to_the_address_of_a_suspended_owner_should_look_missing() {
    let fx = Fixture::new();
    let member = fx.db.create_user("bob").expect("member");
    let board = fx.db.create_board(&member, "Bob mail").expect("board");
    let column = fx.db.create_column(&board, "Inbox", None).expect("column");
    let address = fx
        .db
        .account(&member)
        .create_inbound(
            &fx.db
                .account(&member)
                .board(&board)
                .expect("read")
                .expect("board"),
            NewInbound {
                board_id: board.clone(),
                name: "Bob".to_string(),
                prefix: String::new(),
                column_id: column,
            },
        )
        .expect("address")
        .address;
    let mail = json!({"subject": "Mail"});
    let before = post_json(&fx.app, &address, &mail).await;
    assert_eq!(before.status, StatusCode::CREATED, "{}", before.body);
    let outcome = fx
        .db
        .apply_account_action(member.as_str(), AccountAction::Suspend)
        .expect("suspend");
    assert!(matches!(outcome, AdminActionOutcome::Done(_)));
    let unknown = post_json(&fx.app, "never-issued", &mail).await;
    let after = post_json(&fx.app, &address, &mail).await;
    assert_eq!(after.status, StatusCode::NOT_FOUND);
    assert_eq!(after.body, unknown.body);
    assert_eq!(fx.db.board_tasks(&board).expect("tasks").len(), 1);
}

#[tokio::test]
async fn post_into_a_full_board_should_get_409() {
    const LIMIT: u32 = 2;
    let fx = Fixture::new();
    fx.db.apply_mode(InstanceMode::Multi).expect("mode");
    fx.db.create_user("bob").expect("member");
    fx.db
        .set_board_member(&fx.board, "bob", BoardRole::Member)
        .expect("member");
    let handed = fx
        .db
        .change_board_owner(&fx.board, &fx.admin, "bob")
        .expect("owner");
    assert!(matches!(handed, OwnerChange::Changed(_)));
    fx.db
        .update_instance_settings(|settings| settings.quotas.tasks_per_board = LIMIT)
        .expect("quota");
    for n in 0..LIMIT {
        fx.db
            .create_task(&fx.column, None, &format!("Task {n}"), 1, None)
            .expect("task");
    }
    let address = fx.stored_address();
    let before = fx.tasks().len();
    let refused = post_json(
        &fx.app,
        &address,
        &json!({"subject": "One too many", "text": "It fits nowhere."}),
    )
    .await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(refused.body["code"], "quota_exceeded");
    assert_eq!(fx.tasks().len(), before);
}

#[tokio::test]
async fn post_into_a_rule_guarded_column_should_get_422() {
    let fx = Fixture::new();
    let address = fx.issue().await;
    let column = fx.column.clone();
    let rules = json!({"column_rules": {"columns": {column: {"sections": ["Done when"]}}}});
    fx.db
        .set_board_config(&fx.board, rules.as_object().expect("object"))
        .expect("rules");
    let before = fx.tasks().len();
    let refused = post_json(
        &fx.app,
        &address,
        &json!({"subject": "Refused", "text": "No criteria here."}),
    )
    .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.body
    );
    assert_eq!(refused.body["code"], "column_rule");
    assert_eq!(fx.tasks().len(), before);
}

#[tokio::test]
async fn post_while_the_disk_is_full_should_get_507() {
    let probe = DiskProbe {
        stored: Arc::new(|| Ok(1)),
        file: Arc::new(|| Ok(1)),
        free: Arc::new(|_| Ok(0)),
    };
    let fx = Fixture::with_disk(DiskGuard::new(probe, Path::new(".")));
    let address = fx.stored_address();
    let before = fx.tasks().len();
    let refused = post_json(
        &fx.app,
        &address,
        &json!({"subject": "Full", "text": "No room."}),
    )
    .await;
    assert_eq!(
        refused.status,
        StatusCode::INSUFFICIENT_STORAGE,
        "{}",
        refused.body
    );
    assert_eq!(refused.error_code.as_deref(), Some("storage_full"));
    assert_eq!(fx.tasks().len(), before);
}
