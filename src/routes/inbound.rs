use std::{fmt, slice};

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::header::{CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde::de::{self, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    AppError, Slot, WipWarning, apply_default_members, check_board_column, check_members,
    de_opt_opt, decode_json_file, ensure_entry_allowed, first_open_swimlane, found, new_task_color,
    new_task_placement, parse_body, required, upload_identity,
};
use crate::db::{
    AccountDb, InboundPresets, IssuedInbound, MAX_PREFIX_CHARS, NewInbound, NewTaskPlacement,
    OwnedColumn, OwnedTask, PublicDb, WipCheck, clean_labels, push_column_event,
};
use crate::limit::{ClientIp, IpScope, rate_limited_response};
use crate::models::{
    Actor, ActorKind, Cap, HistoryKind, InboundAddressRow, Quotas, Subtask, TaskAttachment,
    TaskRow, TextCap,
};
use crate::text::cut_to_bytes;
use crate::{AppState, api_error};

/// Returns the path an inbound address receives mail on.
fn receiving_path(address: &str) -> String {
    format!("/api/inbound/{address}")
}

/// An inbound address as the API returns it, without the address itself.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub(crate) struct InboundAddressView {
    /// The inbound address's id.
    id: String,
    /// The board the address belongs to.
    board_id: String,
    /// The name the settings show.
    name: String,
    /// The prefix that starts the address, or an empty string for none.
    prefix: String,
    /// The column a task made from mail lands in.
    column_id: String,
    /// RFC3339.
    created_at: String,
    /// The color of the board a task made from mail gets, or null for the board default.
    color_id: Option<String>,
    /// The member a task made from mail is assigned to, or null for the board's default members.
    member_id: Option<String>,
    /// The labels a task made from mail gets.
    labels: Vec<String>,
    /// The names of the subtasks a task made from mail gets.
    subtasks: Vec<String>,
    /// Whether a task made from mail names its sender.
    add_sender: bool,
    /// The file name patterns an attachment must match to be taken, where `*` matches any run of
    /// characters, or an empty list to take every attachment.
    attachment_allow: Vec<String>,
    /// The file name patterns that leave an attachment out, where `*` matches any run of
    /// characters.
    attachment_deny: Vec<String>,
    /// Whether the text made from an HTML body keeps its line breaks.
    html_line_breaks: bool,
    /// Whether the text made from the HTML body is preferred over the text body.
    html_over_text: bool,
}

impl From<InboundAddressRow> for InboundAddressView {
    fn from(row: InboundAddressRow) -> Self {
        Self {
            id: row.id,
            board_id: row.board_id,
            name: row.name,
            prefix: row.prefix,
            column_id: row.column_id,
            created_at: row.created_at,
            color_id: row.color_id,
            member_id: row.member_id,
            labels: row.labels,
            subtasks: row.subtasks,
            add_sender: row.add_sender,
            attachment_allow: row.attachment_allow,
            attachment_deny: row.attachment_deny,
            html_line_breaks: row.html_line_breaks,
            html_over_text: row.html_over_text,
        }
    }
}

/// An inbound address just created or rotated, with the address that receives its mail. No other
/// response carries the address.
#[derive(Clone, Serialize, ToSchema)]
pub(crate) struct IssuedInboundView {
    #[serde(flatten)]
    inbound: InboundAddressView,
    /// The prefix, a hyphen when there is a prefix, and 64 lowercase hex characters, returned
    /// only by this response.
    address: String,
    /// The path that receives the forwarded mail, `/api/inbound/` followed by the address.
    path: String,
}

impl fmt::Debug for IssuedInboundView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IssuedInboundView")
            .field("inbound", &self.inbound)
            .field("address", &"<redacted>")
            .field("path", &"<redacted>")
            .finish()
    }
}

impl From<IssuedInbound> for IssuedInboundView {
    fn from(issued: IssuedInbound) -> Self {
        Self {
            path: receiving_path(&issued.address),
            address: issued.address,
            inbound: InboundAddressView::from(issued.row),
        }
    }
}

/// The body that creates an inbound address.
#[derive(Deserialize, ToSchema)]
pub(crate) struct CreateInboundInput {
    /// Required, 1 to 100 characters once trimmed.
    #[schema(value_type = String, required = true)]
    name: Option<String>,
    /// Optional, 1 to 32 lowercase letters, digits and hyphens that neither start nor end with a
    /// hyphen. Absent, null or empty means no prefix.
    prefix: Option<String>,
    /// Required, a column of this board.
    #[schema(value_type = String, required = true)]
    column_id: Option<String>,
}

/// Returns an address name trimmed, or a 400 when it is empty or past its cap.
fn check_name(name: &str) -> Result<String, AppError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(AppError::bad_request("name is required"));
    }
    TextCap::INBOUND_NAME.check(name)?;
    Ok(name.to_string())
}

