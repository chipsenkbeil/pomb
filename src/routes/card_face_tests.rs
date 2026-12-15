use axum::http::StatusCode;
use serde_json::{Value, json};

use super::router;
use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{TEST_DONE_COLUMN, TEST_TODO_COLUMN, call, held_disk, unique_token_name};
use crate::AppState;
use crate::auth::new_api_token_record;
use crate::db::Db;
use crate::db::support::{with_disk, with_limits};
use crate::models::{AccountId, Actor, AuthScope, SeatSlot};

struct Fixture {
    _dir: tempfile::TempDir,
    app: axum::Router,
    db: Db,
    account: AccountId,
    cookie: String,
    board: String,
    column: String,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("card-face.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let account = db.create_user("admin").expect("user");
        let session = db.create_session(&account, "").expect("session");
        let board = db.create_board(&account, "Face").expect("board");
        let column = db
            .create_column(&board, TEST_TODO_COLUMN, None)
            .expect("column");
        let slots = vec![
            SeatSlot {
                name: "code".to_string(),
                role: "reviewer".to_string(),
            },
            SeatSlot {
                name: "verify".to_string(),
                role: "verifier".to_string(),
            },
        ];
        db.set_board_seats(&board, slots).expect("seats");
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
            account,
            cookie: format!("session={session}"),
            board,
            column,
        }
    }

    fn token(&self, role: Option<&str>) -> String {
        let name = unique_token_name(&self.db, &self.account, "agent");
        let (record, raw) = new_api_token_record(&self.account, &name, AuthScope::Work, None);
        match role {
            Some(name) => {
                let role = self
                    .db
                    .list_agent_roles(self.account.as_str())
                    .expect("roles")
                    .into_iter()
                    .find(|role| role.name == name)
                    .expect("standard role");
                self.db
                    .create_owner_token_as_role(&role.id, record)
                    .expect("store")
                    .expect("role of the account");
            }
            None => self.db.create_api_token(&record).expect("token"),
        }
        raw
    }

    async fn browse(&self, method: &str, uri: &str, body: Option<Value>) -> Value {
        let reply = call(
            &self.app,
            method,
            uri,
            &[("cookie", self.cookie.as_str())],
            body,
        )
        .await;
        assert!(reply.status.is_success(), "{uri}: {}", reply.body);
        reply.body
    }

    async fn agent(&self, raw: &str, uri: &str, body: Value) {
        let bearer = format!("Bearer {raw}");
        let reply = call(
            &self.app,
            "POST",
            uri,
            &[("authorization", bearer.as_str())],
            Some(body),
        )
        .await;
        assert_eq!(reply.status, StatusCode::OK, "{uri}: {}", reply.body);
    }

    async fn task(&self) -> String {
        let body = json!({"column_id": self.column, "name": "Card"});
        let bearer = format!("Bearer {}", self.token(None));
        let made = call(
            &self.app,
            "POST",
            "/api/tasks",
            &[("authorization", bearer.as_str())],
            Some(body),
        )
        .await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
        made.body["id"].as_str().expect("id").to_string()
    }

    async fn modal(&self, task: &str) -> String {
        let html = self
            .browse("GET", &format!("/api/tasks/{task}/modal"), None)
            .await;
        html.as_str().expect("html").to_string()
    }

    async fn modal_as(&self, raw: &str, task: &str) -> String {
        let bearer = format!("Bearer {raw}");
        let reply = call(
            &self.app,
            "GET",
            &format!("/api/tasks/{task}/modal"),
            &[("authorization", bearer.as_str())],
            None,
        )
        .await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        reply.body.as_str().expect("html").to_string()
    }

    async fn face(&self, task: &str) -> String {
        let html = self
            .browse("GET", &format!("/api/tasks/{task}/card"), None)
            .await;
        html.as_str().expect("html").to_string()
    }
}

fn circles(html: &str, class: &str) -> usize {
    html.matches(&format!("class=\"card-circle {class}"))
        .count()
}

