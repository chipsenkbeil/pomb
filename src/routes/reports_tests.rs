use axum::http::StatusCode;
use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::America::{Chicago, Sao_Paulo};
use serde::Deserialize;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::reports::{LocalCalendar, ReportName, ReportParams, ReportQuery, ReportRows, build};
use super::router;
use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{TEST_TODO_COLUMN, held_disk};
use crate::auth::new_api_token_record;
use crate::db::Db;
use crate::models::{AccountId, AuthScope, ColorRow, ColumnRow, TaskRow, UserRow};
use crate::{AppState, BODY_LIMIT_BYTES};

const GOLDEN: &str = include_str!("../../tests/golden/reports/golden.json");

#[derive(Deserialize)]
struct Golden {
    fixture: Value,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    report: String,
    now: String,
    query: Value,
    expected: Wire,
}

#[derive(Debug, PartialEq, Deserialize)]
struct Wire {
    columns: Vec<WireColumn>,
    rows: Vec<WireRow>,
    matched: usize,
    total: f64,
    group: String,
}

#[derive(Debug, PartialEq, Deserialize)]
struct WireColumn {
    id: String,
    name: String,
}

#[derive(Debug, PartialEq, Deserialize)]
struct WireRow {
    label: String,
    value: Option<String>,
    sums: Vec<f64>,
}

fn rows_of(fixture: &Value) -> ReportRows {
    let list = |name: &str| fixture[name].as_array().expect("array").clone();
    let columns = list("columns")
        .iter()
        .enumerate()
        .map(|(position, column)| {
            serde_json::from_value::<ColumnRow>(json!({
                "id": column["id"], "board_id": "board", "name": column["name"],
                "position": position, "wip_limit": null, "is_done": false,
            }))
            .expect("column")
        })
        .collect();
    let colors = list("colors")
        .iter()
        .enumerate()
        .map(|(order, color)| {
            serde_json::from_value::<ColorRow>(json!({
                "id": color["id"], "board_id": "board", "value": color["value"],
                "label": color["label"], "description": "",
                "background_hex": color["background_hex"], "border_hex": "", "light_hex": "",
                "enabled": true, "is_default": false, "sort_order": order,
            }))
            .expect("color")
        })
        .collect();
    let users = list("users")
        .iter()
        .map(|user| {
            serde_json::from_value::<UserRow>(json!({
                "id": user["id"], "username": user["username"], "role": "member",
                "status": "active", "created_at": 0,
            }))
            .expect("user")
        })
        .collect();
    let tasks = list("tasks")
        .iter()
        .map(|task| {
            let mut row = json!({
                "swimlane_id": null, "name": task["id"], "description": "", "size": 0,
                "position": 0.0, "created_at": "2026-01-01T00:00:00Z", "total_minutes": 0,
            });
            for (key, value) in task.as_object().expect("task") {
                row[key] = value.clone();
            }
            serde_json::from_value::<TaskRow>(row).expect("task")
        })
        .collect();
    ReportRows {
        columns,
        colors,
        users,
        tasks,
    }
}

fn replay(report: &str) -> usize {
    let golden: Golden = serde_json::from_str(GOLDEN).expect("golden");
    let rows = rows_of(&golden.fixture);
    let name = ReportName::parse(report).expect("report name");
    let mut replayed = 0;
    for case in golden.cases.iter().filter(|case| case.report == report) {
        let mut query = case.query.clone();
        query["tz"] = json!("America/Chicago");
        let params: ReportParams = serde_json::from_value(query).expect("params");
        let now = DateTime::parse_from_rfc3339(&case.now)
            .expect("now")
            .to_utc();
        let query = ReportQuery::new(params, now).expect("query");
        let wire = serde_json::to_value(build(name, &rows, &query)).expect("serialize");
        assert_eq!(
            serde_json::from_value::<Wire>(wire).expect("wire"),
            case.expected,
            "{} {}",
            case.now,
            case.query
        );
        replayed += 1;
    }
    replayed
}

#[test]
fn task_count_report_should_match_the_js_golden() {
    assert_eq!(replay("task-count"), 32);
}

#[test]
fn time_estimate_report_should_match_the_js_golden() {
    assert_eq!(replay("time-estimate"), 19);
}

fn params(value: Value) -> Result<ReportQuery, String> {
    let params: ReportParams = serde_json::from_value(value).expect("params");
    ReportQuery::new(params, Utc::now()).map_err(|error| error.to_string())
}

#[test]
fn report_query_should_refuse_an_unknown_zone() {
    let error = params(json!({"tz": "Mars/Olympus"})).expect_err("zone");
    assert_eq!(error, "tz must be an IANA time zone, not Mars/Olympus");
    assert!(params(json!({"tz": "America/Chicago"})).is_ok());
    assert!(params(json!({})).is_ok());
}

#[test]
fn report_query_should_refuse_an_unknown_report_name() {
    assert!(ReportName::parse("burndown").is_none());
    assert!(ReportName::parse("task-count").is_some());
}

