use axum::http::StatusCode;
use serde_json::{Value, json};

use super::MAX_IMPORT_ROWS;
use super::test_support::{Fixture, Reply, TEST_DOING_COLUMN, TEST_TODO_COLUMN, call_bearer};
use crate::auth::new_api_token_record;
use crate::models::{AuthScope, HistoryKind, InstanceMode, Responsible};

impl Fixture {
    async fn import(&self, board: &str, rows: Vec<Value>) -> Reply {
        let uri = format!("/api/boards/{board}/import");
        self.send("POST", &uri, Some(json!({ "rows": rows }))).await
    }

    /// Makes one task so the board holds its color palette, which a board only gets with its first
    /// task.
    async fn seeded_board(&self) -> (String, Vec<String>) {
        let (board, columns) = self.board("Plans", &[TEST_TODO_COLUMN, TEST_DOING_COLUMN]);
        self.task(&columns[0], "Seed").await;
        (board, columns)
    }

    /// Returns the due date a single task create stores for `due`.
    async fn created_due(&self, column: &str, due: &str) -> Option<String> {
        let body = json!({"column_id": column, "name": "Twin", "due_at": due});
        let reply = self.send("POST", "/api/tasks", Some(body)).await;
        assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
        let id = reply.body["id"].as_str().expect("id");
        self.db.task(id).expect("read").expect("task").due_at
    }
}

const SECOND_LANE: &str = "Second";
const TIMED_DUE: &str = "2030-01-02 15:30";
const BARE_DUE: &str = "2030-01-03";

fn skipped(reply: &Reply) -> Vec<(u64, String)> {
    reply.body["skipped"]
        .as_array()
        .expect("skipped list")
        .iter()
        .map(|entry| {
            (
                entry["row"].as_u64().expect("row number"),
                entry["reason"].as_str().expect("reason").to_string(),
            )
        })
        .collect()
}

#[tokio::test]
async fn rows_import_should_create_valid_rows_and_skip_the_rest() {
    // Seed a board with a second lane, a color and a default color
    let fx = Fixture::new();
    let (board, columns) = fx.seeded_board().await;
    let second_lane = fx.db.create_swimlane(&board, SECOND_LANE).expect("lane");
    let green = fx
        .db
        .list_colors(&board)
        .expect("colors")
        .into_iter()
        .find(|color| color.value == "green")
        .expect("green");
    let default = fx
        .db
        .default_color(&board)
        .expect("read")
        .expect("default color");

    // Import a full row, a blank row and two plain rows
    let rows = vec![
        json!({
            "name": " Write docs ",
            "description": "Why it matters",
            "column": TEST_DOING_COLUMN.to_lowercase(),
            "swimlane": SECOND_LANE.to_uppercase(),
            "color": green.value.to_uppercase(),
            "labels": ["a", " b ", "a"],
            "due_at": TIMED_DUE,
            "estimate_hours": 1.0,
            "points": 3.0,
        }),
        json!({"name": ""}),
        json!({"name": "Plain"}),
        json!({"name": "Dated", "due_at": BARE_DUE}),
    ];
    let reply = fx.import(&board, rows).await;

    // Compare the stored tasks with what the request named and what a single create stores
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["created"], 3);
    assert_eq!(skipped(&reply), [(2, "the task name is empty".to_string())]);
    let timed_due = fx.created_due(&columns[0], TIMED_DUE).await;
    let bare_due = fx.created_due(&columns[0], BARE_DUE).await;
    let tasks = fx.db.board_tasks(&board).expect("tasks");
    let task = |name: &str| tasks.iter().find(|task| task.name == name).expect(name);
    let full = task("Write docs");
    assert_eq!(full.column_id, columns[1]);
    assert_eq!(full.swimlane_id.as_deref(), Some(second_lane.as_str()));
    assert_eq!(full.color_id.as_deref(), Some(green.id.as_str()));
    assert_eq!(full.description, "Why it matters");
    assert_eq!(full.labels, ["a", "b"]);
    assert!(timed_due.is_some());
    assert_eq!(full.due_at, timed_due);
    assert_eq!(full.estimate_hours, Some(1.0));
    assert_eq!(full.size, 2);
    assert_eq!(full.points, Some(3.0));
    let events: Vec<_> = full
        .history
        .iter()
        .filter(|event| event.kind == HistoryKind::Created)
        .map(|event| event.detail.as_str())
        .collect();
    assert_eq!(events, [format!("Task created in {TEST_DOING_COLUMN}")]);
    let plain = task("Plain");
    assert_eq!(plain.column_id, columns[0]);
    assert_eq!(plain.swimlane_id.as_deref(), Some(fx.lane(&board).as_str()));
    assert_eq!(plain.color_id.as_deref(), Some(default.id.as_str()));
    assert_eq!(plain.due_at, None);
    assert!(bare_due.is_some());
    assert_eq!(task("Dated").due_at, bare_due);
}