/// Returns a prefix as stored, empty for none, or a 400 when it is not lowercase letters, digits
/// and inner hyphens within [`MAX_PREFIX_CHARS`].
fn check_prefix(prefix: Option<&str>) -> Result<String, AppError> {
    let prefix = prefix.map(str::trim).unwrap_or_default();
    let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    if prefix.chars().count() > MAX_PREFIX_CHARS
        || !prefix.chars().all(allowed)
        || prefix.starts_with('-')
        || prefix.ends_with('-')
    {
        return Err(AppError::bad_request(format!(
            "prefix must be at most {MAX_PREFIX_CHARS} lowercase letters, digits and hyphens, \
             without a hyphen at either end"
        )));
    }
    Ok(prefix.to_string())
}

/// Creates an inbound address on a board and returns it with the address, which no other response
/// shows again.
#[utoipa::path(
    post,
    path = "/api/boards/{id}/inbound-addresses",
    operation_id = "create_inbound_address",
    tag = "Inbound",
    params(("id" = String, Path, description = "Board id")),
    request_body = CreateInboundInput,
    responses(
        (status = 200, description = "The new inbound address, with the address that receives its mail", body = IssuedInboundView),
        (status = 400, description = "Missing or overlong name, a prefix with a character that is not a lowercase letter, digit or hyphen, or a column_id that is not a column of the board"),
        (status = 403, description = "`permission_denied`: the token lacks `inbound.manage`"),
        (status = 404, description = "Board not found"),
        (status = 409, description = "`quota_exceeded`: the board already holds 20 inbound addresses"),
        (status = 401, description = "Missing or invalid credentials"),
    ),
)]
pub(crate) async fn create_inbound_address(
    account: AccountDb,
    Path(board_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<IssuedInboundView>, AppError> {
    let input: CreateInboundInput = parse_body(&headers, body).await?;
    let board = found(account.board(&board_id), "Board not found")?;
    let name = check_name(required(input.name.as_deref(), "name")?)?;
    let prefix = check_prefix(input.prefix.as_deref())?;
    let column_id =
        check_board_column(&account, &board_id, required(input.column_id, "column_id")?)?;
    let new = NewInbound {
        board_id,
        name,
        prefix,
        column_id,
    };
    let issued = account
        .create_inbound(&board, new)
        .map_err(AppError::from)?;
    Ok(Json(IssuedInboundView::from(issued)))
}

/// Lists a board's inbound addresses, oldest first, without their addresses.
#[utoipa::path(
    get,
    path = "/api/boards/{id}/inbound-addresses",
    operation_id = "list_inbound_addresses",
    tag = "Inbound",
    params(("id" = String, Path, description = "Board id")),
    responses(
        (status = 200, description = "The board's inbound addresses", body = Vec<InboundAddressView>),
        (status = 403, description = "`permission_denied`: the token lacks `inbound.manage`"),
        (status = 404, description = "Board not found"),
        (status = 401, description = "Missing or invalid credentials"),
    ),
)]
pub(crate) async fn list_inbound_addresses(
    account: AccountDb,
    Path(board_id): Path<String>,
) -> Result<Json<Vec<InboundAddressView>>, AppError> {
    if !account.board_exists(&board_id).map_err(AppError::from)? {
        return Err(AppError::not_found("Board not found"));
    }
    let rows = account
        .list_inbound(&board_id)
        .map_err(AppError::from)?
        .into_iter()
        .map(InboundAddressView::from)
        .collect();
    Ok(Json(rows))
}

/// Gives an inbound address a new secret and returns the new address. The old address stops
/// receiving mail at once.
#[utoipa::path(
    post,
    path = "/api/inbound-addresses/{id}/rotate",
    operation_id = "rotate_inbound_address",
    tag = "Inbound",
    params(("id" = String, Path, description = "Inbound address id")),
    responses(
        (status = 200, description = "The inbound address with its new address", body = IssuedInboundView),
        (status = 403, description = "`permission_denied`: the token lacks `inbound.manage`"),
        (status = 404, description = "inbound address not found"),
        (status = 401, description = "Missing or invalid credentials"),
    ),
)]
pub(crate) async fn rotate_inbound_address(
    account: AccountDb,
    Path(id): Path<String>,
) -> Result<Json<IssuedInboundView>, AppError> {
    let stored = found(account.inbound_address(&id), "inbound address not found")?;
    let issued = account
        .rotate_inbound(&stored)
        .map_err(AppError::from)?
        .ok_or_else(|| AppError::not_found("inbound address not found"))?;
    Ok(Json(IssuedInboundView::from(issued)))
}

