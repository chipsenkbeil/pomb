use std::collections::{BTreeSet, HashSet};

use axum::http::{Method, StatusCode};
use serde_json::Value;
use utoipa::OpenApi;

use super::docs::{one_line, operations as all_operations, render_api_reference};
use super::slot::{QUEUE_WAIT_SECS, SEND_SECS};
use super::test_support::{call, held_disk};
use super::{ApiDoc, DEFAULT_WAIT_SECS, MAX_EVENTS_PER_REPLY, MAX_WAIT_SECS, router};
use crate::archive::MAX_ARCHIVE_BYTES;
use crate::db::support::with_disk;
use crate::db::{Db, MAX_API_TOKENS_PER_ACCOUNT, MAX_EVENTS_PER_BOARD};
use crate::models::{AuthScope, InstanceSettings, RateLimits};
use crate::permissions::{Permission, Preset};
use crate::{AppState, auth};

const METHODS: [&str; 5] = ["get", "post", "put", "patch", "delete"];

fn spec() -> Value {
    serde_json::to_value(ApiDoc::openapi()).expect("openapi json")
}

fn operations(spec: &Value) -> Vec<(String, &Value)> {
    let paths = spec["paths"].as_object().expect("paths");
    let mut found = Vec::new();
    for (path, item) in paths {
        for method in METHODS {
            if let Some(operation) = item.get(method) {
                found.push((format!("{} {path}", method.to_uppercase()), operation));
            }
        }
    }
    found
}

fn string_leaves<'a>(value: &'a Value, path: &str, out: &mut Vec<(String, &'a str)>) {
    match value {
        Value::String(text) => out.push((path.to_string(), text)),
        Value::Object(map) => {
            for (key, child) in map {
                string_leaves(child, &format!("{path}/{key}"), out);
            }
        }
        Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                string_leaves(child, &format!("{path}/{index}"), out);
            }
        }
        _ => {}
    }
}

/// Pairs each `#[utoipa::path]` handler name with the `operation_id` its attribute sets.
fn annotated_handlers(source: &str) -> Vec<(String, Option<String>)> {
    let mut found = Vec::new();
    let mut open: Option<Option<String>> = None;
    for line in source.lines().map(str::trim_start) {
        if line.starts_with("#[utoipa::path(") {
            open = Some(None);
        } else if let Some(id) = &mut open {
            if let Some(rest) = line.strip_prefix("operation_id = \"") {
                *id = rest.split('"').next().map(str::to_string);
            } else if let Some(handler) = line
                .strip_prefix("pub(crate) async fn ")
                .or_else(|| line.strip_prefix("async fn "))
            {
                let name = handler.split('(').next().unwrap_or_default();
                found.push((name.to_string(), id.take()));
                open = None;
            }
        }
    }
    found
}

fn is_bearer_secured(spec: &Value, operation: &Value) -> bool {
    let security = operation.get("security").unwrap_or(&spec["security"]);
    security
        .as_array()
        .is_some_and(|requirements| requirements.iter().any(|r| r.get("bearerAuth").is_some()))
}

#[test]
fn openapi_should_list_the_account_archive_path() {
    let spec = spec();
    let operation = &spec["paths"]["/api/account/archive"]["get"];
    assert_eq!(operation["operationId"], "get_account_archive");
    assert!(operation["responses"]["200"]["content"]["application/json"].is_object());
    assert!(operation["responses"]["401"].is_object());
}

#[test]
fn spec_should_give_every_operation_a_unique_snake_case_operation_id() {
    let spec = spec();
    let mut seen = HashSet::new();
    for (name, operation) in operations(&spec) {
        let id = operation["operationId"].as_str().unwrap_or_default();
        let snake = id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        assert!(!id.is_empty() && snake, "{name}: operationId {id:?}");
        assert!(seen.insert(id.to_string()), "{name}: duplicate {id}");
    }
}

#[test]
fn spec_should_expose_exactly_the_operation_ids_the_annotations_set() {
    let spec = spec();
    let spec_ids: HashSet<_> = operations(&spec)
        .into_iter()
        .map(|(_, operation)| operation["operationId"].as_str().expect("operationId"))
        .collect();

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    sources(&root.join("src"), &mut files);
    let annotations: Vec<_> = files
        .iter()
        .flat_map(|(_, text)| annotated_handlers(text))
        .collect();
    let missing: Vec<_> = annotations
        .iter()
        .filter(|(_, id)| id.is_none())
        .map(|(handler, _)| handler.as_str())
        .collect();
    assert!(missing.is_empty(), "no explicit operation_id: {missing:?}");

    let explicit: HashSet<_> = annotations
        .iter()
        .filter_map(|(_, id)| id.as_deref())
        .collect();
    assert_eq!(
        annotations.len(),
        spec_ids.len(),
        "one operation per annotation"
    );
    assert_eq!(explicit, spec_ids);
}

