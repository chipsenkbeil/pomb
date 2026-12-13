use axum::http::StatusCode;
use serde_json::{Value, json};

use super::router;
use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{Reply, call, call_bearer, held_disk};
use crate::AppState;
use crate::auth::new_api_token_record;
use crate::db::Db;
use crate::db::support::{with_disk, with_limits};
use crate::models::{AuthScope, LimitMode};

struct Fixture {
    _dir: tempfile::TempDir,
    app: axum::Router,
    db: Db,
    token: String,
    cookie: String,
    board: String,
    columns: [String; 4],
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("limit-groups.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let account = db.create_user("admin").expect("user");
        let board = db.create_board(&account, "Groups").expect("board");
        let columns = ["One", "Two", "Three", "Four"]
            .map(|name| db.create_column(&board, name, None).expect("column"));
        let (record, token) = new_api_token_record(&account, "agent", AuthScope::Admin, None);
        db.create_api_token(&record).expect("token");
        let session = db.create_session(&account, "").expect("session");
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
            token,
            cookie: format!("session={session}"),
            board,
            columns,
        }
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> Reply {
        call_bearer(&self.app, &self.token, method, uri, body).await
    }

    #[must_use]
    fn groups_uri(&self) -> String {
        format!("/api/boards/{}/limit-groups", self.board)
    }

    async fn group(&self, columns: &[usize], limit: i64) -> Reply {
        let ids: Vec<&String> = columns.iter().map(|at| &self.columns[*at]).collect();
        let body = json!({"column_ids": ids, "limit": limit});
        self.send("POST", &self.groups_uri(), Some(body)).await
    }

    async fn task(&self, column: usize) -> String {
        let body = json!({"column_id": self.columns[column], "name": "Card"});
        let made = self.send("POST", "/api/tasks", Some(body)).await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
        made.body["id"].as_str().expect("id").to_string()
    }

    async fn move_to(&self, task: &str, column: usize, forced: bool) -> Reply {
        let uri = format!("/api/tasks/{task}/move?force={forced}");
        let body = json!({"column_id": self.columns[column]});
        self.send("POST", &uri, Some(body)).await
    }

    async fn limit_mode(&self, mode: LimitMode) {
        let uri = format!("/api/boards/{}/config", self.board);
        let set = self
            .send("PUT", &uri, Some(json!({"limit_mode": mode.as_str()})))
            .await;
        assert_eq!(set.status, StatusCode::OK, "{}", set.body);
    }

    async fn page(&self, uri: &str) -> String {
        let read = call(
            &self.app,
            "GET",
            uri,
            &[("cookie", self.cookie.as_str())],
            None,
        )
        .await;
        assert_eq!(read.status, StatusCode::OK, "{}", read.body);
        read.body.as_str().expect("html").to_string()
    }

    async fn board_detail(&self) -> Value {
        let uri = format!("/api/boards/{}", self.board);
        let read = self.send("GET", &uri, None).await;
        assert_eq!(read.status, StatusCode::OK, "{}", read.body);
        read.body
    }
}

#[tokio::test]
async fn limit_group_should_link_adjacent_columns_and_refuse_a_column_in_two_groups() {
    let fx = Fixture::new();
    let made = fx.group(&[0, 1], 2).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert_eq!(
        made.body["column_ids"],
        json!([fx.columns[0], fx.columns[1]])
    );
    assert_eq!(made.body["limit"], 2);

    let overlapping = fx.group(&[1, 2], 2).await;
    assert_eq!(overlapping.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        fx.board_detail().await["limit_groups"]
            .as_array()
            .expect("groups")
            .len(),
        1
    );

    let fresh = fx.group(&[2, 3], 1).await;
    assert_eq!(fresh.status, StatusCode::OK, "{}", fresh.body);
}

