//! Stable error codes and the JSON error body that Bearer clients receive.
//!
//! Handlers keep returning plain-text errors, tagged with an [`ErrorCode`] in the response
//! extensions. [`json_errors`] wraps the whole router and rewrites those responses into an
//! [`ErrorBody`] for Bearer requests and for `/api/*` requests with no cookie. Requests that carry
//! the session cookie keep the plain text bodies, for the browser UI to show as they are, and
//! carry the code in [`ERROR_CODE_HEADER`] instead.

use axum::Json;
use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::http::header::{CONTENT_LENGTH, CONTENT_TYPE, COOKIE, LINK, WWW_AUTHENTICATE};
use axum::http::{HeaderName, HeaderValue, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use utoipa::ToSchema;

use crate::auth;
use crate::db::BoardDenied;
use crate::permissions::Permission;

/// Names the [`ErrorCode`] of an error whose body stays plain text.
const ERROR_CODE_HEADER: HeaderName = HeaderName::from_static("x-pomb-error-code");
const SPEC_PATH: &str = "/api/v1/openapi.json";
const HELP_PATH: &str = "/llms.txt";
const MAX_ERROR_BODY_BYTES: usize = 1024 * 1024;

/// Stable machine-readable reason for an error response.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// When the request is malformed or fails validation (400).
    InvalidRequest,
    /// When a column or swimlane create names no board (400).
    BoardIdRequired,
    /// When the device code is unknown or already used (400).
    InvalidGrant,
    /// When the handle, or the recovery code sent with it, matches no account (400).
    InvalidRecovery,
    /// When a parent link names a task that is not an epic, and only an epic holds children (400).
    NotEpic,
    /// When no credential was sent (401).
    Unauthenticated,
    /// When the API token is unknown or revoked (401).
    TokenInvalid,
    /// When the API token is past its expiry (401).
    TokenExpired,
    /// When the admin suspended the account, so it cannot sign in and its tokens stopped working
    /// (401).
    AccountSuspended,
    /// When the credential is valid but not allowed this action (403).
    Forbidden,
    /// When the token lacks a permission the request needs (403). The body names it as
    /// `permission` and carries `board_id`: null when the token lacks the permission entirely, and
    /// set when it holds the permission but is not assigned to that board.
    PermissionDenied,
    /// When the request asks for a board the token does not hold (403). The message names it.
    ExceedsGrant,
    /// When the endpoint needs the browser session, not an API token, or a token edit sends the
    /// opt-in to issue root tokens, which never changes after creation (403).
    SessionRequired,
    /// When the task carries a locking label, which only a credential holding `tasks.edit_locked`
    /// may write around (403). A decision note also clears it with `comments.decide_locked`.
    CardLocked,
    /// When the board's column rules do not let the agent role of the token move a task out of its
    /// column into the one asked for (403).
    RoleMoveForbidden,
    /// When the action needs a passkey check within the last 5 minutes (403).
    ReauthRequired,
    /// When the device pairing was denied (403).
    AccessDenied,
    /// When the account waits for the admin to approve it, and reaches nothing until then (403).
    AccountPending,
    /// When the instance takes no requests to join: only an invite link registers an account
    /// (403).
    RegistrationClosed,
    /// When the resource does not exist (404).
    NotFound,
    /// When the path matches no API route (404).
    RouteNotFound,
    /// When the path exists but not for this HTTP method (405).
    MethodNotAllowed,
    /// When the request conflicts with current state (409).
    Conflict,
    /// When another holder's live owner lease blocks the request (409).
    OwnerHeld,
    /// When another holder's seat, or one that holds a verdict, blocks the request (409).
    SeatHeld,
    /// When the caller does not hold the seat, or its lease lapsed, so it cannot answer for it
    /// (409).
    SeatNotHeld,
    /// When the caller is not the task's live owner, which the request needs (409).
    NotOwner,
    /// When the task's live owner tries to take a seat on its own task (409).
    OwnerSeat,
    /// When the owner fence is stale, mismatched or expired (409).
    StaleFence,
    /// When the target column is at its WIP limit (409).
    WipLimitReached,
    /// When the board already has a field with that key (409).
    FieldKeyExists,
    /// When another account already has that handle (409).
    HandleTaken,
    /// When the admin deletes its account while other accounts exist (409).
    AdminHasAccounts,
    /// When the write would take the account past one of the quotas the admin set (409).
    QuotaExceeded,
    /// When the resource is gone for good (410).
    Gone,
    /// When the cursor is older than the board events kept, or newer than any written (410).
    CursorExpired,
    /// When the device code expired (410).
    DeviceCodeExpired,
    /// When the request body is too large (413).
    PayloadTooLarge,
    /// When the Content-Type is not supported (415).
    UnsupportedMediaType,
    /// When the body parsed but its content is unacceptable (422).
    UnprocessableEntity,
    /// When the task breaks the entry rule of the column it would sit in (422). The message names
    /// each missing section, outcome count or field.
    ColumnRule,
    /// When the request needs a precondition it did not send (428).
    PreconditionRequired,
    /// When the device pairing is not approved yet (428).
    AuthorizationPending,
    /// When a rate limiter refuses the request as one of too many (429).
    RateLimited,
    /// When as many accounts as the instance's cap already wait for approval, so a request to join
    /// is refused (429).
    PendingFull,
    /// When the device is polling too fast (429).
    SlowDown,
    /// When the API token or the account already holds as many open waits for board events as it
    /// may (429).
    TooManyWaits,
    /// When the server holds as many of these requests as it takes at once: passkey ceremonies
    /// (429) or attachment uploads (503). Retry later.
    Busy,
    /// When the request took longer than the server allows (408).
    RequestTimeout,
    /// When the database or its disk is full, so writes that grow it stop until the admin makes
    /// room (507).
    StorageFull,
    /// When the task already holds an attachment with this name or these bytes (409).
    DuplicateAttachment,
    /// When the epic has children, so it cannot become a plain task unless the request unlinks
    /// them (409).
    EpicHasChildren,
    /// When the epic has children that are not Done, so it cannot enter a WIP-limited or Done
    /// column (409).
    EpicHasOpenChildren,
    /// When an epic has a child that is not done yet, so nobody can claim it (409).
    EpicNotClaimable,
    /// When the task sits in, or the write would put it into, an archived swimlane, whose cards
    /// take no writes until the lane is unarchived (409).
    LaneArchived,
    /// When the account has no agent role with that id (404).
    UnknownRole,
    /// When the server failed (5xx).
    InternalError,
}

