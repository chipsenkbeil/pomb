use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{
    Reply, TEST_DOING_COLUMN, TEST_DONE_COLUMN, TEST_SHIPPED_COLUMN, TEST_TODO_COLUMN, call_bearer,
    held_disk,
};
use super::{SEARCH_BUDGET_SECS, router, run_search};
use crate::AppState;
use crate::auth::new_api_token_record;
use crate::db::support::{with_disk, with_limits};
use crate::db::{Db, GrabRequest, NewTaskPlacement};
use crate::models::{AccountId, Actor, AuthScope, BoardAccess, OwnerHolder};
use crate::search::{BoardView, Query, TimedOut};

const GOLDEN: &str = include_str!("../../.dev/golden-master-board.json");

struct Fixture {
    _dir: tempfile::TempDir,
    app: axum::Router,
    db: Db,
    admin: AccountId,
    token: String,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("search.redb");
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

    fn board(&self, name: &str, columns: &[&str], done: &str) -> (String, Vec<String>) {
        let board = self.db.create_board(&self.admin, name).expect("board");
        self.db.create_swimlane(&board, "Lane").expect("lane");
        let ids = columns
            .iter()
            .map(|column| {
                let id = self.db.create_column(&board, column, None).expect("column");
                if *column == done {
                    self.db.set_column_done(&id, true).expect("done flag");
                }
                id
            })
            .collect();
        (board, ids)
    }

    async fn send(&self, token: &str, method: &str, uri: &str, body: Option<Value>) -> Reply {
        call_bearer(&self.app, token, method, uri, body).await
    }

    async fn task(&self, body: Value) -> String {
        let reply = self
            .send(&self.token, "POST", "/api/tasks", Some(body))
            .await;
        assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
        reply.body["id"].as_str().expect("id").to_string()
    }

    async fn post(&self, uri: &str, body: Value) {
        let reply = self.send(&self.token, "POST", uri, Some(body)).await;
        assert!(reply.status.is_success(), "{uri}: {}", reply.body);
    }

    async fn search_as(&self, token: &str, query: &str) -> Reply {
        let uri = format!("/api/search?q={}", encode(query));
        self.send(token, "GET", &uri, None).await
    }

    async fn search(&self, query: &str) -> Reply {
        self.search_as(&self.token, query).await
    }