#[tokio::test]
async fn limit_group_should_refuse_columns_that_are_not_adjacent_with_a_400() {
    let fx = Fixture::new();
    let apart = fx.group(&[0, 2], 2).await;
    assert_eq!(apart.status, StatusCode::BAD_REQUEST, "{}", apart.body);

    let made = fx.group(&[0, 1], 2).await;
    let id = made.body["id"].as_str().expect("id");
    let uri = format!("{}/{id}", fx.groups_uri());
    let widened = fx
        .send(
            "PATCH",
            &uri,
            Some(json!({"column_ids": [fx.columns[0], fx.columns[3]]})),
        )
        .await;
    assert_eq!(widened.status, StatusCode::BAD_REQUEST, "{}", widened.body);
}

#[tokio::test]
async fn move_should_be_refused_over_the_group_limit_even_when_the_column_limit_allows_it() {
    let fx = Fixture::new();
    fx.db
        .set_column_wip(&fx.columns[1], Some(5))
        .expect("limit");
    fx.group(&[0, 1], 1).await;
    fx.limit_mode(LimitMode::Refuse).await;
    fx.task(0).await;
    let mover = fx.task(3).await;

    let refused = fx.move_to(&mover, 1, false).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(refused.body["code"], "wip_limit_reached");
    assert!(
        refused.body["message"]
            .as_str()
            .expect("message")
            .contains("1/1")
    );
}

#[tokio::test]
async fn move_should_be_refused_over_the_column_limit_even_when_the_group_limit_allows_it() {
    let fx = Fixture::new();
    fx.db
        .set_column_wip(&fx.columns[1], Some(1))
        .expect("limit");
    fx.group(&[0, 1], 5).await;
    fx.limit_mode(LimitMode::Refuse).await;
    fx.task(1).await;
    let mover = fx.task(3).await;

    let refused = fx.move_to(&mover, 1, false).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(refused.body["code"], "wip_limit_reached");
}

#[tokio::test]
async fn move_over_a_column_limit_should_warn_on_a_warn_board() {
    let fx = Fixture::new();
    fx.db
        .set_column_wip(&fx.columns[1], Some(1))
        .expect("limit");
    fx.task(1).await;
    let mover = fx.task(3).await;

    let moved = fx.move_to(&mover, 1, false).await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    assert_eq!(moved.body["column_id"], json!(fx.columns[1]));
    let warning = &moved.body["wip_warning"];
    assert_eq!(warning["kind"], "column", "{}", moved.body);
    assert_eq!(warning["count"], 1);
    assert_eq!(warning["limit"], 1);

    let inside = fx.task(3).await;
    let plain = fx.move_to(&inside, 2, false).await;
    assert_eq!(plain.status, StatusCode::OK, "{}", plain.body);
    assert!(plain.body.get("wip_warning").is_none(), "{}", plain.body);
}

#[tokio::test]
async fn move_over_an_hours_limit_should_warn_in_minutes_on_a_warn_board() {
    let fx = Fixture::new();
    let uri = format!("/api/columns/{}", fx.columns[1]);
    let limit = json!({"wip_limit": 2, "config_json": "{\"wip_limit_type\":\"hours\"}"});
    let set = fx.send("PATCH", &uri, Some(limit)).await;
    assert_eq!(set.status, StatusCode::OK, "{}", set.body);
    let held = json!({"column_id": fx.columns[1], "name": "Held", "estimate_hours": 1.5});
    let made = fx.send("POST", "/api/tasks", Some(held)).await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let body = json!({"column_id": fx.columns[3], "name": "Mover", "estimate_hours": 1});
    let mover = fx.send("POST", "/api/tasks", Some(body)).await;
    let mover = mover.body["id"].as_str().expect("id").to_string();

    let moved = fx.move_to(&mover, 1, false).await;

    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    let warning = &moved.body["wip_warning"];
    assert_eq!(warning["kind"], "column", "{}", moved.body);
    assert_eq!(warning["minutes"], 90);
    assert!(warning["count"].is_null(), "{}", moved.body);
    assert_eq!(warning["limit"], 2);
}

