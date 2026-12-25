use axum::http::StatusCode;
use serde_json::{Value, json};
use utoipa::OpenApi;

use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{
    Reply, TEST_DOING_COLUMN, TEST_DONE_COLUMN, TEST_TODO_COLUMN, call, held_disk,
    unique_token_name,
};
use super::{ApiDoc, IF_OWNER_FENCE, router};
use crate::AppState;
use crate::auth::new_api_token_record;
use crate::db::Db;
use crate::db::support::{with_disk, with_limits};
use crate::models::{Actor, AuthScope, Owner, OwnerHolder};

struct Fixture {
    _dir: tempfile::TempDir,
    app: axum::Router,
    db: Db,
    cookie: String,
    tokens: [String; 2],
    board: String,
    column: String,
    other_column: String,
    done_column: String,
}

const ALPHA: usize = 0;
const BETA: usize = 1;

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("owner.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let account = db.create_user("admin").expect("user");
        let session = db.create_session(&account, "").expect("session");
        let board = db.create_board(&account, "Owner").expect("board");
        let column = db
            .create_column(&board, TEST_TODO_COLUMN, None)
            .expect("column");
        let other_column = db
            .create_column(&board, TEST_DOING_COLUMN, None)
            .expect("column");
        let done_column = db
            .create_column(&board, TEST_DONE_COLUMN, None)
            .expect("column");
        db.set_column_done(&done_column, true).expect("done");
        let token = || {
            let name = unique_token_name(&db, &account, "agent");
            let (record, raw) = new_api_token_record(&account, &name, AuthScope::Admin, None);
            db.create_api_token(&record).expect("token");
            raw
        };
        let tokens = [token(), token()];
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
            cookie: format!("session={session}"),
            tokens,
            board,
            column,
            other_column,
            done_column,
        }
    }

    async fn browse(&self, method: &str, uri: &str, fence: Option<&str>, body: Value) -> Reply {
        let mut headers = vec![("cookie", self.cookie.as_str())];
        if let Some(fence) = fence {
            headers.push(("if-owner-fence", fence));
        }
        call(&self.app, method, uri, &headers, Some(body)).await
    }

    async fn bearer(
        &self,
        who: usize,
        method: &str,
        uri: &str,
        fence: Option<&str>,
        body: Value,
    ) -> Reply {
        let bearer = format!("Bearer {}", self.tokens[who]);
        let mut headers = vec![("authorization", bearer.as_str())];
        if let Some(fence) = fence {
            headers.push(("if-owner-fence", fence));
        }
        call(&self.app, method, uri, &headers, Some(body)).await
    }

    async fn grab(&self, who: usize, task: &str, name: &str, ttl: Option<u64>) -> Reply {
        let body = json!({"name": name, "ttl_seconds": ttl});
        self.bearer(who, "POST", &owner_uri(task, ""), None, body)
            .await
    }

    async fn renew(&self, who: usize, task: &str, name: &str, fence: &str) -> Reply {
        let body = json!({"name": name, "ttl_seconds": 1200});
        let uri = owner_uri(task, "/renew");
        self.bearer(who, "POST", &uri, Some(fence), body).await
    }

    async fn release(&self, who: usize, task: &str, name: &str, fence: Option<&str>) -> Reply {
        let uri = owner_uri(task, "/release");
        self.bearer(who, "POST", &uri, fence, json!({"name": name}))
            .await
    }

    async fn take_over(&self, task: &str) -> Reply {
        let body = json!({"take_over": true});
        self.browse("POST", &owner_uri(task, ""), None, body).await
    }

    async fn task(&self) -> String {
        let body = json!({"column_id": self.column, "name": "Card"});
        self.create(body).await
    }

    async fn create(&self, body: Value) -> String {
        let made = self.bearer(ALPHA, "POST", "/api/tasks", None, body).await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
        made.body["id"].as_str().expect("id").to_string()
    }

    async fn child_of(&self, epic: &str) -> String {
        let child = self.task().await;
        let body = json!({"kind": "parent", "target_id": epic});
        let uri = format!("/api/tasks/{child}/links");
        let linked = self.bearer(ALPHA, "POST", &uri, None, body).await;
        assert_eq!(linked.status, StatusCode::OK, "{}", linked.body);
        child
    }

    async fn finish(&self, task: &str) {
        let body = json!({"column_id": self.done_column, "position": 0});
        let uri = format!("/api/tasks/{task}/move");
        let moved = self.bearer(ALPHA, "POST", &uri, None, body).await;
        assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    }

    async fn detail(&self, task: &str) -> Value {
        let uri = format!("/api/tasks/{task}");
        let read = call(&self.app, "GET", &uri, &[("cookie", &self.cookie)], None).await;
        assert_eq!(read.status, StatusCode::OK, "{}", read.body);
        read.body
    }

    fn lapse(&self, task: &str) {
        self.db
            .apply_task_change(task, Actor::SYSTEM, |row| {
                let owner = row.owner.as_mut().expect("owner");
                owner.lease_expires_at = Some("2020-01-01T00:00:00+00:00".to_string());
                ((), true)
            })
            .expect("change")
            .expect("task");
    }
}

fn owner_uri(task: &str, rest: &str) -> String {
    format!("/api/tasks/{task}/owner{rest}")
}

fn fence_of(reply: &Reply) -> String {
    reply.body["fence"].as_u64().expect("fence").to_string()
}

