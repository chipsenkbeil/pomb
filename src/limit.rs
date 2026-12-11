//! In-memory request limits: a token bucket per Bearer credential, one per account shared by its
//! sessions and tokens, one per issuing token for the child tokens it mints, and a sliding window
//! per client IP.
//!
//! [`Limits`] reads the time from a clock that production sets to `Instant::now` and tests
//! replace with a hand-driven one. Its numbers come from the instance's [`RateLimits`], swapped
//! live when the admin saves them. State is per server instance, so a restart clears it. Idle
//! entries are dropped on a sweep, so a flood of distinct credentials or addresses cannot grow
//! the maps without bound.

use std::cmp::Ordering;
use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::fmt;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, FromRequestParts, Request, State};
use axum::http::header::RETRY_AFTER;
use axum::http::request::Parts;
use axum::http::{Extensions, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::Response;

use crate::AppState;
use crate::api_error::{ErrorCode, coded_response};
use crate::auth::AuthMode;
use crate::models::{AccountId, RateLimits};

/// A source of the current time.
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// A refused request, with how long the caller should wait before trying again.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// Whole seconds to wait, never less than one.
    pub retry_after_secs: u64,
}

impl Refusal {
    fn after(wait: Duration) -> Self {
        Self {
            retry_after_secs: wait.as_secs_f64().ceil().max(1.0) as u64,
        }
    }
}

/// What a token bucket holds after it counted a request, as the `X-RateLimit-*` headers report it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Quota {
    /// Requests a full bucket allows at once.
    pub limit: u32,
    /// Whole requests the bucket still holds.
    pub remaining: u32,
    /// Whole seconds until the bucket is full again.
    pub reset_secs: u64,
}

impl Quota {
    /// The `X-RateLimit-Limit` header.
    const LIMIT_HEADER: HeaderName = HeaderName::from_static("x-ratelimit-limit");
    /// The `X-RateLimit-Remaining` header.
    const REMAINING_HEADER: HeaderName = HeaderName::from_static("x-ratelimit-remaining");
    /// The `X-RateLimit-Reset` header.
    const RESET_HEADER: HeaderName = HeaderName::from_static("x-ratelimit-reset");

    /// Returns whichever of the two quotas leaves the caller less room, the later reset on a tie.
    #[must_use]
    pub fn tighter(self, other: Self) -> Self {
        match self.remaining.cmp(&other.remaining) {
            Ordering::Less => self,
            Ordering::Greater => other,
            Ordering::Equal if self.reset_secs >= other.reset_secs => self,
            Ordering::Equal => other,
        }
    }

    /// Sets the three `X-RateLimit-*` headers on `response`.
    pub fn apply(self, response: &mut Response) {
        let headers = response.headers_mut();
        headers.insert(Self::LIMIT_HEADER, HeaderValue::from(self.limit));
        headers.insert(Self::REMAINING_HEADER, HeaderValue::from(self.remaining));
        headers.insert(Self::RESET_HEADER, HeaderValue::from(self.reset_secs));
    }
}

/// What a bucket answered a request with, and what it holds afterwards.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Metered {
    /// What the bucket holds after it counted, or refused, the request.
    pub quota: Quota,
    /// Set when the bucket was empty and refused the request.
    pub refusal: Option<Refusal>,
}

/// Identifies what a request is counted against: the Bearer credential it is made with, or the
/// account its sessions and tokens share.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum CredentialKey {
    Token(String),
    Bootstrap,
    /// Every request to one inbound address.
    Inbound(String),
    /// Every session and token of one account.
    Account(String),
}

/// How fast one bucket refills, and how much it holds.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Rate {
    /// Requests a full bucket allows at once.
    pub burst: f64,
    /// Requests added back each second.
    pub per_second: f64,
}

impl Rate {
    /// Returns the rate of a bucket that holds `burst` and refills `per_second`.
    #[must_use]
    pub fn new(burst: u32, per_second: u32) -> Self {
        Self {
            burst: f64::from(burst),
            per_second: f64::from(per_second),
        }
    }
}

#[derive(Debug)]
struct Bucket {
    tokens: f64,
    refilled_at: Instant,
}

