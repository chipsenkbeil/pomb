use std::collections::BTreeMap;

use axum::http::StatusCode;
use chrono::{DateTime, Datelike, NaiveDate, TimeDelta, Utc, Weekday};
use jiff::tz::{TimeZone, TimeZoneDatabase};
use serde::Deserialize;
use serde_json::{Value, json};
use tower::ServiceExt;
use utoipa::OpenApi;

use super::reports::burndown::{self, BurndownQuery};
use super::reports::cumulative_flow::{self, FlowQuery};
use super::reports::cycle_lead::{self, CycleQuery};
use super::reports::due_date::{self, DueDateQuery};
use super::reports::monte_carlo::{self, MonteCarloQuery};
use super::reports::throughput::{self, ThroughputQuery, Window};
use super::reports::time_in_column::{self, TimeQuery};
use super::reports::timeline::{self, TimelineQuery};
use super::reports::{LocalCalendar, ReportName, ReportParams, ReportQuery, ReportRows, build};
use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{TEST_TODO_COLUMN, held_disk, make_epic};
use super::{ApiDoc, ROUTE_ACCESS, RouteClass, router};
use crate::auth::new_api_token_record;
use crate::db::Db;
use crate::db::support::{with_disk, with_limits};
use crate::models::{
    AccountId, AuthScope, ColorRow, ColumnRow, MAIN_SWIMLANE_KEY, TaskEvent, TaskRow, WeekStart,
};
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
        tasks,
        swimlanes: Vec::new(),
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
    assert_eq!(replay("task-count"), 24);
}