fn assert_refused(reply: &Reply, status: StatusCode, code: &str) {
    assert_eq!(reply.status, status, "{}", reply.body);
    assert_eq!(reply.code.as_deref(), Some(code), "{}", reply.body);
}

#[tokio::test]
async fn owner_grab_should_refuse_a_second_taker_with_409() {
    let fx = Fixture::new();
    let task = fx.task().await;

    let first = fx.grab(ALPHA, &task, "builder", Some(60)).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    assert_eq!(first.body["live"], true);
    assert_eq!(first.body["holder"]["kind"], "agent");
    assert_eq!(first.body["holder"]["name"], "builder");
    let second = fx.grab(BETA, &task, "builder", Some(60)).await;
    assert_refused(&second, StatusCode::CONFLICT, "owner_held");
    let renamed = fx.grab(ALPHA, &task, "other", Some(60)).await;
    assert_refused(&renamed, StatusCode::CONFLICT, "owner_held");

    let again = fx.grab(ALPHA, &task, "builder", Some(60)).await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.body);
    assert_eq!(fence_of(&again), fence_of(&first));
    let detail = fx.detail(&task).await;
    assert_eq!(detail["owner"]["holder"]["name"], "builder");
    assert_eq!(detail["owner"]["fence"], first.body["fence"]);
}

#[tokio::test]
async fn owner_grab_should_need_a_name_from_a_token_and_a_sane_lease() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let uri = owner_uri(&task, "");
    let long = "a".repeat(201);
    for body in [
        json!({}),
        json!({"name": "  "}),
        json!({"name": long}),
        json!({"name": "builder", "ttl_seconds": 0}),
        json!({"name": "builder", "ttl_seconds": 86401}),
    ] {
        let refused = fx.bearer(ALPHA, "POST", &uri, None, body.clone()).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{body}");
    }
    let body = json!({"name": "builder", "take_over": true});
    let taken = fx.bearer(ALPHA, "POST", &uri, None, body).await;
    assert_eq!(taken.status, StatusCode::FORBIDDEN, "{}", taken.body);
    assert_eq!(fx.detail(&task).await["owner"], Value::Null);

    let human = fx.browse("POST", &uri, None, json!({})).await;
    assert_eq!(human.status, StatusCode::OK, "{}", human.body);
    assert_eq!(human.body["holder"]["kind"], "human");
    assert_eq!(human.body["lease_expires_at"], Value::Null);
    assert_eq!(human.body["live"], true);
}

#[tokio::test]
async fn owner_take_over_should_replace_the_owner() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let grabbed = fx.grab(ALPHA, &task, "builder", Some(600)).await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);

    let uri = owner_uri(&task, "");
    let refused = fx.browse("POST", &uri, None, json!({})).await;
    assert_refused(&refused, StatusCode::CONFLICT, "owner_held");
    let taken = fx.take_over(&task).await;
    assert_eq!(taken.status, StatusCode::OK, "{}", taken.body);
    assert_eq!(taken.body["holder"]["kind"], "human");
    assert_eq!(taken.body["live"], true);
    assert_ne!(fence_of(&taken), fence_of(&grabbed));
    let detail = fx.detail(&task).await;
    assert_eq!(detail["owner"]["holder"]["kind"], "human");

    let renew = fx.renew(ALPHA, &task, "builder", &fence_of(&grabbed)).await;
    assert_refused(&renew, StatusCode::CONFLICT, "stale_fence");
}

#[tokio::test]
async fn owner_lease_lapse_should_free_the_card_and_keep_the_name() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let grabbed = fx.grab(ALPHA, &task, "builder", Some(600)).await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    fx.lapse(&task);

    let detail = fx.detail(&task).await;
    assert_eq!(detail["owner"]["holder"]["name"], "builder");
    assert_eq!(detail["owner"]["live"], false);
    let renew = fx.renew(ALPHA, &task, "builder", &fence_of(&grabbed)).await;
    assert_refused(&renew, StatusCode::CONFLICT, "stale_fence");

    let next = fx.grab(BETA, &task, "reviewer", Some(600)).await;
    assert_eq!(next.status, StatusCode::OK, "{}", next.body);
    assert_eq!(next.body["holder"]["name"], "reviewer");
    assert!(next.body["fence"].as_u64() > grabbed.body["fence"].as_u64());
}

#[tokio::test]
async fn owner_release_should_end_the_lease_and_keep_the_name() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let grabbed = fx.grab(ALPHA, &task, "builder", Some(600)).await;
    let fence = fence_of(&grabbed);

    let missing = fx.release(ALPHA, &task, "builder", None).await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST, "{}", missing.body);
    let stranger = fx.release(BETA, &task, "builder", Some(&fence)).await;
    assert_refused(&stranger, StatusCode::CONFLICT, "owner_held");

    let renewed = fx.renew(ALPHA, &task, "builder", &fence).await;
    assert_eq!(renewed.status, StatusCode::OK, "{}", renewed.body);
    assert_ne!(
        renewed.body["lease_expires_at"],
        grabbed.body["lease_expires_at"]
    );
    let released = fx.release(ALPHA, &task, "builder", Some(&fence)).await;
    assert_eq!(released.status, StatusCode::OK, "{}", released.body);
    let detail = fx.detail(&task).await;
    assert_eq!(detail["owner"]["holder"]["name"], "builder");
    assert_eq!(detail["owner"]["live"], false);

    let again = fx.release(ALPHA, &task, "builder", Some(&fence)).await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.body);
    let free = fx.grab(BETA, &task, "reviewer", None).await;
    assert_eq!(free.status, StatusCode::OK, "{}", free.body);
}