#[tokio::test]
async fn rows_import_should_skip_each_invalid_row_with_a_reason() {
    // Archive a swimlane so a row can name it
    let fx = Fixture::new();
    let (board, _) = fx.seeded_board().await;
    let archived = fx.db.create_swimlane(&board, "Old").expect("lane");
    let uri = format!("/api/swimlanes/{archived}");
    let closed = fx
        .send("PATCH", &uri, Some(json!({"archived": true})))
        .await;
    assert_eq!(closed.status, StatusCode::OK, "{}", closed.body);

    // Import one row per refusal and a valid row last
    let rows = vec![
        json!({"name": "", "description": "A cell besides the task"}),
        json!({"name": "Column", "column": "Nowhere"}),
        json!({"name": "Lane", "swimlane": "Nowhere"}),
        json!({"name": "Archived", "swimlane": "old"}),
        json!({"name": "Color", "color": "Chartreuse"}),
        json!({"name": "Date", "due_at": "soon"}),
        json!({"name": "Hours", "estimate_hours": -1.0}),
        json!({"name": "Points", "points": -2.0}),
        json!({"name": "Valid"}),
    ];
    let reply = fx.import(&board, rows).await;

    // Each skipped row names its position and reason, and only the valid row is stored
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["created"], 1);
    let reasons = [
        "the task name is empty",
        "unknown column \"Nowhere\"",
        "unknown swimlane \"Nowhere\"",
        "swimlane \"old\" is archived",
        "unknown color \"Chartreuse\"",
        "invalid due_at \"soon\": use RFC3339, \"YYYY-MM-DD HH:MM[:SS]\", or \"YYYY-MM-DD\"",
        "estimate_hours must be a positive number of hours (0 clears the estimate)",
        "points must be a number of at least 0.01 (0 clears the estimate)",
    ];
    let wanted: Vec<_> = reasons
        .iter()
        .enumerate()
        .map(|(index, reason)| (index as u64 + 1, (*reason).to_string()))
        .collect();
    assert_eq!(skipped(&reply), wanted);
    let names: Vec<_> = fx
        .db
        .board_tasks(&board)
        .expect("tasks")
        .into_iter()
        .map(|task| task.name)
        .collect();
    assert_eq!(names, ["Seed", "Valid"]);
}

#[tokio::test]
async fn rows_import_should_cap_the_rows() {
    let fx = Fixture::new();
    let (board, _) = fx.seeded_board().await;

    // An empty list is refused
    let empty = fx.import(&board, Vec::new()).await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST, "{}", empty.body);

    // Import two rows past the cap
    let rows = (0..MAX_IMPORT_ROWS + 2)
        .map(|n| json!({"name": format!("Row {n}")}))
        .collect();
    let reply = fx.import(&board, rows).await;

    // The cap rows are stored and the two beyond it are skipped
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["created"], MAX_IMPORT_ROWS);
    let over = "over the row limit".to_string();
    let first_over = MAX_IMPORT_ROWS as u64 + 1;
    assert_eq!(
        skipped(&reply),
        [(first_over, over.clone()), (first_over + 1, over)]
    );
    let held = fx.db.board_tasks(&board).expect("tasks").len();
    assert_eq!(held, MAX_IMPORT_ROWS + 1);
}

#[tokio::test]
async fn rows_import_should_create_nothing_past_the_task_quota() {
    const LIMIT: u32 = 2;

    // Give a member a board that already holds one task of a two-task quota
    let fx = Fixture::new();
    fx.db.apply_mode(InstanceMode::Multi).expect("mode");
    let bob = fx.db.create_user("bob").expect("member");
    let (record, token) = new_api_token_record(&bob, "bob", AuthScope::Admin, None);
    fx.db.create_api_token(&record).expect("token");
    let board = fx.db.create_board(&bob, "Bob's").expect("board");
    let lane = fx.db.create_swimlane(&board, "Lane").expect("lane");
    let column = fx.db.create_column(&board, "Todo", None).expect("column");
    fx.db
        .update_instance_settings(|settings| settings.quotas.tasks_per_board = LIMIT)
        .expect("quota");
    fx.db
        .create_task(&column, Some(&lane), "Held", 1, None)
        .expect("task");
    let uri = format!("/api/boards/{board}/import");
    let rows = |names: &[&str]| json!({"rows": names.iter().map(|name| json!({"name": name})).collect::<Vec<_>>()});

    // An import that would pass the quota writes nothing
    let refused = call_bearer(
        &fx.app,
        &token,
        "POST",
        &uri,
        Some(rows(&["One", "Two", "Three"])),
    )
    .await;

    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(refused.code.as_deref(), Some("quota_exceeded"));
    assert_eq!(fx.cell(&board, &column), ["Held"]);

    // An import that fits is stored
    let fitting = call_bearer(&fx.app, &token, "POST", &uri, Some(rows(&["One"]))).await;
    assert_eq!(fitting.status, StatusCode::OK, "{}", fitting.body);
    assert_eq!(fx.cell(&board, &column), ["Held", "One"]);
}