#[test]
fn time_estimate_report_should_match_the_js_golden() {
    assert_eq!(replay("time-estimate"), 13);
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
    let error = params(json!({"group": "size"})).expect_err("group");
    assert_eq!(error, "group must be total, color, label or swimlane");
    for bad in [
        json!({"group": "size"}),
        json!({"group": "responsible"}),
        json!({"group": "user"}),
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
fn task_count_should_group_by_swimlane_with_empty_lanes_as_zero_rows() {
    // Build a board with a main lane, an empty lane and two archived lanes
    let mut rows = rows_of(&json!({
        "columns": [{"id": "todo", "name": "To do"}, {"id": "done", "name": "Done"}],
        "colors": [],
        "tasks": [
            {"id": "a", "column_id": "todo", "swimlane_id": "old", "color_id": null,
             "labels": [], "estimate_hours": null,
             "completed_at": null},
            {"id": "b", "column_id": "done", "swimlane_id": "main", "color_id": null,
             "labels": [], "estimate_hours": null,
             "completed_at": null},
            {"id": "c", "column_id": "todo", "swimlane_id": null, "color_id": null,
             "labels": [], "estimate_hours": null,
             "completed_at": null},
        ],
    }));
    rows.swimlanes = [
        ("main", "Main", 0, false),
        ("empty", "Empty", 1, false),
        ("quiet", "Quiet", 2, true),
        ("old", "Old", 3, true),
    ]
    .iter()
    .map(|(id, name, position, archived)| {
        serde_json::from_value(json!({
            "id": id, "board_id": "board", "name": name, "position": position,
            "archived": archived,
        }))
        .expect("lane")
    })
    .collect();

    // Group the counts by swimlane
    let query = params(json!({"tz": "America/Chicago", "group": "swimlane"})).expect("query");
    let seen = serde_json::to_value(build(ReportName::TaskCount, &rows, &query)).expect("json");

    // Every open lane has a row in board order, then the archived lane that holds a task
    assert_eq!(seen["group"], "swimlane");
    assert_eq!(
        seen["rows"],
        json!([
            {"label": "Main", "value": null, "sums": [0.0, 1.0]},
            {"label": "Empty", "value": null, "sums": [0.0, 0.0]},
            {"label": "Old", "value": null, "sums": [1.0, 0.0]},
            {"label": "No swimlane", "value": null, "sums": [1.0, 0.0]},
        ])
    );
    assert_eq!(seen["matched"], 3);
}

#[tokio::test]
async fn swimlane_filter_should_be_covered_by_route_access_and_doc_tests() {
    // The reports route is classified as a board route
    let class = ROUTE_ACCESS
        .iter()
        .find(|(_, path, _, _)| *path == "/api/boards/:id/reports/:report")
        .map(|(_, _, class, _)| *class);
    assert_eq!(class, Some(RouteClass::Board));

    // The generated spec lists the swimlane parameter and the swimlane group
    let spec: Value =
        serde_json::from_str(&ApiDoc::openapi().to_json().expect("json")).expect("spec");
    let operation = &spec["paths"]["/api/boards/{id}/reports/{report}"]["get"];
    let parameters = operation["parameters"].as_array().expect("parameters");
    let named = |name: &str| {
        parameters
            .iter()
            .find(|parameter| parameter["name"] == name)
            .unwrap_or_else(|| panic!("no {name} parameter"))
    };
    assert!(
        named("swimlane")["description"]
            .as_str()
            .expect("description")
            .contains("swimlane")
    );
    assert!(
        named("group")["description"]
            .as_str()
            .expect("description")
            .contains("`swimlane`")
    );

    // The reference served at /docs/api.md names both
    let (_dir, fx) = fixture();
    let (record, raw) = new_api_token_record(&fx.user_id, "reader", AuthScope::Read, None);
    fx.db.create_api_token(&record).expect("token");
    let (status, docs) = get(&fx, &format!("Bearer {raw}"), "/docs/api.md").await;
    assert_eq!(status, StatusCode::OK, "{docs}");
    assert!(docs.contains("`label` or `swimlane`"), "{docs}");
    assert!(!docs.contains("`user` or `swimlane`"), "{docs}");
}

#[test]
fn report_build_should_keep_an_inherited_property_name_as_a_label() {
    let mut rows = rows_of(&json!({
        "columns": [{"id": "todo", "name": "To do"}],
        "colors": [],
        "tasks": [
            {"id": "a", "column_id": "todo", "color_id": null, "labels": ["constructor"],
             "estimate_hours": null,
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
fn task_count_and_time_estimate_should_ignore_a_user_filter() {
    // Put three tasks on the board
    let rows = rows_of(&json!({
        "columns": [{"id": "todo", "name": "To do"}],
        "colors": [],
        "tasks": [
            {"id": "a", "column_id": "todo", "color_id": null, "labels": [],
             "estimate_hours": 2.0, "completed_at": null},
            {"id": "b", "column_id": "todo", "color_id": null, "labels": ["x"],
             "estimate_hours": 3.0, "completed_at": null},
            {"id": "c", "column_id": "todo", "color_id": null, "labels": ["x"],
             "estimate_hours": 4.0, "completed_at": null},
        ],
    }));

    // Read the first row and the matched count of a report under one filter
    let seen = |report: ReportName, filter: Value| {
        let mut query = json!({"tz": "America/Chicago"});
        for (key, value) in filter.as_object().expect("filter") {
            query[key] = value.clone();
        }
        let wire = serde_json::to_value(build(report, &rows, &params(query).expect("query")))
            .expect("json");
        (wire["rows"][0]["sums"].clone(), wire["matched"].clone())
    };
    let counted = |filter: Value| seen(ReportName::TaskCount, filter);
    let hours = |filter: Value| seen(ReportName::TimeEstimate, filter);

    // Leave every task in whatever user the query names, and keep the label filter
    assert_eq!(counted(json!({})), (json!([3.0]), json!(3)));
    assert_eq!(counted(json!({"user": "u2"})), (json!([3.0]), json!(3)));
    assert_eq!(counted(json!({"user": "none"})), (json!([3.0]), json!(3)));
    assert_eq!(
        counted(json!({"user": "u1", "label": "x"})),
        (json!([2.0]), json!(2))
    );
    assert_eq!(hours(json!({"user": "u1"})), (json!([9.0]), json!(3)));
}

fn bundled_zone(name: &str) -> TimeZone {
    TimeZoneDatabase::bundled().get(name).expect("bundled zone")
}

#[test]
fn local_day_should_follow_british_columbia_permanent_time() {
    let at = |text: &str| DateTime::parse_from_rfc3339(text).expect("time").to_utc();
    let vancouver = LocalCalendar::new(bundled_zone("America/Vancouver"));
    let day = NaiveDate::from_ymd_opt(2026, 12, 1).expect("day");
    assert_eq!(vancouver.day_start(day), at("2026-12-01T07:00:00Z"));
    assert_eq!(vancouver.day_end(day), at("2026-12-02T07:00:00Z"));
}

#[test]
fn local_day_should_end_at_midnight_across_dst() {
    let at = |text: &str| DateTime::parse_from_rfc3339(text).expect("time").to_utc();
    let chicago = LocalCalendar::new(bundled_zone("America/Chicago"));
    let fall = NaiveDate::from_ymd_opt(2026, 11, 1).expect("day");
    assert_eq!(chicago.day_start(fall), at("2026-11-01T05:00:00Z"));
    assert_eq!(chicago.day_end(fall), at("2026-11-02T06:00:00Z"));
    let spring = NaiveDate::from_ymd_opt(2026, 3, 8).expect("day");
    assert_eq!(chicago.day_start(spring), at("2026-03-08T06:00:00Z"));
    assert_eq!(chicago.day_end(spring), at("2026-03-09T05:00:00Z"));
    assert_eq!(chicago.day_of(at("2026-11-02T05:59:59Z")), fall);
    let skipped = NaiveDate::from_ymd_opt(2018, 11, 4).expect("day");
    assert_eq!(
        LocalCalendar::new(bundled_zone("America/Sao_Paulo")).day_start(skipped),
        at("2018-11-04T03:00:00Z")
    );
}

struct Fixture {
    app: axum::Router,
    db: Db,
    user_id: AccountId,
    board_id: String,
    task_id: String,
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
    let task_id = db.create_task(&column, None, "One", 1, None).expect("task");
    db.create_task(&column, None, "Two", 1, None).expect("task");
    let app = router(with_limits(
        with_disk(
            AppState::new(db.clone(), None, passkey_mode()),
            held_disk(&db),
        ),
        unthrottled_limits(),
    ));
    (
        dir,
        Fixture {
            app,
            db,
            user_id,
            board_id,
            task_id,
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
        (
            "velocity",
            "report must be task-count, time-estimate, cycle-lead, time-in-column, throughput, cumulative-flow, burndown, monte-carlo, due-date or timeline",
        ),
        ("task-count?tz=Mars/Olympus", "tz must be an IANA time zone"),
    ] {
        let (status, text) = get(&fx, &bearer, &format!("{base}/{refused}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}: {text}");
        assert!(text.contains(reason), "{refused}: {text}");
    }
    let (status, _) = get(&fx, &bearer, "/api/boards/nope/reports/task-count").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn report_swimlane_should_keep_one_lane_and_put_unlaned_tasks_in_the_main_lane() {
    // Make a reader token and a board with a main lane and a second lane
    let (_dir, fx) = fixture();
    let (record, raw) = new_api_token_record(&fx.user_id, "reader", AuthScope::Read, None);
    fx.db.create_api_token(&record).expect("token");
    let bearer = format!("Bearer {raw}");
    let board = fx.db.create_board(&fx.user_id, "Lanes").expect("board");
    let column = fx
        .db
        .create_column(&board, TEST_TODO_COLUMN, None)
        .expect("column");
    let main = fx.db.create_swimlane(&board, "Main").expect("main lane");
    let second = fx
        .db
        .create_swimlane(&board, "Second")
        .expect("second lane");

    // Put one task in no lane and one in each lane
    for (name, lane) in [
        ("Unlaned", None),
        ("In main", Some(main.as_str())),
        ("In second", Some(second.as_str())),
    ] {
        fx.db
            .create_task(&column, lane, name, 1, None)
            .expect("task");
    }
    let base = format!("/api/boards/{board}/reports");

    // Count the tasks each report keeps for each swimlane query
    let counts = [
        (String::new(), 3),
        ("?swimlane=".to_string(), 3),
        (format!("?swimlane={main}"), 2),
        (format!("?swimlane={second}"), 1),
        ("?swimlane=nope".to_string(), 0),
    ];
    for (report, field) in [
        ("task-count", "matched"),
        ("cumulative-flow", "matched"),
        ("time-in-column", "rows"),
    ] {
        for (query, expected) in &counts {
            let uri = format!("{base}/{report}{query}");
            let (status, text) = get(&fx, &bearer, &uri).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {text}");
            let json: Value = serde_json::from_str(&text).expect("json");
            let seen = json[field]
                .as_array()
                .map_or_else(|| json[field].as_u64(), |rows| Some(rows.len() as u64));
            assert_eq!(seen, Some(*expected), "{uri}: {text}");
        }
    }

    // Move the main lane and count again
    let mut config = serde_json::Map::new();
    config.insert(MAIN_SWIMLANE_KEY.to_string(), json!(second));
    fx.db.set_board_config(&board, &config).expect("config");
    for (lane, expected) in [(&main, 1), (&second, 2)] {
        let uri = format!("{base}/task-count?swimlane={lane}");
        let (status, text) = get(&fx, &bearer, &uri).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {text}");
        let json: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(json["matched"], expected, "{uri}: {text}");
    }
}

#[tokio::test]
async fn throughput_flow_and_burndown_should_count_only_the_chosen_swimlane() {
    // Make a reader token and a board with a main lane and a second lane
    let (_dir, fx) = fixture();
    let (record, raw) = new_api_token_record(&fx.user_id, "reader", AuthScope::Read, None);
    fx.db.create_api_token(&record).expect("token");
    let bearer = format!("Bearer {raw}");
    let board = fx.db.create_board(&fx.user_id, "Lanes").expect("board");
    let column = fx
        .db
        .create_column(&board, TEST_TODO_COLUMN, None)
        .expect("column");
    let main = fx.db.create_swimlane(&board, "Main").expect("main lane");
    let second = fx
        .db
        .create_swimlane(&board, "Second")
        .expect("second lane");

    // Put one task in no lane and one in each lane
    for (name, lane) in [
        ("Unlaned", None),
        ("In main", Some(main.as_str())),
        ("In second", Some(second.as_str())),
    ] {
        fx.db
            .create_task(&column, lane, name, 1, None)
            .expect("task");
    }
    let base = format!("/api/boards/{board}/reports");
    let start = (Utc::now().date_naive() - chrono::Days::new(2)).format("%Y-%m-%d");

    // Count what each report keeps for every lane choice
    let choices = [
        (String::new(), 3),
        ("&swimlane=".to_string(), 3),
        (format!("&swimlane={main}"), 2),
        (format!("&swimlane={second}"), 1),
        ("&swimlane=nope".to_string(), 0),
    ];
    for report in ["throughput", "cumulative-flow", "burndown"] {
        for (query, expected) in &choices {
            let uri = format!("{base}/{report}?tz=UTC&start={start}{query}");
            let (status, text) = get(&fx, &bearer, &uri).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {text}");
            let json: Value = serde_json::from_str(&text).expect("json");
            assert_eq!(json["matched"], *expected, "{uri}: {text}");
        }
    }
}

#[tokio::test]
async fn time_in_column_should_show_only_the_chosen_swimlane() {
    // Make a reader token and a board with a main lane and a second lane
    let (_dir, fx) = fixture();
    let (record, raw) = new_api_token_record(&fx.user_id, "reader", AuthScope::Read, None);
    fx.db.create_api_token(&record).expect("token");
    let bearer = format!("Bearer {raw}");
    let board = fx.db.create_board(&fx.user_id, "Lanes").expect("board");
    let column = fx
        .db
        .create_column(&board, TEST_TODO_COLUMN, None)
        .expect("column");
    let main = fx.db.create_swimlane(&board, "Main").expect("main lane");
    let second = fx
        .db
        .create_swimlane(&board, "Second")
        .expect("second lane");

    // Put one task in no lane and one in each lane
    let mut ids = Vec::new();
    for (name, lane) in [
        ("Unlaned", None),
        ("In main", Some(main.as_str())),
        ("In second", Some(second.as_str())),
    ] {
        ids.push(
            fx.db
                .create_task(&column, lane, name, 1, None)
                .expect("task"),
        );
    }
    let base = format!("/api/boards/{board}/reports/time-in-column");

    // Read the task names the board table lists for each lane choice
    for (query, expected) in [
        (String::new(), vec!["In main", "In second", "Unlaned"]),
        (format!("?swimlane={main}"), vec!["In main", "Unlaned"]),
        (format!("?swimlane={second}"), vec!["In second"]),
    ] {
        let uri = format!("{base}{query}");
        let (status, text) = get(&fx, &bearer, &uri).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {text}");
        let json: Value = serde_json::from_str(&text).expect("json");
        let mut names: Vec<&str> = json["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .map(|row| row["name"].as_str().expect("name"))
            .collect();
        names.sort_unstable();
        assert_eq!(names, expected, "{uri}: {text}");
    }

    // Ask for one task outside the chosen lane and still get it
    let uri = format!("{base}?task={}&swimlane={main}", ids[2]);
    let (status, text) = get(&fx, &bearer, &uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["name"], "In second", "{uri}: {text}");
}

const CYCLE_GOLDEN: &str = include_str!("../../tests/golden/reports/cycle_lead_golden.json");
const TIME_GOLDEN: &str = include_str!("../../tests/golden/reports/time_in_column_golden.json");

fn at_ms(text: &str) -> i64 {
    DateTime::parse_from_rfc3339(text)
        .expect("time")
        .timestamp_millis()
}

fn history_task(task: &Value) -> TaskRow {
    let mut row = json!({
        "column_id": "todo", "swimlane_id": null, "name": task["id"], "description": "",
        "size": 0, "position": 0.0, "total_minutes": 0,
    });
    for (key, value) in task.as_object().expect("task") {
        row[key] = value.clone();
    }
    let events: Vec<Value> = task["history"]
        .as_array()
        .expect("history")
        .iter()
        .map(|event| {
            json!({
                "id": "event", "kind": event["kind"],
                "detail": event.get("detail").cloned().unwrap_or(json!("")),
                "actor": "test", "created_at": event["created_at"],
                "column_id": event.get("column_id").cloned().unwrap_or(Value::Null),
            })
        })
        .collect();
    row["history"] = Value::Array(events);
    serde_json::from_value(row).expect("task")
}

fn query_params(value: Value) -> ReportParams {
    serde_json::from_value(value).expect("params")
}

#[derive(Deserialize)]
struct CycleGolden {
    tasks: Vec<Value>,
    cases: Vec<CycleCase>,
}

#[derive(Deserialize)]
struct CycleCase {
    now: String,
    week_start: WeekStart,
    expected: CycleWire,
}

type CycleWeekWire = (String, f64, f64, usize);

type CycleTaskWire = (String, String, i64, i64, i64, f64, f64);

#[derive(Debug, Deserialize)]
struct CycleWire {
    completed: usize,
    weeks: Vec<CycleWeekWire>,
    tasks: Vec<CycleTaskWire>,
}

type SpanWeekWire = (String, f64, usize);

type SpanTaskWire = (String, String, i64, i64, f64);

#[derive(Debug, PartialEq)]
struct SpanWire {
    completed: usize,
    weeks: Vec<SpanWeekWire>,
    tasks: Vec<SpanTaskWire>,
}

impl CycleWire {
    fn lead(&self) -> SpanWire {
        SpanWire {
            completed: self.completed,
            weeks: self
                .weeks
                .iter()
                .map(|(start, _, lead, n)| (start.clone(), *lead, *n))
                .collect(),
            tasks: self
                .tasks
                .iter()
                .map(|(id, name, done, _, lead_from, _, lead)| {
                    (id.clone(), name.clone(), *lead_from, *done, *lead)
                })
                .collect(),
        }
    }

    fn cycle(&self) -> SpanWire {
        SpanWire {
            completed: self.completed,
            weeks: self
                .weeks
                .iter()
                .map(|(start, cycle, _, n)| (start.clone(), *cycle, *n))
                .collect(),
            tasks: self
                .tasks
                .iter()
                .map(|(id, name, done, cycle_from, _, cycle, _)| {
                    (id.clone(), name.clone(), *cycle_from, *done, *cycle)
                })
                .collect(),
        }
    }
}

#[derive(Deserialize)]
struct SeenWeek {
    start: String,
    span: f64,
    n: usize,
}

#[derive(Deserialize)]
struct SeenTask {
    id: String,
    name: String,
    from_at: String,
    to_at: String,
    span: f64,
}

#[derive(Deserialize)]
struct SeenCycle {
    weeks: Vec<SeenWeek>,
    tasks: Vec<SeenTask>,
    completed: usize,
}

fn cycle_wire(body: &impl serde::Serialize) -> SpanWire {
    let seen: SeenCycle =
        serde_json::from_value(serde_json::to_value(body).expect("serialize")).expect("cycle");
    SpanWire {
        completed: seen.completed,
        weeks: seen
            .weeks
            .into_iter()
            .map(|week| (week.start, week.span, week.n))
            .collect(),
        tasks: seen
            .tasks
            .into_iter()
            .map(|task| {
                (
                    task.id,
                    task.name,
                    at_ms(&task.from_at),
                    at_ms(&task.to_at),
                    task.span,
                )
            })
            .collect(),
    }
}

fn task_rows(tasks: &[Value]) -> ReportRows {
    ReportRows {
        columns: Vec::new(),
        colors: Vec::new(),
        tasks: tasks.iter().map(history_task).collect(),
        swimlanes: Vec::new(),
    }
}

#[test]
fn cycle_lead_spans_should_reproduce_the_cycle_and_lead_golden() {
    let golden: CycleGolden = serde_json::from_str(CYCLE_GOLDEN).expect("golden");
    let rows = task_rows(&golden.tasks);
    let mut replayed = 0;
    for case in &golden.cases {
        let now = DateTime::parse_from_rfc3339(&case.now)
            .expect("now")
            .to_utc();
        let span = |from: &str| {
            let params = json!({"tz": "America/Chicago", "span_from": from, "span_to": "done"});
            let query = CycleQuery::new(&query_params(params), now).expect("query");
            cycle_wire(&cycle_lead::build(&rows, &query, case.week_start).expect("report"))
        };
        let label = format!("{} {:?}", case.now, case.week_start);
        assert_eq!(span("created"), case.expected.lead(), "lead {label}");
        assert_eq!(span("first-move"), case.expected.cycle(), "cycle {label}");
        replayed += 1;
    }
    assert_eq!(replayed, 8);
}

fn cycle_report(rows: &ReportRows, params: Value) -> Value {
    let query =
        CycleQuery::new(&query_params(params), instant("2026-10-12T12:00:00Z")).expect("query");
    let built = cycle_lead::build(rows, &query, WeekStart::Monday).expect("report");
    serde_json::to_value(built).expect("serialize")
}

fn cycle_spans(built: &Value) -> Vec<(String, f64)> {
    built["tasks"]
        .as_array()
        .expect("tasks")
        .iter()
        .map(|task| {
            (
                task["id"].as_str().expect("id").to_owned(),
                task["span"].as_f64().expect("span"),
            )
        })
        .collect()
}

fn cycle_week<'a>(built: &'a Value, start: &str) -> &'a Value {
    built["weeks"]
        .as_array()
        .expect("weeks")
        .iter()
        .find(|week| week["start"] == start)
        .expect("week")
}

#[test]
fn cycle_lead_report_should_measure_between_the_chosen_points() {
    // Send each task through the columns at the times its history gives
    let moved = |from: &str, to: &str, column: &str, at: &str| {
        json!({"kind": "moved", "detail": format!("Moved from {from} to {to}"),
            "created_at": at, "column_id": column})
    };
    let created = |at: &str| {
        json!({"kind": "created", "detail": "Task created in To do",
            "created_at": at, "column_id": "todo"})
    };
    let mut rows = flow_rows();
    rows.tasks = vec![
        history_task(&json!({
            "id": "a", "column_id": "done", "created_at": "2026-10-01T12:00:00Z",
            "completed_at": "2026-10-09T12:00:00Z",
            "history": [
                created("2026-10-01T12:00:00Z"),
                moved("To do", "Doing", "doing", "2026-10-03T12:00:00Z"),
                moved("Doing", "Review", "review", "2026-10-05T12:00:00Z"),
                moved("Review", "Done", "done", "2026-10-09T12:00:00Z"),
            ],
        })),
        history_task(&json!({
            "id": "b", "column_id": "done", "created_at": "2026-10-02T12:00:00Z",
            "completed_at": "2026-10-10T12:00:00Z",
            "history": [
                created("2026-10-02T12:00:00Z"),
                moved("To do", "Done", "done", "2026-10-10T12:00:00Z"),
            ],
        })),
        history_task(&json!({
            "id": "c", "column_id": "review", "created_at": "2026-10-01T12:00:00Z",
            "history": [
                created("2026-10-01T12:00:00Z"),
                moved("To do", "Doing", "doing", "2026-10-04T12:00:00Z"),
                moved("Doing", "Review", "review", "2026-10-06T12:00:00Z"),
                moved("Review", "Doing", "doing", "2026-10-07T12:00:00Z"),
                moved("Doing", "Review", "review", "2026-10-08T12:00:00Z"),
            ],
        })),
    ];
    let spans = |from: &str, to: &str| {
        cycle_spans(&cycle_report(
            &rows,
            json!({"span_from": from, "span_to": to}),
        ))
    };
    let days = |pairs: &[(&str, f64)]| -> Vec<(String, f64)> {
        pairs
            .iter()
            .map(|(id, span)| ((*id).to_owned(), *span))
            .collect()
    };

    // Measure from the creation and the first move to a completion
    assert_eq!(spans("created", "done"), days(&[("a", 8.0), ("b", 8.0)]));
    assert_eq!(spans("first-move", "done"), days(&[("a", 6.0), ("b", 0.0)]));
    assert_eq!(spans("", ""), spans("created", "done"));

    // Measure from a column, and skip the task that never sat in it
    assert_eq!(spans("doing", "done"), days(&[("a", 6.0)]));

    // Measure to a column, which a task not yet done reaches too
    assert_eq!(spans("created", "review"), days(&[("a", 4.0), ("c", 5.0)]));
    assert_eq!(spans("doing", "review"), days(&[("a", 2.0), ("c", 2.0)]));

    // End at the first arrival after the start, never one before it
    assert_eq!(spans("review", "doing"), days(&[("c", 1.0)]));

    // Skip every task when no column has the id
    let built = cycle_report(&rows, json!({"span_from": "nowhere"}));
    assert!(cycle_spans(&built).is_empty());
    assert_eq!(built["completed"], 0);

    // Put the two done tasks in the week they finished in
    let built = cycle_report(&rows, json!({}));
    let week = cycle_week(&built, "2026-10-05");
    assert_eq!(
        (week["n"].clone(), week["span"].clone()),
        (json!(2), json!(8.0))
    );
    assert_eq!(built["completed"], 2);
}

#[test]
fn cycle_lead_report_should_keep_only_the_tasks_that_end_inside_the_period() {
    // End one task at each side of the edges of a 7 day period that ends on Monday 12 October
    let task = |id: &str, done: &str| {
        history_task(&json!({
            "id": id, "column_id": "done", "created_at": "2026-09-01T12:00:00Z",
            "completed_at": done, "history": [],
        }))
    };
    let mut rows = flow_rows();
    rows.tasks = vec![
        task("before", "2026-10-05T23:59:59Z"),
        task("first", "2026-10-06T00:00:00Z"),
        task("last", "2026-10-12T23:59:59Z"),
        task("after", "2026-10-13T00:00:00Z"),
    ];
    let ids = |params: Value| -> Vec<String> {
        cycle_spans(&cycle_report(&rows, params))
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    };

    // Drop the tasks outside the days, and keep the one in the partial first week
    assert_eq!(ids(json!({"period": "7"})), ["first", "last"]);
    let built = cycle_report(&rows, json!({"period": "7"}));
    assert_eq!(cycle_week(&built, "2026-10-05")["n"], json!(1));
    assert_eq!(cycle_week(&built, "2026-10-12")["n"], json!(1));

    // Cut a custom period to its first day
    let custom = json!({"period": "custom", "from": "2026-10-06", "to": "2026-10-06"});
    assert_eq!(ids(custom), ["first"]);

    // Run a period of weeks to the end of the current week
    assert_eq!(
        ids(json!({"period": "12w"})),
        ["before", "first", "last", "after"]
    );

    // Refuse a period over 3 years and one that starts after today
    let now = instant("2026-10-12T12:00:00Z");
    for (from, to) in [("2020-01-01", "2026-10-01"), ("2026-10-20", "2026-10-25")] {
        let bad = query_params(json!({"period": "custom", "from": from, "to": to}));
        assert!(CycleQuery::new(&bad, now).is_err(), "{from} {to}");
    }
}

#[test]
fn cycle_lead_report_should_narrow_by_period_and_filters() {
    // Finish three tasks in two weeks, each with its own color and label
    let task = |id: &str, created: &str, done: &str, color: &str, label: &str| {
        history_task(&json!({
            "id": id, "column_id": "done", "created_at": created, "completed_at": done,
            "color_id": color, "labels": [label], "history": [],
        }))
    };
    let mut rows = flow_rows();
    rows.tasks = vec![
        task(
            "p",
            "2026-10-01T12:00:00Z",
            "2026-10-09T12:00:00Z",
            "red",
            "x",
        ),
        task(
            "q",
            "2026-10-06T12:00:00Z",
            "2026-10-10T12:00:00Z",
            "blue",
            "x",
        ),
        task(
            "r",
            "2026-08-30T12:00:00Z",
            "2026-09-01T12:00:00Z",
            "blue",
            "y",
        ),
    ];
    let ids = |built: &Value| -> Vec<String> {
        cycle_spans(built).into_iter().map(|(id, _)| id).collect()
    };
    let counted = |built: &Value| -> u64 {
        built["weeks"]
            .as_array()
            .expect("weeks")
            .iter()
            .map(|week| week["n"].as_u64().expect("n"))
            .sum()
    };

    // Keep every task in the default 12 weeks and average the two that share a week
    let built = cycle_report(&rows, json!({}));
    assert_eq!(ids(&built), ["p", "q", "r"]);
    assert_eq!(counted(&built), 3);
    assert_eq!(cycle_week(&built, "2026-10-05")["span"], json!(6.0));
    assert_eq!(cycle_week(&built, "2026-08-31")["span"], json!(2.0));

    // Drop the task that finished before a 7 day period, and keep it counted as completed
    let built = cycle_report(&rows, json!({"period": "7"}));
    assert_eq!(ids(&built), ["p", "q"]);
    assert_eq!(counted(&built), 2);
    assert_eq!(built["completed"], 3);

    // Narrow by each filter, and let the weekly average follow
    let built = cycle_report(&rows, json!({"color": "blue"}));
    assert_eq!(ids(&built), ["q", "r"]);
    let static_p50 = |params: Value| built_p50(&cycle_report(&rows, params));
    assert_eq!(static_p50(json!({"lines": "static"})), json!(4.0));
    assert_eq!(
        static_p50(json!({"lines": "static", "color": "blue"})),
        json!(2.0)
    );
    assert_eq!(cycle_week(&built, "2026-10-05")["span"], json!(4.0));
    assert_eq!(built["completed"], 2);
    let built = cycle_report(&rows, json!({"user": "u1"}));
    assert_eq!(ids(&built), ["p", "q", "r"]);
    let built = cycle_report(&rows, json!({"label": "x"}));
    assert_eq!(ids(&built), ["p", "q"]);
    let built = cycle_report(
        &rows,
        json!({"labels": "[\"x\",\"y\"]", "label_mode": "or"}),
    );
    assert_eq!(ids(&built), ["p", "q", "r"]);
    let built = cycle_report(&rows, json!({"label": "y", "color": "red"}));
    assert!(ids(&built).is_empty());
    assert_eq!(counted(&built), 0);

    // Refuse a period that is not valid
    let bad = query_params(json!({"period": "soon"}));
    assert!(CycleQuery::new(&bad, instant("2026-10-12T12:00:00Z")).is_err());
}

#[must_use]
fn built_p50(built: &Value) -> Value {
    built["lines"][0]["p50"].clone()
}

#[must_use]
fn spans_rows(spans: &[(&str, i64)]) -> ReportRows {
    let mut rows = flow_rows();
    rows.tasks = spans
        .iter()
        .enumerate()
        .map(|(at, (done, days))| {
            let done = instant(done);
            history_task(&json!({
                "id": format!("t{at}"), "column_id": "done",
                "created_at": (done - TimeDelta::days(*days)).to_rfc3339(),
                "completed_at": done.to_rfc3339(), "history": [],
            }))
        })
        .collect();
    rows
}

#[must_use]
fn line_values(built: &Value, day: &str, keys: &[&str]) -> Vec<Value> {
    let point = built["lines"]
        .as_array()
        .expect("lines")
        .iter()
        .find(|line| line["day"] == day)
        .expect("day");
    keys.iter().map(|key| point[*key].clone()).collect()
}

#[test]
fn cycle_lead_lines_should_match_a_hand_computed_example() {
    // End one task on each of ten days, with spans that are not in order
    let rows = spans_rows(&[
        ("2026-10-01T12:00:00Z", 3),
        ("2026-10-02T12:00:00Z", 9),
        ("2026-10-03T12:00:00Z", 1),
        ("2026-10-04T12:00:00Z", 7),
        ("2026-10-05T12:00:00Z", 5),
        ("2026-10-06T12:00:00Z", 10),
        ("2026-10-07T12:00:00Z", 2),
        ("2026-10-08T12:00:00Z", 8),
        ("2026-10-09T12:00:00Z", 4),
        ("2026-10-10T12:00:00Z", 6),
    ]);
    let period = |lines: &str| {
        cycle_report(
            &rows,
            json!({"period": "custom", "from": "2026-10-01", "to": "2026-10-10",
                "lines": lines, "window": "7"}),
        )
    };
    let percentiles = ["p50", "p85", "p95"];
    let ranks = |p50: f64, p85: f64, p95: f64| vec![json!(p50), json!(p85), json!(p95)];

    // Take the 5th, 9th and 10th of the ten spans on every day with the static lines
    let built = period("static");
    assert_eq!(built["lines"].as_array().expect("lines").len(), 10);
    for day in ["2026-10-01", "2026-10-05", "2026-10-10"] {
        assert_eq!(
            line_values(&built, day, &percentiles),
            ranks(5.0, 9.0, 10.0),
            "{day}"
        );
    }

    // Take the nearest rank of the spans in the 7 days that end with the day
    let built = period("moving");
    let moving = |day: &str| line_values(&built, day, &percentiles);
    assert_eq!(moving("2026-10-01"), ranks(3.0, 3.0, 3.0));
    assert_eq!(moving("2026-10-02"), ranks(3.0, 9.0, 9.0));
    assert_eq!(moving("2026-10-07"), ranks(5.0, 9.0, 10.0));
    assert_eq!(moving("2026-10-08"), ranks(7.0, 9.0, 10.0));
    assert_eq!(moving("2026-10-10"), ranks(6.0, 8.0, 10.0));
    assert_eq!(built["lines"][0].get("mean"), None);

    // Average the spans in the same window
    let built = period("average");
    let mean = |day: &str| line_values(&built, day, &["mean"]);
    assert_eq!(mean("2026-10-02"), [json!(6.0)]);
    assert_eq!(mean("2026-10-04"), [json!(5.0)]);
    assert_eq!(mean("2026-10-10"), [json!(6.0)]);
    assert_eq!(built["lines"][0].get("p50"), None);

    // Move the lines by default, over 30 days
    let built = cycle_report(
        &rows,
        json!({"period": "custom", "from": "2026-10-01", "to": "2026-10-10"}),
    );
    assert_eq!(
        line_values(&built, "2026-10-10", &percentiles),
        ranks(5.0, 9.0, 10.0)
    );

    // Leave a day null when the window holds no span
    let rows = spans_rows(&[("2026-10-01T12:00:00Z", 3)]);
    let built = cycle_report(
        &rows,
        json!({"period": "custom", "from": "2026-10-01", "to": "2026-10-10",
            "lines": "moving", "window": "7"}),
    );
    assert_eq!(line_values(&built, "2026-10-07", &["p50"]), [json!(3.0)]);
    assert_eq!(
        line_values(&built, "2026-10-08", &percentiles),
        vec![Value::Null; 3]
    );
}

#[test]
fn cycle_lead_lines_should_reach_back_before_the_period_and_stop_at_today() {
    let percentiles = ["p50", "p95"];

    // Let a moving window hold a span from before the period, and a static line never
    let rows = spans_rows(&[("2026-09-30T12:00:00Z", 8), ("2026-10-01T12:00:00Z", 2)]);
    let period = |lines: &str| {
        cycle_report(
            &rows,
            json!({"period": "custom", "from": "2026-10-01", "to": "2026-10-03",
                "lines": lines, "window": "7"}),
        )
    };
    assert_eq!(
        line_values(&period("moving"), "2026-10-01", &percentiles),
        [json!(2.0), json!(8.0)]
    );
    assert_eq!(
        line_values(&period("static"), "2026-10-01", &percentiles),
        [json!(2.0), json!(2.0)]
    );

    // Give a day after today no value, in the week that runs past it
    let rows = spans_rows(&[("2026-10-10T12:00:00Z", 3)]);
    let built = cycle_report(&rows, json!({"lines": "static", "window": "7"}));
    assert_eq!(line_values(&built, "2026-10-12", &["p50"]), [json!(3.0)]);
    assert_eq!(line_values(&built, "2026-10-13", &["p50"]), [Value::Null]);
    assert_eq!(line_values(&built, "2026-10-18", &["p50"]), [Value::Null]);
    let average = cycle_report(&rows, json!({"lines": "average"}));
    assert_eq!(
        line_values(&average, "2026-10-13", &["mean"]),
        [Value::Null]
    );

    // Count a span that ends at 23:30 Chicago time on the day it ends there, not the next UTC day
    let rows = spans_rows(&[("2026-10-10T04:30:00Z", 3)]);
    let built = cycle_report(
        &rows,
        json!({"tz": "America/Chicago", "period": "custom", "from": "2026-10-09",
            "to": "2026-10-09", "lines": "moving"}),
    );
    assert_eq!(line_values(&built, "2026-10-09", &["p50"]), [json!(3.0)]);
}

#[test]
fn cycle_lead_query_should_refuse_a_window_outside_7_to_90_days() {
    let now = instant("2026-10-12T12:00:00Z");
    let refusal = |params: Value| {
        CycleQuery::new(&query_params(params), now)
            .expect_err("refused")
            .to_string()
    };

    // Refuse a window outside the bounds and one that is not a number
    for window in ["6", "91", "0", "-7", "week", "7.5"] {
        assert_eq!(
            refusal(json!({"window": window})),
            "window must be a number of days from 7 to 90",
            "{window}"
        );
    }

    // Accept both bounds and an empty window
    for window in ["7", "90", ""] {
        let params = query_params(json!({"window": window}));
        assert!(CycleQuery::new(&params, now).is_ok(), "{window}");
    }

    // Refuse lines that are none of the three
    assert_eq!(
        refusal(json!({"lines": "daily"})),
        "lines must be moving, static or average"
    );
}

#[test]
fn cycle_lead_weeks_should_follow_week_start() {
    // Build an empty report for a Chicago query
    let now = DateTime::parse_from_rfc3339("2026-11-03T18:00:00Z")
        .expect("now")
        .to_utc();
    let query =
        CycleQuery::new(&query_params(json!({"tz": "America/Chicago"})), now).expect("query");
    let rows = task_rows(&[]);

    // List the week starts the report gives for a week start
    let starts = |week_start| -> Vec<NaiveDate> {
        cycle_wire(&cycle_lead::build(&rows, &query, week_start).expect("report"))
            .weeks
            .iter()
            .map(|week| NaiveDate::parse_from_str(&week.0, "%Y-%m-%d").expect("day"))
            .collect()
    };

    // Check each week start gives twelve weeks that begin on its weekday
    for (week_start, weekday, last) in [
        (WeekStart::Sunday, Weekday::Sun, "2026-11-01"),
        (WeekStart::Monday, Weekday::Mon, "2026-11-02"),
    ] {
        let days = starts(week_start);
        assert_eq!(days.len(), 12);
        assert!(days.iter().all(|day| day.weekday() == weekday));
        assert_eq!(days[11].to_string(), last);
        assert!(
            days.windows(2)
                .all(|pair| (pair[1] - pair[0]).num_days() == 7)
        );
    }
}

#[tokio::test]
async fn cycle_lead_report_should_read_the_account_week_start() {
    let (_dir, fx) = fixture();
    let (record, raw) = new_api_token_record(&fx.user_id, "reader", AuthScope::Read, None);
    fx.db.create_api_token(&record).expect("token");
    let bearer = format!("Bearer {raw}");
    let uri = format!("/api/boards/{}/reports/cycle-lead?tz=UTC", fx.board_id);
    let last_start = |text: &str| -> Weekday {
        let json: Value = serde_json::from_str(text).expect("json");
        assert_eq!(json["weeks"].as_array().expect("weeks").len(), 12);
        assert_eq!(json["completed"], 0);
        NaiveDate::parse_from_str(
            json["weeks"][11]["start"].as_str().expect("start"),
            "%Y-%m-%d",
        )
        .expect("day")
        .weekday()
    };

    // Read the weeks under the default week start
    let (status, text) = get(&fx, &bearer, &uri).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(last_start(&text), Weekday::Sun);

    // Read the weeks again after the account moves its week start
    fx.db
        .update_settings_with(&fx.user_id, |settings| {
            settings.week_start = WeekStart::Monday;
        })
        .expect("settings");
    let (status, text) = get(&fx, &bearer, &uri).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(last_start(&text), Weekday::Mon);
}

#[tokio::test]
async fn cycle_lead_report_should_refuse_a_bad_zone_and_an_unknown_board() {
    let (_dir, fx) = fixture();

    // Make a reader token for the board
    let (record, raw) = new_api_token_record(&fx.user_id, "reader", AuthScope::Read, None);
    fx.db.create_api_token(&record).expect("token");
    let bearer = format!("Bearer {raw}");

    // Refuse a bad zone
    let uri = format!(
        "/api/boards/{}/reports/cycle-lead?tz=Mars/Olympus",
        fx.board_id
    );
    let (status, text) = get(&fx, &bearer, &uri).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");

    // Refuse an unknown board
    let (status, text) = get(&fx, &bearer, "/api/boards/nope/reports/cycle-lead").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{text}");
}

#[derive(Deserialize)]
struct TimeGolden {
    columns: Vec<Value>,
    tasks: Vec<Value>,
    boards: Vec<TimeBoardCase>,
    task_rows: Vec<TimeTaskCase>,
}

type StayWire = (i64, i64, bool);

type TimeRowWire = (
    String,
    String,
    BTreeMap<String, i64>,
    BTreeMap<String, Vec<StayWire>>,
);

#[derive(Deserialize)]
struct TimeBoardCase {
    now: i64,
    opts: Value,
    expected: TimeBoardWire,
}

#[derive(Debug, PartialEq, Deserialize)]
struct TimeBoardWire {
    columns: Vec<(String, String)>,
    rows: Vec<TimeRowWire>,
}

#[derive(Deserialize)]
struct TimeTaskCase {
    task: String,
    now: i64,
    expected: Vec<(String, String, i64, Vec<StayWire>)>,
}

#[derive(Deserialize)]
struct SeenStay {
    start: String,
    end: String,
    open: bool,
    ms: i64,
}

impl SeenStay {
    fn wire(self) -> StayWire {
        let (start, end) = (at_ms(&self.start), at_ms(&self.end));
        assert_eq!(self.ms, end - start);
        (start, end, self.open)
    }
}

#[derive(Deserialize)]
struct SeenColumn {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct SeenTaskTime {
    id: String,
    name: String,
    ms: BTreeMap<String, i64>,
    periods: BTreeMap<String, Vec<SeenStay>>,
}

#[derive(Deserialize)]
struct SeenBoard {
    columns: Vec<SeenColumn>,
    rows: Vec<SeenTaskTime>,
}

#[derive(Deserialize)]
struct SeenColumnTime {
    id: String,
    name: String,
    ms: i64,
    intervals: Vec<SeenStay>,
}

#[derive(Deserialize)]
struct SeenTaskRows {
    rows: Vec<SeenColumnTime>,
}

fn time_rows(golden: &TimeGolden) -> ReportRows {
    let columns = golden
        .columns
        .iter()
        .enumerate()
        .map(|(position, column)| {
            serde_json::from_value::<ColumnRow>(json!({
                "id": column["id"], "board_id": "board", "name": column["name"],
                "position": position, "wip_limit": null, "is_done": false,
                "former_names": column["former_names"],
            }))
            .expect("column")
        })
        .collect();
    ReportRows {
        columns,
        colors: Vec::new(),
        tasks: golden.tasks.iter().map(history_task).collect(),
        swimlanes: Vec::new(),
    }
}

fn time_query(opts: &Value, now: i64) -> TimeQuery {
    let mut params = json!({});
    if let Some(ids) = opts["columns"].as_array() {
        let ids: Vec<&str> = ids.iter().filter_map(Value::as_str).collect();
        params["columns"] = json!(ids.join(","));
    }
    if let Some(days) = opts["periodDays"].as_u64() {
        params["period"] = json!(days.to_string());
    }
    for key in ["color", "label"] {
        params[key] = opts[key].clone();
    }
    let now = DateTime::from_timestamp_millis(now).expect("now");
    TimeQuery::new(query_params(params), now).expect("query")
}

#[test]
fn time_in_column_report_should_match_the_js_golden() {
    let golden: TimeGolden = serde_json::from_str(TIME_GOLDEN).expect("golden");
    let rows = time_rows(&golden);
    for case in &golden.boards {
        let table = time_in_column::board_table(&rows, &time_query(&case.opts, case.now));
        let seen: SeenBoard =
            serde_json::from_value(serde_json::to_value(&table).expect("serialize"))
                .expect("board");
        let wire = TimeBoardWire {
            columns: seen
                .columns
                .into_iter()
                .map(|column| (column.id, column.name))
                .collect(),
            rows: seen
                .rows
                .into_iter()
                .map(|row| {
                    let periods = row
                        .periods
                        .into_iter()
                        .map(|(id, stays)| (id, stays.into_iter().map(SeenStay::wire).collect()))
                        .collect();
                    (row.id, row.name, row.ms, periods)
                })
                .collect(),
        };
        assert_eq!(wire, case.expected, "{} {}", case.now, case.opts);
    }
    assert_eq!(golden.boards.len(), 11);
}

#[test]
fn time_in_column_task_rows_should_match_the_js_golden() {
    let golden: TimeGolden = serde_json::from_str(TIME_GOLDEN).expect("golden");
    let rows = time_rows(&golden);
    for case in &golden.task_rows {
        let task = rows
            .tasks
            .iter()
            .find(|task| task.id == case.task)
            .expect("task");
        let query = time_query(&json!({}), case.now);
        let table = time_in_column::task_table(&rows.columns, task, &query);
        let seen: SeenTaskRows =
            serde_json::from_value(serde_json::to_value(&table).expect("serialize"))
                .expect("task rows");
        let wire: Vec<_> = seen
            .rows
            .into_iter()
            .map(|row| {
                (
                    row.id,
                    row.name,
                    row.ms,
                    row.intervals.into_iter().map(SeenStay::wire).collect(),
                )
            })
            .collect();
        assert_eq!(wire, case.expected, "{}", case.task);
    }
    assert_eq!(golden.task_rows.len(), 10);
}

fn fixed_now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-03-04T12:00:00Z")
        .expect("time")
        .to_utc()
}

#[test]
fn time_in_column_query_should_refuse_a_bad_period() {
    for bad in ["0", "soon", "-1", "36501", "this-month"] {
        let error =
            TimeQuery::new(query_params(json!({"period": bad})), fixed_now()).expect_err("period");
        assert_eq!(error.to_string(), "period must be all or a number of days");
    }
    for good in [json!({}), json!({"period": "all"}), json!({"period": "30"})] {
        assert!(TimeQuery::new(query_params(good), fixed_now()).is_ok());
    }
}

#[tokio::test]
async fn time_in_column_report_should_answer_a_board_and_one_task() {
    let (_dir, fx) = fixture();
    let (record, raw) = new_api_token_record(&fx.user_id, "reader", AuthScope::Read, None);
    fx.db.create_api_token(&record).expect("token");
    let bearer = format!("Bearer {raw}");
    let base = format!("/api/boards/{}/reports/time-in-column", fx.board_id);

    // Read the whole board
    let (status, text) = get(&fx, &bearer, &base).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["columns"][0]["name"], TEST_TODO_COLUMN);
    assert_eq!(json["rows"].as_array().expect("rows").len(), 2);

    // Read one task
    let (status, text) = get(&fx, &bearer, &format!("{base}?task={}", fx.task_id)).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["id"], fx.task_id.as_str());
    assert_eq!(json["name"], "One");
    assert_eq!(json["rows"][0]["name"], TEST_TODO_COLUMN);
    assert_eq!(json["rows"][0]["intervals"][0]["open"], true);

    // Refuse a missing task and a bad period
    let (status, text) = get(&fx, &bearer, &format!("{base}?task=missing")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{text}");
    let (status, text) = get(&fx, &bearer, &format!("{base}?period=soon")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");

    // Pass the label and column filters through the query
    let (status, text) = get(&fx, &bearer, &format!("{base}?label=missing")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["rows"].as_array().expect("rows").len(), 0);
    let (status, text) = get(&fx, &bearer, &format!("{base}?columns=missing")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["columns"].as_array().expect("columns").len(), 0);
}

#[tokio::test]
async fn time_in_column_report_should_not_show_a_task_of_another_board() {
    let (_dir, fx) = fixture();

    // Put a task on another board
    let other = fx
        .db
        .create_board(&fx.user_id, "Other")
        .expect("other board");
    let column = fx
        .db
        .create_column(&other, TEST_TODO_COLUMN, None)
        .expect("column");
    let elsewhere = fx
        .db
        .create_task(&column, None, "Elsewhere", 1, None)
        .expect("task");
    let (record, raw) = new_api_token_record(&fx.user_id, "reader", AuthScope::Read, None);
    fx.db.create_api_token(&record).expect("token");
    let bearer = format!("Bearer {raw}");

    // Ask for that task through this board
    let uri = format!(
        "/api/boards/{}/reports/time-in-column?task={elsewhere}",
        fx.board_id
    );
    let (status, text) = get(&fx, &bearer, &uri).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{text}");
}

const FLOW_FIXTURE: &str = include_str!("../../tests/golden/reports/flow_fixture.json");
const THROUGHPUT_GOLDEN: &str = include_str!("../../tests/golden/reports/throughput_golden.json");
const FLOW_GOLDEN: &str = include_str!("../../tests/golden/reports/cumulative_flow_golden.json");

#[must_use]
fn flow_rows() -> ReportRows {
    let fixture: Value = serde_json::from_str(FLOW_FIXTURE).expect("fixture");
    let list = |name: &str| fixture[name].as_array().expect("array").clone();

    // Read the columns, with the names they had before
    let columns = list("columns")
        .iter()
        .enumerate()
        .map(|(position, column)| {
            serde_json::from_value::<ColumnRow>(json!({
                "id": column["id"], "board_id": "board", "name": column["name"],
                "position": position, "wip_limit": null, "is_done": column["is_done"],
                "former_names": column["former_names"],
            }))
            .expect("column")
        })
        .collect();

    // Read the colors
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

    // Read the tasks with their history
    let tasks = list("tasks").iter().map(history_task).collect();
    ReportRows {
        columns,
        colors,
        tasks,
        swimlanes: Vec::new(),
    }
}

#[must_use]
fn instant(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text).expect("now").to_utc()
}

#[derive(Deserialize)]
struct ThroughputCase {
    now: String,
    week_start: WeekStart,
    query: Value,
    expected: Option<ThroughputWire>,
}

#[derive(Debug, PartialEq, Deserialize)]
struct ThroughputWire {
    matched: usize,
    starts: Vec<String>,
    values: Vec<f64>,
}

#[test]
fn throughput_report_should_match_the_js_golden() {
    // Replay each case and expect the old output, or a refusal where the old page refused
    let cases: Vec<ThroughputCase> = serde_json::from_str(THROUGHPUT_GOLDEN).expect("golden");
    let rows = flow_rows();
    let mut answered = 0;
    for case in &cases {
        let label = format!("{} {:?} {}", case.now, case.week_start, case.query);
        let query = ThroughputQuery::new(&query_params(case.query.clone()), instant(&case.now))
            .and_then(|query| throughput::build(&rows, &query, case.week_start));
        match (&case.expected, query) {
            (Some(expected), Ok(built)) => {
                let wire: ThroughputWire =
                    serde_json::from_value(serde_json::to_value(&built).expect("serialize"))
                        .expect("wire");
                assert_eq!(&wire, expected, "{label}");
                answered += 1;
            }
            (None, Err(_)) => {}
            (expected, built) => panic!("{label}: expected {expected:?}, got {built:?}"),
        }
    }

    // Keep the golden whole
    assert_eq!(cases.len(), 46);
    assert!(answered > 30);
}

#[derive(Deserialize)]
struct FlowCase {
    now: String,
    query: Value,
    expected: Option<FlowWire>,
}

#[derive(Debug, PartialEq, Deserialize)]
struct FlowWire {
    matched: usize,
    days: FlowDays,
    bands: Vec<FlowWireBand>,
}

#[derive(Debug, PartialEq, Deserialize)]
struct FlowDays {
    from: String,
    n: usize,
}

#[derive(Debug, PartialEq, Deserialize)]
struct FlowWireBand {
    key: String,
    name: String,
    counts: Vec<f64>,
}

#[derive(Deserialize)]
struct SeenFlow {
    matched: usize,
    days: Vec<String>,
    bands: Vec<FlowWireBand>,
}

#[test]
fn cumulative_flow_report_should_match_the_js_golden() {
    // Replay each case and expect the old output, or a refusal where the old page refused
    let cases: Vec<FlowCase> = serde_json::from_str(FLOW_GOLDEN).expect("golden");
    let rows = flow_rows();
    let mut answered = 0;
    for case in &cases {
        let label = format!("{} {}", case.now, case.query);
        let query = FlowQuery::new(&query_params(case.query.clone()), instant(&case.now))
            .and_then(|query| cumulative_flow::build(&rows, &query));
        match (&case.expected, query) {
            (Some(expected), Ok(built)) => {
                let seen: SeenFlow =
                    serde_json::from_value(serde_json::to_value(&built).expect("serialize"))
                        .expect("wire");
                let wire = FlowWire {
                    matched: seen.matched,
                    days: FlowDays {
                        from: seen.days[0].clone(),
                        n: seen.days.len(),
                    },
                    bands: seen.bands,
                };
                assert_eq!(&wire, expected, "{label}");
                answered += 1;
            }
            (None, Err(_)) => {}
            (expected, built) => panic!("{label}: expected {expected:?}, got {built:?}"),
        }
    }

    // Keep the golden whole
    assert_eq!(cases.len(), 26);
    assert_eq!(answered, 20);
}

#[test]
fn cumulative_flow_should_follow_a_column_by_id_through_a_rename() {
    let mut rows = flow_rows();
    rows.columns[1].name = "Building".to_string();
    let query = FlowQuery::new(
        &query_params(json!({"tz": "America/Chicago", "period": "30"})),
        instant("2026-11-03T18:00:00Z"),
    )
    .expect("query");
    let built = serde_json::to_value(cumulative_flow::build(&rows, &query).expect("build"))
        .expect("serialize");
    let doing = &built["bands"][1];
    assert_eq!(doing["key"], "doing");
    assert_eq!(doing["name"], "Building");
    let counts: Vec<f64> = serde_json::from_value(doing["counts"].clone()).expect("counts");
    let expected: [u8; 30] = [
        0, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    assert_eq!(counts, expected.map(f64::from));
}

#[test]
fn cumulative_flow_should_join_a_name_only_event_to_a_deleted_column_by_its_recorded_name() {
    let created = |column_id: Option<&str>, at: &str| {
        json!({"kind": "created", "detail": "Task created in Temp", "created_at": at,
            "column_id": column_id})
    };
    let moved = |at: &str| {
        json!({"kind": "moved", "detail": "Moved from Temp to To do", "created_at": at,
            "column_id": "todo"})
    };
    let task = |id: &str, column_id: Option<&str>, created_at: &str, moved_at: &str| {
        json!({"id": id, "column_id": "todo", "created_at": created_at,
            "history": [created(column_id, created_at), moved(moved_at)]})
    };
    let mut rows = flow_rows();
    rows.tasks = [
        task(
            "named",
            None,
            "2026-11-01T12:00:00Z",
            "2026-11-02T12:00:00Z",
        ),
        task(
            "by-id",
            Some("temp"),
            "2026-11-01T13:00:00Z",
            "2026-11-02T13:00:00Z",
        ),
    ]
    .iter()
    .map(history_task)
    .collect();
    let query = FlowQuery::new(
        &query_params(json!({"tz": "America/Chicago", "period": "7"})),
        instant("2026-11-03T18:00:00Z"),
    )
    .expect("query");
    let built = serde_json::to_value(cumulative_flow::build(&rows, &query).expect("build"))
        .expect("serialize");
    let keys: Vec<&str> = built["bands"]
        .as_array()
        .expect("bands")
        .iter()
        .filter_map(|band| band["key"].as_str())
        .collect();
    assert_eq!(keys, ["todo", "doing", "review", "done", "temp"]);
    assert_eq!(built["bands"][4]["name"], "Temp");
    assert_eq!(
        built["bands"][4]["counts"],
        json!([0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0])
    );
}

fn to_columns_rows() -> ReportRows {
    // Build the board's columns, one named with " to "
    let columns = [
        ("todo", "To-do"),
        ("back", "Back to work"),
        ("done", "Done"),
    ]
    .iter()
    .enumerate()
    .map(|(position, (id, name))| {
        serde_json::from_value::<ColumnRow>(json!({
            "id": id, "board_id": "board", "name": name, "position": position,
            "wip_limit": null, "is_done": *id == "done", "former_names": [],
        }))
        .expect("column")
    })
    .collect();

    // Record a name-only move into that column and one out of it
    let task = json!({"id": "named", "column_id": "done", "created_at": "2026-11-01T12:00:00Z",
    "history": [
        {"kind": "created", "detail": "Task created in To-do",
            "created_at": "2026-11-01T12:00:00Z"},
        {"kind": "moved", "detail": "Moved from To-do to Back to work",
            "created_at": "2026-11-02T12:00:00Z"},
        {"kind": "moved", "detail": "Moved from Back to work to Done",
            "created_at": "2026-11-03T12:00:00Z"},
    ]});

    // Wrap them in report rows
    ReportRows {
        columns,
        colors: Vec::new(),
        tasks: vec![history_task(&task)],
        swimlanes: Vec::new(),
    }
}

#[test]
fn time_in_column_should_credit_a_name_only_move_into_a_column_named_with_to() {
    // Build the task's time table
    let rows = to_columns_rows();
    let query = time_query(&json!({}), at_ms("2026-11-03T18:00:00Z"));
    let table = time_in_column::task_table(&rows.columns, &rows.tasks[0], &query);
    let seen: SeenTaskRows =
        serde_json::from_value(serde_json::to_value(&table).expect("serialize")).expect("rows");

    // Expect the stay in Back to work and none in a column named work
    let hour = 3_600_000;
    let rows: Vec<(String, String, i64)> = seen
        .rows
        .into_iter()
        .map(|row| (row.id, row.name, row.ms))
        .collect();
    assert_eq!(
        rows,
        [
            ("todo".to_string(), "To-do".to_string(), 24 * hour),
            ("back".to_string(), "Back to work".to_string(), 24 * hour),
            ("done".to_string(), "Done".to_string(), 6 * hour),
        ]
    );
}

#[test]
fn cumulative_flow_should_join_a_name_only_move_into_a_column_named_with_to() {
    // Build the flow over the week
    let rows = to_columns_rows();
    let query = FlowQuery::new(
        &query_params(json!({"tz": "America/Chicago", "period": "7"})),
        instant("2026-11-03T18:00:00Z"),
    )
    .expect("query");
    let built = serde_json::to_value(cumulative_flow::build(&rows, &query).expect("build"))
        .expect("serialize");
    let keys: Vec<&str> = built["bands"]
        .as_array()
        .expect("bands")
        .iter()
        .filter_map(|band| band["key"].as_str())
        .collect();

    // Expect the board's columns as the only bands, with the count on Back to work
    assert_eq!(keys, ["todo", "back", "done"]);
    assert_eq!(built["bands"][1]["name"], "Back to work");
    assert_eq!(
        built["bands"][1]["counts"],
        json!([0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0])
    );
}

#[test]
fn destination_should_prefer_known_column_names_over_the_last_split() {
    let moved = |detail: &str| -> TaskEvent {
        serde_json::from_value(json!({
            "id": "event", "kind": "moved", "detail": detail, "actor": "test",
            "created_at": "2026-11-02T12:00:00Z",
        }))
        .expect("event")
    };
    let known = |names: &'static [&'static str]| move |name: &str| names.contains(&name);

    // Take the earliest split whose destination alone is known
    let event = moved("Moved from Gone to Back to work");
    let got = time_in_column::destination(&event, known(&["Back to work"]));
    assert_eq!(got, Some("Back to work"));

    // Take a split with both names known over an earlier one with an unknown origin
    let event = moved("Moved from Gone to A to Done");
    let got = time_in_column::destination(&event, known(&["Gone to A", "Done", "A to Done"]));
    assert_eq!(got, Some("Done"));

    // Fall back to the last split when no name is known
    let event = moved("Moved from Gone to Back to Lost");
    let got = time_in_column::destination(&event, known(&[]));
    assert_eq!(got, Some("Lost"));
}

#[test]
fn throughput_and_flow_queries_should_refuse_a_bad_request() {
    let now = instant("2026-11-03T18:00:00Z");
    let both = [
        json!({"value_type": "nothing"}),
        json!({"period": "soon"}),
        json!({"period": "0"}),
        json!({"period": "custom", "from": "2026-11-04", "to": "2026-11-05"}),
        json!({"period": "custom", "from": "2020-01-01", "to": "2026-11-01"}),
        json!({"labels": "not json"}),
        json!({"label_mode": "xor"}),
        json!({"tz": "Mars/Olympus"}),
    ];
    for params in both {
        assert!(
            ThroughputQuery::new(&query_params(params.clone()), now).is_err(),
            "throughput {params}"
        );
        assert!(
            FlowQuery::new(&query_params(params.clone()), now).is_err(),
            "flow {params}"
        );
    }
    let error =
        ThroughputQuery::new(&query_params(json!({"group": "decade"})), now).expect_err("group");
    assert_eq!(
        error.to_string(),
        "group must be day, week, 2w, 3w, 4w or month"
    );
}

#[tokio::test]
async fn throughput_and_flow_reports_should_answer_over_the_api() {
    let (_dir, fx) = fixture();
    let (record, raw) = new_api_token_record(&fx.user_id, "reader", AuthScope::Read, None);
    fx.db.create_api_token(&record).expect("token");
    let bearer = format!("Bearer {raw}");
    let base = format!("/api/boards/{}/reports", fx.board_id);

    // Put a task on another board, which neither report may count
    let other = fx
        .db
        .create_board(&fx.user_id, "Other")
        .expect("other board");
    let column = fx
        .db
        .create_column(&other, TEST_TODO_COLUMN, None)
        .expect("column");
    fx.db
        .create_task(&column, None, "Elsewhere", 1, None)
        .expect("task");

    // Count the two tasks of the board
    let (status, text) = get(&fx, &bearer, &format!("{base}/throughput?group=week")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["board_tasks"], 2);
    assert_eq!(json["group"], "week");
    assert_eq!(
        json["values"].as_array().expect("values").last(),
        Some(&json!(2.0))
    );

    let (status, text) = get(&fx, &bearer, &format!("{base}/cumulative-flow?period=7")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["days"].as_array().expect("days").len(), 7);
    assert_eq!(json["bands"][0]["name"], TEST_TODO_COLUMN);
    assert_eq!(json["bands"][0]["counts"][6], 2.0);

    // Refuse a bad group and a bad value type
    let (status, text) = get(&fx, &bearer, &format!("{base}/throughput?group=decade")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    let (status, text) = get(
        &fx,
        &bearer,
        &format!("{base}/cumulative-flow?value_type=x"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
}

const BURNDOWN_GOLDEN: &str = include_str!("../../tests/golden/reports/burndown_golden.json");
const MONTE_CARLO_GOLDEN: &str = include_str!("../../tests/golden/reports/monte_carlo_golden.json");

#[derive(Deserialize)]
struct BurndownCase {
    now: String,
    query: Value,
    expected: Option<BurndownWire>,
}

#[derive(Debug, PartialEq, Deserialize)]
struct BurndownWire {
    matched: usize,
    days: BurndownDays,
    counts: Vec<(f64, usize)>,
    projection: BurndownProjection,
}

#[derive(Debug, PartialEq, Deserialize)]
struct BurndownDays {
    from: String,
    last: String,
    n: usize,
}

#[derive(Debug, PartialEq, Deserialize)]
struct BurndownProjection {
    n: usize,
    every_tenth: Vec<(usize, f64)>,
}

#[derive(Deserialize)]
struct SeenBurndown {
    matched: usize,
    days: Vec<String>,
    counts: Vec<f64>,
    projection: Vec<f64>,
}

#[must_use]
fn runs<T: PartialEq + Copy>(values: &[T]) -> Vec<(T, usize)> {
    let mut out: Vec<(T, usize)> = Vec::new();
    for value in values {
        match out.last_mut() {
            Some((last, count)) if last == value => *count += 1,
            _ => out.push((*value, 1)),
        }
    }
    out
}

#[test]
fn burndown_report_should_match_the_js_golden() {
    // Replay each case and expect the old output, or a refusal where the old page refused
    let cases: Vec<BurndownCase> = serde_json::from_str(BURNDOWN_GOLDEN).expect("golden");
    let rows = flow_rows();
    let mut answered = 0;
    for case in &cases {
        let label = format!("{} {}", case.now, case.query);
        let query = BurndownQuery::new(&query_params(case.query.clone()), instant(&case.now));
        match (&case.expected, query) {
            (Some(expected), Ok(query)) => {
                let built = burndown::build(&rows, &query);
                let seen: SeenBurndown =
                    serde_json::from_value(serde_json::to_value(&built).expect("serialize"))
                        .expect("wire");
                let wire = BurndownWire {
                    matched: seen.matched,
                    days: BurndownDays {
                        from: seen.days[0].clone(),
                        last: seen.days[seen.days.len() - 1].clone(),
                        n: seen.days.len(),
                    },
                    counts: runs(&seen.counts),
                    projection: BurndownProjection {
                        n: seen.projection.len(),
                        every_tenth: seen
                            .projection
                            .iter()
                            .copied()
                            .enumerate()
                            .filter(|(at, _)| at % 10 == 0 || at + 1 == seen.projection.len())
                            .collect(),
                    },
                };
                assert_eq!(&wire, expected, "{label}");
                answered += 1;
            }
            (None, Err(_)) => {}
            (expected, built) => panic!("{label}: expected {expected:?}, got {built:?}"),
        }
    }

    // Keep the golden whole
    assert_eq!(cases.len(), 36);
    assert!(answered > 30);
}

#[derive(Deserialize)]
struct MonteCarloGolden {
    cases: Vec<MonteCarloCase>,
    picks: Vec<PickCase>,
}

#[derive(Deserialize)]
struct MonteCarloCase {
    now: String,
    query: Value,
    expected: Option<BasisWire>,
}

#[derive(Debug, PartialEq, Deserialize)]
struct BasisWire {
    matched: usize,
    from: String,
    n: usize,
    counts: Vec<(u32, usize)>,
    board_count: usize,
}

#[derive(Deserialize)]
struct SeenBasis {
    matched: usize,
    board_count: usize,
    basis: SeenBasisDays,
}

#[derive(Deserialize)]
struct SeenBasisDays {
    from: String,
    counts: Vec<u32>,
}

#[derive(Deserialize)]
struct PickCase {
    days: Vec<String>,
    percentiles: Vec<(u8, String)>,
    histogram: Value,
}

#[test]
fn monte_carlo_basis_should_match_the_js_golden() {
    // Replay each basis and expect the old counts, or a refusal where the old page refused
    let golden: MonteCarloGolden = serde_json::from_str(MONTE_CARLO_GOLDEN).expect("golden");
    let rows = flow_rows();
    let mut answered = 0;
    for case in &golden.cases {
        let label = format!("{} {}", case.now, case.query);
        let query = MonteCarloQuery::new(&query_params(case.query.clone()), instant(&case.now));
        match (&case.expected, query) {
            (Some(expected), Ok(query)) => {
                let built = monte_carlo::build(&rows, &query);
                let seen: SeenBasis =
                    serde_json::from_value(serde_json::to_value(&built).expect("serialize"))
                        .expect("wire");
                let wire = BasisWire {
                    matched: seen.matched,
                    from: seen.basis.from,
                    n: seen.basis.counts.len(),
                    counts: runs(&seen.basis.counts),
                    board_count: seen.board_count,
                };
                assert_eq!(&wire, expected, "{label}");
                answered += 1;
            }
            (None, Err(_)) => {}
            (expected, built) => panic!("{label}: expected {expected:?}, got {built:?}"),
        }
    }

    // Pick the percentiles and bucket the days as the old page did
    for pick in &golden.picks {
        let days: Vec<NaiveDate> = pick.days.iter().map(|day| day_of(day)).collect();
        let seen: Vec<(u8, String)> = [95, 85, 70, 50]
            .iter()
            .filter_map(|&p| {
                monte_carlo::percentile(&days, p).map(|day| (p, day.format("%Y-%m-%d").to_string()))
            })
            .collect();
        assert_eq!(seen, pick.percentiles, "{:?}", pick.days);
        let histogram = serde_json::to_value(monte_carlo::histogram(&days).expect("histogram"))
            .expect("serialize");
        assert_eq!(histogram, pick.histogram, "{:?}", pick.days);
    }

    // Keep the golden whole
    assert_eq!(golden.cases.len(), 42);
    assert_eq!(golden.picks.len(), 6);
    assert!(answered > 35);
}

#[must_use]
fn day_of(text: &str) -> NaiveDate {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").expect("day")
}

#[must_use]
fn monte_carlo_of(rows: &ReportRows, now: &str, params: Value) -> Value {
    let query = MonteCarloQuery::new(&query_params(params), instant(now)).expect("query");
    serde_json::to_value(monte_carlo::build(rows, &query)).expect("serialize")
}

#[test]
fn monte_carlo_should_repeat_for_a_seed() {
    // Run one seed twice and another seed once
    let rows = flow_rows();
    let now = "2026-11-03T18:00:00Z";
    let params =
        |seed: &str| json!({"tz": "America/Chicago", "period": "60", "tasks": "20", "seed": seed});
    let first = monte_carlo_of(&rows, now, params("7"));
    let again = monte_carlo_of(&rows, now, params("7"));
    let other = monte_carlo_of(&rows, now, params("8"));

    // Repeat byte for byte for one seed and differ for another
    assert_eq!(
        serde_json::to_string(&first).expect("text"),
        serde_json::to_string(&again).expect("text")
    );
    assert_ne!(first["forecast"], other["forecast"]);
    assert_eq!(first["basis"], other["basis"]);

    // Echo the seed and answer with percentiles and a histogram, not raw dates
    assert_eq!(first["forecast"]["seed"], 7);
    assert_eq!(other["forecast"]["seed"], 8);
    assert_eq!(first["forecast"]["runs"], 10_000);
    assert_eq!(
        first["forecast"]["percentiles"]
            .as_array()
            .expect("list")
            .len(),
        4
    );
    let buckets: u64 = first["forecast"]["histogram"]["buckets"]
        .as_array()
        .expect("buckets")
        .iter()
        .filter_map(Value::as_u64)
        .sum();
    assert_eq!(buckets, 10_000);

    // Default the seed to 0
    let default = monte_carlo_of(
        &rows,
        now,
        json!({"tz": "America/Chicago", "period": "60", "tasks": "20"}),
    );
    assert_eq!(default["forecast"]["seed"], 0);
    assert_eq!(
        default["forecast"],
        monte_carlo_of(&rows, now, params("0"))["forecast"]
    );
}

#[must_use]
fn steady_rows(per_day: usize) -> ReportRows {
    let mut rows = flow_rows();
    rows.tasks = (0..10)
        .flat_map(|day| (0..per_day).map(move |n| (day, n)))
        .map(|(day, n)| {
            history_task(&json!({
                "id": format!("t{day}-{n}"), "column_id": "done",
                "created_at": "2026-10-01T12:00:00Z",
                "history": [{"kind": "moved", "detail": "Moved from To do to Done",
                    "created_at": format!("2026-10-{:02}T12:00:00Z", 22 + day),
                    "column_id": "done"}],
            }))
        })
        .collect();
    rows
}

#[test]
fn monte_carlo_should_forecast_a_constant_rate_exactly() {
    for (per_day, days) in [(1_u64, 25_u64), (2, 13), (3, 9), (5, 5)] {
        let rows = steady_rows(usize::try_from(per_day).expect("small"));
        let built = monte_carlo_of(
            &rows,
            "2026-10-31T18:00:00Z",
            json!({"tz": "UTC", "period": "10", "tasks": "25", "start": "2026-11-01", "seed": "3"}),
        );

        // Count the arrivals of every day of the period
        assert_eq!(built["total"], per_day * 10);
        assert_eq!(built["basis"]["from"], "2026-10-22");

        // Finish every run on the same day, whatever the draws
        let finish = (day_of("2026-11-01") + chrono::Days::new(days))
            .format("%Y-%m-%d")
            .to_string();
        let forecast = &built["forecast"];
        for percentile in forecast["percentiles"].as_array().expect("percentiles") {
            assert_eq!(percentile["date"], finish, "{per_day} a day");
        }
        assert_eq!(forecast["histogram"]["first"], finish);
        assert_eq!(forecast["histogram"]["buckets"], json!([10_000]));
    }
}

#[test]
fn monte_carlo_should_spread_runs_over_an_uneven_basis() {
    // Land all ten arrivals of a ten day period on its last day, so a run finishes the single task
    // on the first simulated day that draws that day, one in ten
    let mut rows = flow_rows();
    rows.tasks = (0..10)
        .map(|n| {
            history_task(&json!({
                "id": format!("t{n}"), "column_id": "done",
                "created_at": "2026-10-01T12:00:00Z",
                "history": [{"kind": "moved", "detail": "Moved from To do to Done",
                    "created_at": "2026-10-31T12:00:00Z", "column_id": "done"}],
            }))
        })
        .collect();
    let built = monte_carlo_of(
        &rows,
        "2026-10-31T18:00:00Z",
        json!({"tz": "UTC", "period": "10", "tasks": "1", "start": "2026-11-01", "seed": "11"}),
    );
    assert_eq!(built["total"], 10);
    let forecast = &built["forecast"];

    // Order the dates from the least likely to the most
    let start = day_of("2026-11-01");
    let dates: Vec<NaiveDate> = forecast["percentiles"]
        .as_array()
        .expect("percentiles")
        .iter()
        .map(|percentile| day_of(percentile["date"].as_str().expect("date")))
        .collect();
    assert_eq!(dates.len(), 4);
    assert!(dates.is_sorted_by(|a, b| a >= b), "{dates:?}");

    // Follow the geometric spread: a median near day 7 and a 95th percentile near day 29
    let offset = |day: NaiveDate| (day - start).num_days();
    assert!((6..=8).contains(&offset(dates[3])), "{dates:?}");
    assert!((27..=31).contains(&offset(dates[0])), "{dates:?}");

    // Put a tenth of the runs on the first day and account for every run
    let histogram = &forecast["histogram"];
    assert_eq!(histogram["first"], "2026-11-02");
    let buckets: Vec<u64> = histogram["buckets"]
        .as_array()
        .expect("buckets")
        .iter()
        .filter_map(Value::as_u64)
        .collect();
    assert_eq!(buckets.iter().sum::<u64>(), 10_000);
    assert!((900..=1100).contains(&buckets[0]), "{buckets:?}");
    assert!(buckets[0] > buckets[5], "{buckets:?}");

    // Pin the seed so a change to the generator or the draw shows up
    assert_eq!(
        forecast["percentiles"],
        json!([
            {"probability": 95, "date": "2026-11-30"},
            {"probability": 85, "date": "2026-11-19"},
            {"probability": 70, "date": "2026-11-13"},
            {"probability": 50, "date": "2026-11-08"},
        ])
    );
}

#[test]
fn monte_carlo_should_forecast_only_with_tasks_and_enough_arrivals() {
    let rows = flow_rows();
    let now = "2026-11-03T18:00:00Z";
    let at = |params: Value| monte_carlo_of(&rows, now, params);

    // Skip the forecast without a task count
    let built = at(json!({"tz": "America/Chicago", "period": "60"}));
    assert!(built["forecast"].is_null());
    assert_eq!(built["total"], 10);

    // Skip it when the period holds fewer than 5 arrivals
    let built = at(json!({"tz": "America/Chicago", "period": "7", "tasks": "5"}));
    assert!(built["forecast"].is_null());
    assert_eq!(built["total"], 2);

    // Take the task count from the board when asked
    let built = at(
        json!({"tz": "America/Chicago", "period": "60", "tasks": "board",
        "count_column": "todo"}),
    );
    assert_eq!(built["board_count"], 2);
    assert_eq!(built["forecast"]["tasks"], 2);

    // Skip it when the board count is 0
    let built = at(
        json!({"tz": "America/Chicago", "period": "60", "tasks": "board",
        "count_column": "todo", "count_label": "absent"}),
    );
    assert_eq!(built["board_count"], 0);
    assert!(built["forecast"].is_null());

    // Cap a run at 1825 days
    let built = at(
        json!({"tz": "America/Chicago", "period": "60", "tasks": "10000",
        "start": "2026-11-03", "runs": "50"}),
    );
    assert_eq!(built["forecast"]["percentiles"][0]["date"], "2031-11-02");
}

#[test]
fn burndown_and_monte_carlo_queries_should_refuse_a_bad_request() {
    // List the bad burndown requests
    let now = instant("2026-11-03T18:00:00Z");
    let burndown = [
        json!({}),
        json!({"start": "2026-11-04"}),
        json!({"start": "2023-11-03"}),
        json!({"start": "soon"}),
        json!({"start": "2026-10-01", "basis": "0"}),
        json!({"start": "2026-10-01", "basis": "1096"}),
        json!({"start": "2026-10-01", "basis": "many"}),
        json!({"start": "2026-10-01", "columns": ""}),
        json!({"start": "2026-10-01", "value_type": "nothing"}),
        json!({"start": "2026-10-01", "label_mode": "xor"}),
        json!({"start": "2026-10-01", "labels": "not json"}),
        json!({"start": "2026-10-01", "tz": "Mars/Olympus"}),
    ];

    // Refuse every bad burndown request
    for params in burndown {
        assert!(
            BurndownQuery::new(&query_params(params.clone()), now).is_err(),
            "burndown {params}"
        );
    }
    let burndown_reasons = [
        (
            json!({"start": "2026-11-04"}),
            "start must be on or before today",
        ),
        (
            json!({"start": "2023-11-03"}),
            "start must be within the last 3 years",
        ),
        (
            json!({"start": "soon"}),
            "start must be a day as YYYY-MM-DD",
        ),
        (
            json!({"start": "2026-10-01", "basis": "0"}),
            "basis must be a number of days",
        ),
        (
            json!({"start": "2026-10-01", "basis": "1096"}),
            "basis must be a number of days",
        ),
        (
            json!({"start": "2026-10-01", "columns": ""}),
            "columns must name at least one column",
        ),
    ];
    for (params, reason) in burndown_reasons {
        let error = BurndownQuery::new(&query_params(params.clone()), now).expect_err("refused");
        assert_eq!(error.to_string(), reason, "burndown {params}");
    }

    // Accept the edge of every limit
    for params in [
        json!({"start": "2026-10-01", "basis": "1"}),
        json!({"start": "2026-10-01", "basis": "1095"}),
        json!({"start": "2023-11-04"}),
        json!({"start": "2026-11-03"}),
    ] {
        assert!(
            BurndownQuery::new(&query_params(params.clone()), now).is_ok(),
            "burndown {params}"
        );
    }
    let monte_carlo = [
        json!({"period": "soon"}),
        json!({"period": "0"}),
        json!({"period": "3661"}),
        json!({"period": "custom"}),
        json!({"period": "custom", "from": "2026-10-05", "to": "2026-10-01"}),
        json!({"period": "custom", "from": "2026-11-04", "to": "2026-11-05"}),
        json!({"period": "custom", "from": "2016-01-01", "to": "2026-11-03"}),
        json!({"start": "soon"}),
        json!({"tasks": "0"}),
        json!({"tasks": "10001"}),
        json!({"tasks": "many"}),
        json!({"seed": "-1"}),
        json!({"seed": "one"}),
        json!({"runs": "0"}),
        json!({"runs": "10001"}),
        json!({"tz": "Mars/Olympus"}),
    ];

    // Refuse every bad Monte Carlo request
    for params in monte_carlo {
        assert!(
            MonteCarloQuery::new(&query_params(params.clone()), now).is_err(),
            "monte carlo {params}"
        );
    }
    let monte_carlo_reasons = [
        (
            json!({"period": "soon"}),
            "period must be a number of days, 6m, 12m or custom",
        ),
        (
            json!({"period": "3661"}),
            "period must be a number of days, 6m, 12m or custom",
        ),
        (
            json!({"tasks": "0"}),
            "tasks must be a number from 1 to 10000 or board",
        ),
        (
            json!({"tasks": "10001"}),
            "tasks must be a number from 1 to 10000 or board",
        ),
        (json!({"seed": "-1"}), "seed must be a whole number"),
        (
            json!({"runs": "0"}),
            "runs must be a number from 1 to 10000",
        ),
        (
            json!({"runs": "10001"}),
            "runs must be a number from 1 to 10000",
        ),
    ];
    for (params, reason) in monte_carlo_reasons {
        let error = MonteCarloQuery::new(&query_params(params.clone()), now).expect_err("refused");
        assert_eq!(error.to_string(), reason, "monte carlo {params}");
    }

    // Accept the edge of every limit
    for params in [
        json!({"period": "3660"}),
        json!({"tasks": "1"}),
        json!({"tasks": "10000"}),
        json!({"runs": "1"}),
        json!({"runs": "10000"}),
        json!({"seed": "18446744073709551615"}),
    ] {
        assert!(
            MonteCarloQuery::new(&query_params(params.clone()), now).is_ok(),
            "monte carlo {params}"
        );
    }
}

#[tokio::test]
async fn burndown_and_monte_carlo_reports_should_answer_over_the_api() {
    let (_dir, fx) = fixture();
    let (record, raw) = new_api_token_record(&fx.user_id, "reader", AuthScope::Read, None);
    fx.db.create_api_token(&record).expect("token");
    let bearer = format!("Bearer {raw}");
    let base = format!("/api/boards/{}/reports", fx.board_id);
    let start = (Utc::now().date_naive() - chrono::Days::new(2)).format("%Y-%m-%d");

    // Chart the two tasks of the board from two days back
    let (status, text) = get(
        &fx,
        &bearer,
        &format!("{base}/burndown?tz=UTC&start={start}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["board_tasks"], 2);
    assert_eq!(json["matched"], 2);
    assert_eq!(json["value_type"], "count");
    let counts = json["counts"].as_array().expect("counts").len();
    assert!((3..=4).contains(&counts), "{text}");
    assert!(
        json["days"].as_array().expect("days").len() >= counts,
        "{text}"
    );
    assert_eq!(json["days"][0], start.to_string());

    // Count the open tasks of the board for the forecast
    let (status, text) = get(
        &fx,
        &bearer,
        &format!("{base}/monte-carlo?tz=UTC&period=7&tasks=board"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["board_count"], 2);
    assert_eq!(json["basis"]["counts"].as_array().expect("counts").len(), 7);
    assert!(json["forecast"].is_null());

    // Refuse a missing start and a bad number of runs
    for refused in ["burndown", "monte-carlo?runs=0", "burndown?start=soon"] {
        let (status, text) = get(&fx, &bearer, &format!("{base}/{refused}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}: {text}");
    }
}

#[tokio::test]
async fn board_reports_should_leave_epics_out_of_every_count() {
    let (_dir, fx) = fixture();
    let (record, raw) = new_api_token_record(&fx.user_id, "reader", AuthScope::Read, None);
    fx.db.create_api_token(&record).expect("token");
    let bearer = format!("Bearer {raw}");
    let base = format!("/api/boards/{}/reports", fx.board_id);
    let start = (Utc::now().date_naive() - chrono::Days::new(2)).format("%Y-%m-%d");
    make_epic(&fx.db, &[&fx.task_id]);

    // Match only the plain task in the task count
    let (status, text) = get(
        &fx,
        &bearer,
        &format!("{base}/task-count?tz=UTC&group=color&period=30"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["matched"], 1);

    // Count only the plain task in throughput
    let (status, text) = get(&fx, &bearer, &format!("{base}/throughput?group=week")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["board_tasks"], 1);

    // Put only the plain task in the cumulative flow band
    let (status, text) = get(&fx, &bearer, &format!("{base}/cumulative-flow?period=7")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["board_tasks"], 1);
    assert_eq!(json["bands"][0]["counts"][6], 1.0);

    // Chart only the plain task in the burndown
    let (status, text) = get(
        &fx,
        &bearer,
        &format!("{base}/burndown?tz=UTC&start={start}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["board_tasks"], 1);
    assert_eq!(json["matched"], 1);

    // Forecast from only the plain task in the Monte Carlo report
    let (status, text) = get(
        &fx,
        &bearer,
        &format!("{base}/monte-carlo?tz=UTC&period=7&tasks=board"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["board_tasks"], 1);
    assert_eq!(json["board_count"], 1);
}

#[tokio::test]
async fn time_in_column_should_still_answer_for_an_epic() {
    let (_dir, fx) = fixture();
    let (record, raw) = new_api_token_record(&fx.user_id, "reader", AuthScope::Read, None);
    fx.db.create_api_token(&record).expect("token");
    let bearer = format!("Bearer {raw}");
    make_epic(&fx.db, &[&fx.task_id]);

    let uri = format!(
        "/api/boards/{}/reports/time-in-column?task={}",
        fx.board_id, fx.task_id
    );
    let (status, text) = get(&fx, &bearer, &uri).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["id"], fx.task_id.as_str());
    assert_eq!(json["rows"][0]["name"], TEST_TODO_COLUMN);
    assert_eq!(json["rows"][0]["intervals"][0]["open"], true);
}

const DUE_GOLDEN: &str = include_str!("../../tests/golden/reports/due_date_golden.json");
const TIMELINE_GOLDEN: &str = include_str!("../../tests/golden/reports/timeline_golden.json");

#[derive(Deserialize)]
struct DueGolden {
    tasks: Vec<Value>,
    cases: Vec<DueCase>,
}

#[derive(Deserialize)]
struct DueCase {
    now: String,
    tasks: (usize, usize),
    rows: Vec<(String, i64, String, bool)>,
}

#[derive(Deserialize)]
struct SeenDue {
    rows: Vec<SeenDueRow>,
}

#[derive(Deserialize)]
struct SeenDueRow {
    name: String,
    due_at: String,
    completed_at: Option<String>,
    status: String,
}

#[must_use]
fn golden_tasks(tasks: &[Value]) -> Vec<TaskRow> {
    tasks
        .iter()
        .map(|task| {
            let mut task = task.clone();
            task["history"] = json!([]);
            task["created_at"] = json!("2026-01-01T00:00:00Z");
            history_task(&task)
        })
        .collect()
}

#[test]
fn due_date_report_should_match_the_js_golden() {
    // Replay each case and expect the rows the old page classified
    let golden: DueGolden = serde_json::from_str(DUE_GOLDEN).expect("golden");
    for case in &golden.cases {
        let rows = ReportRows {
            columns: Vec::new(),
            colors: Vec::new(),
            tasks: golden_tasks(&golden.tasks[case.tasks.0..case.tasks.1]),
            swimlanes: Vec::new(),
        };
        let now = instant(&case.now);
        let params =
            query_params(json!({"period": "custom", "from": "2026-10-01", "to": "2027-12-31"}));
        let query = DueDateQuery::new(&params, now).expect("query");
        let built = due_date::build(&rows, &query, WeekStart::Monday).expect("report");
        let seen: SeenDue =
            serde_json::from_value(serde_json::to_value(&built).expect("serialize")).expect("wire");
        let wire: Vec<(String, i64, String, bool)> = seen
            .rows
            .iter()
            .map(|row| {
                (
                    row.name.clone(),
                    at_ms(&row.due_at),
                    row.status.clone(),
                    row.completed_at.is_some(),
                )
            })
            .collect();
        assert_eq!(wire, case.rows, "{}", case.now);
    }

    // Keep the golden whole
    assert_eq!(golden.cases.len(), 4);
    assert_eq!(golden.cases[0].rows.len(), 19);
}

#[must_use]
fn due_report(rows: &ReportRows, params: Value) -> Value {
    let query =
        DueDateQuery::new(&query_params(params), instant("2026-11-04T12:00:00Z")).expect("query");
    let built = due_date::build(rows, &query, WeekStart::Monday).expect("report");
    serde_json::to_value(built).expect("serialize")
}

#[test]
fn due_date_report_should_give_on_time_and_overdue_shares_per_group() {
    // Put four tasks due in one week and one due today, with a due date, completion and flag each
    let task = |id: &str, due: &str, done: Value, marked: bool| {
        history_task(&json!({
            "id": id, "column_id": "todo", "created_at": "2026-10-01T12:00:00Z",
            "due_at": due, "completed_at": done, "due_done": marked, "history": [],
        }))
    };
    let mut rows = flow_rows();
    rows.tasks = vec![
        task(
            "on_time",
            "2026-10-27T12:00:00Z",
            json!("2026-10-27T10:00:00Z"),
            false,
        ),
        task(
            "late",
            "2026-10-28T12:00:00Z",
            json!("2026-10-30T10:00:00Z"),
            false,
        ),
        task("overdue", "2026-10-29T12:00:00Z", Value::Null, false),
        task("marked", "2026-10-30T12:00:00Z", Value::Null, true),
        task("upcoming", "2026-11-04T18:00:00Z", Value::Null, false),
        task("outside", "2026-09-01T12:00:00Z", Value::Null, false),
    ];

    // Group the tasks due in the last 30 days by the weeks that start on Monday
    let built = due_report(&rows, json!({"period": "30"}));
    let wire: Vec<(String, u64, Value, Value)> = built["groups"]
        .as_array()
        .expect("groups")
        .iter()
        .map(|group| {
            (
                group["start"].as_str().expect("start").to_owned(),
                group["due"].as_u64().expect("due"),
                group["on_time"].clone(),
                group["overdue"].clone(),
            )
        })
        .collect();
    let empty = |start: &str| (start.to_owned(), 0, Value::Null, Value::Null);
    assert_eq!(
        wire,
        vec![
            empty("2026-10-05"),
            empty("2026-10-12"),
            empty("2026-10-19"),
            ("2026-10-26".to_owned(), 4, json!(50.0), json!(50.0)),
            ("2026-11-02".to_owned(), 1, Value::Null, Value::Null),
            empty("2026-11-09"),
            empty("2026-11-16"),
            empty("2026-11-23"),
            empty("2026-11-30"),
        ]
    );
    assert_eq!(built["rows"].as_array().expect("rows").len(), 5);
}

#[test]
fn due_date_report_should_list_a_task_due_later_this_week_as_upcoming() {
    // Put a task due on Friday of the week that holds 4 November, and one due the Monday after
    let task = |id: &str, due: &str| {
        history_task(&json!({
            "id": id, "column_id": "todo", "created_at": "2026-10-01T12:00:00Z",
            "due_at": due, "history": [],
        }))
    };
    let mut rows = flow_rows();
    rows.tasks = vec![
        task("friday", "2026-11-06T12:00:00Z"),
        task("next_week", "2026-11-09T12:00:00Z"),
    ];

    // Read the default period and expect only the Friday task, as upcoming
    let built = due_report(&rows, json!({}));
    let seen: Vec<(String, String)> = built["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| {
            (
                row["id"].as_str().expect("id").to_owned(),
                row["status"].as_str().expect("status").to_owned(),
            )
        })
        .collect();
    assert_eq!(seen, vec![("friday".to_owned(), "upcoming".to_owned())]);
}

#[test]
fn due_date_report_should_leave_upcoming_tasks_out_of_the_shares() {
    // Put one on-time task and one upcoming task in a week, and an upcoming task alone in the next
    let task = |id: &str, due: &str, done: Value| {
        history_task(&json!({
            "id": id, "column_id": "todo", "created_at": "2026-10-01T12:00:00Z",
            "due_at": due, "completed_at": done, "history": [],
        }))
    };
    let mut rows = flow_rows();
    rows.tasks = vec![
        task("met", "2026-11-03T12:00:00Z", json!("2026-11-03T10:00:00Z")),
        task("soon", "2026-11-05T12:00:00Z", Value::Null),
        task("later", "2026-11-12T12:00:00Z", Value::Null),
    ];

    // Group by week over a custom period that reaches the second week
    let built = due_report(
        &rows,
        json!({"period": "custom", "from": "2026-11-02", "to": "2026-11-15"}),
    );
    let wire: Vec<(u64, Value, Value)> = built["groups"]
        .as_array()
        .expect("groups")
        .iter()
        .map(|group| {
            (
                group["due"].as_u64().expect("due"),
                group["on_time"].clone(),
                group["overdue"].clone(),
            )
        })
        .collect();
    assert_eq!(
        wire,
        vec![(2, json!(100.0), json!(0.0)), (1, Value::Null, Value::Null),]
    );
}

#[test]
fn custom_end_after_today_should_reach_only_the_due_date_report() {
    // Accept a custom period that ends after today on the due date report
    let params =
        query_params(json!({"period": "custom", "from": "2026-11-01", "to": "2026-12-31"}));
    let now = instant("2026-11-04T12:00:00Z");
    assert!(DueDateQuery::new(&params, now).is_ok());

    // Name each window's last day on a Wednesday, 4 November, with weeks that start on Monday
    let calendar = LocalCalendar::new(TimeZone::UTC);
    let day = |text: &str| NaiveDate::parse_from_str(text, "%Y-%m-%d").expect("day");
    let due = |window: Window| window.due_range(&calendar, now, WeekStart::Monday);
    let flow = |window: Window| window.range(&calendar, now, WeekStart::Monday);
    let custom = |from: &str, to: &str| Window::Custom(day(from), day(to));
    assert_eq!(
        due(Window::Weeks(1)),
        due(custom("2026-11-02", "2026-11-08"))
    );
    assert_eq!(
        due(Window::ThisYear),
        due(custom("2026-01-01", "2026-12-31"))
    );
    assert_eq!(
        due(Window::Days(3)),
        due(custom("2026-11-02", "2026-11-06"))
    );
    assert_ne!(
        due(custom("2026-11-01", "2026-12-31")),
        flow(custom("2026-11-01", "2026-12-31"))
    );

    // Cut the same custom period off at today on every other report
    assert_eq!(
        flow(custom("2026-11-01", "2026-12-31")),
        flow(custom("2026-11-01", "2026-11-04"))
    );
}

#[test]
fn due_date_report_should_meet_a_column_target_at_its_first_arrival() {
    // Send each task through the review column at the times its history gives
    let task = |id: &str, due: &str, reviews: &[&str], column: &str| {
        let mut history = vec![json!({"kind": "created", "detail": "Task created in To do",
            "created_at": "2026-10-01T12:00:00Z", "column_id": "todo"})];
        for at in reviews {
            history.push(
                json!({"kind": "moved", "detail": "Moved from To do to Review",
                "created_at": at, "column_id": "review"}),
            );
            history.push(
                json!({"kind": "moved", "detail": "Moved from Review to Doing",
                "created_at": at.replace("T12", "T13"), "column_id": "doing"}),
            );
        }
        history_task(&json!({
            "id": id, "column_id": column, "created_at": "2026-10-01T12:00:00Z",
            "due_at": due, "history": history,
        }))
    };
    let mut rows = flow_rows();
    rows.tasks = vec![
        task(
            "twice",
            "2026-10-28T12:00:00Z",
            &["2026-10-27T12:00:00Z", "2026-10-31T12:00:00Z"],
            "doing",
        ),
        task(
            "after",
            "2026-10-28T12:00:00Z",
            &["2026-10-29T12:00:00Z"],
            "doing",
        ),
        task("never", "2026-10-28T12:00:00Z", &[], "doing"),
    ];

    // Meet the target at the first arrival, not the latest, and never for a task that stayed out
    let built = due_report(&rows, json!({"period": "30", "target": "review"}));
    let status = |id: &str| {
        built["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .find(|row| row["id"] == id)
            .map(|row| (row["status"].clone(), row["completed_at"].clone()))
            .expect("row")
    };
    assert_eq!(
        status("twice"),
        (json!("on_time"), json!("2026-10-27T12:00:00.000Z"))
    );
    assert_eq!(
        status("after"),
        (json!("late"), json!("2026-10-29T12:00:00.000Z"))
    );
    assert_eq!(status("never"), (json!("overdue"), Value::Null));
    assert_eq!(built["target"], "review");
    assert_eq!(built["groups"][3]["on_time"], json!(100.0 / 3.0));
    assert_eq!(built["groups"][3]["overdue"], json!(200.0 / 3.0));
}

#[test]
fn due_date_report_should_count_only_the_tasks_the_filters_keep() {
    // Give three tasks due the same day a color and a label each
    let task = |id: &str, color: &str, label: &str| {
        history_task(&json!({
            "id": id, "column_id": "todo", "created_at": "2026-10-01T12:00:00Z",
            "due_at": "2026-10-28T12:00:00Z", "color_id": color,
            "labels": [label], "history": [],
        }))
    };
    let mut rows = flow_rows();
    rows.tasks = vec![
        task("a", "red", "x"),
        task("b", "blue", "x"),
        task("c", "blue", "y"),
    ];
    let ids = |params: Value| -> Vec<String> {
        let built = due_report(&rows, params);
        let kept: Vec<String> = built["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .map(|row| row["id"].as_str().expect("id").to_owned())
            .collect();
        let counted: u64 = built["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .map(|group| group["due"].as_u64().expect("due"))
            .sum();
        assert_eq!(counted, kept.len() as u64, "{built}");
        kept
    };

    // Narrow by each filter and expect the group counts to follow
    assert_eq!(ids(json!({"period": "30"})), ["a", "b", "c"]);
    assert_eq!(ids(json!({"period": "30", "user": "u1"})), ["a", "b", "c"]);
    assert_eq!(ids(json!({"period": "30", "color": "blue"})), ["b", "c"]);
    assert_eq!(ids(json!({"period": "30", "label": "x"})), ["a", "b"]);
    assert_eq!(
        ids(json!({"period": "30", "labels": "[\"x\",\"y\"]", "label_mode": "or"})),
        ["a", "b", "c"]
    );
    assert!(ids(json!({"period": "30", "label": "y", "color": "red"})).is_empty());
}

#[test]
fn report_filter_should_keep_only_tasks_holding_every_label() {
    // Give one task both labels, two tasks one each and one task none
    let task = |id: &str, labels: &[&str]| {
        history_task(&json!({
            "id": id, "column_id": "todo", "created_at": "2026-10-01T12:00:00Z",
            "due_at": "2026-10-28T12:00:00Z", "labels": labels, "history": [],
        }))
    };
    let mut rows = flow_rows();
    rows.tasks = vec![
        task("both", &["x", "y"]),
        task("only-x", &["x"]),
        task("only-y", &["y"]),
        task("neither", &[]),
    ];
    let ids = |params: Value| -> Vec<String> {
        due_report(&rows, params)["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .map(|row| row["id"].as_str().expect("id").to_owned())
            .collect()
    };

    // Leave the mode out for the default and name and, and expect both to need every label
    assert_eq!(
        ids(json!({"period": "30", "labels": "[\"x\",\"y\"]"})),
        ["both"]
    );
    assert_eq!(
        ids(json!({"period": "30", "labels": "[\"x\",\"y\"]", "label_mode": "and"})),
        ["both"]
    );
}

#[test]
fn due_date_report_should_start_its_weeks_on_the_first_day_the_account_sets() {
    // Put a task due on a Sunday, which a Sunday week opens and a Monday week closes
    let mut rows = flow_rows();
    rows.tasks = vec![history_task(&json!({
        "id": "sunday", "column_id": "todo", "created_at": "2026-10-01T12:00:00Z",
        "due_at": "2026-11-01T12:00:00Z", "history": [],
    }))];
    let query = DueDateQuery::new(
        &query_params(json!({"period": "14"})),
        instant("2026-11-04T12:00:00Z"),
    )
    .expect("query");
    let starts = |week_start: WeekStart| -> Vec<String> {
        let built = due_date::build(&rows, &query, week_start).expect("report");
        let wire = serde_json::to_value(built).expect("serialize");
        wire["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .filter(|group| group["due"] == 1)
            .map(|group| group["start"].as_str().expect("start").to_owned())
            .collect()
    };
    assert_eq!(starts(WeekStart::Monday), ["2026-10-26"]);
    assert_eq!(starts(WeekStart::Sunday), ["2026-11-01"]);
}

#[test]
fn due_date_query_should_refuse_a_bad_request() {
    let now = instant("2026-11-03T18:00:00Z");
    let period = "period must be 12w, 24w, this-year, last-year, a number of days or custom";
    let span = "period must cover at most 3 years and start on or before today";
    let bad = [
        (json!({"period": "soon"}), period),
        (json!({"period": "0"}), period),
        (
            json!({"period": "custom", "from": "2026-11-04", "to": "2026-11-05"}),
            span,
        ),
        (
            json!({"period": "custom", "from": "2020-01-01", "to": "2026-11-01"}),
            span,
        ),
        (
            json!({"group": "decade"}),
            "group must be day, week, 2w, 3w, 4w or month",
        ),
        (
            json!({"labels": "not json"}),
            "labels must be a JSON array of label names",
        ),
        (json!({"label_mode": "xor"}), "label_mode must be and or or"),
        (
            json!({"tz": "Mars/Olympus"}),
            "tz must be an IANA time zone, not Mars/Olympus",
        ),
    ];
    for (params, message) in bad {
        let error = DueDateQuery::new(&query_params(params.clone()), now).expect_err("refused");
        assert_eq!(error.to_string(), message, "{params}");
    }
    for good in [
        json!({}),
        json!({"period": "last-year", "group": "month", "target": "done"}),
    ] {
        assert!(
            DueDateQuery::new(&query_params(good.clone()), now).is_ok(),
            "{good}"
        );
    }
}

#[derive(Deserialize)]
struct TimelineGolden {
    columns: Vec<Value>,
    tasks: Vec<Value>,
    cases: Vec<TimelineCase>,
}

type BarWire = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
);

#[derive(Deserialize)]
struct TimelineCase {
    now: String,
    tasks: (usize, usize),
    bars: Vec<BarWire>,
    first: String,
    last: String,
}

#[derive(Deserialize)]
struct SeenTimeline {
    first: String,
    last: String,
    bars: Vec<SeenBar>,
}

#[derive(Deserialize)]
struct SeenBar {
    id: String,
    name: String,
    column: Option<String>,
    start: String,
    end: String,
    due: Option<String>,
    color_id: Option<String>,
}

#[test]
fn timeline_report_should_match_the_js_golden() {
    // Replay each case and expect the bars and the range the old page drew
    let golden: TimelineGolden = serde_json::from_str(TIMELINE_GOLDEN).expect("golden");
    let columns: Vec<ColumnRow> = golden
        .columns
        .iter()
        .enumerate()
        .map(|(position, column)| {
            serde_json::from_value(json!({
                "id": column["id"], "board_id": "board", "name": column["name"],
                "position": position, "wip_limit": null, "is_done": false,
                "former_names": [],
            }))
            .expect("column")
        })
        .collect();
    for case in &golden.cases {
        let rows = ReportRows {
            columns: columns.clone(),
            colors: Vec::new(),
            tasks: golden_tasks(&golden.tasks[case.tasks.0..case.tasks.1]),
            swimlanes: Vec::new(),
        };
        let query = TimelineQuery::new(
            &query_params(json!({"tz": "America/Chicago"})),
            instant(&case.now),
        )
        .expect("query");
        let built = timeline::build(&rows, &query);
        let seen: SeenTimeline =
            serde_json::from_value(serde_json::to_value(&built).expect("serialize")).expect("wire");

        // Leave the name tie-break to the page, as the server does
        assert!(
            seen.bars
                .windows(2)
                .all(|pair| (&pair[0].start, &pair[0].end) <= (&pair[1].start, &pair[1].end)),
            "{}: bars out of order",
            case.now
        );
        let mut bars: Vec<BarWire> = seen
            .bars
            .into_iter()
            .map(|bar| {
                (
                    bar.id,
                    bar.name,
                    bar.column.unwrap_or_default(),
                    bar.start,
                    bar.end,
                    bar.due,
                    bar.color_id,
                )
            })
            .collect();
        bars.sort_by(|a, b| (&a.3, &a.4, &a.1).cmp(&(&b.3, &b.4, &b.1)));
        assert_eq!(bars, case.bars, "{}", case.now);
        assert_eq!(
            (seen.first, seen.last),
            (case.first.clone(), case.last.clone())
        );
    }

    // Keep the golden whole
    assert_eq!(golden.cases.len(), 8);
    assert_eq!(golden.cases[0].bars.len(), 12);
}

#[test]
fn timeline_query_should_refuse_an_unknown_zone() {
    let refused = TimelineQuery::new(&query_params(json!({"tz": "Mars/Olympus"})), fixed_now());
    assert!(refused.is_err());
}

#[tokio::test]
async fn due_date_and_timeline_reports_should_answer_over_the_api() {
    let (_dir, fx) = fixture();
    let (record, raw) = new_api_token_record(&fx.user_id, "reader", AuthScope::Read, None);
    fx.db.create_api_token(&record).expect("token");
    let bearer = format!("Bearer {raw}");
    let base = format!("/api/boards/{}/reports", fx.board_id);

    // Answer with no tasks that have a due date or a timeline
    let (status, text) = get(&fx, &bearer, &format!("{base}/due-date")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["rows"], json!([]));
    let (status, text) = get(&fx, &bearer, &format!("{base}/timeline?tz=UTC")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["bars"], json!([]));
    let first = day_of(json["first"].as_str().expect("first"));
    let last = day_of(json["last"].as_str().expect("last"));
    assert_eq!((last - first).num_days(), 44, "{text}");

    // Give a task a due date and a timeline, and read each report again
    let (record, raw) = new_api_token_record(&fx.user_id, "worker", AuthScope::Work, None);
    fx.db.create_api_token(&record).expect("token");
    let patch = axum::http::Request::builder()
        .method("PATCH")
        .uri(format!("/api/tasks/{}", fx.task_id))
        .header("authorization", format!("Bearer {raw}"))
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            json!({
                "due_at": "2030-01-02T03:00:00Z",
                "timeline_start": "2030-01-01",
                "timeline_end": "2030-01-03",
            })
            .to_string(),
        ))
        .expect("request");
    let patched = fx.app.clone().oneshot(patch).await.expect("oneshot");
    assert_eq!(patched.status(), StatusCode::OK);
    let (status, text) = get(&fx, &bearer, &format!("{base}/due-date")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["rows"], json!([]));
    assert_eq!(json["groups"].as_array().expect("groups").len(), 12);
    let (status, text) = get(&fx, &bearer, &format!("{base}/timeline?tz=America/Chicago")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["bars"][0]["id"], fx.task_id.as_str());
    assert_eq!(json["bars"][0]["start"], "2030-01-01");
    assert_eq!(json["bars"][0]["end"], "2030-01-03");
    assert_eq!(json["bars"][0]["due"], "2030-01-01");

    // Refuse a zone that does not exist
    let (status, text) = get(&fx, &bearer, &format!("{base}/timeline?tz=Mars/Olympus")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");

    // Move the due date into the past and read it back inside a custom period
    let patch = axum::http::Request::builder()
        .method("PATCH")
        .uri(format!("/api/tasks/{}", fx.task_id))
        .header("authorization", format!("Bearer {raw}"))
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            json!({"due_at": "2020-01-02T03:00:00Z"}).to_string(),
        ))
        .expect("request");
    let patched = fx.app.clone().oneshot(patch).await.expect("oneshot");
    assert_eq!(patched.status(), StatusCode::OK);
    let period = "period=custom&from=2020-01-01&to=2020-12-31&group=month";
    let (status, text) = get(&fx, &bearer, &format!("{base}/due-date?{period}")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(json["rows"][0]["id"], fx.task_id.as_str());
    assert_eq!(json["rows"][0]["due_at"], "2020-01-02T03:00:00.000Z");
    assert_eq!(json["rows"][0]["status"], "overdue");
    assert_eq!(json["group"], "month");
    assert_eq!(json["groups"][0]["start"], "2020-01-01");
    assert_eq!(json["groups"][0]["due"], 1);
    assert_eq!(json["groups"][0]["overdue"], 100.0);
    assert_eq!(json["groups"][1]["on_time"], Value::Null);

    // Refuse a bad period, group or label mode
    for bad in ["period=soon", "group=decade", "label_mode=xor"] {
        let (status, text) = get(&fx, &bearer, &format!("{base}/due-date?{bad}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {text}");
    }
}