#[test]
fn spec_should_mark_board_id_required_on_column_and_swimlane_creates() {
    let spec = spec();
    for schema in ["CreateColumnInput", "CreateSwimlaneInput"] {
        let required = spec["components"]["schemas"][schema]["required"]
            .as_array()
            .unwrap_or_else(|| panic!("{schema} has no required list"));
        assert!(
            required.iter().any(|name| name == "board_id"),
            "{schema} does not require board_id"
        );
    }
}

fn property_names(spec: &Value, schema: &Value, names: &mut BTreeSet<String>) {
    if let Some(properties) = schema["properties"].as_object() {
        names.extend(properties.keys().cloned());
    }
    if let Some(reference) = schema["$ref"].as_str() {
        let name = reference.rsplit('/').next().expect("ref name");
        property_names(spec, &spec["components"]["schemas"][name], names);
    }
    for part in schema["allOf"].as_array().into_iter().flatten() {
        property_names(spec, part, names);
    }
}

#[test]
fn spec_should_keep_the_role_keys_on_every_stamped_schema() {
    let spec = spec();
    for schema in ["TaskComment", "TaskAttachment", "TaskEvent"] {
        let mut names = BTreeSet::new();
        property_names(&spec, &spec["components"]["schemas"][schema], &mut names);
        for key in ["id", "role_id", "role_name", "label", "token_name"] {
            assert!(names.contains(key), "{schema} lacks {key}: {names:?}");
        }
        assert!(!names.contains("stamp"), "{schema} lists stamp");
    }
}

#[test]
fn spec_should_not_return_html_from_any_operation() {
    let spec = spec();
    for (name, operation) in operations(&spec) {
        let responses = operation["responses"].as_object().expect("responses");
        for (status, response) in responses {
            let content = response.get("content").and_then(Value::as_object);
            let html = content.is_some_and(|types| types.keys().any(|t| t.contains("html")));
            assert!(!html, "{name} {status} returns HTML");
        }
    }
}

#[test]
fn spec_should_not_mention_tracker_ids() {
    let spec = spec();
    let mut texts = Vec::new();
    string_leaves(&spec, "", &mut texts);
    let hits: Vec<_> = texts
        .iter()
        .filter(|(_, text)| text.contains("KF-"))
        .map(|(path, text)| format!("{path}: {text}"))
        .collect();
    assert!(hits.is_empty(), "{}", hits.join("\n"));
}

#[test]
fn spec_should_declare_401_on_every_bearer_secured_operation() {
    let spec = spec();
    for (name, operation) in operations(&spec) {
        if is_bearer_secured(&spec, operation) {
            assert!(
                operation["responses"].get("401").is_some(),
                "{name} is Bearer-secured but declares no 401"
            );
        }
    }
}

