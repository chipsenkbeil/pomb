//! Sign-in modes, session cookies, API tokens, and the auth middleware.
//!
//! Two browser sign-in modes. Under `--auth none` the server listens on loopback
//! only and every browser request is the owner's. Under `--auth passkey` each
//! account signs in with a passkey, and the browser carries a random session
//! token in an HttpOnly cookie that is looked up in the `sessions` table on
//! each request. `--mode multi` needs passkeys, since it serves several
//! accounts. In both modes agents and scripts
//! authenticate with a named API token instead: `Authorization: Bearer
//! pomb_...`, looked up by the SHA-256 of the token in the `token_ids_by_hash` index of the
//! `api_tokens` table (or the `POMB_BOOTSTRAP_TOKEN` env var for headless bootstrap).

use std::collections::BTreeSet;
use std::fmt;
use std::net::IpAddr;

use axum::extract::{MatchedPath, Request, State};
use axum::http::header::{AUTHORIZATION, COOKIE, HOST, SET_COOKIE, USER_AGENT};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::{Rng, RngCore, thread_rng};
use sha2::{Digest, Sha256};

use crate::AppState;
use crate::api_error::{ErrorCode, coded_response, permission_denied};
use crate::db::PublicDb;
use crate::limit::{
    ClientIp, CredentialKey, Metered, Quota, Refusal, TrustProxy, rate_limited_response,
};
use crate::models::{
    API_TOKEN_ACTOR, AccountId, AccountRole, AccountStatus, Actor, ActorKind, ApiTokenRecord,
    AuthScope, BoardAccess, BoardRole, Hours, InstanceMode, ParentToken, RecoveryCodeRow,
    RoleStamp, UserRow, WriterKind,
};
use crate::passkey::RelyingParty;
use crate::permissions::{ALL_PRESET, Permission, Preset};

/// How a browser signs in, chosen with `--auth`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum AuthMode {
    /// No sign-in: every browser request on loopback is the owner's.
    None,
    /// The owner signs in with a passkey.
    Passkey,
}

/// Whether the operator chose the sign-in mode or left it at its default.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AuthChoice {
    /// `--auth` or `POMB_AUTH` named this mode.
    Chosen(AuthMode),
    /// Neither was given, so the mode is `none`.
    Default,
}

impl fmt::Display for AuthMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::None => "no sign-in",
            Self::Passkey => "passkey sign-in",
        })
    }
}

/// Returns the authority of a normalized `scheme://authority` URL.
fn url_authority(url: &str) -> &str {
    url.split_once("://")
        .map_or(url, |(_, authority)| authority)
}

/// The running sign-in mode, with the passkey relying party when the public URL gives one.
#[derive(Clone, Debug)]
pub enum SignIn {
    /// `--auth none`. A public URL still lets the owner add passkeys for a later passkey start.
    None(Option<RelyingParty>),
    /// `--auth passkey`.
    Passkey(RelyingParty),
}

/// Why the server cannot start in the chosen sign-in mode.
#[derive(Debug, PartialEq, Eq)]
pub enum SignInProblem {
    /// When `--auth none` asked to listen on this address, which is not loopback.
    NotLoopback(String),
    /// When `--auth passkey` has no public URL.
    MissingPublicUrl,
    /// When the public URL cannot be the passkey relying party.
    RelyingParty(String),
    /// When no `--auth` was given while this public URL, whose host is not loopback, was set.
    ImplicitNone(String),
    /// When `--mode multi` has no `--auth passkey`.
    MultiNeedsPasskey,
    /// When `--auth none` runs behind the proxy this `--trust-proxy` names.
    ProxiedNone(TrustProxy),
}

impl fmt::Display for SignInProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotLoopback(host) => write!(
                f,
                "--auth none needs a loopback --host (127.0.0.1, ::1 or localhost), not {host}; \
                 use --auth passkey to listen on other addresses"
            ),
            Self::MissingPublicUrl => f.write_str(
                "--auth passkey needs POMB_PUBLIC_URL (or --public-url), whose host is the \
                 passkey relying party",
            ),
            Self::RelyingParty(problem) => write!(f, "the public URL {problem}"),
            Self::ImplicitNone(url) => write!(
                f,
                "POMB_PUBLIC_URL is {url}, which is not loopback, but no sign-in mode was \
                 chosen: set --auth passkey (POMB_AUTH=passkey), or --auth none \
                 (POMB_AUTH=none) if everyone who can reach that URL is trusted"
            ),
            Self::MultiNeedsPasskey => f.write_str(
                "--mode multi needs --auth passkey (POMB_AUTH=passkey), since each account \
                 signs in with its own passkey",
            ),
            Self::ProxiedNone(proxy) => write!(
                f,
                "--auth none refuses --trust-proxy {}, since everyone the proxy serves would be \
                 the owner: use --auth passkey (POMB_AUTH=passkey), or --trust-proxy none \
                 (POMB_TRUST_PROXY=none) on a server nothing forwards to",
                proxy.as_str()
            ),
        }
    }
}

impl SignIn {
    /// Checks `mode` against the listen `host` and the normalized `public_url`.
    ///
    /// Under `--auth none` a public URL that cannot be a relying party only leaves passkeys
    /// unavailable, since the URL also serves the device-pairing link.
    ///
    /// The default mode also refuses a public URL whose host is not loopback, since a reverse
    /// proxy in front would hand the owner's powers to everyone it serves.
    pub fn new(
        choice: AuthChoice,
        host: &str,
        public_url: Option<&str>,
    ) -> Result<Self, SignInProblem> {
        let mode = match choice {
            AuthChoice::Chosen(mode) => mode,
            AuthChoice::Default => {
                if let Some(url) = public_url
                    && !is_loopback_host(url_authority(url))
                {
                    return Err(SignInProblem::ImplicitNone(url.to_string()));
                }
                AuthMode::None
            }
        };
        match mode {
            AuthMode::None if !is_loopback_host(host) => {
                Err(SignInProblem::NotLoopback(host.to_string()))
            }
            AuthMode::None => Ok(Self::None(
                public_url.and_then(|url| RelyingParty::new(url).ok()),
            )),
            AuthMode::Passkey => {
                let url = public_url.ok_or(SignInProblem::MissingPublicUrl)?;
                RelyingParty::new(url)
                    .map(Self::Passkey)
                    .map_err(SignInProblem::RelyingParty)
            }
        }
    }

    /// Checks that this sign-in can serve an instance in `mode`: multi mode needs passkeys.
    pub fn check_mode(&self, mode: InstanceMode) -> Result<(), SignInProblem> {
        match (mode, self) {
            (InstanceMode::Multi, Self::None(_)) => Err(SignInProblem::MultiNeedsPasskey),
            _ => Ok(()),
        }
    }

    /// Checks that this sign-in can run behind `proxy`: `--auth none` accepts only
    /// [`TrustProxy::None`].
    pub fn check_proxy(&self, proxy: TrustProxy) -> Result<(), SignInProblem> {
        match (self, proxy) {
            (Self::None(_), TrustProxy::Cloudflare | TrustProxy::Forwarded) => {
                Err(SignInProblem::ProxiedNone(proxy))
            }
            _ => Ok(()),
        }
    }

    /// Returns the mode this sign-in runs.
    pub fn mode(&self) -> AuthMode {
        match self {
            Self::None(_) => AuthMode::None,
            Self::Passkey(_) => AuthMode::Passkey,
        }
    }

    /// Returns the passkey relying party, absent under `--auth none` without a public URL.
    pub fn relying_party(&self) -> Option<&RelyingParty> {
        match self {
            Self::None(relying_party) => relying_party.as_ref(),
            Self::Passkey(relying_party) => Some(relying_party),
        }
    }

    /// Returns whether `--auth none` serves a request naming this `Host`: a loopback name, or the
    /// public URL's host. Anything else is a page on another site that resolved its own name to
    /// this loopback address.
    fn serves_host(&self, host: &str) -> bool {
        let name = host_name(host);
        is_loopback_host(name)
            || self
                .relying_party()
                .is_some_and(|relying_party| relying_party.host().eq_ignore_ascii_case(name))
    }
}

/// Seconds a browser keeps the session cookie.
pub const SESSION_MAX_AGE_SECONDS: u32 = 30 * 24 * 60 * 60;

/// Seconds a passkey check keeps a session fresh for the sensitive actions.
pub const REAUTH_WINDOW_SECS: i64 = 300;

/// Username of the owner `--auth none` creates on an instance that has no user yet.
pub const DEFAULT_OWNER: &str = "owner";

/// Returns the host of a `Host` header value or listen address, without its port or brackets.
fn host_name(authority: &str) -> &str {
    let authority = authority.trim();
    if let Some(rest) = authority.strip_prefix('[') {
        return rest.split(']').next().unwrap_or_default();
    }
    match authority.rsplit_once(':') {
        Some((name, port)) if !name.contains(':') && port.bytes().all(|b| b.is_ascii_digit()) => {
            name
        }
        _ => authority,
    }
}

/// Returns whether `host`, with or without a port, names this machine's loopback interface.
pub fn is_loopback_host(host: &str) -> bool {
    let name = host_name(host);
    name.eq_ignore_ascii_case("localhost")
        || name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Authenticated user, inserted into request extensions by [`auth_middleware`].
#[derive(Clone, Debug)]
pub struct AuthUser {
    /// The account the request acts for, which the data handles bind to.
    account_id: AccountId,
    /// The account's handle.
    pub handle: String,
    /// What the account may do beyond its own boards.
    pub role: AccountRole,
    /// Whether the account is active or waits for approval. A pending account reaches only the
    /// pending page and sign-out.
    pub status: AccountStatus,
    /// The name history events record: the handle for the browser, `api-token` for a token.
    pub username: String,
    /// Credential the request authenticated with. Token management endpoints
    /// require the browser session, so only a lead token mints tokens, and only narrower ones.
    pub kind: CredentialKind,
    /// Name of the API token behind the request, absent for the browser
    /// session and for the `POMB_BOOTSTRAP_TOKEN` bootstrap token.
    pub token_name: Option<String>,
    /// Id of the API token behind the request, absent for the browser session and for the
    /// `POMB_BOOTSTRAP_TOKEN` bootstrap token.
    pub token_id: Option<String>,
    /// The lead token that issued the token behind the request, absent for any other credential.
    pub parent_token: Option<ParentToken>,
    /// The agent role the token behind the request was issued as, with the name that role held and
    /// the `agent-N` label of the issue, empty for any other credential.
    pub stamp: RoleStamp,
    /// The name of the preset the token was minted from.
    pub preset: Option<String>,
    /// Highest scope the credential holds.
    pub scope: AuthScope,
    /// Every permission the credential holds.
    permissions: BTreeSet<Permission>,
    /// Whether the credential holds the all grant, which a browser session and the bootstrap token
    /// never do.
    pub all: bool,
    /// Whether the credential holds the opt-in to create root tokens and approve device pairings,
    /// which only an API token that holds the all grant can.
    pub issues_roots: bool,
    /// Whether the credential is a root token the owner marked in the browser as an integration
    /// that answers as him.
    owner_integration: bool,
    /// The boards the credential may reach: all for a browser session and the bootstrap token,
    /// and what the record names for an API token.
    boards: BoardAccess,
    /// Unix expiry of the credential, absent when it does not expire.
    pub expires_at: Option<i64>,
}

impl AuthUser {
    /// Returns the id of the account the request acts for.
    #[must_use]
    pub fn account_id(&self) -> &AccountId {
        &self.account_id
    }

    /// Returns whether the credential holds `permission`.
    #[must_use]
    pub fn has(&self, permission: Permission) -> bool {
        self.permissions.contains(&permission)
    }

    /// Returns the boards the credential may reach.
    #[must_use]
    pub fn boards(&self) -> &BoardAccess {
        &self.boards
    }

    /// Returns every permission the credential holds.
    #[must_use]
    pub fn permissions(&self) -> &BTreeSet<Permission> {
        &self.permissions
    }

    /// Returns whose credential the request holds, which a comment or an answer it writes records.
    /// Only the admin's browser session and a marked token of the admin are the owner's. A child
    /// token and the bootstrap token never are.
    #[must_use]
    pub fn writer_kind(&self) -> WriterKind {
        let owner = self.role == AccountRole::Admin
            && match self.kind {
                CredentialKind::Session => true,
                CredentialKind::Token => self.owner_integration,
                CredentialKind::Bootstrap => false,
            };
        if owner {
            WriterKind::Owner
        } else {
            WriterKind::Agent
        }
    }

    /// Returns the actor to record on history events for this request.
    #[must_use]
    pub fn actor(&self) -> Actor<'_> {
        Actor {
            name: &self.username,
            token_name: self.token_name.as_deref(),
            kind: if self.kind == CredentialKind::Session {
                ActorKind::User
            } else {
                ActorKind::ApiToken
            },
            parent_token: self.parent_token.as_ref(),
            stamp: Some(&self.stamp),
        }
    }
}

/// The kind of credential a request authenticated with.
#[derive(Copy, Clone, Debug, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum CredentialKind {
    /// The browser session cookie.
    Session,
    /// A named API token.
    Token,
    /// The `POMB_BOOTSTRAP_TOKEN` environment token.
    Bootstrap,
}

/// Prefix identifying Pomb API tokens.
pub const API_TOKEN_PREFIX: &str = "pomb_";

/// The most characters of a request's `User-Agent` a token row keeps.
const MAX_USER_AGENT_CHARS: usize = 200;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Returns 32 random bytes as base64url (43 chars).
fn random_secret() -> String {
    let mut raw = [0u8; 32];
    thread_rng().fill_bytes(&mut raw);
    URL_SAFE_NO_PAD.encode(raw)
}

/// Returns a fresh API token: `pomb_` + 43 chars of base64url (32 random bytes).
pub fn generate_api_token() -> String {
    format!("{API_TOKEN_PREFIX}{}", random_secret())
}

/// Characters of a device-pairing user code: consonants only, so codes
/// spell no words and have no look-alike characters (RFC 8628 §6.1).
const USER_CODE_ALPHABET: &[u8] = b"BCDFGHJKLMNPQRSTVWXZ";