#[tokio::test]
async fn rows_import_should_append_to_the_bottom_of_a_cell_in_file_order() {
    let fx = Fixture::new();
    let (board, columns) = fx.seeded_board().await;

    let rows = vec![json!({"name": "First"}), json!({"name": "Second"})];
    let reply = fx.import(&board, rows).await;

    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(fx.cell(&board, &columns[0]), ["Seed", "First", "Second"]);
}

#[tokio::test]
async fn rows_import_should_skip_a_row_a_column_rule_refuses() {
    let fx = Fixture::new();
    let (board, columns) = fx.seeded_board().await;

    // Guard the second column with a rule a bare row cannot meet
    let rules = json!({"column_rules": {"columns": {&columns[1]: {"sections": ["Done when"]}}}});
    fx.db
        .set_board_config(&board, rules.as_object().expect("object"))
        .expect("rules");

    // Import one row into the guarded column and one into the open column
    let rows = vec![
        json!({"name": "Guarded", "column": TEST_DOING_COLUMN}),
        json!({"name": "Open", "column": TEST_TODO_COLUMN}),
    ];
    let reply = fx.import(&board, rows).await;

    // The guarded row is skipped with the rule's message and the other row is stored
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["created"], 1);
    let refused = skipped(&reply);
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].0, 1);
    assert!(
        refused[0].1.starts_with(&format!(
            "column \"{TEST_DOING_COLUMN}\" refuses this task:"
        )),
        "{}",
        refused[0].1
    );
    assert!(fx.cell(&board, &columns[1]).is_empty());
    assert_eq!(fx.cell(&board, &columns[0]), ["Seed", "Open"]);
}

#[tokio::test]
async fn rows_import_should_ignore_a_full_wip_limit() {
    let fx = Fixture::new();
    let (board, columns) = fx.seeded_board().await;

    // Fill a column to its limit of one
    fx.db.set_column_wip(&columns[1], Some(1)).expect("limit");
    fx.task(&columns[1], "Held").await;

    // Import two more rows into it
    let rows = vec![
        json!({"name": "Over", "column": TEST_DOING_COLUMN}),
        json!({"name": "Over too", "column": TEST_DOING_COLUMN}),
    ];
    let reply = fx.import(&board, rows).await;

    // Both are stored past the limit
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["created"], 2);
    assert_eq!(fx.cell(&board, &columns[1]), ["Held", "Over", "Over too"]);
}

#[tokio::test]
async fn rows_import_should_give_each_task_the_boards_default_member() {
    let fx = Fixture::new();
    let (board, _) = fx.seeded_board().await;

    // Make the creator the board's default member
    let uri = format!("/api/boards/{board}/config");
    let set = fx
        .send("PUT", &uri, Some(json!({"default_member": "creator"})))
        .await;
    assert_eq!(set.status, StatusCode::OK, "{}", set.body);

    // Import a row that names no member
    let reply = fx.import(&board, vec![json!({"name": "Owned"})]).await;

    // The stored task holds the default member
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let tasks = fx.db.board_tasks(&board).expect("tasks");
    let owned = tasks
        .iter()
        .find(|task| task.name == "Owned")
        .expect("task");
    assert_eq!(owned.member_ids, [fx.admin.as_str()]);
}

#[tokio::test]
async fn rows_import_should_assign_members_and_responsible() {
    let fx = Fixture::new();
    let (board, _) = fx.seeded_board().await;

    // Default to the creator without making it responsible, so only the row can name one
    let uri = format!("/api/boards/{board}/config");
    let config = json!({"default_member": "creator", "default_member_responsible": false});
    let set = fx.send("PUT", &uri, Some(config)).await;
    assert_eq!(set.status, StatusCode::OK, "{}", set.body);

    // Import a row that names the member and the responsible with other casing and spacing
    let row = json!({"name": "Owned", "members": " ADMIN , admin", "responsible": "Admin"});
    let reply = fx.import(&board, vec![row, json!({"name": "Bare"})]).await;

    // The stored task holds the member and the responsible, and a row without them has no responsible
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let tasks = fx.db.board_tasks(&board).expect("tasks");
    let task = |name: &str| tasks.iter().find(|task| task.name == name).expect(name);
    let owned = task("Owned");
    assert_eq!(owned.member_ids, [fx.admin.as_str()]);
    assert_eq!(
        owned.responsible,
        Some(Responsible::Member {
            id: fx.admin.as_str().to_string()
        })
    );
    assert_eq!(task("Bare").member_ids, [fx.admin.as_str()]);
    assert_eq!(task("Bare").responsible, None);
}