#[tokio::test]
async fn move_over_a_group_limit_should_warn_on_a_warn_board() {
    let fx = Fixture::new();
    fx.group(&[0, 1], 1).await;
    fx.task(0).await;
    let mover = fx.task(3).await;

    let moved = fx.move_to(&mover, 1, false).await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    assert_eq!(moved.body["column_id"], json!(fx.columns[1]));
    let warning = &moved.body["wip_warning"];
    assert_eq!(warning["kind"], "group", "{}", moved.body);
    assert_eq!(warning["count"], 1);
    assert_eq!(warning["limit"], 1);
}

#[tokio::test]
async fn move_over_a_limit_should_be_refused_on_a_refuse_board() {
    let fx = Fixture::new();
    fx.db
        .set_column_wip(&fx.columns[1], Some(1))
        .expect("limit");
    fx.group(&[2, 3], 1).await;
    fx.limit_mode(LimitMode::Refuse).await;
    fx.task(1).await;
    fx.task(2).await;
    let mover = fx.task(0).await;

    let column = fx.move_to(&mover, 1, false).await;
    assert_eq!(column.status, StatusCode::CONFLICT, "{}", column.body);
    assert_eq!(column.body["code"], "wip_limit_reached");
    let group = fx.move_to(&mover, 3, false).await;
    assert_eq!(group.status, StatusCode::CONFLICT, "{}", group.body);
    assert_eq!(group.body["code"], "wip_limit_reached");

    let forced = fx.move_to(&mover, 1, true).await;
    assert_eq!(forced.status, StatusCode::OK, "{}", forced.body);
    assert_eq!(forced.body["column_id"], json!(fx.columns[1]));
    assert!(forced.body.get("wip_warning").is_none(), "{}", forced.body);
}

#[tokio::test]
async fn move_should_succeed_inside_a_group_and_when_the_limits_allow_it() {
    let fx = Fixture::new();
    fx.group(&[0, 1], 1).await;
    let inside = fx.task(0).await;
    let moved = fx.move_to(&inside, 1, false).await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);

    let outside = fx.task(3).await;
    let moved = fx.move_to(&outside, 2, false).await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
}

#[tokio::test]
async fn move_should_succeed_over_the_group_limit_when_the_move_is_forced() {
    let fx = Fixture::new();
    fx.group(&[0, 1], 1).await;
    fx.task(0).await;
    let mover = fx.task(3).await;

    let moved = fx.move_to(&mover, 1, true).await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
}

#[tokio::test]
async fn board_detail_should_list_each_group_with_its_columns_limit_and_count() {
    let fx = Fixture::new();
    fx.group(&[1, 2], 3).await;
    fx.task(1).await;
    fx.task(2).await;
    fx.task(0).await;

    let detail = fx.board_detail().await;
    let groups = detail["limit_groups"].as_array().expect("groups");
    assert_eq!(groups.len(), 1);
    assert_eq!(
        groups[0]["column_ids"],
        json!([fx.columns[1], fx.columns[2]])
    );
    assert_eq!(groups[0]["limit"], 3);
    assert_eq!(groups[0]["count"], 2);
    assert!(groups[0]["id"].as_str().is_some());
}

#[tokio::test]
async fn limit_groups_should_report_count_unit() {
    let fx = Fixture::new();
    fx.group(&[0, 1], 2).await;
    let detail = fx.board_detail().await;
    assert_eq!(detail["limit_groups"][0]["limit_unit"], "count");
}