/// The body that changes an inbound address's presets.
#[derive(Deserialize, ToSchema)]
pub(crate) struct UpdateInboundInput {
    /// A color of the address's board. Null clears it, and absent leaves it unchanged.
    #[serde(default, deserialize_with = "de_opt_opt")]
    #[schema(value_type = Option<String>)]
    color_id: Option<Option<String>>,
    /// The account's member id. Null clears it, and absent leaves it unchanged.
    #[serde(default, deserialize_with = "de_opt_opt")]
    #[schema(value_type = Option<String>)]
    member_id: Option<Option<String>>,
    /// Replaces the labels, at most 50 of at most 50 characters each. Absent leaves them
    /// unchanged.
    labels: Option<Vec<String>>,
    /// Replaces the subtask names, at most 200 of at most 500 characters each. Absent leaves them
    /// unchanged.
    subtasks: Option<Vec<String>>,
    /// Whether a task made from mail names its sender. Absent leaves it unchanged.
    add_sender: Option<bool>,
    /// Replaces the allow patterns, at most 20 of at most 100 characters each. Absent leaves them
    /// unchanged.
    attachment_allow: Option<Vec<String>>,
    /// Replaces the deny patterns, at most 20 of at most 100 characters each. Absent leaves them
    /// unchanged.
    attachment_deny: Option<Vec<String>>,
    /// Whether the text made from an HTML body keeps its line breaks. Absent leaves it unchanged.
    html_line_breaks: Option<bool>,
    /// Whether the text made from the HTML body is preferred over the text body. Absent leaves it
    /// unchanged.
    html_over_text: Option<bool>,
}

/// Returns `color_id` when it names a color of board `board_id`, or a 400.
fn check_color(account: &AccountDb, board_id: &str, color_id: String) -> Result<String, AppError> {
    account
        .color(&color_id)
        .map_err(AppError::from)?
        .filter(|color| color.row().board_id == board_id)
        .map(|_| color_id)
        .ok_or_else(|| AppError::bad_request("unknown color"))
}

/// Returns `labels` trimmed, with blanks and repeats dropped, or a 400 when one is overlong or
/// there are too many.
fn check_preset_labels(labels: &[String]) -> Result<Vec<String>, AppError> {
    let labels = clean_labels(labels);
    TextCap::LABELS.check_count(&labels)?;
    for label in &labels {
        TextCap::LABEL.check(label)?;
    }
    Ok(labels)
}

/// Returns `subtasks` trimmed, with blank names dropped, or a 400 when one is overlong or there
/// are too many.
fn check_preset_subtasks(subtasks: Vec<String>) -> Result<Vec<String>, AppError> {
    let subtasks: Vec<String> = subtasks
        .iter()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect();
    TextCap::SUBTASK_TEMPLATE_NAMES.check_count(&subtasks)?;
    for name in &subtasks {
        TextCap::SUBTASK_NAME.check(name)?;
    }
    Ok(subtasks)
}

/// Returns `patterns` trimmed, with blanks and repeats dropped, or a 400 naming `field` when one
/// is overlong or there are too many.
fn check_attachment_patterns(
    field: &'static str,
    patterns: &[String],
) -> Result<Vec<String>, AppError> {
    let patterns = clean_labels(patterns);
    TextCap {
        field,
        ..TextCap::INBOUND_PATTERNS
    }
    .check_count(&patterns)?;
    for pattern in &patterns {
        TextCap {
            field,
            ..TextCap::INBOUND_PATTERN
        }
        .check(pattern)?;
    }
    Ok(patterns)
}

/// Changes the presets of an inbound address, which a task made from its mail gets. Send only what
/// changes.
#[utoipa::path(
    patch,
    path = "/api/inbound-addresses/{id}",
    operation_id = "update_inbound_address",
    tag = "Inbound",
    params(("id" = String, Path, description = "Inbound address id")),
    request_body = UpdateInboundInput,
    responses(
        (status = 200, description = "The updated inbound address", body = InboundAddressView),
        (status = 400, description = "A color_id that is not a color of the address's board, a member_id that is not the account, too many labels, subtasks or attachment patterns, or a label, subtask name or attachment pattern that is too long"),
        (status = 403, description = "`permission_denied`: the token lacks `inbound.manage`"),
        (status = 404, description = "inbound address not found"),
        (status = 401, description = "Missing or invalid credentials"),
    ),
)]
pub(crate) async fn update_inbound_address(
    account: AccountDb,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<InboundAddressView>, AppError> {
    let input: UpdateInboundInput = parse_body(&headers, body).await?;
    let stored = found(account.inbound_address(&id), "inbound address not found")?;
    let held = stored.row();
    let color_id = match input.color_id {
        None => held.color_id.clone(),
        Some(None) => None,
        Some(Some(color_id)) => Some(check_color(&account, &held.board_id, color_id)?),
    };
    let member_id = match input.member_id {
        None => held.member_id.clone(),
        Some(None) => None,
        Some(Some(member_id)) => {
            check_members(&account, std::slice::from_ref(&member_id))?;
            Some(member_id)
        }
    };
    let labels = match input.labels {
        None => held.labels.clone(),
        Some(labels) => check_preset_labels(&labels)?,
    };
    let subtasks = match input.subtasks {
        None => held.subtasks.clone(),
        Some(subtasks) => check_preset_subtasks(subtasks)?,
    };
    let attachment_allow = match input.attachment_allow {
        None => held.attachment_allow.clone(),
        Some(patterns) => check_attachment_patterns("attachment_allow", &patterns)?,
    };
    let attachment_deny = match input.attachment_deny {
        None => held.attachment_deny.clone(),
        Some(patterns) => check_attachment_patterns("attachment_deny", &patterns)?,
    };
    let presets = InboundPresets {
        color_id,
        member_id,
        labels,
        subtasks,
        add_sender: input.add_sender.unwrap_or(held.add_sender),
        attachment_allow,
        attachment_deny,
        html_line_breaks: input.html_line_breaks.unwrap_or(held.html_line_breaks),
        html_over_text: input.html_over_text.unwrap_or(held.html_over_text),
    };
    let updated = account
        .set_inbound_presets(&stored, presets)
        .map_err(AppError::from)?
        .ok_or_else(|| AppError::not_found("inbound address not found"))?;
    Ok(Json(InboundAddressView::from(updated)))
}

/// Deletes an inbound address, so mail sent to it creates nothing.
#[utoipa::path(
    delete,
    path = "/api/inbound-addresses/{id}",
    operation_id = "delete_inbound_address",
    tag = "Inbound",
    params(("id" = String, Path, description = "Inbound address id")),
    responses(
        (status = 200, description = "Inbound address deleted"),
        (status = 403, description = "`permission_denied`: the token lacks `inbound.manage`"),
        (status = 404, description = "inbound address not found"),
        (status = 401, description = "Missing or invalid credentials"),
    ),
)]
pub(crate) async fn delete_inbound_address(
    account: AccountDb,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let stored = found(account.inbound_address(&id), "inbound address not found")?;
    if account.delete_inbound(&stored).map_err(AppError::from)? {
        Ok(StatusCode::OK)
    } else {
        Err(AppError::not_found("inbound address not found"))
    }
}