#[test]
fn spec_should_pin_cookie_only_operations_to_cookie_auth_and_no_bearer_permission() {
    let spec = spec();
    let reference = render_api_reference(&spec);
    let mut cookie_only = Vec::new();
    let mut public = Vec::new();
    for (name, operation) in operations(&spec) {
        let id = operation["operationId"].as_str().unwrap_or_default();
        let requirements = operation["security"].as_array().expect("security");
        let uses_cookie = requirements.iter().any(|r| r.get("cookieAuth").is_some());
        if uses_cookie {
            assert_eq!(requirements.len(), 1, "{name}");
            assert!(
                !is_bearer_secured(&spec, operation),
                "{name} has a permission"
            );
            cookie_only.push(id);
        }
        if requirements
            .iter()
            .all(|r| r.as_object().is_some_and(|o| o.is_empty()))
        {
            public.push(id);
        }
    }
    cookie_only.sort_unstable();
    assert_eq!(
        cookie_only,
        vec![
            "delete_account",
            "delete_member_account",
            "end_session",
            "finish_reauth",
            "get_api_token",
            "get_webhook_secret",
            "inspect_api_token",
            "list_api_tokens",
            "list_passkeys",
            "list_sessions",
            "regenerate_recovery_code",
            "register_passkey",
            "remove_passkey",
            "revoke_api_token",
            "revoke_children_of_token",
            "revoke_invite",
            "settle_proposal",
            "sign_out_other_sessions",
            "start_passkey_registration",
            "start_reauth",
            "suspend_account",
            "test_webhook_dns",
            "test_webhook_request",
            "unsuspend_account",
            "update_admin_settings",
            "update_api_token",
        ]
    );
    public.sort_unstable();
    assert_eq!(
        public,
        vec![
            "finish_recovery",
            "finish_registration",
            "finish_setup",
            "finish_sign_in",
            "get_api_reference",
            "get_calendar_feed",
            "get_llms_txt",
            "get_openapi_spec",
            "get_skill",
            "get_version",
            "poll_device_token",
            "receive_inbound_mail",
            "start_device_auth",
            "start_recovery",
            "start_registration",
            "start_setup",
            "start_sign_in",
        ]
    );
    let scheme = &spec["components"]["securitySchemes"]["cookieAuth"];
    assert_eq!(scheme["type"], "apiKey");
    assert_eq!(scheme["in"], "cookie");
    assert_eq!(scheme["name"], "session");
    assert_eq!(
        reference.matches("Auth: the browser session only.").count(),
        26
    );
}

#[test]
fn spec_should_mark_the_calendar_feed_public() {
    let spec = spec();
    let feed = &spec["paths"]["/api/calendar-feed/{token}"]["get"];
    let security = feed["security"].as_array().expect("explicit security");
    assert!(
        security
            .iter()
            .all(|r| r.as_object().is_some_and(|o| o.is_empty()))
    );
    assert!(!is_bearer_secured(&spec, feed));
}

#[test]
fn spec_should_report_the_crate_version_and_a_license() {
    let spec = spec();
    assert_eq!(spec["info"]["version"], env!("CARGO_PKG_VERSION"));
    let license = spec["info"]["license"]["name"].as_str().unwrap_or_default();
    assert!(!license.is_empty(), "info.license.name is set");
}

#[test]
fn spec_should_declare_every_tag_it_uses() {
    let spec = spec();
    let declared: HashSet<_> = spec["tags"]
        .as_array()
        .expect("tags")
        .iter()
        .filter_map(|tag| tag["name"].as_str())
        .collect();
    for (name, operation) in operations(&spec) {
        for tag in operation["tags"].as_array().expect("operation tags") {
            let tag = tag.as_str().expect("tag name");
            assert!(declared.contains(tag), "{name} uses undeclared tag {tag}");
        }
    }
}

#[test]
fn spec_should_not_register_unreferenced_schemas() {
    const QUERY_ONLY: [&str; 2] = ["TimeSpentQuery", "TimerLogQuery"];
    let spec = spec();
    let text = spec.to_string();
    for name in spec["components"]["schemas"]
        .as_object()
        .expect("schemas")
        .keys()
    {
        let reference = format!("#/components/schemas/{name}\"");
        assert!(
            QUERY_ONLY.contains(&name.as_str()) || text.contains(&reference),
            "schema {name} is not referenced by any operation or schema"
        );
    }
}

#[test]
fn spec_should_reference_error_body_from_every_error_response() {
    let spec = spec();
    for (name, operation) in operations(&spec) {
        let responses = operation["responses"].as_object().expect("responses");
        for (status, response) in responses {
            if !status.starts_with(['4', '5']) {
                continue;
            }
            let schema = &response["content"]["application/json"]["schema"]["$ref"];
            assert_eq!(
                schema, "#/components/schemas/ErrorBody",
                "{name} {status} does not reference ErrorBody"
            );
        }
    }
}

#[test]
fn spec_should_describe_the_rate_limits() {
    let spec = spec();
    let per_second = RateLimits::DEFAULT_TOKEN_PER_SECOND;
    let burst = RateLimits::DEFAULT_TOKEN_BURST;
    let per_ip = RateLimits::DEFAULT_IP_PER_MINUTE;
    let squash = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let description = squash(spec["info"]["description"].as_str().expect("description"));
    let expected = [
        format!("{per_second} requests per second with a burst of {burst}"),
        format!("{per_ip} requests per minute on `POST /api/v1/auth/device` and {per_ip} on"),
        "429 `rate_limited`".to_string(),
        "`Retry-After`".to_string(),
        "`X-RateLimit-Limit`".to_string(),
        "`X-RateLimit-Remaining`".to_string(),
        "`X-RateLimit-Reset`".to_string(),
    ];
    for needed in expected {
        assert!(description.contains(&needed), "missing {needed}");
    }
}