#[derive(Debug)]
struct BucketMap {
    buckets: HashMap<CredentialKey, Bucket>,
    swept_at: Instant,
}

/// A token bucket per key, each refilling at the [`Rate`] its check is given.
#[derive(Clone, Debug)]
pub struct Buckets {
    state: Arc<Mutex<BucketMap>>,
}

impl Buckets {
    const SWEEP_EVERY: Duration = Duration::from_secs(10);

    fn new(now: Instant) -> Self {
        Self {
            state: Arc::new(Mutex::new(BucketMap {
                buckets: HashMap::new(),
                swept_at: now,
            })),
        }
    }

    /// Spends one request from the key's bucket, or says how long until one is free.
    pub fn check(&self, key: &CredentialKey, now: Instant, rate: Rate) -> Result<(), Refusal> {
        match self.meter(key, now, rate).refusal {
            Some(refusal) => Err(refusal),
            None => Ok(()),
        }
    }

    /// Says whether the key's bucket holds a request, or how long until one is free, spending none.
    pub fn peek(&self, key: &CredentialKey, now: Instant, rate: Rate) -> Result<(), Refusal> {
        let state = lock(&self.state);
        let tokens = state
            .buckets
            .get(key)
            .map_or(rate.burst, |bucket| Self::refilled(bucket, now, rate));
        if tokens >= 1.0 {
            Ok(())
        } else {
            let missing = 1.0 - tokens;
            Err(Refusal::after(Duration::from_secs_f64(
                missing / rate.per_second,
            )))
        }
    }

    /// Spends one request from the key's bucket and reports what the bucket holds afterwards.
    pub fn meter(&self, key: &CredentialKey, now: Instant, rate: Rate) -> Metered {
        let mut state = lock(&self.state);
        if now.saturating_duration_since(state.swept_at) >= Self::SWEEP_EVERY {
            state
                .buckets
                .retain(|_, bucket| Self::refilled(bucket, now, rate) < rate.burst);
            state.swept_at = now;
        }
        let bucket = state.buckets.entry(key.clone()).or_insert_with(|| Bucket {
            tokens: rate.burst,
            refilled_at: now,
        });
        bucket.tokens = Self::refilled(bucket, now, rate);
        bucket.refilled_at = now;
        let refusal = if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            None
        } else {
            let missing = 1.0 - bucket.tokens;
            Some(Refusal::after(Duration::from_secs_f64(
                missing / rate.per_second,
            )))
        };
        let refill = (rate.burst - bucket.tokens) / rate.per_second;
        Metered {
            quota: Quota {
                limit: rate.burst as u32,
                remaining: bucket.tokens as u32,
                reset_secs: refill.ceil() as u64,
            },
            refusal,
        }
    }

    fn refilled(bucket: &Bucket, now: Instant, rate: Rate) -> f64 {
        let idle = now
            .saturating_duration_since(bucket.refilled_at)
            .as_secs_f64();
        (bucket.tokens + idle * rate.per_second).min(rate.burst)
    }
}

#[derive(Debug)]
struct WindowMap {
    hits: HashMap<IpAddr, VecDeque<Instant>>,
    swept_at: Instant,
}

/// Leading bits of an IPv6 address that share one request window: a /64 is the smallest network
/// a site is routinely given.
const IPV6_WINDOW_PREFIX_BITS: u32 = 64;

/// Leading bits of an IPv6 address that share what one client may hold at once, such as started
/// passkey ceremonies and pending device requests: a /48 is as much as one site is routinely
/// given, so a client cannot spread its holdings over the /64s of its own range.
const IPV6_HOLDER_PREFIX_BITS: u32 = 48;

/// Returns the network a client address counts against: an IPv4 address (mapped into IPv6 or
/// not) as itself, and an IPv6 address as its leading `v6_prefix_bits`.
fn client_network(ip: IpAddr, v6_prefix_bits: u32) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let mask = u128::MAX << (128 - v6_prefix_bits);
                IpAddr::V6(Ipv6Addr::from(u128::from(v6) & mask))
            }
        },
    }
}