#[tokio::test]
async fn owner_stale_fence_should_be_refused() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let grabbed = fx.grab(ALPHA, &task, "builder", Some(600)).await;
    let old = fence_of(&grabbed);
    let current = fence_of(&fx.take_over(&task).await);
    assert_ne!(old, current);

    let edit = format!("/api/tasks/{task}");
    let name = json!({"name": "Late"});
    let stale_edit = fx.bearer(ALPHA, "PATCH", &edit, Some(&old), name).await;
    assert_refused(&stale_edit, StatusCode::CONFLICT, "stale_fence");
    let moving = json!({"column_id": fx.other_column, "position": 0});
    let move_uri = format!("/api/tasks/{task}/move");
    let stale_move = fx
        .bearer(ALPHA, "POST", &move_uri, Some(&old), moving)
        .await;
    assert_refused(&stale_move, StatusCode::CONFLICT, "stale_fence");
    let comment_uri = format!("/api/tasks/{task}/comments");
    let comment = json!({"body": "late"});
    let stale_comment = fx
        .bearer(ALPHA, "POST", &comment_uri, Some(&old), comment)
        .await;
    assert_refused(&stale_comment, StatusCode::CONFLICT, "stale_fence");
    let detail = fx.detail(&task).await;
    assert_eq!(detail["name"], "Card");
    assert_eq!(detail["column_id"], fx.column);

    let fresh = fx
        .browse("PATCH", &edit, Some(&current), json!({"name": "Fresh"}))
        .await;
    assert_eq!(fresh.status, StatusCode::OK, "{}", fresh.body);
}

async fn lose_fence(fx: &Fixture, task: &str) -> (String, String) {
    let old = fence_of(&fx.grab(ALPHA, task, "builder", Some(600)).await);
    let current = fence_of(&fx.take_over(task).await);
    assert_ne!(old, current);
    (old, current)
}

fn stored(fx: &Fixture, task: &str) -> Value {
    let row = fx.db.task(task).expect("read").expect("task");
    serde_json::to_value(row).expect("row")
}

fn stored_link(fx: &Fixture, task: &str, link: &str) -> Value {
    let row = stored(fx, task);
    let links = row["links"].as_array().expect("links");
    links
        .iter()
        .find(|held| held["id"] == link)
        .cloned()
        .expect("link")
}

fn assert_ok(reply: &Reply) {
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
}

fn body_id(reply: &Reply) -> String {
    reply.body["id"].as_str().expect("id").to_string()
}

#[tokio::test]
async fn task_link_should_refuse_a_stale_fence() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let linked = fx.task().await;
    let third = fx.task().await;
    let (old, current) = lose_fence(&fx, &task).await;

    // A link made under the current fence is the one a stale delete aims at
    let links = format!("/api/tasks/{task}/links");
    let existing = json!({"kind": "related", "target_id": linked});
    let made = fx.browse("POST", &links, Some(&current), existing).await;
    assert_ok(&made);
    let link = body_id(&made);
    let before = [
        stored(&fx, &task),
        stored(&fx, &linked),
        stored(&fx, &third),
    ];

    // The first holder's fence is stale for both writes
    let new = json!({"kind": "related", "target_id": third});
    let stale_create = fx.bearer(ALPHA, "POST", &links, Some(&old), new).await;
    assert_refused(&stale_create, StatusCode::CONFLICT, "stale_fence");
    let link_uri = format!("{links}/{link}");
    let stale_delete = fx
        .bearer(ALPHA, "DELETE", &link_uri, Some(&old), json!({}))
        .await;
    assert_refused(&stale_delete, StatusCode::CONFLICT, "stale_fence");

    // No task row changed, history included
    let after = [
        stored(&fx, &task),
        stored(&fx, &linked),
        stored(&fx, &third),
    ];
    assert_eq!(before, after);
}

#[tokio::test]
async fn task_link_should_not_fence_the_target() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let leased = fx.task().await;
    lose_fence(&fx, &leased).await;

    let links = format!("/api/tasks/{task}/links");
    let body = json!({"kind": "related", "target_id": leased});
    let made = fx.bearer(ALPHA, "POST", &links, Some("1"), body).await;
    assert_ok(&made);
}

#[tokio::test]
async fn link_change_should_not_fence_the_other_end_of_a_retyped_link() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let leased = fx.task().await;
    let links = format!("/api/tasks/{task}/links");
    let body = json!({"kind": "related", "target_id": leased});
    let made = fx.bearer(ALPHA, "POST", &links, None, body).await;
    assert_ok(&made);
    lose_fence(&fx, &leased).await;

    let uri = format!("{links}/{}", body_id(&made));
    let retyped = fx
        .bearer(
            ALPHA,
            "PATCH",
            &uri,
            Some("1"),
            json!({"kind": "blocked_by"}),
        )
        .await;
    assert_ok(&retyped);
    assert_eq!(retyped.body["kind"], "blocked_by");
}