#[test]
fn spec_should_enumerate_snake_case_error_codes() {
    let spec = spec();
    let body = &spec["components"]["schemas"]["ErrorBody"];
    assert_eq!(
        body["properties"]["code"]["$ref"],
        "#/components/schemas/ErrorCode"
    );
    let codes: Vec<_> = spec["components"]["schemas"]["ErrorCode"]["enum"]
        .as_array()
        .expect("ErrorCode enum")
        .iter()
        .map(|code| code.as_str().expect("code string"))
        .collect();
    for required in [
        "token_invalid",
        "token_expired",
        "unauthenticated",
        "route_not_found",
    ] {
        assert!(codes.contains(&required), "missing {required}");
    }
    let unique: HashSet<_> = codes.iter().collect();
    assert_eq!(unique.len(), codes.len(), "duplicate code");
    for code in codes {
        let snake =
            code.chars().all(|c| c.is_ascii_lowercase() || c == '_') && !code.starts_with('_');
        assert!(snake, "{code} is not snake_case");
    }
}

/// Distinctive sentences, one per API concept rule, that live in the spec's tag, operation and
/// info descriptions.
const CONCEPT_RULES: [(&str, &str); 9] = [
    ("due date forms", "Seconds run 00 to 59 in every form"),
    (
        "due date DST",
        "occurs twice at a daylight-saving fall-back",
    ),
    (
        "readiness",
        "A blocker in any Done column, whatever its name, no longer blocks",
    ),
    ("timer stop", "less a 2-second grace"),
    ("timer stop cap", "at most one hour past its duration"),
    (
        "time entries",
        "Manual entries count toward time spent, never toward pomodori",
    ),
    ("fields", "so a client can create or adopt"),
    ("metadata", "The merge is per top-level key"),
    ("error codes", "Match on `code`, a stable snake_case"),
];

/// Joins a source file's lines with comment markers and string continuations stripped, so a
/// sentence wrapped across doc-comment or literal lines reads as one line.
fn flattened(source: &str) -> String {
    let lines = source.lines().map(|line| {
        let line = line.trim();
        let line = ["///", "//!", "//"]
            .iter()
            .find_map(|marker| line.strip_prefix(marker))
            .unwrap_or(line);
        line.strip_suffix('\\').unwrap_or(line).trim()
    });
    one_line(&lines.collect::<Vec<_>>().join(" "))
}

/// Reads the raw text of every source file under `dir` except this lint file,
/// whose rule list would match itself.
fn sources(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .expect("read source dir")
        .map(|entry| entry.expect("dir entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            sources(&path, out);
        } else if !path.ends_with("routes/openapi.rs") {
            let text = std::fs::read_to_string(&path).expect("read source");
            out.push((path.display().to_string(), text));
        }
    }
}

#[test]
fn concept_rules_should_appear_once_in_the_source_and_in_the_reference() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    sources(&root.join("src"), &mut files);
    let files: Vec<_> = files
        .into_iter()
        .map(|(name, text)| (name, flattened(&text)))
        .collect();
    assert!(
        files
            .iter()
            .any(|(name, _)| name.ends_with("docs/skill.md")),
        "the served skill sits under src/"
    );
    let reference = one_line(&render_api_reference(&spec()));
    for (rule, sentence) in CONCEPT_RULES {
        let hits: Vec<_> = files
            .iter()
            .flat_map(|(name, text)| text.matches(sentence).map(move |_| name.as_str()))
            .collect();
        assert_eq!(hits.len(), 1, "{rule}: {sentence:?} found in {hits:?}");
        assert!(
            reference.contains(sentence),
            "{rule} is missing from /docs/api.md"
        );
    }
}