/// Largest request body an inbound address takes, in bytes, which leaves room for attachments
/// that travel inside the JSON as base64.
const MAX_INBOUND_BODY_BYTES: usize = 8 * 1024 * 1024;

/// Most attachments one mail lists, the most any task may hold.
const MAX_INBOUND_ATTACHMENTS: usize = Quotas::MAX_ATTACHMENTS_PER_TASK as usize;

/// Most bytes of an address the receiving route looks up (a longer one cannot be a stored address).
const MAX_ADDRESS_BYTES: usize = 128;

/// Most bytes of a mail's sender the sender line keeps.
const MAX_SENDER_BYTES: usize = 320;

/// The name of a task made from mail that has no subject.
const NO_SUBJECT: &str = "(no subject)";

/// The mail an inbound-mail service forwards, in the field names of the common services.
#[derive(Debug, Default, Deserialize, ToSchema)]
pub(crate) struct InboundMail {
    /// The subject, which becomes the task's name.
    #[serde(default, alias = "Subject")]
    subject: Option<String>,
    /// The plain-text body, which becomes the task's description.
    #[serde(default, alias = "TextBody", alias = "body-plain", alias = "text_body")]
    text: Option<String>,
    /// The HTML body, used only when there is no plain-text body.
    #[serde(default, alias = "HtmlBody", alias = "body-html", alias = "html_body")]
    html: Option<String>,
    /// The sender address, which ends the task's description as a `From:` line when the inbound
    /// address has its sender switch on. Blank is ignored.
    #[serde(default, alias = "From", alias = "sender", alias = "Sender")]
    from: Option<String>,
    /// true makes the task even when its column or limit group is at its WIP limit. Absent or
    /// false refuses with 409 `wip_limit_reached` on a board whose limit mode is `refuse`, and
    /// makes the task on `warn` with a `wip_warning` in the reply. A forced mail carries no
    /// `wip_warning`.
    #[serde(default)]
    force: bool,
    /// The files of the mail. Each one the address's allow and deny lists let through is added
    /// to the new task, and a file that cannot be taken is skipped without failing the mail.
    #[serde(default, deserialize_with = "de_attachments")]
    attachments: Vec<InboundAttachment>,
}

/// Reads the `attachments` of a mail, refusing a list of more than the most attachments a task
/// may hold before it is held whole in memory.
fn de_attachments<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<InboundAttachment>, D::Error> {
    struct Capped;

    impl<'de> Visitor<'de> for Capped {
        type Value = Vec<InboundAttachment>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "a list of at most {MAX_INBOUND_ATTACHMENTS} attachments")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut files = Vec::new();
            while let Some(file) = seq.next_element()? {
                if files.len() >= MAX_INBOUND_ATTACHMENTS {
                    return Err(de::Error::custom(format!(
                        "at most {MAX_INBOUND_ATTACHMENTS} attachments"
                    )));
                }
                files.push(file);
            }
            Ok(files)
        }
    }

    deserializer.deserialize_seq(Capped)
}