/// A sliding window per client network: at most `max_hits` requests in any `window`. An IPv6
/// client counts by its /64.
#[derive(Clone, Debug)]
pub struct Window {
    window: Duration,
    state: Arc<Mutex<WindowMap>>,
}

impl Window {
    fn new(window: Duration, now: Instant) -> Self {
        Self {
            window,
            state: Arc::new(Mutex::new(WindowMap {
                hits: HashMap::new(),
                swept_at: now,
            })),
        }
    }

    /// Records a request from `ip`, or says how long until its oldest one leaves the window when
    /// it already holds `max_hits`.
    pub fn check(&self, ip: IpAddr, now: Instant, max_hits: usize) -> Result<(), Refusal> {
        let mut state = lock(&self.state);
        if now.saturating_duration_since(state.swept_at) >= self.window {
            state.hits.retain(|_, hits| self.prune(hits, now));
            state.swept_at = now;
        }
        let hits = state
            .hits
            .entry(client_network(ip, IPV6_WINDOW_PREFIX_BITS))
            .or_default();
        self.prune(hits, now);
        if hits.len() >= max_hits {
            let oldest = hits.front().copied().unwrap_or(now);
            let wait = self
                .window
                .saturating_sub(now.saturating_duration_since(oldest));
            return Err(Refusal::after(wait));
        }
        hits.push_back(now);
        Ok(())
    }

    fn prune(&self, hits: &mut VecDeque<Instant>, now: Instant) -> bool {
        while hits
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) >= self.window)
        {
            hits.pop_front();
        }
        !hits.is_empty()
    }
}

/// The per-IP limit that applies to a request, by route.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum IpScope {
    Login,
    DeviceStart,
    /// Registering an account through an invite.
    Register,
    /// Posting mail to an inbound address that does not exist.
    InboundMiss,
    /// Recovering an account with its recovery code.
    Recover,
}

impl IpScope {
    fn of(method: &Method, path: &str) -> Option<Self> {
        match (method, path) {
            (
                &Method::POST,
                "/api/v1/auth/sign-in/options"
                | "/api/v1/auth/sign-in"
                | "/api/v1/auth/setup/options"
                | "/api/v1/auth/setup",
            ) => Some(Self::Login),
            (&Method::POST, "/api/v1/auth/device") => Some(Self::DeviceStart),
            (&Method::POST, "/api/v1/auth/register/options" | "/api/v1/auth/register") => {
                Some(Self::Register)
            }
            (&Method::POST, "/api/v1/auth/recover/options" | "/api/v1/auth/recover") => {
                Some(Self::Recover)
            }
            _ => None,
        }
    }
}

/// Every limit the server enforces, the numbers they follow and the clock they share.
#[derive(Clone)]
pub struct Limits {
    credentials: Buckets,
    accounts: Buckets,
    inbound: Buckets,
    mints: Buckets,
    device_start: Window,
    login: Window,
    register: Window,
    recover: Window,
    inbound_misses: Window,
    settings: Arc<RwLock<RateLimits>>,
    clock: Clock,
}

impl Limits {
    /// Requests one inbound address takes at once from a full bucket.
    pub const INBOUND_BURST: u32 = 20;
    /// Requests added back to an inbound address's bucket each second.
    pub const INBOUND_PER_SECOND: u32 = 1;
    /// Child tokens one issuing token may mint at once.
    pub const MINT_BURST: u32 = 20;
    /// Seconds an issuing token waits for each child token it mints after its burst.
    pub const MINT_SECONDS_PER_TOKEN: f64 = 2.0;
    /// How long a per-IP request counts against the limit.
    pub const WINDOW: Duration = Duration::from_secs(60);

    /// Builds the default limits around the wall clock.
    pub fn new() -> Self {
        Self::with_clock(Arc::new(Instant::now))
    }

    /// Builds the default limits around `clock`.
    pub fn with_clock(clock: Clock) -> Self {
        let now = clock();
        Self {
            credentials: Buckets::new(now),
            accounts: Buckets::new(now),
            inbound: Buckets::new(now),
            mints: Buckets::new(now),
            device_start: Window::new(Self::WINDOW, now),
            login: Window::new(Self::WINDOW, now),
            register: Window::new(Self::WINDOW, now),
            recover: Window::new(Self::WINDOW, now),
            inbound_misses: Window::new(Self::WINDOW, now),
            settings: Arc::new(RwLock::new(RateLimits::default())),
            clock,
        }
    }

