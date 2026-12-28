use std::fs;
use std::path::Path;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::router;
use super::server::passkey_mode;
use super::test_support::{TEST_BLOCKED_COLUMN, held_disk};
use crate::AppState;
use crate::auth::new_api_token_record;
use crate::db::Db;
use crate::db::support::with_disk;
use crate::models::{AuthScope, EscalationTier, NEEDS_HUMAN_LABEL};

const MAX_BODY_BYTES: usize = 1 << 22;

struct Fixture {
    _dir: tempfile::TempDir,
    app: Router,
    board: String,
    column: String,
    other_column: String,
    cookie: String,
    lead: String,
    work: String,
    read: String,
    stranger: String,
}

#[derive(Copy, Clone)]
enum Who<'a> {
    Session,
    Token(&'a str),
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("labels.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let owner = db.create_user("alice").expect("alice");
        let mut tokens = [AuthScope::Provision, AuthScope::Work, AuthScope::Read].map(|scope| {
            let name = format!("agent-{}", scope.as_str());
            let (record, token) = new_api_token_record(&owner, &name, scope, None);
            db.create_api_token(&record).expect("token");
            token
        });
        let cookie = format!(
            "session={}",
            db.create_session(&owner, "").expect("session")
        );
        let bob = db.create_user("bob").expect("bob");
        let (record, stranger) = new_api_token_record(&bob, "bob-lead", AuthScope::Provision, None);
        db.create_api_token(&record).expect("token");
        let board = db.create_board(&owner, "Labels").expect("board");
        db.create_swimlane(&board, "Lane").expect("swimlane");
        let column = db
            .create_column(&board, TEST_BLOCKED_COLUMN, None)
            .expect("column");
        let elsewhere = db.create_board(&owner, "Elsewhere").expect("board");
        db.create_swimlane(&elsewhere, "Lane").expect("swimlane");
        let other_column = db
            .create_column(&elsewhere, TEST_BLOCKED_COLUMN, None)
            .expect("column");
        let app = router(with_disk(
            AppState::new(db.clone(), None, passkey_mode()),
            held_disk(&db),
        ));
        let [lead, work, read] = tokens.each_mut().map(std::mem::take);
        Self {
            _dir: dir,
            app,
            board,
            column,
            other_column,
            cookie,
            lead,
            work,
            read,
            stranger,
        }
    }

    async fn call(
        &self,
        who: Who<'_>,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, String) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "pomb.test")
            .header("accept", "application/json");
        builder = match who {
            Who::Token(token) => builder.header("authorization", format!("Bearer {token}")),
            Who::Session => builder
                .header("cookie", &self.cookie)
                .header("sec-fetch-site", "same-origin"),
        };
        let body = match body {
            Some(value) => {
                builder = builder.header("content-type", "application/json");
                Body::from(value.to_string())
            }
            None => Body::empty(),
        };
        let response = self
            .app
            .clone()
            .oneshot(builder.body(body).expect("request"))
            .await
            .expect("oneshot");
        let status = response.status();
        let bytes = to_bytes(response.into_body(), MAX_BODY_BYTES)
            .await
            .expect("body");
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    fn settings_uri(&self) -> String {
        format!("/api/boards/{}/label-settings", self.board)
    }

    async fn put(&self, who: Who<'_>, body: Value) -> (StatusCode, String) {
        self.call(who, "PUT", &self.settings_uri(), Some(body))
            .await
    }

    async fn task_with(&self, labels: &[&str]) -> String {
        let body = json!({"column_id": self.column, "name": "Task", "labels": labels});
        let (status, text) = self
            .call(Who::Session, "POST", "/api/tasks", Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
        parse(&text)["id"].as_str().expect("task id").to_string()
    }
}

fn parse(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

#[tokio::test]
async fn a_board_should_start_with_no_highlights() {
    let fx = Fixture::new();
    let (status, text) = fx.call(Who::Session, "GET", &fx.settings_uri(), None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(
        parse(&text),
        json!({"highlights": [], "show_all": false, "added": []})
    );
}

#[tokio::test]
async fn a_lead_token_should_store_highlights_the_show_all_flag_and_added_labels() {
    let fx = Fixture::new();
    let body = json!({
        "highlights": [{"label": " needs:human ", "color": "#B8461F"}],
        "show_all": true,
        "added": ["idea"],
    });
    let (status, text) = fx.put(Who::Token(&fx.lead), body).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let stored = json!({
        "highlights": [{"label": "needs:human", "color": "#b8461f"}],
        "show_all": true,
        "added": ["idea"],
    });
    assert_eq!(parse(&text), stored);
    let (_, text) = fx
        .call(Who::Token(&fx.read), "GET", &fx.settings_uri(), None)
        .await;
    assert_eq!(parse(&text), stored);
}

#[tokio::test]
async fn a_token_without_labels_manage_should_be_refused_and_change_nothing() {
    let fx = Fixture::new();
    for token in [&fx.work, &fx.read] {
        let body = json!({"highlights": [{"label": "x", "color": "#000000"}]});
        let (status, text) = fx.put(Who::Token(token), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert!(text.contains("labels.manage"), "{text}");
    }
    let (_, text) = fx.call(Who::Session, "GET", &fx.settings_uri(), None).await;
    assert_eq!(parse(&text)["highlights"], json!([]));
}

#[tokio::test]
async fn a_bad_color_a_long_label_and_an_unknown_property_should_be_refused() {
    let fx = Fixture::new();
    let bad = [
        json!({"highlights": [{"label": "x", "color": "red"}]}),
        json!({"added": ["x".repeat(51)]}),
        json!({"surprise": true}),
    ];
    for body in bad {
        let (status, text) = fx.put(Who::Session, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {text}");
    }
}

#[tokio::test]
async fn an_added_label_should_show_in_the_label_list_with_no_card() {
    let fx = Fixture::new();
    fx.task_with(&["used"]).await;
    let body = json!({"added": ["idea"], "highlights": [{"label": "later", "color": "#2d6cc0"}]});
    let (status, text) = fx.put(Who::Session, body).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let uri = format!("/api/boards/{}/labels", fx.board);
    let (_, text) = fx.call(Who::Session, "GET", &uri, None).await;
    assert_eq!(parse(&text), json!(["idea", "later", "used"]));
}

#[tokio::test]
async fn the_labels_tab_should_list_each_label_with_its_card_count() {
    let fx = Fixture::new();
    fx.task_with(&["needs:human", "kf-parity"]).await;
    fx.task_with(&["needs:human"]).await;
    let body = json!({
        "highlights": [{"label": "needs:human", "color": "#b8461f"}],
        "show_all": true,
        "added": ["idea"],
    });
    assert_eq!(fx.put(Who::Session, body).await.0, StatusCode::OK);
    let uri = format!("/b/{}/settings/labels", fx.board);
    let (status, html) = fx.call(Who::Session, "GET", &uri, None).await;
    assert_eq!(status, StatusCode::OK);
    let row = |label: &str, cards: usize| format!("data-label=\"{label}\" data-cards=\"{cards}\"");
    for (label, cards) in [("needs:human", 2), ("kf-parity", 1), ("idea", 0)] {
        assert!(html.contains(&row(label, cards)), "{label}: {html}");
    }
    assert!(html.contains("value=\"#b8461f\""), "{html}");
    assert!(html.contains("id=\"bl-show-all\" checked"), "{html}");
}

#[tokio::test]
async fn the_labels_tab_should_not_count_an_epics_labels() {
    let fx = Fixture::new();
    fx.task_with(&["plain"]).await;
    let body = json!({
        "column_id": fx.column, "name": "Epic", "kind": "epic", "labels": ["epic-only"],
    });
    let (status, text) = fx
        .call(Who::Session, "POST", "/api/tasks", Some(body))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    let uri = format!("/b/{}/settings/labels", fx.board);
    let (status, html) = fx.call(Who::Session, "GET", &uri, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        html.contains("data-label=\"plain\" data-cards=\"1\""),
        "{html}"
    );
    assert!(!html.contains("epic-only"), "{html}");
    let uri = format!("/api/boards/{}/labels", fx.board);
    let (_, text) = fx.call(Who::Session, "GET", &uri, None).await;
    assert_eq!(parse(&text), json!(["plain"]));
}

impl Fixture {
    async fn board_html(&self) -> String {
        let uri = format!("/b/{}", self.board);
        let (status, html) = self.call(Who::Session, "GET", &uri, None).await;
        assert_eq!(status, StatusCode::OK, "{html}");
        html
    }
}

#[tokio::test]
async fn a_board_without_highlights_should_render_no_stripe_flag_or_count() {
    let fx = Fixture::new();
    fx.task_with(&["needs:human"]).await;
    let html = fx.board_html().await;
    for marker in [
        "task-card-hl",
        "card-flag",
        "columnHeader-marks",
        "card-labels-all",
    ] {
        assert!(!html.contains(marker), "{marker}");
    }
}

#[tokio::test]
async fn a_highlighted_label_should_give_its_cards_a_stripe_and_a_flag_and_its_column_a_count() {
    let fx = Fixture::new();
    fx.task_with(&["needs:human"]).await;
    fx.task_with(&["needs:human", "other"]).await;
    fx.task_with(&["other"]).await;
    let body = json!({"highlights": [{"label": "needs:human", "color": "#b8461f"}]});
    assert_eq!(fx.put(Who::Session, body).await.0, StatusCode::OK);
    let html = fx.board_html().await;
    assert_eq!(html.matches("--hl-stripe: #b8461f").count(), 2, "{html}");
    assert_eq!(html.matches("data-flag-label=\"needs:human\"").count(), 2);
    assert!(html.contains("data-mark-label=\"needs:human\""), "{html}");
    assert!(
        html.contains("<span class=\"columnHeader-markCount\">2</span>"),
        "{html}"
    );
    assert!(!html.contains("card-labels-all"));
}

#[tokio::test]
async fn stripe_should_use_the_first_highlight_color_and_flags_should_show_all() {
    let fx = Fixture::new();
    fx.task_with(&["second", "first"]).await;
    let body = json!({"highlights": [
        {"label": "first", "color": "#2d6cc0"},
        {"label": "second", "color": "#b8461f"},
    ]});
    assert_eq!(fx.put(Who::Session, body).await.0, StatusCode::OK);
    let html = fx.board_html().await;
    assert_eq!(html.matches("--hl-stripe: #2d6cc0").count(), 1, "{html}");
    assert_eq!(html.matches("--hl-stripe: #b8461f").count(), 0, "{html}");
    assert!(html.contains("data-flag-label=\"first\""));
    assert!(html.contains("data-flag-label=\"second\""));
}

#[tokio::test]
async fn show_all_should_list_every_label_on_a_card_with_the_highlighted_ones_filled() {
    let fx = Fixture::new();
    fx.task_with(&["needs:human", "plain"]).await;
    let body = json!({
        "highlights": [{"label": "needs:human", "color": "#b8461f"}],
        "show_all": true,
    });
    assert_eq!(fx.put(Who::Session, body).await.0, StatusCode::OK);
    let html = fx.board_html().await;
    assert!(html.contains("card-labels-all"), "{html}");
    assert!(
        html.contains("card-label-hl\" style=\"background: #b8461f\" title=\"Label\">needs:human"),
        "{html}"
    );
    assert!(html.contains("<span class=\"card-label\" title=\"Label\">plain</span>"));
}

#[tokio::test]
async fn a_label_name_should_be_escaped_in_every_attribute_it_reaches() {
    let fx = Fixture::new();
    fx.task_with(&["a\"b<c>"]).await;
    let body = json!({"highlights": [{"label": "a\"b<c>", "color": "#b8461f"}]});
    assert_eq!(fx.put(Who::Session, body).await.0, StatusCode::OK);
    let html = fx.board_html().await;
    assert!(html.contains("data-mark-label=\""), "{html}");
    assert!(!html.contains("a\"b<c>"), "{html}");
    assert!(html.contains("&lt;c&gt;"), "{html}");
}

#[tokio::test]
async fn a_collapsed_column_should_render_no_count_chips() {
    let fx = Fixture::new();
    fx.task_with(&["needs:human"]).await;
    let body = json!({"highlights": [{"label": "needs:human", "color": "#b8461f"}]});
    assert_eq!(fx.put(Who::Session, body).await.0, StatusCode::OK);
    let uri = format!("/api/columns/{}", fx.column);
    let (status, text) = fx
        .call(
            Who::Session,
            "PATCH",
            &uri,
            Some(json!({"collapsed": true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let html = fx.board_html().await;
    let header = &html[html
        .find("columnHeader columnHeader--collapsed")
        .expect("collapsed header")..];
    let (live, parked) = header.split_once("<template").expect("parked header");
    assert!(!live.contains("columnHeader-marks"), "{live}");
    assert!(parked.contains("columnHeader-marks"), "{parked}");
}

#[tokio::test]
async fn a_column_without_the_label_should_hide_its_chip() {
    let fx = Fixture::new();
    fx.task_with(&["other"]).await;
    let body = json!({"highlights": [{"label": "needs:human", "color": "#b8461f"}]});
    assert_eq!(fx.put(Who::Session, body).await.0, StatusCode::OK);
    let html = fx.board_html().await;
    assert!(
        html.contains("<div class=\"columnHeader-marks\" hidden>"),
        "{html}"
    );
    assert!(html.contains("columnHeader-mark\" hidden"), "{html}");
}

#[tokio::test]
async fn a_single_card_render_should_keep_its_stripe_and_flag() {
    let fx = Fixture::new();
    let id = fx.task_with(&["needs:human"]).await;
    let body = json!({"highlights": [{"label": "needs:human", "color": "#b8461f"}]});
    assert_eq!(fx.put(Who::Session, body).await.0, StatusCode::OK);
    let uri = format!("/api/tasks/{id}/card");
    let (status, html) = fx.call(Who::Session, "GET", &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{html}");
    assert!(html.contains("--hl-stripe: #b8461f"), "{html}");
    assert!(html.contains("data-flag-label=\"needs:human\""), "{html}");
}

const FLAG_PATH: &str = "M2 1v10M2 1h7l-2 2.5L9 6H2";

#[tokio::test]
async fn flag_path_should_live_in_one_template() {
    // Collect every template that spells out the flag path
    let mut holders = Vec::new();
    let mut pending = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("templates")];
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(&next).expect("templates dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if fs::read_to_string(&path)
                .expect("read template")
                .contains(FLAG_PATH)
            {
                holders.push(path.file_name().expect("file name").to_owned());
            }
        }
    }
    assert_eq!(holders, ["flag.html"]);

    // Render a board with one flagged card
    let fx = Fixture::new();
    fx.task_with(&[NEEDS_HUMAN_LABEL]).await;
    let body = json!({"highlights": [{"label": NEEDS_HUMAN_LABEL, "color": "#b8461f"}]});
    assert_eq!(fx.put(Who::Session, body).await.0, StatusCode::OK);
    let html = fx.board_html().await;

    // Both callers keep their exact markup
    assert_eq!(html.matches(FLAG_PATH).count(), 2, "{html}");
    let card_flag = format!(
        "<svg class=\"card-flag\" data-flag-label=\"{NEEDS_HUMAN_LABEL}\" width=\"13\" height=\"13\" viewBox=\"0 0 12 12\" role=\"img\" aria-label=\"{NEEDS_HUMAN_LABEL}\"><title>{NEEDS_HUMAN_LABEL}</title><path d=\"{FLAG_PATH}\" fill=\"#b8461f\" stroke=\"#b8461f\" stroke-width=\"1.4\" stroke-linejoin=\"round\"/></svg>"
    );
    assert!(html.contains(&card_flag), "{html}");
    let column_mark = format!(
        "<svg width=\"10\" height=\"10\" viewBox=\"0 0 12 12\" aria-hidden=\"true\" focusable=\"false\"><path d=\"{FLAG_PATH}\" fill=\"currentColor\" stroke=\"currentColor\" stroke-width=\"1.4\" stroke-linejoin=\"round\"/></svg> <span class=\"columnHeader-markCount\">"
    );
    assert!(html.contains(&column_mark), "{html}");
}

#[tokio::test]
async fn labels_tab_should_render_row_template() {
    // Render the tab with one added label
    let fx = Fixture::new();
    let body = json!({"added": ["idea"]});
    assert_eq!(fx.put(Who::Session, body).await.0, StatusCode::OK);
    let uri = format!("/b/{}/settings/labels", fx.board);
    let (status, html) = fx.call(Who::Session, "GET", &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{html}");

    // The template row holds the placeholder values
    for template_row in [
        "<template id=\"bl-row-template\"><tr class=\"bl-row\" data-label=\"\" data-cards=\"0\">",
        "aria-label=\"Highlight \"",
        "aria-label=\" color\" value=\"\" hidden>",
        "aria-label=\"Remove \">Remove</button>",
    ] {
        assert!(html.contains(template_row), "{template_row}: {html}");
    }

    // The template and the served row come from one macro
    for part in [
        "class=\"bl-row\"",
        "class=\"bl-name\"",
        "class=\"bl-cards\"",
        "class=\"bl-highlight\"",
        "class=\"bl-on\"",
        "class=\"bl-color\"",
        "class=\"kf-btn kf-btn-link bl-remove\"",
    ] {
        assert_eq!(html.matches(part).count(), 2, "{part}: {html}");
    }
}

#[test]
fn a_selected_highlighted_card_should_keep_its_stripe_with_and_without_hover() {
    let css = include_str!("../../static/style.css");
    for selector in [
        ".task-card.task-card--selected.task-card-hl,",
        ".task-card.task-card--selected.task-card-hl:hover {",
    ] {
        let rest = &css[css.find(selector).expect(selector)..];
        let rule = &rest[..rest.find('}').expect("end")];
        assert!(rule.contains("inset 4px 0 0 var(--hl-stripe)"), "{rule}");
        assert!(
            rule.contains("inset 0 0 0 3px var(--taskColorBorder"),
            "{rule}"
        );
    }
}

#[test]
fn a_tall_dialog_should_scroll_its_body() {
    let css = include_str!("../../static/style.css");
    let rest = &css[css
        .find("\n.dlg:not(.bf-dlg-wide, .dlg-timer-settings, .lane-edit-dlg) {")
        .expect("rule")..];
    let rule = &rest[..rest.find('}').expect("end")];
    assert!(rule.contains("max-height: calc(100vh - 2rem)"), "{rule}");
    assert!(rule.contains("overflow-y: auto"), "{rule}");
}

#[test]
fn the_dialog_actions_should_stick_to_the_bottom_edge() {
    let css = include_str!("../../static/style.css");
    let rest = &css[css.find("\n.dlg .dlg-actions {").expect("rule")..];
    let rule = &rest[..rest.find('}').expect("end")];
    assert!(rule.contains("position: sticky"), "{rule}");
    assert!(rule.contains("bottom: -1.25rem"), "{rule}");
    assert!(rule.contains("background: var(--text-slate)"), "{rule}");
    assert!(rule.contains("border-top"), "{rule}");
}

#[test]
fn labels_suggestions_should_scroll_inside_a_capped_height() {
    let css = include_str!("../../static/style.css");
    let rest = &css[css.find("\n.labels-suggestions {").expect("rule")..];
    let rule = &rest[..rest.find('}').expect("end")];
    assert!(rule.contains("max-height: 8rem"), "{rule}");
    assert!(rule.contains("overflow-y: auto"), "{rule}");
}

const TEXT_GLYPHS: [&str; 6] = ["☰", "⋮", "&#9776;", "&#8942;", "&vellip;", "&#x22ee;"];

#[tokio::test]
async fn the_board_page_should_draw_its_icons_as_svg_not_text_glyphs() {
    let fx = Fixture::new();
    fx.task_with(&["needs:human"]).await;
    let html = fx.board_html().await;
    for glyph in TEXT_GLYPHS {
        assert!(!html.contains(glyph), "{glyph}");
    }
    assert!(html.contains("id=\"filter-labels-toggle\""));
    assert!(html.contains("class=\"ico-kebab\""));
}

#[test]
fn the_card_script_should_set_no_text_glyph_markup() {
    let script = include_str!("../../static/app.js");
    for line in script.lines().filter(|l| !l.trim_start().starts_with("//")) {
        for glyph in TEXT_GLYPHS {
            assert!(!line.contains(glyph), "{glyph} in {line}");
        }
    }
}

#[test]
fn the_card_script_should_draw_its_script_built_icons_as_svg() {
    let script = include_str!("../../static/app.js");
    assert!(script.contains("class=\"ico-kebab\""));
    assert!(script.contains("class=\"ico-grip\""));
}

impl Fixture {
    async fn rename(&self, who: Who<'_>, label: &str, name: &str) -> (StatusCode, String) {
        let uri = format!("/api/boards/{}/labels/{label}", self.board);
        self.call(who, "PATCH", &uri, Some(json!({"name": name})))
            .await
    }

    fn labels_uri(&self) -> String {
        format!("/api/boards/{}/labels", self.board)
    }

    async fn create(&self, who: Who<'_>, name: &str) -> (StatusCode, String) {
        self.call(who, "POST", &self.labels_uri(), Some(json!({"name": name})))
            .await
    }

    async fn delete(&self, who: Who<'_>, label: &str) -> (StatusCode, String) {
        let uri = format!("{}/{label}", self.labels_uri());
        self.call(who, "DELETE", &uri, None).await
    }

    async fn updated_at_of(&self, task: &str) -> Value {
        self.json_ok("GET", &format!("/api/tasks/{task}"), None)
            .await["updated_at"]
            .clone()
    }

    async fn json_ok(&self, method: &str, uri: &str, body: Option<Value>) -> Value {
        let (status, text) = self.call(Who::Session, method, uri, body).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {text}");
        parse(&text)
    }

    async fn labels_of(&self, task: &str) -> Value {
        self.json_ok("GET", &format!("/api/tasks/{task}"), None)
            .await["labels"]
            .clone()
    }
}

#[tokio::test]
async fn board_label_rename_should_update_tasks_settings_and_locks() {
    let fx = Fixture::new();

    // Seed the label on tasks, a time entry, the bin, the settings and the rules
    let first = fx.task_with(&["area:api", "keep"]).await;
    let second = fx.task_with(&["keep"]).await;
    let binned = fx.task_with(&["area:api"]).await;
    let time = json!({"minutes": 5, "labels": ["area:api"]});
    fx.json_ok("POST", &format!("/api/tasks/{first}/time"), Some(time))
        .await;
    fx.json_ok("DELETE", &format!("/api/tasks/{binned}"), None)
        .await;
    let settings = json!({
        "highlights": [{"label": "area:api", "color": "#b8461f"}],
        "added": ["idea"],
    });
    assert_eq!(fx.put(Who::Session, settings).await.0, StatusCode::OK);
    let rules = json!({
        "locked_labels": ["area:api"],
        "label_moves": [{"into_done": true, "strip": ["area:api", "needs:*"]}],
    });
    let rules_uri = format!("/api/boards/{}/rules", fx.board);
    fx.json_ok("PUT", &rules_uri, Some(rules)).await;

    // Rename a used label and an added one
    let (status, text) = fx.rename(Who::Session, "area%3Aapi", " area-web ").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(parse(&text), json!({"name": "area-web"}));
    let (status, text) = fx.rename(Who::Session, "idea", "thought").await;
    assert_eq!(status, StatusCode::OK, "{text}");

    // Read every place the label lived and find the new name there
    assert_eq!(fx.labels_of(&first).await, json!(["area-web", "keep"]));
    assert_eq!(fx.labels_of(&second).await, json!(["keep"]));
    let entries = fx
        .json_ok("GET", &format!("/api/tasks/{first}/time"), None)
        .await;
    assert_eq!(entries[0]["labels"], json!(["area-web"]), "{entries}");
    let stored = fx.json_ok("GET", &fx.settings_uri(), None).await;
    assert_eq!(
        stored["highlights"],
        json!([{"label": "area-web", "color": "#b8461f"}])
    );
    assert_eq!(stored["added"], json!(["thought"]));
    let rules = fx.json_ok("GET", &rules_uri, None).await;
    assert_eq!(rules["locked_labels"], json!(["area-web"]), "{rules}");
    assert_eq!(
        rules["label_moves"][0]["strip"],
        json!(["area-web", "needs:*"]),
        "{rules}"
    );
    fx.json_ok("POST", &format!("/api/bin/{binned}/restore"), None)
        .await;
    assert_eq!(fx.labels_of(&binned).await, json!(["area-web"]));
}

#[tokio::test]
async fn board_label_rename_should_refuse_an_existing_name() {
    let fx = Fixture::new();
    let first = fx.task_with(&["old"]).await;
    fx.task_with(&["taken"]).await;
    let body = json!({"highlights": [{"label": "shown", "color": "#b8461f"}]});
    assert_eq!(fx.put(Who::Session, body).await.0, StatusCode::OK);
    for name in ["taken", "shown", "old"] {
        let (status, text) = fx.rename(Who::Session, "old", name).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {text}");
    }
    assert_eq!(fx.labels_of(&first).await, json!(["old"]));
}

#[tokio::test]
async fn board_label_rename_should_answer_404_for_an_unknown_label_and_400_for_a_bad_name() {
    let fx = Fixture::new();
    let task = fx.task_with(&["old"]).await;
    let (status, text) = fx.rename(Who::Session, "nothing", "fresh").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{text}");
    for name in ["  ".to_string(), "x".repeat(51)] {
        let (status, text) = fx.rename(Who::Session, "old", &name).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {text}");
    }
    assert_eq!(fx.labels_of(&task).await, json!(["old"]));
}

#[tokio::test]
async fn board_label_rename_should_hide_another_accounts_board() {
    let fx = Fixture::new();
    let task = fx.task_with(&["old"]).await;
    for token in [&fx.work, &fx.read] {
        let (status, text) = fx.rename(Who::Token(token), "old", "fresh").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert!(text.contains("labels.manage"), "{text}");
    }
    let (status, text) = fx.rename(Who::Token(&fx.stranger), "old", "fresh").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{text}");
    assert_eq!(fx.labels_of(&task).await, json!(["old"]));
    let (status, text) = fx.rename(Who::Token(&fx.lead), "old", "fresh").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(fx.labels_of(&task).await, json!(["fresh"]));
}

#[tokio::test]
async fn board_label_rename_should_leave_another_board_of_the_account_alone() {
    let fx = Fixture::new();
    fx.task_with(&["old"]).await;
    let body = json!({"column_id": fx.other_column, "name": "Elsewhere", "labels": ["old"]});
    let (status, text) = fx
        .call(Who::Session, "POST", "/api/tasks", Some(body))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    let other = parse(&text)["id"].as_str().expect("task id").to_string();
    let time = json!({"minutes": 5, "labels": ["old"]});
    fx.json_ok("POST", &format!("/api/tasks/{other}/time"), Some(time))
        .await;
    let (status, text) = fx.rename(Who::Session, "old", "fresh").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(fx.labels_of(&other).await, json!(["old"]));
    let entries = fx
        .json_ok("GET", &format!("/api/tasks/{other}/time"), None)
        .await;
    assert_eq!(entries[0]["labels"], json!(["old"]), "{entries}");
}

#[tokio::test]
async fn board_label_rename_should_refuse_a_name_only_the_bin_a_time_entry_or_the_added_labels_hold()
 {
    let fx = Fixture::new();
    fx.task_with(&["old"]).await;
    let binned = fx.task_with(&["in-bin"]).await;
    fx.json_ok("DELETE", &format!("/api/tasks/{binned}"), None)
        .await;
    let timed = fx.task_with(&[]).await;
    let time = json!({"minutes": 5, "labels": ["on-entry"]});
    fx.json_ok("POST", &format!("/api/tasks/{timed}/time"), Some(time))
        .await;
    let settings = json!({"added": ["kept"]});
    assert_eq!(fx.put(Who::Session, settings).await.0, StatusCode::OK);
    for name in ["in-bin", "on-entry", "kept"] {
        let (status, text) = fx.rename(Who::Session, "old", name).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {text}");
    }
}

#[tokio::test]
async fn board_label_rename_should_keep_a_lock_while_another_spelling_of_the_label_remains() {
    let fx = Fixture::new();
    let upper = fx.task_with(&["Hold"]).await;
    let lower = fx.task_with(&["hold"]).await;
    let rules_uri = format!("/api/boards/{}/rules", fx.board);
    fx.json_ok("PUT", &rules_uri, Some(json!({"locked_labels": ["hold"]})))
        .await;
    let (status, text) = fx.rename(Who::Session, "Hold", "frozen").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(fx.labels_of(&upper).await, json!(["frozen"]));
    assert_eq!(fx.labels_of(&lower).await, json!(["hold"]));
    let rules = fx.json_ok("GET", &rules_uri, None).await;
    assert_eq!(rules["locked_labels"], json!(["hold"]), "{rules}");
    let (status, text) = fx.rename(Who::Session, "hold", "thawed").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let rules = fx.json_ok("GET", &rules_uri, None).await;
    assert_eq!(rules["locked_labels"], json!(["thawed"]), "{rules}");
}

#[tokio::test]
async fn board_label_rename_should_refuse_a_system_label() {
    let fx = Fixture::new();
    let task = fx.task_with(&["old", NEEDS_HUMAN_LABEL]).await;
    let before = fx.labels_of(&task).await;
    let human = NEEDS_HUMAN_LABEL;
    let lead = EscalationTier::Lead.label();
    let planner = EscalationTier::Planner.label();
    let cases = [
        (human.to_string(), "fresh".to_string()),
        (lead.replace(':', "%3A"), "fresh".to_string()),
        (planner.to_string(), "fresh".to_string()),
        ("old".to_string(), human.to_string()),
        ("old".to_string(), lead.to_uppercase()),
        ("old".to_string(), planner.to_string()),
        ("old".to_string(), format!(" {human} ")),
    ];
    for (label, name) in cases {
        let (status, text) = fx.rename(Who::Session, &label, &name).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{label} {name}: {text}");
        assert!(text.contains("cannot be renamed"), "{text}");
        assert_eq!(fx.labels_of(&task).await, before, "{label} {name}");
    }
}

#[tokio::test]
async fn board_label_create_should_list_it_before_any_task_uses_it() {
    let fx = Fixture::new();
    fx.task_with(&["used"]).await;
    let (status, text) = fx.create(Who::Session, " idea ").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(parse(&text), json!({"name": "idea"}));
    let listed = fx.json_ok("GET", &fx.labels_uri(), None).await;
    assert_eq!(listed, json!(["idea", "used"]));
    let stored = fx.json_ok("GET", &fx.settings_uri(), None).await;
    assert_eq!(stored["added"], json!(["idea"]));

    // Refuse a name the board knows, an empty one and an over-long one
    for name in ["idea", "used", "  ", &"x".repeat(51)] {
        let (status, text) = fx.create(Who::Session, name).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {text}");
    }
    let listed = fx.json_ok("GET", &fx.labels_uri(), None).await;
    assert_eq!(listed, json!(["idea", "used"]));
}

#[tokio::test]
async fn board_label_create_should_refuse_a_label_past_the_added_limit_and_a_system_label() {
    let fx = Fixture::new();

    // Fill the board to one below the limit and take the last slot
    let added: Vec<String> = (0..99).map(|n| format!("label-{n}")).collect();
    assert_eq!(
        fx.put(Who::Session, json!({"added": added})).await.0,
        StatusCode::OK
    );
    let (status, text) = fx.create(Who::Session, &"x".repeat(50)).await;
    assert_eq!(status, StatusCode::OK, "{text}");

    // Refuse one past the limit and a system label
    let (status, text) = fx.create(Who::Session, "one-more").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    for name in ["needs:human", " Needs:Lead ", "needs:planner"] {
        let (status, text) = fx.create(Who::Session, name).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {text}");
    }
    let stored = fx.json_ok("GET", &fx.settings_uri(), None).await;
    assert_eq!(stored["added"].as_array().map(Vec::len), Some(100));
}

#[tokio::test]
async fn board_label_delete_should_clear_tasks_and_settings() {
    let fx = Fixture::new();

    // Seed the label on tasks, a time entry, the bin, the settings, the rules and another board
    let first = fx.task_with(&["area:api", "keep"]).await;
    let second = fx.task_with(&["keep"]).await;
    let binned = fx.task_with(&["area:api", "keep"]).await;
    let time = json!({"minutes": 5, "labels": ["area:api", "keep"]});
    fx.json_ok("POST", &format!("/api/tasks/{first}/time"), Some(time))
        .await;
    fx.json_ok("DELETE", &format!("/api/tasks/{binned}"), None)
        .await;
    let body = json!({"column_id": fx.other_column, "name": "Elsewhere", "labels": ["area:api"]});
    let (status, text) = fx
        .call(Who::Session, "POST", "/api/tasks", Some(body))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    let other = parse(&text)["id"].as_str().expect("task id").to_string();
    let settings = json!({
        "highlights": [{"label": "area:api", "color": "#b8461f"}],
        "added": ["idea", "area:api"],
    });
    assert_eq!(fx.put(Who::Session, settings).await.0, StatusCode::OK);
    let rules = json!({
        "locked_labels": ["area:api", "keep"],
        "label_moves": [{"into_done": true, "strip": ["area:api", "needs:*"]}],
    });
    let rules_uri = format!("/api/boards/{}/rules", fx.board);
    fx.json_ok("PUT", &rules_uri, Some(rules)).await;

    // Delete a used label and an added one
    let first_stamp = fx.updated_at_of(&first).await;
    let second_stamp = fx.updated_at_of(&second).await;
    assert!(first_stamp.is_string(), "{first_stamp}");
    let (status, text) = fx.delete(Who::Session, "area%3Aapi").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let (status, text) = fx.delete(Who::Session, "idea").await;
    assert_eq!(status, StatusCode::OK, "{text}");

    // Read every place the label lived and find it gone
    assert_eq!(fx.labels_of(&first).await, json!(["keep"]));
    assert_eq!(fx.labels_of(&second).await, json!(["keep"]));
    assert_eq!(fx.labels_of(&other).await, json!(["area:api"]));
    assert_ne!(fx.updated_at_of(&first).await, first_stamp);
    assert_eq!(fx.updated_at_of(&second).await, second_stamp);
    let entries = fx
        .json_ok("GET", &format!("/api/tasks/{first}/time"), None)
        .await;
    assert_eq!(entries[0]["labels"], json!(["keep"]), "{entries}");
    let stored = fx.json_ok("GET", &fx.settings_uri(), None).await;
    assert_eq!(stored["highlights"], json!([]));
    assert_eq!(stored["added"], json!([]));
    let rules = fx.json_ok("GET", &rules_uri, None).await;
    assert_eq!(rules["locked_labels"], json!(["keep"]), "{rules}");
    assert_eq!(
        rules["label_moves"][0]["strip"],
        json!(["needs:*"]),
        "{rules}"
    );
    fx.json_ok("POST", &format!("/api/bin/{binned}/restore"), None)
        .await;
    assert_eq!(fx.labels_of(&binned).await, json!(["keep"]));
    let listed = fx.json_ok("GET", &fx.labels_uri(), None).await;
    assert_eq!(listed, json!(["keep"]));

    // A label already gone answers 404
    let (status, text) = fx.delete(Who::Session, "area%3Aapi").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{text}");
}

#[tokio::test]
async fn board_label_routes_should_need_labels_manage() {
    let fx = Fixture::new();
    let task = fx.task_with(&["old"]).await;
    for token in [&fx.work, &fx.read] {
        let (status, text) = fx.create(Who::Token(token), "fresh").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert!(text.contains("labels.manage"), "{text}");
        let (status, text) = fx.delete(Who::Token(token), "old").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert!(text.contains("labels.manage"), "{text}");
    }
    assert_eq!(fx.labels_of(&task).await, json!(["old"]));
    let (status, text) = fx.create(Who::Token(&fx.lead), "fresh").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let (status, text) = fx.delete(Who::Token(&fx.lead), "old").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(fx.labels_of(&task).await, json!([]));
}

#[tokio::test]
async fn board_label_routes_should_hide_another_accounts_board() {
    let fx = Fixture::new();
    let task = fx.task_with(&["old"]).await;
    let (status, text) = fx.create(Who::Token(&fx.stranger), "fresh").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{text}");
    let (status, text) = fx.delete(Who::Token(&fx.stranger), "old").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{text}");
    assert_eq!(fx.labels_of(&task).await, json!(["old"]));
    let listed = fx.json_ok("GET", &fx.labels_uri(), None).await;
    assert_eq!(listed, json!(["old"]));
}

#[tokio::test]
async fn board_label_delete_should_refuse_a_locked_label_without_tasks_edit_locked() {
    let fx = Fixture::new();
    let task = fx.task_with(&["hold"]).await;
    let rules_uri = format!("/api/boards/{}/rules", fx.board);
    let rules = json!({"locked_labels": ["hold"]});
    fx.json_ok("PUT", &rules_uri, Some(rules)).await;
    let (status, text) = fx.delete(Who::Token(&fx.lead), "hold").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
    assert!(text.contains("card_locked"), "{text}");
    assert_eq!(fx.labels_of(&task).await, json!(["hold"]));
    let rules = fx.json_ok("GET", &rules_uri, None).await;
    assert_eq!(rules["locked_labels"], json!(["hold"]), "{rules}");
    let (status, text) = fx.delete(Who::Session, "hold").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(fx.labels_of(&task).await, json!([]));
}

#[tokio::test]
async fn board_label_delete_should_keep_a_lock_while_another_spelling_of_the_label_remains() {
    let fx = Fixture::new();
    let upper = fx.task_with(&["Hold"]).await;
    let lower = fx.task_with(&["hold"]).await;
    let rules_uri = format!("/api/boards/{}/rules", fx.board);
    fx.json_ok("PUT", &rules_uri, Some(json!({"locked_labels": ["hold"]})))
        .await;
    let (status, text) = fx.delete(Who::Session, "Hold").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(fx.labels_of(&upper).await, json!([]));
    assert_eq!(fx.labels_of(&lower).await, json!(["hold"]));
    let rules = fx.json_ok("GET", &rules_uri, None).await;
    assert_eq!(rules["locked_labels"], json!(["hold"]), "{rules}");
    let (status, text) = fx.delete(Who::Session, "hold").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let rules = fx.json_ok("GET", &rules_uri, None).await;
    assert_eq!(rules["locked_labels"], json!([]), "{rules}");
}

#[tokio::test]
async fn board_label_delete_should_refuse_a_system_label() {
    let fx = Fixture::new();
    let task = fx.task_with(&["needs:human", "needs:lead", "keep"]).await;
    let settings = json!({"highlights": [{"label": "needs:human", "color": "#b8461f"}]});
    assert_eq!(fx.put(Who::Session, settings).await.0, StatusCode::OK);
    for label in ["needs:human", "needs%3Alead", "Needs%3APlanner"] {
        let (status, text) = fx.delete(Who::Session, label).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{label}: {text}");
        assert!(text.contains("cannot be deleted"), "{text}");
    }
    assert_eq!(
        fx.labels_of(&task).await,
        json!(["needs:human", "needs:lead", "keep"])
    );
    let stored = fx.json_ok("GET", &fx.settings_uri(), None).await;
    assert_eq!(stored["highlights"][0]["label"], "needs:human");
}