#[test]
fn fenced_writes_should_list_stale_fence_in_the_openapi_spec() {
    let spec: Value =
        serde_json::from_str(&ApiDoc::openapi().to_json().expect("json")).expect("spec");
    let fenced = [
        ("/api/tasks/{id}/links", "post"),
        ("/api/tasks/{id}/links/{link_id}", "delete"),
        ("/api/tasks/{id}/subtasks", "post"),
        ("/api/tasks/{id}/subtasks/{sub_id}", "patch"),
        ("/api/tasks/{id}/subtasks/{sub_id}", "delete"),
        ("/api/tasks/{id}/links/{link_id}", "patch"),
        ("/api/tasks/{id}/umbrella", "put"),
        ("/api/tasks/{id}/subtasks/order", "put"),
        ("/api/tasks/{id}/subtasks", "delete"),
        ("/api/tasks/{id}/subtasks/{sub_id}/convert", "post"),
    ];
    for (path, method) in fenced {
        let operation = &spec["paths"][path][method];
        let parameters = operation["parameters"].to_string();
        assert!(parameters.contains("If-Owner-Fence"), "{method} {path}");
        let conflict = operation["responses"]["409"]["description"].to_string();
        assert!(conflict.contains("stale_fence"), "{method} {path}");
    }
}

#[tokio::test]
async fn subtask_should_refuse_a_stale_fence() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let (old, current) = lose_fence(&fx, &task).await;

    // A subtask made under the current fence is the one the stale writes aim at
    let subtasks = format!("/api/tasks/{task}/subtasks");
    let made = fx
        .browse("POST", &subtasks, Some(&current), json!({"name": "Step"}))
        .await;
    assert_ok(&made);
    let sub_uri = format!("{subtasks}/{}", body_id(&made));
    let before = stored(&fx, &task);

    // The first holder's fence is stale for create, update and delete
    let new = json!({"name": "Late"});
    let stale_create = fx.bearer(ALPHA, "POST", &subtasks, Some(&old), new).await;
    assert_refused(&stale_create, StatusCode::CONFLICT, "stale_fence");
    let rewrite = json!({"name": "Rewritten", "done": true});
    let stale_update = fx
        .bearer(ALPHA, "PATCH", &sub_uri, Some(&old), rewrite)
        .await;
    assert_refused(&stale_update, StatusCode::CONFLICT, "stale_fence");
    let stale_delete = fx
        .bearer(ALPHA, "DELETE", &sub_uri, Some(&old), json!({}))
        .await;
    assert_refused(&stale_delete, StatusCode::CONFLICT, "stale_fence");

    // The row, history included, and the checklist are as they were
    assert_eq!(before, stored(&fx, &task));
    let detail = fx.detail(&task).await;
    assert_eq!(detail["subtasks"].as_array().map(Vec::len), Some(1));
    assert_eq!(detail["subtasks"][0]["name"], "Step");
    assert_eq!(detail["subtasks"][0]["done"], false);
}

#[tokio::test]
async fn task_link_should_accept_the_current_fence() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let (_, current) = lose_fence(&fx, &task).await;
    let links = format!("/api/tasks/{task}/links");

    // A link is made and deleted, with the current fence and with no header
    for fence in [Some(current.as_str()), None] {
        let target = fx.task().await;
        let body = json!({"kind": "related", "target_id": target});
        let made = fx.browse("POST", &links, fence, body).await;
        assert_ok(&made);
        let link = body_id(&made);
        assert_eq!(stored_link(&fx, &task, &link)["target_id"], target);

        let deleted = fx
            .browse("DELETE", &format!("{links}/{link}"), fence, json!({}))
            .await;
        assert_ok(&deleted);
        assert_eq!(stored(&fx, &task)["links"], json!([]));
    }
}

#[tokio::test]
async fn subtask_should_accept_the_current_fence() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let (_, current) = lose_fence(&fx, &task).await;

    // Subtasks, with the current fence and with no header
    let subtasks = format!("/api/tasks/{task}/subtasks");
    for fence in [Some(current.as_str()), None] {
        let made = fx
            .browse("POST", &subtasks, fence, json!({"name": "Step"}))
            .await;
        assert_ok(&made);
        let sub_uri = format!("{subtasks}/{}", body_id(&made));
        let rewrite = json!({"name": "Rewritten", "done": true});
        let updated = fx.browse("PATCH", &sub_uri, fence, rewrite).await;
        assert_ok(&updated);
        assert_eq!(updated.body["name"], "Rewritten");
        assert_eq!(updated.body["done"], true);
        let deleted = fx.browse("DELETE", &sub_uri, fence, json!({})).await;
        assert_ok(&deleted);
    }
    let detail = fx.detail(&task).await;
    assert_eq!(detail["subtasks"].as_array().map(Vec::len), Some(0));
}

async fn epic(fx: &Fixture) -> String {
    fx.create(json!({"column_id": fx.column, "name": "Epic", "kind": "epic"}))
        .await
}

async fn task_count(fx: &Fixture) -> usize {
    let headers = [("cookie", fx.cookie.as_str())];
    let read = call(&fx.app, "GET", &board_list(fx), &headers, None).await;
    assert_ok(&read);
    read.body["items"].as_array().expect("items").len()
}

fn step_names(detail: &Value) -> Vec<&str> {
    detail["subtasks"]
        .as_array()
        .expect("subtasks")
        .iter()
        .map(|step| step["name"].as_str().expect("name"))
        .collect()
}