#[test]
fn reference_should_list_every_operation_with_its_summary() {
    let spec = spec();
    let reference = render_api_reference(&spec);
    for (method, path, operation) in all_operations(&spec) {
        let name = format!("{} {path}", method.to_uppercase());
        let heading = format!("\n### {name}\n");
        let at = reference
            .find(&heading)
            .unwrap_or_else(|| panic!("{name} has no section"));
        let section = &reference[at + heading.len()..];
        let section = &section[..section.find("\n### ").unwrap_or(section.len())];
        let summary = operation["summary"].as_str().unwrap_or_default();
        assert!(!summary.trim().is_empty(), "{name} has no summary");
        let id = operation["operationId"].as_str().expect("operationId");
        let opening = format!("Operation `{id}`. {}", one_line(summary));
        assert!(section.contains(&opening), "{name}: {opening:?}");
        assert!(section.contains("Responses:"), "{name} lists no responses");
    }
}

#[test]
fn reference_should_name_the_error_codes_of_each_error_response() {
    let reference = render_api_reference(&spec());
    for needed in [
        "- `409`: `owner_held`: another holder's live lease holds the task",
        "- `401` (`unauthenticated`, `token_invalid`, `token_expired`):",
        "- `404` (`not_found`): Task not found",
        "- `409`: `field_key_exists`: field key exists",
    ] {
        assert!(reference.contains(needed), "missing {needed:?}");
    }
}

#[test]
fn spec_should_give_every_secured_operation_exactly_one_permission() {
    let spec = spec();
    for (name, operation) in operations(&spec) {
        if !is_bearer_secured(&spec, operation) {
            continue;
        }
        let requirements = operation["security"]
            .as_array()
            .expect("per-operation security");
        let permissions: Vec<_> = requirements
            .iter()
            .flat_map(|requirement| requirement["bearerAuth"].as_array().into_iter().flatten())
            .collect();
        if name
            .split_once(' ')
            .is_some_and(|(_, path)| auth::open_to_every_token(path))
        {
            assert!(permissions.is_empty(), "{name}: {requirements:?}");
            continue;
        }
        assert_eq!(permissions.len(), 1, "{name}: {requirements:?}");
        let permission = permissions[0].as_str().unwrap_or_default();
        assert!(
            Permission::ALL
                .iter()
                .any(|known| known.name() == permission),
            "{name}: unknown permission {permission:?}"
        );
    }
}

#[test]
fn spec_should_list_a_permission_for_every_secured_operation() {
    let spec = spec();
    for (method, path, operation) in all_operations(&spec) {
        if is_bearer_secured(&spec, operation) {
            let verb = Method::from_bytes(method.to_uppercase().as_bytes()).expect("method");
            assert!(
                auth::required_permission(&verb, path).is_some(),
                "{method} {path} has no ROUTE_PERMISSIONS entry, so the spec names no permission"
            );
        }
    }
}

#[test]
fn spec_should_name_no_permission_on_the_routes_every_token_reaches() {
    let spec = spec();
    for path in ["/api/v1/auth/whoami", "/api/v1/auth/permissions"] {
        assert_eq!(
            spec["paths"][path]["get"]["security"],
            serde_json::json!([{"bearerAuth": []}]),
            "{path}"
        );
    }
}

#[test]
fn spec_should_name_the_permission_each_operation_needs() {
    let spec = spec();
    let permission_of = |method: &str, path: &str| {
        spec["paths"][path][method]["security"][0]["bearerAuth"][0]
            .as_str()
            .map(str::to_string)
    };
    for (method, path, permission) in [
        ("get", "/api/boards", "boards.read"),
        ("get", "/api/boards/{id}/calendar-feeds", "feeds.manage"),
        ("post", "/api/tasks", "tasks.create"),
        ("post", "/api/tasks/{id}/owner", "tasks.claim"),
        ("post", "/api/timer/stop", "time.write"),
        ("delete", "/api/boards/{id}", "boards.delete"),
        ("post", "/api/boards", "boards.create"),
        ("post", "/api/columns", "columns.create"),
        ("post", "/api/swimlanes", "swimlanes.create"),
        ("post", "/api/boards/{id}/fields", "fields.create"),
        ("patch", "/api/columns/{id}", "columns.edit"),
        ("delete", "/api/tasks/{id}", "tasks.bin"),
        ("put", "/api/tasks/{id}/subtasks/order", "subtasks.edit"),
        ("delete", "/api/tasks/{id}/subtasks", "subtasks.delete"),
        (
            "post",
            "/api/tasks/{id}/subtasks/{sub_id}/convert",
            "tasks.create",
        ),
        (
            "post",
            "/api/tasks/{id}/subtasks/template",
            "settings.write",
        ),
        ("delete", "/api/subtasks/templates/{id}", "settings.write"),
        ("post", "/api/v1/auth/tokens/children", "tokens.issue"),
        ("get", "/api/v1/auth/tokens/children", "tokens.issue"),
        ("delete", "/api/v1/auth/tokens/children", "tokens.issue"),
        (
            "delete",
            "/api/v1/auth/tokens/children/{id}",
            "tokens.issue",
        ),
    ] {
        assert_eq!(
            permission_of(method, path).as_deref(),
            Some(permission),
            "{method} {path}"
        );
    }
    assert_eq!(permission_of("get", "/api/calendar-feed/{token}"), None);
}

