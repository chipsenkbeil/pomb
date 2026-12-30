use std::collections::HashMap;
use std::fs;
use std::future::IntoFuture;
use std::io::{BufRead, Cursor};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Barrier, Mutex};

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::Response;
use axum::routing::{get, post};
use chrono::{DateTime, Duration, Utc};
use clap::{CommandFactory, Parser, ValueEnum};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::{
    AddArgs, AttachArgs, BoardArgs, BoardCommand, Card, CommentKind, FenceArgs, LabelArgs,
    LinkArgs, LinkKind, LsArgs, MoveArgs, NoteArgs, OutcomeArgs, ShowArgs, TokenSource, connect,
    exit_status, failure_object, report, resolve, run, token_from_stdin, usage,
};
use crate::auth::{AuthChoice, SignIn, new_api_token_record};
use crate::client::{Client, Limits};
use crate::db::support::with_disk;
use crate::db::{AccountDb, Db, FencedWrite, NewComment};
use crate::disk::DiskGuard;
use crate::models::{
    AccountId, Actor, ActorKind, AuthScope, BoardRole, DiskLimits, Owner, OwnerHolder, WriterKind,
};
use crate::routes::test_support::{TEST_SHIPPED_COLUMN, held_disk, refuse_over_limits};
use crate::{AppState, Args, BODY_LIMIT_BYTES, Command, routes};

const BOARD: &str = "Pomb";
const BACKLOG: &str = "Backlog";
const DOING: &str = "Doing";

/// Seconds the short limits wait to connect.
const CONNECT_WAIT_SECS: u64 = 5;

/// Milliseconds the short limits allow one request in all.
const TOTAL_WAIT_MILLIS: u64 = 300;

struct Server {
    _dir: tempfile::TempDir,
    app: Router,
    url: String,
    token: String,
    admin: String,
    db: Db,
    disk: DiskGuard,
    board_id: String,
    backlog: String,
    doing: String,
    shipped: String,
}

struct Seeded {
    docs: String,
    client: String,
    triage: String,
    review: String,
    ship: String,
}

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    tokio::spawn(
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .into_future(),
    );
    url
}

async fn start() -> Server {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("board-cli.redb");
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    let owner: AccountId = db.create_user("admin").expect("create user");
    let (record, token) = new_api_token_record(&owner, "reader", AuthScope::Read, None);
    db.create_api_token(&record).expect("reader token");
    let (record, admin) = new_api_token_record(&owner, "writer", AuthScope::Admin, None);
    db.create_api_token(&record).expect("admin token");
    let board_id = db.create_board(&owner, BOARD).expect("board");
    for starter in db.list_boards().expect("boards") {
        if starter.id != board_id {
            db.delete_board(&starter.id).expect("delete starter board");
        }
    }
    let backlog = db.create_column(&board_id, BACKLOG, None).expect("column");
    let doing = db.create_column(&board_id, DOING, None).expect("column");
    let shipped = db
        .create_column(&board_id, TEST_SHIPPED_COLUMN, None)
        .expect("column");
    db.set_column_done(&shipped, true).expect("done column");
    let sign_in = SignIn::new(AuthChoice::Default, "127.0.0.1", None).expect("sign in");
    let state = with_disk(AppState::new(db.clone(), None, sign_in), held_disk(&db));
    let disk = state.disk.clone();
    let app = routes::router(state);
    let url = serve(app.clone()).await;
    let server = Server {
        _dir: dir,
        app,
        url,
        token,
        admin,
        db,
        disk,
        board_id,
        backlog,
        doing,
        shipped,
    };
    server.name_sizes().await;
    server
}

impl Server {
    async fn api(&self, method: &str, uri: &str, body: Option<Value>) -> Value {
        let mut builder = axum::http::Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {}", self.admin));
        let body = match body {
            Some(value) => {
                builder = builder.header("content-type", "application/json");
                axum::body::Body::from(value.to_string())
            }
            None => axum::body::Body::empty(),
        };
        let response = self
            .app
            .clone()
            .oneshot(builder.body(body).expect("request"))
            .await
            .expect("oneshot");
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), BODY_LIMIT_BYTES)
            .await
            .expect("body");
        let text = String::from_utf8_lossy(&bytes).into_owned();
        assert!(
            status.is_success(),
            "{method} {uri} answered {status}: {text}"
        );
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    async fn name_sizes(&self) {
        let colors = self
            .api(
                "GET",
                &format!("/api/boards/{}/colors", self.board_id),
                None,
            )
            .await;
        for (value, label) in [
            ("yellow", "1 Pomodoro"),
            ("green", "2 Pomodori"),
            ("blue", "3 Pomodori"),
            ("red", ">3 Pomodori"),
        ] {
            let id = self.color(&colors, value);
            let uri = format!("/api/boards/{}/colors/{id}", self.board_id);
            self.api("PATCH", &uri, Some(json!({"label": label}))).await;
        }
    }

    fn color(&self, colors: &Value, value: &str) -> String {
        colors
            .as_array()
            .expect("colors")
            .iter()
            .find(|color| color["value"] == value)
            .and_then(|color| color["id"].as_str())
            .expect("color id")
            .to_string()
    }

    async fn color_id(&self, value: &str) -> String {
        let colors = self
            .api(
                "GET",
                &format!("/api/boards/{}/colors", self.board_id),
                None,
            )
            .await;
        self.color(&colors, value)
    }

    async fn card(&self, column: &str, name: &str, color: Option<&str>, labels: &[&str]) -> String {
        let color_id = match color {
            Some(value) => Some(self.color_id(value).await),
            None => None,
        };
        let id = self
            .db
            .create_task(column, None, name, 0, color_id.as_deref())
            .expect("task");
        let labels: Vec<String> = labels.iter().map(ToString::to_string).collect();
        self.db.set_task_labels(&id, &labels).expect("labels");
        id
    }

    async fn grab(&self, task: &str, name: &str, ttl_seconds: u64) {
        let body = json!({"name": name, "ttl_seconds": ttl_seconds});
        self.api("POST", &format!("/api/tasks/{task}/owner"), Some(body))
            .await;
    }

    async fn live_fence(&self, task: &str) -> u64 {
        let card = self.api("GET", &format!("/api/tasks/{task}"), None).await;
        assert_eq!(card["owner"]["live"], true, "{card}");
        card["owner"]["fence"].as_u64().expect("fence")
    }

    async fn snapshot(&self, task: &str) -> Value {
        json!([
            self.api("GET", &format!("/api/tasks/{task}"), None).await,
            self.api("GET", &format!("/api/tasks/{task}/comments"), None)
                .await,
            self.api("GET", &format!("/api/tasks/{task}/links"), None)
                .await,
        ])
    }

    fn comment(&self, task: &str, new: NewComment<'_>) {
        let written = self
            .db
            .add_comment(task, new, Actor::SYSTEM, None)
            .expect("comment");
        assert!(matches!(written, FencedWrite::Written(_)));
    }

    async fn seed(&self) -> Seeded {
        let docs = self
            .card(&self.backlog, "Write the docs", Some("green"), &["docs"])
            .await;
        let client = self
            .card(
                &self.doing,
                "Build the client",
                Some("red"),
                &["cli", "rust"],
            )
            .await;
        let triage = self.card(&self.backlog, "Triage inbox", None, &[]).await;
        let review = self
            .card(&self.doing, "Review the diff", Some("blue"), &["review"])
            .await;
        let ship = self
            .card(&self.shipped, "Ship the thing", Some("yellow"), &[])
            .await;
        for (name, done) in [("Client reads the env", true), ("ls works", false)] {
            let subtask = self
                .db
                .add_subtask(&client, name)
                .expect("subtask")
                .expect("task");
            self.db
                .update_subtask(&client, &subtask.id, None, Some(done))
                .expect("tick");
        }
        self.grab(&client, "agent-7", 3600).await;
        self.grab(&review, "agent-9", 3600).await;
        Seeded {
            docs,
            client,
            triage,
            review,
            ship,
        }
    }

    async fn run(&self, args: BoardArgs, now: DateTime<Utc>) -> anyhow::Result<String> {
        let client = Client::new(&self.url, self.token.clone(), Limits::default());
        tokio::task::spawn_blocking(move || run(&client, &args, now))
            .await
            .expect("join")
    }

    async fn write(&self, args: BoardArgs) -> anyhow::Result<String> {
        let client = Client::new(&self.url, self.admin.clone(), Limits::default());
        tokio::task::spawn_blocking(move || run(&client, &args, Utc::now()))
            .await
            .expect("join")
    }

    async fn with_token(&self, token: &str, args: BoardArgs) -> anyhow::Result<String> {
        let client = Client::new(&self.url, token.to_string(), Limits::default());
        tokio::task::spawn_blocking(move || run(&client, &args, Utc::now()))
            .await
            .expect("join")
    }

    async fn json(&self, args: BoardArgs) -> Value {
        let text = self
            .write(BoardArgs { json: true, ..args })
            .await
            .expect("output");
        serde_json::from_str(&text).expect("one JSON document")
    }

    async fn write_together(&self, all: Vec<BoardArgs>) -> Vec<anyhow::Result<String>> {
        let barrier = Arc::new(Barrier::new(all.len()));
        let handles: Vec<_> = all
            .into_iter()
            .map(|args| {
                let client = Client::new(&self.url, self.admin.clone(), Limits::default());
                let barrier = Arc::clone(&barrier);
                tokio::task::spawn_blocking(move || {
                    barrier.wait();
                    run(&client, &args, Utc::now())
                })
            })
            .collect();
        let mut results = Vec::new();
        for handle in handles {
            results.push(handle.await.expect("join"));
        }
        results
    }

    async fn output(&self, args: BoardArgs) -> String {
        self.run(args, Utc::now()).await.expect("output")
    }
}

fn ls(column: Option<&str>, label: Option<&str>, size: Option<&str>) -> BoardArgs {
    BoardArgs {
        board: None,
        json: false,
        token_stdin: false,
        command: BoardCommand::Ls(LsArgs {
            column: column.map(str::to_string),
            label: label.map(str::to_string),
            size: size.map(str::to_string),
        }),
    }
}

fn show(card: &str) -> BoardArgs {
    BoardArgs {
        board: None,
        json: false,
        token_stdin: false,
        command: BoardCommand::Show(ShowArgs {
            card: card.to_string(),
        }),
    }
}