#[tokio::test]
async fn link_change_should_refuse_a_stale_fence() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let linked = fx.task().await;
    let umbrella = epic(&fx).await;
    let other_umbrella = epic(&fx).await;
    let (old, current) = lose_fence(&fx, &task).await;

    // The relation and the umbrella are made under the current fence
    let links = format!("/api/tasks/{task}/links");
    let relation = json!({"kind": "related", "target_id": linked});
    let made = fx.browse("POST", &links, Some(&current), relation).await;
    assert_ok(&made);
    let link = body_id(&made);
    let parent = json!({"kind": "parent", "target_id": umbrella});
    let umbrella_made = fx.browse("POST", &links, Some(&current), parent).await;
    assert_ok(&umbrella_made);
    let before = [
        stored(&fx, &task),
        stored(&fx, &linked),
        stored(&fx, &umbrella),
        stored(&fx, &other_umbrella),
    ];

    // The first holder's fence is stale for a type change and an umbrella change
    let retype = json!({"kind": "blocked_by"});
    let link_uri = format!("{links}/{link}");
    let stale_retype = fx
        .bearer(ALPHA, "PATCH", &link_uri, Some(&old), retype)
        .await;
    assert_refused(&stale_retype, StatusCode::CONFLICT, "stale_fence");
    let move_to = json!({"target_id": other_umbrella});
    let umbrella_uri = format!("/api/tasks/{task}/umbrella");
    let stale_umbrella = fx
        .bearer(ALPHA, "PUT", &umbrella_uri, Some(&old), move_to)
        .await;
    assert_refused(&stale_umbrella, StatusCode::CONFLICT, "stale_fence");

    // No task row changed, history and both tasks' links included
    let after = [
        stored(&fx, &task),
        stored(&fx, &linked),
        stored(&fx, &umbrella),
        stored(&fx, &other_umbrella),
    ];
    assert_eq!(before, after);
}

#[tokio::test]
async fn link_change_should_not_fence_the_new_umbrella() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let umbrella = epic(&fx).await;
    let leased = epic(&fx).await;
    let parent = json!({"kind": "parent", "target_id": umbrella});
    let links = format!("/api/tasks/{task}/links");
    assert_ok(&fx.bearer(ALPHA, "POST", &links, None, parent).await);
    lose_fence(&fx, &leased).await;

    let body = json!({"target_id": leased});
    let uri = format!("/api/tasks/{task}/umbrella");
    let changed = fx.bearer(ALPHA, "PUT", &uri, Some("1"), body).await;
    assert_ok(&changed);
    assert_eq!(changed.body["target_id"], leased);
}

#[tokio::test]
async fn checklist_rewrite_should_refuse_a_stale_fence() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let (old, current) = lose_fence(&fx, &task).await;

    // The steps are made under the current fence
    let subtasks = format!("/api/tasks/{task}/subtasks");
    let mut steps = Vec::new();
    for name in ["One", "Two"] {
        let body = json!({"name": name});
        let made = fx.browse("POST", &subtasks, Some(&current), body).await;
        assert_ok(&made);
        steps.push(body_id(&made));
    }
    let before = stored(&fx, &task);
    let tasks_before = task_count(&fx).await;

    // The first holder's fence is stale for a reorder, a delete of all and a conversion
    let reversed = json!({"order": [steps[1], steps[0]]});
    let order_uri = format!("{subtasks}/order");
    let stale_reorder = fx
        .bearer(ALPHA, "PUT", &order_uri, Some(&old), reversed)
        .await;
    assert_refused(&stale_reorder, StatusCode::CONFLICT, "stale_fence");
    let stale_clear = fx
        .bearer(ALPHA, "DELETE", &subtasks, Some(&old), json!({}))
        .await;
    assert_refused(&stale_clear, StatusCode::CONFLICT, "stale_fence");
    let convert_uri = format!("{subtasks}/{}/convert", steps[0]);
    let stale_convert = fx
        .bearer(ALPHA, "POST", &convert_uri, Some(&old), json!({}))
        .await;
    assert_refused(&stale_convert, StatusCode::CONFLICT, "stale_fence");

    // The row, history included, the checklist order and the task count are as they were
    assert_eq!(before, stored(&fx, &task));
    assert_eq!(tasks_before, task_count(&fx).await);
    let detail = fx.detail(&task).await;
    assert_eq!(step_names(&detail), ["One", "Two"]);
}

#[tokio::test]
async fn checklist_rewrite_should_accept_the_current_fence() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let (_, current) = lose_fence(&fx, &task).await;
    let subtasks = format!("/api/tasks/{task}/subtasks");

    // Every rewrite, with the current fence and with no header
    for fence in [Some(current.as_str()), None] {
        // Two steps, then the order reversed
        let mut steps = Vec::new();
        for name in ["One", "Two"] {
            let made = fx
                .browse("POST", &subtasks, fence, json!({"name": name}))
                .await;
            assert_ok(&made);
            steps.push(body_id(&made));
        }
        let reversed = json!({"order": [steps[1], steps[0]]});
        let reordered = fx
            .browse("PUT", &format!("{subtasks}/order"), fence, reversed)
            .await;
        assert_ok(&reordered);
        assert_eq!(reordered.body, json!([steps[1], steps[0]]));

        // One step becomes a task
        let tasks_before = task_count(&fx).await;
        let convert_uri = format!("{subtasks}/{}/convert", steps[1]);
        let converted = fx.browse("POST", &convert_uri, fence, json!({})).await;
        assert_eq!(converted.status, StatusCode::CREATED, "{}", converted.body);
        assert_eq!(converted.body["name"], "Two");
        assert_eq!(tasks_before + 1, task_count(&fx).await);
        assert_eq!(step_names(&fx.detail(&task).await), ["One"]);

        // The rest of the checklist is deleted
        let cleared = fx.browse("DELETE", &subtasks, fence, json!({})).await;
        assert_ok(&cleared);
        assert_eq!(step_names(&fx.detail(&task).await), Vec::<&str>::new());
    }
}

