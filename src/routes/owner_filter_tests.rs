use std::collections::BTreeSet;

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{Reply, TEST_TODO_COLUMN, call, held_disk};
use super::{OwnerKeys, router};
use crate::AppState;
use crate::auth::new_api_token_record;
use crate::db::Db;
use crate::db::support::{with_disk, with_limits};
use crate::models::AuthScope;
use crate::permissions::Permission;

struct Fixture {
    _dir: tempfile::TempDir,
    db: Db,
    app: axum::Router,
    cookie: String,
    ann_cookie: String,
    board: String,
    column: String,
    role_id: String,
    role_token: String,
    bare_token: String,
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("filter.redb").to_str().expect("utf8 path"))
            .expect("connect");
        let account = db.create_user("admin").expect("user");
        let ann = db.create_user("ann").expect("ann");
        let ann_session = db.create_session(&ann, "").expect("ann session");
        let session = db.create_session(&account, "").expect("session");
        let board = db.create_board(&account, "Filter").expect("board");
        db.create_swimlane(&board, "Lane").expect("lane");
        let column = db
            .create_column(&board, TEST_TODO_COLUMN, None)
            .expect("column");
        let role = db
            .create_agent_role(
                account.as_str(),
                "builder",
                BTreeSet::<Permission>::new(),
                false,
            )
            .expect("role");
        let mut record = new_api_token_record(&account, "builder-1", AuthScope::Admin, None);
        record.0.stamp.role_id = Some(role.id.clone());
        db.create_api_token(&record.0).expect("token");
        let (bare, bare_token) = new_api_token_record(&account, "bare", AuthScope::Admin, None);
        db.create_api_token(&bare).expect("token");
        let app = router(with_limits(
            with_disk(
                AppState::new(db.clone(), None, passkey_mode()),
                held_disk(&db),
            ),
            unthrottled_limits(),
        ));
        let fx = Self {
            _dir: dir,
            db,
            app,
            cookie: format!("session={session}"),
            ann_cookie: format!("session={ann_session}"),
            board,
            column,
            role_id: role.id,
            role_token: record.1,
            bare_token,
        };
        let added = fx
            .send(
                &format!("/api/boards/{}/members", fx.board),
                "PUT",
                json!({"username": "ann", "role": "member"}),
            )
            .await;
        assert_eq!(added.status, StatusCode::OK, "{}", added.body);
        fx
    }

    async fn send(&self, uri: &str, method: &str, body: Value) -> Reply {
        call(
            &self.app,
            method,
            uri,
            &[("cookie", &self.cookie)],
            Some(body),
        )
        .await
    }

    async fn card(&self, name: &str, grabbed_by: Option<&str>) -> String {
        let body = json!({"column_id": self.column, "name": name});
        let bearer = format!("Bearer {}", self.bare_token);
        let made = call(
            &self.app,
            "POST",
            "/api/tasks",
            &[("authorization", &bearer)],
            Some(body),
        )
        .await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
        let id = made.body["id"].as_str().expect("id").to_string();
        if let Some(token) = grabbed_by {
            let bearer = format!("Bearer {token}");
            let grabbed = call(
                &self.app,
                "POST",
                &format!("/api/tasks/{id}/owner"),
                &[("authorization", &bearer)],
                Some(json!({"name": "worker", "ttl_seconds": 600})),
            )
            .await;
            assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
        }
        id
    }

    async fn page(&self) -> String {
        let uri = format!("/b/{}", self.board);
        let page = call(&self.app, "GET", &uri, &[("cookie", &self.cookie)], None).await;
        assert_eq!(page.status, StatusCode::OK);
        page.body.as_str().expect("html").to_string()
    }
}

fn card_owner(page: &str, id: &str) -> String {
    let at = page
        .find(&format!("data-task-id=\"{id}\""))
        .expect("card on the page");
    let rest = &page[at..];
    let from = rest.find("data-owner=\"").expect("data-owner") + "data-owner=\"".len();
    let len = rest[from..].find('"').expect("closing quote");
    rest[from..from + len].to_string()
}

#[tokio::test]
async fn owner_filter_should_list_me_people_roles_and_no_owner() {
    let fx = Fixture::new().await;
    let page = fx.page().await;
    let me = page
        .find("<option value=\"Me\" data-owner=\"user:")
        .expect("Me");
    let ann = page
        .find("<option value=\"ann\" data-owner=\"user:")
        .expect("ann");
    let role = format!(
        "<option value=\"builder (role)\" data-owner=\"role:{}\">",
        fx.role_id
    );
    let role = page.find(&role).expect("role");
    let none = page
        .find("<option value=\"No owner\" data-owner=\"none\">")
        .expect("No owner");
    assert!(me < ann && ann < role && role < none);
    assert!(page.contains("id=\"f-owner\""));
}

#[tokio::test]
async fn owner_filter_should_match_a_role_to_its_agent_owned_cards() {
    let fx = Fixture::new().await;
    let by_role = fx.card("Built", Some(&fx.role_token)).await;
    let by_bare = fx.card("Bare", Some(&fx.bare_token)).await;
    let page = fx.page().await;
    let key = format!("role:{}", fx.role_id);
    assert_eq!(card_owner(&page, &by_role), key);
    assert!(page.contains(&format!("data-owner=\"{key}\">")));
    assert_eq!(card_owner(&page, &by_bare), "agent:worker");
}