/// One file of a forwarded mail, in the field names of the common inbound-mail services.
#[derive(Debug, Default, Deserialize, ToSchema)]
pub(crate) struct InboundAttachment {
    /// The file name, which the address's allow and deny patterns match without regard to case.
    /// A blank name skips the file.
    #[serde(
        default,
        alias = "Name",
        alias = "file_name",
        alias = "filename",
        alias = "FileName"
    )]
    name: Option<String>,
    /// The file's bytes as standard base64. A file that does not decode, or is over the smaller
    /// of the 5 MiB JSON upload limit and the instance's attachment limit, is skipped.
    #[serde(default, alias = "Content", alias = "data")]
    content: Option<String>,
    /// The file's MIME type, `application/octet-stream` when absent or blank.
    #[serde(default, alias = "ContentType", alias = "mime", alias = "type")]
    content_type: Option<String>,
}

/// The task a mail made.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct ReceivedMail {
    /// The new task's id.
    task_id: String,
    /// Present only when the task went over a limit its board only warns about.
    #[serde(skip_serializing_if = "Option::is_none")]
    wip_warning: Option<WipWarning>,
}

/// Returns a task name from a mail subject: the first line, trimmed and cut to the name cap, or
/// [`NO_SUBJECT`] when nothing is left.
fn task_name(subject: Option<&str>) -> String {
    let line = subject
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let name: String = line
        .chars()
        .filter(|c| !c.is_control())
        .take(limit_of(TextCap::TASK_NAME))
        .collect();
    let name = name.trim();
    if name.is_empty() {
        NO_SUBJECT.to_string()
    } else {
        name.to_string()
    }
}

/// Returns whether `tag`, the text after a `<`, ends a line of text: a `br` tag or the closing tag
/// of a paragraph, division, list item, table row or heading.
fn breaks_line(tag: &str) -> bool {
    let (closing, rest) = match tag.strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (false, tag),
    };
    let (name, after) = rest.split_at(
        rest.find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(rest.len()),
    );
    if !after.starts_with(['>', '/']) && !after.starts_with(char::is_whitespace) {
        return false;
    }
    match name {
        "br" => !closing,
        "p" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => closing,
        _ => false,
    }
}

/// Returns the plain text of an HTML body: its script and style blocks dropped, its tags removed
/// and its common entities decoded. With `keep_breaks` a tag that ends a line leaves a newline
/// where any other tag leaves a space.
fn text_of_html(html: &str, keep_breaks: bool) -> String {
    const BLOCKS: [&str; 2] = ["script", "style"];
    let lower = html.to_ascii_lowercase();
    let mut unclosed = [false; BLOCKS.len()];
    let mut text = String::with_capacity(html.len());
    let mut at = 0;
    while let Some(found) = html[at..].find('<') {
        let open = at + found;
        text.push_str(&html[at..open]);
        let block = BLOCKS
            .iter()
            .position(|tag| lower[open + 1..].starts_with(tag));
        let skipped = block.filter(|&index| !unclosed[index]).and_then(|index| {
            let closing = format!("</{}", BLOCKS[index]);
            let end = lower[open..].find(&closing).and_then(|close| {
                html[open + close..]
                    .find('>')
                    .map(|end| open + close + end + 1)
            });
            unclosed[index] = end.is_none();
            end
        });
        match skipped.or_else(|| html[open..].find('>').map(|end| open + end + 1)) {
            Some(end) => {
                text.push(if keep_breaks && breaks_line(&lower[open + 1..]) {
                    '\n'
                } else {
                    ' '
                });
                at = end;
            }
            None => at = html.len(),
        }
    }
    text.push_str(&html[at..]);
    text.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Returns the sender of a mail without control characters, trimmed and cut to
/// [`MAX_SENDER_BYTES`], or none when nothing is left.
fn sender_of(mail: &InboundMail) -> Option<String> {
    let cleaned: String = mail
        .from
        .as_deref()?
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let cleaned = cleaned.trim();
    (!cleaned.is_empty()).then(|| cut_to_bytes(cleaned, MAX_SENDER_BYTES).to_string())
}

/// Returns the description a mail makes: its plain-text body, else the text of its HTML body,
/// then a `From:` line for `sender`, all within the description cap with the body cut first. The
/// HTML body comes first when `address` prefers it and it holds text, and keeps its line breaks
/// when `address` asks for them.
fn description_of(mail: &InboundMail, address: &InboundAddressRow, sender: Option<&str>) -> String {
    let text = mail.text.as_deref().map(str::trim).unwrap_or_default();
    let from_html = (address.html_over_text || text.is_empty()).then(|| {
        text_of_html(
            mail.html.as_deref().unwrap_or_default(),
            address.html_line_breaks,
        )
    });
    let body = match from_html {
        Some(html) if !html.is_empty() => html,
        _ => text.to_string(),
    };
    let cap = limit_of(TextCap::DESCRIPTION);
    let Some(sender) = sender else {
        return cut_to_bytes(&body, cap).to_string();
    };
    let line = format!("From: {sender}");
    let gap = if body.is_empty() { "" } else { "\n\n" };
    let room = cap.saturating_sub(gap.len() + line.len());
    format!("{}{gap}{line}", cut_to_bytes(&body, room))
}

/// Returns the request body of an inbound post, refusing with a 413 one past
/// [`MAX_INBOUND_BODY_BYTES`], by its declared length before any byte is read and by the bytes
/// read when it declares none.
async fn read_capped(headers: &HeaderMap, body: Body) -> Result<Bytes, AppError> {
    let too_large = || {
        AppError::with_status(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("the request body is over its limit of {MAX_INBOUND_BODY_BYTES} bytes"),
        )
    };
    let declared = headers
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok());
    if declared.is_some_and(|length| length > MAX_INBOUND_BODY_BYTES) {
        return Err(too_large());
    }
    axum::body::to_bytes(body, MAX_INBOUND_BODY_BYTES)
        .await
        .map_err(|_| too_large())
}

