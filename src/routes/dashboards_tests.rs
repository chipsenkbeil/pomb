use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use super::test_support::{Fixture, Payload, Reply, Who, open, seeded, send};
use crate::db::MAX_DASHBOARDS;
use crate::models::DashboardRow;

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
    assert!(html.contains("No widgets yet"));
    assert!(html.contains(r#"id="dashboard-edit-layout">Edit layout</button>"#));
    assert!(html.contains(&format!(r#"<a href="/d/{id}/settings">Settings</a>"#)));

    // Edit layout opens a bar with Done and nothing else, and it starts closed
    let bar = html
        .split(r#"id="dashboard-edit-bar""#)
        .nth(1)
        .and_then(|rest| rest.split("</div>").next())
        .expect("edit bar");
    assert!(bar.starts_with(" hidden>"), "{bar}");
    assert!(bar.contains("Edit layout"), "{bar}");
    assert!(
        bar.contains(r#"id="dashboard-edit-done">Done</button>"#),
        "{bar}"
    );
    assert_eq!(bar.matches("<button").count(), 1, "{bar}");
    assert!(html.contains(r#"data-page="dashboard""#));

    // An id the account lacks answers 404
    let missing = fx.send("GET", "/d/no-such-id", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "{}", missing.body);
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