#[tokio::test]
async fn owner_filter_should_list_roleless_agents() {
    let fx = Fixture::new().await;

    // No agent option shows while no agent holds a card
    let idle = fx.page().await;
    assert!(!idle.contains("(agent)\""));

    // Two cards of one roleless agent and one of a role add a single option
    fx.card("Bare", Some(&fx.bare_token)).await;
    fx.card("Bare again", Some(&fx.bare_token)).await;
    fx.card("Built", Some(&fx.role_token)).await;
    let page = fx.page().await;
    assert_eq!(page.matches("(agent)\"").count(), 1);

    // The agent option sits after the roles and before No owner
    let role = format!(
        "<option value=\"builder (role)\" data-owner=\"role:{}\">",
        fx.role_id
    );
    let role = page.find(&role).expect("role");
    let agent = format!(
        "<option value=\"worker (agent)\" data-owner=\"{}worker\">",
        OwnerKeys::AGENT
    );
    let agent = page.find(&agent).expect("agent");
    let none = page
        .find("<option value=\"No owner\" data-owner=\"none\">")
        .expect("No owner");
    assert!(role < agent && agent < none);
}

#[tokio::test]
async fn owner_filter_should_match_no_owner_to_free_cards() {
    let fx = Fixture::new().await;
    let free = fx.card("Free", None).await;
    let held = fx.card("Held", Some(&fx.role_token)).await;
    let page = fx.page().await;
    assert_eq!(card_owner(&page, &free), "");
    assert_ne!(card_owner(&page, &held), "");
    assert!(page.contains("<option value=\"No owner\" data-owner=\"none\">"));
}

#[tokio::test]
async fn owner_filter_should_list_a_roleless_agent_whose_card_sits_in_a_done_group() {
    let fx = Fixture::new().await;

    // Add a done column
    let made = fx
        .send(
            "/api/columns",
            "POST",
            json!({"board_id": fx.board, "name": "Finished", "is_done": true}),
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let done = made.body["id"].as_str().expect("column id").to_string();

    // Move a roleless agent's card into it
    let id = fx.card("Shipped", Some(&fx.bare_token)).await;
    let moved = fx
        .send(
            &format!("/api/tasks/{id}/move"),
            "POST",
            json!({"column_id": done}),
        )
        .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);

    // The card keeps its owner and the filter lists the agent
    let page = fx.page().await;
    assert!(
        page.contains("done-group-label"),
        "the card renders in a done group"
    );
    assert_eq!(card_owner(&page, &id), "agent:worker");
    let option = format!(
        "<option value=\"worker (agent)\" data-owner=\"{}worker\">",
        OwnerKeys::AGENT
    );
    assert!(page.contains(&option), "the filter lists the agent");
}

#[tokio::test]
async fn owner_filter_should_match_a_role_on_a_shared_board() {
    let fx = Fixture::new().await;
    let id = fx.card("Built", Some(&fx.role_token)).await;
    let uri = format!("/b/{}", fx.board);
    let reply = call(&fx.app, "GET", &uri, &[("cookie", &fx.ann_cookie)], None).await;
    assert_eq!(reply.status, StatusCode::OK);
    let page = reply.body.as_str().expect("html");
    let key = format!("role:{}", fx.role_id);
    assert_eq!(card_owner(page, &id), key);
    let option = format!("<option value=\"builder (role)\" data-owner=\"{key}\">");
    assert!(page.contains(&option), "the filter lists the role");
}

#[tokio::test]
async fn owner_filter_should_match_a_role_in_a_card_fragment_a_member_edits() {
    let fx = Fixture::new().await;
    let id = fx.card("Built", Some(&fx.role_token)).await;
    let edited = call(
        &fx.app,
        "PATCH",
        &format!("/api/tasks/{id}"),
        &[("cookie", &fx.ann_cookie)],
        Some(json!({"name": "Rebuilt"})),
    )
    .await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.body);
    let fragment = edited.body.as_str().expect("html");
    assert_eq!(card_owner(fragment, &id), format!("role:{}", fx.role_id));
}

#[tokio::test]
async fn owner_filter_should_tell_apart_members_with_one_display_name() {
    let fx = Fixture::new().await;

    // Add members whose names collide with ann, Me and no one
    for username in ["Ann", "ME", "zed"] {
        fx.db.create_user(username).expect("member");
        let added = fx
            .send(
                &format!("/api/boards/{}/members", fx.board),
                "PUT",
                json!({"username": username, "role": "member"}),
            )
            .await;
        assert_eq!(added.status, StatusCode::OK, "{}", added.body);
    }

    // Read the option values off the page
    let page = fx.page().await;
    let values: Vec<&str> = page
        .split("<option value=\"")
        .skip(1)
        .filter_map(|rest| {
            let (value, tail) = rest.split_once('"')?;
            tail.starts_with(" data-owner=\"").then_some(value)
        })
        .collect();

    // Every value is unique and only the collisions carry a short id
    let lowered: BTreeSet<String> = values.iter().map(|v| v.to_lowercase()).collect();
    assert_eq!(lowered.len(), values.len(), "{values:?}");
    assert!(values.contains(&"Me"), "{values:?}");
    assert!(values.contains(&"zed"), "{values:?}");
    let tagged = |name: &str| {
        values
            .iter()
            .filter(|v| v.to_lowercase().starts_with(&format!("{name} (")))
            .count()
    };
    assert_eq!(tagged("ann"), 2, "{values:?}");
    assert_eq!(tagged("me"), 1, "{values:?}");
}