/// Turns one forwarded mail into a task in the column its inbound address names. The secret in the
/// path is the only credential: a miss is answered like any unknown route, and posts that miss are
/// limited per client address, while the posts of one address are limited by its own bucket.
#[utoipa::path(
    post,
    path = "/api/inbound/{address}",
    operation_id = "receive_inbound_mail",
    tag = "Inbound",
    params(("address" = String, Path, description = "The inbound address, as the create or rotate response returned it")),
    request_body = InboundMail,
    responses(
        (status = 201, description = "The mail became a task, with `wip_warning` when it went over a limit on a board whose limit mode is `warn`", body = ReceivedMail),
        (status = 400, description = "The body is not a JSON object of the mail fields"),
        (status = 404, description = "No inbound address has this address, which is also the answer for a rotated or deleted one"),
        (status = 409, description = "`quota_exceeded`: the owner's board or storage quota is full. `wip_limit_reached`: the column or its limit group is at its WIP limit, the board's limit mode is `refuse` and `force` is not true"),
        (status = 413, description = "The body is over 8 MiB, and nothing was created"),
        (status = 415, description = "The body is not `application/json`"),
        (status = 422, description = "`column_rule`: the column's entry rules refuse the task"),
        (status = 429, description = "`rate_limited`: the address or the client sent too many posts (wait `Retry-After` seconds)"),
        (status = 503, description = "`busy`: no upload slot freed up in time, and nothing was created"),
        (status = 507, description = "`storage_full`: the database or its disk is full"),
    ),
    security(()),
)]
pub(crate) async fn receive_inbound_mail(
    State(state): State<AppState>,
    public: PublicDb,
    client: ClientIp,
    uri: Uri,
    Path(address): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, AppError> {
    let grant = if address.len() > MAX_ADDRESS_BYTES {
        None
    } else {
        public.inbound_grant(&address).map_err(AppError::from)?
    };
    let Some(grant) = grant else {
        return Ok(
            match state.limits.check_ip(IpScope::InboundMiss, client.0) {
                Ok(()) => api_error::route_not_found(uri).await,
                Err(refusal) => rate_limited_response(refusal),
            },
        );
    };
    if let Err(refusal) = state.limits.check_inbound(&grant.row().id) {
        return Ok(rate_limited_response(refusal));
    }
    let account = public.inbound_account(&grant);
    let slot = match Slot::Upload(account.account_id().as_str())
        .acquire(&state)
        .await
    {
        Ok(slot) => slot,
        Err(busy) => return Ok(*busy),
    };
    let mail = read_mail(&headers, body).await?;
    let Some(column) = account
        .column(&grant.row().column_id)
        .map_err(AppError::from)?
    else {
        return Ok(api_error::route_not_found(uri).await);
    };
    let attachment_limit = if mail.attachments.is_empty() {
        0
    } else {
        account.max_attachment_bytes().map_err(AppError::from)?
    };
    let (row, placement) = mail_task(&account, &column, grant.row(), &mail)?;
    let created = account
        .insert_task_checked(
            &column,
            row,
            placement,
            WipCheck::forcing(mail.force),
            email_actor(),
        )
        .map_err(AppError::from)?
        .map_err(AppError::bad_request)?;
    if !mail.attachments.is_empty()
        && let Some(task) = account.task(&created.id).map_err(AppError::from)?
    {
        for file in &mail.attachments {
            store_attachment(&account, &task, grant.row(), file, attachment_limit);
        }
    }
    drop(slot);
    let received = ReceivedMail {
        task_id: created.id,
        wip_warning: created.over.map(WipWarning::from),
    };
    Ok((StatusCode::CREATED, Json(received)).into_response())
}

/// Returns whether `name` matches `pattern`, ignoring ASCII case, where `*` stands for any run of
/// characters and no other character is special. A pattern full of `*` cannot take exponential
/// time.
fn name_matches(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().map(|c| c.to_ascii_lowercase()).collect();
    let name: Vec<char> = name.chars().map(|c| c.to_ascii_lowercase()).collect();
    let (mut at_pattern, mut at_name) = (0, 0);
    let mut resume: Option<(usize, usize)> = None;
    while at_name < name.len() {
        match pattern.get(at_pattern) {
            Some('*') => {
                resume = Some((at_pattern, at_name));
                at_pattern += 1;
            }
            Some(c) if *c == name[at_name] => {
                at_pattern += 1;
                at_name += 1;
            }
            _ => {
                let Some((star, from)) = resume else {
                    return false;
                };
                resume = Some((star, from + 1));
                at_pattern = star + 1;
                at_name = from + 1;
            }
        }
    }
    pattern[at_pattern..].iter().all(|c| *c == '*')
}

/// Returns whether `address` takes a file called `name`: its allow list is empty or has a pattern
/// that matches, and no pattern of its deny list matches.
fn attachment_wanted(address: &InboundAddressRow, name: &str) -> bool {
    let matches = |patterns: &[String]| patterns.iter().any(|pattern| name_matches(pattern, name));
    (address.attachment_allow.is_empty() || matches(&address.attachment_allow))
        && !matches(&address.attachment_deny)
}

/// Stores `file` on `task` and returns it, or returns [`None`] and stores nothing when the file has
/// no usable name, is filtered out by `address`, does not decode, is over `limit` or the JSON
/// upload limit, or is refused by the task's attachment room or the store. The task exists
/// already, so a refusal never fails the mail.
fn store_attachment(
    account: &AccountDb,
    task: &OwnedTask,
    address: &InboundAddressRow,
    file: &InboundAttachment,
    limit: u64,
) -> Option<TaskAttachment> {
    let (name, mime) = upload_identity(file.name.as_deref()?, file.content_type.as_deref()).ok()?;
    if !attachment_wanted(address, &name) {
        return None;
    }
    let bytes = decode_json_file(file.content.as_deref()?, limit).ok()?;
    account
        .check_attachment_room(task, &name, bytes.len() as u64)
        .ok()?;
    account
        .add_attachment(task, &name, &mime, &bytes, email_actor())
        .ok()
        .flatten()
}

/// Reads the body of a forwarded mail, which must be `application/json` and is read up to 8 MiB.
async fn read_mail(headers: &HeaderMap, body: Body) -> Result<InboundMail, AppError> {
    let is_json = headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.to_ascii_lowercase().contains("application/json"));
    if !is_json {
        return Err(AppError::with_status(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "the body must be application/json".to_string(),
        ));
    }
    let bytes = read_capped(headers, body).await?;
    serde_json::from_slice(&bytes)
        .map_err(|error| AppError::bad_request(format!("invalid JSON: {error}")))
}