fn section_of(reference: &str, heading: &str) -> String {
    let at = reference
        .find(heading)
        .unwrap_or_else(|| panic!("no section {heading}"));
    let rest = &reference[at + heading.len()..];
    rest[..rest.find("\n### ").unwrap_or(rest.len())].to_string()
}

#[test]
fn reference_should_show_each_operations_permission() {
    let reference = render_api_reference(&spec());
    let section = |heading: &str| section_of(&reference, heading);
    assert!(section("\n### POST /api/tasks\n").contains("Permission: `tasks.create`."));
    assert!(section("\n### DELETE /api/boards/{id}\n").contains("Permission: `boards.delete`."));
    assert!(section("\n### GET /api/boards\n").contains("Permission: `boards.read`."));
    assert!(section("\n### GET /skill.md\n").contains("Auth: none."));
    assert!(section("\n### PATCH /api/columns/{id}\n").contains("Permission: `columns.edit`."));
}

#[test]
fn watch_should_show_tasks_claim_in_the_reference() {
    let reference = render_api_reference(&spec());
    assert!(
        section_of(&reference, "\n### POST /api/tasks/{id}/watch\n")
            .contains("Permission: `tasks.claim`.")
    );
}

#[test]
fn work_preset_prose_should_match_the_catalog() {
    let reference = one_line(&render_api_reference(&spec()));
    let marker = "The `work` preset holds exactly these permissions, in catalog order: ";
    let at = reference.find(marker).expect("the work preset list") + marker.len();
    let rest = &reference[at..];
    let end = rest.find("`.").expect("the work preset list ends");
    let listed: Vec<&str> = rest[..end].trim_start_matches('`').split("`, `").collect();
    let expected: Vec<&str> = Preset::Work
        .permissions()
        .into_iter()
        .map(Permission::name)
        .collect();
    assert_eq!(listed, expected);
}

fn prose_of(operation: &Value) -> String {
    one_line(&format!(
        "{} {}",
        operation["summary"].as_str().unwrap_or_default(),
        operation["description"].as_str().unwrap_or_default()
    ))
}

#[test]
fn openapi_should_describe_every_agent_role_route() {
    let spec = spec();
    let mut seen = 0;
    for (method, path, operation) in all_operations(&spec) {
        if operation["tags"][0] != "Agent roles" {
            continue;
        }
        seen += 1;
        let text = prose_of(operation);
        let verb = Method::from_bytes(method.to_uppercase().as_bytes()).expect("method");
        let session_only = !is_bearer_secured(&spec, operation);
        let needed = if session_only {
            "browser session".to_string()
        } else {
            let permission = auth::required_permission(&verb, path).expect("permission");
            format!("`{}`", permission.name())
        };
        assert!(
            text.contains(&needed),
            "{method} {path} does not name {needed}"
        );
    }
    assert_eq!(seen, 10);
    let tags = spec["tags"].as_array().expect("tags");
    let tag = tags
        .iter()
        .find(|tag| tag["name"] == "Agent roles")
        .expect("Agent roles tag");
    assert!(
        tag["description"]
            .as_str()
            .expect("description")
            .contains("`drift`")
    );
    for (method, path) in [
        ("post", "/api/v1/auth/tokens/children"),
        ("get", "/api/v1/auth/tokens/children"),
        ("delete", "/api/v1/auth/tokens/children/{id}"),
        ("delete", "/api/v1/auth/tokens/children"),
    ] {
        let operation = &spec["paths"][path][method];
        assert!(
            prose_of(operation).contains("`tokens.issue`"),
            "{method} {path}"
        );
    }
}

#[test]
fn spec_should_list_is_done_on_column_create() {
    let spec = spec();
    assert_eq!(
        spec["components"]["schemas"]["CreateColumnInput"]["properties"]["is_done"]["type"][0],
        "boolean"
    );
}