#[tokio::test]
async fn rows_import_should_drop_unknown_member_names() {
    let fx = Fixture::new();
    let (board, _) = fx.seeded_board().await;

    // Default to the creator so a row that matches no name has a member to keep
    let uri = format!("/api/boards/{board}/config");
    let set = fx
        .send("PUT", &uri, Some(json!({"default_member": "creator"})))
        .await;
    assert_eq!(set.status, StatusCode::OK, "{}", set.body);

    // Import a row that names a stranger and the admin, and one that names only a stranger
    let rows = vec![
        json!({"name": "Mixed", "members": "ghost, admin"}),
        json!({"name": "Alone", "members": "ghost", "responsible": "ghost"}),
    ];
    let reply = fx.import(&board, rows).await;

    // Both rows import, the stranger is dropped and the row with no match keeps the default
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["created"], 2);
    assert!(skipped(&reply).is_empty());
    let tasks = fx.db.board_tasks(&board).expect("tasks");
    let task = |name: &str| tasks.iter().find(|task| task.name == name).expect(name);
    assert_eq!(task("Mixed").member_ids, [fx.admin.as_str()]);
    assert_eq!(task("Alone").member_ids, [fx.admin.as_str()]);
}

#[tokio::test]
async fn rows_import_should_skip_a_row_with_a_subtask_name_past_its_cap() {
    let fx = Fixture::new();
    let (board, _) = fx.seeded_board().await;

    // Import a row with a name past the cap, a row at the cap and a row with too many subtasks
    let at_cap = "a".repeat(500);
    let over_cap = "a".repeat(501);
    let rows = vec![
        json!({"name": "Long", "subtasks": format!("Short\n{over_cap}")}),
        json!({"name": "Edge", "subtasks": at_cap}),
        json!({"name": "Many", "subtasks": "s\n".repeat(1001)}),
    ];
    let reply = fx.import(&board, rows).await;

    // The long rows are skipped with their reasons and the row at the cap is stored
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["created"], 1);
    assert_eq!(
        skipped(&reply),
        [
            (1, "subtask name must be at most 500 characters".to_string()),
            (3, "too many subtasks".to_string()),
        ]
    );
    let tasks = fx.db.board_tasks(&board).expect("tasks");
    assert!(tasks.iter().all(|task| task.name != "Long"));
    assert!(tasks.iter().any(|task| task.name == "Edge"));
}

#[tokio::test]
async fn rows_import_should_create_subtasks_with_their_done_state() {
    let fx = Fixture::new();
    let (board, _) = fx.seeded_board().await;

    // Import a row whose subtasks mix both markers, a bare line, blank lines and CRLF
    let text = "[X] Draft\r\n[x] Lower\n[ ] Review\n[   ] Spaced\n\n   \nBare line\n[X]\n[abc] Odd";
    let reply = fx
        .import(&board, vec![json!({"name": "Parent", "subtasks": text})])
        .await;

    // The stored subtasks keep the order, the names and the done state
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let tasks = fx.db.board_tasks(&board).expect("tasks");
    let parent = tasks
        .iter()
        .find(|task| task.name == "Parent")
        .expect("task");
    let stored: Vec<_> = parent
        .subtasks
        .iter()
        .map(|sub| (sub.name.as_str(), sub.done))
        .collect();
    let expected = [
        ("Draft", true),
        ("Lower", true),
        ("Review", false),
        ("Spaced", false),
        ("Bare line", false),
        ("[abc] Odd", false),
    ];
    assert_eq!(stored, expected);
}

#[tokio::test]
async fn rows_import_should_answer_not_found_for_another_accounts_board() {
    let fx = Fixture::new();
    let guest = fx.db.create_user("guest").expect("user");
    let theirs = fx.db.create_board(&guest, "Theirs").expect("board");
    fx.db.create_column(&theirs, "Todo", None).expect("column");
    let rows = vec![json!({"name": "Sneak"})];

    for id in [theirs.as_str(), "no-such-board"] {
        let refused = fx.import(id, rows.clone()).await;
        assert_eq!(
            refused.status,
            StatusCode::NOT_FOUND,
            "{id}: {}",
            refused.body
        );
    }

    assert!(fx.db.board_tasks(&theirs).expect("tasks").is_empty());
}