impl ErrorCode {
    /// Picks the code for a status when the handler named none.
    #[must_use]
    pub fn for_status(status: StatusCode) -> Self {
        match status {
            StatusCode::BAD_REQUEST => Self::InvalidRequest,
            StatusCode::UNAUTHORIZED => Self::Unauthenticated,
            StatusCode::FORBIDDEN => Self::Forbidden,
            StatusCode::NOT_FOUND => Self::NotFound,
            StatusCode::METHOD_NOT_ALLOWED => Self::MethodNotAllowed,
            StatusCode::CONFLICT => Self::Conflict,
            StatusCode::GONE => Self::Gone,
            StatusCode::PAYLOAD_TOO_LARGE => Self::PayloadTooLarge,
            StatusCode::UNSUPPORTED_MEDIA_TYPE => Self::UnsupportedMediaType,
            StatusCode::UNPROCESSABLE_ENTITY => Self::UnprocessableEntity,
            StatusCode::PRECONDITION_REQUIRED => Self::PreconditionRequired,
            StatusCode::TOO_MANY_REQUESTS => Self::RateLimited,
            StatusCode::REQUEST_TIMEOUT => Self::RequestTimeout,
            status if status.is_server_error() => Self::InternalError,
            _ => Self::InvalidRequest,
        }
    }
}

/// Carries the JSON body of an error response sent to a Bearer client.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct ErrorBody {
    /// Stable reason. Match on this, not on `message`.
    pub code: ErrorCode,
    /// Human-readable text.
    pub message: String,
    /// Path of the document that explains how to recover, on 401, unknown routes and wrong methods.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    /// On 410 `cursor_expired`, the oldest cursor of the board's events that still resumes with no
    /// event missing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oldest_cursor: Option<String>,
    /// On 403 `permission_denied`, the wire name of the permission the request needs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission: Option<String>,
    /// On 403 `permission_denied`, the board the token may not use, or null when the token lacks
    /// the permission altogether.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub board_id: Option<Option<String>>,
}

/// Returns the message of a 403 `permission_denied` for the missing `permission`.
#[must_use]
pub fn permission_message(permission: Permission) -> String {
    format!("missing permission: {}", permission.name())
}

/// Returns the 403 `permission_denied` whose JSON body names the missing `permission`.
#[must_use]
pub fn permission_denied(permission: Permission) -> Response {
    refusal(permission, permission_message(permission), None)
}

/// Returns the 403 `permission_denied` that names the missing `permission` and says `message`.
#[must_use]
pub fn permission_denied_with(permission: Permission, message: String) -> Response {
    refusal(permission, message, None)
}

/// Returns the 403 `permission_denied` for a token that holds the permission but not the board.
#[must_use]
pub fn board_denied(denied: BoardDenied) -> Response {
    let message = denied.to_string();
    refusal(denied.permission, message, Some(denied.board_id))
}

