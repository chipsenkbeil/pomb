mod jobs;

use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{fmt, io, thread};

pub use jobs::{AiJobs, CARD_COOLDOWN, JobSlot, Phase, REVIEWS_PER_HOUR, Turned, Work};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use ureq::http::{Response, Uri};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::{Agent, Body};

/// Longest wait to connect to the endpoint.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// Longest one call may take in all, from connecting to the last response byte.
const TOTAL_TIMEOUT: Duration = Duration::from_secs(300);

/// Most response bytes read before the call fails.
const MAX_RESPONSE_BYTES: u64 = 256 * 1024;

/// Most tokens a reply may hold, reasoning included.
const MAX_TOKENS: u32 = 12_000;

/// Sampling temperature of every call.
const TEMPERATURE: f64 = 0.2;

/// Longest the GPU wait holds while a busy model is loaded.
pub const GPU_WAIT: Duration = Duration::from_secs(600);

/// How often the GPU wait looks at the loaded models.
pub const GPU_POLL: Duration = Duration::from_secs(15);

/// Marker that opens a reasoning block a model may put in its content.
const THINK_OPEN: &str = "<think>";

/// Marker that closes a reasoning block.
const THINK_CLOSE: &str = "</think>";

/// Marker that opens and closes a fenced code block.
const FENCE: &str = "```";

/// What is wrong with the AI endpoint URL.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AiUrlProblem {
    /// When the URL does not start with http:// or https://.
    Scheme,
    /// When the URL has an empty host.
    NoHost,
    /// When the URL contains user information.
    Userinfo,
    /// When the URL has a query.
    Query,
    /// When the URL does not parse.
    Invalid,
}

impl fmt::Display for AiUrlProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scheme => f.write_str("the URL does not start with http:// or https://"),
            Self::NoHost => f.write_str("the URL has an empty host"),
            Self::Userinfo => f.write_str("the URL contains user information"),
            Self::Query => f.write_str("the URL has a query"),
            Self::Invalid => f.write_str("the URL does not parse"),
        }
    }
}

impl std::error::Error for AiUrlProblem {}

/// Why a call to the model, or a reading of its content, failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AiError {
    /// When the call outlasted its total timeout.
    Timeout,
    /// When the response outgrew its size cap.
    TooLarge,
    /// When the endpoint answered with a redirect, which is never followed.
    Redirected(u16),
    /// When the endpoint answered with a status other than success.
    Status(u16),
    /// When the call failed before an answer, for the reason given.
    Transport(String),
    /// When the body is not a chat completion.
    BadReply,
    /// When the reply carries no content.
    EmptyContent,
    /// When a busy model was still loaded at the end of the wait, named here.
    Busy(String),
    /// When the content holds no JSON object.
    NoObject,
    /// When the content holds more than one JSON object.
    ManyObjects,
    /// When the content holds text that is not exactly one JSON object.
    BadObject,
}

impl fmt::Display for AiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout => f.write_str("the model did not answer in time"),
            Self::TooLarge => f.write_str("the reply is larger than the size cap"),
            Self::Redirected(status) => write!(
                f,
                "the endpoint answered with a redirect ({status}), which is never followed"
            ),
            Self::Status(status) => write!(f, "the endpoint answered with status {status}"),
            Self::Transport(why) => write!(f, "the call failed: {why}"),
            Self::BadReply => f.write_str("the reply is not a chat completion"),
            Self::EmptyContent => f.write_str("the reply holds no content"),
            Self::Busy(model) => write!(f, "the GPU stayed busy with the model {model}"),
            Self::NoObject => f.write_str("the content holds no JSON object"),
            Self::ManyObjects => f.write_str("the content holds more than one JSON object"),
            Self::BadObject => f.write_str("the content is not exactly one JSON object"),
        }
    }
}

impl std::error::Error for AiError {}

impl From<ureq::Error> for AiError {
    fn from(error: ureq::Error) -> Self {
        match error {
            ureq::Error::Timeout(_) => Self::Timeout,
            ureq::Error::BodyExceedsLimit(_) => Self::TooLarge,
            ureq::Error::Io(ref cause) if cause.kind() == io::ErrorKind::TimedOut => Self::Timeout,
            other => Self::Transport(other.to_string()),
        }
    }
}

/// Who wrote a chat message.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
}

