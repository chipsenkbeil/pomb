use std::collections::BTreeSet;
use std::path::PathBuf;

use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::server::{passkey_mode, unthrottled_limits};
use super::test_support::{
    Accounts, Ids, Payload, Seeded, Who, call, held_disk, open, payload, registered, seed,
    seed_link, seed_question, seeded, send, unique_token_name, uri,
};
use super::{ROUTE_ACCESS, RouteClass, Writes, router};
use crate::AppState;
use crate::auth::{PENDING_ROUTES, new_api_token_record, required_permission, required_role};
use crate::db::{BootstrapToken, Change, Db};
use crate::models::{
    AccountId, Actor, ActorKind, AuthScope, BoardAccess, BoardRole, ExportTemplate,
    MAX_EXPORT_TEMPLATES, RepeatSchedule, TaskKind,
};
use crate::permissions::Permission;

/// Largest response body a test reads.
const MAX_BODY_BYTES: usize = 16 << 20;

/// Fewest Board, Task and Entity routes the cross-account matrix must attack.
const MIN_MATRIX_ROUTES: usize = 60;

/// Fewest token-writable task routes the lock-check test must read.
const MIN_TOKEN_WRITABLE_TASK_ROUTES: usize = 40;

/// Fewest routes the router source must yield, so a broken parse cannot pass the coverage test.
const MIN_REGISTERED_ROUTES: usize = 130;

/// Path parameters that name a row inside the board or task the route's main id names.
const SUB_ID_PARAMS: &[&str] = &[
    "sub_id",
    "link_id",
    "comment_id",
    "attachment_id",
    "version_id",
    "color_id",
    "feed_id",
    "bookmark_id",
    "template_id",
    "group_id",
    "webhook_id",
    "widget_id",
];

/// Builds the two accounts on a fresh database.
async fn accounts() -> Accounts {
    open(&seeded().await)
}

/// Returns ids no account holds.
fn missing() -> Ids {
    let fresh = || uuid::Uuid::new_v4().to_string();
    Ids {
        account: fresh(),
        handle: fresh(),
        board: fresh(),
        board2: fresh(),
        column: fresh(),
        lane: fresh(),
        task: fresh(),
        task2: fresh(),
        binned: fresh(),
        subtask: fresh(),
        link: fresh(),
        comment: fresh(),
        attachment: fresh(),
        version: fresh(),
        color: fresh(),
        feed: fresh(),
        bookmark: fresh(),
        export_template: fresh(),
        limit_group: fresh(),
        field: fresh(),
        webhook: fresh(),
        inbound: fresh(),
        entry: fresh(),
        template: fresh(),
        subtask_template: fresh(),
        dashboard: fresh(),
        widget: fresh(),
        token: fresh(),
        passkey: fresh(),
    }
}

/// Makes the answer to a missing id comparable with the answer to another account's: the ids in
/// it are blanked.
fn without_ids(text: &str, ids: &[&Ids]) -> String {
    let mut text = text.to_string();
    for id in ids.iter().flat_map(|ids| ids.all()) {
        text = text.replace(id, "<id>");
    }
    text
}

/// Every Board, Task and Entity route answers B's token and B's session on A's ids with the 404 a
/// missing id gets, leaves the database file byte-identical, and still serves A.
#[tokio::test]
async fn cross_account_matrix_should_answer_not_found_for_every_owned_route() {
    attack_every_owned_route(&seeded().await).await;
}

/// A viewer and a member of A's board are refused with a 403, and change nothing, on every Board
/// and Task route that needs a higher role, and on every Entity route that does.
#[tokio::test]
async fn cross_account_matrix_should_refuse_a_viewer_and_a_member_on_routes_above_their_role() {
    let fx = accounts().await;
    let mut covered = 0;
    for role in [BoardRole::Viewer, BoardRole::Member] {
        fx.db
            .set_board_member(&fx.a_ids.board, &fx.b_ids.handle, role)
            .expect("join");
        for (method, path, class, _) in ROUTE_ACCESS {
            if !matches!(
                class,
                RouteClass::Board | RouteClass::Task | RouteClass::Entity
            ) || required_role(method, path) <= role
            {
                continue;
            }
            let foreign = uri(*class, path, &fx.a_ids, &fx.a_ids);
            let attack = payload(method, path, &fx.b_ids);
            let tasks = format!("/api/boards/{}/tasks", fx.a_ids.board);
            let (_, before) =
                send(&fx.app, Who::Token(&fx.a_token), &Method::GET, &tasks, None).await;
            let (status, text) = send(
                &fx.app,
                Who::Token(&fx.b_token),
                method,
                &foreign,
                attack.as_ref(),
            )
            .await;
            if *class == RouteClass::Entity {
                assert!(!status.is_success(), "{role:?} {method} {path}: {text}");
            } else {
                assert_eq!(
                    status,
                    StatusCode::FORBIDDEN,
                    "{role:?} {method} {path}: {text}"
                );
            }
            let (_, after) =
                send(&fx.app, Who::Token(&fx.a_token), &Method::GET, &tasks, None).await;
            assert!(
                after == before,
                "{role:?} {method} {path}: the refused request changed the board"
            );
            covered += 1;
        }
    }
    assert!(covered > MIN_MATRIX_ROUTES, "covered only {covered}");
}

/// The matrix holds for accounts made through multi mode's real setup and invite registration,
/// with the admin attacking a member: the admin gets none of the member's board content.
#[tokio::test]
async fn cross_account_matrix_should_hold_for_registered_accounts_with_the_admin_attacking() {
    let seeded = registered().await;
    attack_every_owned_route(&seeded).await;
    lists_should_hold_only_own_rows_of(&open(&seeded), &seeded).await;
}