#[test]
fn spec_should_name_the_upload_download_and_device_limits_the_server_enforces() {
    let spec = spec().to_string();
    for phrase in [
        format!("takes {} uploads at once", AppState::UPLOADS_AT_ONCE),
        format!("waits more than {QUEUE_WAIT_SECS} seconds"),
        format!("holds {MAX_API_TOKENS_PER_ACCOUNT} tokens already"),
        format!("{} uploads are running", AppState::UPLOADS_AT_ONCE),
        format!("sends {} downloads at once", AppState::DOWNLOADS_AT_ONCE),
        format!("{} downloads are running", AppState::DOWNLOADS_AT_ONCE),
        format!(
            "sends {} whole-board reads at once",
            AppState::BOARDS_AT_ONCE
        ),
        format!(
            "{} device requests from this client network, or {} in all",
            Db::MAX_PENDING_DEVICE_AUTHS_PER_NETWORK,
            Db::MAX_PENDING_DEVICE_AUTHS
        ),
    ] {
        assert!(spec.contains(&phrase), "the spec no longer says {phrase:?}");
    }
}

#[test]
fn spec_should_state_the_send_floor_on_each_sending_operation() {
    let spec = spec();
    let fragments = [
        "no bytes".to_string(),
        format!("for {SEND_SECS} seconds"),
        format!("under the send floor after the first {SEND_SECS} seconds"),
        format!(
            "The floor is {} KiB a second unless the admin sets another in the settings",
            InstanceSettings::DEFAULT_SEND_FLOOR_KIB
        ),
    ];
    for (method, path) in [
        ("get", "/api/tasks/{id}/attachments/{attachment_id}/file"),
        ("get", "/api/tasks/{id}/attachments/{attachment_id}/image"),
        ("get", "/api/boards/{id}/export-data"),
        ("get", "/api/boards/{id}/history"),
        ("get", "/api/boards/{id}/archive"),
        ("get", "/api/calendar-export"),
        ("get", "/api/calendar-feed/{token}"),
    ] {
        let text = prose_of(&spec["paths"][path][method]);
        for fragment in &fragments {
            assert!(
                text.contains(fragment),
                "{method} {path} no longer says {fragment:?}"
            );
        }
    }
}

#[test]
fn spec_should_describe_the_board_archive_download_as_gzip() {
    let spec = spec();
    let operation = &spec["paths"]["/api/boards/{id}/archive"]["get"];
    assert_eq!(operation["operationId"], "get_board_archive");
    assert!(operation["responses"]["200"]["content"]["application/gzip"].is_object());
    assert!(operation["responses"]["404"].is_object());
}

#[test]
fn spec_should_describe_the_event_wait_limits_the_server_enforces() {
    let spec = spec();
    let events = spec["tags"]
        .as_array()
        .expect("tags")
        .iter()
        .find(|tag| tag["name"] == "Events")
        .expect("Events tag");
    let text = one_line(events["description"].as_str().expect("description"));
    for phrase in [
        format!("`timeout` is 0 to {MAX_WAIT_SECS} seconds, default {DEFAULT_WAIT_SECS}"),
        format!("read as {MAX_WAIT_SECS}"),
        format!("at most {MAX_EVENTS_PER_REPLY}"),
        format!("A board keeps its newest {MAX_EVENTS_PER_BOARD} events"),
        format!(
            "A token may hold {} open waits and an account {}",
            AppState::WAITS_PER_TOKEN_AT_ONCE,
            AppState::WAITS_PER_ACCOUNT_AT_ONCE
        ),
    ] {
        assert!(
            text.contains(&phrase),
            "the Events tag no longer says {phrase:?}"
        );
    }
    let wait = spec.to_string();
    for phrase in [
        format!(
            "the token already holds {} open waits",
            AppState::WAITS_PER_TOKEN_AT_ONCE
        ),
        format!("the account {}", AppState::WAITS_PER_ACCOUNT_AT_ONCE),
    ] {
        assert!(wait.contains(&phrase), "the spec no longer says {phrase:?}");
    }
}