/// One message of the chat the model is asked to continue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Message {
    /// Who wrote the message.
    pub role: Role,
    /// What the message says.
    pub content: String,
}

/// What the model answered, without its reasoning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    /// The reply's content.
    pub content: String,
    /// The model id the endpoint reported.
    pub model: String,
    /// Tokens the prompt took.
    pub prompt_tokens: u64,
    /// Tokens the reply took, reasoning included.
    pub completion_tokens: u64,
}

/// The bounds of one call.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Longest wait to connect.
    pub connect: Duration,
    /// Longest one call may take in all.
    pub total: Duration,
    /// Most response bytes read.
    pub max_response_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            connect: CONNECT_TIMEOUT,
            total: TOTAL_TIMEOUT,
            max_response_bytes: MAX_RESPONSE_BYTES,
        }
    }
}

/// The part of a chat completion that is read.
#[derive(Deserialize)]
struct Completion {
    /// The answers, of which the first counts.
    choices: Vec<Choice>,
    /// The model id the endpoint reports.
    #[serde(default)]
    model: String,
    /// The token counts.
    #[serde(default)]
    usage: Usage,
}

/// One answer of a completion.
#[derive(Deserialize)]
struct Choice {
    /// The answer's message.
    message: ChoiceMessage,
}

/// The message of an answer, whose reasoning is never read.
#[derive(Deserialize)]
struct ChoiceMessage {
    /// The content, which a model that ran out of tokens while reasoning leaves empty.
    content: Option<String>,
}

/// The token counts of a completion.
#[derive(Default, Deserialize)]
struct Usage {
    /// Tokens the prompt took.
    #[serde(default)]
    prompt_tokens: u64,
    /// Tokens the reply took.
    #[serde(default)]
    completion_tokens: u64,
}

/// The models the endpoint has loaded.
#[derive(Deserialize)]
struct Running {
    /// One entry for each loaded model.
    #[serde(default)]
    running: Vec<Loaded>,
}

/// A model the endpoint has loaded.
#[derive(Deserialize)]
struct Loaded {
    /// The model's id.
    model: String,
}

/// Calls an OpenAI-compatible endpoint that the owner configured. It follows no redirect, uses no
/// proxy and never logs a prompt or a reply.
#[derive(Clone, Debug)]
pub struct AiClient {
    /// The agent that sends the calls.
    agent: Agent,
    /// The endpoint's base URL without a trailing slash.
    base: String,
    /// The scheme and authority of the endpoint, where `/running` lives.
    origin: String,
    /// The endpoint's host.
    host: String,
    /// The endpoint's port, when the URL names one.
    port: Option<u16>,
    /// The model every call names.
    model: String,
    /// Models whose presence makes [`AiClient::wait_for_gpu`] hold.
    busy: Vec<String>,
    /// The bounds of each call.
    limits: Limits,
}

/// Builds the agent that sends the calls: no proxy, no redirects, no idle connections, and each
/// call cut off after the total timeout.
#[must_use]
fn build_agent(limits: Limits) -> Agent {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(rustls_graviola::default_provider()))
        .root_certs(RootCerts::WebPki)
        .build();
    let config = Agent::config_builder()
        .tls_config(tls)
        .proxy(None)
        .timeout_connect(Some(limits.connect))
        .timeout_global(Some(limits.total))
        .http_status_as_error(false)
        .max_redirects(0)
        .max_idle_connections(0)
        .build();
    Agent::new_with_config(config)
}

/// Returns `response` when it is a success, and the error for a redirect or any other status.
fn accepted(response: Result<Response<Body>, ureq::Error>) -> Result<Response<Body>, AiError> {
    let response = response?;
    match response.status().as_u16() {
        200..300 => Ok(response),
        status @ 300..400 => Err(AiError::Redirected(status)),
        status => Err(AiError::Status(status)),
    }
}

impl AiClient {
    /// Returns the client for `url`, or none when no URL is set, which leaves no way to make a
    /// call.
    ///
    /// # Errors
    ///
    /// Returns the problem when `url` is not an http or https URL with a host.
    pub fn from_config(
        url: Option<&str>,
        model: &str,
        busy: &[String],
    ) -> Result<Option<Self>, AiUrlProblem> {
        let Some(url) = url.map(str::trim).filter(|url| !url.is_empty()) else {
            return Ok(None);
        };
        Self::new(url, model, busy, Limits::default()).map(Some)
    }