/// Length of a user code without its separator: 20^8 ≈ 2^34.6 codes.
const USER_CODE_LEN: usize = 8;

/// A device-pairing secret: 32 random bytes as base64url (43 chars).
pub fn generate_device_code() -> String {
    random_secret()
}

/// Returns a fresh invite token: 32 random bytes as base64url (43 chars), which the invite link
/// carries.
#[must_use]
pub fn generate_invite_token() -> String {
    random_secret()
}

/// Shortest account handle, in characters.
pub const MIN_HANDLE_LEN: usize = 3;

/// Longest account handle, in characters.
pub const MAX_HANDLE_LEN: usize = 32;

/// Returns the canonical form of a typed handle: trimmed and lowercase, or [`None`] unless it is
/// [`MIN_HANDLE_LEN`] to [`MAX_HANDLE_LEN`] of `a-z`, `0-9`, `_` and `-`.
#[must_use]
pub fn normalize_handle(input: &str) -> Option<String> {
    let handle = input.trim().to_ascii_lowercase();
    let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-';
    ((MIN_HANDLE_LEN..=MAX_HANDLE_LEN).contains(&handle.len()) && handle.chars().all(allowed))
        .then_some(handle)
}

/// Random bytes in a recovery code: 128 bits.
const RECOVERY_CODE_BYTES: usize = 16;

/// Hex digits in each dash-separated group of a recovery code as shown.
const RECOVERY_CODE_GROUP_LEN: usize = 4;

/// Returns a fresh recovery code as people read it, e.g. "1f2e-3d4c-...", in eight groups of four
/// hex digits.
fn generate_recovery_code() -> String {
    let mut raw = [0u8; RECOVERY_CODE_BYTES];
    thread_rng().fill_bytes(&mut raw);
    let digits = hex(&raw);
    digits
        .as_bytes()
        .chunks(RECOVERY_CODE_GROUP_LEN)
        .map(|group| String::from_utf8_lossy(group).into_owned())
        .collect::<Vec<_>>()
        .join("-")
}

