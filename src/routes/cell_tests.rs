use axum::http::StatusCode;
use tower::ServiceExt;

use super::router;
use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::held_disk;
use crate::db::support::{with_disk, with_limits};
use crate::db::{Db, SwimlanePatch};
use crate::{AppState, BODY_LIMIT_BYTES};

/// Cards a Done cell shows before its "Load more tasks" button.
const FIRST_PAGE_CARDS: usize = 20;

/// Cards past the first page of the Done cell the fixture fills.
const PAST_FIRST_PAGE_CARDS: usize = 2;

struct Fixture {
    app: axum::Router,
    db: Db,
    cookie: String,
    board_id: String,
    lane: String,
    plain: String,
    sorted: String,
    done: String,
    other_column: String,
    other_lane: String,
}

fn fixture() -> (tempfile::TempDir, Fixture) {
    // Open a database with a signed-in owner
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cells.redb");
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    let user_id = db.create_user("admin").expect("create user");
    let session = db.create_session(&user_id, "").expect("session");

    // Lay out a board with a plain, a sorted and a done column
    let board_id = db.create_board(&user_id, "Cells").expect("board");
    let plain = db.create_column(&board_id, "Plain", None).expect("column");
    let sorted = db.create_column(&board_id, "Sorted", None).expect("column");
    let done = db.create_column(&board_id, "Done", None).expect("column");
    db.set_column_config(&sorted, r#"{"sorting":"name"}"#)
        .expect("sorting");
    db.set_column_done(&done, true).expect("done");
    let lane = db.create_swimlane(&board_id, "Lane").expect("lane");

    // Fill the sorted column out of order and the done column past its first page
    for name in ["Charlie", "Alpha", "Bravo"] {
        db.create_task(&sorted, Some(&lane), name, 0, None)
            .expect("task");
    }
    for at in 0..FIRST_PAGE_CARDS + PAST_FIRST_PAGE_CARDS {
        db.create_task(&done, Some(&lane), &format!("Done {at}"), 0, None)
            .expect("task");
    }

    // Add a second board whose ids the first board's routes must refuse
    let other = db.create_board(&user_id, "Elsewhere").expect("board");
    let other_column = db.create_column(&other, "Column", None).expect("column");
    let other_lane = db.create_swimlane(&other, "Lane").expect("lane");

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
        db,
        cookie: format!("session={session}"),
        board_id,
        lane,
        plain,
        sorted,
        done,
        other_column,
        other_lane,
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

fn cell_uri(fx: &Fixture, column: &str, lane: &str) -> String {
    format!("/api/boards/{}/cells/{column}/{lane}", fx.board_id)
}

async fn cell(fx: &Fixture, column: &str) -> String {
    let (status, html) = get(fx, &cell_uri(fx, column, &fx.lane)).await;
    assert_eq!(status, StatusCode::OK, "{html}");
    html
}

#[tokio::test]
async fn cell_fragment_should_group_a_done_cell_by_date() {
    let (_dir, fx) = fixture();

    let html = cell(&fx, &fx.done).await;

    // Check the date group and the cards of the first page
    assert!(
        html.contains("<div class=\"done-group-label\" data-done-today>Today</div>"),
        "{html}"
    );
    assert_eq!(
        html.matches("<article class=\"task-card").count(),
        FIRST_PAGE_CARDS + PAST_FIRST_PAGE_CARDS,
        "{html}"
    );

    // Check the cards past the first page and the button that shows them
    let hidden = html
        .split("<article")
        .skip(1)
        .filter(|card| {
            card.split('>')
                .next()
                .is_some_and(|tag| tag.ends_with(" hidden"))
        })
        .count();
    assert_eq!(
        hidden, PAST_FIRST_PAGE_CARDS,
        "the cards past the first page stay hidden: {html}"
    );
    assert!(
        html.contains("<button type=\"button\" class=\"archive-load-more\" data-load-more>"),
        "{html}"
    );
    assert!(
        !html.contains("class=\"task-list\""),
        "the fragment holds the children only: {html}"
    );
}

#[tokio::test]
async fn cell_fragment_should_keep_a_sorted_columns_order() {
    let (_dir, fx) = fixture();

    let html = cell(&fx, &fx.sorted).await;

    let at = |name: &str| {
        html.find(&format!("data-task-name=\"{name}\""))
            .unwrap_or_else(|| panic!("{name} missing: {html}"))
    };
    assert!(at("Alpha") < at("Bravo"), "{html}");
    assert!(at("Bravo") < at("Charlie"), "{html}");
}

#[tokio::test]
async fn cell_fragment_should_refuse_a_column_or_lane_of_another_board() {
    let (_dir, fx) = fixture();
    let absent = "no-such-id";

    for (column, lane) in [
        (fx.other_column.as_str(), fx.lane.as_str()),
        (fx.plain.as_str(), fx.other_lane.as_str()),
        (absent, fx.lane.as_str()),
        (fx.plain.as_str(), absent),
    ] {
        let (status, body) = get(&fx, &cell_uri(&fx, column, lane)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{column} {lane}: {body}");
    }
}

#[tokio::test]
async fn cell_fragment_should_refuse_an_archived_lane() {
    let (_dir, fx) = fixture();

    // Archive a spare lane of the board
    let spare = fx.db.create_swimlane(&fx.board_id, "Spare").expect("lane");
    let patch = SwimlanePatch {
        archived: Some(true),
        ..SwimlanePatch::default()
    };
    fx.db.update_swimlane(&spare, &patch).expect("archive");

    let (status, body) = get(&fx, &cell_uri(&fx, &fx.plain, &spare)).await;

    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test]
async fn board_page_should_render_a_cell_like_the_cell_fragment() {
    let (_dir, fx) = fixture();

    // Load the board page
    let (status, page) = get(&fx, &format!("/b/{}", fx.board_id)).await;
    assert_eq!(status, StatusCode::OK);

    // Look for each fragment inside the page
    for column in [&fx.sorted, &fx.done] {
        let fragment = cell(&fx, column).await;
        assert!(
            page.contains(fragment.trim()),
            "the page draws the list of {column} unlike its fragment: {fragment}"
        );
    }
}