#[tokio::test]
async fn link_change_should_accept_the_current_fence() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let (_, current) = lose_fence(&fx, &task).await;
    let links = format!("/api/tasks/{task}/links");

    // Every link change, with the current fence and with no header
    for fence in [Some(current.as_str()), None] {
        // A type change, stored
        let target = fx.task().await;
        let relation = json!({"kind": "related", "target_id": target});
        let made = fx.browse("POST", &links, fence, relation).await;
        assert_ok(&made);
        let retyped = fx
            .browse(
                "PATCH",
                &format!("{links}/{}", body_id(&made)),
                fence,
                json!({"kind": "blocked_by"}),
            )
            .await;
        assert_ok(&retyped);
        assert_eq!(retyped.body["kind"], "blocked_by");
        let kept = stored_link(&fx, &task, &body_id(&retyped));
        assert_eq!(kept["kind"], "blocked_by");

        // An umbrella change, stored
        let (first, second) = (epic(&fx).await, epic(&fx).await);
        let parent = json!({"kind": "parent", "target_id": first});
        let umbrella = fx.browse("POST", &links, fence, parent).await;
        assert_ok(&umbrella);
        let uri = format!("/api/tasks/{task}/umbrella");
        let moved = fx
            .browse("PUT", &uri, fence, json!({"target_id": second}))
            .await;
        assert_ok(&moved);
        assert_eq!(moved.body["target_id"], second);
        let placed = stored_link(&fx, &task, &body_id(&moved));
        assert_eq!(placed["target_id"], second);

        // The umbrella link is removed
        let removed = fx
            .browse(
                "DELETE",
                &format!("{links}/{}", body_id(&moved)),
                fence,
                json!({}),
            )
            .await;
        assert_ok(&removed);
    }
}

#[tokio::test]
async fn if_claim_fence_header_should_no_longer_guard_a_write() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let grabbed = fx.grab(ALPHA, &task, "builder", Some(600)).await;
    let fence = fence_of(&grabbed);
    let edit = format!("/api/tasks/{task}");
    let bearer = format!("Bearer {}", fx.tokens[ALPHA]);

    // A wrong If-Claim-Fence passes, as does one that is not a number
    for claim_fence in ["99", "x"] {
        let headers = [
            ("authorization", bearer.as_str()),
            ("if-claim-fence", claim_fence),
        ];
        let body = json!({"name": format!("Claim {claim_fence}")});
        let written = call(&fx.app, "PATCH", &edit, &headers, Some(body)).await;
        assert_eq!(written.status, StatusCode::OK, "{}", written.body);
    }

    // A wrong If-Owner-Fence still refuses, with or without a matching If-Claim-Fence beside it
    for claim_fence in ["99", fence.as_str()] {
        let headers = [
            ("authorization", bearer.as_str()),
            (IF_OWNER_FENCE, "99"),
            ("if-claim-fence", claim_fence),
        ];
        let body = json!({"name": "Late"});
        let refused = call(&fx.app, "PATCH", &edit, &headers, Some(body)).await;
        assert_refused(&refused, StatusCode::CONFLICT, "stale_fence");
    }

    // The live fence in If-Owner-Fence passes beside a wrong If-Claim-Fence
    let headers = [
        ("authorization", bearer.as_str()),
        (IF_OWNER_FENCE, fence.as_str()),
        ("if-claim-fence", "99"),
    ];
    let body = json!({"name": "Fresh"});
    let fresh = call(&fx.app, "PATCH", &edit, &headers, Some(body)).await;
    assert_eq!(fresh.status, StatusCode::OK, "{}", fresh.body);
    assert_eq!(fx.detail(&task).await["name"], "Fresh");
}

#[tokio::test]
async fn owner_should_not_restrict_move_or_edit() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let grabbed = fx.grab(ALPHA, &task, "builder", None).await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);

    let edit_uri = format!("/api/tasks/{task}");
    let name = json!({"name": "Edited"});
    let edit = fx.bearer(BETA, "PATCH", &edit_uri, None, name).await;
    assert_eq!(edit.status, StatusCode::OK, "{}", edit.body);
    let move_uri = format!("/api/tasks/{task}/move");
    let moving = json!({"column_id": fx.other_column, "position": 0});
    let moved = fx.bearer(BETA, "POST", &move_uri, None, moving).await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    let comment_uri = format!("/api/tasks/{task}/comments");
    let comment = fx
        .browse("POST", &comment_uri, None, json!({"body": "hi"}))
        .await;
    assert_eq!(comment.status, StatusCode::OK, "{}", comment.body);

    let detail = fx.detail(&task).await;
    assert_eq!(detail["name"], "Edited");
    assert_eq!(detail["column_id"], fx.other_column);
    assert_eq!(detail["owner"]["holder"]["name"], "builder");
    assert_eq!(detail["owner"]["live"], true);
}