    async fn names(&self, query: &str) -> Vec<String> {
        let reply = self.search(query).await;
        assert_eq!(reply.status, StatusCode::OK, "{query}: {}", reply.body);
        names_of(&reply)
    }
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

fn names_of(reply: &Reply) -> Vec<String> {
    reply.body["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["name"].as_str().expect("name").to_string())
        .collect()
}

/// Two boards: Plans with Todo, Doing and Shipped (done), and Ops, archived, with Queue.
struct Seeded {
    fx: Fixture,
    plans: String,
    ops: String,
}

async fn seeded() -> Seeded {
    let fx = Fixture::new();
    let (plans, columns) = fx.board(
        "Plans",
        &[TEST_TODO_COLUMN, TEST_DOING_COLUMN, TEST_SHIPPED_COLUMN],
        TEST_SHIPPED_COLUMN,
    );
    let (ops, ops_columns) = fx.board("Ops", &["Queue"], "none");
    let colors = fx.db.list_colors(&plans).expect("colors");
    let red = colors
        .iter()
        .find(|color| color.value == "red")
        .expect("a red color");
    let staging = fx
        .task(json!({
            "column_id": columns[0],
            "name": "Deploy to staging",
            "description": "Ship the release candidate",
            "labels": ["backend"],
            "color_id": red.id,
        }))
        .await;
    fx.post(
        &format!("/api/tasks/{staging}/subtasks"),
        json!({"name": "Write the runbook"}),
    )
    .await;
    fx.post(
        &format!("/api/tasks/{staging}/comments"),
        json!({"body": "Needs a second review"}),
    )
    .await;
    fx.post(
        &format!("/api/tasks/{staging}/subtasks"),
        json!({"name": "Tag the build"}),
    )
    .await;
    fx.post(
        &format!("/api/tasks/{staging}/comments"),
        json!({"body": "Ship it after QA"}),
    )
    .await;
    fx.task(json!({
        "column_id": columns[1],
        "name": "Fix deploy script",
        "labels": ["bug", "backend"],
    }))
    .await;
    fx.task(json!({
        "column_id": columns[2],
        "name": "Deploy docs",
        "description": "Document the deploy",
    }))
    .await;
    fx.task(json!({"column_id": ops_columns[0], "name": "Deploy old stuff"}))
        .await;
    let archived = fx
        .send(
            &fx.token,
            "PUT",
            &format!("/api/boards/{ops}/config"),
            Some(json!({"archived": true})),
        )
        .await;
    assert_eq!(archived.status, StatusCode::OK, "{}", archived.body);
    Seeded { fx, plans, ops }
}

#[tokio::test]
async fn search_should_find_cards_by_fuzzy_words_from_the_first_letter() {
    let Seeded { fx, .. } = seeded().await;
    assert_eq!(
        fx.names("dpl").await.first().map(String::as_str),
        Some("Deploy to staging")
    );
    assert_eq!(fx.names("stg").await, ["Deploy to staging"]);
    assert_eq!(fx.names("DEPLOY").await.len(), 4);
    assert!(fx.names("ploy").await.is_empty());
    assert!(fx.names("zzz").await.is_empty());
}

#[tokio::test]
async fn search_should_report_the_board_column_field_and_ranges() {
    let Seeded { fx, plans, .. } = seeded().await;
    let reply = fx
        .search(&format!(
            "dpl in:title board:Plans column:{}",
            TEST_TODO_COLUMN
        ))
        .await;
    let item = &reply.body["items"][0];
    assert_eq!(item["board_id"], plans);
    assert_eq!(item["board_name"], "Plans");
    assert_eq!(item["column_name"], TEST_TODO_COLUMN);
    assert_eq!(item["status"], "open");
    assert_eq!(item["matched_field"], "title");
    assert_eq!(item["matched_index"], Value::Null);
    assert_eq!(
        item["ranges"],
        json!([{"start": 0, "end": 1}, {"start": 2, "end": 4}])
    );
    assert_eq!(reply.body["truncated"], false);
}

#[tokio::test]
async fn search_should_restrict_fields_with_in() {
    let Seeded { fx, .. } = seeded().await;
    assert_eq!(fx.names("in:title release").await, Vec::<String>::new());
    assert_eq!(
        fx.names("in:description release").await,
        ["Deploy to staging"]
    );
    assert_eq!(fx.names("in:title in:description deploy").await.len(), 4);
    let reply = fx.search("in:subtasks runbook").await;
    assert_eq!(names_of(&reply), ["Deploy to staging"]);
    assert_eq!(reply.body["items"][0]["matched_field"], "subtasks");
    assert_eq!(reply.body["items"][0]["matched_index"], 0);
    let reply = fx.search("in:comments review").await;
    assert_eq!(reply.body["items"][0]["matched_field"], "comments");
    assert_eq!(reply.body["items"][0]["matched_index"], 0);
    assert_eq!(
        reply.body["items"][0]["ranges"],
        json!([{"start": 15, "end": 21}])
    );
}

#[tokio::test]
async fn search_should_filter_by_board_column_label_color_and_status() {
    let Seeded { fx, plans, ops } = seeded().await;
    assert_eq!(fx.names("deploy board:ops").await, ["Deploy old stuff"]);
    assert_eq!(
        fx.names(&format!("deploy board:{ops}")).await,
        ["Deploy old stuff"]
    );
    assert_eq!(
        fx.names(&format!("board:{plans} column:doing")).await,
        ["Fix deploy script"]
    );
    assert_eq!(fx.names("deploy -board:plans").await, ["Deploy old stuff"]);
    assert_eq!(fx.names("label:bug").await, ["Fix deploy script"]);
    assert_eq!(
        fx.names("label:BACKEND label:bug").await,
        ["Fix deploy script"]
    );
    assert_eq!(
        fx.names("deploy -label:bug label:backend").await,
        ["Deploy to staging"]
    );
    assert_eq!(fx.names("color:Red").await, ["Deploy to staging"]);
    assert_eq!(fx.names("deploy is:done").await, ["Deploy docs"]);
    assert_eq!(fx.names("deploy is:archived").await, ["Deploy old stuff"]);
    assert_eq!(
        fx.names("deploy is:done is:archived").await,
        ["Deploy docs", "Deploy old stuff"]
    );
    assert_eq!(
        fx.names("deploy -is:done -is:archived").await,
        ["Deploy to staging", "Fix deploy script"]
    );
    assert_eq!(fx.names("column:\"Queue\"").await, ["Deploy old stuff"]);
}

#[tokio::test]
async fn search_should_report_the_index_of_the_matched_subtask_and_comment() {
    let Seeded { fx, .. } = seeded().await;
    let reply = fx.search("in:subtasks tag").await;
    assert_eq!(names_of(&reply), ["Deploy to staging"]);
    assert_eq!(reply.body["items"][0]["matched_field"], "subtasks");
    assert_eq!(reply.body["items"][0]["matched_index"], 1);
    assert_eq!(
        reply.body["items"][0]["ranges"],
        json!([{"start": 0, "end": 3}])
    );
    let reply = fx.search("in:comments qa").await;
    assert_eq!(reply.body["items"][0]["matched_field"], "comments");
    assert_eq!(reply.body["items"][0]["matched_index"], 1);
}

#[tokio::test]
async fn search_should_and_repeated_labels_and_or_the_other_repeated_filters() {
    let Seeded { fx, .. } = seeded().await;
    assert_eq!(
        fx.names("label:backend label:bug").await,
        ["Fix deploy script"]
    );
    assert_eq!(
        fx.names("label:backend").await,
        ["Deploy to staging", "Fix deploy script"]
    );
    assert!(fx.names("label:bug label:missing").await.is_empty());
    assert_eq!(fx.names("deploy board:plans board:ops").await.len(), 4);
    assert_eq!(
        fx.names("column:todo column:doing").await,
        ["Deploy to staging", "Fix deploy script"]
    );
    assert_eq!(
        fx.names("color:red color:blue deploy").await,
        ["Deploy to staging"]
    );
    assert_eq!(
        fx.names("deploy is:open is:done").await,
        ["Deploy to staging", "Fix deploy script", "Deploy docs"]
    );
}

#[tokio::test]
async fn search_should_drop_cards_with_a_negated_label() {
    let Seeded { fx, .. } = seeded().await;
    assert_eq!(
        fx.names("deploy -label:bug").await,
        ["Deploy to staging", "Deploy docs", "Deploy old stuff"]
    );
    assert_eq!(
        fx.names("-label:backend deploy").await,
        ["Deploy docs", "Deploy old stuff"]
    );
    assert_eq!(
        fx.names("deploy -label:backend -label:bug").await,
        ["Deploy docs", "Deploy old stuff"]
    );
    let (_, solo_columns) = fx.board("Solo", &[TEST_TODO_COLUMN], "none");
    fx.task(json!({
        "column_id": solo_columns[0],
        "name": "Deploy with a bug",
        "labels": ["bug"],
    }))
    .await;
    assert_eq!(
        fx.names("deploy -label:backend -label:bug").await,
        ["Deploy docs", "Deploy old stuff"]
    );
}

#[tokio::test]
async fn search_should_let_plain_words_match_in_different_fields() {
    let Seeded { fx, .. } = seeded().await;
    let reply = fx.search("dpl runbook").await;
    assert_eq!(names_of(&reply), ["Deploy to staging"]);
    assert_eq!(reply.body["items"][0]["matched_field"], "title");
    assert_eq!(
        names_of(&fx.search("stg review").await),
        ["Deploy to staging"]
    );
    assert!(fx.names("stg zzzz").await.is_empty());
}

#[tokio::test]
async fn search_should_match_quoted_phrases_and_exclude_words() {
    let Seeded { fx, .. } = seeded().await;
    assert_eq!(fx.names("\"DEPLOY TO\"").await, ["Deploy to staging"]);
    assert!(fx.names("\"deploy staging\"").await.is_empty());
    assert_eq!(fx.names("deploy -script in:title").await.len(), 3);
    assert_eq!(fx.names("deploy -\"to staging\" in:title").await.len(), 3);
    assert_eq!(
        fx.names("in:comments \"second review\"").await,
        ["Deploy to staging"]
    );
}

#[tokio::test]
async fn search_should_refuse_unknown_and_malformed_terms() {
    let Seeded { fx, .. } = seeded().await;
    for (query, term) in [
        ("deploy foo:bar", "foo:bar"),
        ("is:foo", "is:foo"),
        ("in:foo", "in:foo"),
        ("label:", "label:"),
        ("-in:title", "-in:title"),
        ("\"deploy", "deploy"),
        ("a\"b", "a\"b"),
    ] {
        let reply = fx.search(query).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{query}: {}",
            reply.body
        );
        assert_eq!(reply.code.as_deref(), Some("invalid_request"), "{query}");
        let message = reply.body["message"].as_str().expect("message");
        assert!(message.contains(term), "{query}: {message}");
    }
    for query in ["", "   "] {
        let reply = fx.search(query).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{query:?}");
        assert_eq!(reply.code.as_deref(), Some("invalid_request"));
    }
    for uri in [
        "/api/search",
        "/api/search?q=a&limit=0",
        "/api/search?q=a&limit=101",
        "/api/search?q=a&limit=x",
        "/api/search?q=a&q=b",
    ] {
        let reply = fx.send(&fx.token, "GET", uri, None).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{uri}: {}",
            reply.body
        );
        assert_eq!(reply.code.as_deref(), Some("invalid_request"), "{uri}");
    }
}