    /// Returns the numbers the limits follow.
    #[must_use]
    pub fn settings(&self) -> RateLimits {
        *self
            .settings
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Makes every clone of these limits follow `settings` from the next request on.
    pub fn apply(&self, settings: &RateLimits) {
        *self
            .settings
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = *settings;
    }

    /// Spends one request from the Bearer credential's bucket.
    pub fn check_credential(&self, key: &CredentialKey) -> Metered {
        let settings = self.settings();
        let rate = Rate::new(settings.token_burst, settings.token_per_second);
        self.credentials.meter(key, (self.clock)(), rate)
    }

    /// Spends one request from the bucket `account`'s sessions and tokens share.
    pub fn check_account(&self, account: &AccountId) -> Metered {
        let settings = self.settings();
        let rate = Rate::new(settings.account_burst, settings.account_per_second);
        let key = CredentialKey::Account(account.as_str().to_string());
        self.accounts.meter(&key, (self.clock)(), rate)
    }

    /// Spends one request from the bucket of inbound address `id`.
    pub fn check_inbound(&self, id: &str) -> Result<(), Refusal> {
        let rate = Rate::new(Self::INBOUND_BURST, Self::INBOUND_PER_SECOND);
        let key = CredentialKey::Inbound(id.to_string());
        self.inbound.check(&key, (self.clock)(), rate)
    }

    /// Refuses when the issuing token `issuer` holds no mint, without spending one.
    pub fn check_mint(&self, issuer: &str) -> Result<(), Refusal> {
        let key = CredentialKey::Token(issuer.to_string());
        self.mints.peek(&key, (self.clock)(), Self::mint_rate())
    }

    /// Spends one mint from the bucket of the issuing token `issuer` once its child is stored.
    pub fn spend_mint(&self, issuer: &str) {
        let key = CredentialKey::Token(issuer.to_string());
        self.mints.meter(&key, (self.clock)(), Self::mint_rate());
    }

    /// Returns the rate the child token mints refill at.
    #[must_use]
    fn mint_rate() -> Rate {
        Rate {
            burst: f64::from(Self::MINT_BURST),
            per_second: 1.0 / Self::MINT_SECONDS_PER_TOKEN,
        }
    }

    /// Records a request from `ip` against the limit for `scope`.
    pub fn check_ip(&self, scope: IpScope, ip: IpAddr) -> Result<(), Refusal> {
        let window = match scope {
            IpScope::Login => &self.login,
            IpScope::DeviceStart => &self.device_start,
            IpScope::Register => &self.register,
            IpScope::Recover => &self.recover,
            IpScope::InboundMiss => &self.inbound_misses,
        };
        let max_hits = self.settings().ip_per_minute as usize;
        window.check(ip, (self.clock)(), max_hits)
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Limits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Limits(..)")
    }
}

/// Which proxy in front of the server names the client, chosen with `--trust-proxy`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum TrustProxy {
    /// No proxy: the client is the peer address, and no header counts.
    #[default]
    None,
    /// cloudflared on the same host: the `CF-Connecting-IP` header of a loopback peer.
    Cloudflare,
    /// A reverse proxy on the same host: the last `X-Forwarded-For` entry of a loopback peer.
    Forwarded,
}

impl TrustProxy {
    /// Returns the value `--trust-proxy` takes for this proxy.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Cloudflare => "cloudflare",
            Self::Forwarded => "forwarded",
        }
    }

    /// Returns the header that names the client, absent when no proxy is trusted.
    #[must_use]
    pub fn header(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Cloudflare => Some("cf-connecting-ip"),
            Self::Forwarded => Some("x-forwarded-for"),
        }
    }
}

/// Whether a request from a trusted proxy arrived without the header that names its client.
static PROXY_HEADER_MISSING: AtomicBool = AtomicBool::new(false);

/// The proxies a header can name the client for.
const PROXIES: [TrustProxy; 2] = [TrustProxy::Cloudflare, TrustProxy::Forwarded];