/// Returns the 403 `permission_denied` with `message`, naming `permission` and `board_id`.
fn refusal(permission: Permission, message: String, board_id: Option<String>) -> Response {
    let body = ErrorBody {
        code: ErrorCode::PermissionDenied,
        message,
        help: None,
        oldest_cursor: None,
        permission: Some(permission.name().to_string()),
        board_id: Some(board_id),
    };
    let mut response = (StatusCode::FORBIDDEN, Json(body)).into_response();
    response
        .extensions_mut()
        .insert(ErrorCode::PermissionDenied);
    response
}

/// Builds a plain-text error response that carries its [`ErrorCode`].
pub fn coded_response(status: StatusCode, code: ErrorCode, message: impl Into<String>) -> Response {
    let mut response = (status, message.into()).into_response();
    response.extensions_mut().insert(code);
    response
}

/// Answers a request that matches no route with an empty body tagged as an unknown route.
pub async fn route_not_found(uri: Uri) -> Response {
    let code = if uri.path().starts_with("/api/") {
        ErrorCode::RouteNotFound
    } else {
        ErrorCode::NotFound
    };
    empty_response(StatusCode::NOT_FOUND, code)
}

fn empty_response(status: StatusCode, code: ErrorCode) -> Response {
    let mut response = status.into_response();
    response.extensions_mut().insert(code);
    response
}

/// What `json_errors` does with an error response.
enum Rewrite {
    Keep,
    Json,
}

/// Who sent the request, as far as error formatting is concerned.
struct Caller {
    bearer: bool,
    cookie: bool,
    api: bool,
}

impl Caller {
    fn of(req: &Request) -> Self {
        Self {
            bearer: auth::bearer_token_from_headers(req.headers()).is_some(),
            cookie: req.headers().contains_key(COOKIE),
            api: req.uri().path().starts_with("/api/"),
        }
    }

    /// Decides the format of an error: Bearer callers always get JSON, and so does an `/api/*`
    /// caller with no cookie on any 4xx.
    fn rewrite(&self, status: StatusCode) -> Rewrite {
        let anonymous_api = self.api && !self.cookie;
        if self.bearer || (anonymous_api && status.is_client_error()) {
            Rewrite::Json
        } else {
            Rewrite::Keep
        }
    }
}

/// Rewrites error responses into [`ErrorBody`] JSON for Bearer requests, and gives every 401 on
/// `/api/*` its discovery headers.
pub async fn json_errors(req: Request, next: Next) -> Response {
    let caller = Caller::of(&req);
    let mut response = next.run(req).await;
    let status = response.status();
    if !(status.is_client_error() || status.is_server_error()) {
        return response;
    }
    if status == StatusCode::UNAUTHORIZED && caller.api {
        let headers = response.headers_mut();
        headers.insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        headers.insert(LINK, help_link());
    }
    let code = response.extensions().get::<ErrorCode>().copied();
    let plain_text = response
        .headers()
        .get(CONTENT_TYPE)
        .is_none_or(|value| value.as_bytes().starts_with(b"text/plain"));
    if !plain_text || matches!(caller.rewrite(status), Rewrite::Keep) {
        if let Some(value) = code.and_then(code_header) {
            response.headers_mut().insert(ERROR_CODE_HEADER, value);
        }
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = to_bytes(body, MAX_ERROR_BODY_BYTES).await else {
        return Response::from_parts(parts, Body::empty());
    };
    parts.headers.remove(CONTENT_LENGTH);
    parts.headers.remove(CONTENT_TYPE);
    let mut json = Json(error_body(status, code, &bytes)).into_response();
    *json.status_mut() = status;
    json.headers_mut().extend(parts.headers);
    json
}

fn code_header(code: ErrorCode) -> Option<HeaderValue> {
    let name = serde_json::to_value(code).ok()?;
    HeaderValue::from_str(name.as_str()?).ok()
}

fn help_link() -> HeaderValue {
    HeaderValue::from_str(&format!("<{HELP_PATH}>; rel=\"help\"")).expect("static header value")
}

fn error_body(status: StatusCode, tagged: Option<ErrorCode>, bytes: &[u8]) -> ErrorBody {
    let code = tagged.unwrap_or_else(|| ErrorCode::for_status(status));
    let text = String::from_utf8_lossy(bytes).into_owned();
    let (message, help) = match code {
        _ if !text.is_empty() => {
            let help = (status == StatusCode::UNAUTHORIZED).then(|| HELP_PATH.to_string());
            (text, help)
        }
        ErrorCode::RouteNotFound => (
            format!("no such API route, the route list is at {SPEC_PATH}"),
            Some(SPEC_PATH.to_string()),
        ),
        ErrorCode::MethodNotAllowed => (
            format!("method not allowed on this route, the route list is at {SPEC_PATH}"),
            Some(SPEC_PATH.to_string()),
        ),
        _ => (
            status
                .canonical_reason()
                .unwrap_or("error")
                .to_ascii_lowercase(),
            None,
        ),
    };
    ErrorBody {
        code,
        message,
        help,
        oldest_cursor: None,
        permission: None,
        board_id: None,
    }
}