#[tokio::test]
async fn search_should_rank_title_first_and_open_above_done_and_archived() {
    let fx = Fixture::new();
    let (_, columns) = fx.board(
        "Plans",
        &[TEST_TODO_COLUMN, TEST_DONE_COLUMN],
        TEST_DONE_COLUMN,
    );
    let (old_board, archive_columns) = fx.board("Old", &[TEST_TODO_COLUMN], "none");
    fx.task(json!({"column_id": columns[0], "name": "Plan", "description": "the release soon"}))
        .await;
    fx.task(json!({"column_id": columns[0], "name": "Release notes"}))
        .await;
    fx.task(json!({"column_id": columns[1], "name": "Release shipped"}))
        .await;
    fx.task(json!({"column_id": archive_columns[0], "name": "Release old"}))
        .await;
    let archived = fx
        .send(
            &fx.token,
            "PUT",
            &format!("/api/boards/{old_board}/config"),
            Some(json!({"archived": true})),
        )
        .await;
    assert_eq!(archived.status, StatusCode::OK, "{}", archived.body);
    let reply = fx.search("release").await;
    assert_eq!(
        names_of(&reply),
        ["Release notes", "Plan", "Release shipped", "Release old"]
    );
    let statuses: Vec<&str> = reply.body["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["status"].as_str().expect("status"))
        .collect();
    assert_eq!(statuses, ["open", "open", "done", "archived"]);
    assert_eq!(reply.body["items"][1]["matched_field"], "description");
}

#[tokio::test]
async fn search_should_cap_results_at_the_limit_and_say_so() {
    let Seeded { fx, .. } = seeded().await;
    let reply = fx
        .send(&fx.token, "GET", "/api/search?q=deploy&limit=2", None)
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(names_of(&reply), ["Deploy to staging", "Fix deploy script"]);
    assert_eq!(reply.body["truncated"], true);
    let reply = fx
        .send(&fx.token, "GET", "/api/search?q=deploy&limit=4", None)
        .await;
    assert_eq!(reply.body["truncated"], false);
}

#[tokio::test]
async fn search_should_stop_when_the_time_budget_is_spent() {
    let Seeded { fx, .. } = seeded().await;
    let account = fx.db.account(&fx.admin);
    let terms = Query::parse("deploy").expect("a query");
    let spent = run_search(&account, &terms, 25, 0, Duration::ZERO)
        .ok()
        .expect("a page");
    assert!(spent.truncated);
    assert!(spent.items.is_empty());
    let roomy = run_search(
        &account,
        &terms,
        25,
        0,
        Duration::from_secs(SEARCH_BUDGET_SECS),
    )
    .ok()
    .expect("a page");
    assert!(!roomy.truncated);
    assert_eq!(roomy.items.len(), 4);
}

#[tokio::test]
async fn search_should_time_out_between_the_segments_of_a_card() {
    let Seeded { fx, plans, .. } = seeded().await;
    let account = fx.db.account(&fx.admin);
    let board = account
        .list_boards()
        .expect("boards")
        .into_iter()
        .find(|board| board.id == plans)
        .expect("the board");
    let snapshot = account
        .search_snapshot(&plans)
        .expect("snapshot")
        .expect("a board");
    let view = BoardView::new(
        &board,
        snapshot.columns().expect("columns"),
        snapshot.colors().expect("colors"),
        snapshot.swimlanes().expect("lanes"),
        snapshot.fields().expect("fields"),
    );
    let mut checked = 0;
    for id in snapshot.task_ids().expect("ids") {
        let task = snapshot.task(&id).expect("task").expect("a task");
        if task.subtasks.is_empty() {
            continue;
        }
        let terms = Query::parse("dpl").expect("a query");
        let spent = terms.find(&view, &task, Instant::now());
        assert_eq!(spent.err(), Some(TimedOut));
        let roomy = terms.find(&view, &task, Instant::now() + Duration::from_secs(60));
        assert!(matches!(roomy, Ok(Some(_))));
        checked += 1;
    }
    assert_eq!(checked, 1);
}

#[tokio::test]
async fn search_should_show_a_board_limited_token_only_its_boards() {
    let Seeded { fx, plans, ops } = seeded().await;
    let (mut record, raw) = new_api_token_record(&fx.admin, "limited", AuthScope::Read, None);
    record.boards = BoardAccess::Only(BTreeSet::from([plans.clone()]));
    fx.db.create_api_token(&record).expect("token");

    let reply = fx.search_as(&raw, "deploy").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(
        names_of(&reply),
        ["Deploy to staging", "Fix deploy script", "Deploy docs"]
    );
    let reply = fx.search_as(&raw, "-zzqx").await;
    assert!(
        reply.body["items"]
            .as_array()
            .expect("items")
            .iter()
            .all(|item| item["board_id"] == plans),
        "{}",
        reply.body
    );
    for query in [
        format!("board:{ops}"),
        "board:Ops".to_string(),
        "is:archived".to_string(),
    ] {
        let reply = fx.search_as(&raw, &query).await;
        assert_eq!(reply.status, StatusCode::OK, "{query}: {}", reply.body);
        assert!(names_of(&reply).is_empty(), "{query}: {}", reply.body);
    }
    assert_eq!(fx.names("deploy").await.len(), 4);
}

#[tokio::test]
async fn search_should_answer_within_the_budget_over_the_golden_board() {
    let fx = Fixture::new();
    let golden: Value = serde_json::from_str(GOLDEN).expect("golden board");
    let board = fx
        .db
        .create_board(
            &fx.admin,
            golden["board_name"].as_str().expect("board name"),
        )
        .expect("board");
    fx.db.create_swimlane(&board, "Lane").expect("lane");
    let column_names: Vec<&str> = golden["columns"]
        .as_array()
        .expect("columns")
        .iter()
        .map(|column| column["name"].as_str().expect("column name"))
        .collect();
    let last = column_names.len() - 1;
    let mut columns = Vec::new();
    for (index, name) in column_names.iter().enumerate() {
        let id = fx.db.create_column(&board, name, None).expect("column");
        if index == last {
            fx.db.set_column_done(&id, true).expect("done flag");
        }
        columns.push((*name, id));
    }
    let colors = fx.db.list_colors(&board).expect("colors");
    let tasks = golden["tasks"].as_array().expect("tasks");
    for task in tasks {
        let column = &columns
            .iter()
            .find(|(name, _)| Some(*name) == task["column"].as_str())
            .expect("a known column")
            .1;
        let color = colors
            .iter()
            .find(|color| Some(color.label.as_str()) == task["color"].as_str())
            .map(|color| color.id.clone());
        let id = fx
            .task(json!({
                "column_id": column,
                "name": task["name"],
                "description": task["description"],
                "labels": task["labels"],
                "color_id": color,
            }))
            .await;
        for subtask in task["subtasks"].as_array().into_iter().flatten() {
            fx.post(
                &format!("/api/tasks/{id}/subtasks"),
                json!({"name": subtask["name"]}),
            )
            .await;
        }
        for comment in task["comments"].as_array().into_iter().flatten() {
            fx.post(
                &format!("/api/tasks/{id}/comments"),
                json!({"body": comment}),
            )
            .await;
        }
    }

    let budget = Duration::from_secs(SEARCH_BUDGET_SECS);
    for (query, expected) in [
        ("pagination", Some("Fix pagination bug in search results")),
        (
            "in:comments idempotency",
            Some("Build payment webhook handler"),
        ),
        (
            "in:subtasks pipeline",
            Some("Set up CI/CD pipeline for staging"),
        ),
        ("is:done", None),
        ("label:bug -is:done", None),
        ("a", None),
    ] {
        let started = Instant::now();
        let reply = fx.search(query).await;
        let elapsed = started.elapsed();
        assert_eq!(reply.status, StatusCode::OK, "{query}: {}", reply.body);
        assert!(elapsed < budget, "{query} took {elapsed:?}");
        assert_eq!(reply.body["truncated"], false, "{query}");
        let names = names_of(&reply);
        if let Some(expected) = expected {
            assert!(
                names.iter().any(|name| name == expected),
                "{query}: {names:?}"
            );
        }
    }
    assert_eq!(fx.names("is:done").await.len(), 3);
}

async fn needs_human_fixture() -> (Fixture, String, String) {
    let fx = Fixture::new();
    let (alpha, alpha_columns) = fx.board("Alpha", &[TEST_TODO_COLUMN], "none");
    let (beta, beta_columns) = fx.board("Beta", &[TEST_TODO_COLUMN], "none");
    for (column, board, count) in [
        (&alpha_columns[0], "alpha", 3),
        (&beta_columns[0], "beta", 2),
    ] {
        for index in 0..count {
            fx.task(json!({
                "column_id": column,
                "name": format!("Ask {board} {index}"),
                "labels": ["needs:human"],
            }))
            .await;
        }
    }
    fx.task(json!({"column_id": alpha_columns[0], "name": "Quiet card"}))
        .await;
    (fx, alpha, beta)
}

#[tokio::test]
async fn search_should_return_needs_human_cards_from_every_board_the_token_sees() {
    let (fx, alpha, beta) = needs_human_fixture().await;
    let reply = fx.search("label:needs:human").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let items = reply.body["items"].as_array().expect("items");
    assert_eq!(items.len(), 5, "{}", reply.body);
    for (board, count) in [(&alpha, 3), (&beta, 2)] {
        let hits = items.iter().filter(|item| item["board_id"] == *board);
        assert_eq!(hits.count(), count, "{}", reply.body);
    }
    assert!(items.iter().all(|item| item["name"] != "Quiet card"));
}

#[tokio::test]
async fn search_should_leave_out_a_board_outside_the_tokens_set() {
    let (fx, alpha, beta) = needs_human_fixture().await;
    let (mut record, raw) = new_api_token_record(&fx.admin, "limited", AuthScope::Read, None);
    record.boards = BoardAccess::Only(BTreeSet::from([beta.clone()]));
    fx.db.create_api_token(&record).expect("token");
    let reply = fx.search_as(&raw, "label:needs:human").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let items = reply.body["items"].as_array().expect("items");
    assert_eq!(items.len(), 2, "{}", reply.body);
    assert!(items.iter().all(|item| item["board_id"] == beta));
    assert!(items.iter().all(|item| item["board_id"] != alpha));
}

#[tokio::test]
async fn search_should_page_past_the_limit_with_the_returned_cursor() {
    let (fx, _, _) = needs_human_fixture().await;
    let query = encode("label:needs:human");
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let mut uri = format!("/api/search?q={query}&limit=2");
        if let Some(cursor) = &cursor {
            uri.push_str(&format!("&cursor={cursor}"));
        }
        let reply = fx.send(&fx.token, "GET", &uri, None).await;
        assert_eq!(reply.status, StatusCode::OK, "{uri}: {}", reply.body);
        seen.extend(names_of(&reply));
        pages += 1;
        match reply.body["next_cursor"].as_str() {
            Some(next) => cursor = Some(next.to_string()),
            None => break,
        }
        assert!(pages < 10, "the cursor never ended");
    }
    assert_eq!(pages, 3);
    assert_eq!(seen.len(), 5);
    assert_eq!(seen.iter().collect::<BTreeSet<_>>().len(), 5, "{seen:?}");
    let all = fx.names("label:needs:human").await;
    assert_eq!(seen, all);
}