fn add(name: &str, column: Option<&str>, size: Option<&str>, labels: &[&str]) -> BoardArgs {
    BoardArgs {
        board: None,
        json: false,
        token_stdin: false,
        command: BoardCommand::Add(AddArgs {
            name: name.to_string(),
            column: column.map(str::to_string),
            size: size.map(str::to_string),
            label: labels.iter().map(ToString::to_string).collect(),
            description: None,
        }),
    }
}

fn move_to(card: &str, column: &str) -> BoardArgs {
    BoardArgs {
        board: None,
        json: false,
        token_stdin: false,
        command: BoardCommand::Move(MoveArgs {
            card: card.to_string(),
            column: column.to_string(),
            guard: FenceArgs::default(),
        }),
    }
}

fn fenced(mut args: BoardArgs, fence: u64) -> BoardArgs {
    let guard = match &mut args.command {
        BoardCommand::Move(args) => &mut args.guard,
        BoardCommand::Note(args) => &mut args.guard,
        BoardCommand::Outcome(args) => &mut args.guard,
        BoardCommand::Link(args) => &mut args.guard,
        BoardCommand::Label(args) => &mut args.guard,
        other => panic!("{other:?} takes no fence"),
    };
    guard.fence = Some(fence);
    args
}

fn kind_of(word: &str) -> CommentKind {
    CommentKind::from_str(word, false).expect("kind")
}

fn note(card: &str, text: &str, kind: &str, role: Option<&str>) -> BoardArgs {
    BoardArgs {
        board: None,
        json: false,
        token_stdin: false,
        command: BoardCommand::Note(NoteArgs {
            card: card.to_string(),
            text: text.to_string(),
            kind: kind_of(kind),
            role: role.map(str::to_string),
            guard: FenceArgs::default(),
        }),
    }
}

fn outcome(
    card: &str,
    text: Option<&str>,
    tick: Option<usize>,
    untick: Option<usize>,
) -> BoardArgs {
    BoardArgs {
        board: None,
        json: false,
        token_stdin: false,
        command: BoardCommand::Outcome(OutcomeArgs {
            card: card.to_string(),
            text: text.map(str::to_string),
            tick,
            untick,
            guard: FenceArgs::default(),
        }),
    }
}

fn link(card: &str, kind: LinkKind, other: &str) -> BoardArgs {
    BoardArgs {
        board: None,
        json: false,
        token_stdin: false,
        command: BoardCommand::Link(LinkArgs {
            card: card.to_string(),
            kind,
            other: other.to_string(),
            guard: FenceArgs::default(),
        }),
    }
}

fn label(card: &str, add: &[&str], remove: &[&str]) -> BoardArgs {
    BoardArgs {
        board: None,
        json: false,
        token_stdin: false,
        command: BoardCommand::Label(LabelArgs {
            card: card.to_string(),
            add: add.iter().map(ToString::to_string).collect(),
            remove: remove.iter().map(ToString::to_string).collect(),
            guard: FenceArgs::default(),
        }),
    }
}

fn attach(card: &str, file: &Path, mime: Option<&str>) -> BoardArgs {
    BoardArgs {
        board: None,
        json: false,
        token_stdin: false,
        command: BoardCommand::Attach(AttachArgs {
            card: card.to_string(),
            file: file.to_path_buf(),
            mime: mime.map(str::to_string),
        }),
    }
}

fn short(id: &str) -> &str {
    &id[..8]
}