#[test]
fn report_query_should_refuse_a_bad_group_or_period() {
    for bad in [
        json!({"group": "size"}),
        json!({"period": "soon"}),
        json!({"period": "0"}),
        json!({"period": "custom"}),
        json!({"period": "custom", "from": "2026-11-02", "to": "2026-11-01"}),
        json!({"period": "custom", "from": "2026-1-2", "to": "2026-11-01"}),
    ] {
        assert!(params(bad.clone()).is_err(), "{bad}");
    }
}

#[test]
fn report_build_should_keep_an_inherited_property_name_as_a_label() {
    let mut rows = rows_of(&json!({
        "columns": [{"id": "todo", "name": "To do"}],
        "colors": [],
        "users": [],
        "tasks": [
            {"id": "a", "column_id": "todo", "color_id": null, "labels": ["constructor"],
             "member_ids": [], "responsible": null, "estimate_hours": null,
             "completed_at": null},
        ],
    }));
    let query = params(json!({"tz": "America/Chicago", "group": "label"})).expect("query");
    let breakdown = build(ReportName::TaskCount, &rows, &query);
    let seen = serde_json::to_value(&breakdown).expect("json");
    assert_eq!(
        seen["rows"],
        json!([{"label": "constructor", "value": null, "sums": [1.0]}])
    );
    rows.tasks.clear();
    let empty = serde_json::to_value(build(ReportName::TaskCount, &rows, &query)).expect("json");
    assert_eq!(empty["rows"], json!([]));
    assert_eq!(empty["matched"], 0);
}

#[test]
fn local_day_should_end_at_midnight_across_dst() {
    let at = |text: &str| DateTime::parse_from_rfc3339(text).expect("time").to_utc();
    let chicago = LocalCalendar::new(Chicago);
    let fall = NaiveDate::from_ymd_opt(2026, 11, 1).expect("day");
    assert_eq!(chicago.day_start(fall), at("2026-11-01T05:00:00Z"));
    assert_eq!(chicago.day_end(fall), at("2026-11-02T06:00:00Z"));
    let spring = NaiveDate::from_ymd_opt(2026, 3, 8).expect("day");
    assert_eq!(chicago.day_start(spring), at("2026-03-08T06:00:00Z"));
    assert_eq!(chicago.day_end(spring), at("2026-03-09T05:00:00Z"));
    assert_eq!(chicago.day_of(at("2026-11-02T05:59:59Z")), fall);
    let skipped = NaiveDate::from_ymd_opt(2018, 11, 4).expect("day");
    assert_eq!(
        LocalCalendar::new(Sao_Paulo).day_start(skipped),
        at("2018-11-04T03:00:00Z")
    );
}

struct Fixture {
    app: axum::Router,
    db: Db,
    user_id: AccountId,
    board_id: String,
}

fn fixture() -> (tempfile::TempDir, Fixture) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("reports.redb");
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    let user_id = db.create_user("admin").expect("create user");
    let board_id = db.create_board(&user_id, "Reports").expect("board");
    let column = db
        .create_column(&board_id, TEST_TODO_COLUMN, None)
        .expect("column");
    db.create_task(&column, None, "One", 1, None).expect("task");
    db.create_task(&column, None, "Two", 1, None).expect("task");
    let app = router(
        AppState::new(db.clone(), None, passkey_mode())
            .with_disk(held_disk(&db))
            .with_limits(unthrottled_limits()),
    );
    (
        dir,
        Fixture {
            app,
            db,
            user_id,
            board_id,
        },
    )
}

async fn get(fx: &Fixture, bearer: &str, uri: &str) -> (StatusCode, String) {
    let request = axum::http::Request::builder()
        .method("GET")
        .uri(uri)
        .header("authorization", bearer)
        .body(axum::body::Body::empty())
        .expect("request");
    let response = fx.app.clone().oneshot(request).await.expect("oneshot");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), BODY_LIMIT_BYTES)
        .await
        .expect("body");
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
async fn task_count_report_should_answer_a_read_token() {
    let (_dir, fx) = fixture();
    let (record, raw) = new_api_token_record(&fx.user_id, "reader", AuthScope::Read, None);
    fx.db.create_api_token(&record).expect("token");
    let bearer = format!("Bearer {raw}");
    let base = format!("/api/boards/{}/reports", fx.board_id);

    let (status, text) = get(
        &fx,
        &bearer,
        &format!("{base}/task-count?tz=America/Chicago&group=color&period=30"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["matched"], 2);
    assert_eq!(json["rows"][0]["sums"], json!([2.0]));
    assert_eq!(json["columns"][0]["name"], TEST_TODO_COLUMN);

    let (status, text) = get(&fx, &bearer, &format!("{base}/time-estimate")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["matched"], 0);

    for (refused, reason) in [
        ("burndown", "report must be task-count or time-estimate"),
        ("task-count?tz=Mars/Olympus", "tz must be an IANA time zone"),
    ] {
        let (status, text) = get(&fx, &bearer, &format!("{base}/{refused}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}: {text}");
        assert!(text.contains(reason), "{refused}: {text}");
    }
    let (status, _) = get(&fx, &bearer, "/api/boards/nope/reports/task-count").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