#[tokio::test]
async fn fenceless_write_should_pass_on_an_owned_card() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let grabbed = fx.grab(ALPHA, &task, "builder", None).await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);

    let move_uri = format!("/api/tasks/{task}/move");
    let moving = json!({"column_id": fx.other_column, "position": 0});
    let moved = fx.bearer(BETA, "POST", &move_uri, None, moving).await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    let edit_uri = format!("/api/tasks/{task}");
    let edit = fx
        .bearer(BETA, "PATCH", &edit_uri, None, json!({"name": "Edited"}))
        .await;
    assert_eq!(edit.status, StatusCode::OK, "{}", edit.body);
    let comment_uri = format!("/api/tasks/{task}/comments");
    let comment = fx
        .bearer(BETA, "POST", &comment_uri, None, json!({"body": "hi"}))
        .await;
    assert_eq!(comment.status, StatusCode::OK, "{}", comment.body);
}

#[tokio::test]
async fn owner_migrated_owner_should_not_block_a_grab_or_a_fence() {
    let fx = Fixture::new();
    let task = fx.task().await;
    fx.db
        .apply_task_change(&task, Actor::SYSTEM, |row| {
            row.owner = Some(Owner {
                holder: OwnerHolder::Human {
                    id: "member".to_string(),
                },
                lease_expires_at: None,
                role: None,
                since: None,
            });
            ((), true)
        })
        .expect("change")
        .expect("task");

    let edit = format!("/api/tasks/{task}");
    let name = json!({"name": "Edited"});
    let edited = fx.bearer(BETA, "PATCH", &edit, Some("7"), name).await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.body);
    let grabbed = fx.grab(ALPHA, &task, "builder", Some(60)).await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    let detail = fx.detail(&task).await;
    assert_eq!(detail["owner"]["holder"]["name"], "builder");
}

#[tokio::test]
async fn owner_grab_should_return_the_trimmed_role_and_keep_it_on_a_renew() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let body = json!({"name": "builder", "ttl_seconds": 60, "role": "  runner "});
    let first = fx
        .bearer(ALPHA, "POST", &owner_uri(&task, ""), None, body)
        .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    assert_eq!(first.body["role"], "runner");

    let renewed = fx.renew(ALPHA, &task, "builder", &fence_of(&first)).await;
    assert_eq!(renewed.status, StatusCode::OK, "{}", renewed.body);
    assert_eq!(renewed.body["role"], "runner");
    let detail = fx.detail(&task).await;
    assert_eq!(detail["owner"]["role"], "runner");

    let body = json!({"name": "builder", "ttl_seconds": 60});
    let again = fx
        .bearer(ALPHA, "POST", &owner_uri(&task, ""), None, body)
        .await;
    assert_eq!(again.body["role"], "runner");

    let body = json!({"name": "builder", "ttl_seconds": 60, "role": "checker"});
    let uri = owner_uri(&task, "/renew");
    let changed = fx
        .bearer(ALPHA, "POST", &uri, Some(&fence_of(&first)), body)
        .await;
    assert_eq!(changed.body["role"], "checker");
}

#[tokio::test]
async fn owner_grab_should_refuse_a_role_over_forty_characters() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let body = |role: String| json!({"name": "builder", "ttl_seconds": 60, "role": role});
    let long = fx
        .bearer(
            ALPHA,
            "POST",
            &owner_uri(&task, ""),
            None,
            body("r".repeat(41)),
        )
        .await;
    assert_eq!(long.status, StatusCode::BAD_REQUEST, "{}", long.body);
    assert!(
        long.body["message"]
            .as_str()
            .is_some_and(|e| e.contains("role"))
    );
    let exact = fx
        .bearer(
            ALPHA,
            "POST",
            &owner_uri(&task, ""),
            None,
            body("r".repeat(40)),
        )
        .await;
    assert_eq!(exact.status, StatusCode::OK, "{}", exact.body);
    let blank = fx
        .bearer(
            ALPHA,
            "POST",
            &owner_uri(&task, ""),
            None,
            body("   ".to_string()),
        )
        .await;
    assert_eq!(blank.body["role"], "r".repeat(40));
}

#[tokio::test]
async fn owner_since_should_change_with_the_holder_and_stay_on_a_renew() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let first = fx.grab(ALPHA, &task, "builder", Some(60)).await;
    let since = first.body["since"].as_str().expect("since").to_string();
    assert!(
        chrono::DateTime::parse_from_rfc3339(&since).is_ok(),
        "{since}"
    );

    let renewed = fx.renew(ALPHA, &task, "builder", &fence_of(&first)).await;
    assert_eq!(renewed.body["since"], since.as_str());
    let again = fx.grab(ALPHA, &task, "builder", Some(60)).await;
    assert_eq!(again.body["since"], since.as_str());
    let detail = fx.detail(&task).await;
    assert_eq!(detail["owner"]["since"], since.as_str());

    let taken = fx.take_over(&task).await;
    assert_eq!(taken.status, StatusCode::OK, "{}", taken.body);
    let taken_since = taken.body["since"].as_str().expect("since");
    assert_ne!(taken_since, since);
    assert!(taken.body["role"].is_null());
}

#[tokio::test]
async fn owner_regrab_after_a_release_should_drop_the_role_and_restart_since() {
    let fx = Fixture::new();
    let task = fx.task().await;

    // Grab with a role
    let body = json!({"name": "builder", "ttl_seconds": 60, "role": "runner"});
    let first = fx
        .bearer(ALPHA, "POST", &owner_uri(&task, ""), None, body)
        .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);

    // Release, then grab again with no role
    let released = fx
        .release(ALPHA, &task, "builder", Some(&fence_of(&first)))
        .await;
    assert_eq!(released.status, StatusCode::OK, "{}", released.body);
    let again = fx.grab(ALPHA, &task, "builder", Some(60)).await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.body);

    // The new hold has no role and a new start
    let detail = fx.detail(&task).await;
    assert!(detail["owner"]["role"].is_null());
    assert_ne!(detail["owner"]["since"], first.body["since"]);
}