fn failure(result: anyhow::Result<String>) -> (i32, String) {
    let error = result.expect_err("an error");
    (exit_status(&error), error.root_cause().to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn board_ls_should_list_the_open_cards_in_aligned_columns() {
    let server = start().await;
    let ids = server.seed().await;
    let (docs, client, triage, review) = (
        short(&ids.docs),
        short(&ids.client),
        short(&ids.triage),
        short(&ids.review),
    );
    let expected = [
        format!("{docs}  {BACKLOG}  2 Pomodori   docs      -    -        Write the docs"),
        format!("{triage}  {BACKLOG}  unsized      -         -    -        Triage inbox"),
        format!("{client}  {DOING}    >3 Pomodori  cli,rust  1/2  agent-7  Build the client"),
        format!("{review}  {DOING}    3 Pomodori   review    -    agent-9  Review the diff"),
    ]
    .join("\n");
    assert_eq!(server.output(ls(None, None, None)).await, expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn board_ls_should_leave_out_a_done_column_unless_it_is_named() {
    let server = start().await;
    let ids = server.seed().await;
    let ship = short(&ids.ship);
    assert_eq!(
        server.output(ls(Some("shipped"), None, None)).await,
        format!("{ship}  {TEST_SHIPPED_COLUMN}  1 Pomodoro  -  Ship the thing")
    );
    let all = server.output(ls(None, None, None)).await;
    assert!(!all.contains(ship), "{all}");
}

#[tokio::test(flavor = "multi_thread")]
async fn board_ls_should_filter_by_column_label_and_size() {
    let server = start().await;
    let ids = server.seed().await;
    let (docs, client, triage, review) = (
        short(&ids.docs),
        short(&ids.client),
        short(&ids.triage),
        short(&ids.review),
    );
    assert_eq!(
        server.output(ls(Some("BACKLOG"), None, None)).await,
        [
            format!("{docs}  {BACKLOG}  2 Pomodori  docs  Write the docs"),
            format!("{triage}  {BACKLOG}  unsized     -     Triage inbox"),
        ]
        .join("\n")
    );
    assert_eq!(
        server.output(ls(None, Some("cli"), None)).await,
        format!("{client}  {DOING}  >3 Pomodori  cli,rust  1/2  agent-7  Build the client")
    );
    assert_eq!(
        server.output(ls(None, None, Some("3+"))).await,
        format!("{client}  {DOING}  >3 Pomodori  cli,rust  1/2  agent-7  Build the client")
    );
    assert_eq!(
        server.output(ls(None, None, Some("2"))).await,
        format!("{docs}  {BACKLOG}  2 Pomodori  docs  Write the docs")
    );
    assert_eq!(
        server.output(ls(None, None, Some("UNSIZED"))).await,
        format!("{triage}  {BACKLOG}  unsized  -  Triage inbox")
    );
    assert_eq!(
        server
            .output(ls(Some("doing"), Some("review"), Some("3")))
            .await,
        format!("{review}  {DOING}  3 Pomodori  review  agent-9  Review the diff")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn board_ls_should_say_no_cards_when_nothing_matches() {
    let server = start().await;
    assert_eq!(server.output(ls(None, None, None)).await, "no cards");
    server.seed().await;
    assert_eq!(
        server.output(ls(None, Some("nope"), None)).await,
        "no cards"
    );
    assert_eq!(server.output(ls(None, None, Some("1"))).await, "no cards");
}

#[tokio::test(flavor = "multi_thread")]
async fn board_ls_should_show_ticks_and_holders_only_when_a_listed_card_needs_them() {
    let server = start().await;
    let ids = server.seed().await;
    let (docs, client, review) = (short(&ids.docs), short(&ids.client), short(&ids.review));

    let later = Utc::now() + Duration::hours(2);
    let ticks_only = server.run(ls(Some("doing"), None, None), later).await;
    assert_eq!(
        ticks_only.expect("output"),
        [
            format!("{client}  {DOING}  >3 Pomodori  cli,rust  1/2  Build the client"),
            format!("{review}  {DOING}  3 Pomodori   review    -    Review the diff"),
        ]
        .join("\n")
    );

    let holders_only = server.output(ls(None, Some("review"), None)).await;
    assert_eq!(
        holders_only,
        format!("{review}  {DOING}  3 Pomodori  review  agent-9  Review the diff")
    );

    let neither = server.output(ls(None, Some("docs"), None)).await;
    assert_eq!(
        neither,
        format!("{docs}  {BACKLOG}  2 Pomodori  docs  Write the docs")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn board_ls_should_show_no_holder_once_the_owner_lease_has_lapsed() {
    let server = start().await;
    let id = server.card(&server.doing, "Short lease", None, &[]).await;
    server.grab(&id, "agent-3", 60).await;
    let card = short(&id);

    // The lease is live now, so the holder shows
    assert_eq!(
        server.output(ls(None, None, None)).await,
        format!("{card}  {DOING}  unsized  -  agent-3  Short lease")
    );

    // Two hours on the lease has lapsed, so the cell is empty
    let later = Utc::now() + Duration::hours(2);
    let lapsed = server.run(ls(None, None, None), later).await;
    assert_eq!(
        lapsed.expect("output"),
        format!("{card}  {DOING}  unsized  -  Short lease")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn board_ls_should_show_no_holder_for_an_owner_that_never_took_a_lease() {
    let server = start().await;
    let id = server.card(&server.doing, "Migrated", None, &[]).await;
    let member = server.db.list_users().expect("users").remove(0);

    // Store an owner whose fence is still zero
    let owner = Owner {
        holder: OwnerHolder::Human { id: member.id },
        lease_expires_at: None,
        role: None,
        since: None,
    };
    server
        .db
        .apply_task_change(&id, Actor::SYSTEM, |row| {
            row.owner = Some(owner);
            ((), true)
        })
        .expect("change")
        .expect("task");

    // The cell stays empty
    assert_eq!(
        server.output(ls(None, None, None)).await,
        format!("{}  {DOING}  unsized  -  Migrated", short(&id))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn board_ls_should_show_the_id_of_a_member_the_export_does_not_list() {
    let server = start().await;
    let id = server.card(&server.doing, "Held away", None, &[]).await;

    // Store a member the export does not list as the owner
    let owner = Owner {
        holder: OwnerHolder::Human {
            id: "unlisted-member".to_string(),
        },
        lease_expires_at: None,
        role: None,
        since: None,
    };
    server
        .db
        .apply_task_change(&id, Actor::SYSTEM, |row| {
            row.owner = Some(owner);
            row.claim_fence = 1;
            ((), true)
        })
        .expect("change")
        .expect("task");

    // The cell falls back to the member id
    assert_eq!(
        server.output(ls(None, None, None)).await,
        format!(
            "{}  {DOING}  unsized  -  unlisted-member  Held away",
            short(&id)
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn board_ls_should_name_a_member_holder_by_username() {
    let server = start().await;
    let id = server.card(&server.doing, "Held by me", None, &[]).await;
    let member = server.db.list_users().expect("users").remove(0);

    // Store a member as the owner with no lease end
    let owner = Owner {
        holder: OwnerHolder::Human {
            id: member.id.clone(),
        },
        lease_expires_at: None,
        role: None,
        since: None,
    };
    server
        .db
        .apply_task_change(&id, Actor::SYSTEM, |row| {
            row.owner = Some(owner);
            row.claim_fence = 1;
            ((), true)
        })
        .expect("change")
        .expect("task");

    // The cell names the member by username
    assert_eq!(
        server.output(ls(None, None, None)).await,
        format!(
            "{}  {DOING}  unsized  -  {}  Held by me",
            short(&id),
            member.username
        )
    );
}

fn hold_as(server: &Server, task: &str, holder: &str) {
    let owner = Owner {
        holder: OwnerHolder::Human {
            id: holder.to_string(),
        },
        lease_expires_at: None,
        role: None,
        since: None,
    };
    server
        .db
        .apply_task_change(task, Actor::SYSTEM, |row| {
            row.owner = Some(owner);
            row.claim_fence = 1;
            ((), true)
        })
        .expect("change")
        .expect("task");
}

#[tokio::test(flavor = "multi_thread")]
async fn board_ls_should_name_a_joined_member_holder_by_username() {
    let server = start().await;
    let id = server.card(&server.doing, "Held by bob", None, &[]).await;
    let bob = server.db.create_user("bob").expect("member");
    server
        .db
        .set_board_member(&server.board_id, "bob", BoardRole::Member)
        .expect("join");

    // A joined member holds the card
    hold_as(&server, &id, bob.as_str());

    // The cell names the member by username
    assert_eq!(
        server.output(ls(None, None, None)).await,
        format!("{}  {DOING}  unsized  -  bob  Held by bob", short(&id))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn board_ls_should_show_the_id_of_a_holder_removed_from_the_board() {
    let server = start().await;
    let id = server.card(&server.doing, "Held by bob", None, &[]).await;
    let bob = server.db.create_user("bob").expect("member");
    server
        .db
        .set_board_member(&server.board_id, "bob", BoardRole::Member)
        .expect("join");
    hold_as(&server, &id, bob.as_str());

    // The member leaves the board and keeps the hold
    assert!(
        server
            .db
            .remove_board_member(&server.board_id, &bob)
            .expect("remove")
    );

    // The cell falls back to the member id
    assert_eq!(
        server.output(ls(None, None, None)).await,
        format!(
            "{}  {DOING}  unsized  -  {}  Held by bob",
            short(&id),
            bob.as_str()
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn board_ls_should_refuse_an_unknown_column_or_size_as_a_usage_error() {
    let server = start().await;
    server.seed().await;
    assert_eq!(
        failure(server.run(ls(Some("nope"), None, None), Utc::now()).await),
        (
            2,
            format!(
                "unknown column nope, the columns are {BACKLOG}, {DOING}, {TEST_SHIPPED_COLUMN}"
            )
        )
    );
    assert_eq!(
        failure(server.run(ls(None, None, Some("5")), Utc::now()).await),
        (
            2,
            "unknown size 5, the sizes are 1, 2, 3, 3+, unsized".to_string()
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn board_ls_should_pick_the_only_board_and_ask_for_a_name_among_several() {
    let server = start().await;
    server.seed().await;
    let owner = server
        .db
        .owner()
        .expect("read")
        .expect("admin")
        .account_id();
    server.db.create_board(&owner, "Other").expect("board");

    let (code, text) = failure(server.run(ls(None, None, None), Utc::now()).await);
    assert_eq!(code, 2);
    assert!(
        text == "the account has more than one board, name one with --board: Pomb, Other"
            || text == "the account has more than one board, name one with --board: Other, Pomb",
        "{text}"
    );

    let mut named = ls(None, None, None);
    named.board = Some("Other".to_string());
    assert_eq!(server.output(named).await, "no cards");
}

#[tokio::test(flavor = "multi_thread")]
async fn board_show_should_print_the_card_its_family_its_outcomes_and_its_comments() {
    let server = start().await;
    let ids = server.seed().await;
    let umbrella = server
        .card(&server.backlog, "Umbrella", Some("green"), &[])
        .await;
    server
        .api(
            "PATCH",
            &format!("/api/tasks/{umbrella}"),
            Some(json!({"kind": "epic"})),
        )
        .await;
    server
        .api(
            "POST",
            &format!("/api/tasks/{}/links", ids.client),
            Some(json!({"kind": "parent", "target_id": umbrella})),
        )
        .await;
    let fields = format!("/api/boards/{}/fields", server.board_id);
    server
        .api(
            "POST",
            &fields,
            Some(
                json!({"key": "agentctl.checks", "label": "Checks", "kind": "table",
                        "columns": [{"key": "run", "label": "Run", "kind": "text"}]}),
            ),
        )
        .await;
    for name in ["allow", "tests", "files"] {
        let body = json!({"key": format!("agentctl.{name}"), "label": name, "kind": "multiline"});
        server.api("POST", &fields, Some(body)).await;
    }
    server
        .api(
            "PATCH",
            &format!("/api/tasks/{}", ids.client),
            Some(json!({
                "description": "  Read the env, then GET the board.\n\nTwo paragraphs.\n\n",
                "fields": {
                    "agentctl.checks": [{"run": "cargo test"}, {"run": "cargo clippy"}],
                    "agentctl.allow": "src/board_cli.rs\n\nsrc/client.rs\n",
                    "agentctl.tests": "board_ls_should",
                    "agentctl.files": "src/main.rs"
                }
            })),
        )
        .await;
    server.comment(
        &ids.client,
        NewComment {
            author: "api-token",
            body: "Started on the client\r\nSecond line\n\nFourth line\n\n",
            actor_kind: ActorKind::ApiToken,
            credential_kind: WriterKind::Agent,
            token_name: Some("builder"),
            token_id: None,
            account_id: None,
            kind: Some("status"),
            proposal: None,
        },
    );
    server.comment(
        &ids.client,
        NewComment {
            author: "Chip",
            body: "Looks good",
            actor_kind: ActorKind::User,
            credential_kind: WriterKind::Agent,
            token_name: None,
            token_id: None,
            account_id: None,
            kind: None,
            proposal: None,
        },
    );
    server.comment(
        &ids.client,
        NewComment {
            author: "pomb",
            body: "moved",
            actor_kind: ActorKind::System,
            credential_kind: WriterKind::Agent,
            token_name: None,
            token_id: None,
            account_id: None,
            kind: None,
            proposal: None,
        },
    );
    let listed = server
        .api("GET", &format!("/api/tasks/{}/comments", ids.client), None)
        .await;
    let [first, second, third] = [0, 1, 2].map(|at| {
        let comment = &listed[at];
        let id = comment["id"].as_str().expect("id")[..8].to_string();
        let stamp = comment["created_at"].as_str().expect("created_at")[..16].replace('T', " ");
        (id, stamp)
    });

    let client = short(&ids.client);
    let expected = [
        format!("{client}  {DOING}  >3 Pomodori  cli,rust  Build the client"),
        format!("parent: {} Umbrella", short(&umbrella)),
        String::new(),
        "Read the env, then GET the board.".to_string(),
        String::new(),
        "Two paragraphs.".to_string(),
        String::new(),
        "done when:".to_string(),
        "- [x] Client reads the env".to_string(),
        "- [ ] ls works".to_string(),
        String::new(),
        "checks:".to_string(),
        "- cargo test".to_string(),
        "- cargo clippy".to_string(),
        String::new(),
        "allow:".to_string(),
        "- src/board_cli.rs".to_string(),
        "- src/client.rs".to_string(),
        String::new(),
        "tests:".to_string(),
        "- board_ls_should".to_string(),
        String::new(),
        "files:".to_string(),
        "- src/main.rs".to_string(),
        String::new(),
        format!(
            "{}  builder  status  -     {}  Started on the client",
            first.0, first.1
        ),
        format!("{}Second line", " ".repeat(51)),
        String::new(),
        format!("{}Fourth line", " ".repeat(51)),
        format!(
            "{}  human    -       Chip  {}  Looks good",
            second.0, second.1
        ),
        format!("{}  system   -       pomb  {}  moved", third.0, third.1),
    ]
    .join("\n");
    assert_eq!(server.output(show(&ids.client)).await, expected);
    assert_eq!(server.output(show(&client.to_uppercase())).await, expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn board_show_should_count_the_children_of_an_umbrella() {
    let server = start().await;
    let ids = server.seed().await;
    server
        .api(
            "PATCH",
            &format!("/api/tasks/{}", ids.docs),
            Some(json!({"kind": "epic"})),
        )
        .await;
    server
        .api(
            "POST",
            &format!("/api/tasks/{}/links", ids.docs),
            Some(json!({"kind": "child", "target_id": ids.client})),
        )
        .await;
    server
        .api(
            "POST",
            &format!("/api/tasks/{}/links", ids.docs),
            Some(json!({"kind": "child", "target_id": ids.ship})),
        )
        .await;
    assert_eq!(
        server.output(show(&ids.docs)).await,
        format!(
            "{}  {BACKLOG}  2 Pomodori  docs  Write the docs\nepic\nchildren: 1 of 2 done\n\nno description\n\nno comments",
            short(&ids.docs)
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn board_show_should_name_an_open_epic() {
    let server = start().await;
    let ids = server.seed().await;
    server
        .api(
            "PATCH",
            &format!("/api/tasks/{}", ids.docs),
            Some(json!({"kind": "epic"})),
        )
        .await;
    assert_eq!(
        server.output(show(&ids.docs)).await,
        format!(
            "{}  {BACKLOG}  2 Pomodori  docs  Write the docs\nepic\n\nno description\n\nno comments",
            short(&ids.docs)
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn board_show_should_say_when_an_epic_is_closed() {
    let server = start().await;
    let ids = server.seed().await;
    server
        .api(
            "PATCH",
            &format!("/api/tasks/{}", ids.docs),
            Some(json!({"kind": "epic"})),
        )
        .await;
    server
        .api("POST", &format!("/api/tasks/{}/close", ids.docs), None)
        .await;
    assert_eq!(
        server.output(show(&ids.docs)).await,
        format!(
            "{}  {BACKLOG}  2 Pomodori  docs  Write the docs\nepic, closed\n\nno description\n\nno comments",
            short(&ids.docs)
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn board_show_should_say_no_description_and_no_comments() {
    let server = start().await;
    let ids = server.seed().await;
    assert_eq!(
        server.output(show(&ids.triage)).await,
        format!(
            "{}  {BACKLOG}  unsized  -  Triage inbox\n\nno description\n\nno comments",
            short(&ids.triage)
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn board_show_should_refuse_a_short_non_hex_or_unknown_id() {
    let server = start().await;
    server.seed().await;
    for (word, message) in [
        (
            "abc123",
            "a card id needs at least 8 hex characters: abc123",
        ),
        (
            "zzzzzzzz",
            "a card id needs at least 8 hex characters: zzzzzzzz",
        ),
        ("ffffffff", "no card starts with ffffffff"),
    ] {
        assert_eq!(
            failure(server.run(show(word), Utc::now()).await),
            (1, message.to_string()),
            "{word}"
        );
    }
}

#[test]
fn board_show_should_refuse_an_id_prefix_that_names_two_cards() {
    let cards: Vec<Card> = ["abcdef01-1111", "abcdef01-2222", "abcdef02-3333"]
        .into_iter()
        .map(|id| {
            let task = serde_json::from_value(json!({"id": id, "name": id})).expect("task");
            Card::new(
                task,
                Value::Null,
                &[],
                &HashMap::new(),
                &HashMap::new(),
                Utc::now(),
            )
        })
        .collect();
    let message = |word| {
        resolve(&cards, word)
            .map(|card| card.task.id.clone())
            .unwrap_err()
            .root_cause()
            .to_string()
    };
    assert_eq!(
        message("abcdef01"),
        "abcdef01 matches more than one card, give more characters"
    );
    assert_eq!(
        resolve(&cards, "abcdef01-2")
            .map(|card| card.task.id.as_str())
            .unwrap(),
        "abcdef01-2222"
    );
    assert_eq!(
        resolve(&cards, "ABCDEF02")
            .map(|card| card.task.id.as_str())
            .unwrap(),
        "abcdef02-3333"
    );
}

#[test]
fn board_cli_should_parse_its_flags_and_name_the_environment_in_its_help() {
    let args = Args::try_parse_from([
        "pomb", "board", "--board", "Pomb", "ls", "--column", "Doing", "--label", "cli", "--size",
        "3+",
    ])
    .expect("parse");
    let Command::Board(board) = args.command else {
        panic!("not a board command");
    };
    assert_eq!(board.board.as_deref(), Some("Pomb"));
    let BoardCommand::Ls(ls) = board.command else {
        panic!("not ls");
    };
    assert_eq!(ls.column.as_deref(), Some("Doing"));
    assert_eq!(ls.label.as_deref(), Some("cli"));
    assert_eq!(ls.size.as_deref(), Some("3+"));

    let mut command = Args::command();
    let help = command
        .find_subcommand_mut("board")
        .expect("board")
        .render_long_help()
        .to_string();
    for word in [
        "POMB_URL",
        "POMB_API_TOKEN",
        "POMB_BOARD",
        "pomb board show 75ecb314",
    ] {
        assert!(help.contains(word), "{word} in {help}");
    }
    assert!(!help.contains("database-path"), "{help}");
    let short = command
        .find_subcommand_mut("board")
        .expect("board")
        .render_help()
        .to_string();
    assert!(!short.contains("database-path"), "{short}");
    let archive = command
        .find_subcommand_mut("archive")
        .expect("archive")
        .render_long_help()
        .to_string();
    assert!(archive.contains("--database-path"), "{archive}");
}

#[test]
fn board_cli_should_take_token_stdin_on_either_side_of_the_verb_and_name_it_in_its_help() {
    let parsed = |words: &[&str]| {
        let mut all = vec!["pomb", "board"];
        all.extend_from_slice(words);
        Args::try_parse_from(all).map(|args| match args.command {
            Command::Board(board) => board.token_stdin,
            _ => panic!("not a board command"),
        })
    };
    assert!(parsed(&["--token-stdin", "ls"]).expect("before the verb"));
    assert!(parsed(&["ls", "--token-stdin"]).expect("after the verb"));
    assert!(!parsed(&["ls"]).expect("without the flag"));
    assert!(parsed(&["--token-stdin=pomb_secret", "ls"]).is_err());
    assert!(parsed(&["ls", "--token-stdin=pomb_secret"]).is_err());

    let help = Args::command()
        .find_subcommand_mut("board")
        .expect("board")
        .render_long_help()
        .to_string();
    assert!(help.contains("--token-stdin"), "{help}");
    assert!(
        help.contains("unless --token-stdin reads it from stdin"),
        "{help}"
    );
}

async fn connect_and_list(
    server: &Server,
    source: TokenSource,
    env_token: &str,
    stdin: &[u8],
) -> (anyhow::Result<String>, u64) {
    let url = server.url.clone();
    let env_token = env_token.to_string();
    let mut reader = Cursor::new(stdin.to_vec());
    tokio::task::spawn_blocking(move || {
        let result = connect(source, Some(url), Some(env_token), &mut reader, false)
            .and_then(|client| run(&client, &ls(None, None, None), Utc::now()));
        (result, reader.position())
    })
    .await
    .expect("join")
}

#[tokio::test(flavor = "multi_thread")]
async fn board_cli_should_sign_in_with_the_stdin_token_and_never_read_pomb_api_token() {
    let server = start().await;
    server.seed().await;
    let wrong = "pomb_not-a-real-token";
    let valid_line = format!("{}\n", server.token);
    let wrong_line = format!("{wrong}\n");

    let expected = server.output(ls(None, None, None)).await;

    // A valid stdin token lists the board while the variable holds a wrong one
    let (listed, _) =
        connect_and_list(&server, TokenSource::Stdin, wrong, valid_line.as_bytes()).await;
    assert_eq!(listed.expect("valid stdin token"), expected);

    // A wrong stdin token is refused while the variable holds the valid one
    let (refused, _) = connect_and_list(
        &server,
        TokenSource::Stdin,
        &server.token,
        wrong_line.as_bytes(),
    )
    .await;
    let text = refused
        .expect_err("wrong stdin token")
        .root_cause()
        .to_string();
    assert!(text.starts_with("pomb answered 401: "), "{text}");

    // Without the flag the variable signs in and stdin stays unread
    let (listed, position) = connect_and_list(
        &server,
        TokenSource::Variable,
        &server.token,
        wrong_line.as_bytes(),
    )
    .await;
    assert_eq!(listed.expect("environment token"), expected);
    assert_eq!(position, 0, "stdin stays unread without the flag");
}

#[test]
fn board_cli_should_take_the_trimmed_first_line_of_stdin_as_the_token() {
    for (input, rest) in [
        ("TOKEN\n", ""),
        ("TOKEN\nsecond\nthird\n", "second\n"),
        ("TOKEN\r\nsecond\n", "second\n"),
        ("TOKEN", ""),
        (" \t TOKEN \t \nsecond", "second"),
    ] {
        let mut reader = Cursor::new(input.as_bytes().to_vec());
        let token = token_from_stdin(&mut reader, false).expect("token");
        assert_eq!(token, "TOKEN", "{input:?}");
        let mut left = String::new();
        reader.read_line(&mut left).expect("rest");
        assert_eq!(left, rest, "{input:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn board_cli_should_refuse_an_empty_unreadable_or_terminal_stdin_without_a_fallback() {
    let server = start().await;
    let valid = server.token.clone();
    let cases: [(&str, Vec<u8>, bool, u64); 5] = [
        ("terminal", format!("{valid}\n").into_bytes(), true, 0),
        ("empty", Vec::new(), false, 0),
        ("blank", b"  \t\r\nlater\n".to_vec(), false, 5),
        ("newline only", b"\n".to_vec(), false, 1),
        ("not UTF-8", b"\xff\xfe\nlater\n".to_vec(), false, 3),
    ];
    for (name, input, is_terminal, consumed) in cases {
        let mut reader = Cursor::new(input);
        let error = connect(
            TokenSource::Stdin,
            Some(server.url.clone()),
            Some(valid.clone()),
            &mut reader,
            is_terminal,
        )
        .expect_err(name);
        let text = error.to_string();
        assert!(text.contains("stdin"), "{name}: {text}");
        assert_eq!(exit_status(&error), 1, "{name}");
        assert_eq!(reader.position(), consumed, "{name}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn board_cli_should_never_print_what_it_reads_from_stdin() {
    let server = start().await;
    server.seed().await;
    let wrong = "pomb_stdin-secret-token";

    // A 401 to a wrong stdin token prints without it
    let (refused, _) = connect_and_list(
        &server,
        TokenSource::Stdin,
        &server.token,
        format!("{wrong}\n").as_bytes(),
    )
    .await;
    let error = refused.expect_err("401");
    assert!(
        error
            .root_cause()
            .to_string()
            .starts_with("pomb answered 401: ")
    );
    assert_without(
        wrong,
        &[
            &format!("{error:#}"),
            &format!("{error:?}"),
            &report(&error),
        ],
    );

    // A first line that is not UTF-8 after a token-like prefix is refused without the prefix
    let prefixed = b"pomb_prefix-secret\xff\n";
    let mut reader = Cursor::new(prefixed.to_vec());
    let error = connect(
        TokenSource::Stdin,
        Some(server.url.clone()),
        None,
        &mut reader,
        false,
    )
    .expect_err("not UTF-8");
    assert_without(
        "pomb_prefix-secret",
        &[
            &format!("{error:#}"),
            &format!("{error:?}"),
            &report(&error),
        ],
    );

    // The parsed arguments and the client built from stdin print without the token
    let Command::Board(args) = Args::try_parse_from(["pomb", "board", "--token-stdin", "ls"])
        .expect("parse")
        .command
    else {
        panic!("not a board command");
    };
    let client = connect(
        TokenSource::Stdin,
        Some(server.url.clone()),
        None,
        &mut Cursor::new(format!("{wrong}\n").into_bytes()),
        false,
    )
    .expect("client");
    assert_without(wrong, &[&format!("{args:?}"), &format!("{client:?}")]);
}

#[test]
fn board_cli_should_keep_database_path_on_serve_and_archive_only() {
    let archived = Args::try_parse_from([
        "pomb",
        "archive",
        "--database-path",
        "a.redb",
        "--out",
        "dir",
    ])
    .expect("parse");
    let Command::Archive(archive) = archived.command else {
        panic!("not archive");
    };
    assert_eq!(archive.database_path, Some("a.redb".into()));

    let served =
        Args::try_parse_from(["pomb", "serve", "--database-path", "b.redb"]).expect("parse");
    let Command::Serve(serve) = served.command else {
        panic!("not serve");
    };
    assert_eq!(serve.database_path, Some("b.redb".into()));

    assert!(
        Args::try_parse_from([
            "pomb",
            "--database-path",
            "b.redb",
            "archive",
            "--out",
            "dir"
        ])
        .is_err()
    );

    assert!(Args::try_parse_from(["pomb", "board", "--database-path", "c.redb", "ls"]).is_err());
}

fn assert_without(token: &str, texts: &[&str]) {
    for text in texts {
        assert!(!text.contains(token), "{text}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn board_cli_should_never_print_the_token_in_its_output_or_its_debug() {
    let server = start().await;
    let ids = server.seed().await;
    let listing = server.output(ls(None, None, None)).await;
    let card = server.output(show(&ids.client)).await;
    let client = Client::new(&server.url, server.token.clone(), Limits::default());
    assert_without(
        &server.token,
        &[
            &listing,
            &card,
            &format!("{client:?}"),
            &format!("{:?}", ls(None, None, None)),
        ],
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn board_cli_should_never_print_the_token_when_the_server_answers_401() {
    let server = start().await;
    server.seed().await;
    let wrong = "pomb_not-a-real-token";
    let client = Client::new(&server.url, wrong.to_string(), Limits::default());
    let args = ls(None, None, None);
    let error = tokio::task::spawn_blocking(move || run(&client, &args, Utc::now()))
        .await
        .expect("join")
        .expect_err("401");
    let text = error.root_cause().to_string();
    assert!(text.starts_with("pomb answered 401: "), "{text}");
    assert_without(wrong, &[&text, &format!("{error:?}")]);
}

#[tokio::test(flavor = "multi_thread")]
async fn board_cli_should_never_print_the_token_when_the_server_is_unreachable() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    drop(listener);
    let token = "pomb_unreachable-token";
    let client = Client::new(&url, token.to_string(), Limits::default());
    let args = ls(None, None, None);
    let error = tokio::task::spawn_blocking(move || run(&client, &args, Utc::now()))
        .await
        .expect("join")
        .expect_err("closed port");
    let text = error.root_cause().to_string();
    assert!(
        text.starts_with(&format!("request to {url}/api/boards failed: ")),
        "{text}"
    );
    assert_without(token, &[&text, &format!("{error:?}")]);
}

#[tokio::test(flavor = "multi_thread")]
async fn board_cli_should_never_print_the_token_in_a_missing_board_error() {
    let server = start().await;
    server.seed().await;
    let mut args = ls(None, None, None);
    args.board = Some("Nope".to_string());
    let (code, text) = failure(server.run(args, Utc::now()).await);
    assert_eq!(
        (code, text.as_str()),
        (2, "no board named Nope, the boards are Pomb")
    );
    assert_without(&server.token, &[&text]);
}

#[tokio::test(flavor = "multi_thread")]
async fn board_cli_should_never_print_the_token_when_the_server_echoes_it() {
    async fn echo_json(headers: HeaderMap) -> (StatusCode, axum::Json<Value>) {
        let sent = headers["authorization"].to_str().expect("header");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(json!({"message": format!("you sent {sent}")})),
        )
    }
    async fn echo_text(headers: HeaderMap) -> (StatusCode, String) {
        let sent = headers["authorization"].to_str().expect("header");
        (StatusCode::INTERNAL_SERVER_ERROR, sent.to_string())
    }
    let stub = Router::new()
        .route("/api/boards", get(echo_json))
        .route("/api/boards/x", get(echo_text));
    let url = serve(stub).await;
    let token = "pomb_echoed-token";
    let client = Client::new(&url, token.to_string(), Limits::default());
    let (json_error, text_error) = tokio::task::spawn_blocking(move || {
        (
            client.get::<Value>("/api/boards").expect_err("500"),
            client.get::<Value>("/api/boards/x").expect_err("500"),
        )
    })
    .await
    .expect("join");
    assert_eq!(
        json_error.to_string(),
        "pomb answered 500: you sent Bearer ***"
    );
    assert_eq!(text_error.to_string(), "pomb answered 500: Bearer ***");
    assert_without(
        token,
        &[&json_error.to_string(), &format!("{text_error:?}")],
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn board_add_should_file_a_card_in_the_named_or_first_column() {
    let server = start().await;
    let first = server
        .write(add("Plain card", None, None, &[]))
        .await
        .expect("add");
    assert!(first.ends_with(&format!(" to {BACKLOG}")), "{first}");
    server
        .write(add("Sized card", Some("DOING"), Some("3+"), &["cli", "ui"]))
        .await
        .expect("add");
    let listing = server.output(ls(Some("doing"), None, None)).await;
    assert!(
        listing.contains(&format!("{DOING}  >3 Pomodori  cli,ui  Sized card")),
        "{listing}"
    );
    let plain = server.output(ls(Some("backlog"), None, None)).await;
    assert!(plain.contains(&format!("{BACKLOG}  1 Pomodoro")), "{plain}");
}

#[tokio::test(flavor = "multi_thread")]
async fn board_add_should_refuse_an_unknown_column_or_size() {
    let server = start().await;
    let (code, text) = failure(server.write(add("x", Some("Nowhere"), None, &[])).await);
    assert_eq!(code, 2);
    assert!(text.contains("unknown column Nowhere"), "{text}");
    let (code, _) = failure(server.write(add("x", None, Some("9"), &[])).await);
    assert_eq!(code, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn board_move_should_follow_a_renamed_column_without_a_client_change() {
    let server = start().await;
    let ids = server.seed().await;
    server
        .api(
            "PATCH",
            &format!("/api/columns/{}", server.doing),
            Some(json!({"name": "Underway"})),
        )
        .await;
    let said = server
        .write(move_to(short(&ids.docs), "underway"))
        .await
        .expect("move");
    assert_eq!(said, format!("moved {} to Underway", short(&ids.docs)));
    let listing = server.output(ls(Some("Underway"), None, None)).await;
    let first = listing.lines().next().expect("line");
    assert!(first.starts_with(short(&ids.docs)), "{listing}");
    let (code, text) = failure(server.write(move_to(short(&ids.docs), "Doing")).await);
    assert_eq!(code, 2);
    assert!(text.contains(&format!("unknown column {DOING}")), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn board_move_should_print_the_servers_reason_when_it_refuses() {
    let server = start().await;
    let ids = server.seed().await;
    server
        .db
        .set_column_wip(&server.shipped, Some(1))
        .expect("wip");
    refuse_over_limits(&server.db, &server.board_id);
    let (code, text) = failure(
        server
            .write(move_to(short(&ids.docs), TEST_SHIPPED_COLUMN))
            .await,
    );
    assert_eq!(code, 1);
    assert!(text.contains("409") && text.contains("WIP"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_request_should_print_its_context_and_cause() {
    let server = start().await;
    let ids = server.seed().await;
    server
        .db
        .set_column_wip(&server.shipped, Some(1))
        .expect("wip");
    refuse_over_limits(&server.db, &server.board_id);
    let error = server
        .write(move_to(short(&ids.docs), TEST_SHIPPED_COLUMN))
        .await
        .expect_err("refused");
    let line = report(&error);
    assert!(line.starts_with("pomb: Failed to move the card"), "{line}");
    assert!(
        line.contains("pomb answered 409") && line.contains("WIP"),
        "{line}"
    );
    assert!(!line.contains('\n'), "{line}");
    assert_without(&server.admin, &[&line, &format!("{error:?}")]);
}

#[test]
fn usage_error_should_exit_with_status_two() {
    let error = usage("unknown size 5".to_string()).context("Failed to read the size");
    assert_eq!(exit_status(&error), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn board_note_should_comment_with_a_kind_and_a_role() {
    let server = start().await;
    let ids = server.seed().await;
    let said = server
        .write(note(short(&ids.docs), "Started", "status", Some("builder")))
        .await
        .expect("note");
    assert_eq!(said, format!("noted {}", short(&ids.docs)));
    server
        .write(note(short(&ids.docs), "Plain", "agent", None))
        .await
        .expect("note");
    let shown = server.output(show(short(&ids.docs))).await;
    assert!(
        shown.contains("status") && shown.contains("builder") && shown.contains("Started"),
        "{shown}"
    );
    assert!(shown.contains("Plain"), "{shown}");
    let (code, _) = failure(
        server
            .write(note(short(&ids.docs), "  ", "agent", None))
            .await,
    );
    assert_eq!(code, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn board_outcome_should_append_tick_and_untick_an_outcome() {
    let server = start().await;
    let ids = server.seed().await;
    let said = server
        .write(outcome(
            short(&ids.docs),
            Some("The docs build"),
            None,
            None,
        ))
        .await
        .expect("append");
    assert_eq!(said, format!("added outcome 1 to {}", short(&ids.docs)));
    server
        .write(outcome(short(&ids.docs), Some("The docs read"), None, None))
        .await
        .expect("append");
    let said = server
        .write(outcome(short(&ids.docs), None, Some(2), None))
        .await
        .expect("tick");
    assert_eq!(said, format!("ticked outcome 2 of {}", short(&ids.docs)));
    let shown = server.output(show(short(&ids.docs))).await;
    assert!(
        shown.contains("- [ ] The docs build\n- [x] The docs read"),
        "{shown}"
    );
    let said = server
        .write(outcome(short(&ids.docs), None, None, Some(2)))
        .await
        .expect("untick");
    assert_eq!(said, format!("unticked outcome 2 of {}", short(&ids.docs)));
    let shown = server.output(show(short(&ids.docs))).await;
    assert!(shown.contains("- [ ] The docs read"), "{shown}");
}

#[tokio::test(flavor = "multi_thread")]
async fn board_outcome_should_refuse_a_number_the_card_has_no_outcome_for() {
    let server = start().await;
    let ids = server.seed().await;
    for number in [0, 3] {
        let (code, text) = failure(
            server
                .write(outcome(short(&ids.client), None, Some(number), None))
                .await,
        );
        assert_eq!(code, 2);
        assert!(text.contains("it has 2"), "{text}");
    }
    let (code, text) = failure(
        server
            .write(outcome(short(&ids.docs), Some("  "), None, None))
            .await,
    );
    assert_eq!(code, 1);
    assert!(text.contains("400"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn board_link_should_join_two_cards_and_print_the_servers_reason_when_it_refuses() {
    let server = start().await;
    let ids = server.seed().await;
    let said = server
        .write(link(
            short(&ids.docs),
            LinkKind::BlockedBy,
            short(&ids.client),
        ))
        .await
        .expect("link");
    assert_eq!(
        said,
        format!(
            "linked {} blocked_by {}",
            short(&ids.docs),
            short(&ids.client)
        )
    );
    let links = server
        .api("GET", &format!("/api/tasks/{}/links", ids.docs), None)
        .await;
    assert_eq!(links.as_array().expect("links").len(), 1, "{links}");
    let (code, text) = failure(
        server
            .write(link(
                short(&ids.docs),
                LinkKind::BlockedBy,
                short(&ids.docs),
            ))
            .await,
    );
    assert_eq!(code, 1);
    assert!(text.contains("400"), "{text}");
    let (code, text) = failure(
        server
            .write(link(short(&ids.docs), LinkKind::Related, "00000000"))
            .await,
    );
    assert_eq!(code, 1);
    assert!(text.contains("no card starts with"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn board_label_should_add_and_remove_labels_and_keep_the_others() {
    let server = start().await;
    let ids = server.seed().await;
    let said = server
        .write(label(short(&ids.client), &["+ui", "cli"], &["rust"]))
        .await
        .expect("label");
    assert_eq!(said, format!("labels of {}: cli,ui", short(&ids.client)));
    let listing = server.output(ls(None, Some("ui"), None)).await;
    assert!(listing.contains("Build the client"), "{listing}");
    let listing = server.output(ls(None, Some("rust"), None)).await;
    assert_eq!(listing, "no cards");
    let said = server
        .write(label(short(&ids.client), &[], &["cli", "ui"]))
        .await
        .expect("label");
    assert_eq!(said, format!("labels of {}: -", short(&ids.client)));
    let (code, _) = failure(server.write(label(short(&ids.client), &[], &[])).await);
    assert_eq!(code, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn board_label_should_keep_every_label_from_concurrent_edits() {
    let server = start().await;
    let ids = server.seed().await;
    let names: Vec<String> = (0..12).map(|index| format!("l{index}")).collect();
    let edits = names
        .iter()
        .map(|name| label(short(&ids.client), &[name.as_str()], &[]))
        .collect();
    for result in server.write_together(edits).await {
        result.expect("label");
    }
    let stored = server.db.task(&ids.client).expect("task").expect("found");
    for name in names.iter().map(String::as_str).chain(["cli", "rust"]) {
        assert!(
            stored.labels.iter().any(|label| label == name),
            "{name} is missing from {:?}",
            stored.labels
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn board_label_should_keep_a_concurrent_add_beside_a_remove() {
    let server = start().await;
    let ids = server.seed().await;
    let edits = vec![
        label(short(&ids.client), &["fresh"], &[]),
        label(short(&ids.client), &[], &["cli"]),
    ];
    for result in server.write_together(edits).await {
        result.expect("label");
    }
    let stored = server.db.task(&ids.client).expect("task").expect("found");
    assert_eq!(stored.labels, ["rust", "fresh"].map(String::from).to_vec());
}

#[tokio::test(flavor = "multi_thread")]
async fn board_outcome_should_keep_every_outcome_from_concurrent_edits() {
    let server = start().await;
    let ids = server.seed().await;
    let mut edits: Vec<BoardArgs> = (0..8)
        .map(|index| {
            outcome(
                short(&ids.docs),
                Some(&format!("Added {index}")),
                None,
                None,
            )
        })
        .collect();
    edits.push(outcome(short(&ids.client), None, None, Some(1)));
    edits.push(outcome(short(&ids.client), None, Some(2), None));
    for result in server.write_together(edits).await {
        result.expect("outcome");
    }
    let docs = server.db.task(&ids.docs).expect("task").expect("found");
    assert_eq!(docs.subtasks.len(), 8);
    let client = server.db.task(&ids.client).expect("task").expect("found");
    assert_eq!(
        client
            .subtasks
            .iter()
            .map(|sub| sub.done)
            .collect::<Vec<_>>(),
        [false, true]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn board_label_should_refuse_a_label_both_added_and_removed_or_empty() {
    let server = start().await;
    let ids = server.seed().await;
    let before = server.db.task(&ids.client).expect("task").expect("found");
    let (code, text) = failure(
        server
            .write(label(short(&ids.client), &["foo"], &["foo"]))
            .await,
    );
    assert_eq!(code, 2);
    assert!(text.contains("foo"), "{text}");
    let (code, text) = failure(server.write(label(short(&ids.client), &["+"], &[])).await);
    assert_eq!(code, 2);
    assert!(text.contains("needs a name"), "{text}");
    let (code, text) = failure(server.write(label(short(&ids.client), &[], &["  "])).await);
    assert_eq!(code, 2);
    assert!(text.contains("needs a name"), "{text}");
    let after = server.db.task(&ids.client).expect("task").expect("found");
    assert_eq!(after.labels, before.labels);
}

#[tokio::test(flavor = "multi_thread")]
async fn board_label_should_remove_a_label_stored_with_a_leading_plus() {
    let server = start().await;
    let ids = server.seed().await;
    let stored = ["+odd", "plain", "rust"].map(String::from).to_vec();
    server
        .db
        .set_task_labels(&ids.client, &stored)
        .expect("labels");
    let said = server
        .write(label(short(&ids.client), &[], &["+odd", "+plain"]))
        .await
        .expect("label");
    assert_eq!(said, format!("labels of {}: rust", short(&ids.client)));
}

#[tokio::test(flavor = "multi_thread")]
async fn board_attach_should_upload_a_file_that_shows_on_the_card() {
    let server = start().await;
    let ids = server.seed().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("trace log.txt");
    fs::write(&path, b"line one\nline two\n").expect("write");
    let said = server
        .write(attach(short(&ids.docs), &path, Some("text/plain")))
        .await
        .expect("attach");
    assert!(
        said.starts_with("attached trace log.txt (")
            && said.ends_with(&format!("to {}", short(&ids.docs))),
        "{said}"
    );
    let shown = server.output(show(short(&ids.docs))).await;
    assert!(shown.contains("trace log.txt 18 bytes"), "{shown}");
    let row = server.db.task(&ids.docs).expect("task").expect("found");
    let attachment = &row.attachments[0];
    assert_eq!(attachment.mime, "text/plain");
    let stored = server
        .db
        .read_attachment_data(&attachment.id)
        .expect("read")
        .expect("bytes");
    assert_eq!(stored, b"line one\nline two\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn board_attach_should_refuse_a_file_over_the_limit_the_server_reports() {
    const LIMIT_MIB: u32 = 1;
    let server = start().await;
    let ids = server.seed().await;
    server.disk.apply(&DiskLimits {
        max_attachment_mib: LIMIT_MIB,
        ..DiskLimits::default()
    });
    let dir = tempfile::tempdir().expect("tempdir");
    let big = dir.path().join("big.bin");
    fs::write(&big, vec![7u8; (LIMIT_MIB as usize) * 1024 * 1024 + 1]).expect("write");
    let (code, text) = failure(server.write(attach(short(&ids.docs), &big, None)).await);
    assert_eq!(code, 1);
    assert!(text.contains("1 MiB attachment limit"), "{text}");
    let small = dir.path().join("small.bin");
    fs::write(&small, vec![7u8; 1024]).expect("write");
    let stored = server.write(attach(short(&ids.docs), &small, None)).await;
    assert!(stored.is_ok(), "{stored:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn board_attach_should_say_why_a_file_or_the_server_refuses() {
    let server = start().await;
    let ids = server.seed().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let (code, text) = failure(
        server
            .write(attach(
                short(&ids.docs),
                &dir.path().join("missing.txt"),
                None,
            ))
            .await,
    );
    assert_eq!(code, 1);
    assert!(text.contains("cannot read"), "{text}");
    let empty = dir.path().join("empty.txt");
    fs::write(&empty, b"").expect("write");
    let (code, text) = failure(server.write(attach("00000000", &empty, None)).await);
    assert_eq!(code, 1);
    assert!(text.contains("no card starts with"), "{text}");
    let big = dir.path().join("big.bin");
    fs::write(
        &big,
        vec![7u8; AccountDb::MAX_ATTACHMENT_BYTES as usize + 1],
    )
    .expect("write");
    let (code, text) = failure(server.write(attach(short(&ids.docs), &big, None)).await);
    assert_eq!(code, 1);
    assert!(text.contains("50 MiB attachment limit"), "{text}");
}

#[test]
fn comment_kind_should_send_the_word_the_command_line_takes() {
    for kind in CommentKind::value_variants() {
        let name = kind.to_possible_value().expect("value");
        assert_eq!(kind.word(), name.get_name());
    }
}

#[test]
fn board_note_should_refuse_a_kind_outside_the_set() {
    let parsed = Args::try_parse_from([
        "pomb", "board", "note", "75ecb314", "text", "--kind", "bogus",
    ]);
    assert!(parsed.is_err());
}

#[must_use]
fn json_ls() -> BoardArgs {
    BoardArgs {
        json: true,
        ..ls(None, None, None)
    }
}

fn canned(
    status: u16,
    headers: &'static [(&'static str, &'static str)],
    body: &'static str,
) -> Router {
    Router::new().fallback(move || async move {
        let mut response = Response::new(axum::body::Body::from(body));
        *response.status_mut() = StatusCode::from_u16(status).expect("status");
        for (name, value) in headers {
            response.headers_mut().insert(
                HeaderName::from_static(name),
                HeaderValue::from_static(value),
            );
        }
        response
    })
}

async fn listen(hold: bool) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            if hold {
                held.push(stream);
            }
        }
    });
    url
}

async fn stall_after_headers() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((mut stream, _)) = listener.accept().await {
            let head =
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 100\r\n\r\n[";
            if tokio::io::AsyncWriteExt::write_all(&mut stream, head.as_bytes())
                .await
                .is_ok()
            {
                held.push(stream);
            }
        }
    });
    url
}

async fn failure_from(url: &str, token: &str, limits: Limits, args: BoardArgs) -> (i32, Value) {
    let client = Client::new(url, token.to_string(), limits);
    let result = tokio::task::spawn_blocking(move || run(&client, &args, Utc::now()))
        .await
        .expect("join");
    json_failure(result)
}

fn json_failure(result: anyhow::Result<String>) -> (i32, Value) {
    let error = result.expect_err("a failure");
    (exit_status(&error), failure_object(&error))
}

fn assert_coded(failure: (i32, Value), exit: i32, code: &str, status: Value) {
    let (got_exit, object) = failure;
    assert_eq!(got_exit, exit, "{object}");
    assert_eq!(object["code"], code, "{object}");
    assert_eq!(object["status"], status, "{object}");
    assert!(object["message"].is_string(), "{object}");
}

#[tokio::test(flavor = "multi_thread")]
async fn board_json_should_print_the_server_answer_of_each_command() {
    // The flag parses before and after the subcommand
    for line in [
        ["pomb", "board", "--json", "ls"],
        ["pomb", "board", "ls", "--json"],
    ] {
        let Command::Board(board) = Args::try_parse_from(line).expect("parse").command else {
            panic!("not a board command");
        };
        assert!(board.json, "{line:?}");
    }

    // Each read command prints the export or the task as sent
    let server = start().await;
    let ids = server.seed().await;
    let export = server
        .api(
            "GET",
            &format!("/api/boards/{}/export-data", server.board_id),
            None,
        )
        .await;
    let sent = |id: &str| {
        export["tasks"]
            .as_array()
            .expect("tasks")
            .iter()
            .find(|task| task["id"] == id)
            .expect("task")
            .clone()
    };
    let open = [&ids.docs, &ids.triage, &ids.client, &ids.review].map(|id| sent(id));
    assert_eq!(
        server.json(ls(None, None, None)).await,
        Value::Array(open.to_vec())
    );
    assert_eq!(server.json(ls(None, Some("nope"), None)).await, json!([]));
    assert_eq!(
        server.json(show(&ids.client)).await,
        server
            .api("GET", &format!("/api/tasks/{}", ids.client), None)
            .await
    );

    // Each writing command prints the answer the server gave it
    let added = server.json(add("Fresh card", Some(DOING), None, &[])).await;
    assert_eq!(added["name"], "Fresh card");
    assert_eq!(added["column_id"], server.doing);
    let moved = server.json(move_to(short(&ids.docs), DOING)).await;
    assert_eq!(moved["id"], ids.docs);
    assert_eq!(moved["column_id"], server.doing);
    let noted = server
        .json(note(short(&ids.docs), "Started", "status", Some("builder")))
        .await;
    assert_eq!(noted["body"], "Started");
    assert_eq!(noted["kind"], "status");
    let appended = server
        .json(outcome(
            short(&ids.docs),
            Some("The docs build"),
            None,
            None,
        ))
        .await;
    assert_eq!(appended["name"], "The docs build");
    let ticked = server
        .json(outcome(short(&ids.docs), None, Some(1), None))
        .await;
    assert_eq!(ticked["done"], true);
    let linked = server
        .json(link(
            short(&ids.docs),
            LinkKind::Related,
            short(&ids.review),
        ))
        .await;
    assert_eq!(linked["target_id"], ids.review, "{linked}");
    assert_eq!(linked["kind"], "related", "{linked}");
    let labelled = server.json(label(short(&ids.docs), &["ui"], &[])).await;
    assert!(labelled["labels"].to_string().contains("ui"), "{labelled}");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("trace.txt");
    fs::write(&path, b"line one\n").expect("write");
    let attached = server
        .json(attach(short(&ids.docs), &path, Some("text/plain")))
        .await;
    assert_eq!(attached["name"], "trace.txt");
}

#[tokio::test(flavor = "multi_thread")]
async fn board_json_should_print_the_server_error_body_with_its_status() {
    let server = start().await;
    let ids = server.seed().await;
    let owner = server
        .db
        .owner()
        .expect("read")
        .expect("admin")
        .account_id();
    let past = Utc::now().timestamp() - 60;
    let (record, expired) = new_api_token_record(&owner, "lapsed", AuthScope::Read, Some(past));
    server.db.create_api_token(&record).expect("expired token");
    let locked = server
        .card(&server.backlog, "Locked card", None, &["needs:human"])
        .await;

    // Each refusal keeps the code and the fields of the server body
    let invalid = server.with_token("pomb_unknown", json_ls()).await;
    let (code, object) = json_failure(invalid);
    assert_eq!(code, 1);
    assert_eq!(object["status"], 401, "{object}");
    assert_eq!(object["code"], "token_invalid", "{object}");
    assert!(object["message"].is_string(), "{object}");

    let (_, object) = json_failure(server.with_token(&expired, json_ls()).await);
    assert_eq!(object["status"], 401, "{object}");
    assert_eq!(object["code"], "token_expired", "{object}");

    let (code, object) = json_failure(
        server
            .write(BoardArgs {
                json: true,
                ..move_to(short(&locked), DOING)
            })
            .await,
    );
    assert_eq!(code, 1);
    assert_eq!(object["status"], 403, "{object}");
    assert_eq!(object["code"], "card_locked", "{object}");
    assert!(object["message"].is_string(), "{object}");

    server
        .db
        .set_column_wip(&server.shipped, Some(1))
        .expect("wip");
    refuse_over_limits(&server.db, &server.board_id);
    let (_, object) = json_failure(
        server
            .write(BoardArgs {
                json: true,
                ..move_to(short(&ids.docs), TEST_SHIPPED_COLUMN)
            })
            .await,
    );
    assert_eq!(object["status"], 409, "{object}");
    assert_eq!(object["code"], "wip_limit_reached", "{object}");

    let (code, object) = json_failure(
        server
            .with_token(
                &server.token,
                BoardArgs {
                    json: true,
                    ..note(short(&ids.docs), "Not allowed", "agent", None)
                },
            )
            .await,
    );
    assert_eq!(code, 1);
    assert_eq!(object["status"], 403, "{object}");
    assert_eq!(object["code"], "permission_denied", "{object}");
    assert!(object["permission"].is_string(), "{object}");
    assert!(object.get("board_id").is_some(), "{object}");
}

#[tokio::test(flavor = "multi_thread")]
async fn board_json_should_carry_the_retry_wait_the_gateway_status_and_no_token() {
    const TOKEN: &str = "pomb_echoed-secret";
    const LIMITED: &str = r#"{"code":"rate_limited","message":"slow down"}"#;
    let wait =
        |url: String| async move { failure_from(&url, TOKEN, Limits::default(), json_ls()).await };

    // A whole-second wait is kept and a date wait is dropped
    let (code, object) = wait(serve(canned(429, &[("retry-after", "7")], LIMITED)).await).await;
    assert_eq!(code, 1);
    assert_eq!(
        object,
        json!({"status": 429, "code": "rate_limited", "message": "slow down", "retry_after": 7})
    );

    let dated = canned(
        429,
        &[("retry-after", "Wed, 21 Oct 2026 07:28:00 GMT")],
        LIMITED,
    );
    let (_, object) = wait(serve(dated).await).await;
    assert_eq!(
        object,
        json!({"status": 429, "code": "rate_limited", "message": "slow down"})
    );

    // A gateway body that is not an error object still gets a code and a message
    let page = "<html><body>Bad gateway</body></html>";
    let (_, object) = wait(serve(canned(502, &[], page)).await).await;
    assert_eq!(
        object,
        json!({"status": 502, "code": null, "message": page})
    );

    let (_, object) = wait(serve(canned(502, &[], r#"["bad gateway"]"#)).await).await;
    assert_eq!(
        object,
        json!({"status": 502, "code": null, "message": r#"["bad gateway"]"#})
    );

    // A body that echoes the token comes out with the token replaced
    let echo = r#"{"code":"oops","message":"you sent Bearer pomb_echoed-secret","detail":"pomb_echoed-secret"}"#;
    let (_, object) = wait(serve(canned(500, &[], echo)).await).await;
    assert_eq!(
        object,
        json!({"status": 500, "code": "oops", "message": "you sent Bearer ***", "detail": "***"})
    );
    let (_, object) = wait(serve(canned(500, &[], "token pomb_echoed-secret")).await).await;
    assert_without(TOKEN, &[&object.to_string()]);
    assert_eq!(object["message"], "token ***");
}

#[tokio::test(flavor = "multi_thread")]
async fn board_json_should_name_each_failure() {
    let server = start().await;
    let ids = server.seed().await;
    let json_of = |args| BoardArgs { json: true, ..args };

    // Failures the command line and the board decide
    assert_coded(
        json_failure(server.write(json_of(show("ffffffff"))).await),
        1,
        "failed",
        Value::Null,
    );
    assert_coded(
        json_failure(server.write(json_of(ls(Some("Nowhere"), None, None))).await),
        2,
        "usage",
        Value::Null,
    );
    assert_coded(
        json_failure(
            server
                .write(json_of(outcome(short(&ids.client), None, Some(9), None)))
                .await,
        ),
        2,
        "no_such_outcome",
        Value::Null,
    );

    // Failures of the transport, from nothing sent to a stalled answer
    let closed = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let closed_url = format!("http://{}", closed.local_addr().expect("address"));
    drop(closed);
    assert_coded(
        failure_from(&closed_url, "pomb_t", Limits::default(), json_ls()).await,
        1,
        "unreachable",
        Value::Null,
    );
    assert_coded(
        failure_from(&listen(false).await, "pomb_t", Limits::default(), json_ls()).await,
        1,
        "no_answer",
        Value::Null,
    );
    let short_wait = Limits {
        connect: std::time::Duration::from_secs(CONNECT_WAIT_SECS),
        total: std::time::Duration::from_millis(TOTAL_WAIT_MILLIS),
    };
    assert_coded(
        failure_from(&listen(true).await, "pomb_t", short_wait, json_ls()).await,
        1,
        "timeout",
        Value::Null,
    );
    assert_coded(
        failure_from(
            &stall_after_headers().await,
            "pomb_t",
            short_wait,
            json_ls(),
        )
        .await,
        1,
        "timeout",
        Value::Null,
    );

    // Answers below 400 that are not the JSON expected, from a read and from a write
    let page = serve(canned(200, &[], "not json")).await;
    assert_coded(
        failure_from(&page, "pomb_t", Limits::default(), json_ls()).await,
        1,
        "unreadable",
        json!(200),
    );
    let stub = Router::new()
        .route(
            "/api/boards",
            get(|| async { axum::Json(json!([{"id": "b1", "name": "Pomb"}])) }),
        )
        .route(
            "/api/boards/b1",
            get(|| async { axum::Json(json!({"columns": [{"id": "c1", "name": "Backlog"}]})) }),
        )
        .route(
            "/api/boards/b1/export-data",
            get(|| async {
                axum::Json(
                    json!({"tasks": [{"id": "abcdef01-0000", "name": "x", "column_id": "c1"}]}),
                )
            }),
        )
        .route(
            "/api/tasks/abcdef01-0000/comments",
            post(|| async { "accepted" }),
        );
    assert_coded(
        failure_from(
            &serve(stub).await,
            "pomb_t",
            Limits::default(),
            json_of(note("abcdef01", "hello", "agent", None)),
        )
        .await,
        1,
        "unreadable",
        json!(200),
    );

    // A second board makes the name of the board needed
    let owner = server
        .db
        .owner()
        .expect("read")
        .expect("admin")
        .account_id();
    server.db.create_board(&owner, "Other").expect("board");
    assert_coded(
        json_failure(server.write(json_of(ls(None, None, None))).await),
        2,
        "ambiguous_board",
        Value::Null,
    );
}

#[test]
fn board_help_should_say_what_json_prints_and_how_it_exits() {
    let mut command = Args::command();
    let help = command
        .find_subcommand_mut("board")
        .expect("board")
        .render_long_help()
        .to_string();
    let help = help.split_whitespace().collect::<Vec<_>>().join(" ");
    for word in [
        "--json",
        "one JSON document on stdout",
        "one JSON object on stdout, nothing on stderr",
        "status, code, message and retry_after",
        "usage",
        "no_such_outcome",
        "ambiguous_board",
        "unreachable",
        "no_answer",
        "timeout",
        "unreadable",
        "failed",
        "the exit status is 0",
        "the exit status is 1, or 2",
        "unreachable means the server received nothing",
        "no_answer, timeout and unreadable may follow a write the server applied",
    ] {
        assert!(help.contains(word), "{word} in {help}");
    }
}

fn fence_writes(card: &str, other: &str) -> Vec<BoardArgs> {
    vec![
        move_to(card, DOING),
        note(card, "Fenced", "status", None),
        outcome(card, Some("The fence holds"), None, None),
        outcome(card, None, Some(1), None),
        outcome(card, None, None, Some(1)),
        link(card, LinkKind::BlockedBy, other),
        label(card, &["guarded"], &[]),
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn board_writes_should_write_the_card_under_its_live_fence() {
    let server = start().await;
    let ids = server.seed().await;
    let fence = server.live_fence(&ids.client).await;
    let card = short(&ids.client);
    let writes = vec![
        (move_to(card, BACKLOG), format!("moved {card} to {BACKLOG}")),
        (
            note(card, "Fenced", "status", None),
            format!("noted {card}"),
        ),
        (
            outcome(card, Some("The fence holds"), None, None),
            format!("added outcome 3 to {card}"),
        ),
        (
            outcome(card, None, Some(2), None),
            format!("ticked outcome 2 of {card}"),
        ),
        (
            outcome(card, None, None, Some(1)),
            format!("unticked outcome 1 of {card}"),
        ),
        (
            link(card, LinkKind::BlockedBy, short(&ids.review)),
            format!("linked {card} blocked_by {}", short(&ids.review)),
        ),
        (
            label(card, &["guarded"], &[]),
            format!("labels of {card}: cli,rust,guarded"),
        ),
    ];

    // Each write goes up under the live fence and answers
    for (args, said) in writes {
        let verb = format!("{args:?}");
        let got = server.write(fenced(args, fence)).await;
        assert_eq!(got.as_deref().ok(), Some(said.as_str()), "{verb}: {got:?}");
    }

    // The card holds every change
    let shown = server.output(show(card)).await;
    assert!(
        shown.contains("- [ ] Client reads the env\n- [x] ls works\n- [ ] The fence holds"),
        "{shown}"
    );
    assert!(shown.contains("Fenced"), "{shown}");
    assert!(shown.contains(BACKLOG), "{shown}");
    let links = server
        .api("GET", &format!("/api/tasks/{}/links", ids.client), None)
        .await;
    assert_eq!(links.as_array().expect("links").len(), 1, "{links}");
}

#[tokio::test(flavor = "multi_thread")]
async fn board_writes_should_refuse_a_stale_fence_and_leave_the_card_unchanged() {
    let server = start().await;
    let ids = server.seed().await;
    let stale = server.live_fence(&ids.client).await + 1;
    let card = short(&ids.client);
    let before = server.snapshot(&ids.client).await;

    // Each write under another fence is refused and changes nothing
    let writes = vec![
        move_to(card, BACKLOG),
        note(card, "Fenced", "status", None),
        outcome(card, Some("The fence holds"), None, None),
        outcome(card, None, Some(2), None),
        outcome(card, None, None, Some(1)),
        link(card, LinkKind::BlockedBy, short(&ids.review)),
        label(card, &["guarded"], &["rust"]),
    ];
    for args in writes {
        let verb = format!("{args:?}");
        let error = server
            .write(fenced(args, stale))
            .await
            .expect_err("refused");
        let line = report(&error);
        assert_eq!(exit_status(&error), 1, "{verb}: {line}");
        assert!(
            line.contains("pomb answered 409") && line.contains("stale owner fence"),
            "{verb}: {line}"
        );
        assert!(!line.contains('\n'), "{verb}: {line}");
        assert_eq!(server.snapshot(&ids.client).await, before, "{verb}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn board_writes_should_send_if_owner_fence_only_when_given_the_flag() {
    let server = start().await;
    let ids = server.seed().await;
    let seen: Arc<Mutex<Vec<Option<String>>>> = Arc::default();
    let url = serve(
        server
            .app
            .clone()
            .layer(from_fn_with_state(Arc::clone(&seen), record_fence)),
    )
    .await;
    let token = server.admin.clone();
    let run_all = |writes: Vec<BoardArgs>| {
        let (url, token) = (url.clone(), token.clone());
        async move {
            tokio::task::spawn_blocking(move || {
                let client = Client::new(&url, token, Limits::default());
                for args in writes {
                    run(&client, &args, Utc::now()).expect("write");
                }
            })
            .await
            .expect("join");
        }
    };

    // A write with no flag sends no header
    run_all(fence_writes(short(&ids.docs), short(&ids.ship))).await;
    let without = std::mem::take(&mut *seen.lock().expect("seen"));
    assert_eq!(without, vec![None; 7], "no flag, no header");

    // The same writes with the flag send its number
    let with = fence_writes(short(&ids.triage), short(&ids.ship))
        .into_iter()
        .map(|args| fenced(args, 3))
        .collect();
    run_all(with).await;
    let with = std::mem::take(&mut *seen.lock().expect("seen"));
    assert_eq!(with, vec![Some("3".to_string()); 7], "the flag, its header");
}

async fn record_fence(
    State(seen): State<Arc<Mutex<Vec<Option<String>>>>>,
    request: Request,
    next: Next,
) -> Response {
    if request.method() != Method::GET {
        let fence = request
            .headers()
            .get(routes::IF_OWNER_FENCE)
            .map(|value| value.to_str().expect("ascii").to_string());
        seen.lock().expect("seen").push(fence);
    }
    next.run(request).await
}

#[test]
fn board_fence_should_fail_at_parse_with_status_two_unless_a_write_takes_a_number() {
    let card = "abcdef12";

    // A bad number, and a command that takes no fence, fail at parse
    for line in [
        vec!["move", card, DOING, "--fence", "-1"],
        vec!["move", card, DOING, "--fence", "x"],
        vec!["move", card, DOING, "--fence", "1.5"],
        vec!["move", card, DOING, "--fence"],
        vec!["note", card, "Text", "--fence", "-1"],
        vec!["outcome", card, "--tick", "1", "--fence", "x"],
        vec!["link", card, "related", card, "--fence", "-3"],
        vec!["label", card, "ui", "--fence", ""],
        vec!["ls", "--fence", "1"],
        vec!["show", card, "--fence", "1"],
        vec!["add", "Name", "--fence", "1"],
        vec!["attach", card, "file.log", "--fence", "1"],
    ] {
        let mut full = vec!["pomb", "board"];
        full.extend(&line);
        let Err(error) = Args::try_parse_from(full) else {
            panic!("{line:?} parsed");
        };
        assert_eq!(error.exit_code(), 2, "{line:?}");
    }

    // The largest u64 is a fence
    let args = Args::try_parse_from([
        "pomb",
        "board",
        "move",
        card,
        DOING,
        "--fence",
        "18446744073709551615",
    ])
    .expect("parse");
    let Command::Board(board) = args.command else {
        panic!("not a board command");
    };
    let BoardCommand::Move(target) = board.command else {
        panic!("not move");
    };
    assert_eq!(target.guard.fence, Some(u64::MAX));
}

fn leaf_commands<'a>(
    command: &'a clap::Command,
    path: &str,
    found: &mut Vec<(String, &'a clap::Command)>,
) {
    for sub in command.get_subcommands() {
        let name = format!("{path} {}", sub.get_name()).trim().to_string();
        if sub.has_subcommands() {
            leaf_commands(sub, &name, found);
        } else {
            found.push((name, sub));
        }
    }
}

#[test]
fn board_commands_should_take_a_fence_unless_they_are_listed_as_unfenced() {
    const UNFENCED: [&str; 4] = ["ls", "show", "add", "attach"];

    // Collect every leaf command, groups included, and check the list names real ones
    let root = Args::command();
    let board = root.find_subcommand("board").expect("board");
    let mut leaves = Vec::new();
    leaf_commands(board, "", &mut leaves);
    for name in UNFENCED {
        assert!(leaves.iter().any(|(leaf, _)| leaf == name), "{name}");
    }

    // Every leaf outside the list takes --fence, and every one on it refuses it
    let mut fenced = Vec::new();
    for (name, leaf) in &leaves {
        let has_fence = leaf
            .get_arguments()
            .any(|arg| arg.get_long() == Some("fence"));
        match (UNFENCED.contains(&name.as_str()), has_fence) {
            (true, true) => panic!("{name} is listed as unfenced and takes --fence"),
            (false, false) => panic!("{name} writes with no --fence and is not listed as unfenced"),
            (false, true) => fenced.push(name.as_str()),
            (true, false) => {}
        }
    }
    assert_eq!(
        fenced,
        ["move", "note", "outcome", "link", "label"],
        "the fenced commands"
    );
}
