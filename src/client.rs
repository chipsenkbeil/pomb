use std::fmt;
use std::io::ErrorKind;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use ureq::http::header::RETRY_AFTER;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::routes::IF_OWNER_FENCE;

/// Longest JSON body the client reads, in bytes.
const MAX_BODY_BYTES: u64 = 64 * 1024 * 1024;

/// Longest connect wait, in seconds.
const CONNECT_TIMEOUT_SECS: u64 = 10;

/// Longest whole request, in seconds.
const TOTAL_TIMEOUT_SECS: u64 = 30;

/// Smallest status code that counts as the server refusing the request.
const FIRST_ERROR_STATUS: u16 = 400;

/// Most characters of a non-JSON error body the error text keeps.
const MAX_ERROR_CHARS: usize = 200;

/// Content type of a request whose body is a file.
const OCTET_STREAM: &str = "application/octet-stream";

/// What replaces the API token wherever it would reach an error text.
const REDACTED: &str = "***";

/// Environment variable naming the server, such as `http://127.0.0.1:3000`.
const URL_VAR: &str = "POMB_URL";

/// Environment variable holding the API token.
const TOKEN_VAR: &str = "POMB_API_TOKEN";

/// How long a request may wait.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Longest wait to connect.
    pub connect: Duration,
    /// Longest one request may take in all.
    pub total: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(CONNECT_TIMEOUT_SECS),
            total: Duration::from_secs(TOTAL_TIMEOUT_SECS),
        }
    }
}

/// What went wrong with a request.
#[derive(Debug)]
pub enum Kind {
    /// When the server refused with a status of 400 or more.
    Refused {
        /// The status of the refusal.
        status: u16,
        /// The error body as sent, with a string `code` (null when it sent none) and a string
        /// `message` in it, and the token replaced.
        body: Map<String, Value>,
        /// The seconds `Retry-After` asked for, when it held whole seconds.
        retry_after: Option<u64>,
    },
    /// When nothing was sent, as the host is unknown or the connection was refused.
    Unreachable,
    /// When the request or the answer failed on the way, so the server may have received it.
    NoAnswer,
    /// When a time limit ran out, so the server may have received the request.
    Timeout,
    /// When the server answered with a status below 400 and a body that is not the expected
    /// JSON, so a write may have been applied.
    Unreadable {
        /// The status of the answer.
        status: u16,
    },
}

/// A request that did not end in the answer it asked for.
#[derive(Debug)]
pub struct Failure {
    /// What went wrong.
    kind: Kind,
    /// The one line that says it, with the token replaced.
    text: String,
}

