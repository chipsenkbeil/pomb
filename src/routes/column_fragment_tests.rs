use axum::http::StatusCode;
use tower::ServiceExt;

use super::router;
use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::held_disk;
use crate::db::support::{with_disk, with_limits};
use crate::db::{Db, SwimlanePatch};
use crate::{AppState, BODY_LIMIT_BYTES};

struct Fixture {
    app: axum::Router,
    cookie: String,
    board_id: String,
    column: String,
    open_lanes: Vec<String>,
    archived_lane: String,
    other_column: String,
    foreign_column: String,
}

fn fixture() -> (tempfile::TempDir, Fixture) {
    // Open a database with a signed-in owner
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("columns.redb");
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    let user_id = db.create_user("admin").expect("create user");
    let session = db.create_session(&user_id, "").expect("session");

    // Lay out a board with a watched column, a second column and three lanes
    let board_id = db.create_board(&user_id, "Columns").expect("board");
    let column = db.create_column(&board_id, "Doing", None).expect("column");
    db.create_column(&board_id, "Later", None).expect("column");
    let first = db.create_swimlane(&board_id, "First").expect("lane");
    let second = db.create_swimlane(&board_id, "Second").expect("lane");
    let archived_lane = db.create_swimlane(&board_id, "Frozen").expect("lane");

    // Put two cards in the open lanes and one in the lane that is about to be archived
    for (lane, name) in [
        (&first, "One"),
        (&second, "Two"),
        (&archived_lane, "Frozen"),
    ] {
        db.create_task(&column, Some(lane), name, 0, None)
            .expect("task");
    }
    let patch = SwimlanePatch {
        archived: Some(true),
        ..SwimlanePatch::default()
    };
    db.update_swimlane(&archived_lane, &patch).expect("archive");

    // The open lanes in the order the board shows them
    let open_lanes = db
        .list_swimlanes(&board_id)
        .expect("lanes")
        .into_iter()
        .filter(|lane| !lane.archived)
        .map(|lane| lane.id)
        .collect();

    // Add a second board whose column the first board's route must refuse
    let other = db.create_board(&user_id, "Elsewhere").expect("board");
    let other_column = db.create_column(&other, "Column", None).expect("column");

    // Add a board of another account too
    let stranger = db.create_user("stranger").expect("create user");
    let foreign = db.create_board(&stranger, "Foreign").expect("board");
    let foreign_column = db.create_column(&foreign, "Column", None).expect("column");

    // Serve the app over the database
    let app = router(with_limits(
        with_disk(
            AppState::new(db.clone(), None, passkey_mode()),
            held_disk(&db),
        ),
        unthrottled_limits(),
    ));
    let fixture = Fixture {
        app,
        cookie: format!("session={session}"),
        board_id,
        column,
        open_lanes,
        archived_lane,
        other_column,
        foreign_column,
    };
    (dir, fixture)
}

async fn get(fx: &Fixture, uri: &str) -> (StatusCode, String) {
    let request = axum::http::Request::builder()
        .method("GET")
        .uri(uri)
        .header("cookie", &fx.cookie)
        .body(axum::body::Body::empty())
        .expect("request");
    let response = fx.app.clone().oneshot(request).await.expect("oneshot");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), BODY_LIMIT_BYTES)
        .await
        .expect("body");
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

fn fragment_uri(fx: &Fixture, column: &str) -> String {
    format!("/api/boards/{}/columns/{column}/fragment", fx.board_id)
}

async fn fragment(fx: &Fixture) -> String {
    let (status, html) = get(fx, &fragment_uri(fx, &fx.column)).await;
    assert_eq!(status, StatusCode::OK, "{html}");
    html
}

/// Returns the pieces of `html` that start at `open` and end at `close`.
fn pieces<'a>(html: &'a str, open: &str, close: &str) -> Vec<&'a str> {
    html.match_indices(open)
        .map(|(start, _)| {
            let end = html[start..].find(close).expect("closing tag") + close.len();
            &html[start..start + end]
        })
        .collect()
}

#[tokio::test]
async fn column_fragment_should_render_the_header_and_a_cell_per_open_lane() {
    let (_dir, fx) = fixture();

    let html = fragment(&fx).await;

    // Check the one header and its column
    let heads = pieces(&html, "<th class=\"columnHeader", "</th>");
    assert_eq!(heads.len(), 1, "{html}");
    assert!(
        heads[0].contains(&format!("data-column-id=\"{}\"", fx.column)),
        "{html}"
    );
    assert!(!html.contains("<tr"), "the fragment holds no row: {html}");

    // Check the cells, one per open lane in lane order
    let cells = pieces(&html, "<td class=\"board-cell", "</td>");
    let lanes: Vec<&str> = fx.open_lanes.iter().map(String::as_str).collect();
    let found: Vec<String> = cells
        .iter()
        .map(|cell| {
            let tag = cell.split('>').next().expect("tag");
            assert!(
                tag.contains(&format!("data-column-id=\"{}\"", fx.column)),
                "{cell}"
            );
            let at = tag.find("data-swimlane-id=\"").expect("lane id") + 18;
            tag[at..].split('"').next().expect("lane").to_string()
        })
        .collect();
    assert_eq!(found, lanes, "{html}");
    assert!(html.contains("data-task-name=\"One\""), "{html}");
    assert!(html.contains("data-task-name=\"Two\""), "{html}");
}

#[tokio::test]
async fn column_fragment_should_refuse_a_column_of_another_board() {
    let (_dir, fx) = fixture();

    for column in [fx.other_column.as_str(), "no-such-id"] {
        let (status, body) = get(&fx, &fragment_uri(&fx, column)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{column}: {body}");
    }
}

#[tokio::test]
async fn column_fragment_should_refuse_a_column_of_another_account() {
    let (_dir, fx) = fixture();

    let (status, body) = get(&fx, &fragment_uri(&fx, &fx.foreign_column)).await;

    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test]
async fn column_fragment_should_skip_an_archived_lane_and_its_counts() {
    let (_dir, fx) = fixture();

    let html = fragment(&fx).await;

    assert!(
        !html.contains(&fx.archived_lane),
        "an archived lane has no cell: {html}"
    );
    assert!(!html.contains("data-task-name=\"Frozen\""), "{html}");
    assert!(html.contains("data-task-count=\"2\""), "{html}");
}

#[tokio::test]
async fn board_page_should_render_a_column_like_the_column_fragment() {
    let (_dir, fx) = fixture();

    // Load the board page and the fragment
    let (status, page) = get(&fx, &format!("/b/{}", fx.board_id)).await;
    assert_eq!(status, StatusCode::OK);
    let html = fragment(&fx).await;

    // Look for each header and cell of the fragment inside the page
    let heads = pieces(&html, "<th class=\"columnHeader", "</th>");
    let cells = pieces(&html, "<td class=\"board-cell", "</td>");
    assert_eq!(heads.len(), 1, "{html}");
    assert_eq!(cells.len(), fx.open_lanes.len(), "{html}");
    for piece in heads.into_iter().chain(cells) {
        assert!(
            page.contains(piece),
            "the page draws a part of the column unlike its fragment: {piece}"
        );
    }
}