/// Whether a loopback request carried a proxy header while no proxy is trusted.
static PROXY_HEADERS_IGNORED: AtomicBool = AtomicBool::new(false);

/// Returns the warning for the loopback `peer` that named a client in a proxy header while no
/// proxy is trusted. Under [`AuthMode::None`] a trusted proxy is refused at startup, so the
/// warning points to `--auth passkey` instead of a proxy setting.
fn proxy_ignored_warning(peer: IpAddr, auth: AuthMode) -> String {
    match auth {
        AuthMode::None => format!(
            "pomb: a request from {peer} names a client in a proxy header, which is ignored, \
             so every client of that proxy shares one address; only --auth passkey can trust \
             a proxy header"
        ),
        AuthMode::Passkey => format!(
            "pomb: a request from {peer} names a client in a proxy header, which \
             POMB_TRUST_PROXY=none ignores, so every client of that proxy shares one \
             address; set POMB_TRUST_PROXY to cloudflare or forwarded"
        ),
    }
}

/// Logs, the first time only, that the loopback `peer` named a client in a proxy header that
/// [`TrustProxy::None`] ignores.
fn warn_proxy_ignored(peer: IpAddr, headers: &HeaderMap, auth: AuthMode) {
    let proxied = PROXIES
        .iter()
        .filter_map(|proxy| proxy.header())
        .any(|header| headers.contains_key(header));
    if proxied && !PROXY_HEADERS_IGNORED.swap(true, AtomicOrdering::Relaxed) {
        eprintln!("{}", proxy_ignored_warning(peer, auth));
    }
}

/// Finds the address a request really came from, the one place the server derives it. A loopback
/// peer is the trusted proxy, whose header names the client: the `CF-Connecting-IP` value under
/// [`TrustProxy::Cloudflare`] and the last `X-Forwarded-For` entry under
/// [`TrustProxy::Forwarded`]. Any other peer, and every peer under [`TrustProxy::None`], is the
/// client itself. A proxied request without a usable header counts as its peer, which is logged
/// the first time. A request with no peer address shares one unspecified address.
pub fn client_ip(
    peer: Option<IpAddr>,
    headers: &HeaderMap,
    trust: TrustProxy,
    auth: AuthMode,
) -> IpAddr {
    let Some(peer) = peer.map(|ip| ip.to_canonical()) else {
        return IpAddr::from([0, 0, 0, 0]);
    };
    let Some(header) = trust.header().filter(|_| peer.is_loopback()) else {
        if peer.is_loopback() {
            warn_proxy_ignored(peer, headers, auth);
        }
        return peer;
    };
    let named = headers
        .get_all(header)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .filter_map(|value| value.rsplit(',').next())
        .next_back()
        .and_then(|entry| entry.trim().parse::<IpAddr>().ok());
    match named {
        Some(ip) => ip.to_canonical(),
        None => {
            if !PROXY_HEADER_MISSING.swap(true, AtomicOrdering::Relaxed) {
                eprintln!(
                    "pomb: A request from the proxy carried no usable {header} header, so it \
                     counts as {peer}. Check --trust-proxy."
                );
            }
            peer
        }
    }
}

/// The client address of a request, as [`client_ip`] finds it under the server's
/// [`TrustProxy`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ClientIp(pub IpAddr);

impl ClientIp {
    /// Returns the client address of a request with `extensions` and `headers`.
    pub(crate) fn of(state: &AppState, extensions: &Extensions, headers: &HeaderMap) -> Self {
        let peer = extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(addr)| addr.ip());
        let auth = state.sign_in.mode();
        Self(client_ip(peer, headers, state.trust_proxy, auth))
    }

    /// Returns the network whose holdings the client shares: its IPv4 address, or its IPv6 /48.
    #[must_use]
    pub fn network(self) -> IpAddr {
        client_network(self.0, IPV6_HOLDER_PREFIX_BITS)
    }
}

#[axum::async_trait]
impl FromRequestParts<AppState> for ClientIp {
    type Rejection = Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        Ok(Self::of(state, &parts.extensions, &parts.headers))
    }
}