#[tokio::test]
async fn search_should_refuse_a_malformed_cursor() {
    let (fx, _, _) = needs_human_fixture().await;
    for cursor in ["abc", "-1", "1.5", "", "99999999999999999999999"] {
        let uri = format!("/api/search?q=ask&cursor={cursor}");
        let reply = fx.send(&fx.token, "GET", &uri, None).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{cursor}: {}",
            reply.body
        );
        assert_eq!(reply.code.as_deref(), Some("invalid_request"), "{cursor}");
    }
}

#[tokio::test]
async fn search_should_find_a_card_by_id_prefix() {
    let Seeded { fx, plans, .. } = seeded().await;
    let columns = fx.db.list_columns(&plans).expect("columns");
    let id = fx
        .task(json!({"column_id": columns[0].id, "name": "Zebra crossing"}))
        .await;
    for query in [
        format!("id:{}", &id[..8]),
        format!("id:{}", id[..8].to_uppercase()),
        format!("id:{}", &id[..6]),
        format!("id:{id}"),
    ] {
        assert_eq!(fx.names(&query).await, ["Zebra crossing"], "{query}");
    }
    assert!(fx.names("id:ffffffff").await.is_empty());
}

#[tokio::test]
async fn search_should_refuse_an_id_prefix_under_six_characters() {
    let Seeded { fx, .. } = seeded().await;
    let reply = fx.search("id:24350").await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    assert_eq!(reply.code.as_deref(), Some("invalid_request"));
    let message = reply.body["message"].as_str().expect("message");
    assert!(message.contains("at least 6 characters"), "{message}");
}

#[tokio::test]
async fn search_should_rank_a_bare_hex_word_that_matches_an_id_above_text() {
    let Seeded { fx, plans, .. } = seeded().await;
    let columns = fx.db.list_columns(&plans).expect("columns");
    let target = fx
        .task(json!({"column_id": columns[2].id, "name": "Quiet card"}))
        .await;
    let word = target[..8].to_string();
    fx.task(json!({"column_id": columns[0].id, "name": format!("Notes {word}")}))
        .await;
    assert_eq!(
        fx.names(&word).await,
        ["Quiet card", &format!("Notes {word}")]
    );
    assert_eq!(fx.names(&format!("{word} is:open")).await.len(), 1);
}

#[tokio::test]
async fn bare_id_word_should_find_its_card_when_the_deadline_has_passed() {
    let Seeded { fx, plans, .. } = seeded().await;
    let columns = fx.db.list_columns(&plans).expect("columns");
    let id = fx
        .task(json!({"column_id": columns[2].id, "name": "Quiet card"}))
        .await;
    let account = fx.db.account(&fx.admin);
    let terms = Query::parse(&id[..8]).expect("a query");
    let page = run_search(&account, &terms, 25, 0, Duration::ZERO)
        .ok()
        .expect("a page");
    assert!(page.truncated);
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].task_id, id);
}