#[tokio::test]
async fn limit_group_should_change_its_limit_and_unlink() {
    let fx = Fixture::new();
    let made = fx.group(&[0, 1], 2).await;
    let uri = format!(
        "{}/{}",
        fx.groups_uri(),
        made.body["id"].as_str().expect("id")
    );

    let changed = fx.send("PATCH", &uri, Some(json!({"limit": 4}))).await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.body);
    assert_eq!(changed.body["limit"], 4);
    assert_eq!(changed.body["column_ids"], made.body["column_ids"]);

    let gone = fx.send("DELETE", &uri, None).await;
    assert_eq!(gone.status, StatusCode::OK);
    assert!(
        fx.board_detail().await["limit_groups"]
            .as_array()
            .expect("groups")
            .is_empty()
    );
    assert_eq!(
        fx.send("DELETE", &uri, None).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn column_move_should_be_refused_when_it_splits_a_group() {
    let fx = Fixture::new();
    fx.group(&[0, 1], 2).await;
    let uri = format!("/api/columns/{}/move", fx.columns[1]);

    let split = fx.send("POST", &uri, Some(json!({"position": 3}))).await;
    assert_eq!(split.status, StatusCode::BAD_REQUEST, "{}", split.body);

    let swapped = fx.send("POST", &uri, Some(json!({"position": 0}))).await;
    assert_eq!(swapped.status, StatusCode::OK, "{}", swapped.body);
}

#[tokio::test]
async fn column_delete_should_take_the_column_out_of_its_group() {
    let fx = Fixture::new();
    fx.group(&[0, 1, 2], 3).await;
    let uri = format!("/api/columns/{}", fx.columns[1]);
    assert_eq!(fx.send("DELETE", &uri, None).await.status, StatusCode::OK);

    let groups = fx.board_detail().await["limit_groups"].clone();
    assert_eq!(
        groups[0]["column_ids"],
        json!([fx.columns[0], fx.columns[2]])
    );

    let uri = format!("/api/columns/{}", fx.columns[0]);
    assert_eq!(fx.send("DELETE", &uri, None).await.status, StatusCode::OK);
    assert!(
        fx.board_detail().await["limit_groups"]
            .as_array()
            .expect("groups")
            .is_empty()
    );
}

#[tokio::test]
async fn column_move_should_report_the_group_columns_in_the_new_board_order() {
    let fx = Fixture::new();
    fx.group(&[0, 1], 2).await;
    let uri = format!("/api/columns/{}/move", fx.columns[0]);
    let moved = fx.send("POST", &uri, Some(json!({"position": 1}))).await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);

    let groups = fx.board_detail().await["limit_groups"].clone();
    assert_eq!(
        groups[0]["column_ids"],
        json!([fx.columns[1], fx.columns[0]])
    );
}

#[tokio::test]
async fn board_page_should_show_a_limit_group_count_against_its_limit_on_its_columns() {
    let fx = Fixture::new();
    let made = fx.group(&[1, 2], 4).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let group = made.body["id"].as_str().expect("id").to_string();
    fx.task(1).await;
    fx.task(2).await;
    fx.task(0).await;

    let page = fx.page(&format!("/b/{}", fx.board)).await;
    assert_eq!(page.matches("columnHeader-groupBand\"").count(), 1);
    assert!(!page.contains("columnHeader-groupCount"));
    assert_eq!(
        page.matches("columnHeader-groupUsed\">2 / 4</span></span></th>")
            .count(),
        1
    );
    assert!(page.contains("colspan=\"2\" scope=\"colgroup\""));
    assert_eq!(
        page.matches(&format!("data-group-id=\"{group}\"")).count(),
        3
    );
    assert_eq!(page.matches("data-group-limit=\"4\"").count(), 2);
}

#[tokio::test]
async fn board_page_should_mark_a_limit_group_over_its_limit() {
    let fx = Fixture::new();
    fx.group(&[1, 2], 2).await;
    for column in [1, 2, 2] {
        let task = fx.task(0).await;
        let moved = fx.move_to(&task, column, true).await;
        assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    }

    let page = fx.page(&format!("/b/{}", fx.board)).await;
    assert_eq!(page.matches("columnHeader-groupBand--over").count(), 1);
    assert!(page.contains("columnHeader-groupUsed\">3 / 2</span></span></th>"));
}