#[test]
fn spec_should_describe_the_board_import_and_its_caps() {
    let spec = spec();
    let operation = &spec["paths"]["/api/boards/import"]["post"];
    assert_eq!(operation["operationId"], "import_board");
    assert_eq!(operation["tags"][0], "Boards");
    assert_eq!(operation["security"][0]["bearerAuth"][0], "boards.create");
    assert!(operation["requestBody"]["content"]["application/gzip"].is_object());
    for status in ["200", "400", "401", "409", "413", "503"] {
        assert!(operation["responses"][status].is_object(), "{status}");
    }
    let text = one_line(operation["description"].as_str().expect("description"));
    let packed = MAX_ARCHIVE_BYTES / (1024 * 1024);
    for phrase in [
        format!("a body of at most {packed} MiB"),
        "unpacks to at most 512 MiB".to_string(),
        "of at most 32 MiB".to_string(),
        "at most 50,000 files".to_string(),
        "`dropped_links`".to_string(),
        "`imported_assignees`".to_string(),
        format!("takes {} uploads at once", AppState::UPLOADS_AT_ONCE),
    ] {
        assert!(
            text.contains(&phrase),
            "the import no longer says {phrase:?}"
        );
    }
    let export = &spec["paths"]["/api/boards/{id}/archive"]["get"];
    let export_text = one_line(export["description"].as_str().expect("description"));
    assert!(
        export_text.contains(&format!("at most {packed} MiB packed")),
        "the export no longer states the import limit"
    );
    let counts = &spec["components"]["schemas"]["ImportCounts"]["properties"];
    for field in [
        "tasks",
        "dropped_links",
        "dropped_attachments",
        "assignees_kept_as_text",
    ] {
        assert!(counts[field].is_object(), "{field}");
    }
}

#[test]
fn openapi_should_mark_the_bulk_preview_values_nullable() {
    let spec = spec();
    let schema = &spec["components"]["schemas"]["BulkTaskPreview"];

    for field in ["before", "after"] {
        let property = schema["properties"][field].to_string();
        assert!(property.contains("\"null\""), "{field}: {property}");
    }
}

#[tokio::test]
async fn backup_routes_should_document_the_permission_they_enforce() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("pomb.redb");
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    let owner = db.create_user("owner").expect("owner");
    let (mut record, raw) = auth::new_api_token_record(&owner, "reader", AuthScope::Admin, None);
    record.permissions = BTreeSet::from([Permission::SettingsRead]);
    db.create_api_token(&record).expect("token");
    let sign_in = auth::SignIn::new(
        auth::AuthChoice::Chosen(auth::AuthMode::None),
        "127.0.0.1",
        None,
    )
    .expect("none mode");
    let app = router(with_disk(
        AppState::new(db.clone(), None, sign_in),
        held_disk(&db),
    ));
    let spec = spec();
    let bearer = format!("Bearer {raw}");
    let settings = serde_json::json!({"enabled": true, "interval_hours": 24, "keep": 7});
    for (method, route, body) in [
        ("get", "/api/v1/backups", None),
        ("post", "/api/v1/backups", None),
        ("put", "/api/v1/backups/settings", Some(settings)),
        ("delete", "/api/v1/backups/unnamed-files", None),
    ] {
        assert_eq!(
            spec["paths"][route][method]["security"][0]["bearerAuth"][0], "settings.write",
            "{method} {route}"
        );
        let reply = call(
            &app,
            &method.to_uppercase(),
            route,
            &[("authorization", &bearer)],
            body,
        )
        .await;
        assert_eq!(
            reply.status,
            StatusCode::FORBIDDEN,
            "{method} {route}: {}",
            reply.body
        );
        assert_eq!(reply.body["code"], "permission_denied", "{method} {route}");
        assert_eq!(
            reply.body["permission"], "settings.write",
            "{method} {route}"
        );
    }
}

#[test]
fn openapi_should_document_owner_and_seat_routes() {
    let spec = spec();
    let documented = [
        "grab_task_owner",
        "renew_task_owner",
        "release_task_owner",
        "get_board_seats",
        "update_board_seats",
        "add_task_seat",
        "take_task_seat",
        "set_task_seat_verdict",
        "ask_task_seats_again",
        "drop_task_seat",
    ];
    let mut seen = BTreeSet::new();
    for (method, path, operation) in all_operations(&spec) {
        let id = operation["operationId"].as_str().expect("operationId");
        if documented.contains(&id) {
            seen.insert(id);
            for field in ["summary", "description"] {
                let text = operation[field].as_str().unwrap_or_default();
                assert!(!text.trim().is_empty(), "{method} {path} has no {field}");
            }
            assert_ne!(operation["deprecated"], true, "{method} {path}");
        }
    }
    assert_eq!(seen.len(), documented.len());
}