/// Builds the coded 429 for a refused request, tagged `rate_limited` and carrying `Retry-After`.
pub fn rate_limited_response(refusal: Refusal) -> Response {
    let seconds = refusal.retry_after_secs;
    let mut response = coded_response(
        StatusCode::TOO_MANY_REQUESTS,
        ErrorCode::RateLimited,
        format!(
            "rate limit exceeded, retry in {seconds} {}",
            if seconds == 1 { "second" } else { "seconds" }
        ),
    );
    response
        .headers_mut()
        .insert(RETRY_AFTER, HeaderValue::from(seconds));
    response
}

/// Middleware that limits the passkey sign-in, setup, registration and recovery endpoints and
/// `POST /api/v1/auth/device` per client IP.
pub async fn ip_limits(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let Some(scope) = IpScope::of(req.method(), req.uri().path()) else {
        return next.run(req).await;
    };
    let ClientIp(ip) = ClientIp::of(&state, req.extensions(), req.headers());
    match state.limits.check_ip(scope, ip) {
        Ok(()) => next.run(req).await,
        Err(refusal) => rate_limited_response(refusal),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Requests a full token bucket allows by default.
    const BURST: usize = RateLimits::DEFAULT_TOKEN_BURST as usize;
    /// Requests one address gets per window by default.
    const PER_IP: usize = RateLimits::DEFAULT_IP_PER_MINUTE as usize;
    /// A window that takes one request per address.
    const ONE_HIT: usize = 1;
    /// Seconds a per-IP request counts.
    const WINDOW_SECS: u64 = Limits::WINDOW.as_secs();
    /// The sign-in that may trust a proxy header.
    const PASSKEY: AuthMode = AuthMode::Passkey;

    fn secs(base: Instant, secs: u64) -> Instant {
        base + Duration::from_secs(secs)
    }

    fn token(id: &str) -> CredentialKey {
        CredentialKey::Token(id.to_string())
    }

    fn rate() -> Rate {
        Rate::new(
            RateLimits::DEFAULT_TOKEN_BURST,
            RateLimits::DEFAULT_TOKEN_PER_SECOND,
        )
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().expect("ip")
    }

    #[test]
    fn credential_should_refuse_the_request_after_the_burst() {
        let now = Instant::now();
        let limits = Buckets::new(now);
        for _ in 0..BURST {
            assert_eq!(limits.check(&token("a"), now, rate()), Ok(()));
        }
        assert_eq!(
            limits.check(&token("a"), now, rate()),
            Err(Refusal {
                retry_after_secs: 1
            })
        );
        assert_eq!(limits.check(&token("b"), now, rate()), Ok(()));
    }

    #[test]
    fn meter_should_report_what_the_bucket_holds_after_each_request() {
        let now = Instant::now();
        let limits = Buckets::new(now);
        let first = limits.meter(&token("a"), now, rate());
        assert_eq!(first.refusal, None);
        assert_eq!(
            first.quota,
            Quota {
                limit: RateLimits::DEFAULT_TOKEN_BURST,
                remaining: RateLimits::DEFAULT_TOKEN_BURST - 1,
                reset_secs: 1,
            }
        );
        for _ in 1..BURST {
            limits.meter(&token("a"), now, rate());
        }
        let refused = limits.meter(&token("a"), now, rate());
        assert!(refused.refusal.is_some());
        assert_eq!(refused.quota.remaining, 0);
        assert_eq!(
            refused.quota.reset_secs,
            u64::from(RateLimits::DEFAULT_TOKEN_BURST / RateLimits::DEFAULT_TOKEN_PER_SECOND)
        );
    }

    #[test]
    fn quota_should_keep_the_tighter_of_two() {
        let roomy = Quota {
            limit: 100,
            remaining: 90,
            reset_secs: 1,
        };
        let tight = Quota {
            limit: 10,
            remaining: 2,
            reset_secs: 4,
        };
        let later = Quota {
            reset_secs: 9,
            ..tight
        };
        assert_eq!(roomy.tighter(tight), tight);
        assert_eq!(tight.tighter(roomy), tight);
        assert_eq!(tight.tighter(later), later);
        assert_eq!(later.tighter(tight), later);
    }

    #[test]
    fn credential_should_refill_the_default_requests_a_second() {
        let now = Instant::now();
        let limits = Buckets::new(now);
        for _ in 0..BURST {
            limits.check(&token("a"), now, rate()).expect("burst");
        }
        let later = now + Duration::from_millis(500);
        for _ in 0..RateLimits::DEFAULT_TOKEN_PER_SECOND / 2 {
            assert_eq!(limits.check(&token("a"), later, rate()), Ok(()));
        }
        assert!(limits.check(&token("a"), later, rate()).is_err());
        assert_eq!(limits.check(&token("a"), secs(later, 5), rate()), Ok(()));
    }

    #[test]
    fn credential_should_drop_idle_buckets_on_a_sweep() {
        let now = Instant::now();
        let limits = Buckets::new(now);
        for n in 0..50 {
            limits
                .check(&token(&n.to_string()), now, rate())
                .expect("first");
        }
        limits
            .check(&CredentialKey::Bootstrap, secs(now, 20), rate())
            .expect("sweeps");
        assert_eq!(lock(&limits.state).buckets.len(), 1);
    }

    #[test]
    fn window_should_refuse_the_eleventh_request_in_a_minute() {
        let now = Instant::now();
        let window = Window::new(Limits::WINDOW, now);
        for n in 0..PER_IP as u64 {
            assert_eq!(
                window.check(ip("203.0.113.9"), secs(now, n), PER_IP),
                Ok(())
            );
        }
        assert_eq!(
            window.check(ip("203.0.113.9"), secs(now, PER_IP as u64), PER_IP),
            Err(Refusal {
                retry_after_secs: WINDOW_SECS - PER_IP as u64
            })
        );
        assert_eq!(
            window.check(ip("203.0.113.10"), secs(now, PER_IP as u64), PER_IP),
            Ok(())
        );
        assert_eq!(
            window.check(ip("203.0.113.9"), secs(now, WINDOW_SECS), PER_IP),
            Ok(())
        );
    }

    #[test]
    fn window_should_count_an_ipv6_client_by_its_slash_64() {
        let now = Instant::now();
        let window = Window::new(Limits::WINDOW, now);
        for n in 0..PER_IP as u16 {
            let rotated = IpAddr::from([0x2001, 0xdb8, 0, 1, n, n, n, n]);
            assert_eq!(window.check(rotated, now, PER_IP), Ok(()));
        }
        assert!(
            window
                .check(ip("2001:db8:0:1:ffff::1"), now, PER_IP)
                .is_err()
        );
        assert_eq!(window.check(ip("2001:db8:0:2::1"), now, PER_IP), Ok(()));
        let single = Window::new(Limits::WINDOW, now);
        assert_eq!(single.check(ip("::ffff:203.0.113.9"), now, ONE_HIT), Ok(()));
        assert!(
            single.check(ip("203.0.113.9"), now, ONE_HIT).is_err(),
            "a mapped address counts as its IPv4 address"
        );
        assert_eq!(single.check(ip("203.0.113.10"), now, ONE_HIT), Ok(()));
    }

    #[test]
    fn client_network_should_hold_an_ipv6_client_by_its_slash_48() {
        let network = |text| ClientIp(ip(text)).network();
        assert_eq!(network("2001:db8:1:2::1"), network("2001:db8:1:ffff::9"));
        assert_ne!(network("2001:db8:1::1"), network("2001:db8:2::1"));
        assert_eq!(network("::ffff:203.0.113.9"), ip("203.0.113.9"));
        assert_ne!(network("203.0.113.9"), network("203.0.113.10"));
    }

    #[test]
    fn window_should_drop_idle_addresses_on_a_sweep() {
        let now = Instant::now();
        let window = Window::new(Limits::WINDOW, now);
        for n in 0..200u8 {
            window
                .check(IpAddr::from([10, 0, 0, n]), now, PER_IP)
                .expect("first");
        }
        window
            .check(ip("203.0.113.9"), secs(now, WINDOW_SECS + 1), PER_IP)
            .expect("sweeps");
        assert_eq!(lock(&window.state).hits.len(), 1);
    }

    #[tokio::test]
    async fn rate_limited_response_should_pluralize_the_wait() {
        let message = |retry_after_secs| async move {
            let response = rate_limited_response(Refusal { retry_after_secs });
            let bytes = axum::body::to_bytes(response.into_body(), 1024)
                .await
                .expect("body");
            String::from_utf8(bytes.to_vec()).expect("utf8")
        };
        assert_eq!(message(1).await, "rate limit exceeded, retry in 1 second");
        assert_eq!(message(2).await, "rate limit exceeded, retry in 2 seconds");
    }

    /// Returns headers that name a client both ways a proxy can.
    fn proxied() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            "1.1.1.1, 198.51.100.7".parse().expect("value"),
        );
        headers.insert("cf-connecting-ip", "203.0.113.44".parse().expect("value"));
        headers
    }

    #[test]
    fn client_ip_should_trust_no_header_without_a_proxy() {
        let headers = proxied();
        for peer in ["127.0.0.1", "::1", "203.0.113.9"] {
            assert_eq!(
                client_ip(Some(ip(peer)), &headers, TrustProxy::None, PASSKEY),
                ip(peer)
            );
        }
    }

    #[test]
    fn client_ip_should_trust_cf_connecting_ip_only_from_a_loopback_peer() {
        let headers = proxied();
        let trust = TrustProxy::Cloudflare;
        for loopback in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            assert_eq!(
                client_ip(Some(ip(loopback)), &headers, trust, PASSKEY),
                ip("203.0.113.44")
            );
        }
        assert_eq!(
            client_ip(Some(ip("198.51.100.1")), &headers, trust, PASSKEY),
            ip("198.51.100.1")
        );
        let mut forwarded_only = HeaderMap::new();
        forwarded_only.insert("x-forwarded-for", "198.51.100.7".parse().expect("value"));
        assert_eq!(
            client_ip(Some(ip("127.0.0.1")), &forwarded_only, trust, PASSKEY),
            ip("127.0.0.1"),
            "a missing header counts as the peer, never another header"
        );
    }

    #[test]
    fn client_ip_should_trust_the_last_forwarded_for_entry_only_from_a_loopback_peer() {
        let mut headers = proxied();
        let trust = TrustProxy::Forwarded;
        assert_eq!(
            client_ip(Some(ip("127.0.0.1")), &headers, trust, PASSKEY),
            ip("198.51.100.7")
        );
        assert_eq!(
            client_ip(Some(ip("::ffff:127.0.0.1")), &headers, trust, PASSKEY),
            ip("198.51.100.7")
        );
        assert_eq!(
            client_ip(Some(ip("203.0.113.9")), &headers, trust, PASSKEY),
            ip("203.0.113.9")
        );
        assert_eq!(
            client_ip(Some(ip("127.0.0.1")), &HeaderMap::new(), trust, PASSKEY),
            ip("127.0.0.1")
        );
        headers.insert("x-forwarded-for", "garbage".parse().expect("value"));
        assert_eq!(
            client_ip(Some(ip("127.0.0.1")), &headers, trust, PASSKEY),
            ip("127.0.0.1")
        );
    }

    #[test]
    fn proxy_warning_under_auth_none_should_not_advise_a_trust_proxy() {
        let warning = proxy_ignored_warning(ip("127.0.0.1"), AuthMode::None);
        assert!(!warning.contains("POMB_TRUST_PROXY"), "{warning}");
        assert!(!warning.contains("cloudflare"), "{warning}");
        assert!(!warning.contains("forwarded"), "{warning}");
        assert!(warning.contains("--auth passkey"), "{warning}");
    }

    #[test]
    fn proxy_warning_under_passkey_should_advise_a_trust_proxy() {
        let warning = proxy_ignored_warning(ip("127.0.0.1"), AuthMode::Passkey);
        assert_eq!(
            warning,
            "pomb: a request from 127.0.0.1 names a client in a proxy header, which \
             POMB_TRUST_PROXY=none ignores, so every client of that proxy shares one \
             address; set POMB_TRUST_PROXY to cloudflare or forwarded"
        );
    }
}