#[tokio::test]
async fn owner_since_should_read_null_for_an_owner_stored_without_it() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let first = fx.grab(ALPHA, &task, "builder", Some(60)).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    fx.db
        .apply_task_change(&task, Actor::SYSTEM, |row| {
            let owner = row.owner.as_mut().expect("owner");
            owner.since = None;
            ((), true)
        })
        .expect("change");
    let detail = fx.detail(&task).await;
    assert!(detail["owner"]["since"].is_null());
    assert!(detail["owner"]["role"].is_null());
}

#[test]
fn owner_openapi_should_document_role_and_since() {
    let spec: Value =
        serde_json::from_str(&ApiDoc::openapi().to_json().expect("json")).expect("spec");
    let schemas = &spec["components"]["schemas"];
    for field in ["role", "since"] {
        let property = &schemas["OwnerView"]["properties"][field];
        assert!(property.is_object(), "OwnerView lacks {field}");
        assert!(property.to_string().contains("null"), "{field}: {property}");
        let required = schemas["OwnerView"]["required"].to_string();
        assert!(!required.contains(&format!("\"{field}\"")), "{required}");
    }
    for schema in ["GrabInput", "RenewInput"] {
        let role = &schemas[schema]["properties"]["role"];
        assert!(role.is_object(), "{schema} lacks role");
        assert!(role["description"].is_string(), "{schema}: {role}");
    }
}

#[tokio::test]
async fn grabbing_an_epic_with_an_open_child_should_be_a_409_epic_not_claimable() {
    let fx = Fixture::new();
    let epic = fx
        .create(json!({"column_id": fx.column, "name": "Epic", "kind": "epic"}))
        .await;
    let finished = fx.child_of(&epic).await;
    fx.finish(&finished).await;
    fx.child_of(&epic).await;

    let refused = fx.grab(ALPHA, &epic, "builder", Some(60)).await;
    assert_refused(&refused, StatusCode::CONFLICT, "epic_not_claimable");
    assert_eq!(
        refused.body["message"],
        "an epic can be claimed once every child is done, and 1 child is still open"
    );
    let detail = fx.detail(&epic).await;
    assert!(detail["owner"].is_null(), "{detail}");
}

#[tokio::test]
async fn grabbing_an_epic_whose_children_are_done_should_be_granted() {
    let fx = Fixture::new();
    let epic = fx
        .create(json!({"column_id": fx.column, "name": "Epic", "kind": "epic"}))
        .await;
    let child = fx.child_of(&epic).await;
    fx.finish(&child).await;

    let granted = fx.grab(ALPHA, &epic, "builder", Some(60)).await;
    assert_eq!(granted.status, StatusCode::OK, "{}", granted.body);
    assert_eq!(granted.body["holder"]["name"], "builder");
}

fn board_list(fx: &Fixture) -> String {
    format!("/api/boards/{}/tasks", fx.board)
}

async fn listed(fx: &Fixture, id: &str) -> Value {
    let uri = board_list(fx);
    let read = call(&fx.app, "GET", &uri, &[("cookie", &fx.cookie)], None).await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);
    read.body["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == id)
        .expect("listed")
        .clone()
}

#[tokio::test]
async fn board_list_should_show_an_owner_grabbed() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let grab = fx.grab(ALPHA, &task, "builder", Some(60)).await;
    assert_eq!(grab.status, StatusCode::OK, "{}", grab.body);
    let item = listed(&fx, &task).await;
    assert_eq!(item["owner"]["holder"]["name"], "builder");
    assert_eq!(item["owner"]["live"], true);
    assert_eq!(item["owner"]["fence"], grab.body["fence"]);
}

#[tokio::test]
async fn the_task_views_should_carry_no_claim_field() {
    let fx = Fixture::new();
    let task = fx.task().await;
    let grab = fx.grab(ALPHA, &task, "builder", Some(60)).await;
    assert_eq!(grab.status, StatusCode::OK, "{}", grab.body);

    let item = listed(&fx, &task).await;
    assert!(item.get("claim").is_none(), "{item}");
    assert_eq!(item["owner"]["holder"]["name"], "builder");
    let detail = fx.detail(&task).await;
    assert!(detail.get("claim").is_none(), "{detail}");
    assert_eq!(detail["owner"]["holder"]["name"], "builder");
}

#[tokio::test]
async fn board_list_should_count_an_epics_children() {
    let fx = Fixture::new();
    let epic = fx
        .create(json!({"column_id": fx.column, "name": "Epic", "kind": "epic"}))
        .await;
    let finished = fx.child_of(&epic).await;
    fx.finish(&finished).await;
    fx.child_of(&epic).await;
    let plain = fx.task().await;

    let item = listed(&fx, &epic).await;
    assert_eq!(item["children_total"], 2);
    assert_eq!(item["children_done"], 1);
    assert!(item["owner"].is_null(), "{item}");
    let item = listed(&fx, &plain).await;
    assert_eq!(item["children_total"], 0);
    assert_eq!(item["children_done"], 0);
    assert!(item["owner"].is_null(), "{item}");
}