#[tokio::test]
async fn board_settings_should_list_each_limit_group_with_its_columns_and_limit() {
    let fx = Fixture::new();
    let uri = format!("/b/{}/settings/layout", fx.board);
    assert!(fx.page(&uri).await.contains("id=\"settings-group-form\""));

    fx.group(&[1, 2], 5).await;
    fx.task(1).await;
    let page = fx.page(&uri).await;
    assert!(page.contains("<h2>Limit groups</h2>"));
    assert!(page.contains("<td>Two, Three</td>"));
    assert!(page.contains("class=\"settings-group-limit\" min=\"1\" value=\"5\""));
    assert!(page.contains("<td>1</td>"));
}

#[tokio::test]
async fn board_page_should_show_no_group_band_without_a_group() {
    let fx = Fixture::new();
    let page = fx.page(&format!("/b/{}", fx.board)).await;
    assert!(!page.contains("columnHeader-groupBand"));
    assert!(!page.contains("columnHeader-bandRow"));
}

#[tokio::test]
async fn board_page_should_draw_a_group_band_as_a_bracket_over_exactly_its_columns() {
    let fx = Fixture::new();
    fx.group(&[1, 2], 4).await;

    let page = fx.page(&format!("/b/{}", fx.board)).await;
    assert!(page.contains("class=\"columnHeader-groupBand\" colspan=\"2\" scope=\"colgroup\""));
    assert_eq!(page.matches("columnHeader-groupBracket\"").count(), 1);
    assert_eq!(page.matches("columnHeader--grouped").count(), 2);
}

#[tokio::test]
async fn board_page_should_name_the_first_and_last_column_of_a_group_beside_its_count() {
    let fx = Fixture::new();
    fx.group(&[0, 1], 4).await;
    fx.group(&[2, 3], 1).await;

    let page = fx.page(&format!("/b/{}", fx.board)).await;
    assert!(page.contains(
        "<span class=\"columnHeader-groupName\">One to Two</span> <span class=\"columnHeader-groupUsed\">0 / 4</span>"
    ));
    assert!(page.contains(
        "<span class=\"columnHeader-groupName\">Three to Four</span> <span class=\"columnHeader-groupUsed\">0 / 1</span>"
    ));
}

#[tokio::test]
async fn board_page_should_render_two_adjacent_groups_as_two_separate_brackets() {
    let fx = Fixture::new();
    fx.group(&[0, 1], 2).await;
    fx.group(&[2, 3], 3).await;

    let page = fx.page(&format!("/b/{}", fx.board)).await;
    assert_eq!(page.matches("columnHeader-groupBand\"").count(), 2);
    assert_eq!(page.matches("columnHeader-groupBracket\"").count(), 2);
    assert_eq!(page.matches("colspan=\"2\" scope=\"colgroup\"").count(), 2);
}

#[tokio::test]
async fn board_page_should_keep_a_column_limit_inline_inside_and_outside_a_group() {
    let fx = Fixture::new();
    fx.db
        .set_column_wip(&fx.columns[1], Some(5))
        .expect("limit");
    fx.db
        .set_column_wip(&fx.columns[3], Some(7))
        .expect("limit");
    fx.group(&[0, 1], 2).await;

    let page = fx.page(&format!("/b/{}", fx.board)).await;
    assert!(page.contains("<span class=\"columnHeader-count\">0 / 5</span>"));
    assert!(page.contains("<span class=\"columnHeader-count\">0 / 7</span>"));
}

#[test]
fn group_band_style_should_leave_a_horizontal_gap_between_adjacent_brackets() {
    let css = include_str!("../../static/style.css");
    let start = css
        .find(".board-table thead .columnHeader-bandRow th {")
        .expect("band cell rule");
    let rule = &css[start..start + css[start..].find('}').expect("rule end")];
    assert!(rule.contains("padding: 2px 10px;"));
}