    /// Returns the client for `url` with `limits` as the bounds of its calls.
    ///
    /// # Errors
    ///
    /// Returns the problem when `url` is not an http or https URL with a host.
    pub fn new(
        url: &str,
        model: &str,
        busy: &[String],
        limits: Limits,
    ) -> Result<Self, AiUrlProblem> {
        // Take the scheme and refuse a missing host before parsing
        let lower = url.to_ascii_lowercase();
        let (scheme, rest) = lower
            .strip_prefix("https://")
            .map(|rest| ("https", rest))
            .or_else(|| lower.strip_prefix("http://").map(|rest| ("http", rest)))
            .ok_or(AiUrlProblem::Scheme)?;
        let named = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if named.is_empty() || named.starts_with(':') {
            return Err(AiUrlProblem::NoHost);
        }

        // Refuse user information, a bad port and a query in the parsed URL
        let uri: Uri = url.parse().map_err(|_| AiUrlProblem::Invalid)?;
        let authority = uri.authority().ok_or(AiUrlProblem::NoHost)?;
        if authority.as_str().contains('@') {
            return Err(AiUrlProblem::Userinfo);
        }
        let port = authority
            .as_str()
            .rsplit_once(':')
            .map(|(_, port)| port)
            .filter(|port| !port.contains(']'));
        if port.is_some_and(|port| port.parse::<u16>().is_err()) {
            return Err(AiUrlProblem::Invalid);
        }
        if uri.query().is_some() {
            return Err(AiUrlProblem::Query);
        }
        if authority.host().is_empty() {
            return Err(AiUrlProblem::NoHost);
        }

        // Build the client around the vetted origin
        let origin = format!("{scheme}://{authority}");
        Ok(Self {
            agent: build_agent(limits),
            base: format!("{origin}{}", uri.path().trim_end_matches('/')),
            origin,
            host: authority.host().to_string(),
            port: authority.port_u16(),
            model: model.trim().to_string(),
            busy: busy
                .iter()
                .map(|name| name.trim().to_string())
                .filter(|name| !name.is_empty())
                .collect(),
            limits,
        })
    }

    /// Returns the host the client calls.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Returns the host and the port the client calls, without the scheme, user information, path
    /// or query of its URL.
    #[must_use]
    pub fn endpoint(&self) -> String {
        match self.port {
            Some(port) => format!("{}:{port}", self.host),
            None => self.host.clone(),
        }
    }

    /// Returns the model every call names.
    #[must_use]
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Returns the models whose presence holds a call until the GPU is free.
    #[must_use]
    pub fn busy(&self) -> &[String] {
        &self.busy
    }

    /// Reads at most the size cap of `response`'s body.
    fn read_body(&self, mut response: Response<Body>) -> Result<Vec<u8>, AiError> {
        Ok(response
            .body_mut()
            .with_config()
            .limit(self.limits.max_response_bytes)
            .read_to_vec()?)
    }

    /// Asks the model to continue `messages` and returns its content, without its reasoning.
    ///
    /// # Errors
    ///
    /// Returns the reason when the call times out, the reply outgrows the size cap, the endpoint
    /// redirects or answers with a failing status, or the reply holds no content.
    pub fn complete(&self, messages: &[Message]) -> Result<Reply, AiError> {
        // Post the chat with no tools and no response format
        let body = json!({
            "model": self.model,
            "messages": messages,
            "temperature": TEMPERATURE,
            "max_tokens": MAX_TOKENS,
        });
        let response = accepted(
            self.agent
                .post(format!("{}/chat/completions", self.base))
                .header("User-Agent", "Pomb")
                .send_json(&body),
        )?;

        // Read the capped reply and take only its content
        let bytes = self.read_body(response)?;
        let completion: Completion =
            serde_json::from_slice(&bytes).map_err(|_| AiError::BadReply)?;
        let content = completion
            .choices
            .into_iter()
            .next()
            .ok_or(AiError::BadReply)?
            .message
            .content
            .filter(|content| !content.trim().is_empty())
            .ok_or(AiError::EmptyContent)?;
        Ok(Reply {
            content,
            model: completion.model,
            prompt_tokens: completion.usage.prompt_tokens,
            completion_tokens: completion.usage.completion_tokens,
        })
    }

