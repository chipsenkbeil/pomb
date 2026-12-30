use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use super::test_support::{Fixture, Payload, Reply, Who, open, seeded, send};
use crate::db::MAX_DASHBOARDS;
use crate::models::{BoardWidgetData, DashboardRow, DashboardWidget, WidgetData};

#[tokio::test]
async fn dashboards_should_create_rename_and_delete() {
    let fx = Fixture::new();

    // Create one with a padded name
    let made = fx
        .send(
            "POST",
            "/api/dashboards",
            Some(json!({"name": "  Sprint  "})),
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    assert_eq!(made.body["name"], "Sprint");
    let id = made.body["id"].as_str().expect("id").to_string();
    let uri = format!("/api/dashboards/{id}");

    // List it
    let listed = fx.send("GET", "/api/dashboards", None).await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    assert_eq!(listed.body.as_array().expect("list").len(), 1);
    assert_eq!(listed.body[0]["id"], id.as_str());

    // Rename it and read it back
    let renamed = fx
        .send("PATCH", &uri, Some(json!({"name": "Release"})))
        .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.body);
    assert_eq!(renamed.body["id"], id.as_str());
    assert_eq!(renamed.body["name"], "Release");
    let shown = fx.send("GET", &uri, None).await;
    assert_eq!(shown.body["name"], "Release");

    // Delete it
    let deleted = fx.send("DELETE", &uri, None).await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    let gone = fx.send("GET", &uri, None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND, "{}", gone.body);
    let listed = fx.send("GET", "/api/dashboards", None).await;
    assert!(listed.body.as_array().expect("list").is_empty());
}

#[tokio::test]
async fn dashboards_should_refuse_a_bad_name_and_stop_at_the_cap() {
    let fx = Fixture::new();

    // Create one with the longest name
    let longest = "a".repeat(DashboardRow::MAX_NAME_CHARS);
    let too_long = "a".repeat(DashboardRow::MAX_NAME_CHARS + 1);
    let made = fx
        .send("POST", "/api/dashboards", Some(json!({"name": longest})))
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let uri = format!("/api/dashboards/{}", made.body["id"].as_str().expect("id"));

    // Refuse a blank or over-long name on create and on rename
    for name in ["", "   ", too_long.as_str()] {
        let create = fx
            .send("POST", "/api/dashboards", Some(json!({"name": name})))
            .await;
        assert_eq!(
            create.status,
            StatusCode::BAD_REQUEST,
            "{name:?}: {}",
            create.body
        );
        let rename = fx.send("PATCH", &uri, Some(json!({"name": name}))).await;
        assert_eq!(
            rename.status,
            StatusCode::BAD_REQUEST,
            "{name:?}: {}",
            rename.body
        );
    }
    let shown = fx.send("GET", &uri, None).await;
    assert_eq!(shown.body["name"], longest.as_str());

    // Fill the account to the cap and refuse the next one
    for number in 1..MAX_DASHBOARDS {
        let body = json!({"name": format!("Dashboard {number}")});
        let made = fx.send("POST", "/api/dashboards", Some(body)).await;
        assert_eq!(made.status, StatusCode::OK, "{number}: {}", made.body);
    }
    let over = fx
        .send(
            "POST",
            "/api/dashboards",
            Some(json!({"name": "One too many"})),
        )
        .await;
    assert_eq!(over.status, StatusCode::CONFLICT, "{}", over.body);
    assert_eq!(over.code.as_deref(), Some("quota_exceeded"));
    let listed = fx.send("GET", "/api/dashboards", None).await;
    assert_eq!(listed.body.as_array().expect("list").len(), MAX_DASHBOARDS);
}