/// Returns the row of the task `mail` makes in `column` and the place it goes, with the board's
/// field defaults, default members, the presets of `address` that the board still has and the
/// column's entry rules applied.
fn mail_task(
    account: &AccountDb,
    column: &OwnedColumn,
    address: &InboundAddressRow,
    mail: &InboundMail,
) -> Result<(TaskRow, NewTaskPlacement), AppError> {
    let board_id = column.row().board_id.clone();
    let swimlane_id = first_open_swimlane(account, &board_id)?;
    let preset_color = match address.color_id.as_deref() {
        Some(id) => account
            .color(id)
            .map_err(AppError::from)?
            .filter(|color| color.row().board_id == board_id),
        None => None,
    };
    let (size, color_id) = new_task_color(
        account,
        &board_id,
        preset_color.as_ref().map(|color| color.row().id.as_str()),
        None,
    )?;
    let placement = new_task_placement(account, &board_id)?;
    let mut row = AccountDb::new_task_row(
        column,
        swimlane_id.as_deref(),
        &task_name(mail.subject.as_deref()),
        size,
        color_id.as_deref(),
    );
    let sender = address.add_sender.then(|| sender_of(mail)).flatten();
    row.description = description_of(mail, address, sender.as_deref());
    for def in account.list_fields(&board_id).map_err(AppError::from)? {
        if let Some(default) = def.default {
            row.fields.entry(def.key).or_insert(default);
        }
    }
    apply_default_members(account, &board_id, &mut row)?;
    apply_member_preset(account, address, &mut row);
    if !address.labels.is_empty() {
        let held = account.board_labels(&board_id).map_err(AppError::from)?;
        row.labels = address
            .labels
            .iter()
            .filter(|label| held.contains(label))
            .cloned()
            .collect();
    }
    row.subtasks = address
        .subtasks
        .iter()
        .map(|name| Subtask {
            id: Uuid::new_v4().to_string(),
            name: name.clone(),
            done: false,
            due_at: None,
            member_ids: Vec::new(),
        })
        .collect();
    ensure_entry_allowed(account, column.row(), &board_id, &row)?;
    push_column_event(
        &mut row,
        HistoryKind::Created,
        format!("Task created in {}", column.row().name),
        email_actor(),
        Some(&column.row().id),
    );
    Ok((row, placement))
}