#[tokio::test]
async fn id_filter_should_find_its_card_on_a_later_board_when_the_deadline_has_passed() {
    let Seeded { fx, plans, ops } = seeded().await;

    // Put many cards on the first board and the target on the later one
    let plan_columns = fx.db.list_columns(&plans).expect("columns");
    let ops_columns = fx.db.list_columns(&ops).expect("columns");
    for count in 0..20 {
        fx.task(json!({"column_id": plan_columns[0].id, "name": format!("Filler {count}")}))
            .await;
    }
    let id = fx
        .task(json!({"column_id": ops_columns[0].id, "name": "Quiet card"}))
        .await;

    // Search with the budget already spent
    let account = fx.db.account(&fx.admin);
    for query in [
        format!("id:{}", &id[..8]),
        format!("board:Ops id:{}", &id[..8]),
        format!("board:Ops id:{} Quiet", &id[..8]),
    ] {
        let terms = Query::parse(&query).expect("a query");
        let page = run_search(&account, &terms, 25, 0, Duration::ZERO)
            .ok()
            .expect("a page");
        let found: Vec<&str> = page.items.iter().map(|hit| hit.task_id.as_str()).collect();
        assert_eq!(found, [id.as_str()], "{query}");
        assert!(!page.truncated, "{query}");
    }
}

#[tokio::test]
async fn id_filter_should_keep_every_other_filter_when_the_deadline_has_passed() {
    let Seeded { fx, plans, .. } = seeded().await;

    // Make an open card on Plans that each query below excludes
    let columns = fx.db.list_columns(&plans).expect("columns");
    let id = fx
        .task(json!({"column_id": columns[0].id, "name": "Quiet card"}))
        .await;

    // Search with the budget already spent
    let account = fx.db.account(&fx.admin);
    for query in [
        format!("id:{} is:done", &id[..8]),
        format!("id:{} board:Ops", &id[..8]),
        format!("id:{} -board:Plans", &id[..8]),
        format!("id:{} Loud", &id[..8]),
    ] {
        let terms = Query::parse(&query).expect("a query");
        let page = run_search(&account, &terms, 25, 0, Duration::ZERO)
            .ok()
            .expect("a page");
        assert!(page.items.is_empty(), "{query}");
        assert!(!page.truncated, "{query}");
    }
}

#[tokio::test]
async fn bare_id_word_should_rank_its_card_first_among_text_matches() {
    let Seeded { fx, plans, ops } = seeded().await;
    let plan_columns = fx.db.list_columns(&plans).expect("columns");
    let ops_columns = fx.db.list_columns(&ops).expect("columns");
    let id = fx
        .task(json!({"column_id": ops_columns[0].id, "name": "Quiet card"}))
        .await;
    let word = id[..8].to_string();
    fx.task(json!({"column_id": plan_columns[0].id, "name": format!("Notes {word}")}))
        .await;
    let account = fx.db.account(&fx.admin);
    let terms = Query::parse(&word).expect("a query");
    let page = run_search(
        &account,
        &terms,
        25,
        0,
        Duration::from_secs(SEARCH_BUDGET_SECS),
    )
    .ok()
    .expect("a page");
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.items[0].task_id, id);
    assert!(!page.truncated);
}

#[tokio::test]
async fn search_should_skip_the_id_match_under_in() {
    let Seeded { fx, plans, .. } = seeded().await;
    let columns = fx.db.list_columns(&plans).expect("columns");
    let target = fx
        .task(json!({"column_id": columns[2].id, "name": "Quiet card"}))
        .await;
    let word = target[..8].to_string();
    fx.task(json!({"column_id": columns[0].id, "name": format!("Notes {word}")}))
        .await;
    assert_eq!(
        fx.names(&format!("{word} in:title")).await,
        [format!("Notes {word}")]
    );
    assert_eq!(
        fx.names(&format!("id:{word} in:title")).await,
        ["Quiet card"]
    );
    assert_eq!(
        fx.names(&format!("id:{word} in:description")).await,
        ["Quiet card"]
    );
}

async fn archive_lanes(fx: &Fixture, plans: &str) -> (String, String) {
    let columns = fx.db.list_columns(plans).expect("columns");
    let mut lanes = Vec::new();
    for (name, card) in [("Old work", "Deploy retired"), ("Frozen", "Deploy frozen")] {
        let lane = fx.db.create_swimlane(plans, name).expect("lane");
        fx.task(json!({"column_id": columns[0].id, "swimlane_id": lane, "name": card}))
            .await;
        let reply = fx
            .send(
                &fx.token,
                "PATCH",
                &format!("/api/swimlanes/{lane}"),
                Some(json!({"archived": true})),
            )
            .await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        lanes.push(lane);
    }
    (lanes.remove(0), lanes.remove(0))
}

#[tokio::test]
async fn search_should_leave_out_cards_in_archived_lanes_by_default() {
    let Seeded { fx, plans, .. } = seeded().await;
    archive_lanes(&fx, &plans).await;
    let found = fx.names("deploy").await;
    assert_eq!(found.len(), 4, "{found:?}");
    assert!(!found.contains(&"Deploy retired".to_string()), "{found:?}");
    assert!(!found.contains(&"Deploy frozen".to_string()), "{found:?}");
    assert!(fx.names("retired").await.is_empty());
}

#[tokio::test]
async fn search_should_find_only_cards_in_archived_lanes_with_lane_archived() {
    let Seeded { fx, plans, .. } = seeded().await;
    archive_lanes(&fx, &plans).await;
    let mut found = fx.names("lane:archived").await;
    found.sort();
    assert_eq!(found, ["Deploy frozen", "Deploy retired"]);
    assert_eq!(fx.names("lane:archived retired").await, ["Deploy retired"]);
}

#[tokio::test]
async fn search_should_filter_by_lane_name_quoted_or_not_archived_or_not() {
    let Seeded { fx, plans, .. } = seeded().await;
    let (old, _) = archive_lanes(&fx, &plans).await;
    assert_eq!(fx.names("lane:\"Old work\"").await, ["Deploy retired"]);
    assert_eq!(fx.names("lane:Frozen").await, ["Deploy frozen"]);
    assert_eq!(fx.names(&format!("lane:{old}")).await, ["Deploy retired"]);
    let main = fx.names("lane:lane board:plans deploy").await;
    assert!(main.contains(&"Deploy to staging".to_string()), "{main:?}");
    assert!(!main.contains(&"Deploy retired".to_string()), "{main:?}");
}

/// Returns the id of the staging card and the ids of its two comments.
async fn staging_comment_ids(fx: &Fixture) -> (String, Vec<String>) {
    let found = fx.search("stg").await;
    let task = found.body["items"][0]["task_id"]
        .as_str()
        .expect("a task id")
        .to_string();
    let detail = fx
        .send(
            &fx.token,
            "GET",
            &format!("/api/tasks/{task}/comments"),
            None,
        )
        .await;
    assert_eq!(detail.status, StatusCode::OK, "{}", detail.body);
    let comments = detail
        .body
        .as_array()
        .expect("comments")
        .iter()
        .map(|comment| comment["id"].as_str().expect("id").to_string())
        .collect();
    (task, comments)
}

#[tokio::test]
async fn search_should_find_a_card_by_a_comment_id_prefix() {
    let Seeded { fx, plans, .. } = seeded().await;
    let (task, comments) = staging_comment_ids(&fx).await;
    let word = comments[1][..8].to_string();
    let columns = fx.db.list_columns(&plans).expect("columns");
    fx.task(json!({"column_id": columns[0].id, "name": format!("Notes {word}")}))
        .await;
    let reply = fx.search(&word).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(
        names_of(&reply),
        ["Deploy to staging", &format!("Notes {word}")]
    );
    let first = &reply.body["items"][0];
    assert_eq!(first["task_id"], task);
    assert_eq!(first["matched_field"], "comments");
    assert_eq!(first["matched_index"], 1);
    assert_eq!(first["ranges"], json!([]));
    let upper = fx.names(&word.to_uppercase()).await;
    assert_eq!(upper.first().map(String::as_str), Some("Deploy to staging"));
}