#[tokio::test]
async fn card_face_should_show_owner_and_busy_seat_circles() {
    let fx = Fixture::new();
    let task = fx.task().await;
    assert_eq!(circles(&fx.face(&task).await, "card-circle-"), 0);

    fx.browse("POST", &format!("/api/tasks/{task}/owner"), Some(json!({})))
        .await;
    let reviewer = fx.token(None);
    let take = format!("/api/tasks/{task}/seats/take");
    let body = json!({"seat": "code", "name": "rev-bot", "ttl_seconds": 600});
    fx.agent(&reviewer, &take, body).await;

    let html = fx.face(&task).await;
    assert!(html.contains("card-circle-owner\" title=\"admin\" style=\"\">AD</span>"));
    assert_eq!(circles(&html, "card-circle-seat"), 1, "{html}");
    assert!(
        html.contains(
            "card-circle-seat card-circle-agent\" title=\"rev-bot\" style=\"\">RE<svg class=\"card-circle-bot\""
        )
    );

    let verdict = format!("/api/tasks/{task}/seats/verdict");
    let body = json!({"seat": "code", "name": "rev-bot", "verdict": "approved"});
    fx.agent(&reviewer, &verdict, body).await;
    let html = fx.face(&task).await;
    assert_eq!(
        circles(&html, "card-circle-seat"),
        0,
        "an answered seat is not busy"
    );
    assert_eq!(circles(&html, "card-circle-owner"), 1);
}

#[tokio::test]
async fn card_face_should_use_role_initials_and_mark_for_an_agent_owner() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let builder = fx.token(Some("implementer"));
    let grab = format!("/api/tasks/{task}/owner");
    fx.agent(
        &builder,
        &grab,
        json!({"name": "ship-it", "ttl_seconds": 600}),
    )
    .await;

    let html = fx.face(&task).await;
    assert!(
        html.contains(
            "card-circle-owner card-circle-agent\" title=\"ship-it\" style=\"\">IM<svg class=\"card-circle-bot\""
        ),
        "{html}"
    );
}

#[tokio::test]
async fn card_face_should_draw_an_uploaded_avatar_image_in_the_owner_circle() {
    let fx = Fixture::new();
    fx.db
        .set_avatar_image(&fx.account, b"image")
        .expect("avatar image");
    let task = fx.task().await;
    fx.browse("POST", &format!("/api/tasks/{task}/owner"), Some(json!({})))
        .await;

    let html = fx.face(&task).await;
    assert!(
        html.contains(
            "card-circle-owner\" title=\"admin\" style=\"\"><img src=\"/api/avatar?v=1\" alt=\"\"></span>"
        ),
        "{html}"
    );
}

#[tokio::test]
async fn card_face_should_grey_an_idle_owner() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let grab = format!("/api/tasks/{task}/owner");
    let builder = fx.token(None);
    fx.agent(
        &builder,
        &grab,
        json!({"name": "ship-it", "ttl_seconds": 600}),
    )
    .await;
    assert_eq!(
        circles(&fx.face(&task).await, "card-circle-owner card-circle-idle"),
        0
    );

    fx.db
        .apply_task_change(&task, Actor::SYSTEM, |row| {
            let owner = row.owner.as_mut().expect("owner");
            owner.lease_expires_at = Some("2020-01-01T00:00:00+00:00".to_string());
            ((), true)
        })
        .expect("change")
        .expect("task");

    let html = fx.face(&task).await;
    assert_eq!(
        circles(
            &html,
            "card-circle-owner card-circle-agent card-circle-idle"
        ),
        1,
        "{html}"
    );
}

#[tokio::test]
async fn card_face_should_show_only_the_owner_on_a_done_card() {
    let fx = Fixture::new();
    let done = fx
        .db
        .create_column(&fx.board, TEST_DONE_COLUMN, None)
        .expect("column");
    fx.db.set_column_done(&done, true).expect("done");
    let task = fx.task().await;
    fx.browse("POST", &format!("/api/tasks/{task}/owner"), Some(json!({})))
        .await;
    let reviewer = fx.token(None);
    let take = format!("/api/tasks/{task}/seats/take");
    let body = json!({"seat": "code", "name": "rev-bot", "ttl_seconds": 600});
    fx.agent(&reviewer, &take, body).await;
    assert_eq!(circles(&fx.face(&task).await, "card-circle-seat"), 1);

    fx.db.move_task(&task, &done, None, 1.0).expect("move");

    let html = fx.face(&task).await;
    assert_eq!(circles(&html, "card-circle-seat"), 0, "{html}");
    assert_eq!(circles(&html, "card-circle-owner"), 1, "{html}");
}

