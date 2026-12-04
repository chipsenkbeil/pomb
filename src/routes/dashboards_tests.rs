use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use super::test_support::{Fixture, Payload, Who, open, seeded, send};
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