#[tokio::test]
async fn search_should_return_no_fuzzy_hits_for_an_unmatched_hex_id() {
    let Seeded { fx, plans, .. } = seeded().await;
    let columns = fx.db.list_columns(&plans).expect("columns");
    fx.task(json!({"column_id": columns[0].id, "name": "Notes deadbeef"}))
        .await;
    assert!(fx.names("deadbeef").await.is_empty());
    assert!(fx.names("deadbeef deploy").await.is_empty());
    assert_eq!(fx.names("in:title deadbeef").await, ["Notes deadbeef"]);
    assert_eq!(fx.names("notes").await, ["Notes deadbeef"]);
}

fn set_comment_ids(fx: &Fixture, task: &str, ids: &[&str]) {
    fx.db
        .apply_task_change(task, Actor::SYSTEM, |row| {
            for (comment, id) in row.comments.iter_mut().zip(ids) {
                comment.id = (*id).to_string();
            }
            ((), true)
        })
        .expect("comment ids")
        .expect("a task");
}

#[tokio::test]
async fn search_should_combine_a_comment_id_word_with_other_words() {
    let Seeded { fx, .. } = seeded().await;
    let (_, comments) = staging_comment_ids(&fx).await;
    let word = &comments[1][..8];
    assert_eq!(
        fx.names(&format!("{word} review")).await,
        ["Deploy to staging"]
    );
    assert!(fx.names(&format!("{word} zzz")).await.is_empty());
    assert!(fx.names(&format!("in:comments {word}")).await.is_empty());
    assert_eq!(fx.names(&format!("-{word} deploy")).await.len(), 4);
}

#[tokio::test]
async fn search_should_stop_a_comment_id_search_when_the_time_budget_is_spent() {
    let Seeded { fx, .. } = seeded().await;
    let (_, comments) = staging_comment_ids(&fx).await;
    let account = fx.db.account(&fx.admin);
    let terms = Query::parse(&comments[1][..8]).expect("a query");
    let spent = run_search(&account, &terms, 25, 0, Duration::ZERO)
        .ok()
        .expect("a page");
    assert!(spent.truncated);
    assert!(spent.items.is_empty());
}

#[tokio::test]
async fn search_should_not_find_a_comment_id_on_a_board_outside_the_token() {
    let Seeded { fx, ops, .. } = seeded().await;
    let (_, comments) = staging_comment_ids(&fx).await;
    let (mut record, raw) = new_api_token_record(&fx.admin, "limited", AuthScope::Read, None);
    record.boards = BoardAccess::Only(BTreeSet::from([ops]));
    fx.db.create_api_token(&record).expect("token");
    let word = &comments[1][..8];
    let reply = fx.search_as(&raw, word).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert!(names_of(&reply).is_empty());
    let link = fx.send(&raw, "GET", &format!("/t/{word}"), None).await;
    assert_eq!(link.status, StatusCode::FORBIDDEN, "{}", link.body);
    assert_eq!(link.location, None);
}

#[tokio::test]
async fn task_link_should_refuse_an_ambiguous_or_short_comment_prefix() {
    let Seeded { fx, plans, .. } = seeded().await;
    let (task, _) = staging_comment_ids(&fx).await;
    let first = "aaaaaaaa-0000-4000-8000-000000000001";
    let second = "aaaaaaaa-0000-4000-8000-000000000002";
    set_comment_ids(&fx, &task, &[first, second]);
    for given in ["aaaaaaaa", "aaaaa"] {
        let reply = fx
            .send(&fx.token, "GET", &format!("/t/{given}"), None)
            .await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{given}");
        assert_eq!(reply.location, None, "{given}");
    }
    let exact = fx
        .send(&fx.token, "GET", &format!("/t/{second}"), None)
        .await;
    assert_eq!(
        exact.location,
        Some(format!("/b/{plans}#task-{task}/comment-{second}"))
    );
}

#[tokio::test]
async fn task_link_should_prefer_a_card_id_over_a_comment_id() {
    let Seeded { fx, plans, .. } = seeded().await;
    let (task, _) = staging_comment_ids(&fx).await;
    let columns = fx.db.list_columns(&plans).expect("columns");
    let card = "dd000000-0000-4000-8000-000000000001";
    let mut row = Db::new_task_row(&columns[0].id, None, "Collider", 1, None);
    row.id = card.to_string();
    fx.db
        .insert_task(row, NewTaskPlacement::Bottom)
        .expect("task");
    set_comment_ids(&fx, &task, &["dd000000-aaaa-4000-8000-000000000002"]);
    let reply = fx.send(&fx.token, "GET", "/t/dd000000", None).await;
    assert_eq!(reply.location, Some(format!("/b/{plans}#task-{card}")));
}

#[tokio::test]
async fn task_link_should_open_the_card_of_a_comment_id() {
    let Seeded { fx, plans, .. } = seeded().await;
    let (task, comments) = staging_comment_ids(&fx).await;
    let wanted = format!("/b/{plans}#task-{task}/comment-{}", comments[1]);
    for given in [&comments[1][..8], comments[1].as_str()] {
        let reply = fx
            .send(&fx.token, "GET", &format!("/t/{given}"), None)
            .await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{given}");
        assert_eq!(reply.location.as_deref(), Some(wanted.as_str()), "{given}");
    }
    let card = fx
        .send(&fx.token, "GET", &format!("/t/{}", &task[..8]), None)
        .await;
    assert_eq!(card.location, Some(format!("/b/{plans}#task-{task}")));

    let stranger = fx.db.create_user("stranger").expect("stranger");
    let (record, raw) = new_api_token_record(&stranger, "stranger", AuthScope::Admin, None);
    fx.db.create_api_token(&record).expect("token");
    let hidden = fx
        .send(&raw, "GET", &format!("/t/{}", &comments[1][..8]), None)
        .await;
    assert_eq!(hidden.status, StatusCode::NOT_FOUND, "{}", hidden.body);
    assert_eq!(hidden.location, None);
}

async fn sorted_names(fx: &Fixture, query: &str) -> Vec<String> {
    let mut names = fx.names(query).await;
    names.sort();
    names
}

async fn refused(fx: &Fixture, query: &str) -> String {
    let reply = fx.search(query).await;
    assert_eq!(
        reply.status,
        StatusCode::BAD_REQUEST,
        "{query}: {}",
        reply.body
    );
    assert_eq!(reply.code.as_deref(), Some("invalid_request"), "{query}");
    reply.body["message"].as_str().expect("message").to_string()
}

#[tokio::test]
async fn search_should_match_a_quoted_phrase_on_word_boundaries() {
    let Seeded { fx, .. } = seeded().await;
    assert_eq!(fx.names("\"to staging\"").await, ["Deploy to staging"]);
    assert!(fx.names("\"stag\"").await.is_empty());
    assert!(fx.names("\"ploy to\"").await.is_empty());
    assert!(fx.names("\"deplo\"").await.is_empty());
    assert_eq!(fx.names("\"staging\"").await, ["Deploy to staging"]);
    assert_eq!(fx.names("deploy -\"staging\" in:title").await.len(), 3);
}