#[tokio::test]
async fn panel_should_show_owner_and_reviewer_rows() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let html = fx.modal(&task).await;
    assert!(html.contains("No owner"), "{html}");
    assert!(html.contains(r#"data-owner-act="owner-take">Take</button>"#));
    assert_eq!(html.matches("data-seat-row=").count(), 2, "{html}");
    assert_eq!(html.matches("tm-seat-state\">Open<").count(), 2, "{html}");
    assert!(html.contains(r#"data-owner-act="seat-add""#));
    assert!(html.contains(r#"data-owner-act="seat-drop" data-seat="code""#));
    assert!(!html.contains(r#"data-owner-act="release""#));
    assert!(!html.contains("Ask again"));

    fx.browse("POST", &format!("/api/tasks/{task}/owner"), Some(json!({})))
        .await;
    let reviewer = fx.token(None);
    let take = format!("/api/tasks/{task}/seats/take");
    let body = json!({"seat": "code", "name": "rev-bot", "ttl_seconds": 600});
    fx.agent(&reviewer, &take, body).await;

    let html = fx.modal(&task).await;
    assert!(
        html.contains("card-circle-owner\" title=\"admin\" style=\"\">AD</span>"),
        "{html}"
    );
    assert!(
        html.contains(r#"data-owner-act="release" data-fence="1""#),
        "{html}"
    );
    assert!(!html.contains(r#"data-owner-act="owner-take""#));
    assert!(html.contains("card-circle-seat card-circle-agent\" title=\"rev-bot\""));
    assert!(html.contains("tm-seat-state\">Working<"), "{html}");
    assert!(html.contains(
        r#"data-owner-act="seat-take" data-seat="code" data-over="1" data-live-agent="1">Take over"#
    ));
    assert!(!html.contains("Ask again"));

    let verdict = format!("/api/tasks/{task}/seats/verdict");
    let body = json!({"seat": "code", "name": "rev-bot", "verdict": "changes_needed", "revision": "abc123"});
    fx.agent(&reviewer, &verdict, body).await;
    let html = fx.modal(&task).await;
    assert!(html.contains("tm-seat-state\">Changes needed<"), "{html}");
    assert!(html.contains(">at abc123</code>"), "{html}");
    assert!(html.contains(r#"data-owner-act="ask-again""#), "{html}");
}

#[tokio::test]
async fn panel_should_label_waiting_and_lapsed_seats() {
    let fx = Fixture::new();
    let task = fx.task().await;
    fx.browse("POST", &format!("/api/tasks/{task}/owner"), Some(json!({})))
        .await;
    let reviewer = fx.token(None);
    let take = format!("/api/tasks/{task}/seats/take");
    let body = json!({"seat": "code", "name": "rev-bot", "ttl_seconds": 600});
    fx.agent(&reviewer, &take, body).await;

    fx.db
        .apply_task_change(&task, Actor::SYSTEM, |row| {
            let seat = row.seats.iter_mut().find(|seat| seat.name == "code");
            seat.expect("seat").idle = true;
            ((), true)
        })
        .expect("change")
        .expect("task");
    let html = fx.modal(&task).await;
    assert!(html.contains("tm-seat-state\">Waiting<"), "{html}");
    assert!(!html.contains("tm-seat-state\">Lapsed<"), "{html}");

    fx.db
        .apply_task_change(&task, Actor::SYSTEM, |row| {
            let seat = row.seats.iter_mut().find(|seat| seat.name == "code");
            let seat = seat.expect("seat");
            seat.idle = false;
            seat.lease_expires_at = Some("2020-01-01T00:00:00+00:00".to_string());
            ((), true)
        })
        .expect("change")
        .expect("task");
    let html = fx.modal(&task).await;
    assert!(html.contains("tm-seat-state\">Lapsed<"), "{html}");
    assert!(!html.contains("tm-seat-state\">Waiting<"), "{html}");
    assert!(
        html.contains(r#"data-owner-act="seat-take" data-seat="code">Take</button>"#),
        "{html}"
    );
}

#[tokio::test]
async fn panel_should_hide_the_add_seat_form_from_a_viewer() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let viewer = fx.db.create_user("viewer").expect("viewer");
    let (record, raw) = new_api_token_record(&viewer, "viewer", AuthScope::Work, None);
    fx.db.create_api_token(&record).expect("token");
    let members = format!("/api/boards/{}/members", fx.board);
    let body = json!({"username": "viewer", "role": "viewer"});
    fx.browse("PUT", &members, Some(body)).await;

    let html = fx.modal_as(&raw, &task).await;
    assert!(!html.contains(r#"data-owner-act="seat-add""#), "{html}");
    assert!(html.contains("data-seat-row="), "{html}");
    let owner = fx.modal(&task).await;
    assert!(owner.contains(r#"data-owner-act="seat-add""#), "{owner}");
}

#[tokio::test]
async fn panel_should_offer_a_plain_take_for_a_lapsed_owner() {
    let fx = Fixture::new();
    let task = fx.task().await;
    fx.browse("POST", &format!("/api/tasks/{task}/owner"), Some(json!({})))
        .await;
    fx.db
        .apply_task_change(&task, Actor::SYSTEM, |row| {
            let owner = row.owner.as_mut().expect("owner");
            owner.lease_expires_at = Some("2020-01-01T00:00:00+00:00".to_string());
            ((), true)
        })
        .expect("change")
        .expect("task");

    let html = fx.modal(&task).await;
    assert!(html.contains("Lease lapsed"), "{html}");
    assert!(
        html.contains(r#"data-owner-act="owner-take">Take</button>"#),
        "{html}"
    );
    assert!(!html.contains(r#"data-owner-act="release""#), "{html}");
}

#[tokio::test]
async fn card_face_should_use_the_role_an_agent_sent_for_its_initials() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let builder = fx.token(None);
    let grab = format!("/api/tasks/{task}/owner");
    let body = json!({"name": "pomb/runner/12345", "ttl_seconds": 600, "role": "runner"});
    fx.agent(&builder, &grab, body).await;

    let html = fx.face(&task).await;
    assert!(
        html.contains(
            "card-circle-owner card-circle-agent\" title=\"pomb/runner/12345\" style=\"\">RU<svg class=\"card-circle-bot\""
        ),
        "{html}"
    );
}

#[tokio::test]
async fn card_face_should_keep_the_name_initials_for_a_grab_without_a_role() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let builder = fx.token(None);
    let grab = format!("/api/tasks/{task}/owner");
    let body = json!({"name": "ship-it", "ttl_seconds": 600});
    fx.agent(&builder, &grab, body).await;

    let html = fx.face(&task).await;
    assert!(
        html.contains(
            "card-circle-owner card-circle-agent\" title=\"ship-it\" style=\"\">SI<svg class=\"card-circle-bot\""
        ),
        "{html}"
    );
}

#[tokio::test]
async fn agent_circle_should_carry_a_robot_glyph_and_a_person_circle_none() {
    // Take the owner and a reviewer seat as agents
    let fx = Fixture::new();
    let agent_card = fx.task().await;
    let builder = fx.token(None);
    let grab = format!("/api/tasks/{agent_card}/owner");
    fx.agent(
        &builder,
        &grab,
        json!({"name": "ship-it", "ttl_seconds": 600}),
    )
    .await;
    let take = format!("/api/tasks/{agent_card}/seats/take");
    let seat = json!({"seat": "code", "name": "rev-bot", "ttl_seconds": 600});
    let reviewer = fx.token(None);
    fx.agent(&reviewer, &take, seat).await;

    // Check that each agent circle carries one robot glyph
    let html = fx.face(&agent_card).await;
    assert_eq!(html.matches("card-circle-bot").count(), 2, "{html}");
    for circle in html.split("<span class=\"card-circle ").skip(1) {
        let circle = circle.split("</span>").next().expect("circle");
        assert_eq!(circle.matches("card-circle-bot").count(), 1, "{circle}");
    }

    // Check that a person's owner circle carries no robot glyph
    let person_card = fx.task().await;
    fx.browse(
        "POST",
        &format!("/api/tasks/{person_card}/owner"),
        Some(json!({})),
    )
    .await;
    let html = fx.face(&person_card).await;
    assert_eq!(circles(&html, "card-circle-owner"), 1, "{html}");
    assert!(!html.contains("card-circle-bot"), "{html}");
}

#[tokio::test]
async fn panel_should_hide_empty_detail_rows_and_the_metadata_block() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let html = fx.modal(&task).await;
    for row in ["timeline", "labels", "due", "time", "estimate"] {
        let hidden = format!(r#"data-row="{row}" hidden>"#);
        assert!(html.contains(&hidden), "{row}: {html}");
    }
    assert!(!html.contains(r#"data-row="members""#), "{html}");
    assert!(
        html.contains(r#"id="modal-metadata-wrap" hidden"#),
        "{html}"
    );
    assert!(html.contains("tm-add-field-menu"), "{html}");
    assert!(
        html.contains(r#"<details class="tm-seat-add-menu">"#),
        "{html}"
    );
    let owner = html.find(r#"id="tm-group-owner""#).expect("owner group");
    let seats = html.find(r#"id="tm-group-seats""#).expect("seats group");
    let details = html
        .find(r#"id="tm-group-details""#)
        .expect("details group");
    assert!(owner < seats && seats < details, "{html}");
}

#[tokio::test]
async fn panel_should_show_when_the_owner_took_the_card() {
    let fx = Fixture::new();
    let task = fx.task().await;
    fx.browse("POST", &format!("/api/tasks/{task}/owner"), Some(json!({})))
        .await;
    let html = fx.modal(&task).await;
    assert!(
        html.contains(r#"class="tm-row-sub tm-owner-since">Since "#),
        "{html}"
    );
}

#[tokio::test]
async fn panel_should_fold_the_seats_on_a_done_card() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let reviewer = fx.token(None);
    let take = format!("/api/tasks/{task}/seats/take");
    let body = json!({"seat": "code", "name": "rev-bot", "ttl_seconds": 600});
    fx.agent(&reviewer, &take, body).await;
    let verdict = format!("/api/tasks/{task}/seats/verdict");
    let body =
        json!({"seat": "code", "name": "rev-bot", "verdict": "approved", "revision": "abc123"});
    fx.agent(&reviewer, &verdict, body).await;

    let html = fx.modal(&task).await;
    assert!(!html.contains("data-seats-fold"), "{html}");
    assert!(!html.contains(r#"id="tm-seat-rows" hidden"#), "{html}");

    let done = fx
        .db
        .create_column(&fx.board, TEST_DONE_COLUMN, None)
        .expect("column");
    fx.db.set_column_done(&done, true).expect("done");
    fx.db.move_task(&task, &done, None, 1.0).expect("move");
    let html = fx.modal(&task).await;
    assert!(html.contains("data-seats-fold"), "{html}");
    assert!(
        html.contains(r#"aria-expanded="false" aria-controls="tm-seat-rows""#),
        "{html}"
    );
    assert!(html.contains("1 of 2 approved"), "{html}");
    assert!(
        html.contains(r#"<code class="tm-seat-revision">at abc123</code>"#),
        "{html}"
    );
    assert!(html.contains(r#"id="tm-seat-rows" hidden"#), "{html}");
    assert_eq!(html.matches("data-seat-row=").count(), 2, "{html}");
}

#[tokio::test]
async fn seatless_card_should_offer_the_add_seat_control() {
    let fx = Fixture::new();
    let task = fx.task().await;

    // Drop both seats so the card has none
    for seat in ["code", "verify"] {
        fx.browse(
            "DELETE",
            &format!("/api/tasks/{task}/seats?name={seat}"),
            None,
        )
        .await;
    }

    // A writing member sees the add-seat control
    let html = fx.modal(&task).await;
    assert!(html.contains(r#"id="tm-group-seats">"#), "{html}");
    assert!(!html.contains(r#"id="tm-group-seats" hidden"#), "{html}");
    assert_eq!(html.matches("data-seat-row=").count(), 0, "{html}");
    assert!(!html.contains("data-seats-fold"), "{html}");
    assert!(html.contains(r#"data-owner-act="seat-add""#), "{html}");

    // A read-only member sees no add-seat control
    let viewer = fx.db.create_user("viewer").expect("viewer");
    let (record, raw) = new_api_token_record(&viewer, "viewer", AuthScope::Work, None);
    fx.db.create_api_token(&record).expect("token");
    let members = format!("/api/boards/{}/members", fx.board);
    let body = json!({"username": "viewer", "role": "viewer"});
    fx.browse("PUT", &members, Some(body)).await;
    let html = fx.modal_as(&raw, &task).await;
    assert!(html.contains(r#"id="tm-group-seats" hidden"#), "{html}");
    assert!(!html.contains(r#"data-owner-act="seat-add""#), "{html}");
}

#[tokio::test]
async fn panel_should_hide_drop_without_seats_manage() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let reviewer = fx.token(Some("reviewer"));
    let html = fx.modal_as(&reviewer, &task).await;
    assert_eq!(html.matches("data-seat-row=").count(), 2, "{html}");
    assert!(!html.contains(r#"data-owner-act="seat-drop""#), "{html}");

    let html = fx.modal(&task).await;
    assert!(
        html.contains(r#"data-owner-act="seat-drop" data-seat="code""#),
        "{html}"
    );
}

#[tokio::test]
async fn panel_should_say_a_hold_with_no_lease_stays_until_released() {
    let fx = Fixture::new();
    let task = fx.task().await;
    fx.browse("POST", &format!("/api/tasks/{task}/owner"), Some(json!({})))
        .await;
    let reviewer = fx.token(None);
    let take = format!("/api/tasks/{task}/seats/take");
    let body = json!({"seat": "code", "name": "rev-bot", "ttl_seconds": 600});
    fx.agent(&reviewer, &take, body).await;
    let html = fx.modal(&task).await;
    assert_eq!(
        html.matches("No lease, stays until released").count(),
        1,
        "{html}"
    );
    assert!(
        html.contains(r#"id="modal-owner-lease">No lease, stays until released<"#),
        "{html}"
    );

    fx.db
        .apply_task_change(&task, Actor::SYSTEM, |row| {
            let seat = row.seats.iter_mut().find(|seat| seat.name == "code");
            seat.expect("seat").lease_expires_at = None;
            ((), true)
        })
        .expect("change")
        .expect("task");
    let html = fx.modal(&task).await;
    assert_eq!(
        html.matches("No lease, stays until released").count(),
        2,
        "{html}"
    );
    assert!(
        html.contains(r#"tm-seat-lease">No lease, stays until released<"#),
        "{html}"
    );
}

struct OwnedCard {
    task: String,
    owner: String,
    seat: Option<String>,
}

impl OwnedCard {
    async fn new(fx: &Fixture, index: usize) -> Self {
        let task = fx.task().await;
        let grab = format!("/api/tasks/{task}/owner");
        let member = "card-circle-owner\" title=\"admin\" style=\"\">AD</span>".to_string();
        let mut seat = None;
        let owner = match index % 4 {
            0 => {
                fx.browse("POST", &grab, Some(json!({}))).await;
                member
            }
            1 => {
                let token = fx.token(Some("implementer"));
                let body = json!({"name": format!("impl-{index}"), "ttl_seconds": 600});
                fx.agent(&token, &grab, body).await;
                format!(
                    "card-circle-owner card-circle-agent\" title=\"impl-{index}\" style=\"\">IM<svg"
                )
            }
            2 => {
                let token = fx.token(Some("reviewer"));
                let body = json!({"name": format!("rev-{index}"), "ttl_seconds": 600});
                fx.agent(&token, &grab, body).await;
                format!(
                    "card-circle-owner card-circle-agent\" title=\"rev-{index}\" style=\"\">RE<svg"
                )
            }
            _ => {
                fx.browse("POST", &grab, Some(json!({}))).await;
                let token = fx.token(None);
                let take = format!("/api/tasks/{task}/seats/take");
                let body =
                    json!({"seat": "code", "name": format!("bot-{index}"), "ttl_seconds": 600});
                fx.agent(&token, &take, body).await;
                seat = Some(format!(
                    "card-circle-seat card-circle-agent\" title=\"bot-{index}\" style=\"\">RE<svg"
                ));
                member
            }
        };
        Self { task, owner, seat }
    }

    fn assert_drawn(&self, page: &str) {
        let chunk = page
            .split("data-task-id=\"")
            .find(|chunk| chunk.starts_with(self.task.as_str()))
            .expect("card on the page");
        assert!(chunk.contains(&self.owner), "{}: {chunk}", self.owner);
        assert_eq!(circles(chunk, "card-circle-owner"), 1, "{chunk}");
        assert_eq!(
            circles(chunk, "card-circle-seat"),
            usize::from(self.seat.is_some()),
            "{chunk}"
        );
        if let Some(seat) = &self.seat {
            assert!(chunk.contains(seat), "{seat}: {chunk}");
        }
    }
}

#[tokio::test]
async fn board_page_should_draw_every_circle_with_one_context() {
    // Give the board a lane, so its cards are drawn
    let fx = Fixture::new();
    fx.db.create_swimlane(&fx.board, "Lane").expect("lane");
    let uri = format!("/b/{}", fx.board);
    let mut cards = Vec::new();

    // Draw a board of 2 owned cards
    for index in [1, 3] {
        cards.push(OwnedCard::new(&fx, index).await);
    }
    let page = fx.browse("GET", &uri, None).await;
    let page = page.as_str().expect("html");
    for card in &cards {
        card.assert_drawn(page);
    }

    // Grow the board to 8 owned cards and draw it again
    for index in [0, 2, 4, 5, 6, 7] {
        cards.push(OwnedCard::new(&fx, index).await);
    }
    let page = fx.browse("GET", &uri, None).await;
    let page = page.as_str().expect("html");
    assert_eq!(cards.len(), 8);
    for card in &cards {
        card.assert_drawn(page);
    }
}