    /// Returns the first busy model the endpoint has loaded, if there is one. A missing
    /// `/running` route counts as nothing loaded. The call is cut off after `cap`.
    fn loaded_busy_model(&self, cap: Duration) -> Result<Option<String>, AiError> {
        let response = self
            .agent
            .get(format!("{}/running", self.origin))
            .config()
            .timeout_global(Some(cap))
            .build()
            .call();
        if response
            .as_ref()
            .is_ok_and(|response| response.status().as_u16() == 404)
        {
            return Ok(None);
        }
        let bytes = self.read_body(accepted(response)?)?;
        let running: Running = serde_json::from_slice(&bytes).map_err(|_| AiError::BadReply)?;
        Ok(running
            .running
            .into_iter()
            .map(|loaded| loaded.model)
            .find(|model| self.busy.contains(model)))
    }

    /// Holds while the endpoint has a busy model loaded, looking every `poll`, and returns once
    /// none is. With no busy model named it returns at once and makes no call.
    ///
    /// # Errors
    ///
    /// Returns [`AiError::Busy`], naming the model, when one is still loaded after `bound`, and
    /// the call's error when the endpoint cannot be asked.
    pub fn wait_for_gpu(&self, bound: Duration, poll: Duration) -> Result<(), AiError> {
        if self.busy.is_empty() {
            return Ok(());
        }
        let started = Instant::now();
        let mut last: Option<String> = None;
        loop {
            let left = bound.saturating_sub(started.elapsed());
            let cap = left.min(self.limits.total);
            let loaded = match self.loaded_busy_model(cap) {
                Err(AiError::Timeout) if left <= self.limits.total => match last {
                    Some(model) => return Err(AiError::Busy(model)),
                    None => return Err(AiError::Timeout),
                },
                other => other?,
            };
            let Some(model) = loaded else {
                return Ok(());
            };
            if started.elapsed() + poll > bound {
                return Err(AiError::Busy(model));
            }
            last = Some(model);
            thread::sleep(poll);
        }
    }
}

/// Returns `content` without its reasoning blocks. A block that never closes runs to the end, and
/// a closing tag with no opener drops everything before it.
#[must_use]
fn strip_think(content: &str) -> String {
    let mut kept = String::new();
    let mut rest = content;
    while let Some(start) = rest.find(THINK_OPEN) {
        if let Some(stray) = rest[..start].rfind(THINK_CLOSE) {
            kept.clear();
            rest = &rest[stray + THINK_CLOSE.len()..];
            continue;
        }
        kept.push_str(&rest[..start]);
        match rest[start..].find(THINK_CLOSE) {
            Some(end) => rest = &rest[start + end + THINK_CLOSE.len()..],
            None => return kept,
        }
    }
    if let Some(stray) = rest.rfind(THINK_CLOSE) {
        kept.clear();
        rest = &rest[stray + THINK_CLOSE.len()..];
    }
    kept.push_str(rest);
    kept
}

/// Returns the text inside a code fence that wraps all of `text`, or `text` when it has none.
#[must_use]
fn unfence(text: &str) -> &str {
    let Some(inside) = text.strip_prefix(FENCE) else {
        return text;
    };
    let body = inside.split_once('\n').map_or(inside, |(_, after)| after);
    body.trim_end().strip_suffix(FENCE).unwrap_or(body).trim()
}

/// Returns the one JSON object in `content`, bare or inside one code fence, once its reasoning
/// blocks are stripped.
///
/// # Errors
///
/// Returns the reason when the content holds no object, more than one, or text that is not
/// exactly one object.
pub fn extract_object(content: &str) -> Result<Map<String, Value>, AiError> {
    let visible = strip_think(content);
    let body = unfence(visible.trim());
    if !body.contains('{') {
        return Err(AiError::NoObject);
    }
    let mut values = serde_json::Deserializer::from_str(body).into_iter::<Value>();
    let first = values
        .next()
        .ok_or(AiError::NoObject)?
        .map_err(|_| AiError::BadObject)?;
    match values.next() {
        None => {}
        Some(Ok(_)) => return Err(AiError::ManyObjects),
        Some(Err(_)) => return Err(AiError::BadObject),
    }
    match first {
        Value::Object(object) => Ok(object),
        _ => Err(AiError::BadObject),
    }
}

#[cfg(test)]
pub(crate) mod tests;