#[tokio::test]
async fn dashboard_routes_should_answer_404_across_accounts() {
    let fx = open(&seeded().await);
    let uri = format!("/api/dashboards/{}", fx.a_ids.dashboard);
    let rename = Payload::Json(json!({"name": "Stolen"}));
    let attacks = [
        (Method::GET, None),
        (Method::PATCH, Some(&rename)),
        (Method::DELETE, None),
    ];

    // Read A's dashboard as A before the attacks
    let (status, before) = send(&fx.app, Who::Token(&fx.a_token), &Method::GET, &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{before}");

    // B reads, renames and deletes A's dashboard with its token and its session
    for (method, body) in attacks {
        for who in [Who::Token(&fx.b_token), Who::Session(&fx.b_cookie)] {
            let (status, text) = send(&fx.app, who, &method, &uri, body).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} as {who:?}: {text}");
        }
    }

    // B lists its own dashboards and never A's
    for who in [Who::Token(&fx.b_token), Who::Session(&fx.b_cookie)] {
        let (status, text) = send(&fx.app, who, &Method::GET, "/api/dashboards", None).await;
        assert_eq!(status, StatusCode::OK, "list as {who:?}: {text}");
        let listed: Value = serde_json::from_str(&text).expect("json");
        let ids: Vec<&str> = listed
            .as_array()
            .expect("list")
            .iter()
            .filter_map(|row| row["id"].as_str())
            .collect();
        assert!(!ids.contains(&fx.a_ids.dashboard.as_str()), "{text}");
        assert!(ids.contains(&fx.b_ids.dashboard.as_str()), "{text}");
    }

    // A still holds it under the name it had before the attacks
    let (status, text) = send(&fx.app, Who::Token(&fx.a_token), &Method::GET, &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(text, before);
}

async fn made_dashboard(fx: &Fixture, name: &str) -> String {
    let made = fx
        .send("POST", "/api/dashboards", Some(json!({ "name": name })))
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    made.body["id"].as_str().expect("id").to_string()
}

fn html_of(reply: &Reply) -> &str {
    reply.body.as_str().expect("html")
}

#[tokio::test]
async fn dashboard_page_should_show_the_empty_state_and_the_gear_menu() {
    let fx = Fixture::new();
    let id = made_dashboard(&fx, "Sprint <b>").await;

    // Show the name escaped, the empty state and the gear menu
    let page = fx.send("GET", &format!("/d/{id}"), None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let html = html_of(&page);
    assert!(html.contains("Sprint &lt;b&gt;</h1>"), "{html}");
    assert!(!html.contains("<b>"), "{html}");
    assert!(
        html.contains(r#"id="dashboard-empty">No widgets yet"#),
        "{html}"
    );
    assert!(html.contains(r#"id="dashboard-edit-layout">Edit layout</button>"#));
    assert!(html.contains(&format!(r#"<a href="/d/{id}/settings">Settings</a>"#)));

    // Edit layout opens a bar with Add widget and Done and nothing else, and it starts closed
    let bar = html
        .split(r#"id="dashboard-edit-bar""#)
        .nth(1)
        .and_then(|rest| rest.split("</div>").next())
        .expect("edit bar");
    assert!(bar.starts_with(" hidden>"), "{bar}");
    assert!(bar.contains("Edit layout"), "{bar}");
    assert!(
        bar.contains(r#"data-dash-act="add-widget">Add widget</button>"#),
        "{bar}"
    );
    assert!(
        bar.contains(r#"id="dashboard-edit-done">Done</button>"#),
        "{bar}"
    );
    assert_eq!(bar.matches("<button").count(), 2, "{bar}");
    assert!(html.contains(r#"data-page="dashboard""#));

    // An id the account lacks answers 404
    let missing = fx.send("GET", "/d/no-such-id", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "{}", missing.body);
}

#[tokio::test]
async fn dashboard_page_should_render_widget_tiles_with_their_html() {
    let fx = Fixture::new();
    let id = made_dashboard(&fx, "Sprint").await;
    let text = "Say \"hi\" **bold** 1 < 2";
    let made = fx
        .send(
            "POST",
            &format!("/api/dashboards/{id}/widgets"),
            Some(widget_body("Links <i>", text)),
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let widget_id = made.body["id"].as_str().expect("id").to_string();

    // Show the widget as a tile sized by its rows and columns, with its name escaped
    let page = fx.send("GET", &format!("/d/{id}"), None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let html = html_of(&page);
    let tile = html
        .split(r#"<section class="dashboard-tile "#)
        .nth(1)
        .and_then(|rest| rest.split("</section>").next())
        .expect("tile");
    assert!(
        tile.starts_with(r#"dashboard-tile-c3 dashboard-tile-r2" data-widget-id=""#),
        "{tile}"
    );
    assert!(tile.contains(&widget_id), "{tile}");
    assert!(
        tile.contains(r#"<h2 class="dashboard-tile-name">Links &lt;i&gt;</h2>"#),
        "{tile}"
    );
    assert!(tile.contains(r#"data-dash-act="edit-widget">Edit</button>"#));

    // Carry the Edit layout controls: the title bar handle, both size choices and Remove
    assert!(
        tile.contains(r#"<header class="dashboard-tile-head" data-dash-handle>"#),
        "{tile}"
    );
    assert!(tile.contains(r#"data-dash-size="rows""#), "{tile}");
    assert!(tile.contains(r#"data-dash-size="cols""#), "{tile}");
    assert!(tile.contains(r#"data-dash-act="remove-widget">Remove</button>"#));

    // Show the rendered markdown in the body and the source escaped in the edit attribute
    let body = tile
        .split(r#"dashboard-tile-body tm-md">"#)
        .nth(1)
        .expect("body");
    assert!(body.contains("<strong>bold</strong>"), "{body}");
    assert!(body.contains("1 &lt; 2"), "{body}");
    let source = tile
        .split(r#"data-widget-text=""#)
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("source");
    assert!(
        source.contains("**bold**") && !source.contains('<'),
        "{source}"
    );

    // Hide the empty note once a widget exists, and keep the menu entry and the dialog
    assert!(
        html.contains(r#"id="dashboard-empty" hidden>No widgets yet"#),
        "{html}"
    );
    assert!(html.contains(r#"data-dash-act="add-widget">Add widget</button>"#));
    assert!(html.contains(r#"id="widget-dialog""#));
    assert!(html.contains(r#"id="confirm-dialog""#));
}

#[tokio::test]
async fn dashboard_settings_should_offer_rename_and_delete() {
    let fx = Fixture::new();
    let id = made_dashboard(&fx, r#"Release "<b>""#).await;

    // Offer the name field and the name the confirm dialog reads, both escaped, the delete button
    // and the confirm dialog it uses
    let page = fx.send("GET", &format!("/d/{id}/settings"), None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let html = html_of(&page);
    let escaped = "Release &quot;&lt;b&gt;&quot;";
    assert!(
        html.contains(&format!(r#"id="dashboard-name" value="{escaped}""#)),
        "{html}"
    );
    assert!(
        html.contains(&format!(r#"data-dashboard-name="{escaped}""#)),
        "{html}"
    );
    assert!(!html.contains("<b>"), "{html}");
    assert!(html.contains(&format!(r#"data-dashboard-id="{id}""#)));
    assert!(html.contains(r#"id="dashboard-delete">Delete dashboard</button>"#));
    assert!(html.contains(r#"id="confirm-dialog""#));
    assert!(html.contains(r#"data-page="dashboard-settings""#));

    // An id the account lacks answers 404
    let missing = fx.send("GET", "/d/no-such-id/settings", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "{}", missing.body);
}

#[tokio::test]
async fn new_board_page_should_offer_the_dashboard_type() {
    let fx = Fixture::new();

    // Offer the type choice above the name field, with the template cards in a part Dashboard hides
    let page = fx.send("GET", "/boards/new", None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let html = html_of(&page);
    let type_at = html
        .find(r#"name="nb-type" value="dashboard""#)
        .expect("type");
    let name_at = html.find(r#"id="nb-name""#).expect("name field");
    let options_at = html.find(r#"id="nb-board-options""#).expect("options");
    let cards_at = html.find("nb-cards").expect("template cards");
    assert!(type_at < name_at && name_at < options_at && options_at < cards_at);
    assert!(!html.contains(r#"href="/d/"#));

    // List the account's dashboards beside its boards
    let id = made_dashboard(&fx, "Sprint <i>").await;
    let page = fx.send("GET", "/boards/new", None).await;
    let html = html_of(&page);
    assert!(
        html.contains(&format!(r#"<a href="/d/{id}">Sprint &lt;i&gt;</a>"#)),
        "{html}"
    );
}

fn widget_body(name: &str, text: &str) -> Value {
    json!({"kind": "markdown", "name": name, "rows": 2, "cols": 3, "text": text})
}

#[tokio::test]
async fn widgets_should_be_added_edited_and_removed() {
    let fx = Fixture::new();
    let id = made_dashboard(&fx, "Sprint").await;
    let widgets = format!("/api/dashboards/{id}/widgets");

    // Add a widget with a padded name and read back its rendered html
    let first = fx
        .send(
            "POST",
            &widgets,
            Some(widget_body("  Notes  ", "# Hi\n\n**bold**")),
        )
        .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    assert_eq!(first.body["name"], "Notes");
    assert_eq!(first.body["position"], 0);
    assert_eq!(first.body["rows"], 2);
    assert_eq!(first.body["cols"], 3);
    assert_eq!(first.body["kind"], "markdown");
    assert_eq!(first.body["text"], "# Hi\n\n**bold**");
    let html = first.body["html"].as_str().expect("html");
    assert!(html.contains("<h1>Hi</h1>"), "{html}");
    assert!(html.contains("<strong>bold</strong>"), "{html}");
    let first_id = first.body["id"].as_str().expect("id").to_string();

    // Add a second widget, which takes the next position, and list both on the dashboard
    let second = fx
        .send("POST", &widgets, Some(widget_body("Links", "plain")))
        .await;
    assert_eq!(second.status, StatusCode::OK, "{}", second.body);
    assert_eq!(second.body["position"], 1);
    let second_id = second.body["id"].as_str().expect("id").to_string();

    let shown = fx.send("GET", &format!("/api/dashboards/{id}"), None).await;
    let listed = shown.body["widgets"].as_array().expect("widgets");
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0]["id"], first_id.as_str());
    assert_eq!(listed[0]["html"], first.body["html"]);
    assert_eq!(listed[1]["id"], second_id.as_str());

    // Edit the first widget, then a single field, which leaves the others as they were
    let first_uri = format!("{widgets}/{first_id}");
    let edited = fx
        .send(
            "PATCH",
            &first_uri,
            Some(json!({"name": "Renamed", "rows": 4, "text": "*now italic*"})),
        )
        .await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.body);
    assert_eq!(edited.body["id"], first_id.as_str());
    assert_eq!(edited.body["name"], "Renamed");
    assert_eq!(edited.body["rows"], 4);
    assert_eq!(edited.body["cols"], 3);
    assert_eq!(edited.body["position"], 0);
    assert!(
        edited.body["html"]
            .as_str()
            .expect("html")
            .contains("<em>now italic</em>")
    );

    let kept = fx.send("PATCH", &first_uri, Some(json!({"cols": 1}))).await;
    assert_eq!(kept.status, StatusCode::OK, "{}", kept.body);
    assert_eq!(kept.body["name"], "Renamed");
    assert_eq!(kept.body["text"], "*now italic*");
    assert_eq!(kept.body["cols"], 1);

    // Remove it, which moves the second widget up, and refuse it again once it is gone
    let removed = fx.send("DELETE", &first_uri, None).await;
    assert_eq!(removed.status, StatusCode::OK, "{}", removed.body);
    let shown = fx.send("GET", &format!("/api/dashboards/{id}"), None).await;
    let listed = shown.body["widgets"].as_array().expect("widgets");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["id"], second_id.as_str());
    assert_eq!(listed[0]["position"], 0);

    for method in ["PATCH", "DELETE"] {
        let gone = fx
            .send(method, &first_uri, Some(json!({"name": "Late"})))
            .await;
        assert_eq!(
            gone.status,
            StatusCode::NOT_FOUND,
            "{method}: {}",
            gone.body
        );
    }
    let absent = fx
        .send(
            "POST",
            "/api/dashboards/no-such-id/widgets",
            Some(widget_body("A", "")),
        )
        .await;
    assert_eq!(absent.status, StatusCode::NOT_FOUND, "{}", absent.body);
}

#[tokio::test]
async fn markdown_widget_should_strip_script_raw_html_and_javascript_links() {
    let fx = Fixture::new();
    let id = made_dashboard(&fx, "Sprint").await;
    let text = "<script>alert(1)</script>\n\n<img src=x onerror=alert(2)>\n\n[click](javascript:alert(3))\n\nplain";

    // Add a widget whose text holds a script, raw html and a javascript link
    let made = fx
        .send(
            "POST",
            &format!("/api/dashboards/{id}/widgets"),
            Some(widget_body("Unsafe", text)),
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);

    // Show the dashboard with none of it left in the html
    let shown = fx.send("GET", &format!("/api/dashboards/{id}"), None).await;
    let html = shown.body["widgets"][0]["html"].as_str().expect("html");
    for forbidden in ["<script", "alert(1)", "<img", "onerror", "javascript:"] {
        assert!(!html.contains(forbidden), "{forbidden} in {html}");
    }
    assert!(html.contains("plain"), "{html}");
    assert!(html.contains("click"), "{html}");
    assert_eq!(shown.body["widgets"][0]["html"], made.body["html"]);
}

#[tokio::test]
async fn widgets_should_refuse_bad_sizes_names_and_the_cap() {
    let fx = Fixture::new();
    let id = made_dashboard(&fx, "Sprint").await;
    let widgets = format!("/api/dashboards/{id}/widgets");
    let longest = "a".repeat(DashboardWidget::MAX_NAME_CHARS);
    let longest_text = "a".repeat(WidgetData::MAX_TEXT_CHARS);

    // Add a widget with the longest name and text
    let made = fx
        .send("POST", &widgets, Some(widget_body(&longest, &longest_text)))
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let uri = format!("{widgets}/{}", made.body["id"].as_str().expect("id"));

    // Refuse each bad body on add and on edit
    let too_long = "a".repeat(DashboardWidget::MAX_NAME_CHARS + 1);
    let too_much = "a".repeat(WidgetData::MAX_TEXT_CHARS + 1);
    let bad = [
        json!({"name": "", "rows": 1, "cols": 1}),
        json!({"name": "   ", "rows": 1, "cols": 1}),
        json!({"name": too_long, "rows": 1, "cols": 1}),
        json!({"name": "A", "rows": 0, "cols": 1}),
        json!({"name": "A", "rows": 5, "cols": 1}),
        json!({"name": "A", "rows": 1, "cols": 0}),
        json!({"name": "A", "rows": 1, "cols": 5}),
        json!({"name": "A", "rows": -1, "cols": 1}),
        json!({"name": "A", "rows": 1, "cols": 300}),
        json!({"name": "A", "rows": 1, "cols": 1, "text": too_much}),
    ];
    for mut body in bad {
        body["kind"] = json!("markdown");
        let add = fx.send("POST", &widgets, Some(body.clone())).await;
        assert_eq!(add.status, StatusCode::BAD_REQUEST, "{body}: {}", add.body);
        body.as_object_mut().expect("object").remove("kind");
        let edit = fx.send("PATCH", &uri, Some(body.clone())).await;
        assert_eq!(
            edit.status,
            StatusCode::BAD_REQUEST,
            "{body}: {}",
            edit.body
        );
    }

    // Refuse an unknown or missing kind
    for kind in [Some("chart"), None] {
        let mut body = widget_body("A", "");
        match kind {
            Some(kind) => body["kind"] = json!(kind),
            None => {
                body.as_object_mut().expect("object").remove("kind");
            }
        }
        let add = fx.send("POST", &widgets, Some(body)).await;
        assert!(add.status.is_client_error(), "{kind:?}: {}", add.body);
    }

    // Keep the one widget as it was
    let shown = fx.send("GET", &format!("/api/dashboards/{id}"), None).await;
    let listed = shown.body["widgets"].as_array().expect("widgets");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["name"], longest.as_str());
    assert_eq!(listed[0]["rows"], 2);

    // Fill the dashboard to the cap and refuse the next widget
    for number in 1..DashboardRow::MAX_WIDGETS {
        let body = widget_body(&format!("Widget {number}"), "");
        let added = fx.send("POST", &widgets, Some(body)).await;
        assert_eq!(added.status, StatusCode::OK, "{number}: {}", added.body);
    }
    let over = fx
        .send("POST", &widgets, Some(widget_body("One too many", "")))
        .await;
    assert_eq!(over.status, StatusCode::BAD_REQUEST, "{}", over.body);
    let shown = fx.send("GET", &format!("/api/dashboards/{id}"), None).await;
    assert_eq!(
        shown.body["widgets"].as_array().expect("widgets").len(),
        DashboardRow::MAX_WIDGETS
    );
}

async fn made_widget(fx: &Fixture, dashboard: &str, name: &str) -> String {
    let made = fx
        .send(
            "POST",
            &format!("/api/dashboards/{dashboard}/widgets"),
            Some(widget_body(name, "")),
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    made.body["id"].as_str().expect("id").to_string()
}

async fn listed_widgets(fx: &Fixture, dashboard: &str) -> Vec<(String, u64)> {
    let shown = fx
        .send("GET", &format!("/api/dashboards/{dashboard}"), None)
        .await;
    assert_eq!(shown.status, StatusCode::OK, "{}", shown.body);
    shown.body["widgets"]
        .as_array()
        .expect("widgets")
        .iter()
        .map(|widget| {
            let id = widget["id"].as_str().expect("id").to_string();
            (id, widget["position"].as_u64().expect("position"))
        })
        .collect()
}

#[tokio::test]
async fn layout_should_reorder_widgets_and_keep_the_order() {
    let fx = Fixture::new();
    let id = made_dashboard(&fx, "Sprint").await;
    let first = made_widget(&fx, &id, "First").await;
    let second = made_widget(&fx, &id, "Second").await;
    let third = made_widget(&fx, &id, "Third").await;
    let layout = format!("/api/dashboards/{id}/layout");

    // Put the last widget first
    let put = fx
        .send(
            "PUT",
            &layout,
            Some(json!({"order": [third, first, second]})),
        )
        .await;
    assert_eq!(put.status, StatusCode::OK, "{}", put.body);

    // The dashboard lists them in the new order with positions counting from 0
    assert_eq!(
        listed_widgets(&fx, &id).await,
        [(third.clone(), 0), (first.clone(), 1), (second.clone(), 2)]
    );

    // The page shows the tiles in that order
    let page = fx.send("GET", &format!("/d/{id}"), None).await;
    let html = html_of(&page);
    let at = |widget: &str| {
        html.find(&format!(r#"data-widget-id="{widget}""#))
            .expect("tile")
    };
    assert!(
        at(&third) < at(&first) && at(&first) < at(&second),
        "{html}"
    );

    // A widget added afterwards goes last
    let fourth = made_widget(&fx, &id, "Fourth").await;
    let listed = listed_widgets(&fx, &id).await;
    assert_eq!(listed.last(), Some(&(fourth, 3)));
}

#[tokio::test]
async fn layout_should_refuse_a_list_that_is_not_the_widgets() {
    let fx = Fixture::new();
    let id = made_dashboard(&fx, "Sprint").await;
    let first = made_widget(&fx, &id, "First").await;
    let second = made_widget(&fx, &id, "Second").await;
    let third = made_widget(&fx, &id, "Third").await;
    let other = made_dashboard(&fx, "Other").await;
    let foreign = made_widget(&fx, &other, "Foreign").await;
    let layout = format!("/api/dashboards/{id}/layout");

    // A list that misses a widget, repeats one or names another dashboard's widget is a 400
    let bad = [
        json!([]),
        json!([second, first]),
        json!([second, second, first]),
        json!([third, second, first, first]),
        json!([third, second, foreign]),
        json!([third, second, first, foreign]),
        json!([third, second, "no-such-id"]),
    ];
    for order in bad {
        let put = fx.send("PUT", &layout, Some(json!({"order": order}))).await;
        assert_eq!(put.status, StatusCode::BAD_REQUEST, "{order}: {}", put.body);
    }
    let no_list = fx.send("PUT", &layout, Some(json!({}))).await;
    assert_eq!(no_list.status, StatusCode::BAD_REQUEST, "{}", no_list.body);

    // Nothing changed on either dashboard
    assert_eq!(
        listed_widgets(&fx, &id).await,
        [(first, 0), (second, 1), (third, 2)]
    );
    assert_eq!(listed_widgets(&fx, &other).await, [(foreign, 0)]);

    // A dashboard the account lacks answers 404
    let absent = fx
        .send(
            "PUT",
            "/api/dashboards/no-such-id/layout",
            Some(json!({"order": []})),
        )
        .await;
    assert_eq!(absent.status, StatusCode::NOT_FOUND, "{}", absent.body);
}

fn board_widget_body(board: &str, columns: &[&str], lane: &str) -> Value {
    json!({
        "kind": "board",
        "name": "Sprint board",
        "rows": 2,
        "cols": 3,
        "board_id": board,
        "column_ids": columns,
        "swimlane_id": lane,
    })
}

#[tokio::test]
async fn board_widget_should_store_its_board_columns_and_swimlane() {
    let fx = Fixture::new();
    let id = made_dashboard(&fx, "Sprint").await;
    let widgets = format!("/api/dashboards/{id}/widgets");
    let (board, columns) = fx.board("Work", &["To do", "Doing", "Done"]);
    let lane = fx.lane(&board);

    // Add a board widget naming two columns, one of them twice
    let picked = [
        columns[2].as_str(),
        columns[0].as_str(),
        columns[2].as_str(),
    ];
    let made = fx
        .send(
            "POST",
            &widgets,
            Some(board_widget_body(&board, &picked, &lane)),
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);

    // Read back the board, the columns in the order picked without the repeat, and the swimlane
    assert_eq!(made.body["kind"], "board");
    assert_eq!(made.body["board_id"], board.as_str());
    assert_eq!(made.body["column_ids"], json!([columns[2], columns[0]]));
    assert_eq!(made.body["swimlane_id"], lane.as_str());
    assert_eq!(made.body["text"], "");
    assert_eq!(made.body["html"], "");
    let shown = fx.send("GET", &format!("/api/dashboards/{id}"), None).await;
    assert_eq!(shown.body["widgets"][0], made.body);

    // Rename it, which leaves the board data alone
    let uri = format!("{widgets}/{}", made.body["id"].as_str().expect("id"));
    let renamed = fx
        .send("PATCH", &uri, Some(json!({"name": "Renamed", "rows": 1})))
        .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.body);
    assert_eq!(renamed.body["name"], "Renamed");
    assert_eq!(renamed.body["column_ids"], made.body["column_ids"]);
    assert_eq!(renamed.body["swimlane_id"], lane.as_str());

    // Show it as a tile with its name, an empty body, its board data and an Edit and Delete menu
    let page = fx.send("GET", &format!("/d/{id}"), None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let tile = html_of(&page)
        .split(r#"<section class="dashboard-tile "#)
        .nth(1)
        .and_then(|rest| rest.split("</section>").next())
        .expect("tile");
    assert!(
        tile.contains(r#"<h2 class="dashboard-tile-name">Renamed</h2>"#),
        "{tile}"
    );
    assert!(
        tile.contains(r#"dashboard-tile-body tm-md"></div>"#),
        "{tile}"
    );
    assert!(tile.contains(r#"data-widget-kind="board""#), "{tile}");
    assert!(
        tile.contains(&format!(r#"data-widget-board="{board}""#)),
        "{tile}"
    );
    assert!(
        tile.contains(&format!(
            r#"data-widget-columns="{},{}""#,
            columns[2], columns[0]
        )),
        "{tile}"
    );
    assert!(
        tile.contains(&format!(r#"data-widget-swimlane="{lane}""#)),
        "{tile}"
    );
    assert!(
        tile.contains(r#"data-dash-act="edit-board-widget""#),
        "{tile}"
    );
    assert!(tile.contains(r#"data-dash-act="remove-widget""#), "{tile}");
    assert!(!tile.contains(r#"data-dash-act="edit-widget""#), "{tile}");
}

#[tokio::test]
async fn board_widget_should_refuse_text_on_update() {
    let fx = Fixture::new();
    let id = made_dashboard(&fx, "Sprint").await;
    let widgets = format!("/api/dashboards/{id}/widgets");
    let (board, columns) = fx.board("Work", &["To do"]);
    let lane = fx.lane(&board);

    // Add a board widget, then send it text
    let picked = [columns[0].as_str()];
    let made = fx
        .send(
            "POST",
            &widgets,
            Some(board_widget_body(&board, &picked, &lane)),
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let uri = format!("{widgets}/{}", made.body["id"].as_str().expect("id"));
    let texted = fx.send("PATCH", &uri, Some(json!({"text": "hi"}))).await;
    assert_eq!(texted.status, StatusCode::BAD_REQUEST, "{}", texted.body);
    assert_eq!(
        texted.body["message"],
        "Text applies to markdown widgets only"
    );

    // The widget is as it was
    let shown = fx.send("GET", &format!("/api/dashboards/{id}"), None).await;
    assert_eq!(shown.body["widgets"][0], made.body);
}

#[tokio::test]
async fn board_widget_should_refuse_empty_columns_and_a_missing_swimlane() {
    let fx = Fixture::new();
    let id = made_dashboard(&fx, "Sprint").await;
    let widgets = format!("/api/dashboards/{id}/widgets");
    let (board, columns) = fx.board("Work", &["To do", "Doing"]);
    let (other, other_columns) = fx.board("Other", &["Backlog"]);
    let lane = fx.lane(&board);
    let other_lane = fx.lane(&other);
    let picked = [columns[0].as_str()];

    // Refuse no column and a missing, blank or unknown swimlane, each with its message
    let no_columns = board_widget_body(&board, &[], &lane);
    let mut no_swimlane = board_widget_body(&board, &picked, &lane);
    no_swimlane
        .as_object_mut()
        .expect("object")
        .remove("swimlane_id");
    let mut no_columns_key = board_widget_body(&board, &picked, &lane);
    no_columns_key
        .as_object_mut()
        .expect("object")
        .remove("column_ids");
    let refused = [
        (no_columns, "You must select at least one column"),
        (no_columns_key, "You must select at least one column"),
        (no_swimlane, "You must select a swimlane"),
        (
            board_widget_body(&board, &picked, ""),
            "You must select a swimlane",
        ),
    ];
    for (body, message) in refused {
        let reply = fx.send("POST", &widgets, Some(body.clone())).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{body}: {}",
            reply.body
        );
        assert_eq!(reply.body["message"], message, "{body}");
    }

    // Refuse a column or a swimlane that sits on another board, or on none
    let strays = [
        (
            board_widget_body(&board, &[other_columns[0].as_str()], &lane),
            "A column is not on the board",
        ),
        (
            board_widget_body(&board, &[columns[0].as_str(), "no-such-column"], &lane),
            "A column is not on the board",
        ),
        (
            board_widget_body(&board, &picked, &other_lane),
            "The swimlane is not on the board",
        ),
        (
            board_widget_body(&board, &picked, "no-such-lane"),
            "The swimlane is not on the board",
        ),
    ];
    for (body, message) in strays {
        let reply = fx.send("POST", &widgets, Some(body.clone())).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{body}: {}",
            reply.body
        );
        assert_eq!(reply.body["message"], message, "{body}");
    }

    // Refuse a missing or blank board, and answer 404 for a board that does not exist, whatever
    // else the body lacks
    let mut no_board = board_widget_body(&board, &picked, &lane);
    no_board.as_object_mut().expect("object").remove("board_id");
    let absent = [
        board_widget_body("", &picked, &lane),
        board_widget_body("no-such-board", &picked, &lane),
        board_widget_body("no-such-board", &[], ""),
    ];
    let reply = fx.send("POST", &widgets, Some(no_board)).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    assert_eq!(reply.body["message"], "You must select a board");
    for (body, status) in absent.into_iter().zip([
        StatusCode::BAD_REQUEST,
        StatusCode::NOT_FOUND,
        StatusCode::NOT_FOUND,
    ]) {
        let reply = fx.send("POST", &widgets, Some(body.clone())).await;
        assert_eq!(reply.status, status, "{body}: {}", reply.body);
    }

    // Save nothing, and accept the same widget once it names a column and the swimlane
    let shown = fx.send("GET", &format!("/api/dashboards/{id}"), None).await;
    assert!(
        shown.body["widgets"]
            .as_array()
            .expect("widgets")
            .is_empty()
    );
    let made = fx
        .send(
            "POST",
            &widgets,
            Some(board_widget_body(&board, &picked, &lane)),
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
}

async fn labelled_task(fx: &Fixture, column: &str, label: &str) {
    let task = fx.task(column, "Card").await;
    let reply = fx
        .send(
            "PATCH",
            &format!("/api/tasks/{task}"),
            Some(json!({"labels": [label]})),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
}

async fn first_color_of(fx: &Fixture, board: &str) -> String {
    let colors = fx
        .send("GET", &format!("/api/boards/{board}/colors"), None)
        .await;
    assert_eq!(colors.status, StatusCode::OK, "{}", colors.body);
    colors.body[0]["id"].as_str().expect("id").to_string()
}

#[tokio::test]
async fn board_widget_should_refuse_a_filter_the_board_does_not_hold() {
    let fx = Fixture::new();
    let id = made_dashboard(&fx, "Sprint").await;
    let widgets = format!("/api/dashboards/{id}/widgets");
    let (board, columns) = fx.board("Work", &["To do", "Doing"]);
    let (other, other_columns) = fx.board("Other", &["Backlog"]);
    let lane = fx.lane(&board);

    // Add a widget on the first board, and a label and a color on each board
    labelled_task(&fx, &columns[0], "bug").await;
    labelled_task(&fx, &other_columns[0], "elsewhere").await;
    let color = first_color_of(&fx, &board).await;
    let other_color = first_color_of(&fx, &other).await;
    let picked = [columns[0].as_str()];
    let made = fx
        .send(
            "POST",
            &widgets,
            Some(board_widget_body(&board, &picked, &lane)),
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let uri = format!("{widgets}/{}", made.body["id"].as_str().expect("id"));

    // Refuse a color and a label the board does not hold, each with its message
    let refused = [
        (
            json!({"filter": {"color_id": other_color}}),
            "The color is not on the board",
        ),
        (
            json!({"filter": {"label": "elsewhere"}}),
            "The label is not on the board",
        ),
        (
            json!({"filter": {"color_id": color, "label": "elsewhere"}}),
            "The label is not on the board",
        ),
    ];
    for (body, message) in refused {
        let reply = fx.send("PATCH", &uri, Some(body.clone())).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{body}: {}",
            reply.body
        );
        assert_eq!(reply.body["message"], message, "{body}");
    }

    // Refuse columns and a swimlane the board does not hold, and no column at all
    let strays = [
        (
            json!({"column_ids": [other_columns[0]]}),
            "A column is not on the board",
        ),
        (
            json!({"column_ids": []}),
            "You must select at least one column",
        ),
        (json!({"swimlane_id": ""}), "You must select a swimlane"),
        (
            json!({"swimlane_id": "no-such-lane"}),
            "The swimlane is not on the board",
        ),
    ];
    for (body, message) in strays {
        let reply = fx.send("PATCH", &uri, Some(body.clone())).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{body}: {}",
            reply.body
        );
        assert_eq!(reply.body["message"], message, "{body}");
    }

    // The widget is as it was
    let shown = fx.send("GET", &format!("/api/dashboards/{id}"), None).await;
    assert_eq!(shown.body["widgets"][0], made.body);
    assert_eq!(
        made.body["filter"],
        json!({"color_id": null, "label": null})
    );
}

#[tokio::test]
async fn board_widget_should_keep_a_filter_the_board_holds() {
    // Add a widget on a board with a label and a color
    let fx = Fixture::new();
    let id = made_dashboard(&fx, "Sprint").await;
    let widgets = format!("/api/dashboards/{id}/widgets");
    let (board, columns) = fx.board("Work", &["To do", "Doing"]);
    let lane = fx.lane(&board);
    labelled_task(&fx, &columns[0], "bug").await;
    let color = first_color_of(&fx, &board).await;
    let picked = [columns[0].as_str()];
    let made = fx
        .send(
            "POST",
            &widgets,
            Some(board_widget_body(&board, &picked, &lane)),
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let uri = format!("{widgets}/{}", made.body["id"].as_str().expect("id"));

    // Keep a filter the board holds and the other fields of the edit
    let edit = json!({
        "name": "Mine",
        "description": "Cards of the sprint",
        "column_ids": [columns[1], columns[0]],
        "filter": {"color_id": color, "label": "bug"},
    });
    let kept = fx.send("PATCH", &uri, Some(edit)).await;
    assert_eq!(kept.status, StatusCode::OK, "{}", kept.body);
    assert_eq!(kept.body["name"], "Mine");
    assert_eq!(kept.body["description"], "Cards of the sprint");
    assert_eq!(kept.body["column_ids"], json!([columns[1], columns[0]]));
    assert_eq!(kept.body["swimlane_id"], lane.as_str());
    assert_eq!(
        kept.body["filter"],
        json!({"color_id": color, "label": "bug"})
    );

    // Send a member filter of an older client, which is dropped and replaces the whole filter
    let dropped = fx
        .send(
            "PATCH",
            &uri,
            Some(json!({"filter": {"member": "unassigned"}})),
        )
        .await;
    assert_eq!(dropped.status, StatusCode::OK, "{}", dropped.body);
    assert_eq!(
        dropped.body["filter"],
        json!({"color_id": null, "label": null})
    );
    assert_eq!(dropped.body["description"], "Cards of the sprint");

    // Keep a description of 500 characters and refuse one of 501
    let longest = "é".repeat(BoardWidgetData::MAX_DESCRIPTION_CHARS);
    let kept = fx
        .send("PATCH", &uri, Some(json!({"description": longest})))
        .await;
    assert_eq!(kept.status, StatusCode::OK, "{}", kept.body);
    let too_long = "é".repeat(BoardWidgetData::MAX_DESCRIPTION_CHARS + 1);
    let refused = fx
        .send("PATCH", &uri, Some(json!({"description": too_long})))
        .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(
        refused.body["message"],
        "description must be at most 500 characters"
    );
    let shown = fx.send("GET", &format!("/api/dashboards/{id}"), None).await;
    assert_eq!(shown.body["widgets"][0]["description"], longest);
}

fn column_display(description: &str, subtasks: &str) -> Value {
    json!({
        "description": description,
        "labels": "show",
        "subtasks": subtasks,
        "due_dates": "overdue",
    })
}

#[tokio::test]
async fn board_widget_should_keep_a_display_its_columns_offer() {
    let fx = Fixture::new();
    let id = made_dashboard(&fx, "Sprint").await;
    let widgets = format!("/api/dashboards/{id}/widgets");
    let (board, columns) = fx.board("Work", &["To do", "Doing"]);
    let lane = fx.lane(&board);
    let picked = [columns[0].as_str()];
    let made = fx
        .send(
            "POST",
            &widgets,
            Some(board_widget_body(&board, &picked, &lane)),
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let uri = format!("{widgets}/{}", made.body["id"].as_str().expect("id"));

    // A new widget follows the board and holds no choice
    assert_eq!(
        made.body["display"],
        json!({"mode": "board", "columns": {}})
    );

    // Keep a custom choice for a column of the widget
    let custom = json!({
        "mode": "custom",
        "columns": {columns[0].as_str(): column_display("show", "next_3")},
    });
    let kept = fx
        .send("PATCH", &uri, Some(json!({"display": custom})))
        .await;
    assert_eq!(kept.status, StatusCode::OK, "{}", kept.body);
    assert_eq!(kept.body["display"], custom);
    let shown = fx.send("GET", &format!("/api/dashboards/{id}"), None).await;
    assert_eq!(shown.body["widgets"][0]["display"], custom);

    // Drop the choice of a column an edit takes off the widget
    let narrowed = fx
        .send("PATCH", &uri, Some(json!({"column_ids": [columns[1]]})))
        .await;
    assert_eq!(narrowed.status, StatusCode::OK, "{}", narrowed.body);
    assert_eq!(
        narrowed.body["display"],
        json!({"mode": "custom", "columns": {}})
    );

    // Check the choice against the columns of the same edit, so a new column takes its own
    let both = json!({
        "mode": "custom",
        "columns": {columns[1].as_str(): column_display("hide", "unfinished")},
    });
    let moved = fx
        .send(
            "PATCH",
            &uri,
            Some(json!({"column_ids": [columns[1]], "display": both})),
        )
        .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    assert_eq!(moved.body["display"], both);

    // Go back to the board's settings
    let back = fx
        .send(
            "PATCH",
            &uri,
            Some(json!({"display": {"mode": "board", "columns": {}}})),
        )
        .await;
    assert_eq!(back.status, StatusCode::OK, "{}", back.body);
    assert_eq!(
        back.body["display"],
        json!({"mode": "board", "columns": {}})
    );

    // A rename leaves the display alone
    let kept = fx.send("PATCH", &uri, Some(json!({"display": both}))).await;
    assert_eq!(kept.status, StatusCode::OK, "{}", kept.body);
    let renamed = fx
        .send("PATCH", &uri, Some(json!({"name": "Renamed"})))
        .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.body);
    assert_eq!(renamed.body["display"], both);

    // The tile hands the display to the page's script
    let page = fx.send("GET", &format!("/d/{id}"), None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let attribute = html_of(&page)
        .split(r#"data-widget-display=""#)
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("display attribute");
    let handed: serde_json::Value =
        serde_json::from_str(&attribute.replace("&quot;", "\"")).expect("display json");
    assert_eq!(handed, both);
}

#[tokio::test]
async fn board_widget_should_refuse_a_display_it_cannot_show() {
    let fx = Fixture::new();
    let id = made_dashboard(&fx, "Sprint").await;
    let widgets = format!("/api/dashboards/{id}/widgets");
    let (board, columns) = fx.board("Work", &["To do", "Doing"]);
    let lane = fx.lane(&board);
    let picked = [columns[0].as_str()];
    let made = fx
        .send(
            "POST",
            &widgets,
            Some(board_widget_body(&board, &picked, &lane)),
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let uri = format!("{widgets}/{}", made.body["id"].as_str().expect("id"));
    let shown = columns[0].as_str();

    // Refuse a column the widget does not show, a choice the column settings lack and a choice
    // given to the board's mode
    let mut bad_description = column_display("show", "hide");
    bad_description["description"] = json!("maybe");
    let mut bad_labels = column_display("show", "hide");
    bad_labels["labels"] = json!("");
    let mut bad_due = column_display("show", "hide");
    bad_due["due_dates"] = json!("next_week");
    let refused = [
        (
            json!({"mode": "custom", "columns": {columns[1].as_str(): column_display("show", "hide")}}),
            "A column is not shown by the widget",
        ),
        (
            json!({"mode": "custom", "columns": {"no-such-column": column_display("show", "hide")}}),
            "A column is not shown by the widget",
        ),
        (
            json!({"mode": "custom", "columns": {shown: column_display("show", "next_6")}}),
            "A choice is not one the column settings offer",
        ),
        (
            json!({"mode": "custom", "columns": {shown: bad_description}}),
            "A choice is not one the column settings offer",
        ),
        (
            json!({"mode": "custom", "columns": {shown: bad_labels}}),
            "A choice is not one the column settings offer",
        ),
        (
            json!({"mode": "custom", "columns": {shown: bad_due}}),
            "A choice is not one the column settings offer",
        ),
        (
            json!({"mode": "board", "columns": {shown: column_display("show", "hide")}}),
            "The board's settings take no choice for a column",
        ),
    ];
    for (display, message) in refused {
        let reply = fx
            .send("PATCH", &uri, Some(json!({"display": display})))
            .await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{display}: {}",
            reply.body
        );
        assert_eq!(reply.body["message"], message, "{display}");
    }

    // Refuse a choice for a column the same edit takes off the widget
    let dropped = fx
        .send(
            "PATCH",
            &uri,
            Some(json!({
                "column_ids": [columns[1]],
                "display": {"mode": "custom", "columns": {shown: column_display("show", "hide")}},
            })),
        )
        .await;
    assert_eq!(dropped.status, StatusCode::BAD_REQUEST, "{}", dropped.body);
    assert_eq!(
        dropped.body["message"],
        "A column is not shown by the widget"
    );

    // The widget is as it was
    let after = fx.send("GET", &format!("/api/dashboards/{id}"), None).await;
    assert_eq!(after.body["widgets"][0], made.body);
}

#[tokio::test]
async fn markdown_widget_should_refuse_board_fields_on_update() {
    let fx = Fixture::new();
    let id = made_dashboard(&fx, "Notes").await;
    let widget = made_widget(&fx, &id, "Text").await;
    let uri = format!("/api/dashboards/{id}/widgets/{widget}");

    // Send a markdown widget a filter, a description, columns, a swimlane and a display
    let before = fx.send("GET", &format!("/api/dashboards/{id}"), None).await;
    for body in [
        json!({"filter": {"label": "bug"}}),
        json!({"description": "About"}),
        json!({"column_ids": ["todo"]}),
        json!({"swimlane_id": "main"}),
        json!({"display": {"mode": "board", "columns": {}}}),
    ] {
        let reply = fx.send("PATCH", &uri, Some(body.clone())).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{body}: {}",
            reply.body
        );
        assert_eq!(
            reply.body["message"],
            "A description, columns, swimlane, filter and display apply to board widgets only",
            "{body}"
        );
    }

    // The widget is as it was
    let after = fx.send("GET", &format!("/api/dashboards/{id}"), None).await;
    assert_eq!(after.body, before.body);
}

#[tokio::test]
async fn board_widget_should_answer_not_found_for_another_accounts_board() {
    let fx = open(&seeded().await);
    let a = &fx.a_ids;
    let b = &fx.b_ids;
    let uri = format!("/api/dashboards/{}/widgets", b.dashboard);
    let theirs = Payload::Json(board_widget_body(&a.board, &[a.column.as_str()], &a.lane));
    let ours = Payload::Json(board_widget_body(&b.board, &[b.column.as_str()], &b.lane));
    let stored = || async {
        (
            widget_count(&fx.app, &fx.a_token, &a.dashboard).await,
            widget_count(&fx.app, &fx.b_token, &b.dashboard).await,
        )
    };
    let before = stored().await;

    // B names A's board, column and swimlane with its token and its session, which answer 404
    let bare = Payload::Json(board_widget_body(&a.board, &[], ""));
    for who in [Who::Token(&fx.b_token), Who::Session(&fx.b_cookie)] {
        for attack in [&theirs, &bare] {
            let (status, text) = send(&fx.app, who, &Method::POST, &uri, Some(attack)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{who:?}: {text}");
        }
    }

    // Nothing was saved on either dashboard
    assert_eq!(stored().await, before);

    // B names its own board, column and swimlane, which are saved
    let (status, text) = send(
        &fx.app,
        Who::Token(&fx.b_token),
        &Method::POST,
        &uri,
        Some(&ours),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(stored().await, (before.0, before.1 + 1));
}

async fn widget_count(app: &axum::Router, token: &str, dashboard: &str) -> usize {
    let uri = format!("/api/dashboards/{dashboard}");
    let (status, text) = send(app, Who::Token(token), &Method::GET, &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let shown: Value = serde_json::from_str(&text).expect("json");
    shown["widgets"].as_array().expect("widgets").len()
}

#[tokio::test]
async fn widget_routes_should_not_reach_a_widget_through_another_dashboard() {
    let fx = Fixture::new();
    let owner = made_dashboard(&fx, "Owner").await;
    let other = made_dashboard(&fx, "Other").await;

    // Add a widget to the first dashboard
    let made = fx
        .send(
            "POST",
            &format!("/api/dashboards/{owner}/widgets"),
            Some(widget_body("Mine", "text")),
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let through_other = format!(
        "/api/dashboards/{other}/widgets/{}",
        made.body["id"].as_str().expect("id")
    );

    // Edit and remove it through the second dashboard, which answer 404
    let edit = fx
        .send("PATCH", &through_other, Some(json!({"name": "Stolen"})))
        .await;
    assert_eq!(edit.status, StatusCode::NOT_FOUND, "{}", edit.body);
    let remove = fx.send("DELETE", &through_other, None).await;
    assert_eq!(remove.status, StatusCode::NOT_FOUND, "{}", remove.body);

    // The widget is unchanged on the first dashboard
    let shown = fx
        .send("GET", &format!("/api/dashboards/{owner}"), None)
        .await;
    assert_eq!(shown.body["widgets"][0]["name"], "Mine");
}

#[must_use]
fn tile_of(html: &str) -> &str {
    let start = html
        .find(r#"<section class="dashboard-tile "#)
        .expect("tile start");
    let end = html[start..].find("</section>").expect("tile end") + "</section>".len();
    &html[start..start + end]
}

#[tokio::test]
async fn widget_tile_should_render_a_markdown_widget() {
    let fx = Fixture::new();
    let id = made_dashboard(&fx, "Sprint").await;

    // Add a markdown widget
    let made = fx
        .send(
            "POST",
            &format!("/api/dashboards/{id}/widgets"),
            Some(widget_body("Links <i>", "Say **bold** 1 < 2")),
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let widget_id = made.body["id"].as_str().expect("id");

    // Answer the tile alone
    let reply = fx
        .send(
            "GET",
            &format!("/api/dashboards/{id}/widgets/{widget_id}/tile"),
            None,
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let html = html_of(&reply);

    // Carry its id, name, size, source and rendered body
    assert!(html.trim_start().starts_with("<section "), "{html}");
    assert!(html.trim_end().ends_with("</section>"), "{html}");
    assert!(
        html.contains(&format!(r#"data-widget-id="{widget_id}""#)),
        "{html}"
    );
    assert!(
        html.contains("dashboard-tile-c3 dashboard-tile-r2"),
        "{html}"
    );
    assert!(
        html.contains(r#"<h2 class="dashboard-tile-name">Links &lt;i&gt;</h2>"#),
        "{html}"
    );
    assert!(html.contains("<strong>bold</strong>"), "{html}");
    assert!(html.contains("1 &lt; 2"), "{html}");
    let source = html
        .split(r#"data-widget-text=""#)
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("source");
    assert!(
        source.contains("**bold**") && !source.contains('<'),
        "{source}"
    );
    assert!(!html.contains("<html"), "{html}");
}

#[tokio::test]
async fn widget_tile_should_refuse_a_widget_not_on_the_dashboard() {
    let fx = Fixture::new();
    let owner = made_dashboard(&fx, "Owner").await;
    let other = made_dashboard(&fx, "Other").await;
    let widget_id = made_widget(&fx, &owner, "Mine").await;

    // Ask through the other dashboard, for an id found nowhere and for a missing dashboard, which
    // all answer 404
    for uri in [
        format!("/api/dashboards/{other}/widgets/{widget_id}/tile"),
        format!("/api/dashboards/{owner}/widgets/no-such-widget/tile"),
        format!("/api/dashboards/no-such-dashboard/widgets/{widget_id}/tile"),
    ] {
        let reply = fx.send("GET", &uri, None).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{uri}: {}", reply.body);
    }

    // The owning dashboard still answers it
    let reply = fx
        .send(
            "GET",
            &format!("/api/dashboards/{owner}/widgets/{widget_id}/tile"),
            None,
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
}

#[tokio::test]
async fn dashboard_page_should_render_a_tile_like_the_tile_fragment() {
    let fx = Fixture::new();
    let id = made_dashboard(&fx, "Sprint").await;
    let widget_id = made_widget(&fx, &id, "Links").await;

    // The page holds the same tile markup the fragment answers
    let page = fx.send("GET", &format!("/d/{id}"), None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let fragment = fx
        .send(
            "GET",
            &format!("/api/dashboards/{id}/widgets/{widget_id}/tile"),
            None,
        )
        .await;
    assert_eq!(fragment.status, StatusCode::OK, "{}", fragment.body);
    assert_eq!(tile_of(html_of(&page)), html_of(&fragment).trim());
}

#[tokio::test]
async fn widget_tile_should_render_a_board_widget_with_its_data() {
    let fx = Fixture::new();
    let id = made_dashboard(&fx, "Sprint").await;

    // Add a board widget naming two columns
    let (board, columns) = fx.board("Work", &["To do", "Doing"]);
    let lane = fx.lane(&board);
    let picked = [columns[1].as_str(), columns[0].as_str()];
    let made = fx
        .send(
            "POST",
            &format!("/api/dashboards/{id}/widgets"),
            Some(board_widget_body(&board, &picked, &lane)),
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    let widget_id = made.body["id"].as_str().expect("id");

    // Answer the tile alone
    let reply = fx
        .send(
            "GET",
            &format!("/api/dashboards/{id}/widgets/{widget_id}/tile"),
            None,
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let html = html_of(&reply);

    // Carry the board data the page script draws from, with the board menu and an empty body
    assert!(html.contains(r#"data-widget-kind="board""#), "{html}");
    assert!(
        html.contains(&format!(r#"data-widget-board="{board}""#)),
        "{html}"
    );
    assert!(
        html.contains(&format!(
            r#"data-widget-columns="{},{}""#,
            columns[1], columns[0]
        )),
        "{html}"
    );
    assert!(
        html.contains(&format!(r#"data-widget-swimlane="{lane}""#)),
        "{html}"
    );
    assert!(html.contains("data-widget-display="), "{html}");
    assert!(
        html.contains(r#"data-dash-act="edit-board-widget""#),
        "{html}"
    );
    assert!(
        html.contains(r#"dashboard-tile-body tm-md"></div>"#),
        "{html}"
    );
}