/// Adds the member preset of `address` to the members of `row` when the account still accepts it.
fn apply_member_preset(account: &AccountDb, address: &InboundAddressRow, row: &mut TaskRow) {
    let Some(member) = &address.member_id else {
        return;
    };
    if check_members(account, slice::from_ref(member)).is_err() {
        return;
    }
    let mut members = row.member_ids.clone();
    if !members.contains(member) {
        members.push(member.clone());
    }
    row.set_members(members);
}

/// Returns the actor that records a forwarded mail's changes, the server's `email` actor.
#[must_use]
fn email_actor() -> Actor<'static> {
    Actor {
        name: "email",
        token_name: None,
        kind: ActorKind::System,
        parent_token: None,
        role_id: None,
        role_name: None,
        label: None,
    }
}

/// Returns the most a text cap allows.
fn limit_of(cap: TextCap) -> usize {
    match cap.cap {
        Cap::Chars(max) | Cap::Bytes(max) | Cap::Items(max) => max,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, NewInbound};

    #[test]
    fn mail_task_should_use_the_board_default_color_when_the_preset_color_is_gone() {
        // Open a database with a board, a mail column and an address
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("inbound.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let admin = db.create_user("admin").expect("admin");
        let board = db.create_board(&admin, "Mail").expect("board");
        let column_id = db.create_column(&board, "Inbox", None).expect("column");
        let issued = db
            .create_inbound(NewInbound {
                board_id: board.clone(),
                name: "Mail".to_string(),
                prefix: String::new(),
                column_id: column_id.clone(),
            })
            .expect("address");

        // Find the board's default color and a color of another board
        let account = db.account(&admin);
        let column = account.column(&column_id).expect("read").expect("column");
        let default = db
            .default_color(&board)
            .expect("colors")
            .expect("a default color");
        let elsewhere = db.create_board(&admin, "Elsewhere").expect("board");
        let foreign = db.list_colors(&elsewhere).expect("colors")[0].id.clone();
        let mut address = issued.row;

        // A deleted color and a color of another board both give the default color
        for gone in ["deleted-color", foreign.as_str()] {
            address.color_id = Some(gone.to_string());
            let made = mail_task(&account, &column, &address, &InboundMail::default());
            let Ok((row, _)) = made else {
                panic!("a stale preset stopped the mail: {gone}");
            };
            assert_eq!(row.color_id.as_deref(), Some(default.id.as_str()), "{gone}");
        }
    }

    #[test]
    fn name_matches_should_match_wildcards_case_insensitively() {
        // A star stands for any run of characters, the empty run included
        assert!(name_matches("*.pdf", "report.pdf"));
        assert!(name_matches("report-*", "report-"));
        assert!(name_matches("a*b*c", "a--b--c"));
        assert!(name_matches("a*b*c", "abc"));
        assert!(!name_matches("a*b*c", "a--c--b"));
        assert!(!name_matches("*.pdf", "report.pdf.exe"));

        // Case never matters, and no other character is special
        assert!(name_matches("*.PDF", "Report.pdf"));
        assert!(name_matches("report.PDF", "REPORT.pdf"));
        assert!(!name_matches("report.pdf", "reportxpdf"));
        assert!(!name_matches("a?c", "abc"));
        assert!(name_matches("a?c", "a?c"));
        assert!(!name_matches("[a]", "a"));

        // A pattern of stars alone matches any name, and a literal one only itself
        assert!(name_matches("*", "anything.bin"));
        assert!(name_matches("***", ""));
        assert!(name_matches("exact.txt", "exact.txt"));
        assert!(!name_matches("exact.txt", "exact.txt2"));
        assert!(!name_matches("", "a"));

        // A pattern full of stars that cannot match gives up at once
        let pattern = format!("{}b", "a*".repeat(50));
        let name = "a".repeat(250);
        assert!(!name_matches(&pattern, &name));
    }

    #[test]
    fn attachment_wanted_should_take_the_allow_list_then_drop_the_deny_list() {
        // Open a database with an address that has no patterns
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("inbound.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let admin = db.create_user("admin").expect("admin");
        let board = db.create_board(&admin, "Mail").expect("board");
        let column_id = db.create_column(&board, "Inbox", None).expect("column");
        let issued = db
            .create_inbound(NewInbound {
                board_id: board,
                name: "Mail".to_string(),
                prefix: String::new(),
                column_id,
            })
            .expect("address");
        let mut address = issued.row;
        assert!(attachment_wanted(&address, "any.bin"));

        // The deny list drops a match, and the allow list then keeps only its matches
        address.attachment_deny = vec!["*.EXE".to_string()];
        assert!(!attachment_wanted(&address, "run.exe"));
        assert!(attachment_wanted(&address, "run.txt"));
        address.attachment_allow = vec!["*.pdf".to_string(), "report-*".to_string()];
        assert!(attachment_wanted(&address, "a.PDF"));
        assert!(attachment_wanted(&address, "report-1.txt"));
        assert!(!attachment_wanted(&address, "notes.txt"));

        address.attachment_deny = vec!["*secret*".to_string()];
        assert!(!attachment_wanted(&address, "secret.pdf"));
    }
}