impl Failure {
    /// Returns what went wrong.
    #[must_use]
    pub fn kind(&self) -> &Kind {
        &self.kind
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for Failure {}

/// A blocking client of a running Pomb server, signed in with an API token.
pub struct Client {
    /// The agent that holds the timeouts and the TLS setup.
    agent: ureq::Agent,
    /// Address of the server, without a trailing slash.
    base: String,
    /// The API token, sent as a Bearer header and never printed.
    token: String,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

impl Client {
    /// Reads `POMB_URL`, `None` when it is unset.
    #[must_use]
    pub fn url_from_env() -> Option<String> {
        std::env::var(URL_VAR).ok()
    }

    /// Reads `POMB_API_TOKEN`, `None` when it is unset.
    #[must_use]
    pub fn token_from_env() -> Option<String> {
        std::env::var(TOKEN_VAR).ok()
    }

    /// Builds a client from the values of `POMB_URL` and of the token, which is `POMB_API_TOKEN`
    /// or, under `--token-stdin`, the first line of stdin. `None` stands for an unset value.
    ///
    /// # Errors
    ///
    /// Returns an error naming the variable that is unset or empty.
    pub fn from_vars(url: Option<String>, token: Option<String>) -> anyhow::Result<Self> {
        let Some(url) = url.filter(|url| !url.is_empty()) else {
            return Err(anyhow::anyhow!("{URL_VAR} is not set"));
        };
        let Some(token) = token.filter(|token| !token.is_empty()) else {
            return Err(anyhow::anyhow!("{TOKEN_VAR} is not set"));
        };
        Ok(Self::new(&url, token, Limits::default()))
    }

    /// Builds a client of the server at `url` that signs in with `token` and waits as `limits`
    /// say.
    pub fn new(url: &str, token: String, limits: Limits) -> Self {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(Arc::new(rustls_graviola::default_provider()))
            .root_certs(RootCerts::WebPki)
            .build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_connect(Some(limits.connect))
            .timeout_global(Some(limits.total))
            .http_status_as_error(false)
            .max_redirects(0)
            .build()
            .new_agent();
        Self {
            agent,
            base: url.trim_end_matches('/').to_string(),
            token,
        }
    }

    /// Requests `path` with GET and reads the JSON answer as a `T`.
    ///
    /// # Errors
    ///
    /// Returns an error if the server cannot be reached, answers with a status of 400 or
    /// more, or sends a body that is not a `T`.
    pub fn get<T: DeserializeOwned>(&self, path: &str) -> anyhow::Result<T> {
        let (url, request) = self.signed(path, |agent, url| agent.get(url));
        self.read(&url, request.call())
    }

    /// Requests `path` with POST and `body` as JSON and reads the JSON answer as a `T`. A
    /// `fence` goes up as `If-Owner-Fence`, and none sends no such header.
    ///
    /// # Errors
    ///
    /// Returns an error if the server cannot be reached, answers with a status of 400 or
    /// more, or sends a body that is not a `T`.
    pub fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        body: &Value,
        fence: Option<u64>,
    ) -> anyhow::Result<T> {
        let (url, request) = self.signed(path, |agent, url| agent.post(url));
        self.read(&url, with_fence(request, fence).send_json(body))
    }

    /// Requests `path` with PATCH and `body` as JSON and reads the JSON answer as a `T`. A
    /// `fence` goes up as `If-Owner-Fence`, and none sends no such header.
    ///
    /// # Errors
    ///
    /// Returns an error if the server cannot be reached, answers with a status of 400 or
    /// more, or sends a body that is not a `T`.
    pub fn patch<T: DeserializeOwned>(
        &self,
        path: &str,
        body: &Value,
        fence: Option<u64>,
    ) -> anyhow::Result<T> {
        let (url, request) = self.signed(path, |agent, url| agent.patch(url));
        self.read(&url, with_fence(request, fence).send_json(body))
    }

    /// Requests `path` with POST, the query `query` and `bytes` as an `application/octet-stream`
    /// body, and reads the JSON answer as a `T`.
    ///
    /// # Errors
    ///
    /// Returns an error if the server cannot be reached, answers with a status of 400 or
    /// more, or sends a body that is not a `T`.
    pub fn post_bytes<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        bytes: &[u8],
    ) -> anyhow::Result<T> {
        let (url, request) = self.signed(path, |agent, url| agent.post(url));
        let request = request
            .query_pairs(query.iter().copied())
            .content_type(OCTET_STREAM);
        self.read(&url, request.send(bytes))
    }

    /// Returns the address of `path` on the server and the request that `start` makes to it, with
    /// the Bearer header set.
    fn signed<B>(
        &self,
        path: &str,
        start: impl FnOnce(&ureq::Agent, &str) -> ureq::RequestBuilder<B>,
    ) -> (String, ureq::RequestBuilder<B>) {
        let url = format!("{}{path}", self.base);
        let request =
            start(&self.agent, &url).header("Authorization", format!("Bearer {}", self.token));
        (url, request)
    }

    /// Turns the outcome of a request to `url` into a `T`, or into the server's reason.
    fn read<T: DeserializeOwned>(
        &self,
        url: &str,
        outcome: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> anyhow::Result<T> {
        let mut response = outcome
            .map_err(|err| {
                self.failure(
                    transport_kind(&err),
                    format!("request to {url} failed: {err}"),
                )
            })
            .context("Failed to send the request")?;
        let status = response.status().as_u16();
        if status >= FIRST_ERROR_STATUS {
            let retry_after = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(whole_seconds);
            let body = response.body_mut().read_to_string().unwrap_or_default();
            return Err(self.refusal(status, &body, retry_after).into());
        }
        response
            .body_mut()
            .with_config()
            .limit(MAX_BODY_BYTES)
            .read_json()
            .map_err(|err| {
                let text = format!("pomb sent an answer to {url} that cannot be read: {err}");
                anyhow::Error::from(self.failure(body_kind(err, status), text))
            })
    }

    /// Wraps `text` in a failure of `kind` with the token replaced.
    #[must_use]
    fn failure(&self, kind: Kind, text: String) -> Failure {
        Failure {
            kind,
            text: text.replace(&self.token, REDACTED),
        }
    }

    /// The failure of a refusal with `status` and the raw `body`, with the token replaced.
    #[must_use]
    fn refusal(&self, status: u16, body: &str, retry_after: Option<u64>) -> Failure {
        let body = body.replace(&self.token, REDACTED);
        let mut fields = match serde_json::from_str::<Value>(&body) {
            Ok(Value::Object(fields)) => fields,
            _ => Map::new(),
        };
        let message = error_message(&fields, &body);
        fields.insert("message".to_string(), Value::String(message.clone()));
        if !fields.get("code").is_some_and(Value::is_string) {
            fields.insert("code".to_string(), Value::Null);
        }
        Failure {
            kind: Kind::Refused {
                status,
                body: fields,
                retry_after,
            },
            text: format!("pomb answered {status}: {message}"),
        }
    }
}

/// Returns `request` with `fence` as its `If-Owner-Fence` header, or untouched when there is none.
fn with_fence<B>(request: ureq::RequestBuilder<B>, fence: Option<u64>) -> ureq::RequestBuilder<B> {
    match fence {
        Some(fence) => request.header(IF_OWNER_FENCE, fence.to_string()),
        None => request,
    }
}

/// Sorts a transport failure by whether the request can have reached the server.
#[must_use]
fn transport_kind(err: &ureq::Error) -> Kind {
    match err {
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => Kind::Unreachable,
        ureq::Error::Io(io) if io.kind() == ErrorKind::ConnectionRefused => Kind::Unreachable,
        ureq::Error::Timeout(_) => Kind::Timeout,
        _ => Kind::NoAnswer,
    }
}

/// Sorts a failure to read the body of an answer with `status`: a limit or a dropped connection
/// is a timeout or no answer, and only a body that is not the JSON expected is unreadable.
#[must_use]
fn body_kind(err: ureq::Error, status: u16) -> Kind {
    let io = match err {
        ureq::Error::Timeout(_) => return Kind::Timeout,
        ureq::Error::Io(io) => io,
        ureq::Error::Json(json) if json.is_io() => std::io::Error::from(json),
        _ => return Kind::Unreadable { status },
    };
    if io.kind() == ErrorKind::TimedOut {
        Kind::Timeout
    } else {
        Kind::NoAnswer
    }
}

/// The seconds in a `Retry-After` value that holds only digits, never an HTTP date.
#[must_use]
fn whole_seconds(value: &str) -> Option<u64> {
    let value = value.trim();
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

/// The string `message` of a JSON error body, else the start of the body, else `no message`.
#[must_use]
fn error_message(fields: &Map<String, Value>, body: &str) -> String {
    let message = fields
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_string);
    let text = message.unwrap_or_else(|| body.trim().chars().take(MAX_ERROR_CHARS).collect());
    if text.is_empty() {
        "no message".to_string()
    } else {
        text
    }
}

#[cfg(test)]
mod tests;