#[tokio::test]
async fn search_should_find_cards_by_a_custom_field_with_or_without_the_prefix() {
    let fx = Fixture::new();
    let (plans, columns) = fx.board("Plans", &[TEST_TODO_COLUMN], "none");
    let (_, other_columns) = fx.board("Other", &[TEST_TODO_COLUMN], "none");
    for body in [
        json!({"key": "agentctl.turn", "label": "Turn", "kind": "select", "options": ["owner", "reviewer"]}),
        json!({"key": "env", "label": "Env", "kind": "text"}),
        json!({"key": "runs", "label": "Runs", "kind": "number"}),
        json!({"key": "size", "label": "Size", "kind": "number"}),
        json!({"key": "flag", "label": "Flag", "kind": "bool"}),
        json!({"key": "areas", "label": "Areas", "kind": "multiselect", "options": ["ui", "api", "db"]}),
        json!({"key": "grid", "label": "Grid", "kind": "table", "columns": [
            {"key": "step", "label": "Step", "kind": "text"},
            {"key": "count", "label": "Count", "kind": "number"}]}),
    ] {
        fx.post(&format!("/api/boards/{plans}/fields"), body).await;
    }
    fx.task(json!({"column_id": columns[0], "name": "Alpha", "fields": {
        "agentctl.turn": "owner", "env": "production eu", "runs": 4, "size": 9, "flag": true,
        "areas": ["ui", "api"], "grid": [{"step": "Install", "count": 42}]}}))
        .await;
    fx.task(json!({"column_id": columns[0], "name": "Beta", "fields": {
        "agentctl.turn": "reviewer", "env": "prod", "runs": 7, "flag": false,
        "areas": ["db"], "grid": [{"step": "Test", "count": 7}]}}))
        .await;
    fx.task(json!({"column_id": columns[0], "name": "Gamma"}))
        .await;
    fx.task(json!({"column_id": other_columns[0], "name": "Delta"}))
        .await;

    for query in [
        "$agentctl.turn:owner",
        "agentctl.turn:owner",
        "agentctl.turn:\"Owner\"",
    ] {
        assert_eq!(sorted_names(&fx, query).await, ["Alpha"], "{query}");
    }
    assert_eq!(sorted_names(&fx, "$agentctl.turn:reviewer").await, ["Beta"]);
    assert_eq!(
        sorted_names(&fx, "-$agentctl.turn:owner board:Plans").await,
        ["Beta", "Gamma"]
    );
    assert_eq!(sorted_names(&fx, "$env:prod").await, ["Alpha", "Beta"]);
    assert_eq!(sorted_names(&fx, "$env:\"prod\"").await, ["Beta"]);
    assert_eq!(sorted_names(&fx, "$runs:4").await, ["Alpha"]);
    assert_eq!(sorted_names(&fx, "$runs:>3").await, ["Alpha", "Beta"]);
    assert_eq!(sorted_names(&fx, "runs:5..*").await, ["Beta"]);
    assert_eq!(sorted_names(&fx, "$areas:ui").await, ["Alpha"]);
    assert_eq!(sorted_names(&fx, "$areas:\"API\"").await, ["Alpha"]);
    assert_eq!(sorted_names(&fx, "areas:db").await, ["Beta"]);
    assert!(sorted_names(&fx, "$areas:ap").await.is_empty());
    assert_eq!(sorted_names(&fx, "$grid:install").await, ["Alpha"]);
    assert_eq!(sorted_names(&fx, "$grid:\"42\"").await, ["Alpha"]);
    assert_eq!(sorted_names(&fx, "grid:7").await, ["Beta"]);
    assert!(sorted_names(&fx, "$grid:\"inst\"").await.is_empty());
    assert_eq!(sorted_names(&fx, "$flag:true").await, ["Alpha"]);
    assert_eq!(sorted_names(&fx, "$flag:false").await, ["Beta"]);
    assert_eq!(
        sorted_names(&fx, "-$flag:true board:Plans").await,
        ["Beta", "Gamma"]
    );
    assert_eq!(sorted_names(&fx, "no:$env board:Plans").await, ["Gamma"]);
    assert_eq!(sorted_names(&fx, "no:env board:Plans").await, ["Gamma"]);
    assert_eq!(sorted_names(&fx, "-no:$env").await, ["Alpha", "Beta"]);
    assert_eq!(
        sorted_names(&fx, "$env:prod board:Other").await,
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn search_should_give_a_custom_key_that_names_a_built_in_to_the_built_in() {
    let fx = Fixture::new();
    let (plans, columns) = fx.board("Plans", &[TEST_TODO_COLUMN], "none");
    fx.post(
        &format!("/api/boards/{plans}/fields"),
        json!({"key": "size", "label": "Size", "kind": "number"}),
    )
    .await;
    fx.task(
        json!({"column_id": columns[0], "name": "Custom nine", "size": 1, "fields": {"size": 9}}),
    )
    .await;
    fx.task(json!({"column_id": columns[0], "name": "Built-in three", "size": 3}))
        .await;
    assert_eq!(
        sorted_names(&fx, "board:Plans size:3").await,
        ["Built-in three"]
    );
    assert_eq!(
        sorted_names(&fx, "board:Plans size:9").await,
        Vec::<String>::new()
    );
    assert_eq!(sorted_names(&fx, "$size:9").await, ["Custom nine"]);
}

#[tokio::test]
async fn search_should_refuse_a_custom_term_no_field_or_kind_accepts() {
    let fx = Fixture::new();
    let (plans, _) = fx.board("Plans", &[TEST_TODO_COLUMN], "none");
    for body in [
        json!({"key": "runs", "label": "Runs", "kind": "number"}),
        json!({"key": "flag", "label": "Flag", "kind": "bool"}),
    ] {
        fx.post(&format!("/api/boards/{plans}/fields"), body).await;
    }
    assert!(
        refused(&fx, "$nope:x")
            .await
            .contains("$nope:x names no custom field")
    );
    assert!(
        refused(&fx, "no:$nope")
            .await
            .contains("names no custom field")
    );
    assert!(refused(&fx, "nope:x").await.contains("unknown term nope:x"));
    assert!(
        refused(&fx, "$runs:many")
            .await
            .contains("$runs:many is not a number")
    );
    assert!(
        refused(&fx, "$flag:maybe")
            .await
            .contains("is not a bool: use true or false")
    );
    assert!(refused(&fx, "$:x").await.contains("has no key"));
    assert!(refused(&fx, "no:$").await.contains("has no key"));
    assert!(refused(&fx, "no:Bad-Key").await.contains("names nothing"));
}

#[tokio::test]
async fn search_should_find_cards_by_every_built_in_qualifier() {
    let fx = Fixture::new();

    // Seed four cards that differ in every stored part a qualifier reads
    let (plans, columns) = fx.board(
        "Plans",
        &[TEST_TODO_COLUMN, TEST_DONE_COLUMN],
        TEST_DONE_COLUMN,
    );
    let small = fx
        .task(json!({
            "column_id": columns[0], "name": "Small job", "size": 2, "estimate_hours": 1.5,
            "points": 3, "due_at": "2026-12-30T10:00:00Z", "description": "Quiet task"}))
        .await;
    let big = fx
        .task(json!({
            "column_id": columns[0], "name": "Big job", "size": 4,
            "due_at": "2027-02-01T00:00:00Z"}))
        .await;
    let plain = fx
        .task(json!({"column_id": columns[0], "name": "Plain", "size": 1}))
        .await;
    fx.send(
        &fx.token,
        "PUT",
        &format!("/api/boards/{plans}/config"),
        Some(json!({"numbering": {"name": "Product", "prefix": "PS", "start": 1}})),
    )
    .await;
    let umbrella = fx
        .task(json!({"kind": "epic", "board_id": plans, "name": "Umbrella", "size": 1}))
        .await;

    // Give them subtasks, a comment, an attachment, owners, links and a finished card
    fx.post(
        &format!("/api/tasks/{small}/attachments/link"),
        json!({"name": "spec.pdf", "url": "https://example.com/spec"}),
    )
    .await;
    fx.post(
        &format!("/api/tasks/{big}/move"),
        json!({"column_id": columns[1], "position": 0}),
    )
    .await;
    let holder = GrabRequest {
        holder: OwnerHolder::Human {
            id: fx.admin.as_str().to_string(),
        },
        ttl_seconds: None,
        take_over: false,
        role: None,
    };
    fx.db
        .grab_owner(&plain, &holder, Actor::SYSTEM)
        .expect("grab");
    fx.post(
        &format!("/api/tasks/{plain}/links"),
        json!({"kind": "parent", "target_id": umbrella}),
    )
    .await;
    fx.post(
        &format!("/api/tasks/{small}/subtasks"),
        json!({"name": "Write the runbook"}),
    )
    .await;
    fx.post(
        &format!("/api/tasks/{small}/comments"),
        json!({"body": "Needs a second review"}),
    )
    .await;
    fx.post(
        &format!("/api/tasks/{big}/owner"),
        json!({"name": "claude-9"}),
    )
    .await;
    fx.post(
        &format!("/api/tasks/{plain}/links"),
        json!({"kind": "blocked_by", "target_id": small}),
    )
    .await;
    let colors = fx.db.list_colors(&plans).expect("colors");
    let red = colors
        .iter()
        .find(|color| color.value == "red")
        .expect("a red color");
    let reply = fx
        .send(
            &fx.token,
            "PATCH",
            &format!("/api/tasks/{big}"),
            Some(json!({"labels": ["ops"], "size": 4, "color_id": red.id})),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);

    // Search each qualifier on its own and compare the cards found
    let cases: [(&str, &[&str]); 62] = [
        ("no:size", &[]),
        ("no:estimate", &["Big job", "Plain", "Umbrella"]),
        ("no:points", &["Big job", "Plain", "Umbrella"]),
        ("no:label", &["Plain", "Small job", "Umbrella"]),
        ("-no:label", &["Big job"]),
        ("no:color", &["Plain", "Small job", "Umbrella"]),
        ("-no:color", &["Big job"]),
        ("size:2", &["Small job"]),
        ("size:3..4", &["Big job"]),
        ("size:>3", &["Big job"]),
        ("estimate:<2", &["Small job"]),
        ("points:3", &["Small job"]),
        ("due:2026-12-30", &["Small job"]),
        ("due:2026-12-31", &[]),
        ("due:<2027-01-01", &["Small job"]),
        ("due:2026-12-01..2027-12-31", &["Big job", "Small job"]),
        ("due:2027-01-01..*", &["Big job"]),
        ("no:due", &["Plain", "Umbrella"]),
        ("-no:due", &["Big job", "Small job"]),
        (
            "created:>=2020-01-01",
            &["Big job", "Plain", "Small job", "Umbrella"],
        ),
        ("created:<2020-01-01", &[]),
        ("title:big", &["Big job"]),
        ("title:\"big job\"", &["Big job"]),
        ("title:\"big\"", &[]),
        ("description:quiet", &["Small job"]),
        ("description:\"quiet task\"", &["Small job"]),
        ("description:\"quiet\"", &[]),
        ("no:description", &["Big job", "Plain", "Umbrella"]),
        ("subtask:runbook", &["Small job"]),
        ("subtask:\"write the runbook\"", &["Small job"]),
        ("subtask:\"write\"", &[]),
        ("comment:\"needs a second review\"", &["Small job"]),
        ("comment:\"needs\"", &[]),
        ("no:comment", &["Big job", "Plain", "Umbrella"]),
        ("-no:author", &["Small job"]),
        ("assignee:claude-9", &["Big job"]),
        ("assignee:\"CLAUDE-9\"", &["Big job"]),
        ("assignee:admin", &["Plain"]),
        ("no:assignee", &["Small job", "Umbrella"]),
        ("author:api-token", &["Small job"]),
        ("author:\"API-TOKEN\"", &["Small job"]),
        ("author:api", &[]),
        ("attachment:spec.pdf", &["Small job"]),
        ("attachment:spec", &[]),
        ("no:attachment", &["Big job", "Plain", "Umbrella"]),
        ("number:ps-1", &["Umbrella"]),
        ("no:number", &["Big job", "Plain", "Small job"]),
        ("completed:>=2020-01-01", &["Big job"]),
        ("no:completed", &["Plain", "Small job", "Umbrella"]),
        (
            "moved:>=2020-01-01",
            &["Big job", "Plain", "Small job", "Umbrella"],
        ),
        (
            "updated:>=2020-01-01",
            &["Big job", "Plain", "Small job", "Umbrella"],
        ),
        ("moved:<2020-01-01", &[]),
        ("updated:<2020-01-01", &[]),
        ("kind:epic", &["Umbrella"]),
        ("kind:task", &["Big job", "Plain", "Small job"]),
        ("link:blocked_by", &["Plain"]),
        ("link:blocks", &["Small job"]),
        ("link:parent", &["Plain"]),
        ("link:child", &["Umbrella"]),
        ("no:link", &["Big job"]),
        ("-no:link", &["Plain", "Small job", "Umbrella"]),
        ("size:2 due:2026-12-30 title:small", &["Small job"]),
    ];
    for (query, expected) in cases {
        let scoped = format!("board:Plans {query}");
        assert_eq!(sorted_names(&fx, &scoped).await, expected, "{query}");
    }
    assert_eq!(
        sorted_names(&fx, &format!("link:{}", &small[..8])).await,
        ["Plain"]
    );
    assert_eq!(
        sorted_names(&fx, &format!("link:{}", &plain[..8])).await,
        ["Small job", "Umbrella"]
    );

    // Refuse the forms no qualifier accepts
    assert!(refused(&fx, "due:soon").await.contains("YYYY-MM-DD"));
    assert!(
        refused(&fx, "size:5..2")
            .await
            .contains("ends before it starts")
    );
    assert!(refused(&fx, "size:many").await.contains("2..5"));
    assert!(
        refused(&fx, "title:<x")
            .await
            .contains("does not take a range")
    );
    assert!(
        refused(&fx, "kind:story")
            .await
            .contains("use task or epic")
    );
}