/// Attacks every Board, Task and Entity route of `seeded`'s A as its B.
async fn attack_every_owned_route(seeded: &Seeded) {
    let mut covered = 0;
    let mut assertions = 0;
    for (method, path, class, _) in ROUTE_ACCESS {
        if !matches!(
            class,
            RouteClass::Board | RouteClass::Task | RouteClass::Entity
        ) {
            continue;
        }
        let fx = open(seeded);
        let foreign = uri(*class, path, &fx.a_ids, &fx.a_ids);
        let absent_ids = missing();
        let absent = uri(*class, path, &absent_ids, &absent_ids);
        let attack = payload(method, path, &fx.b_ids);

        let (status, _) = send(
            &fx.app,
            Who::Token(&fx.b_token),
            &Method::GET,
            "/api/boards",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let before = std::fs::read(&fx.path).expect("read db file");
        for who in [Who::Token(&fx.b_token), Who::Session(&fx.b_cookie)] {
            let (status, text) = send(&fx.app, who, method, &foreign, attack.as_ref()).await;
            assert_eq!(
                status,
                StatusCode::NOT_FOUND,
                "{method} {path} as B ({who:?}) on A's ids: {text}"
            );
            let (absent_status, absent_text) =
                send(&fx.app, who, method, &absent, attack.as_ref()).await;
            assert_eq!(
                (status, without_ids(&text, &[&fx.a_ids])),
                (absent_status, without_ids(&absent_text, &[&absent_ids])),
                "{method} {path} as B ({who:?}): another account's id must look missing"
            );
            if let Who::Token(_) = who {
                let error: Value = serde_json::from_str(&text).expect("json error");
                assert_eq!(error["code"], "not_found", "{method} {path}: {text}");
                assertions += 1;
            }
            assertions += 2;
        }
        if let Some(cookie) = &fx.pending_cookie {
            assert_pending_refused(&fx.app, cookie, method, path, &foreign).await;
            assertions += 1;
        }
        assert!(
            std::fs::read(&fx.path).expect("read db file") == before,
            "{method} {path}: B's and the pending account's requests changed the database"
        );
        assertions += 1;

        let own = payload(method, path, &fx.a_ids);
        let (status, text) = send(
            &fx.app,
            Who::Token(&fx.a_token),
            method,
            &foreign,
            own.as_ref(),
        )
        .await;
        assert!(
            status != StatusCode::NOT_FOUND && !status.is_server_error(),
            "{method} {path} as A: {status} {text}"
        );
        assertions += 1;
        covered += 1;
    }
    assert!(
        covered > MIN_MATRIX_ROUTES,
        "the matrix covered only {covered} routes"
    );
    println!("cross-account matrix: {covered} routes, {assertions} assertions");
}

/// Asserts that an account waiting for approval gets nowhere with `method` on `uri`, an instance
/// of the route `path`: an API route answers 403 `account_pending`, and a page sends it to
/// `/pending`.
async fn assert_pending_refused(
    app: &axum::Router,
    cookie: &str,
    method: &Method,
    path: &str,
    uri: &str,
) {
    let reply = call(app, method.as_str(), uri, &[("cookie", cookie)], None).await;
    if path.starts_with("/api/") {
        assert_eq!(
            (reply.status, reply.code.as_deref()),
            (StatusCode::FORBIDDEN, Some("account_pending")),
            "{method} {path} as the pending account: {}",
            reply.body
        );
    } else {
        assert_eq!(
            (reply.status, reply.location.as_deref()),
            (StatusCode::SEE_OTHER, Some("/pending")),
            "{method} {path} as the pending account: {}",
            reply.body
        );
    }
}

/// Every route behind the auth layer but the pending page and sign-out refuses an account that
/// waits for approval, and leaves the database file byte-identical.
#[tokio::test]
async fn pending_account_should_reach_no_route_but_the_pending_page() {
    let seeded = registered().await;
    let fx = open(&seeded);
    let cookie = fx.pending_cookie.as_deref().expect("a pending account");
    let before = std::fs::read(&fx.path).expect("read db file");
    let mut covered = 0;
    for (method, path, class, _) in ROUTE_ACCESS {
        if *class == RouteClass::Public || PENDING_ROUTES.contains(path) {
            continue;
        }
        let target = match class {
            RouteClass::Board | RouteClass::Task | RouteClass::Entity => {
                uri(*class, path, &fx.a_ids, &fx.a_ids)
            }
            _ => path.replace(":id", &fx.a_ids.account),
        };
        assert_pending_refused(&fx.app, cookie, method, path, &target).await;
        covered += 1;
    }
    assert!(
        std::fs::read(&fx.path).expect("read db file") == before,
        "the pending account's requests changed the database"
    );
    assert!(covered > MIN_MATRIX_ROUTES, "covered only {covered} routes");
    let page = call(&fx.app, "GET", "/pending", &[("cookie", cookie)], None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
}

/// Returns the stored rows of the board in `ids`: its tasks with their subtasks, comments and
/// attachments, its palette, the links of its task and the bytes of its attachment.
fn board_rows(db: &Db, ids: &Ids) -> String {
    json!({
        "tasks": db.board_tasks(&ids.board).expect("tasks"),
        "colors": db.list_colors(&ids.board).expect("colors"),
        "links": db.list_task_links(&ids.task).expect("links"),
        "attachment": db.read_attachment_data(&ids.attachment).expect("attachment"),
    })
    .to_string()
}

/// B's token revokes only itself: A's token and session still answer.
#[tokio::test]
async fn revoking_a_token_should_not_touch_another_accounts_tokens() {
    let fx = accounts().await;
    let revoke = "/api/v1/auth/tokens/revoke-self";
    let revoked = Who::Token(&fx.b_token);
    let (status, text) = send(&fx.app, revoked, &Method::POST, revoke, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let (status, _) = send(&fx.app, revoked, &Method::GET, "/api/boards", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    for who in [Who::Token(&fx.a_token), Who::Session(&fx.a_cookie)] {
        let (status, text) = send(&fx.app, who, &Method::GET, "/api/boards", None).await;
        assert_eq!(status, StatusCode::OK, "{who:?}: {text}");
    }
}

/// A route whose path names B's own board or task and a row of A's inside it answers exactly as
/// it answers a missing row, and changes nothing.
#[tokio::test]
async fn sub_entity_ids_should_not_cross_accounts() {
    let seeded = seeded().await;
    let mut covered = 0;
    for (method, path, class, _) in ROUTE_ACCESS {
        if !SUB_ID_PARAMS
            .iter()
            .any(|name| path.split('/').any(|segment| segment == format!(":{name}")))
        {
            continue;
        }
        let fx = open(&seeded);
        let foreign = uri(*class, path, &fx.b_ids, &fx.a_ids);
        let absent_ids = missing();
        let absent = uri(*class, path, &fx.b_ids, &absent_ids);
        let attack = payload(method, path, &fx.b_ids);
        let before = board_rows(&fx.db, &fx.a_ids);
        for who in [Who::Token(&fx.b_token), Who::Session(&fx.b_cookie)] {
            let (status, text) = send(&fx.app, who, method, &foreign, attack.as_ref()).await;
            let (absent_status, absent_text) =
                send(&fx.app, who, method, &absent, attack.as_ref()).await;
            assert!(
                status.is_client_error(),
                "{method} {path} as B ({who:?}) with A's row: {status} {text}"
            );
            assert_eq!(
                (status, without_ids(&text, &[&fx.a_ids])),
                (absent_status, without_ids(&absent_text, &[&absent_ids])),
                "{method} {path} as B ({who:?}): A's row inside B's must look missing"
            );
        }
        assert_eq!(
            board_rows(&fx.db, &fx.a_ids),
            before,
            "{method} {path}: B's requests changed A's rows"
        );
        covered += 1;
    }
    assert!(
        covered >= SUB_ID_PARAMS.len(),
        "covered only {covered} routes"
    );
}

/// B cannot retype A's link through A's own task path, and the refusal changes nothing.
#[tokio::test]
async fn link_retype_should_hide_another_accounts_link() {
    let fx = accounts().await;
    let foreign = format!("/api/tasks/{}/links/{}", fx.a_ids.task, fx.a_ids.link);
    let attack = Payload::Json(json!({"kind": "blocked_by"}));
    let before = board_rows(&fx.db, &fx.a_ids);
    for who in [Who::Token(&fx.b_token), Who::Session(&fx.b_cookie)] {
        let (status, text) = send(&fx.app, who, &Method::PATCH, &foreign, Some(&attack)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{who:?}: {text}");
    }
    assert_eq!(board_rows(&fx.db, &fx.a_ids), before);
}

/// Method-router builders the route parser reads.
const PARSED_METHODS: &[&str] = &["get", "post", "put", "patch", "delete"];

/// Calls that add routes in ways the route parser does not read.
const OPAQUE_ROUTER_CALLS: &[&str] = &[
    "merge",
    "nest",
    "nest_service",
    "route_service",
    "any",
    "on",
    "any_service",
    "on_service",
    "get_service",
    "post_service",
    "put_service",
    "patch_service",
    "delete_service",
];

/// Calls that build a router or add a route at all.
const ROUTER_CALLS: &[&str] = &["route", "Router::new", "merge", "nest", "nest_service"];

/// The one opaque call the router may make: the debug build's static files, which no handler
/// serves.
const DEBUG_STATIC_FILES: &str = r#"router.nest_service("/static", ServeDir::new("static"))"#;

/// Returns how many times `text` calls `name`, a call being `name(` after a non-identifier
/// character.
fn calls(text: &str, name: &str) -> usize {
    text.match_indices(&format!("{name}("))
        .filter(|(at, _)| {
            text[..*at]
                .chars()
                .next_back()
                .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
        })
        .count()
}

/// Returns `text` without its inline `#[cfg(test)]` modules, each cut from its opening brace to
/// the brace that closes it.
fn without_test_modules(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("#[cfg(test)]\nmod ") {
        let header = &rest[start..];
        let line_end = header.find('\n').map_or(header.len(), |at| at + 1);
        let declaration = &header[line_end
            ..header[line_end..]
                .find('\n')
                .map_or(header.len(), |at| line_end + at)];
        out.push_str(&rest[..start]);
        if !declaration.ends_with('{') {
            out.push_str(&header[..line_end + declaration.len()]);
            rest = &header[line_end + declaration.len()..];
            continue;
        }
        let mut depth = 0usize;
        let mut end = header.len();
        for (at, c) in header.char_indices().skip(line_end + declaration.len() - 1) {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = at + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        rest = &header[end..];
    }
    out.push_str(rest);
    out
}

/// Returns the production source of every `.rs` file under `dir`, keyed by path: a file a
/// `#[cfg(test)] mod` line names is left out, and every other file loses its inline test modules.
fn production_sources(dir: &std::path::Path) -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in std::fs::read_dir(&next).expect("read src dir") {
            let entry_path = entry.expect("dir entry").path();
            if entry_path.is_dir() {
                pending.push(entry_path);
            } else if entry_path.extension().is_some_and(|ext| ext == "rs") {
                let text = std::fs::read_to_string(&entry_path).expect("read source");
                files.push((entry_path, text));
            }
        }
    }
    let test_modules: Vec<String> = files
        .iter()
        .flat_map(|(_, text)| text.split("#[cfg(test)]\nmod ").skip(1))
        .filter_map(|rest| rest.split_once(";\n").map(|(name, _)| format!("{name}.rs")))
        .filter(|name| !name.contains(char::is_whitespace))
        .collect();
    files
        .into_iter()
        .filter(|(file, _)| {
            let name = file
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            !test_modules.iter().any(|module| module == name)
        })
        .map(|(file, text)| {
            let production = without_test_modules(&text);
            (file, production)
        })
        .collect()
}

/// Every route is registered by a `.route(` call inside `router()` with a method router the
/// parser reads, so none can hide from [`registered_routes`] and the coverage test.
#[test]
fn routes_should_be_registered_only_where_the_coverage_parser_reads() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let sources = production_sources(&src);
    let routes_rs = src.join("routes.rs");
    let mut router_body = None;
    for (file, text) in &sources {
        let (outside, inside) = if *file == routes_rs {
            let start = text.find("pub fn router(").expect("router fn");
            let end = start + text[start..].find("\n}\n").expect("router fn end");
            router_body = Some(&text[start..end]);
            (
                format!("{}{}", &text[..start], &text[end..]),
                &text[start..end],
            )
        } else {
            (text.clone(), "")
        };
        for name in ROUTER_CALLS {
            assert_eq!(
                calls(&outside, name),
                0,
                "{}: `{name}(` outside router() builds routes the coverage test cannot see",
                file.display()
            );
        }
        let inside = inside.replacen(DEBUG_STATIC_FILES, "", 1);
        for name in OPAQUE_ROUTER_CALLS {
            assert_eq!(
                calls(&inside, name),
                0,
                "{}: router() calls `{name}(`, which the coverage parser does not read",
                file.display()
            );
        }
    }
    let body = router_body.expect("router() in src/routes.rs");
    assert_eq!(
        body.matches(DEBUG_STATIC_FILES).count(),
        1,
        "router() serves the debug static files once"
    );
    let fallback = body.find(".fallback(").expect("fallback");
    assert_eq!(
        calls(&body[fallback..], "route"),
        0,
        "a route after the fallback is outside the coverage parser"
    );
    for call in body[..fallback].split(".route(").skip(1) {
        let path = call.split('"').nth(1).expect("route path");
        assert!(
            PARSED_METHODS.iter().any(|method| calls(call, method) > 0),
            "{path}: no method router the coverage parser reads"
        );
    }
}

/// The calls a token-writable task route may make to take its task through the lock check.
const LOCK_STEPS: &[&str] = &[
    "writable_task(",
    "lock_task(",
    "ensure_unlocked(",
    "ensure_labels_unlocked(",
    "ensure_task_id_unlocked(",
    "ensure_timer_task_unlocked(",
];

/// The shared handler preludes a task route may delegate to, each of which must make a lock step.
const LOCK_DELEGATES: &[&str] = &["seat_change", "set_epic_closed", "change_cover"];

/// The token-writable task handlers that write nothing to their task, so need no lock step: one
/// reads the task's subtask names and saves them as an account's template.
const LOCK_EXEMPT: &[&str] = &["save_subtask_template"];

/// Returns the name of the handler the router registers for `method` on `path`, read from its
/// source.
#[must_use]
fn handler_of(source: &str, path: &str, method: &str) -> String {
    let start = source.find("pub fn router(").expect("router fn");
    let end = start + source[start..].find(".fallback(").expect("fallback");
    let call = source[start..end]
        .split(".route(")
        .skip(1)
        .find(|call| call.split('"').nth(1) == Some(path))
        .expect("the router registers the path");
    let handlers = &call[call.find(path).expect("path") + path.len()..];
    let needle = format!("{method}(");
    let at = handlers
        .match_indices(&needle)
        .map(|(at, _)| at)
        .find(|at| {
            handlers[..*at]
                .chars()
                .next_back()
                .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
        })
        .expect("the route's handler for the method");
    let rest = &handlers[at + needle.len()..];
    let name = &rest[..rest.find(')').expect("the handler's closing paren")];
    name.rsplit("::")
        .next()
        .expect("a handler name")
        .to_string()
}

/// Returns the source of the function `name` in `source`, from its signature to its closing brace.
#[must_use]
fn fn_body<'a>(source: &'a str, name: &str) -> &'a str {
    let start = ["(", "<"]
        .iter()
        .find_map(|open| source.find(&format!("fn {name}{open}")))
        .unwrap_or_else(|| panic!("routes.rs defines fn {name}"));
    let end = source[start..]
        .find("\n}\n")
        .expect("the fn's closing brace");
    &source[start..start + end]
}

#[test]
fn token_writable_task_routes_should_reach_the_lock_check() {
    let source = include_str!("../routes.rs");
    let mut checked = 0;
    for (method, path, class, writes) in ROUTE_ACCESS {
        if *class != RouteClass::Task || *writes == Writes::No {
            continue;
        }
        let handler = handler_of(source, path, &method.as_str().to_lowercase());
        let body = fn_body(source, &handler);
        let reaches = LOCK_STEPS.iter().any(|step| body.contains(step));
        let delegated = LOCK_DELEGATES
            .iter()
            .any(|delegate| body.contains(&format!("{delegate}(")));
        let exempt = LOCK_EXEMPT.contains(&handler.as_str());
        assert!(
            reaches || delegated || exempt,
            "{method} {path} runs {handler}, which takes no lock check"
        );
        checked += 1;
    }
    assert!(
        checked > MIN_TOKEN_WRITABLE_TASK_ROUTES,
        "checked only {checked} token-writable task routes"
    );
    for delegate in LOCK_DELEGATES {
        assert!(
            LOCK_STEPS
                .iter()
                .any(|step| fn_body(source, delegate).contains(step)),
            "{delegate} takes its task through a lock step"
        );
    }
}

#[test]
fn restage_status_echo_should_be_a_sentence() {
    let source = include_str!("../../.dev/helpers/site_restage.sh");
    assert!(
        !source.contains("echo \"nightly: current"),
        "the restage script still prints the prefixed status echo"
    );
    let last = source
        .lines()
        .rev()
        .find(|line| line.trim_start().starts_with("echo "))
        .expect("the restage script ends with an echo");
    assert!(
        last.trim_end().ends_with(".\""),
        "the last echo line does not end in a period: {last}"
    );
}

/// Returns every (method, path) the router registers, read from its source, the public routes
/// included.
fn registered_routes() -> Vec<(String, String)> {
    let source = include_str!("../routes.rs");
    let start = source.find("pub fn router(").expect("router fn");
    let end = start + source[start..].find(".fallback(").expect("fallback");
    let mut found = Vec::new();
    for call in source[start..end].split(".route(").skip(1) {
        let path = call.split('"').nth(1).expect("route path");
        let handlers = &call[call.find('"').expect("quote") + path.len() + 2..];
        for method in PARSED_METHODS {
            let needle = format!("{method}(");
            let listed = handlers.match_indices(&needle).any(|(at, _)| {
                handlers[..at]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
            });
            if listed {
                found.push((method.to_uppercase(), path.to_string()));
            }
        }
    }
    found
}

#[test]
fn route_access_should_cover_every_route() {
    let routes = registered_routes();
    assert!(
        routes.len() > MIN_REGISTERED_ROUTES,
        "parsed only {} routes",
        routes.len()
    );
    for (method, path) in &routes {
        let listed = ROUTE_ACCESS
            .iter()
            .filter(|(m, pattern, _, _)| m.as_str() == method && pattern == path)
            .count();
        assert_eq!(
            listed, 1,
            "{method} {path} needs exactly one ROUTE_ACCESS entry"
        );
    }
    for (method, pattern, _, _) in ROUTE_ACCESS {
        assert!(
            routes
                .iter()
                .any(|(m, p)| m.as_str() == method.as_str() && p == pattern),
            "ROUTE_ACCESS lists {method} {pattern}, which the router does not register"
        );
    }
    let count = |wanted: RouteClass| {
        ROUTE_ACCESS
            .iter()
            .filter(|(_, _, class, _)| *class == wanted)
            .count()
    };
    println!(
        "ROUTE_ACCESS: Board {}, Task {}, Entity {}, Account {}, AccountSession {}, Admin {}, \
         Instance {}, Public {}",
        count(RouteClass::Board),
        count(RouteClass::Task),
        count(RouteClass::Entity),
        count(RouteClass::Account),
        count(RouteClass::AccountSession),
        count(RouteClass::Admin),
        count(RouteClass::Instance),
        count(RouteClass::Public),
    );
}

/// A request body built from one account's ids.
type BodyOf = Box<dyn Fn(&Ids) -> Value>;

/// Returns the requests whose body or query names an id, each with the body built from the ids
/// it names. Each request's path names only B's rows or none.
fn body_id_cases(b: &Ids) -> Vec<(Method, String, BodyOf)> {
    let b_task_uri = |rest: &str| format!("/api/tasks/{}{rest}", b.task);
    let b_column = b.column.clone();
    let b_move_column = b.column.clone();
    let b_bulk_task = b.task.clone();
    let b_color_task = b.task.clone();
    vec![
        (
            Method::POST,
            "/api/tasks".to_string(),
            Box::new(|ids: &Ids| json!({"column_id": ids.column, "name": "Sneak"})),
        ),
        (
            Method::POST,
            "/api/tasks".to_string(),
            Box::new(
                move |ids: &Ids| json!({"column_id": b_column, "swimlane_id": ids.lane, "name": "Sneak"}),
            ),
        ),
        (
            Method::POST,
            "/api/timer/start".to_string(),
            Box::new(|ids: &Ids| json!({"task_id": ids.task, "mode": "pomodoro"})),
        ),
        (
            Method::POST,
            "/api/timer/retarget".to_string(),
            Box::new(|ids: &Ids| json!({"task_id": ids.task})),
        ),
        (
            Method::POST,
            "/api/time/manual".to_string(),
            Box::new(
                |ids: &Ids| json!({"task_id": ids.task, "date": "2020-01-02", "from": "10:00", "to": "10:30"}),
            ),
        ),
        (
            Method::POST,
            "/api/columns".to_string(),
            Box::new(|ids: &Ids| json!({"board_id": ids.board, "name": "Sneak"})),
        ),
        (
            Method::POST,
            "/api/swimlanes".to_string(),
            Box::new(|ids: &Ids| json!({"board_id": ids.board, "name": "Sneak"})),
        ),
        (
            Method::POST,
            "/api/boards".to_string(),
            Box::new(|ids: &Ids| json!({"name": "Copy", "template_id": ids.template})),
        ),
        (
            Method::POST,
            b_task_uri("/links"),
            Box::new(|ids: &Ids| json!({"kind": "blocked_by", "target_id": ids.task})),
        ),
        (
            Method::POST,
            b_task_uri("/move"),
            Box::new(|ids: &Ids| json!({"column_id": ids.column, "position": 0})),
        ),
        (
            Method::POST,
            b_task_uri("/move"),
            Box::new(
                move |ids: &Ids| json!({"column_id": b_move_column, "swimlane_id": ids.lane, "position": 0}),
            ),
        ),
        (
            Method::POST,
            format!("/api/boards/{}/tasks/bulk", b.board),
            Box::new(
                |ids: &Ids| json!({"task_ids": [ids.task], "action": "move", "column_id": ids.column}),
            ),
        ),
        (
            Method::POST,
            format!("/api/boards/{}/tasks/bulk", b.board),
            Box::new(
                move |ids: &Ids| json!({"task_ids": [b_bulk_task], "action": "move", "column_id": ids.column}),
            ),
        ),
        (
            Method::POST,
            format!("/api/boards/{}/tasks/bulk", b.board),
            Box::new(
                move |ids: &Ids| json!({"task_ids": [b_color_task], "action": "color", "color_id": ids.color}),
            ),
        ),
        (
            Method::POST,
            b_task_uri(&format!("/subtasks/{}/convert", b.subtask)),
            Box::new(|ids: &Ids| json!({"column_id": ids.column, "relation": "related"})),
        ),
        (
            Method::PATCH,
            b_task_uri(""),
            Box::new(
                |ids: &Ids| json!({"due_at": "2030-01-01", "due_target_column_id": ids.column}),
            ),
        ),
        (
            Method::PATCH,
            b_task_uri(""),
            Box::new(|ids: &Ids| json!({"member_ids": [ids.account]})),
        ),
        (
            Method::POST,
            format!("/api/boards/{}/colors/copy-from", b.board),
            Box::new(|ids: &Ids| json!({"source_board_id": ids.board})),
        ),
        (
            Method::PUT,
            format!("/api/time/entries/{}", b.entry),
            Box::new(
                |ids: &Ids| json!({"task_id": ids.task, "date": "2020-01-02", "from": "10:00", "to": "10:30"}),
            ),
        ),
        (
            Method::POST,
            format!("/api/boards/{}/webhooks", b.board),
            Box::new(
                |ids: &Ids| json!({"name": "Sneak", "url": "https://example.com/x", "events": ["taskCreated"], "column_id": ids.column}),
            ),
        ),
        (
            Method::PATCH,
            format!("/api/webhooks/{}", b.webhook),
            Box::new(|ids: &Ids| json!({"column_id": ids.column})),
        ),
        (
            Method::POST,
            format!("/api/boards/{}/inbound-addresses", b.board),
            Box::new(|ids: &Ids| json!({"name": "Sneak", "column_id": ids.column})),
        ),
        (
            Method::PATCH,
            format!("/api/inbound-addresses/{}", b.inbound),
            Box::new(|ids: &Ids| json!({"color_id": ids.color})),
        ),
        (
            Method::POST,
            format!("/api/dashboards/{}/widgets", b.dashboard),
            Box::new(|ids: &Ids| {
                json!({
                    "kind": "board",
                    "name": "Sneak",
                    "rows": 1,
                    "cols": 1,
                    "board_id": ids.board,
                    "column_ids": [ids.column],
                    "swimlane_id": ids.lane,
                })
            }),
        ),
        (
            Method::POST,
            "/api/markdown/preview".to_string(),
            Box::new(|ids: &Ids| json!({"description": "text", "task_id": ids.task})),
        ),
    ]
}

/// A column or swimlane create on a board of another account answers the 404 a missing board
/// answers, whatever the body holds.
#[tokio::test]
async fn board_create_should_look_missing_before_the_body_is_checked() {
    let fx = accounts().await;
    let a = &fx.a_ids;
    let absent = missing();
    for uri in ["/api/columns", "/api/swimlanes"] {
        for name in ["Sneak", "   "] {
            for who in [Who::Token(&fx.b_token), Who::Session(&fx.b_cookie)] {
                for board in [&a.board, &absent.board] {
                    let body = Payload::Json(json!({"board_id": board, "name": name}));
                    let (status, text) = send(&fx.app, who, &Method::POST, uri, Some(&body)).await;
                    assert_eq!(status, StatusCode::NOT_FOUND, "{uri} {name:?}: {text}");
                }
            }
        }
    }
}

type UriOf = Box<dyn Fn(&Ids) -> String>;

fn blank_body(key: &'static str) -> BodyOf {
    Box::new(move |_: &Ids| {
        let mut map = serde_json::Map::new();
        map.insert(key.to_string(), json!("   "));
        Value::Object(map)
    })
}

fn task_uri(rest: &'static str) -> UriOf {
    Box::new(move |ids: &Ids| format!("/api/tasks/{}{rest}", ids.task))
}

fn bad_body_cases() -> Vec<(Method, UriOf, BodyOf)> {
    vec![
        (
            Method::POST,
            Box::new(|_: &Ids| "/api/tasks".to_string()),
            Box::new(|ids: &Ids| json!({"column_id": ids.column, "name": "   "})),
        ),
        (Method::PATCH, task_uri(""), blank_body("name")),
        (
            Method::POST,
            task_uri("/links"),
            Box::new(|ids: &Ids| json!({"kind": "nope", "target_id": ids.task2})),
        ),
        (
            Method::POST,
            task_uri("/claim"),
            Box::new(|_: &Ids| json!({})),
        ),
        (
            Method::POST,
            task_uri("/claim/heartbeat"),
            Box::new(|_: &Ids| json!({})),
        ),
        (
            Method::POST,
            task_uri("/claim/release"),
            Box::new(|_: &Ids| json!({})),
        ),
        (
            Method::POST,
            task_uri("/owner"),
            Box::new(|_: &Ids| json!({"name": "agent", "ttl_seconds": 0})),
        ),
        (
            Method::POST,
            task_uri("/owner/renew"),
            Box::new(|_: &Ids| json!({})),
        ),
        (
            Method::POST,
            task_uri("/owner/release"),
            Box::new(|_: &Ids| json!({})),
        ),
        (Method::POST, task_uri("/subtasks"), blank_body("name")),
        (
            Method::PATCH,
            Box::new(|ids: &Ids| format!("/api/tasks/{}/subtasks/{}", ids.task, ids.subtask)),
            blank_body("name"),
        ),
        (
            Method::POST,
            task_uri("/checklist/0"),
            Box::new(|_: &Ids| json!({"checked": true, "description_hash": "   "})),
        ),
        (Method::POST, task_uri("/comments"), blank_body("body")),
        (
            Method::PATCH,
            Box::new(|ids: &Ids| format!("/api/tasks/{}/comments/{}", ids.task, ids.comment)),
            blank_body("body"),
        ),
        (
            Method::POST,
            task_uri("/attachments"),
            Box::new(|_: &Ids| json!({"name": "   ", "data": "aGk="})),
        ),
        (
            Method::PATCH,
            Box::new(|ids: &Ids| format!("/api/tasks/{}/attachments/{}", ids.task, ids.attachment)),
            blank_body("name"),
        ),
        (
            Method::POST,
            task_uri("/time"),
            Box::new(|_: &Ids| json!({"minutes": 0})),
        ),
        (
            Method::POST,
            Box::new(|_: &Ids| "/api/time/manual".to_string()),
            Box::new(
                |ids: &Ids| json!({"task_id": ids.task, "date": "nope", "from": "10:00", "to": "10:30"}),
            ),
        ),
        (
            Method::PUT,
            Box::new(|ids: &Ids| format!("/api/time/entries/{}", ids.entry)),
            Box::new(
                |ids: &Ids| json!({"task_id": ids.task, "date": "nope", "from": "10:00", "to": "10:30"}),
            ),
        ),
        (
            Method::PATCH,
            Box::new(|ids: &Ids| format!("/api/fields/{}", ids.field)),
            blank_body("label"),
        ),
        (
            Method::POST,
            Box::new(|ids: &Ids| format!("/api/boards/{}/save-as-template", ids.board)),
            blank_body("name"),
        ),
        (
            Method::PATCH,
            Box::new(|ids: &Ids| format!("/api/boards/{}/colors/{}", ids.board, ids.color)),
            blank_body("label"),
        ),
    ]
}

#[tokio::test]
async fn task_create_should_look_missing_for_a_column_of_another_account() {
    let fx = accounts().await;
    let absent = missing();
    for who in [Who::Token(&fx.b_token), Who::Session(&fx.b_cookie)] {
        let foreign = Payload::Json(json!({"column_id": fx.a_ids.column, "name": "Sneak"}));
        let (status, text) = send(&fx.app, who, &Method::POST, "/api/tasks", Some(&foreign)).await;
        let unknown = Payload::Json(json!({"column_id": absent.column, "name": "Sneak"}));
        let (absent_status, absent_text) =
            send(&fx.app, who, &Method::POST, "/api/tasks", Some(&unknown)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{who:?}: {text}");
        assert_eq!(
            (status, without_ids(&text, &[&fx.a_ids])),
            (absent_status, without_ids(&absent_text, &[&absent])),
            "{who:?}: A's column must look missing"
        );
    }
}

#[tokio::test]
async fn raw_upload_should_look_missing_on_a_task_of_another_account() {
    let fx = accounts().await;
    let absent = missing();
    let upload = |ids: &Ids| format!("/api/tasks/{}/attachments?name=%20%20", ids.task);
    let raw = Payload::Raw(b"hi".to_vec());
    for who in [Who::Token(&fx.b_token), Who::Session(&fx.b_cookie)] {
        let (status, text) =
            send(&fx.app, who, &Method::POST, &upload(&fx.a_ids), Some(&raw)).await;
        let (absent_status, absent_text) =
            send(&fx.app, who, &Method::POST, &upload(&absent), Some(&raw)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{who:?}: {text}");
        assert_eq!(
            (status, without_ids(&text, &[&fx.a_ids])),
            (absent_status, without_ids(&absent_text, &[&absent])),
            "{who:?}: A's task must look missing"
        );
        let (status, text) =
            send(&fx.app, who, &Method::POST, &upload(&fx.b_ids), Some(&raw)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{who:?}: {text}");
    }
}

#[tokio::test]
async fn bad_bodies_should_look_missing_on_rows_of_another_account() {
    let fx = accounts().await;
    let absent = missing();
    for (method, uri, body) in &bad_body_cases() {
        let route = uri(&fx.a_ids);
        for who in [Who::Token(&fx.b_token), Who::Session(&fx.b_cookie)] {
            let foreign_body = Payload::Json(body(&fx.a_ids));
            let (status, text) = send(&fx.app, who, method, &route, Some(&foreign_body)).await;
            let absent_body = Payload::Json(body(&absent));
            let (absent_status, absent_text) =
                send(&fx.app, who, method, &uri(&absent), Some(&absent_body)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {route}: {text}");
            assert_eq!(
                (status, without_ids(&text, &[&fx.a_ids])),
                (absent_status, without_ids(&absent_text, &[&absent])),
                "{method} {route} ({who:?}): a bad body must not tell A's id from a missing one"
            );
            let own_route = uri(&fx.b_ids);
            let own_body = Payload::Json(body(&fx.b_ids));
            let (status, text) = send(&fx.app, who, method, &own_route, Some(&own_body)).await;
            assert_eq!(
                status,
                StatusCode::BAD_REQUEST,
                "{method} {own_route} ({who:?}): {text}"
            );
        }
    }
}

/// Ids that arrive in a body or a query go through the same ownership check as path ids: B naming
/// A's row gets exactly the answer a missing id gets, and A's rows stay as they were.
#[tokio::test]
async fn body_ids_should_not_cross_accounts() {
    let fx = accounts().await;
    let a = fx.a_ids.clone();
    let b = fx.b_ids.clone();
    let absent = missing();
    let (status, _) = send(
        &fx.app,
        Who::Token(&fx.b_token),
        &Method::GET,
        "/api/boards",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let snapshot = |db: &Db| {
        let owned = db.account(&fx.a);
        let b_task = db.task(&b.task).expect("read").expect("task");
        (
            serde_json::to_string(&owned.board_tasks(&a.board).expect("tasks")).expect("json"),
            serde_json::to_string(&owned.all_entries().expect("entries")).expect("json"),
            serde_json::to_string(&owned.list_columns(&a.board).expect("columns")).expect("json"),
            serde_json::to_string(&owned.list_swimlanes(&a.board).expect("lanes")).expect("json"),
            serde_json::to_string(&owned.list_colors(&a.board).expect("colors")).expect("json"),
            owned.list_boards().expect("boards").len(),
            (b_task.swimlane_id, b_task.member_ids),
            db.board_tasks(&b.board).expect("tasks").len(),
            serde_json::to_string(&db.dashboard(&b.account, &b.dashboard).expect("dashboard"))
                .expect("json"),
        )
    };
    let before = snapshot(&fx.db);
    for (method, uri, body) in &body_id_cases(&b) {
        let foreign = Payload::Json(body(&a));
        let unknown = Payload::Json(body(&absent));
        for who in [Who::Token(&fx.b_token), Who::Session(&fx.b_cookie)] {
            let (status, text) = send(&fx.app, who, method, uri, Some(&foreign)).await;
            let (absent_status, absent_text) =
                send(&fx.app, who, method, uri, Some(&unknown)).await;
            assert!(
                status.is_client_error(),
                "{method} {uri} ({who:?}): {status} {text}"
            );
            assert_eq!(
                (status, without_ids(&text, &[&a])),
                (absent_status, without_ids(&absent_text, &[&absent])),
                "{method} {uri} ({who:?}): A's id must look missing"
            );
        }
    }
    assert_eq!(snapshot(&fx.db), before, "B's requests changed the rows");
    let own = Payload::Json(json!({"task_id": b.task, "mode": "pomodoro"}));
    let (status, text) = send(
        &fx.app,
        Who::Token(&fx.b_token),
        &Method::POST,
        "/api/timer/start",
        Some(&own),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "B still starts a timer on its own task: {text}"
    );
}

/// Account A's rows on boards outside a token's set, beside rows on boards inside it.
struct Assigned {
    /// The two accounts, whose `a_ids` lie outside the set.
    seeded: Seeded,
    /// A's rows on the two boards the token is assigned.
    granted: Ids,
    /// The raw token, which holds every permission and `bin.empty` too.
    token: String,
}

/// Seeds [`Assigned`].
async fn assigned() -> Assigned {
    let seeded = seeded().await;
    let db = Db::connect(seeded.path.to_str().expect("utf8 path")).expect("connect");
    let mut granted = seed(&db, &seeded.a, "Granted", String::new(), String::new());
    granted.handle = "bob".to_string();
    let (mut record, token) = new_api_token_record(&seeded.a, "Scoped", AuthScope::Admin, None);
    record.permissions.insert(Permission::BinEmpty);
    record.boards = BoardAccess::Only(BTreeSet::from([
        granted.board.clone(),
        granted.board2.clone(),
    ]));
    db.create_api_token(&record).expect("token");
    drop(db);
    Assigned {
        seeded,
        granted,
        token,
    }
}

/// Asserts that `text` is the 403 of a token that holds `permission` but not board `board`.
fn assert_board_denied(status: StatusCode, text: &str, permission: &str, board: &str, what: &str) {
    assert_eq!(status, StatusCode::FORBIDDEN, "{what}: {text}");
    let error: Value = serde_json::from_str(text).expect("json error");
    assert_eq!(error["code"], "permission_denied", "{what}: {text}");
    assert_eq!(error["permission"], permission, "{what}: {text}");
    assert_eq!(error["board_id"], board, "{what}: {text}");
}

/// Every Board, Task and Entity route refuses a token assigned to other boards of the same
/// account with the 403 that names the board and the route's permission, leaves the database
/// file byte-identical, and serves the same token on the boards it holds.
#[tokio::test]
async fn board_matrix_should_refuse_every_owned_route_outside_the_token_set() {
    let assigned = assigned().await;
    let mut covered = 0;
    for (method, path, class, _) in ROUTE_ACCESS {
        if !matches!(
            class,
            RouteClass::Board | RouteClass::Task | RouteClass::Entity
        ) {
            continue;
        }
        let fx = open(&assigned.seeded);
        let who = Who::Token(&assigned.token);
        let refused = uri(*class, path, &fx.a_ids, &fx.a_ids);
        let attack = payload(method, path, &assigned.granted);
        let (status, _) = send(&fx.app, who, &Method::GET, "/api/boards", None).await;
        assert_eq!(status, StatusCode::OK);
        let before = std::fs::read(&fx.path).expect("read db file");
        let (status, text) = send(&fx.app, who, method, &refused, attack.as_ref()).await;
        let what = format!("{method} {path}");
        let account_level = path.starts_with("/api/templates/")
            || path.starts_with("/api/dashboards/")
            || path.starts_with("/d/");
        if account_level {
            assert_eq!(status, StatusCode::NOT_FOUND, "{what}: {text}");
        } else {
            let permission = required_permission(method, path).expect("listed route");
            assert_board_denied(status, &text, permission.name(), &fx.a_ids.board, &what);
        }
        assert!(
            std::fs::read(&fx.path).expect("read db file") == before,
            "{what}: the refused request changed the database"
        );
        let own = uri(*class, path, &assigned.granted, &assigned.granted);
        let (status, text) = send(&fx.app, who, method, &own, attack.as_ref()).await;
        if *method == Method::PUT && *path == "/api/boards/:id/rules" {
            assert_eq!(status, StatusCode::FORBIDDEN, "{what}: {text}");
            assert!(text.contains("session_required"), "{what}: {text}");
        } else if !account_level {
            assert!(
                (status != StatusCode::FORBIDDEN || text.contains("session_required"))
                    && status != StatusCode::NOT_FOUND
                    && !status.is_server_error(),
                "{what} on the token's own board: {status} {text}"
            );
        }
        covered += 1;
    }
    assert!(
        covered > MIN_MATRIX_ROUTES,
        "the matrix covered only {covered} routes"
    );
}

/// A token assigned to a set of boards lists no dashboards and cannot create one, so it never
/// holds a dashboard it cannot see.
#[tokio::test]
async fn a_token_with_a_board_set_should_list_no_dashboards_and_create_none() {
    let assigned = assigned().await;
    let fx = open(&assigned.seeded);
    let who = Who::Token(&assigned.token);
    let held = fx.db.account(&fx.a).list_dashboards().expect("list").len();

    // Create one, which is refused with the 403 of a token that lacks the permission
    let body = Payload::Json(json!({"name": "Sneak"}));
    let (status, text) = send(&fx.app, who, &Method::POST, "/api/dashboards", Some(&body)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
    let error: Value = serde_json::from_str(&text).expect("json error");
    assert_eq!(error["code"], "permission_denied", "{text}");
    assert_eq!(
        error["permission"],
        Permission::BoardsCreate.name(),
        "{text}"
    );

    // List them, which holds none though the account has some
    let (status, text) = send(&fx.app, who, &Method::GET, "/api/dashboards", None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(text, "[]");
    assert!(held > 0, "the account holds a dashboard to hide");
    let now = fx.db.account(&fx.a).list_dashboards().expect("list").len();
    assert_eq!(now, held, "the refused create stored a dashboard");
}

/// A body or query id on a board outside the set gets the 403 that names the board and changes
/// nothing, from every route whose path sits inside the set.
#[tokio::test]
async fn body_ids_should_not_reach_a_board_outside_the_token_set() {
    let assigned = assigned().await;
    let fx = open(&assigned.seeded);
    let a = fx.a_ids.clone();
    let snapshot = |db: &Db| {
        let owned = db.account(&fx.a);
        (
            serde_json::to_string(&owned.board_tasks(&a.board).expect("tasks")).expect("json"),
            serde_json::to_string(&owned.all_entries().expect("entries")).expect("json"),
            serde_json::to_string(&owned.list_columns(&a.board).expect("columns")).expect("json"),
            serde_json::to_string(&owned.list_swimlanes(&a.board).expect("lanes")).expect("json"),
            serde_json::to_string(&owned.list_colors(&a.board).expect("colors")).expect("json"),
            db.board_tasks(&assigned.granted.board)
                .expect("tasks")
                .len(),
        )
    };
    let before = snapshot(&fx.db);
    for (method, uri, body) in &body_id_cases(&assigned.granted) {
        let body = body(&a);
        if body.get("member_ids").is_some() {
            continue;
        }
        let who = Who::Token(&assigned.token);
        let attack = Payload::Json(body.clone());
        let (status, text) = send(&fx.app, who, method, uri, Some(&attack)).await;
        let what = format!("{method} {uri} {body}");
        if body.get("template_id").is_some() {
            assert_eq!(status, StatusCode::NOT_FOUND, "{what}: {text}");
            continue;
        }
        if uri.starts_with("/api/dashboards/") {
            assert_eq!(status, StatusCode::NOT_FOUND, "{what}: {text}");
            assert!(text.contains("dashboard not found"), "{what}: {text}");
            continue;
        }
        let permission = required_permission(method, route_of(uri)).expect("listed route");
        assert_board_denied(status, &text, permission.name(), &a.board, &what);
    }
    assert_eq!(snapshot(&fx.db), before, "the requests changed the rows");
}

/// Returns the route pattern of `uri`, a path [`body_id_cases`] names.
fn route_of(uri: &str) -> &'static str {
    let tail = uri.rsplit('/').next().expect("segment");
    match (uri.split('/').nth(2), tail) {
        (Some("tasks"), "tasks") => "/api/tasks",
        (Some("tasks"), "links") => "/api/tasks/:id/links",
        (Some("tasks"), "move") => "/api/tasks/:id/move",
        (Some("tasks"), "convert") => "/api/tasks/:id/subtasks/:sub_id/convert",
        (Some("tasks"), _) => "/api/tasks/:id",
        (Some("markdown"), _) => "/api/markdown/preview",
        (Some("timer"), "start") => "/api/timer/start",
        (Some("timer"), _) => "/api/timer/retarget",
        (Some("time"), "manual") => "/api/time/manual",
        (Some("time"), _) => "/api/time/entries/:id",
        (Some("columns"), _) => "/api/columns",
        (Some("swimlanes"), _) => "/api/swimlanes",
        (Some("boards"), "copy-from") => "/api/boards/:id/colors/copy-from",
        (Some("boards"), "bulk") => "/api/boards/:id/tasks/bulk",
        (Some("boards"), "webhooks") => "/api/boards/:id/webhooks",
        (Some("boards"), "inbound-addresses") => "/api/boards/:id/inbound-addresses",
        (Some("webhooks"), _) => "/api/webhooks/:id",
        (Some("inbound-addresses"), _) => "/api/inbound-addresses/:id",
        other => panic!("{uri}: no route for {other:?}"),
    }
}

const HIDDEN_QUESTION: &str = "Hidden question text";
const GRANTED_QUESTION: &str = "Granted question text";

/// No list or view a token reads holds a row, a name or a link of a board outside its set, and a
/// list still holds the token's own rows.
#[tokio::test]
async fn lists_should_hold_only_rows_of_the_token_set() {
    let assigned = assigned().await;
    let fx = open(&assigned.seeded);
    let granted = &assigned.granted;
    let neighbour = fx
        .db
        .create_task(&fx.a_ids.column, None, "Hidden neighbour", 1, None)
        .expect("task");
    let owned = fx.db.account(&fx.a);
    seed_link(&owned, &granted.task, &neighbour);
    seed_link(&owned, &neighbour, &granted.task2);
    seed_question(&owned, &fx.a_ids.task, HIDDEN_QUESTION);
    seed_question(&owned, &granted.task, GRANTED_QUESTION);
    let secrets = [
        fx.a_ids.board.as_str(),
        fx.a_ids.board2.as_str(),
        fx.a_ids.column.as_str(),
        fx.a_ids.task.as_str(),
        fx.a_ids.task2.as_str(),
        fx.a_ids.template.as_str(),
        fx.a_ids.entry.as_str(),
        granted.template.as_str(),
        neighbour.as_str(),
        "Hidden neighbour",
        "Alice 2",
        HIDDEN_QUESTION,
    ];
    for uri in [
        "/".to_string(),
        "/api/boards?include_archived=true".to_string(),
        "/api/tasks".to_string(),
        "/api/search?q=-zzqx".to_string(),
        "/api/questions/open".to_string(),
        "/api/templates".to_string(),
        "/api/timer/log".to_string(),
        "/api/timer/today".to_string(),
        "/api/timer/time-spent".to_string(),
        "/api/timer/statistics".to_string(),
        "/boards/new".to_string(),
        "/boards/archived".to_string(),
        "/timer/log".to_string(),
        "/timer/statistics".to_string(),
        format!("/b/{}", granted.board),
        format!("/api/boards/{}/tasks", granted.board),
        format!("/api/tasks/{}", granted.task),
        format!("/api/tasks/{}", granted.task2),
        format!("/api/tasks/{}/links", granted.task),
        format!("/api/tasks/{}/links", granted.task2),
        format!("/api/tasks/{}/card", granted.task),
        format!("/api/tasks/{}/modal", granted.task),
        format!("/b/{}/board-history", granted.board),
        format!("/api/boards/{}/export-data", granted.board),
        format!("/api/tasks/{}/history-view", granted.task),
        format!("/api/tasks/{}/history-export?all=1", granted.task),
        format!("/api/tasks/{}/history", granted.task),
    ] {
        let who = Who::Token(&assigned.token);
        let (status, text) = send(&fx.app, who, &Method::GET, &uri, None).await;
        assert!(
            status.is_success() || status.is_redirection(),
            "{uri}: {status} {text}"
        );
        for secret in &secrets {
            assert!(!text.contains(secret), "{uri} shows {secret}: {text}");
        }
    }
    for (uri, own) in [
        ("/api/boards", &granted.board),
        ("/api/tasks", &granted.task),
        ("/api/questions/open", &granted.task),
    ] {
        let who = Who::Token(&assigned.token);
        let (_, text) = send(&fx.app, who, &Method::GET, uri, None).await;
        assert!(text.contains(own.as_str()), "{uri} lists {own}: {text}");
    }
}

/// Lists show only the caller's own rows.
#[tokio::test]
async fn lists_should_hold_only_own_rows() {
    let seeded = seeded().await;
    lists_should_hold_only_own_rows_of(&open(&seeded), &seeded).await;
}

/// Checks that no list B reads holds a row of A's.
async fn lists_should_hold_only_own_rows_of(fx: &Accounts, seeded: &Seeded) {
    seed_question(&fx.db.account(&fx.a), &fx.a_ids.task, HIDDEN_QUESTION);
    let secrets = [
        fx.a_ids.board.as_str(),
        fx.a_ids.board2.as_str(),
        fx.a_ids.task.as_str(),
        fx.a_ids.template.as_str(),
        fx.a_ids.entry.as_str(),
        fx.a_ids.token.as_str(),
        fx.a_ids.passkey.as_str(),
        fx.a.as_str(),
        HIDDEN_QUESTION,
    ]
    .into_iter()
    .chain(seeded.a_secrets)
    .collect::<Vec<_>>();
    for uri in [
        "/api/boards?include_archived=true",
        "/api/tasks",
        "/api/search?q=-zzqx",
        "/api/questions/open",
        "/api/templates",
        "/api/members",
        "/api/v1/auth/tokens",
        "/api/v1/auth/passkeys",
        "/api/timer/log",
        "/api/timer/today",
        "/api/timer/time-spent",
        "/api/settings",
        "/api/account/archive",
        "/",
        "/boards/new",
        "/boards/archived",
        "/timer/statistics",
    ] {
        let (status, text) =
            send(&fx.app, Who::Session(&fx.b_cookie), &Method::GET, uri, None).await;
        assert!(
            status.is_success() || status.is_redirection(),
            "{uri}: {status} {text}"
        );
        for secret in &secrets {
            assert!(!text.contains(secret), "{uri} shows A's {secret}: {text}");
        }
    }
    for (uri, own) in [
        ("/api/v1/auth/tokens", &fx.b_ids.token),
        ("/api/v1/auth/passkeys", &fx.b_ids.passkey),
    ] {
        let (_, text) = send(&fx.app, Who::Session(&fx.b_cookie), &Method::GET, uri, None).await;
        let listed: Value = serde_json::from_str(&text).expect("json");
        let ids = listed
            .as_array()
            .expect("list")
            .iter()
            .map(|row| row["id"].as_str().expect("id"))
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            [own.as_str()],
            "{uri} lists exactly B's own row: {text}"
        );
    }
    let (_, text) = send(
        &fx.app,
        Who::Session(&fx.b_cookie),
        &Method::GET,
        "/api/boards",
        None,
    )
    .await;
    assert!(
        text.contains(&fx.b_ids.board),
        "B still lists its own board: {text}"
    );
    let (_, text) = send(
        &fx.app,
        Who::Session(&fx.a_cookie),
        &Method::GET,
        "/api/boards",
        None,
    )
    .await;
    assert!(text.contains(&fx.a_ids.board), "A lists its board: {text}");
    assert!(
        !text.contains(&fx.b_ids.board),
        "A does not list B's board: {text}"
    );
}

/// A calendar feed serves its own board's due tasks and nothing of another board.
#[tokio::test]
async fn calendar_feed_should_serve_only_its_board() {
    let fx = accounts().await;
    let owned = fx.db.account(&fx.a);
    for (task, name) in [
        (&fx.a_ids.task, "Feed me"),
        (&fx.a_ids.task2, "Feed me too"),
    ] {
        let proof = owned.task(task).expect("read").expect("task");
        owned
            .apply_task_change(&proof, Actor::SYSTEM, |row| {
                row.name = name.to_string();
                row.due_at = Some("2030-01-01T10:00:00Z".to_string());
                ((), true)
            })
            .expect("due")
            .expect("task");
    }
    let other = fx
        .db
        .create_column(&fx.a_ids.board2, "Other", None)
        .expect("column");
    let hidden = fx
        .db
        .create_task(&other, None, "Other board task", 1, None)
        .expect("task");
    fx.db
        .set_task_due(&hidden, Some("2030-01-01T10:00:00Z"), None)
        .expect("due");
    let link = format!("/api/boards/{}/calendar-feeds", fx.a_ids.board);
    let label = Payload::Json(json!({"label": "Phone"}));
    let (status, text) = send(
        &fx.app,
        Who::Token(&fx.a_token),
        &Method::POST,
        &link,
        Some(&label),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let feed: Value = serde_json::from_str(&text).expect("json");
    let path = feed["path"].as_str().expect("feed path").to_string();

    let (status, ical) = send(&fx.app, Who::Anonymous, &Method::GET, &path, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(ical.contains("SUMMARY:Feed me"), "{ical}");
    assert!(!ical.contains("Other board task"), "{ical}");
    assert!(!ical.contains(&fx.b_ids.task), "{ical}");

    let (status, _) = send(&fx.app, Who::Token(&fx.b_token), &Method::GET, &link, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "B cannot read A's feed link");
}

/// Gives A's two tasks a due date each and A's first task's subtask one.
fn due_dates_of_a(fx: &Accounts) {
    let owned = fx.db.account(&fx.a);
    for (task, due) in [
        (&fx.a_ids.task, "2030-01-10T10:00:00Z"),
        (&fx.a_ids.task2, "2030-03-01T10:00:00Z"),
    ] {
        let proof = owned.task(task).expect("read").expect("task");
        owned
            .apply_task_change(&proof, Actor::SYSTEM, |row| {
                row.due_at = Some(due.to_string());
                if let Some(sub) = row.subtasks.first_mut() {
                    sub.due_at = Some("2030-01-20T10:00:00Z".to_string());
                }
                ((), true)
            })
            .expect("due")
            .expect("task");
    }
}

/// Moves A's second task, which is due 2030-03-01, into a new lane and archives the lane.
async fn archive_lane_of_a_second_task(fx: &Accounts) {
    let lane = fx
        .db
        .create_swimlane(&fx.a_ids.board, "Frozen")
        .expect("lane");
    let owned = fx.db.account(&fx.a);
    let proof = owned.task(&fx.a_ids.task2).expect("read").expect("task");
    owned
        .apply_task_change(&proof, Actor::SYSTEM, |row| {
            row.swimlane_id = Some(lane.clone());
            ((), true)
        })
        .expect("move")
        .expect("task");
    let patch = Payload::Json(json!({"archived": true}));
    let (status, text) = send(
        &fx.app,
        Who::Token(&fx.a_token),
        &Method::PATCH,
        &format!("/api/swimlanes/{lane}"),
        Some(&patch),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
}

/// The calendar export leaves out the due dates of cards in archived lanes.
#[tokio::test]
async fn calendar_export_should_leave_out_cards_in_archived_lanes() {
    let fx = accounts().await;
    due_dates_of_a(&fx);
    archive_lane_of_a_second_task(&fx).await;
    let uri = format!(
        "/api/calendar-export?boards={}&format=csv&type=task",
        fx.a_ids.board
    );
    let (status, text) = send(&fx.app, Who::Token(&fx.a_token), &Method::GET, &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(text.contains("2030-01-10T10:00:00Z"), "{text}");
    assert!(!text.contains("2030-03-01T10:00:00Z"), "{text}");
}

/// The iCal calendar feed leaves out the due dates of cards in archived lanes.
#[tokio::test]
async fn calendar_feed_should_leave_out_cards_in_archived_lanes() {
    let fx = accounts().await;
    name_and_date_the_tasks_of_a(&fx, ["Feed live", "Feed frozen"]);
    archive_lane_of_a_second_task(&fx).await;
    let ical = read_feed_of_a(&fx).await;
    assert!(ical.contains("SUMMARY:Feed live"), "{ical}");
    assert!(!ical.contains("Feed frozen"), "{ical}");
}

/// Gives A's two tasks the names `names` and the due date 2030-01-01.
fn name_and_date_the_tasks_of_a(fx: &Accounts, names: [&str; 2]) {
    let owned = fx.db.account(&fx.a);
    for (task, name) in [&fx.a_ids.task, &fx.a_ids.task2].into_iter().zip(names) {
        let proof = owned.task(task).expect("read").expect("task");
        owned
            .apply_task_change(&proof, Actor::SYSTEM, |row| {
                row.name = name.to_string();
                row.due_at = Some("2030-01-01T10:00:00Z".to_string());
                ((), true)
            })
            .expect("due")
            .expect("task");
    }
}

/// Makes a calendar feed for A's board and returns the iCal text an anonymous caller reads.
async fn read_feed_of_a(fx: &Accounts) -> String {
    let link = format!("/api/boards/{}/calendar-feeds", fx.a_ids.board);
    let label = Payload::Json(json!({"label": "Phone"}));
    let (status, text) = send(
        &fx.app,
        Who::Token(&fx.a_token),
        &Method::POST,
        &link,
        Some(&label),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let feed: Value = serde_json::from_str(&text).expect("json");
    let path = feed["path"].as_str().expect("feed path").to_string();
    let (status, ical) = send(&fx.app, Who::Anonymous, &Method::GET, &path, None).await;
    assert_eq!(status, StatusCode::OK);
    ical
}

/// Makes A's second task an epic.
fn make_second_task_of_a_an_epic(fx: &Accounts) {
    let owned = fx.db.account(&fx.a);
    let proof = owned.task(&fx.a_ids.task2).expect("read").expect("task");
    owned
        .apply_task_change(&proof, Actor::SYSTEM, |row| {
            row.kind = TaskKind::Epic;
            ((), true)
        })
        .expect("epic")
        .expect("task");
}

/// The calendar export leaves out the due date of an epic.
#[tokio::test]
async fn calendar_export_should_leave_out_epics() {
    let fx = accounts().await;
    due_dates_of_a(&fx);
    make_second_task_of_a_an_epic(&fx);
    let uri = format!(
        "/api/calendar-export?boards={}&format=csv&type=task",
        fx.a_ids.board
    );
    let (status, text) = send(&fx.app, Who::Token(&fx.a_token), &Method::GET, &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(text.contains("2030-01-10T10:00:00Z"), "{text}");
    assert!(!text.contains("2030-03-01T10:00:00Z"), "{text}");
}

/// The iCal calendar feed leaves out an epic.
#[tokio::test]
async fn calendar_feed_should_leave_out_epics() {
    let fx = accounts().await;
    name_and_date_the_tasks_of_a(&fx, ["Feed plain", "Feed epic"]);
    make_second_task_of_a_an_epic(&fx);
    let ical = read_feed_of_a(&fx).await;
    assert!(ical.contains("SUMMARY:Feed plain"), "{ical}");
    assert!(!ical.contains("Feed epic"), "{ical}");
}

/// A copied repeat instance reaches the task JSON and leaves the stored task's feed series.
#[tokio::test]
async fn calendar_feed_and_task_should_carry_the_latest_repeat_copy() {
    let fx = accounts().await;
    due_dates_of_a(&fx);
    repeat_weekly_for_a(&fx);
    let owned = fx.db.account(&fx.a);
    let proof = owned.task(&fx.a_ids.task).expect("read").expect("task");
    owned
        .apply_task_change(&proof, Actor::SYSTEM, |row| {
            row.repeat_last_at = Some("2030-01-17T10:00:00Z".to_string());
            ((), true)
        })
        .expect("copy")
        .expect("task");
    let uri = format!("/api/tasks/{}", fx.a_ids.task);
    let (status, text) = send(&fx.app, Who::Token(&fx.a_token), &Method::GET, &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let task: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(task["repeat_last_at"], "2030-01-17T10:00:00Z", "{text}");
    let ical = read_feed_of_a(&fx).await;
    assert!(ical.contains("EXDATE:20300117T100000Z\r\n"), "{ical}");
}

/// The export holds a board's due dates in the range for the chosen due date type, as CSV.
#[tokio::test]
async fn calendar_export_should_write_the_due_dates_in_range_for_the_chosen_type() {
    let fx = accounts().await;
    due_dates_of_a(&fx);
    let export = |query: &str| {
        let uri = format!(
            "/api/calendar-export?boards={}&format=csv&{query}",
            fx.a_ids.board
        );
        let app = fx.app.clone();
        let token = fx.a_token.clone();
        async move { send(&app, Who::Token(&token), &Method::GET, &uri, None).await }
    };
    let (status, all) = export("from=2030-01-01&to=2030-01-31").await;
    assert_eq!(status, StatusCode::OK, "{all}");
    assert!(all.contains("\"Task\",\"Task\""), "{all}");
    assert!(all.contains("2030-01-10T10:00:00Z"), "{all}");
    assert!(all.contains("\"Subtask\",\"Task\""), "{all}");
    assert!(!all.contains("2030-03-01"), "outside the range: {all}");

    let (_, tasks) = export("from=2030-01-01&to=2030-12-31&type=task").await;
    assert!(tasks.contains("2030-03-01T10:00:00Z"), "{tasks}");
    assert!(!tasks.contains("\"Subtask\",\"Task\""), "{tasks}");

    let (_, subtasks) = export("type=subtask").await;
    assert!(subtasks.contains("2030-01-20T10:00:00Z"), "{subtasks}");
    assert!(!subtasks.contains("\"Task\",\"Task\""), "{subtasks}");
    assert!(!subtasks.contains("2030-01-10T10:00:00Z"), "{subtasks}");
}

/// Makes A's first task, which is due 2030-01-10, repeat every week.
fn repeat_weekly_for_a(fx: &Accounts) {
    let owned = fx.db.account(&fx.a);
    let proof = owned.task(&fx.a_ids.task).expect("read").expect("task");
    owned
        .apply_task_change(&proof, Actor::SYSTEM, |row| {
            row.due_repeat = RepeatSchedule::from_legacy("every week");
            ((), true)
        })
        .expect("repeat")
        .expect("task");
}

/// A repeating due date adds a row for each later instance that falls in the range.
#[tokio::test]
async fn calendar_export_should_list_each_instance_of_a_repeating_due_date() {
    let fx = accounts().await;
    due_dates_of_a(&fx);
    repeat_weekly_for_a(&fx);
    let uri = format!(
        "/api/calendar-export?boards={}&format=csv&type=task&from=2030-01-15&to=2030-02-05",
        fx.a_ids.board
    );
    let (status, text) = send(&fx.app, Who::Token(&fx.a_token), &Method::GET, &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let rows: Vec<&str> = text.lines().skip(1).collect();
    assert_eq!(rows.len(), 3, "{text}");
    for (row, due) in rows.iter().zip([
        "2030-01-17T10:00:00Z",
        "2030-01-24T10:00:00Z",
        "2030-01-31T10:00:00Z",
    ]) {
        assert!(row.contains(due), "{row}");
        assert!(row.ends_with("\"every week\""), "{row}");
    }
}

/// An export with no end date stops a repeating due date a year after it.
#[tokio::test]
async fn calendar_export_should_stop_an_open_range_after_a_year() {
    let fx = accounts().await;
    due_dates_of_a(&fx);
    repeat_weekly_for_a(&fx);
    let uri = format!(
        "/api/calendar-export?boards={}&format=csv&type=task",
        fx.a_ids.board
    );
    let (status, text) = send(&fx.app, Who::Token(&fx.a_token), &Method::GET, &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let repeats = text
        .lines()
        .filter(|row| row.ends_with("\"every week\""))
        .count();
    assert_eq!(repeats, 1 + 52, "{text}");
    assert!(text.contains("2031-01-09T10:00:00Z"), "{text}");
    assert!(!text.contains("2031-01-16T10:00:00Z"), "{text}");

    let uri = format!(
        "/api/calendar-export?boards={}&format=csv&type=subtask",
        fx.a_ids.board
    );
    let (_, subtasks) = send(&fx.app, Who::Token(&fx.a_token), &Method::GET, &uri, None).await;
    assert!(!subtasks.contains("every week"), "{subtasks}");
    assert!(!subtasks.contains("2030-01-17"), "{subtasks}");
}

/// The Excel export is a zip workbook that holds the same rows.
#[tokio::test]
async fn calendar_export_should_write_an_excel_workbook() {
    let fx = accounts().await;
    due_dates_of_a(&fx);
    let uri = format!("/api/calendar-export?boards={}", fx.a_ids.board);
    let request = Request::builder()
        .uri(&uri)
        .header("authorization", format!("Bearer {}", fx.a_token))
        .body(Body::empty())
        .expect("request");
    let response = fx.app.clone().oneshot(request).await.expect("oneshot");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["content-type"],
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    );
    assert!(
        response.headers()["content-disposition"]
            .to_str()
            .expect("header")
            .contains("due-dates.xlsx")
    );
    let bytes = to_bytes(response.into_body(), MAX_BODY_BYTES)
        .await
        .expect("body");
    assert_eq!(&bytes[..4], b"PK\x03\x04");
    let text = String::from_utf8_lossy(&bytes);
    for part in [
        "xl/workbook.xml",
        "xl/worksheets/sheet1.xml",
        "2030-01-10T10:00:00Z",
    ] {
        assert!(text.contains(part), "{part}");
    }
}

/// Another account's board, alone or beside one's own, looks as missing as an absent one in an
/// export, and a bad query is refused.
#[tokio::test]
async fn calendar_export_should_look_missing_for_another_accounts_board() {
    let fx = accounts().await;
    due_dates_of_a(&fx);
    let absent = missing();
    let get = |query: String, who| {
        let app = fx.app.clone();
        async move {
            send(
                &app,
                who,
                &Method::GET,
                &format!("/api/calendar-export?{query}"),
                None,
            )
            .await
        }
    };
    for who in [Who::Token(&fx.b_token), Who::Session(&fx.b_cookie)] {
        let (foreign, foreign_text) = get(format!("boards={}", fx.a_ids.board), who).await;
        let (gone, gone_text) = get(format!("boards={}", absent.board), who).await;
        assert_eq!(foreign, StatusCode::NOT_FOUND, "{foreign_text}");
        assert_eq!(
            (foreign, without_ids(&foreign_text, &[&fx.a_ids])),
            (gone, without_ids(&gone_text, &[&absent]))
        );
        let (mixed, mixed_text) = get(
            format!("boards={},{}&format=csv", fx.b_ids.board, fx.a_ids.board),
            who,
        )
        .await;
        assert_eq!(mixed, StatusCode::NOT_FOUND, "{mixed_text}");
        assert!(!mixed_text.contains("2030"), "{mixed_text}");
    }
    let (own, _) = get(
        format!("boards={}&format=csv", fx.b_ids.board),
        Who::Token(&fx.b_token),
    )
    .await;
    assert_eq!(own, StatusCode::OK);
    for query in [
        "boards=".to_string(),
        format!("boards={}&format=pdf", fx.a_ids.board),
        format!("boards={}&type=weekly", fx.a_ids.board),
        format!("boards={}&from=2030-13-40", fx.a_ids.board),
        format!("boards={}&from=2030-02-01&to=2030-01-01", fx.a_ids.board),
    ] {
        let (status, text) = get(query.clone(), Who::Token(&fx.a_token)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {text}");
    }
}

#[tokio::test]
async fn calendar_export_should_refuse_a_board_outside_the_token_set() {
    let assigned = assigned().await;
    let fx = open(&assigned.seeded);
    let who = Who::Token(&assigned.token);
    let outside = fx.a_ids.board.clone();
    for query in [
        format!("boards={outside}"),
        format!("boards={},{outside}", assigned.granted.board),
    ] {
        let uri = format!("/api/calendar-export?format=csv&{query}");
        let (status, text) = send(&fx.app, who, &Method::GET, &uri, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{query}: {text}");
        let error: Value = serde_json::from_str(&text).expect("json error");
        assert_eq!(error["code"], "permission_denied", "{query}: {text}");
        assert_eq!(error["board_id"], outside, "{query}: {text}");
    }
    let uri = format!(
        "/api/calendar-export?format=csv&boards={},{}",
        assigned.granted.board, assigned.granted.board2
    );
    let (status, text) = send(&fx.app, who, &Method::GET, &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
}

#[tokio::test]
async fn calendar_export_should_refuse_a_bad_query_with_what_to_change() {
    let fx = accounts().await;
    let board = &fx.a_ids.board;
    let many = (0..=20)
        .map(|n| format!("board-{n}"))
        .collect::<Vec<_>>()
        .join(",");
    let cases = [
        (format!("boards={board}&format=pdf"), "format must be"),
        (format!("boards={board}&type=weekly"), "type must be"),
        (format!("boards={board}&from=2030-13-40"), "from must be"),
        (format!("boards={board}&to=soon"), "to must be"),
        (
            format!("boards={board}&from=2030-02-01&to=2030-01-01"),
            "to must not be before from",
        ),
        ("boards=".to_string(), "name 1 to 20 boards"),
        ("boards=%20,,".to_string(), "name 1 to 20 boards"),
        (format!("boards={many}"), "name 1 to 20 boards"),
    ];
    for (query, message) in cases {
        let uri = format!("/api/calendar-export?{query}");
        let (status, text) = send(&fx.app, Who::Token(&fx.a_token), &Method::GET, &uri, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {text}");
        assert!(text.contains(message), "{query}: {text}");
    }
}

/// Approving a device request mints the device's token for the account that approved it.
#[tokio::test]
async fn device_approval_should_mint_token_for_approver() {
    let fx = accounts().await;
    let start = Payload::Json(json!({"client_name": "cli", "scopes": ["read"]}));
    let (status, text) = send(
        &fx.app,
        Who::Anonymous,
        &Method::POST,
        "/api/v1/auth/device",
        Some(&start),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let codes: Value = serde_json::from_str(&text).expect("json");
    let user_code = codes["user_code"].as_str().expect("user code").to_string();
    let device_code = codes["device_code"]
        .as_str()
        .expect("device code")
        .to_string();

    let approve = Payload::Form(format!("user_code={user_code}&expires_in_hours=24"));
    let (status, text) = send(
        &fx.app,
        Who::Session(&fx.b_cookie),
        &Method::POST,
        "/device/approve",
        Some(&approve),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");

    let poll = Payload::Json(json!({"device_code": device_code}));
    let (status, text) = send(
        &fx.app,
        Who::Anonymous,
        &Method::POST,
        "/api/v1/auth/device/token",
        Some(&poll),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let minted: Value = serde_json::from_str(&text).expect("json");
    let token = minted["token"].as_str().expect("token").to_string();

    let (_, text) = send(
        &fx.app,
        Who::Token(&token),
        &Method::GET,
        "/api/v1/auth/whoami",
        None,
    )
    .await;
    let whoami: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(whoami["handle"], "bob", "{text}");
    let held = fx
        .db
        .list_api_tokens()
        .expect("tokens")
        .into_iter()
        .filter(|record| record.name == "cli")
        .map(|record| record.account_id)
        .collect::<Vec<_>>();
    assert_eq!(held, [fx.b.as_str()]);
    let (_, text) = send(
        &fx.app,
        Who::Token(&token),
        &Method::GET,
        "/api/boards",
        None,
    )
    .await;
    assert!(text.contains(&fx.b_ids.board), "{text}");
    assert!(!text.contains(&fx.a_ids.board), "{text}");
}

/// A task request naming the caller's own swimlane from another board gets the answer an unknown
/// swimlane gets.
#[tokio::test]
async fn swimlane_from_another_board_should_look_unknown() {
    let fx = accounts().await;
    let b = &fx.b_ids;
    let other_lane = fx.db.create_swimlane(&b.board2, "Elsewhere").expect("lane");
    let task_uri = format!("/api/tasks/{}/move", b.task);
    for (method, uri, lane_body) in [
        (
            Method::POST,
            "/api/tasks",
            json!({"column_id": b.column, "swimlane_id": other_lane, "name": "Stray"}),
        ),
        (
            Method::POST,
            task_uri.as_str(),
            json!({"column_id": b.column, "swimlane_id": other_lane, "position": 0}),
        ),
    ] {
        let (status, text) = send(
            &fx.app,
            Who::Token(&fx.b_token),
            &method,
            uri,
            Some(&Payload::Json(lane_body)),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {uri}: {text}");
        assert!(text.contains("unknown swimlane"), "{method} {uri}: {text}");
    }
}

/// Once the first account exists, a token minted before it and the bootstrap token both act as
/// that account, and nothing writes ownerless rows any more.
#[tokio::test]
async fn ownerless_credentials_should_act_as_the_owner_after_setup() {
    const BOOTSTRAP: &str = "pomb_access_bootstrap_token_for_tests";
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("setup.redb");
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    let (record, early) =
        new_api_token_record(&AccountId::ownerless(), "early", AuthScope::Admin, None);
    db.create_api_token(&record).expect("token");
    let state = AppState::new(db.clone(), BootstrapToken::new(BOOTSTRAP), passkey_mode())
        .with_disk(held_disk(&db))
        .with_limits(unthrottled_limits());
    let app = router(state);
    let (status, text) = send(&app, Who::Token(&early), &Method::GET, "/api/boards", None).await;
    assert_eq!(status, StatusCode::OK, "before setup: {text}");

    let owner = db.ensure_owner("owner").expect("owner").account_id();
    let (status, text) = send(
        &app,
        Who::Token(&early),
        &Method::GET,
        "/api/v1/auth/whoami",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "after setup: {text}");
    let whoami: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(whoami["handle"], "owner", "{text}");
    let held = db.list_api_tokens().expect("tokens");
    assert_eq!(held[0].account_id, owner.as_str());

    let create = Payload::Json(json!({"name": "Bootstrapped"}));
    let (status, text) = send(
        &app,
        Who::Token(BOOTSTRAP),
        &Method::POST,
        "/api/boards",
        Some(&create),
    )
    .await;
    assert!(
        status.is_success(),
        "bootstrap after setup: {status} {text}"
    );
    let created: Value = serde_json::from_str(&text).expect("json");
    let board = db
        .board(created["id"].as_str().expect("board id"))
        .expect("read")
        .expect("board");
    assert_eq!(board.owner_id, owner.as_str());
    assert!(
        db.owner_boards(&AccountId::ownerless())
            .expect("boards")
            .is_empty()
    );
}

/// An account lists and marks only its own notifications, and a token sees only its own account's.
#[tokio::test]
async fn notifications_should_belong_to_their_account() {
    let fx = accounts().await;
    let board = fx
        .db
        .board(&fx.a_ids.board)
        .expect("read")
        .expect("A's board");
    let actor = Actor {
        name: "api-token",
        token_name: Some("ci"),
        kind: ActorKind::ApiToken,
        parent_token: None,
        role_id: None,
        role_name: None,
        label: None,
    };
    fx.db
        .notify(Change::BoardDeleted(&board), actor)
        .expect("notify");
    let get = Method::GET;
    let post = Method::POST;
    let list = "/api/notifications";
    let all = "/api/notifications/read";

    let (status, text) = send(&fx.app, Who::Session(&fx.a_cookie), &get, list, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let mine: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(mine["unread"], 1, "{text}");
    let id = mine["items"][0]["id"].as_u64().expect("id");

    let (status, text) = send(&fx.app, Who::Session(&fx.b_cookie), &get, list, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let theirs: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(theirs["items"], json!([]), "{text}");
    assert_eq!(theirs["unread"], 0, "{text}");

    let one = format!("/api/notifications/{id}/read");
    let (status, _) = send(&fx.app, Who::Session(&fx.b_cookie), &post, &one, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = send(&fx.app, Who::Session(&fx.b_cookie), &post, all, None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, text) = send(&fx.app, Who::Session(&fx.a_cookie), &get, list, None).await;
    let still: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(still["unread"], 1, "B's calls changed A's notification");

    for (token, count) in [(&fx.a_token, 1), (&fx.b_token, 0)] {
        let (status, text) = send(&fx.app, Who::Token(token), &get, list, None).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let seen: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(
            seen["items"].as_array().map(Vec::len),
            Some(count),
            "{text}"
        );
    }

    let (status, text) = send(&fx.app, Who::Session(&fx.a_cookie), &post, &one, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let marked: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(marked["unread"], 0, "{text}");
}

/// An account dismisses only its own notifications, and a token sees only its own account's.
#[tokio::test]
async fn dismissing_notifications_should_belong_to_their_account() {
    let fx = accounts().await;
    let board = fx
        .db
        .board(&fx.a_ids.board)
        .expect("read")
        .expect("A's board");
    let actor = Actor {
        name: "api-token",
        token_name: Some("ci"),
        kind: ActorKind::ApiToken,
        parent_token: None,
        role_id: None,
        role_name: None,
        label: None,
    };
    for _ in 0..2 {
        fx.db
            .notify(Change::BoardDeleted(&board), actor)
            .expect("notify");
    }
    let get = Method::GET;
    let delete = Method::DELETE;
    let list = "/api/notifications";
    let (_, text) = send(&fx.app, Who::Session(&fx.a_cookie), &get, list, None).await;
    let mine: Value = serde_json::from_str(&text).expect("json");
    let id = mine["items"][0]["id"].as_u64().expect("id");
    let one = format!("{list}/{id}");

    let (status, _) = send(&fx.app, Who::Session(&fx.b_cookie), &delete, &one, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = send(&fx.app, Who::Session(&fx.b_cookie), &delete, list, None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, text) = send(&fx.app, Who::Session(&fx.a_cookie), &get, list, None).await;
    let still: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(
        still["items"].as_array().map(Vec::len),
        Some(2),
        "B's calls removed A's notifications"
    );

    for (uri, label, want) in [
        (one.as_str(), "one", StatusCode::NOT_FOUND),
        (list, "all", StatusCode::OK),
    ] {
        let (status, text) = send(&fx.app, Who::Token(&fx.b_token), &delete, uri, None).await;
        assert_eq!(status, want, "{label}: {text}");
    }
    let (_, text) = send(&fx.app, Who::Token(&fx.a_token), &get, list, None).await;
    let kept: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(kept["items"].as_array().map(Vec::len), Some(2), "{text}");

    let (status, text) = send(&fx.app, Who::Session(&fx.a_cookie), &delete, &one, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let removed: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(removed["unread"], 1, "{text}");
    let (status, _) = send(&fx.app, Who::Session(&fx.a_cookie), &delete, &one, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, text) = send(&fx.app, Who::Session(&fx.a_cookie), &delete, list, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let (_, text) = send(&fx.app, Who::Session(&fx.a_cookie), &get, list, None).await;
    let empty: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(empty["items"], json!([]), "{text}");
}

/// The four backup routes answer the admin's token and refuse a member's session and token, a lead
/// token and a token without `settings.write`, each with `permission_denied`.
#[tokio::test]
async fn backup_routes_should_open_to_the_admin_token_and_refuse_every_other_credential() {
    let seeded = registered().await;
    let fx = open(&seeded);
    let mint = |scope: AuthScope| {
        let name = unique_token_name(&fx.db, &seeded.b, "backup-agent");
        let (record, raw) = new_api_token_record(&seeded.b, &name, scope, None);
        fx.db.create_api_token(&record).expect("token");
        raw
    };
    let lead = mint(AuthScope::Provision);
    let work = mint(AuthScope::Work);
    let settings = Payload::Json(json!({"enabled": true, "interval_hours": 24, "keep": 7}));
    let routes = [
        (Method::GET, "/api/v1/backups", None),
        (Method::POST, "/api/v1/backups", None),
        (Method::PUT, "/api/v1/backups/settings", Some(&settings)),
        (Method::DELETE, "/api/v1/backups/unnamed-files", None),
    ];
    for (method, uri, payload) in routes {
        for (who, credential) in [
            ("member token", Who::Token(&fx.a_token)),
            ("member session", Who::Session(&fx.a_cookie)),
            ("lead token", Who::Token(&lead)),
            ("work token", Who::Token(&work)),
        ] {
            let (status, text) = send(&fx.app, credential, &method, uri, payload).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri} as {who}");
            assert!(
                text.contains("permission_denied"),
                "{method} {uri} as {who}: {text}"
            );
        }
        let (status, text) = send(&fx.app, Who::Token(&fx.b_token), &method, uri, payload).await;
        assert_eq!(status, StatusCode::OK, "{method} {uri}: {text}");
    }
}

/// An export template needs a name of 1 to 60 characters and choices holding columns, filters and
/// fields within 4 KiB, a board holds at most 20, and a list shows only the caller's own.
#[tokio::test]
async fn export_template_routes_should_validate_and_cap() {
    let fx = accounts().await;
    let uri = format!("/api/boards/{}/export-templates", fx.a_ids.board);
    let session = Who::Session(&fx.a_cookie);
    let choices = json!({"columns": ["todo"], "filters": {}, "fields": ["name"]});
    let long_name = "x".repeat(61);
    let big = "y".repeat(4 * 1024);

    // Refuse a bad name, bad choices and a missing field
    let bad = [
        json!({"name": "   ", "choices": choices}),
        json!({"name": long_name, "choices": choices}),
        json!({"name": "A", "choices": {"columns": [], "filters": {}}}),
        json!({"name": "A", "choices": {"columns": [], "fields": []}}),
        json!({"name": "A", "choices": {"filters": {}, "fields": []}}),
        json!({"name": "A", "choices": ["columns", "filters", "fields"]}),
        json!({"name": "A", "choices": {"columns": [big], "filters": {}, "fields": []}}),
        json!({"name": "A"}),
    ];
    for body in bad {
        let attack = Payload::Json(body.clone());
        let (status, text) = send(&fx.app, session, &Method::POST, &uri, Some(&attack)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {text}");
    }

    // List what the caller saved, starting with the seeded template
    let own = |text: &str| -> Vec<String> {
        let listed: Value = serde_json::from_str(text).expect("json");
        listed["templates"]
            .as_array()
            .expect("list")
            .iter()
            .map(|row| row["id"].as_str().expect("id").to_string())
            .collect()
    };
    let (status, text) = send(&fx.app, session, &Method::GET, &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(own(&text), vec![fx.a_ids.export_template.clone()]);

    // Save a template, trimming its name
    let made = Payload::Json(json!({"name": "  Weekly  ", "choices": choices}));
    let (status, text) = send(&fx.app, session, &Method::POST, &uri, Some(&made)).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let saved: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(saved["name"], "Weekly");
    assert_eq!(saved["choices"], choices);
    let one = format!("{uri}/{}", saved["id"].as_str().expect("id"));

    // Change the name, then the choices, and refuse bad changes
    let renamed = Payload::Json(json!({"name": "Monthly"}));
    let (status, text) = send(&fx.app, session, &Method::PATCH, &one, Some(&renamed)).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let edited: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(edited["name"], "Monthly");
    assert_eq!(edited["choices"], choices);
    let wider = json!({"columns": ["todo", "done"], "filters": {"a": "b"}, "fields": []});
    let swapped = Payload::Json(json!({"choices": wider}));
    let (status, text) = send(&fx.app, session, &Method::PATCH, &one, Some(&swapped)).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let edited: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(edited["name"], "Monthly");
    assert_eq!(edited["choices"], wider);
    let exact = Payload::Json(json!({"name": "x".repeat(60)}));
    let (status, text) = send(&fx.app, session, &Method::PATCH, &one, Some(&exact)).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    for body in [
        json!({"name": ""}),
        json!({"choices": {"columns": [], "filters": {}}}),
    ] {
        let attack = Payload::Json(body.clone());
        let (status, text) = send(&fx.app, session, &Method::PATCH, &one, Some(&attack)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {text}");
    }

    // Show another member of the board only their own template, and let nobody change another's
    fx.db
        .set_board_member(&fx.a_ids.board, &fx.b_ids.handle, BoardRole::Viewer)
        .expect("join");
    let foreign = ExportTemplate {
        id: uuid::Uuid::new_v4().to_string(),
        owner_id: fx.b.as_str().to_string(),
        name: "Theirs".to_string(),
        choices: choices.to_string(),
    };
    let theirs = foreign.id.clone();
    fx.db
        .add_export_template(&fx.a_ids.board, foreign)
        .expect("add");
    let (_, text) = send(&fx.app, session, &Method::GET, &uri, None).await;
    assert!(!own(&text).contains(&theirs), "{text}");
    let (_, text) = send(
        &fx.app,
        Who::Session(&fx.b_cookie),
        &Method::GET,
        &uri,
        None,
    )
    .await;
    assert_eq!(own(&text), vec![theirs.clone()]);
    let taken = format!("{uri}/{theirs}");
    let (status, text) = send(&fx.app, session, &Method::PATCH, &taken, Some(&renamed)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{text}");
    let (status, text) = send(&fx.app, session, &Method::DELETE, &taken, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{text}");
    let (_, text) = send(
        &fx.app,
        Who::Session(&fx.b_cookie),
        &Method::GET,
        &uri,
        None,
    )
    .await;
    assert_eq!(own(&text), vec![theirs]);

    // Refuse a template past the cap, which the other member's template counts toward
    let (_, text) = send(&fx.app, session, &Method::GET, &uri, None).await;
    let mut held = own(&text).len() + 1;
    assert_eq!(held, 3);
    while held < MAX_EXPORT_TEMPLATES {
        let (status, text) = send(&fx.app, session, &Method::POST, &uri, Some(&made)).await;
        assert_eq!(status, StatusCode::OK, "template {held}: {text}");
        held += 1;
    }
    let (status, text) = send(&fx.app, session, &Method::POST, &uri, Some(&made)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    assert!(text.contains("at most 20"), "{text}");

    // Keep the other account's board out of the list
    let b_uri = format!("/api/boards/{}/export-templates", fx.b_ids.board);
    let (_, text) = send(
        &fx.app,
        Who::Session(&fx.b_cookie),
        &Method::GET,
        &b_uri,
        None,
    )
    .await;
    assert_eq!(own(&text), vec![fx.b_ids.export_template.clone()]);

    // Delete a template and free its place under the cap
    let (status, _) = send(&fx.app, session, &Method::DELETE, &one, None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send(&fx.app, session, &Method::DELETE, &one, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, text) = send(&fx.app, session, &Method::POST, &uri, Some(&made)).await;
    assert_eq!(status, StatusCode::OK, "{text}");
}