/// Returns the canonical form of a typed recovery code: its hex digits, lowercase, so case,
/// dashes and spaces do not matter.
fn normalize_recovery_code(input: &str) -> String {
    input
        .chars()
        .filter(char::is_ascii_hexdigit)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Builds the stored row for a fresh recovery code issued at `now`, returning the code as people
/// read it alongside. The code itself is never stored.
#[must_use]
pub fn new_recovery_code(now: i64) -> (RecoveryCodeRow, String) {
    let code = generate_recovery_code();
    let (salt, hash) = new_salted_hash(&normalize_recovery_code(&code));
    (
        RecoveryCodeRow {
            hash,
            salt,
            created_at: now,
        },
        code,
    )
}

/// Returns whether `typed` is the recovery code `row` holds, in any case and with or without its
/// dashes. A [`None`] row checks `typed` against a throwaway hash, so a missing account costs the
/// same as a wrong code.
#[must_use]
pub fn verify_recovery_code(row: Option<&RecoveryCodeRow>, typed: &str) -> bool {
    let typed = normalize_recovery_code(typed);
    match row {
        Some(row) => verify_salted_hash(&typed, &row.salt, &row.hash),
        None => {
            let (salt, hash) = new_salted_hash("");
            let _ = verify_salted_hash(&typed, &salt, &hash);
            false
        }
    }
}

/// A device-pairing user code in canonical form, e.g. "BCDFGHJK".
pub fn generate_user_code() -> String {
    let mut rng = thread_rng();
    (0..USER_CODE_LEN)
        .map(|_| USER_CODE_ALPHABET[rng.gen_range(0..USER_CODE_ALPHABET.len())] as char)
        .collect()
}

/// Canonical form of a typed user code: uppercase alphabet characters
/// only, so "bcdf-ghjk" and "BCDF GHJK" match "BCDFGHJK".
pub fn normalize_user_code(input: &str) -> String {
    input
        .chars()
        .map(|c| c.to_ascii_uppercase())
        .filter(|c| USER_CODE_ALPHABET.contains(&(*c as u8)) && c.is_ascii())
        .collect()
}

/// A user code as shown to people: "BCDF-GHJK".
pub fn display_user_code(code: &str) -> String {
    let split = code.len().min(USER_CODE_LEN / 2);
    format!("{}-{}", &code[..split], &code[split..])
}

/// Unsalted hex(SHA-256(code)); device codes are long random secrets, so
/// the hash is the lookup key and the code itself is never stored.
pub fn hash_device_code(code: &str) -> String {
    hex(&Sha256::digest(code.as_bytes()))
}

/// Returns the unsalted hex SHA-256 of an invite token, which is its lookup key. The token is a
/// long random secret and is never stored.
#[must_use]
pub fn hash_invite_token(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

/// Returns the unsalted hex SHA-256 of a calendar-feed token, which is its lookup key. The token
/// is a long random secret.
#[must_use]
pub fn hash_feed_token(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

/// Returns the unsalted hex SHA-256 of an inbound address, which is its lookup key. The address is
/// a long random secret and is never stored.
#[must_use]
pub fn hash_inbound_address(address: &str) -> String {
    hex(&Sha256::digest(address.as_bytes()))
}

/// Returns the unsalted hex SHA-256 of a session cookie value, which is the key its session is
/// stored under, so the table holds no value that signs a browser in.
#[must_use]
pub fn hash_session_token(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

/// Returns the unsalted hex SHA-256 of an API token, the key its token id is indexed under.
#[must_use]
pub fn api_token_digest(raw: &str) -> String {
    hex(&Sha256::digest(raw.as_bytes()))
}

/// Returns the last four characters of a raw API token, which a token still under a salted hash
/// is indexed by.
#[must_use]
pub fn api_token_last4(raw: &str) -> String {
    let mut tail: Vec<char> = raw.chars().rev().take(4).collect();
    tail.reverse();
    tail.into_iter().collect()
}

/// Salted hash of a raw token: hex(SHA-256(salt || token)).
fn hash_api_token(raw: &str, salt_hex: &str) -> Option<String> {
    let salt = hex_decode(salt_hex)?;
    let mut hasher = Sha256::new();
    hasher.update(&salt);
    hasher.update(raw.as_bytes());
    Some(hex(&hasher.finalize()))
}

/// Random bytes in the salt of a stored secret's hash.
const SALT_BYTES: usize = 16;

/// Returns a fresh random salt and the salted hash of `raw` under it, both hex-encoded.
fn new_salted_hash(raw: &str) -> (String, String) {
    let mut salt = [0u8; SALT_BYTES];
    thread_rng().fill_bytes(&mut salt);
    let salt_hex = hex(&salt);
    let hash = hash_api_token(raw, &salt_hex).expect("hex salt is valid");
    (salt_hex, hash)
}

/// Returns whether `raw` hashes to `hash` under `salt_hex`, comparing in constant time.
fn verify_salted_hash(raw: &str, salt_hex: &str, hash: &str) -> bool {
    hash_api_token(raw, salt_hex)
        .is_some_and(|candidate| constant_time_eq(candidate.as_bytes(), hash.as_bytes()))
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// What a new token may do and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenGrant {
    /// The highest preset the permissions hold, which only labels the token.
    pub scope: AuthScope,
    /// Every permission the token holds.
    pub permissions: BTreeSet<Permission>,
    /// The boards the token reaches.
    pub boards: BoardAccess,
    /// The most hours a child of the token may live, from 1 to 8.
    pub child_lifetime_hours: i64,
    /// The preset the permissions were named by, absent for a custom set or a role.
    pub preset: Option<Preset>,
    /// Whether the token holds the all grant, a token made from the all preset or an all role
    /// token, whose preset is absent.
    pub all: bool,
    /// Whether the token holds the opt-in to create root tokens and approve device pairings.
    pub issues_roots: bool,
}

impl TokenGrant {
    /// Copies the permissions, preset, all grant, opt-in, boards and child lifetime onto `record`.
    pub fn apply_to(self, record: &mut ApiTokenRecord) {
        record.issues_roots = self.issues_roots;
        record.preset = if self.all {
            Some(ALL_PRESET.to_string())
        } else {
            self.preset.map(|preset| preset.name().to_string())
        };
        record.all = self.all;
        record.permissions = self.permissions;
        record.boards = self.boards;
        record.child_lifetime_hours = self.child_lifetime_hours;
    }
}

/// Builds the [`ApiTokenRecord`] for a fresh token of `account_id` (keeping its SHA-256). The raw
/// token itself is returned alongside and must be shown to the user once —
/// it is never stored.
pub fn new_api_token_record(
    account_id: &AccountId,
    name: &str,
    scope: AuthScope,
    expires_at: Option<i64>,
) -> (ApiTokenRecord, String) {
    let raw = generate_api_token();
    let record = ApiTokenRecord {
        id: uuid::Uuid::new_v4().to_string(),
        name: name.to_string(),
        prefix: API_TOKEN_PREFIX.to_string(),
        last4: api_token_last4(&raw),
        token_hash: api_token_digest(&raw),
        salt: String::new(),
        scope,
        permissions: scope.permissions(),
        boards: BoardAccess::All,
        created_at: chrono::Utc::now().timestamp(),
        last_used_at: None,
        last_used_network: None,
        last_used_agent: None,
        expires_at,
        account_id: account_id.as_str().to_string(),
        parent_id: None,
        parent_name: None,
        child_lifetime_hours: Hours::DEFAULT.get(),
        stamp: RoleStamp::default(),
        preset: None,
        all: false,
        issues_roots: false,
        owner_integration: false,
        issued_by: None,
    };
    (record, raw)
}

/// Verifies a presented raw token against a stored record. Never panics. A record without a salt
/// holds the token's SHA-256, and one with a salt predates that.
pub fn verify_api_token(record: &ApiTokenRecord, raw: &str) -> bool {
    if record.salt.is_empty() {
        return constant_time_eq(
            api_token_digest(raw).as_bytes(),
            record.token_hash.as_bytes(),
        );
    }
    raw.ends_with(record.last4.as_str())
        && verify_salted_hash(raw, &record.salt, &record.token_hash)
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Pull the Bearer token from `Authorization: Bearer <token>`, if present.
/// The scheme name is matched case-insensitively (RFC 7235).
pub fn bearer_token_from_headers(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let (scheme, rest) = value.split_at_checked("Bearer ".len())?;
    if !scheme.eq_ignore_ascii_case("Bearer ") {
        return None;
    }
    let token = rest.trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

/// A validated Bearer credential and the account it acts for.
struct Bearer {
    /// The token's record, absent for the env bootstrap token, which carries full access.
    record: Option<ApiTokenRecord>,
    /// The account: the token's, or the instance's admin for the bootstrap token. Before the first
    /// account exists, the bootstrap token and ownerless tokens act for the ownerless rows.
    account: Option<UserRow>,
}

/// Why a Bearer token gets no user.
#[derive(Debug)]
enum BearerRefusal {
    /// When the token is malformed, unknown, revoked, expired or for an account that does not
    /// exist.
    Invalid(ErrorCode),
    /// When the token belongs to an account the admin suspended.
    Suspended,
    /// When the token belongs to an account that waits for approval.
    Pending,
    /// When the database could not be read.
    Internal(String),
}

impl From<Box<dyn std::error::Error>> for BearerRefusal {
    fn from(error: Box<dyn std::error::Error>) -> Self {
        Self::Internal(error.to_string())
    }
}

impl IntoResponse for BearerRefusal {
    fn into_response(self) -> Response {
        match self {
            Self::Invalid(code) => coded_response(
                StatusCode::UNAUTHORIZED,
                code,
                "invalid or expired API token",
            ),
            Self::Suspended => account_suspended(),
            Self::Pending => account_pending(),
            Self::Internal(message) => coded_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::InternalError,
                message,
            ),
        }
    }
}

/// Returns the 401 a suspended account's sign-in and tokens get.
#[must_use]
pub fn account_suspended() -> Response {
    coded_response(
        StatusCode::UNAUTHORIZED,
        ErrorCode::AccountSuspended,
        "the admin suspended this account",
    )
}

/// Returns the 403 every API request of an account that waits for approval gets.
#[must_use]
pub fn account_pending() -> Response {
    coded_response(
        StatusCode::FORBIDDEN,
        ErrorCode::AccountPending,
        "this account waits for the admin's approval",
    )
}

/// Validates a Bearer token: env bootstrap first, then the DB table. A token whose account does
/// not exist is invalid, and one whose account is suspended or pending is refused as such.
fn validate_bearer(db: &PublicDb, state: &AppState, raw: &str) -> Result<Bearer, BearerRefusal> {
    // Headless bootstrap: a token from the environment, for first setup
    // and automation that runs before any token is created in the UI.
    if let Some(env_token) = &state.bootstrap_token
        && !state.is_multi()
        && env_token.matches(raw.as_bytes())
    {
        return Ok(Bearer {
            record: None,
            account: db.owner()?,
        });
    }
    let Some(record) = db.find_api_token(raw)? else {
        return Err(if db.is_suspended_token(raw)? {
            BearerRefusal::Suspended
        } else {
            BearerRefusal::Invalid(ErrorCode::TokenInvalid)
        });
    };
    if record.is_expired(chrono::Utc::now().timestamp()) {
        return Err(BearerRefusal::Invalid(ErrorCode::TokenExpired));
    }
    let ownerless = record.account_id.is_empty();
    let account = match db.owner()? {
        None if ownerless => None,
        _ => Some(
            db.user(&record.account_id)?
                .ok_or(BearerRefusal::Invalid(ErrorCode::TokenInvalid))?,
        ),
    };
    match account.as_ref().map(|account| account.status) {
        Some(AccountStatus::Suspended) => return Err(BearerRefusal::Suspended),
        Some(AccountStatus::Pending) => return Err(BearerRefusal::Pending),
        Some(AccountStatus::Active) | None => {}
    }
    Ok(Bearer {
        record: Some(record),
        account,
    })
}

/// The permission each route needs, as (method, axum path, permission).
///
/// Every route behind the auth layer is listed, the GETs too. A request whose method and path are
/// not listed is no route, so the gate lets it reach the router, which answers 404 or 405. A test
/// keeps this table and the router in step.
pub const ROUTE_PERMISSIONS: &[(Method, &str, Permission)] = &[
    (Method::GET, "/", Permission::BoardsRead),
    (Method::GET, "/settings", Permission::SettingsRead),
    (Method::GET, "/b/:board_id", Permission::BoardsRead),
    (Method::GET, "/b/:board_id/export", Permission::BoardsRead),
    (
        Method::GET,
        "/b/:board_id/task-count",
        Permission::BoardsRead,
    ),
    (
        Method::GET,
        "/b/:board_id/throughput",
        Permission::BoardsRead,
    ),
    (Method::GET, "/b/:board_id/burndown", Permission::BoardsRead),
    (
        Method::GET,
        "/b/:board_id/cumulative-flow",
        Permission::BoardsRead,
    ),
    (
        Method::GET,
        "/b/:board_id/cycle-lead",
        Permission::BoardsRead,
    ),
    (Method::GET, "/b/:board_id/due-date", Permission::BoardsRead),
    (
        Method::GET,
        "/b/:board_id/board-history",
        Permission::BoardsRead,
    ),
    (
        Method::GET,
        "/b/:board_id/monte-carlo",
        Permission::BoardsRead,
    ),
    (
        Method::GET,
        "/b/:board_id/time-estimate",
        Permission::BoardsRead,
    ),
    (
        Method::GET,
        "/b/:board_id/time-in-column",
        Permission::BoardsRead,
    ),
    (Method::GET, "/b/:board_id/timeline", Permission::BoardsRead),
    (
        Method::GET,
        "/b/:board_id/settings/delete",
        Permission::BoardsRead,
    ),
    (
        Method::GET,
        "/b/:board_id/settings/colors",
        Permission::BoardsRead,
    ),
    (Method::GET, "/b/:board_id/settings", Permission::BoardsRead),
    (
        Method::GET,
        "/b/:board_id/settings/layout",
        Permission::BoardsRead,
    ),
    (
        Method::GET,
        "/b/:board_id/settings/task-settings",
        Permission::BoardsRead,
    ),
    (
        Method::GET,
        "/b/:board_id/settings/advanced",
        Permission::BoardsRead,
    ),
    (
        Method::GET,
        "/b/:board_id/settings/fields",
        Permission::BoardsRead,
    ),
    (
        Method::GET,
        "/b/:board_id/settings/api-webhooks",
        Permission::WebhooksManage,
    ),
    (
        Method::GET,
        "/b/:board_id/settings/api-webhooks/new",
        Permission::WebhooksManage,
    ),
    (
        Method::GET,
        "/b/:board_id/settings/api-webhooks/:webhook_id",
        Permission::WebhooksManage,
    ),
    (
        Method::GET,
        "/b/:board_id/settings/add-from-email",
        Permission::InboundManage,
    ),
    (Method::GET, "/boards/new", Permission::BoardsRead),
    (Method::GET, "/d/:id", Permission::BoardsRead),
    (Method::GET, "/d/:id/settings", Permission::BoardsRead),
    (Method::GET, "/boards/archived", Permission::BoardsRead),
    (Method::GET, "/questions", Permission::TasksRead),
    (Method::GET, "/timer/log", Permission::TimeRead),
    (Method::GET, "/timer/statistics", Permission::TimeRead),
    (Method::GET, "/admin", Permission::SettingsRead),
    (Method::GET, "/pending", Permission::SettingsRead),
    (Method::GET, "/device", Permission::SettingsRead),
    (Method::GET, "/api/tasks", Permission::TasksRead),
    (Method::GET, "/api/search", Permission::TasksRead),
    (Method::GET, "/api/questions/open", Permission::TasksRead),
    (
        Method::GET,
        "/api/notifications",
        Permission::NotificationsRead,
    ),
    (
        Method::POST,
        "/api/notifications/read",
        Permission::SettingsWrite,
    ),
    (
        Method::POST,
        "/api/notifications/:id/read",
        Permission::SettingsWrite,
    ),
    (
        Method::DELETE,
        "/api/notifications",
        Permission::SettingsWrite,
    ),
    (
        Method::DELETE,
        "/api/notifications/:id",
        Permission::SettingsWrite,
    ),
    (Method::POST, "/api/tasks", Permission::TasksCreate),
    (Method::GET, "/api/tasks/:id", Permission::TasksRead),
    (Method::PATCH, "/api/tasks/:id", Permission::TasksEdit),
    (Method::DELETE, "/api/tasks/:id", Permission::TasksBin),
    (Method::GET, "/api/boards/:id/bin", Permission::TasksRead),
    (Method::DELETE, "/api/boards/:id/bin", Permission::BinEmpty),
    (Method::DELETE, "/api/bin/:id", Permission::TasksDelete),
    (Method::POST, "/api/bin/:id/restore", Permission::TasksEdit),
    (Method::GET, "/api/tasks/:id/card", Permission::TasksRead),
    (Method::GET, "/api/tasks/:id/modal", Permission::TasksRead),
    (Method::GET, "/t/:id", Permission::TasksRead),
    (Method::POST, "/api/tasks/:id/move", Permission::TasksMove),
    (
        Method::POST,
        "/api/boards/:id/tasks/bulk",
        Permission::TasksEdit,
    ),
    (
        Method::POST,
        "/api/boards/:id/import",
        Permission::TasksCreate,
    ),
    (Method::POST, "/api/tasks/:id/watch", Permission::TasksClaim),
    (
        Method::POST,
        "/api/tasks/:id/checklist/:index",
        Permission::TasksEdit,
    ),
    (Method::POST, "/api/markdown/preview", Permission::TasksRead),
    (Method::GET, "/api/tasks/:id/time", Permission::TimeRead),
    (Method::POST, "/api/tasks/:id/time", Permission::TimeWrite),
    (
        Method::DELETE,
        "/api/tasks/:id/time",
        Permission::TimeDelete,
    ),
    (
        Method::POST,
        "/api/tasks/:id/subtasks",
        Permission::SubtasksEdit,
    ),
    (
        Method::DELETE,
        "/api/tasks/:id/subtasks",
        Permission::SubtasksDelete,
    ),
    (
        Method::POST,
        "/api/tasks/:id/subtasks/template",
        Permission::SettingsWrite,
    ),
    (
        Method::DELETE,
        "/api/subtasks/templates/:id",
        Permission::SettingsWrite,
    ),
    (
        Method::POST,
        "/api/tasks/:id/subtasks/from-template",
        Permission::SubtasksEdit,
    ),
    (
        Method::PUT,
        "/api/tasks/:id/subtasks/order",
        Permission::SubtasksEdit,
    ),
    (
        Method::PATCH,
        "/api/tasks/:id/subtasks/:sub_id",
        Permission::SubtasksEdit,
    ),
    (
        Method::DELETE,
        "/api/tasks/:id/subtasks/:sub_id",
        Permission::SubtasksDelete,
    ),
    (
        Method::POST,
        "/api/tasks/:id/subtasks/:sub_id/convert",
        Permission::TasksCreate,
    ),
    (Method::GET, "/api/tasks/:id/links", Permission::TasksRead),
    (Method::POST, "/api/tasks/:id/links", Permission::LinksWrite),
    (
        Method::DELETE,
        "/api/tasks/:id/links/:link_id",
        Permission::LinksWrite,
    ),
    (
        Method::PATCH,
        "/api/tasks/:id/links/:link_id",
        Permission::LinksWrite,
    ),
    (
        Method::PUT,
        "/api/tasks/:id/umbrella",
        Permission::LinksDelete,
    ),
    (Method::POST, "/api/tasks/:id/seats", Permission::TasksEdit),
    (
        Method::DELETE,
        "/api/tasks/:id/seats",
        Permission::TasksEdit,
    ),
    (
        Method::POST,
        "/api/tasks/:id/seats/take",
        Permission::SeatsTake,
    ),
    (
        Method::POST,
        "/api/tasks/:id/seats/verdict",
        Permission::SeatsTake,
    ),
    (
        Method::POST,
        "/api/tasks/:id/seats/ask-again",
        Permission::TasksClaim,
    ),
    (Method::POST, "/api/tasks/:id/close", Permission::TasksEdit),
    (Method::POST, "/api/tasks/:id/reopen", Permission::TasksEdit),
    (Method::POST, "/api/tasks/:id/owner", Permission::TasksClaim),
    (
        Method::POST,
        "/api/tasks/:id/owner/renew",
        Permission::TasksClaim,
    ),
    (
        Method::POST,
        "/api/tasks/:id/owner/release",
        Permission::TasksClaim,
    ),
    (
        Method::GET,
        "/api/tasks/:id/comments",
        Permission::CommentsRead,
    ),
    (
        Method::POST,
        "/api/tasks/:id/comments",
        Permission::CommentsWrite,
    ),
    (
        Method::PATCH,
        "/api/tasks/:id/comments/:comment_id",
        Permission::CommentsWrite,
    ),
    (
        Method::DELETE,
        "/api/tasks/:id/comments/:comment_id",
        Permission::CommentsWrite,
    ),
    (
        Method::POST,
        "/api/tasks/:id/comments/:comment_id/reactions",
        Permission::CommentsWrite,
    ),
    (
        Method::POST,
        "/api/tasks/:id/comments/:comment_id/answer",
        Permission::CommentsWrite,
    ),
    (
        Method::POST,
        "/api/tasks/:id/comments/:comment_id/proposal",
        Permission::TasksEdit,
    ),
    (
        Method::POST,
        "/api/tasks/:id/escalate",
        Permission::CommentsWrite,
    ),
    (
        Method::GET,
        "/api/tasks/:id/attachments",
        Permission::AttachmentsRead,
    ),
    (
        Method::POST,
        "/api/tasks/:id/attachments",
        Permission::AttachmentsWrite,
    ),
    (
        Method::POST,
        "/api/tasks/:id/attachments/link",
        Permission::AttachmentsWrite,
    ),
    (
        Method::POST,
        "/api/tasks/:id/attachments/document",
        Permission::AttachmentsWrite,
    ),
    (
        Method::PUT,
        "/api/tasks/:id/attachments/:attachment_id/document",
        Permission::AttachmentsWrite,
    ),
    (
        Method::PUT,
        "/api/tasks/:id/attachments/:attachment_id/file",
        Permission::AttachmentsReplace,
    ),
    (
        Method::PUT,
        "/api/tasks/:id/attachments/:attachment_id/cover",
        Permission::AttachmentsWrite,
    ),
    (
        Method::DELETE,
        "/api/tasks/:id/attachments/:attachment_id/cover",
        Permission::AttachmentsWrite,
    ),
    (
        Method::GET,
        "/api/tasks/:id/attachments/:attachment_id/versions",
        Permission::AttachmentsRead,
    ),
    (
        Method::GET,
        "/api/tasks/:id/attachments/:attachment_id/versions/:version_id",
        Permission::AttachmentsRead,
    ),
    (
        Method::GET,
        "/api/tasks/:id/attachments/:attachment_id/file",
        Permission::AttachmentsRead,
    ),
    (
        Method::GET,
        "/api/tasks/:id/attachments/:attachment_id/image",
        Permission::AttachmentsRead,
    ),
    (
        Method::PATCH,
        "/api/tasks/:id/attachments/:attachment_id",
        Permission::AttachmentsWrite,
    ),
    (
        Method::DELETE,
        "/api/tasks/:id/attachments/:attachment_id",
        Permission::AttachmentsDelete,
    ),
    (
        Method::GET,
        "/api/tasks/:id/time-log-view",
        Permission::TimeRead,
    ),
    (
        Method::GET,
        "/api/tasks/:id/history-view",
        Permission::TasksRead,
    ),
    (
        Method::GET,
        "/api/tasks/:id/history-export",
        Permission::TasksRead,
    ),
    (Method::GET, "/api/tasks/:id/history", Permission::TasksRead),
    (Method::GET, "/api/tasks/:id/events", Permission::TasksRead),
    (
        Method::GET,
        "/api/tasks/:id/link-picker",
        Permission::TasksRead,
    ),
    (
        Method::GET,
        "/api/boards/:id/labels",
        Permission::BoardsRead,
    ),
    (
        Method::POST,
        "/api/boards/:id/labels",
        Permission::LabelsManage,
    ),
    (
        Method::PATCH,
        "/api/boards/:id/labels/:label",
        Permission::LabelsManage,
    ),
    (
        Method::DELETE,
        "/api/boards/:id/labels/:label",
        Permission::LabelsManage,
    ),
    (
        Method::GET,
        "/api/boards/:id/events/wait",
        Permission::BoardsRead,
    ),
    (
        Method::GET,
        "/api/boards/:id/columns",
        Permission::BoardsRead,
    ),
    (Method::GET, "/api/boards/:id/tasks", Permission::TasksRead),
    (Method::GET, "/api/boards/:id/epics", Permission::TasksRead),
    (
        Method::GET,
        "/api/boards/:id/cells/:column_id/:swimlane_id",
        Permission::TasksRead,
    ),
    (
        Method::GET,
        "/api/boards/:id/columns/:column_id/fragment",
        Permission::BoardsRead,
    ),
    (
        Method::GET,
        "/api/boards/:id/export-data",
        Permission::BoardsRead,
    ),
    (
        Method::GET,
        "/api/boards/:id/archive",
        Permission::BoardsRead,
    ),
    (Method::GET, "/api/members", Permission::BoardsRead),
    (Method::GET, "/api/boards", Permission::BoardsRead),
    (Method::POST, "/api/boards", Permission::BoardsCreate),
    (Method::POST, "/api/boards/import", Permission::BoardsCreate),
    (Method::GET, "/api/boards/:id", Permission::BoardsRead),
    (Method::DELETE, "/api/boards/:id", Permission::BoardsDelete),
    (
        Method::PUT,
        "/api/boards/:id/config",
        Permission::BoardsConfigure,
    ),
    (
        Method::PUT,
        "/api/boards/:id/limit-mode",
        Permission::ColumnsEdit,
    ),
    (
        Method::GET,
        "/api/boards/:id/label-settings",
        Permission::BoardsRead,
    ),
    (
        Method::PUT,
        "/api/boards/:id/label-settings",
        Permission::LabelsManage,
    ),
    (
        Method::GET,
        "/b/:board_id/settings/labels",
        Permission::BoardsRead,
    ),
    (Method::GET, "/api/boards/:id/rules", Permission::BoardsRead),
    (
        Method::PUT,
        "/api/boards/:id/rules",
        Permission::BoardsConfigure,
    ),
    (Method::GET, "/api/boards/:id/seats", Permission::BoardsRead),
    (
        Method::PUT,
        "/api/boards/:id/seats",
        Permission::BoardsConfigure,
    ),
    (
        Method::GET,
        "/b/:board_id/settings/rules",
        Permission::BoardsRead,
    ),
    (
        Method::GET,
        "/api/boards/:id/members",
        Permission::BoardsRead,
    ),
    (
        Method::PUT,
        "/api/boards/:id/members",
        Permission::BoardsConfigure,
    ),
    (
        Method::DELETE,
        "/api/boards/:id/members",
        Permission::BoardsConfigure,
    ),
    (
        Method::PUT,
        "/api/boards/:id/owner",
        Permission::BoardsConfigure,
    ),
    (
        Method::GET,
        "/api/boards/:id/calendar-feeds",
        Permission::FeedsManage,
    ),
    (
        Method::POST,
        "/api/boards/:id/calendar-feeds",
        Permission::FeedsManage,
    ),
    (
        Method::DELETE,
        "/api/boards/:id/calendar-feeds/:feed_id",
        Permission::FeedsManage,
    ),
    (
        Method::GET,
        "/api/boards/:id/history",
        Permission::BoardsRead,
    ),
    (
        Method::GET,
        "/api/boards/:id/reports/:report",
        Permission::BoardsRead,
    ),
    (
        Method::GET,
        "/api/boards/:id/report-bookmarks",
        Permission::BoardsRead,
    ),
    (
        Method::POST,
        "/api/boards/:id/report-bookmarks",
        Permission::BoardsConfigure,
    ),
    (
        Method::PATCH,
        "/api/boards/:id/report-bookmarks/:bookmark_id",
        Permission::BoardsConfigure,
    ),
    (
        Method::DELETE,
        "/api/boards/:id/report-bookmarks/:bookmark_id",
        Permission::BoardsConfigure,
    ),
    (
        Method::GET,
        "/api/boards/:id/export-templates",
        Permission::BoardsRead,
    ),
    (
        Method::POST,
        "/api/boards/:id/export-templates",
        Permission::BoardsConfigure,
    ),
    (
        Method::PATCH,
        "/api/boards/:id/export-templates/:template_id",
        Permission::BoardsConfigure,
    ),
    (
        Method::DELETE,
        "/api/boards/:id/export-templates/:template_id",
        Permission::BoardsConfigure,
    ),
    (
        Method::POST,
        "/api/boards/:id/limit-groups",
        Permission::ColumnsEdit,
    ),
    (
        Method::PATCH,
        "/api/boards/:id/limit-groups/:group_id",
        Permission::ColumnsEdit,
    ),
    (
        Method::DELETE,
        "/api/boards/:id/limit-groups/:group_id",
        Permission::ColumnsEdit,
    ),
    (Method::GET, "/api/calendar-export", Permission::BoardsRead),
    (
        Method::GET,
        "/api/boards/:id/webhooks",
        Permission::WebhooksManage,
    ),
    (
        Method::POST,
        "/api/boards/:id/webhooks",
        Permission::WebhooksManage,
    ),
    (
        Method::PATCH,
        "/api/webhooks/:id",
        Permission::WebhooksManage,
    ),
    (
        Method::DELETE,
        "/api/webhooks/:id",
        Permission::WebhooksManage,
    ),
    (
        Method::GET,
        "/api/webhooks/:id/secret",
        Permission::WebhooksManage,
    ),
    (
        Method::POST,
        "/api/boards/:id/webhooks/test-dns",
        Permission::WebhooksManage,
    ),
    (
        Method::POST,
        "/api/boards/:id/webhooks/test-request",
        Permission::WebhooksManage,
    ),
    (
        Method::GET,
        "/api/boards/:id/inbound-addresses",
        Permission::InboundManage,
    ),
    (
        Method::POST,
        "/api/boards/:id/inbound-addresses",
        Permission::InboundManage,
    ),
    (
        Method::POST,
        "/api/inbound-addresses/:id/rotate",
        Permission::InboundManage,
    ),
    (
        Method::PATCH,
        "/api/inbound-addresses/:id",
        Permission::InboundManage,
    ),
    (
        Method::DELETE,
        "/api/inbound-addresses/:id",
        Permission::InboundManage,
    ),
    (Method::GET, "/api/time/entries/:id", Permission::TimeRead),
    (Method::PUT, "/api/time/entries/:id", Permission::TimeEdit),
    (
        Method::DELETE,
        "/api/time/entries/:id",
        Permission::TimeDelete,
    ),
    (Method::POST, "/api/time/manual", Permission::TimeWrite),
    (Method::POST, "/api/timer/start", Permission::TimeWrite),
    (Method::GET, "/api/timer/status", Permission::TimeRead),
    (Method::POST, "/api/timer/stop", Permission::TimeWrite),
    (Method::POST, "/api/timer/retarget", Permission::TimeWrite),
    (Method::GET, "/api/timer/today", Permission::TimeRead),
    (Method::GET, "/api/timer/settings", Permission::SettingsRead),
    (Method::GET, "/api/timer/log", Permission::TimeRead),
    (Method::GET, "/api/timer/time-spent", Permission::TimeRead),
    (Method::GET, "/api/timer/statistics", Permission::TimeRead),
    (Method::GET, "/api/settings", Permission::SettingsRead),
    (Method::PUT, "/api/settings", Permission::SettingsWrite),
    (
        Method::POST,
        "/api/settings/spent-bookmarks",
        Permission::SettingsWrite,
    ),
    (
        Method::DELETE,
        "/api/settings/spent-bookmarks/:name",
        Permission::SettingsWrite,
    ),
    (
        Method::GET,
        "/api/account/archive",
        Permission::SettingsRead,
    ),
    (
        Method::POST,
        "/api/account/import",
        Permission::SettingsWrite,
    ),
    (Method::GET, "/api/avatar", Permission::SettingsRead),
    (Method::PUT, "/api/avatar", Permission::SettingsWrite),
    (Method::POST, "/api/columns", Permission::ColumnsCreate),
    (Method::PATCH, "/api/columns/:id", Permission::ColumnsEdit),
    (
        Method::DELETE,
        "/api/columns/:id",
        Permission::ColumnsDelete,
    ),
    (
        Method::POST,
        "/api/columns/:id/move",
        Permission::ColumnsReorder,
    ),
    (Method::POST, "/api/swimlanes", Permission::SwimlanesCreate),
    (
        Method::PATCH,
        "/api/swimlanes/:id",
        Permission::SwimlanesEdit,
    ),
    (
        Method::DELETE,
        "/api/swimlanes/:id",
        Permission::SwimlanesDelete,
    ),
    (
        Method::POST,
        "/api/swimlanes/:id/move",
        Permission::SwimlanesEdit,
    ),
    (
        Method::POST,
        "/api/boards/:id/swimlanes/merge",
        Permission::SwimlanesDelete,
    ),
    (
        Method::GET,
        "/api/boards/:id/fields",
        Permission::BoardsRead,
    ),
    (
        Method::POST,
        "/api/boards/:id/fields",
        Permission::FieldsCreate,
    ),
    (Method::PATCH, "/api/fields/:id", Permission::FieldsEdit),
    (Method::DELETE, "/api/fields/:id", Permission::FieldsDelete),
    (
        Method::POST,
        "/api/boards/:id/save-as-template",
        Permission::TemplatesSave,
    ),
    (Method::GET, "/api/templates", Permission::BoardsRead),
    (Method::POST, "/api/dashboards", Permission::BoardsCreate),
    (Method::GET, "/api/dashboards", Permission::BoardsRead),
    (Method::GET, "/api/dashboards/:id", Permission::BoardsRead),
    (
        Method::PATCH,
        "/api/dashboards/:id",
        Permission::BoardsCreate,
    ),
    (
        Method::DELETE,
        "/api/dashboards/:id",
        Permission::BoardsCreate,
    ),
    (
        Method::PUT,
        "/api/dashboards/:id/layout",
        Permission::BoardsCreate,
    ),
    (
        Method::POST,
        "/api/dashboards/:id/widgets",
        Permission::BoardsCreate,
    ),
    (
        Method::PATCH,
        "/api/dashboards/:id/widgets/:widget_id",
        Permission::BoardsCreate,
    ),
    (
        Method::DELETE,
        "/api/dashboards/:id/widgets/:widget_id",
        Permission::BoardsCreate,
    ),
    (
        Method::GET,
        "/api/dashboards/:id/widgets/:widget_id/tile",
        Permission::BoardsRead,
    ),
    (
        Method::DELETE,
        "/api/templates/:id",
        Permission::TemplatesDelete,
    ),
    (
        Method::GET,
        "/api/boards/:id/colors",
        Permission::BoardsRead,
    ),
    (
        Method::POST,
        "/api/boards/:id/colors",
        Permission::ColorsCreate,
    ),
    (
        Method::PATCH,
        "/api/boards/:id/colors/:color_id",
        Permission::ColorsEdit,
    ),
    (
        Method::DELETE,
        "/api/boards/:id/colors/:color_id",
        Permission::ColorsDelete,
    ),
    (
        Method::POST,
        "/api/boards/:id/colors/copy-from",
        Permission::ColorsCopy,
    ),
    (Method::GET, "/api/v1/agent-roles", Permission::RolesRead),
    (
        Method::GET,
        "/api/v1/agent-roles/:id",
        Permission::RolesRead,
    ),
    (
        Method::POST,
        "/api/v1/agent-roles",
        Permission::SettingsWrite,
    ),
    (
        Method::PATCH,
        "/api/v1/agent-roles/:id",
        Permission::SettingsWrite,
    ),
    (
        Method::POST,
        "/api/v1/agent-roles/standard",
        Permission::RolesGrant,
    ),
    (
        Method::PUT,
        "/api/v1/agent-roles/:id/boards/:board_id",
        Permission::RolesGrant,
    ),
    (
        Method::DELETE,
        "/api/v1/agent-roles/:id/boards/:board_id",
        Permission::RolesGrant,
    ),
    (
        Method::POST,
        "/api/v1/agent-roles/:id/boards/:board_id/revoke-tokens",
        Permission::RolesGrant,
    ),
    (
        Method::POST,
        "/api/v1/agent-roles/:id/revoke-tokens",
        Permission::RolesGrant,
    ),
    (
        Method::DELETE,
        "/api/v1/agent-roles/:id",
        Permission::SettingsWrite,
    ),
    (Method::GET, "/api/v1/auth/tokens", Permission::SettingsRead),
    (
        Method::POST,
        "/api/v1/auth/tokens",
        Permission::SettingsWrite,
    ),
    (
        Method::GET,
        "/api/v1/auth/tokens/:id",
        Permission::SettingsRead,
    ),
    (
        Method::PATCH,
        "/api/v1/auth/tokens/:id",
        Permission::SettingsWrite,
    ),
    (
        Method::DELETE,
        "/api/v1/auth/tokens/:id",
        Permission::SettingsWrite,
    ),
    (
        Method::POST,
        "/api/v1/auth/tokens/inspect",
        Permission::SettingsRead,
    ),
    (
        Method::POST,
        "/api/v1/auth/tokens/revoke-self",
        Permission::SettingsWrite,
    ),
    (
        Method::POST,
        "/api/v1/auth/tokens/children",
        Permission::TokensIssue,
    ),
    (
        Method::GET,
        "/api/v1/auth/tokens/children",
        Permission::TokensIssue,
    ),
    (
        Method::DELETE,
        "/api/v1/auth/tokens/children",
        Permission::TokensIssue,
    ),
    (
        Method::DELETE,
        "/api/v1/auth/tokens/children/:id",
        Permission::TokensIssue,
    ),
    (
        Method::DELETE,
        "/api/v1/auth/tokens/:id/children",
        Permission::SettingsWrite,
    ),
    (Method::GET, "/api/v1/auth/whoami", Permission::SettingsRead),
    (
        Method::GET,
        "/api/v1/auth/permissions",
        Permission::SettingsRead,
    ),
    (
        Method::GET,
        "/api/v1/auth/passkeys",
        Permission::SettingsRead,
    ),
    (
        Method::POST,
        "/api/v1/auth/passkeys",
        Permission::SettingsWrite,
    ),
    (
        Method::POST,
        "/api/v1/auth/passkeys/options",
        Permission::SettingsWrite,
    ),
    (
        Method::DELETE,
        "/api/v1/auth/passkeys/:id",
        Permission::SettingsWrite,
    ),
    (
        Method::POST,
        "/api/v1/auth/reauth/options",
        Permission::SettingsWrite,
    ),
    (
        Method::POST,
        "/api/v1/auth/reauth",
        Permission::SettingsWrite,
    ),
    (
        Method::POST,
        "/api/v1/auth/sessions/sign-out-others",
        Permission::SettingsWrite,
    ),
    (
        Method::GET,
        "/api/v1/auth/sessions",
        Permission::SettingsRead,
    ),
    (
        Method::DELETE,
        "/api/v1/auth/sessions/:id",
        Permission::SettingsWrite,
    ),
    (Method::GET, "/api/v1/backups", Permission::SettingsWrite),
    (Method::POST, "/api/v1/backups", Permission::SettingsWrite),
    (
        Method::PUT,
        "/api/v1/backups/settings",
        Permission::SettingsWrite,
    ),
    (
        Method::DELETE,
        "/api/v1/backups/unnamed-files",
        Permission::SettingsWrite,
    ),
    (
        Method::POST,
        "/api/v1/account/recovery-code",
        Permission::SettingsWrite,
    ),
    (
        Method::POST,
        "/api/v1/account/delete",
        Permission::SettingsWrite,
    ),
    (
        Method::GET,
        "/api/v1/admin/invites",
        Permission::SettingsRead,
    ),
    (
        Method::POST,
        "/api/v1/admin/invites",
        Permission::SettingsWrite,
    ),
    (
        Method::DELETE,
        "/api/v1/admin/invites/:id",
        Permission::SettingsWrite,
    ),
    (
        Method::GET,
        "/api/v1/admin/accounts",
        Permission::SettingsRead,
    ),
    (
        Method::POST,
        "/api/v1/admin/accounts/:id/approve",
        Permission::SettingsWrite,
    ),
    (
        Method::POST,
        "/api/v1/admin/accounts/:id/suspend",
        Permission::SettingsWrite,
    ),
    (
        Method::POST,
        "/api/v1/admin/accounts/:id/unsuspend",
        Permission::SettingsWrite,
    ),
    (
        Method::DELETE,
        "/api/v1/admin/accounts/:id",
        Permission::SettingsWrite,
    ),
    (
        Method::PUT,
        "/api/v1/admin/settings",
        Permission::SettingsWrite,
    ),
    (Method::POST, "/logout", Permission::SettingsWrite),
    (Method::POST, "/device", Permission::SettingsWrite),
    (Method::POST, "/device/approve", Permission::SettingsWrite),
    (Method::POST, "/device/deny", Permission::SettingsWrite),
];

/// Matches `path` against `pattern`, where a `:name` or `{name}` segment matches any segment.
pub(crate) fn path_matches(pattern: &str, path: &str) -> bool {
    let is_param = |segment: &str| segment.starts_with(':') || segment.starts_with('{');
    let mut pattern_segments = pattern.split('/');
    let mut path_segments = path.split('/');
    loop {
        match (pattern_segments.next(), path_segments.next()) {
            (None, None) => return true,
            (Some(want), Some(got)) if want == got || (is_param(want) && is_param(got)) => {}
            _ => return false,
        }
    }
}

/// The routes a token reaches whatever it holds, so it can read its own grant and the catalog a
/// refusal names, and end itself.
const OPEN_TO_EVERY_TOKEN: &[&str] = &[
    "/api/v1/auth/whoami",
    "/api/v1/auth/permissions",
    "/api/v1/auth/tokens/revoke-self",
];

/// Returns whether a token reaches route `path` whatever it holds.
#[must_use]
pub fn open_to_every_token(path: &str) -> bool {
    OPEN_TO_EVERY_TOKEN.contains(&path)
}

/// Looks up the permission [`ROUTE_PERMISSIONS`] lists for this route, where HEAD counts as GET,
/// returning [`None`] when the route is not listed.
#[must_use]
pub fn required_permission(method: &Method, matched_path: &str) -> Option<Permission> {
    let method = if *method == Method::HEAD {
        &Method::GET
    } else {
        method
    };
    ROUTE_PERMISSIONS
        .iter()
        .find(|(listed, pattern, _)| listed == method && path_matches(pattern, matched_path))
        .map(|&(_, _, permission)| permission)
}

/// Routes that a second permission also opens, because their handler checks the part of the
/// request each permission covers.
const ROUTE_ALTERNATES: &[(Method, &str, Permission)] = &[
    (
        Method::POST,
        "/api/boards/:id/tasks/bulk",
        Permission::TasksMove,
    ),
    (
        Method::PATCH,
        "/api/tasks/:id/subtasks/:sub_id",
        Permission::SubtasksCheck,
    ),
];

/// Returns the permissions [`ROUTE_ALTERNATES`] lists for the route.
fn route_alternates(method: &Method, matched_path: &str) -> impl Iterator<Item = Permission> {
    ROUTE_ALTERNATES
        .iter()
        .filter(move |(listed, pattern, _)| listed == method && path_matches(pattern, matched_path))
        .map(|&(_, _, alternate)| alternate)
}

/// Returns whether `held` opens the route that needs `needed`: it holds `needed`, or a permission
/// [`ROUTE_ALTERNATES`] lists for the route.
#[must_use]
fn opens_route(
    method: &Method,
    matched_path: &str,
    needed: Permission,
    held: &BTreeSet<Permission>,
) -> bool {
    held.contains(&needed)
        || route_alternates(method, matched_path).any(|alternate| held.contains(&alternate))
}

/// Returns the lowest role on a board that a route accepts, where HEAD counts as GET. A read
/// takes a viewer, except the owner's settings pages and the secret calendar feed. A write to a
/// task, a time entry or the timer takes a member, and so does emptying the recycle bin, and a
/// write to the board's own shape or its members takes the owner, and so does deleting one task
/// from the recycle bin. A member may remove itself, so leaving a board takes a viewer. A
/// route [`ROUTE_PERMISSIONS`] does not list takes the owner.
#[must_use]
pub fn required_role(method: &Method, matched_path: &str) -> BoardRole {
    let method = if *method == Method::HEAD {
        &Method::GET
    } else {
        method
    };
    let Some(&(_, pattern, _)) = ROUTE_PERMISSIONS
        .iter()
        .find(|(listed, pattern, _)| listed == method && path_matches(pattern, matched_path))
    else {
        return BoardRole::Owner;
    };
    if (*method == Method::DELETE && pattern == "/api/boards/:id/members")
        || (*method == Method::PATCH && pattern == "/api/columns/:id")
    {
        return BoardRole::Viewer;
    }
    if *method == Method::GET {
        let owner_only = pattern.starts_with("/b/:board_id/settings")
            || pattern == "/api/boards/:id/calendar-feeds"
            || pattern == "/api/boards/:id/webhooks"
            || pattern == "/api/boards/:id/inbound-addresses"
            || pattern.starts_with("/api/webhooks/");
        return if owner_only {
            BoardRole::Owner
        } else {
            BoardRole::Viewer
        };
    }
    let member_write = ["/api/tasks", "/api/time/", "/api/timer/"]
        .iter()
        .any(|prefix| pattern.starts_with(prefix))
        || pattern == "/api/bin/:id/restore"
        || pattern == "/api/boards/:id/bin"
        || pattern == "/api/boards/:id/tasks/bulk"
        || pattern == "/api/boards/:id/import";
    if member_write {
        BoardRole::Member
    } else {
        BoardRole::Owner
    }
}

/// Pull the `session` cookie value out of request headers, if present.
pub fn session_token_from_headers(headers: &HeaderMap) -> Option<String> {
    let cookie = headers.get(COOKIE)?.to_str().ok()?;
    cookie.split(';').find_map(|part| {
        part.trim()
            .strip_prefix("session=")
            .map(|value| value.to_string())
    })
}

/// Returns the browser user signed in as `account`, which holds full access, the grant-only
/// permissions included.
fn browser_user(account: UserRow) -> AuthUser {
    let mut permissions = Preset::Admin.permissions();
    permissions.insert(Permission::TasksEditLocked);
    permissions.insert(Permission::CommentsDecideLocked);
    permissions.insert(Permission::BinEmpty);
    AuthUser {
        account_id: account.account_id(),
        handle: account.username.clone(),
        role: account.role,
        status: account.status,
        username: account.username,
        kind: CredentialKind::Session,
        token_name: None,
        token_id: None,
        parent_token: None,
        stamp: RoleStamp::default(),
        preset: None,
        scope: AuthScope::Admin,
        permissions,
        all: false,
        issues_roots: false,
        owner_integration: false,
        boards: BoardAccess::All,
        expires_at: None,
    }
}

/// Returns the lead token that issued `record`, when it is a child token.
#[must_use]
fn parent_token_of(record: &ApiTokenRecord) -> Option<ParentToken> {
    Some(ParentToken {
        id: record.parent_id.clone()?,
        name: record.parent_name.clone()?,
    })
}

/// Looks up the user behind a session token.
pub fn user_for_token(db: &PublicDb, token: &str) -> Option<AuthUser> {
    db.user_for_token(token).ok()?.map(browser_user)
}

/// `Set-Cookie` value for a fresh login. The `Secure` attribute is set only when the login request
/// arrived over HTTPS: browsers silently drop a `Secure` cookie sent over plain HTTP, which would
/// break cookie auth on local dev servers.
pub fn session_cookie_secure(token: &str, secure: bool) -> String {
    let secure_attr = if secure { "; Secure" } else { "" };
    format!(
        "session={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={SESSION_MAX_AGE_SECONDS}{secure_attr}"
    )
}

/// True when the request arrived over TLS, either directly or via a TLS-terminating proxy that
/// marks the hop with `X-Forwarded-Proto` / the `Forwarded` header.
pub fn request_is_https(headers: &HeaderMap) -> bool {
    let forwarded_proto = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(|value| value.trim().eq_ignore_ascii_case("https"))
        .unwrap_or(false);
    let forwarded_header = headers
        .get("forwarded")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.to_ascii_lowercase().contains("proto=https"))
        .unwrap_or(false);
    forwarded_proto || forwarded_header
}

/// `Set-Cookie` value that clears the session cookie (logout).
pub fn clear_session_cookie() -> String {
    "session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0".to_string()
}

fn set_cookie_header(response: &mut Response, value: &str) {
    if let Ok(header_value) = HeaderValue::from_str(value) {
        response.headers_mut().insert(SET_COOKIE, header_value);
    }
}

/// Attach a session cookie to a redirect response (used by login/logout).
pub fn redirect_with_cookie(target: &str, cookie: &str) -> Response {
    let mut response = Redirect::to(target).into_response();
    set_cookie_header(&mut response, cookie);
    response
}

/// Returns whether a request is a wait for board events, which the rate limits do not count.
pub fn is_event_wait(method: &Method, path: &str) -> bool {
    let segments: Vec<&str> = path.split('/').collect();
    *method == Method::GET
        && matches!(
            segments.as_slice(),
            ["", "api", "boards", _, "events", "wait"]
        )
}

/// Middleware guarding every route except `/login`, `/setup`, and `/static`
/// (those are registered after this layer, so it never sees them).
///
/// Two credential types are accepted:
/// - The browser. Under `--auth none` every request without a Bearer token is the owner's, as
///   long as its `Host` is loopback or the public URL's host. Under `--auth passkey` it needs the
///   session cookie a passkey sign-in set. Either way it has full access.
/// - `Authorization: Bearer` API token (named tokens in the DB, or the
///   `POMB_BOOTSTRAP_TOKEN` env var). A token needs the permission [`ROUTE_PERMISSIONS`] lists
///   for the route, and gets 403 `permission_denied` without it. Token management
///   endpoints additionally require the browser, except the narrower children a lead token issues.
///
/// Under `--auth passkey` a browser without a session gets a plain 401 on API routes (`/api/*`), so
/// fetch can detect it, and a redirect on page routes: to `/setup` until the first passkey is
/// registered, then to `/login`. Bearer requests are validated as usual, so the
/// `POMB_BOOTSTRAP_TOKEN` bootstrap works before setup.
pub async fn auth_middleware(
    State(state): State<AppState>,
    matched: Option<MatchedPath>,
    mut req: Request,
    next: Next,
) -> Response {
    let route = matched
        .as_ref()
        .map_or(req.uri().path(), MatchedPath::as_str);
    let needed = required_permission(req.method(), route);

    let rated = !is_event_wait(req.method(), req.uri().path());

    // An explicit credential beats the ambient browser, and one that is not a Bearer token is no
    // credential at all
    let db = state.public();
    let now = chrono::Utc::now().timestamp();
    if req.headers().contains_key(AUTHORIZATION) {
        let validated = bearer_token_from_headers(req.headers())
            .ok_or(BearerRefusal::Invalid(ErrorCode::TokenInvalid))
            .and_then(|raw| validate_bearer(&db, &state, &raw));
        return match validated {
            Ok(Bearer {
                record: maybe_record,
                account,
            }) => {
                let credential = match &maybe_record {
                    Some(record) => CredentialKey::Token(record.id.clone()),
                    None => CredentialKey::Bootstrap,
                };
                let quota =
                    match meter_request(rated, None, || state.limits.check_credential(&credential))
                    {
                        Ok(quota) => quota,
                        Err(response) => return *response,
                    };
                let permissions = match &maybe_record {
                    Some(record) => record.effective_permissions(),
                    None => Preset::Admin.permissions(),
                };
                if maybe_record.is_some()
                    && let Some(needed) = needed
                    && !opens_route(req.method(), route, needed, &permissions)
                    && !open_to_every_token(route)
                {
                    let mut denied = permission_denied(needed);
                    apply_quota(quota, &mut denied);
                    return denied;
                }
                if let Some(record) = &maybe_record
                    && state.token_touch.claim_write(&record.id, now)
                {
                    let network = ClientIp::of(&state, req.extensions(), req.headers())
                        .network()
                        .to_string();
                    let agent = req.headers().get(USER_AGENT).map(|value| {
                        String::from_utf8_lossy(value.as_bytes())
                            .chars()
                            .take(MAX_USER_AGENT_CHARS)
                            .collect()
                    });
                    let _ = db.touch_api_token(&record.id, now, Some(network), agent);
                }
                let scope = match &maybe_record {
                    Some(record) => record.scope,
                    None => AuthScope::Admin,
                };
                let all = maybe_record.as_ref().is_some_and(|record| record.all);
                let issues_roots = maybe_record
                    .as_ref()
                    .is_some_and(ApiTokenRecord::may_issue_roots);
                let owner_integration = maybe_record
                    .as_ref()
                    .is_some_and(ApiTokenRecord::answers_as_owner);
                let boards = match &maybe_record {
                    Some(record) => record.boards.clone(),
                    None => BoardAccess::All,
                };
                let kind = match &maybe_record {
                    Some(_) => CredentialKind::Token,
                    None => CredentialKind::Bootstrap,
                };
                let expires_at = maybe_record.as_ref().and_then(|record| record.expires_at);
                let (account_id, handle, role) = match account {
                    Some(account) => (account.account_id(), account.username, account.role),
                    None => (AccountId::ownerless(), String::new(), AccountRole::Admin),
                };
                let quota =
                    match meter_request(rated, quota, || state.limits.check_account(&account_id)) {
                        Ok(quota) => quota,
                        Err(response) => return *response,
                    };
                db.touch_account(&account_id, now);
                let clock = db.time_format(&account_id);
                let role = match kind {
                    CredentialKind::Bootstrap => AccountRole::Admin,
                    _ => role,
                };
                req.extensions_mut().insert(AuthUser {
                    account_id,
                    handle,
                    role,
                    status: AccountStatus::Active,
                    username: API_TOKEN_ACTOR.to_string(),
                    kind,
                    token_name: maybe_record.as_ref().map(|record| record.name.clone()),
                    parent_token: maybe_record.as_ref().and_then(parent_token_of),
                    stamp: maybe_record
                        .as_ref()
                        .map(|record| record.stamp.clone())
                        .unwrap_or_default(),
                    preset: maybe_record
                        .as_ref()
                        .and_then(|record| record.preset.clone()),
                    token_id: maybe_record.map(|record| record.id),
                    scope,
                    permissions,
                    all,
                    issues_roots,
                    owner_integration,
                    boards,
                    expires_at,
                });
                let mut response = clock.scope(next.run(req)).await;
                apply_quota(quota, &mut response);
                response
            }
            Err(refusal) => refusal.into_response(),
        };
    }

    let user = match state.sign_in {
        SignIn::None(_) => owner_browser(&db, &state, req.headers()),
        SignIn::Passkey(_) => session_browser(&db, req.headers(), req.uri().path()),
    };
    match user {
        Ok(user) => {
            let quota = match meter_request(rated, None, || {
                state.limits.check_account(user.account_id())
            }) {
                Ok(quota) => quota,
                Err(response) => return *response,
            };
            db.touch_account(user.account_id(), now);
            let clock = db.time_format(user.account_id());
            req.extensions_mut().insert(user);
            let mut response = clock.scope(next.run(req)).await;
            apply_quota(quota, &mut response);
            response
        }
        Err(refusal) => refusal.into_response(),
    }
}

/// Counts a request against one bucket when `rated`, folding `held`, the quota an earlier bucket
/// left, with the bucket's own by [`Quota::tighter`]. A refusal comes back as the 429 response.
fn meter_request(
    rated: bool,
    held: Option<Quota>,
    check: impl FnOnce() -> Metered,
) -> Result<Option<Quota>, Box<Response>> {
    if !rated {
        return Ok(held);
    }
    let metered = check();
    let quota = held.map_or(metered.quota, |held| held.tighter(metered.quota));
    match metered.refusal {
        Some(refusal) => Err(Box::new(limited_response(refusal, quota))),
        None => Ok(Some(quota)),
    }
}

/// Sets the `X-RateLimit-*` headers of `quota` on `response` when a bucket counted the request.
fn apply_quota(quota: Option<Quota>, response: &mut Response) {
    if let Some(quota) = quota {
        quota.apply(response);
    }
}

/// Builds the 429 for a refused request with the `X-RateLimit-*` headers of the bucket that
/// refused.
fn limited_response(refusal: Refusal, quota: Quota) -> Response {
    let mut response = rate_limited_response(refusal);
    quota.apply(&mut response);
    response
}

/// The routes an account that waits for approval may reach: the page that says so, and sign-out.
pub(crate) const PENDING_ROUTES: [&str; 2] = ["/pending", "/logout"];

/// Why a browser request without a Bearer token gets no user.
#[derive(Debug)]
enum BrowserRefusal {
    /// When `--auth none` got a `Host` that is neither loopback nor the public URL's host.
    ForeignHost,
    /// When the owner could not be loaded.
    Internal(String),
    /// When an API route has no session.
    Unauthenticated,
    /// When a page route is asked before the first passkey exists.
    Setup,
    /// When a page route has no session.
    SignIn,
    /// When an API route is asked for an account that waits for approval.
    Pending,
    /// When a page route is asked for an account that waits for approval.
    AwaitingApproval,
    /// When an API route is asked for a suspended account.
    Suspended,
}

impl IntoResponse for BrowserRefusal {
    fn into_response(self) -> Response {
        match self {
            Self::ForeignHost => coded_response(
                StatusCode::FORBIDDEN,
                ErrorCode::Forbidden,
                "without sign-in this server answers only to loopback host names",
            ),
            Self::Internal(message) => coded_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::InternalError,
                message,
            ),
            Self::Unauthenticated => coded_response(
                StatusCode::UNAUTHORIZED,
                ErrorCode::Unauthenticated,
                "unauthorized",
            ),
            Self::Setup => Redirect::to("/setup").into_response(),
            Self::SignIn => Redirect::to("/login").into_response(),
            Self::Pending => account_pending(),
            Self::AwaitingApproval => Redirect::to("/pending").into_response(),
            Self::Suspended => account_suspended(),
        }
    }
}

/// Returns the owner, for a browser request under `--auth none`.
fn owner_browser(
    db: &PublicDb,
    state: &AppState,
    headers: &HeaderMap,
) -> Result<AuthUser, BrowserRefusal> {
    if let Some(host) = headers.get(HOST)
        && !host
            .to_str()
            .is_ok_and(|host| state.sign_in.serves_host(host))
    {
        return Err(BrowserRefusal::ForeignHost);
    }
    let owner = db
        .ensure_owner(DEFAULT_OWNER)
        .map_err(|error| BrowserRefusal::Internal(error.to_string()))?;
    Ok(browser_user(owner))
}

/// Returns the signed-in user behind the session cookie, for a browser request under
/// `--auth passkey`. An account that waits for approval reaches only [`PENDING_ROUTES`], and a
/// suspended one nothing.
fn session_browser(
    db: &PublicDb,
    headers: &HeaderMap,
    path: &str,
) -> Result<AuthUser, BrowserRefusal> {
    let session = session_token_from_headers(headers);
    let api = path.starts_with("/api/");
    match session
        .as_deref()
        .and_then(|token| user_for_token(db, token))
    {
        Some(user) => match user.status {
            AccountStatus::Active => Ok(user),
            AccountStatus::Pending if PENDING_ROUTES.contains(&path) => Ok(user),
            AccountStatus::Pending if api => Err(BrowserRefusal::Pending),
            AccountStatus::Pending => Err(BrowserRefusal::AwaitingApproval),
            AccountStatus::Suspended if api => Err(BrowserRefusal::Suspended),
            AccountStatus::Suspended => Err(BrowserRefusal::SignIn),
        },
        None if api => Err(BrowserRefusal::Unauthenticated),

        // Nobody can sign in before the first passkey exists, so setup comes first
        None if db.passkey_count().unwrap_or(1) == 0 => Err(BrowserRefusal::Setup),
        None => Err(BrowserRefusal::SignIn),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::db::Db;

    #[test]
    fn new_token_record_should_hold_the_permissions_of_its_scope_and_all_boards() {
        for scope in AuthScope::ALL {
            let (record, _) = new_api_token_record(&AccountId::ownerless(), "test", scope, None);
            assert!(record.scope == scope);
            assert!(record.permissions == scope.permissions());
            assert!(record.boards == BoardAccess::All);
        }
    }

    #[test]
    fn actor_should_expose_the_role_stamp_of_an_auth_user() {
        // Stamp a token issued as a role
        let stamp = RoleStamp {
            role_id: Some("role-1".to_string()),
            role_name: Some("reviewer".to_string()),
            label: Some("agent-3".to_string()),
        };

        // Build the user behind that token
        let user = AuthUser {
            account_id: AccountId::ownerless(),
            handle: "owner".to_string(),
            role: AccountRole::Admin,
            status: AccountStatus::Active,
            username: API_TOKEN_ACTOR.to_string(),
            kind: CredentialKind::Token,
            token_name: Some("worker".to_string()),
            token_id: None,
            parent_token: None,
            stamp: stamp.clone(),
            preset: None,
            scope: AuthScope::Read,
            permissions: AuthScope::Read.permissions(),
            all: false,
            issues_roots: false,
            owner_integration: false,
            boards: BoardAccess::All,
            expires_at: None,
        };

        // The actor and its owned stamp carry all three fields
        let actor = user.actor();
        assert_eq!(actor.stamp, Some(&stamp));
        assert_eq!(actor.role_stamp(), stamp);
        assert_eq!(Actor::SYSTEM.role_stamp(), RoleStamp::default());
    }

    #[test]
    fn writer_kind_should_read_owner_only_for_the_admin_session_or_a_marked_admin_token() {
        let user = |role, kind, marked| AuthUser {
            account_id: AccountId::ownerless(),
            handle: "owner".to_string(),
            role,
            status: AccountStatus::Active,
            username: "owner".to_string(),
            kind,
            token_name: None,
            token_id: None,
            parent_token: None,
            stamp: RoleStamp::default(),
            preset: None,
            scope: AuthScope::Admin,
            permissions: AuthScope::Admin.permissions(),
            all: false,
            issues_roots: false,
            owner_integration: marked,
            boards: BoardAccess::All,
            expires_at: None,
        };
        let cases = [
            (
                AccountRole::Admin,
                CredentialKind::Session,
                false,
                WriterKind::Owner,
            ),
            (
                AccountRole::Member,
                CredentialKind::Session,
                false,
                WriterKind::Agent,
            ),
            (
                AccountRole::Admin,
                CredentialKind::Token,
                true,
                WriterKind::Owner,
            ),
            (
                AccountRole::Admin,
                CredentialKind::Token,
                false,
                WriterKind::Agent,
            ),
            (
                AccountRole::Member,
                CredentialKind::Token,
                true,
                WriterKind::Agent,
            ),
            (
                AccountRole::Admin,
                CredentialKind::Bootstrap,
                true,
                WriterKind::Agent,
            ),
            (
                AccountRole::Admin,
                CredentialKind::Bootstrap,
                false,
                WriterKind::Agent,
            ),
        ];

        for (role, kind, marked, expected) in cases {
            assert_eq!(
                user(role, kind, marked).writer_kind(),
                expected,
                "{role:?} {kind:?} marked {marked}"
            );
        }
    }

    #[test]
    fn token_should_round_trip_and_verify() {
        let (record, raw) =
            new_api_token_record(&AccountId::ownerless(), "test", AuthScope::Read, None);
        assert!(raw.starts_with(API_TOKEN_PREFIX));
        assert_eq!(raw.len(), API_TOKEN_PREFIX.len() + 43);
        assert!(verify_api_token(&record, &raw));
        assert!(!verify_api_token(&record, "pomb_bogus"));

        // Tampered hash must not verify
        let mut tampered = record.clone();
        tampered.token_hash = "00".repeat(32);
        assert!(!verify_api_token(&tampered, &raw));
    }

    #[test]
    fn token_last4_should_match_tail() {
        let (record, raw) =
            new_api_token_record(&AccountId::ownerless(), "test", AuthScope::Work, None);
        assert!(raw.ends_with(&record.last4));
        assert_eq!(record.last4.len(), 4);
    }

    #[test]
    fn legacy_cf_token_should_still_authenticate() {
        let raw = "cf_0123456789abcdefghijklmnopqrstuvwxyzABCDEFG";
        let salt_hex = "00112233445566778899aabbccddeeff";
        let record = ApiTokenRecord {
            id: "legacy".into(),
            name: "legacy-bot".into(),
            prefix: "cf_".into(),
            last4: "DEFG".into(),
            token_hash: hash_api_token(raw, salt_hex).expect("hex salt is valid"),
            salt: salt_hex.into(),
            scope: AuthScope::Read,
            permissions: AuthScope::Read.permissions(),
            boards: BoardAccess::All,
            created_at: 0,
            last_used_at: None,
            last_used_network: None,
            last_used_agent: None,
            expires_at: None,
            account_id: String::new(),
            parent_id: None,
            parent_name: None,
            child_lifetime_hours: Hours::DEFAULT.get(),
            stamp: RoleStamp::default(),
            preset: None,
            all: false,
            issues_roots: false,
            owner_integration: false,
            issued_by: None,
        };
        assert!(!raw.starts_with(API_TOKEN_PREFIX));
        assert!(verify_api_token(&record, raw));

        let dir = tempfile::tempdir().expect("tempdir");
        let db = Db::connect(dir.path().join("legacy.redb").to_str().expect("utf8 path"))
            .expect("connect");
        db.create_api_token(&record).expect("store token");
        let found = db
            .find_api_token(raw)
            .expect("lookup")
            .expect("token found");
        assert_eq!(found.id, "legacy");
    }

    #[test]
    fn highest_should_pick_the_top_scope_and_refuse_unknown_names() {
        let names = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            AuthScope::highest(&names(&["read", "work", "read"])),
            Some(AuthScope::Work)
        );
        assert_eq!(AuthScope::highest(&names(&[])), None);
        assert_eq!(AuthScope::highest(&names(&["read", "write"])), None);
    }

    const OLD_ROUTE_SCOPES: &[(Method, &str, AuthScope)] = &[
        (
            Method::GET,
            "/api/boards/:id/calendar-feeds",
            AuthScope::Admin,
        ),
        (
            Method::POST,
            "/api/boards/:id/calendar-feeds",
            AuthScope::Admin,
        ),
        (
            Method::DELETE,
            "/api/boards/:id/calendar-feeds/:feed_id",
            AuthScope::Admin,
        ),
        (Method::POST, "/api/tasks", AuthScope::Work),
        (Method::PATCH, "/api/tasks/:id", AuthScope::Work),
        (Method::DELETE, "/api/tasks/:id", AuthScope::Provision),
        (
            Method::PUT,
            "/api/boards/:id/label-settings",
            AuthScope::Provision,
        ),
        (Method::POST, "/api/boards/:id/labels", AuthScope::Provision),
        (
            Method::PATCH,
            "/api/boards/:id/labels/:label",
            AuthScope::Provision,
        ),
        (
            Method::DELETE,
            "/api/boards/:id/labels/:label",
            AuthScope::Provision,
        ),
        (Method::POST, "/api/bin/:id/restore", AuthScope::Work),
        (Method::POST, "/api/tasks/:id/move", AuthScope::Work),
        (Method::POST, "/api/boards/:id/tasks/bulk", AuthScope::Work),
        (Method::POST, "/api/boards/:id/import", AuthScope::Work),
        (Method::POST, "/api/tasks/:id/watch", AuthScope::Work),
        (
            Method::POST,
            "/api/tasks/:id/checklist/:index",
            AuthScope::Work,
        ),
        (Method::POST, "/api/markdown/preview", AuthScope::Read),
        (Method::POST, "/api/tasks/:id/time", AuthScope::Work),
        (Method::POST, "/api/tasks/:id/subtasks", AuthScope::Work),
        (
            Method::DELETE,
            "/api/tasks/:id/subtasks",
            AuthScope::Provision,
        ),
        (
            Method::POST,
            "/api/tasks/:id/subtasks/template",
            AuthScope::Admin,
        ),
        (
            Method::DELETE,
            "/api/subtasks/templates/:id",
            AuthScope::Admin,
        ),
        (
            Method::POST,
            "/api/tasks/:id/subtasks/from-template",
            AuthScope::Work,
        ),
        (
            Method::PUT,
            "/api/tasks/:id/subtasks/order",
            AuthScope::Work,
        ),
        (
            Method::PATCH,
            "/api/tasks/:id/subtasks/:sub_id",
            AuthScope::Work,
        ),
        (
            Method::DELETE,
            "/api/tasks/:id/subtasks/:sub_id",
            AuthScope::Provision,
        ),
        (
            Method::POST,
            "/api/tasks/:id/subtasks/:sub_id/convert",
            AuthScope::Work,
        ),
        (Method::POST, "/api/tasks/:id/links", AuthScope::Work),
        (
            Method::DELETE,
            "/api/tasks/:id/links/:link_id",
            AuthScope::Work,
        ),
        (
            Method::PATCH,
            "/api/tasks/:id/links/:link_id",
            AuthScope::Work,
        ),
        (Method::PUT, "/api/tasks/:id/umbrella", AuthScope::Provision),
        (Method::POST, "/api/tasks/:id/seats", AuthScope::Work),
        (Method::DELETE, "/api/tasks/:id/seats", AuthScope::Work),
        (Method::POST, "/api/tasks/:id/seats/take", AuthScope::Work),
        (
            Method::POST,
            "/api/tasks/:id/seats/verdict",
            AuthScope::Work,
        ),
        (
            Method::POST,
            "/api/tasks/:id/seats/ask-again",
            AuthScope::Work,
        ),
        (Method::POST, "/api/tasks/:id/close", AuthScope::Work),
        (Method::POST, "/api/tasks/:id/reopen", AuthScope::Work),
        (Method::POST, "/api/tasks/:id/owner", AuthScope::Work),
        (Method::POST, "/api/tasks/:id/owner/renew", AuthScope::Work),
        (
            Method::POST,
            "/api/tasks/:id/owner/release",
            AuthScope::Work,
        ),
        (Method::POST, "/api/tasks/:id/comments", AuthScope::Work),
        (
            Method::PATCH,
            "/api/tasks/:id/comments/:comment_id",
            AuthScope::Work,
        ),
        (
            Method::DELETE,
            "/api/tasks/:id/comments/:comment_id",
            AuthScope::Work,
        ),
        (
            Method::POST,
            "/api/tasks/:id/comments/:comment_id/reactions",
            AuthScope::Work,
        ),
        (
            Method::POST,
            "/api/tasks/:id/comments/:comment_id/answer",
            AuthScope::Work,
        ),
        (
            Method::POST,
            "/api/tasks/:id/comments/:comment_id/proposal",
            AuthScope::Work,
        ),
        (Method::POST, "/api/tasks/:id/escalate", AuthScope::Work),
        (Method::POST, "/api/tasks/:id/attachments", AuthScope::Work),
        (
            Method::POST,
            "/api/tasks/:id/attachments/link",
            AuthScope::Work,
        ),
        (
            Method::POST,
            "/api/tasks/:id/attachments/document",
            AuthScope::Work,
        ),
        (
            Method::PUT,
            "/api/tasks/:id/attachments/:attachment_id/document",
            AuthScope::Work,
        ),
        (
            Method::PUT,
            "/api/tasks/:id/attachments/:attachment_id/file",
            AuthScope::Admin,
        ),
        (
            Method::PUT,
            "/api/tasks/:id/attachments/:attachment_id/cover",
            AuthScope::Work,
        ),
        (
            Method::DELETE,
            "/api/tasks/:id/attachments/:attachment_id/cover",
            AuthScope::Work,
        ),
        (
            Method::PATCH,
            "/api/tasks/:id/attachments/:attachment_id",
            AuthScope::Work,
        ),
        (
            Method::DELETE,
            "/api/tasks/:id/attachments/:attachment_id",
            AuthScope::Admin,
        ),
        (Method::GET, "/api/boards/:id/webhooks", AuthScope::Admin),
        (
            Method::GET,
            "/api/boards/:id/inbound-addresses",
            AuthScope::Admin,
        ),
        (
            Method::GET,
            "/b/:board_id/settings/add-from-email",
            AuthScope::Admin,
        ),
        (Method::GET, "/api/webhooks/:id/secret", AuthScope::Admin),
        (
            Method::GET,
            "/b/:board_id/settings/api-webhooks",
            AuthScope::Admin,
        ),
        (
            Method::GET,
            "/b/:board_id/settings/api-webhooks/new",
            AuthScope::Admin,
        ),
        (
            Method::GET,
            "/b/:board_id/settings/api-webhooks/:webhook_id",
            AuthScope::Admin,
        ),
        (Method::PUT, "/api/time/entries/:id", AuthScope::Admin),
        (Method::DELETE, "/api/time/entries/:id", AuthScope::Admin),
        (Method::DELETE, "/api/tasks/:id/time", AuthScope::Admin),
        (Method::POST, "/api/time/manual", AuthScope::Work),
        (Method::POST, "/api/timer/start", AuthScope::Work),
        (Method::POST, "/api/timer/stop", AuthScope::Work),
        (Method::POST, "/api/timer/retarget", AuthScope::Work),
        (Method::PUT, "/api/settings", AuthScope::Admin),
        (Method::POST, "/api/account/import", AuthScope::Admin),
        (
            Method::POST,
            "/api/settings/spent-bookmarks",
            AuthScope::Admin,
        ),
        (
            Method::DELETE,
            "/api/settings/spent-bookmarks/:name",
            AuthScope::Admin,
        ),
        (Method::POST, "/api/columns", AuthScope::Provision),
        (Method::PATCH, "/api/columns/:id", AuthScope::Provision),
        (Method::DELETE, "/api/columns/:id", AuthScope::Admin),
        (Method::POST, "/api/columns/:id/move", AuthScope::Provision),
        (
            Method::POST,
            "/api/boards/:id/limit-groups",
            AuthScope::Provision,
        ),
        (
            Method::PATCH,
            "/api/boards/:id/limit-groups/:group_id",
            AuthScope::Provision,
        ),
        (
            Method::DELETE,
            "/api/boards/:id/limit-groups/:group_id",
            AuthScope::Provision,
        ),
        (Method::POST, "/api/swimlanes", AuthScope::Provision),
        (Method::PATCH, "/api/swimlanes/:id", AuthScope::Provision),
        (Method::DELETE, "/api/swimlanes/:id", AuthScope::Admin),
        (
            Method::POST,
            "/api/swimlanes/:id/move",
            AuthScope::Provision,
        ),
        (
            Method::POST,
            "/api/boards/:id/swimlanes/merge",
            AuthScope::Admin,
        ),
        (Method::POST, "/api/boards/import", AuthScope::Provision),
        (Method::POST, "/api/boards", AuthScope::Provision),
        (Method::POST, "/api/dashboards", AuthScope::Provision),
        (Method::PATCH, "/api/dashboards/:id", AuthScope::Provision),
        (Method::DELETE, "/api/dashboards/:id", AuthScope::Provision),
        (
            Method::PUT,
            "/api/dashboards/:id/layout",
            AuthScope::Provision,
        ),
        (
            Method::POST,
            "/api/dashboards/:id/widgets",
            AuthScope::Provision,
        ),
        (
            Method::PATCH,
            "/api/dashboards/:id/widgets/:widget_id",
            AuthScope::Provision,
        ),
        (
            Method::DELETE,
            "/api/dashboards/:id/widgets/:widget_id",
            AuthScope::Provision,
        ),
        (Method::DELETE, "/api/boards/:id", AuthScope::Admin),
        (Method::PUT, "/api/boards/:id/config", AuthScope::Admin),
        (
            Method::PUT,
            "/api/boards/:id/limit-mode",
            AuthScope::Provision,
        ),
        (Method::POST, "/api/boards/:id/fields", AuthScope::Provision),
        (Method::PATCH, "/api/fields/:id", AuthScope::Provision),
        (Method::DELETE, "/api/fields/:id", AuthScope::Admin),
        (
            Method::POST,
            "/api/boards/:id/save-as-template",
            AuthScope::Provision,
        ),
        (Method::DELETE, "/api/templates/:id", AuthScope::Admin),
        (Method::POST, "/api/boards/:id/colors", AuthScope::Provision),
        (
            Method::PATCH,
            "/api/boards/:id/colors/:color_id",
            AuthScope::Provision,
        ),
        (
            Method::DELETE,
            "/api/boards/:id/colors/:color_id",
            AuthScope::Admin,
        ),
        (
            Method::POST,
            "/api/boards/:id/colors/copy-from",
            AuthScope::Admin,
        ),
        (Method::POST, "/api/v1/auth/tokens", AuthScope::Admin),
        (Method::POST, "/api/v1/auth/tokens/inspect", AuthScope::Read),
        (Method::PATCH, "/api/v1/auth/tokens/:id", AuthScope::Admin),
        (
            Method::POST,
            "/api/v1/auth/tokens/children",
            AuthScope::Provision,
        ),
        (
            Method::GET,
            "/api/v1/auth/tokens/children",
            AuthScope::Provision,
        ),
        (
            Method::DELETE,
            "/api/v1/auth/tokens/children",
            AuthScope::Provision,
        ),
        (
            Method::DELETE,
            "/api/v1/auth/tokens/children/:id",
            AuthScope::Provision,
        ),
        (
            Method::POST,
            "/api/v1/agent-roles/standard",
            AuthScope::Provision,
        ),
        (
            Method::PUT,
            "/api/v1/agent-roles/:id/boards/:board_id",
            AuthScope::Provision,
        ),
        (
            Method::DELETE,
            "/api/v1/agent-roles/:id/boards/:board_id",
            AuthScope::Provision,
        ),
        (
            Method::POST,
            "/api/v1/agent-roles/:id/boards/:board_id/revoke-tokens",
            AuthScope::Provision,
        ),
        (
            Method::POST,
            "/api/v1/agent-roles/:id/revoke-tokens",
            AuthScope::Provision,
        ),
        (
            Method::DELETE,
            "/api/v1/auth/tokens/:id/children",
            AuthScope::Admin,
        ),
        (Method::DELETE, "/api/v1/auth/tokens/:id", AuthScope::Admin),
        (Method::POST, "/api/v1/auth/passkeys", AuthScope::Admin),
        (
            Method::POST,
            "/api/v1/auth/passkeys/options",
            AuthScope::Admin,
        ),
        (
            Method::DELETE,
            "/api/v1/auth/passkeys/:id",
            AuthScope::Admin,
        ),
        (
            Method::POST,
            "/api/v1/auth/reauth/options",
            AuthScope::Admin,
        ),
        (Method::POST, "/api/v1/auth/reauth", AuthScope::Admin),
        (
            Method::POST,
            "/api/v1/auth/sessions/sign-out-others",
            AuthScope::Admin,
        ),
        (
            Method::DELETE,
            "/api/v1/auth/sessions/:id",
            AuthScope::Admin,
        ),
        (Method::GET, "/api/v1/backups", AuthScope::Admin),
        (Method::POST, "/api/v1/backups", AuthScope::Admin),
        (
            Method::POST,
            "/api/v1/account/recovery-code",
            AuthScope::Admin,
        ),
        (Method::POST, "/api/v1/account/delete", AuthScope::Admin),
        (Method::POST, "/api/v1/admin/invites", AuthScope::Admin),
        (
            Method::DELETE,
            "/api/v1/admin/invites/:id",
            AuthScope::Admin,
        ),
        (Method::PUT, "/api/v1/backups/settings", AuthScope::Admin),
        (
            Method::POST,
            "/api/v1/admin/accounts/:id/approve",
            AuthScope::Admin,
        ),
        (
            Method::POST,
            "/api/v1/admin/accounts/:id/suspend",
            AuthScope::Admin,
        ),
        (
            Method::POST,
            "/api/v1/admin/accounts/:id/unsuspend",
            AuthScope::Admin,
        ),
        (
            Method::DELETE,
            "/api/v1/admin/accounts/:id",
            AuthScope::Admin,
        ),
        (Method::PUT, "/api/v1/admin/settings", AuthScope::Admin),
        (Method::POST, "/logout", AuthScope::Admin),
        (Method::POST, "/device", AuthScope::Admin),
        (Method::POST, "/device/approve", AuthScope::Admin),
        (Method::POST, "/device/deny", AuthScope::Admin),
    ];

    fn old_required_scope(method: &Method, path: &str) -> AuthScope {
        let default = match *method {
            Method::GET | Method::HEAD | Method::OPTIONS => AuthScope::Read,
            _ => AuthScope::Admin,
        };
        OLD_ROUTE_SCOPES
            .iter()
            .find(|(listed, pattern, _)| listed == method && *pattern == path)
            .map_or(default, |&(_, _, scope)| scope)
    }

    #[test]
    fn required_permission_should_be_none_for_an_unlisted_route() {
        let permission = |method: Method, path| required_permission(&method, path);
        assert_eq!(permission(Method::GET, "/api/not-classified"), None);
        assert_eq!(permission(Method::PATCH, "/api/boards/:id"), None);
        assert_eq!(permission(Method::PUT, "/api/tasks/:id"), None);
    }

    #[test]
    fn required_permission_should_read_the_listed_entry() {
        let permission = |method: Method, path| required_permission(&method, path);
        assert_eq!(
            permission(Method::GET, "/api/tasks/:id"),
            Some(Permission::TasksRead)
        );
        assert_eq!(
            permission(Method::HEAD, "/api/tasks/:id"),
            Some(Permission::TasksRead)
        );
        assert_eq!(
            permission(Method::POST, "/api/tasks"),
            Some(Permission::TasksCreate)
        );
        assert_eq!(
            permission(Method::POST, "/api/markdown/preview"),
            Some(Permission::TasksRead)
        );
        assert_eq!(
            permission(Method::DELETE, "/api/boards/:id"),
            Some(Permission::BoardsDelete)
        );
        assert_eq!(
            permission(Method::GET, "/api/boards/:id/calendar-feeds"),
            Some(Permission::FeedsManage)
        );
        assert_eq!(
            permission(Method::HEAD, "/api/boards/{id}/calendar-feeds"),
            Some(Permission::FeedsManage)
        );
    }

    /// Every (method, path) the router registers behind the auth layer, read from its source.
    fn registered_routes() -> Vec<(String, String)> {
        let source = include_str!("routes.rs");
        let start = source.find("pub fn router(").expect("router fn");
        let end = start + source[start..].find(".route_layer(").expect("route_layer");
        let body = &source[start..end];
        let mut found = Vec::new();
        for call in body.split(".route(").skip(1) {
            let path = call.split('"').nth(1).expect("route path");
            let handlers = &call[call.find('"').unwrap() + path.len() + 2..];
            for method in ["get", "post", "put", "patch", "delete"] {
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
    fn route_permissions_should_cover_every_route_behind_the_auth_layer() {
        let routes = registered_routes();
        assert!(routes.len() > 100, "parsed only {} routes", routes.len());
        for (method, path) in &routes {
            let listed = ROUTE_PERMISSIONS
                .iter()
                .any(|(m, pattern, _)| m.as_str() == method && pattern == path);
            assert!(
                listed,
                "{method} {path} has no ROUTE_PERMISSIONS entry, so the gate would not guard it"
            );
        }
        for (method, pattern, _) in ROUTE_PERMISSIONS {
            assert!(
                routes
                    .iter()
                    .any(|(m, p)| m.as_str() == method.as_str() && p == pattern),
                "ROUTE_PERMISSIONS lists {method} {pattern}, which the router does not register"
            );
        }
    }

    #[test]
    fn route_alternates_should_name_a_listed_route_and_another_permission() {
        for (method, pattern, alternate) in ROUTE_ALTERNATES {
            let primary = required_permission(method, pattern);
            assert!(
                primary.is_some(),
                "{method} {pattern} is not in ROUTE_PERMISSIONS"
            );
            assert_ne!(primary, Some(*alternate), "{method} {pattern}");
        }
    }

    #[test]
    fn route_permissions_should_list_each_route_once() {
        let mut seen = HashSet::new();
        for (method, pattern, _) in ROUTE_PERMISSIONS {
            assert!(
                seen.insert((method.as_str(), *pattern)),
                "ROUTE_PERMISSIONS lists {method} {pattern} twice"
            );
        }
    }

    #[test]
    fn each_preset_should_reach_exactly_the_routes_its_old_scope_reached() {
        for (method, path) in registered_routes() {
            let verb = Method::from_bytes(method.as_bytes()).expect("method name");
            let permission = required_permission(&verb, &path).expect("listed route");
            if permission.lowest_preset().is_none() {
                continue;
            }
            let old = old_required_scope(&verb, &path);
            for (preset, scope) in Preset::ALL.iter().zip(AuthScope::ALL) {
                let reaches = preset.contains(permission);
                assert_eq!(
                    reaches,
                    scope >= old,
                    "{method} {path} needs {} and used to need {}, for preset {}",
                    permission.name(),
                    old.as_str(),
                    preset.name()
                );
            }
        }
    }

    #[test]
    fn token_should_expire_only_after_its_expires_at() {
        let now = 1_700_000_000i64;
        let mut record = ApiTokenRecord {
            id: "x".into(),
            name: "r".into(),
            prefix: "pomb_".into(),
            last4: "abcd".into(),
            token_hash: "h".into(),
            salt: "s".into(),
            scope: AuthScope::Read,
            permissions: AuthScope::Read.permissions(),
            boards: BoardAccess::All,
            created_at: 0,
            last_used_at: None,
            last_used_network: None,
            last_used_agent: None,
            expires_at: None,
            account_id: String::new(),
            parent_id: None,
            parent_name: None,
            child_lifetime_hours: Hours::DEFAULT.get(),
            stamp: RoleStamp::default(),
            preset: None,
            all: false,
            issues_roots: false,
            owner_integration: false,
            issued_by: None,
        };
        assert!(!record.is_expired(now));
        record.expires_at = Some(now + 60);
        assert!(!record.is_expired(now));
        record.expires_at = Some(now - 1);
        assert!(record.is_expired(now));
    }

    #[test]
    fn bearer_should_parse_headers() {
        let mut headers = HeaderMap::new();
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_static("Bearer pomb_abc123"),
        );
        assert_eq!(
            bearer_token_from_headers(&headers).as_deref(),
            Some("pomb_abc123")
        );
        let empty = HeaderMap::new();
        assert_eq!(bearer_token_from_headers(&empty), None);
        let mut bad = HeaderMap::new();
        bad.insert(AUTHORIZATION, HeaderValue::from_static("Bearer "));
        assert_eq!(bearer_token_from_headers(&bad), None);
    }

    #[test]
    fn should_accept_bearer_scheme_in_any_case() {
        for scheme in ["bearer", "BEARER", "BeArEr"] {
            let mut headers = HeaderMap::new();
            let value = format!("{scheme} pomb_abc123");
            headers.insert(AUTHORIZATION, HeaderValue::from_str(&value).unwrap());
            assert_eq!(
                bearer_token_from_headers(&headers).as_deref(),
                Some("pomb_abc123"),
                "{scheme}"
            );
        }
    }

    #[test]
    fn should_reject_malformed_authorization_headers() {
        for value in [
            "bearer",
            "BEARER ",
            "Basic pomb_abc123",
            "Bearercf_abc123",
            "é",
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(AUTHORIZATION, HeaderValue::from_str(value).unwrap());
            assert_eq!(bearer_token_from_headers(&headers), None, "{value}");
        }
    }

    #[test]
    fn none_mode_should_refuse_a_listen_address_that_is_not_loopback() {
        for host in ["0.0.0.0", "192.168.1.5", "::", "pomb.example.com"] {
            assert_eq!(
                SignIn::new(AuthChoice::Chosen(AuthMode::None), host, None)
                    .map(|sign_in| sign_in.mode()),
                Err(SignInProblem::NotLoopback(host.to_string())),
                "{host}"
            );
        }
        for host in [
            "127.0.0.1",
            "127.8.9.10",
            "::1",
            "[::1]",
            "localhost",
            "LocalHost",
        ] {
            assert_eq!(
                SignIn::new(AuthChoice::Chosen(AuthMode::None), host, None)
                    .map(|sign_in| sign_in.mode()),
                Ok(AuthMode::None),
                "{host}"
            );
        }
        let message = SignInProblem::NotLoopback("0.0.0.0".to_string()).to_string();
        assert!(message.contains("loopback"), "{message}");
    }

    #[test]
    fn passkey_mode_should_refuse_to_start_without_a_public_url() {
        assert_eq!(
            SignIn::new(AuthChoice::Chosen(AuthMode::Passkey), "0.0.0.0", None)
                .map(|sign_in| sign_in.mode()),
            Err(SignInProblem::MissingPublicUrl)
        );
        assert!(matches!(
            SignIn::new(
                AuthChoice::Chosen(AuthMode::Passkey),
                "0.0.0.0",
                Some("http://192.168.1.10:3000")
            ),
            Err(SignInProblem::RelyingParty(_))
        ));
        let sign_in = SignIn::new(
            AuthChoice::Chosen(AuthMode::Passkey),
            "0.0.0.0",
            Some("https://pomb.example.com"),
        )
        .expect("passkey mode");
        assert_eq!(sign_in.mode(), AuthMode::Passkey);
        assert!(
            SignInProblem::MissingPublicUrl
                .to_string()
                .contains("POMB_PUBLIC_URL")
        );
    }

    #[test]
    fn default_mode_should_refuse_a_public_url_beyond_loopback() {
        let start = |choice, url| SignIn::new(choice, "127.0.0.1", Some(url)).map(|s| s.mode());
        assert_eq!(
            start(AuthChoice::Default, "https://pomb.example.com"),
            Err(SignInProblem::ImplicitNone(
                "https://pomb.example.com".to_string()
            ))
        );
        assert_eq!(
            start(AuthChoice::Default, "http://127.0.0.1:3000"),
            Ok(AuthMode::None)
        );
        assert_eq!(
            start(AuthChoice::Default, "http://localhost:3000"),
            Ok(AuthMode::None)
        );
        assert_eq!(
            start(
                AuthChoice::Chosen(AuthMode::None),
                "https://pomb.example.com"
            ),
            Ok(AuthMode::None)
        );
        let message =
            SignInProblem::ImplicitNone("https://pomb.example.com".to_string()).to_string();
        assert!(message.contains("--auth passkey"), "{message}");
        assert!(message.contains("--auth none"), "{message}");
    }

    #[test]
    fn multi_mode_should_need_passkey_sign_in() {
        let none =
            SignIn::new(AuthChoice::Chosen(AuthMode::None), "127.0.0.1", None).expect("none mode");
        assert_eq!(
            none.check_mode(InstanceMode::Multi),
            Err(SignInProblem::MultiNeedsPasskey)
        );
        assert_eq!(none.check_mode(InstanceMode::Single), Ok(()));
        let passkey = SignIn::new(
            AuthChoice::Chosen(AuthMode::Passkey),
            "0.0.0.0",
            Some("https://pomb.example.com"),
        )
        .expect("passkey mode");
        assert_eq!(passkey.check_mode(InstanceMode::Multi), Ok(()));
        assert!(
            SignInProblem::MultiNeedsPasskey
                .to_string()
                .contains("--auth passkey")
        );
    }

    #[test]
    fn none_mode_should_refuse_a_trusted_proxy() {
        let none =
            SignIn::new(AuthChoice::Chosen(AuthMode::None), "127.0.0.1", None).expect("none mode");
        for proxy in [TrustProxy::Cloudflare, TrustProxy::Forwarded] {
            assert_eq!(
                none.check_proxy(proxy),
                Err(SignInProblem::ProxiedNone(proxy))
            );
        }
        assert_eq!(none.check_proxy(TrustProxy::None), Ok(()));
        let passkey = SignIn::new(
            AuthChoice::Chosen(AuthMode::Passkey),
            "0.0.0.0",
            Some("https://pomb.example.com"),
        )
        .expect("passkey mode");
        assert_eq!(passkey.check_proxy(TrustProxy::Cloudflare), Ok(()));
        let message = SignInProblem::ProxiedNone(TrustProxy::Cloudflare).to_string();
        assert!(message.contains("--trust-proxy cloudflare"), "{message}");
    }

    #[test]
    fn recovery_code_should_verify_in_any_case_and_refuse_others() {
        let (row, code) = new_recovery_code(0);
        assert!(verify_recovery_code(Some(&row), &code));
        assert!(verify_recovery_code(
            Some(&row),
            &code.replace('-', " ").to_uppercase()
        ));
        assert!(!row.hash.contains(&code.replace('-', "")));
        let (_, other) = new_recovery_code(0);
        assert!(!verify_recovery_code(Some(&row), &other));
        assert!(!verify_recovery_code(Some(&row), ""));
        assert!(!verify_recovery_code(None, &code));
    }

    #[test]
    fn handle_should_normalize_to_lowercase_within_its_rules() {
        assert_eq!(normalize_handle(" Chip_S-1 ").as_deref(), Some("chip_s-1"));
        assert_eq!(normalize_handle("abc").as_deref(), Some("abc"));
        let longest = "a".repeat(MAX_HANDLE_LEN);
        assert_eq!(normalize_handle(&longest), Some(longest.clone()));
        for bad in [
            "ab",
            "a b",
            "a.b",
            "émile",
            "",
            &"a".repeat(MAX_HANDLE_LEN + 1),
        ] {
            assert_eq!(normalize_handle(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn none_mode_should_keep_running_when_the_public_url_cannot_bind_passkeys() {
        let sign_in = SignIn::new(
            AuthChoice::Chosen(AuthMode::None),
            "127.0.0.1",
            Some("http://192.168.1.10:3000"),
        )
        .expect("none mode");
        assert!(sign_in.relying_party().is_none());
    }

    /// `Secure` is only present when asked for, because a `Secure` cookie sent over plain HTTP is
    /// dropped by the browser.
    #[test]
    fn session_cookie_should_set_secure_flag_only_when_asked() {
        let plain = session_cookie_secure("tok", false);
        assert!(!plain.contains("Secure"));
        assert!(plain.contains("HttpOnly"));
        let https = session_cookie_secure("tok", true);
        assert!(https.contains("; Secure"));
    }

    /// HTTPS detection honors the TLS-terminating proxy headers.
    #[test]
    fn request_should_be_https_from_proxy_headers() {
        assert!(!request_is_https(&HeaderMap::new()));
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-proto", HeaderValue::from_static("http"));
        assert!(!request_is_https(&headers));
        headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        assert!(request_is_https(&headers));

        // First entry wins on a comma list (standard proxy behavior)
        headers.insert("x-forwarded-proto", HeaderValue::from_static("https, http"));
        assert!(request_is_https(&headers));
        let mut forwarded = HeaderMap::new();
        forwarded.insert(
            "forwarded",
            HeaderValue::from_static("for=1.2.3.4;proto=https;by=9.9.9.9"),
        );
        assert!(request_is_https(&forwarded));
    }
}
