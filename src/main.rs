//! Pomb: a small self-hosted kanban board with pomodoro time tracking.
//!
//! `pomb serve` starts the server and `pomb` with no command prints this help and exits 2.
//! Its configuration is command-line flags, or the matching environment variables. Everything has a
//! sane default, so `pomb serve` with no further arguments just works.
//!
//! - `--auth` / `POMB_AUTH`: browser sign-in, `none` (default, loopback only) or `passkey`
//! - `--mode` / `POMB_MODE`: `single` (default, one account) or `multi` (the admin plus the
//!   members it invites or approves), which needs `--auth passkey`
//! - `--host` / `HOST`: bind address (default 127.0.0.1)
//! - `--port` / `PORT`: HTTP port (default 3000)
//! - `--database-path` / `DATABASE_PATH`: database file
//!   (default `~/.local/share/pomb/pomb.redb`, honoring XDG variables)
//! - `--backup-dir` / `POMB_BACKUP_DIR`: where database backups are written
//!   (default: a `backups` directory beside the database file). Whether backups run, how often and
//!   how many are kept are settings in the browser, off until the owner turns them on.
//! - `--update-record` / `POMB_UPDATE_RECORD`: the file where the host's update agent writes the
//!   result of its last run (default: unset). `GET /api/v1/version` then reports its status and
//!   release id as `last_update`, and reports null while the file is unset, missing or unreadable.
//! - `--public-url` / `POMB_PUBLIC_URL`: externally visible base URL, e.g.
//!   `https://pomb.example.com` (default: taken from the request `Host` header). `--auth passkey`
//!   needs it, and its host is the passkey relying party.
//! - `--trust-proxy` / `POMB_TRUST_PROXY`: which proxy on this host names the client, `none`
//!   (default), `cloudflare` or `forwarded`
//! - `--ai-url` / `POMB_AI_URL`: base URL of an OpenAI-compatible endpoint, such as
//!   `http://127.0.0.1:11434/v1` (default: unset, which turns AI off and makes no outbound call)
//! - `--ai-model` / `POMB_AI_MODEL`: the model every AI call names (default `review`)
//! - `--ai-busy-models` / `POMB_AI_BUSY_MODELS`: comma-separated ids of loaded models that an AI
//!   call waits for instead of evicting (default: none)
//!
//! `pomb archive --database-path FILE --out DIR` writes every board of every account in the
//! database file to `DIR/<account handle>/<board name>-<board id>.tar.gz`, each a `board.json`
//! plus the board's attachment files, and an `account.json` of settings, saved templates and
//! untied time beside them for each account. It opens the file read-only and needs no server,
//! and it stops with an error while a server holds the file.
//!
//! `pomb upgrade check --database-path FILE` opens a scratch copy of a database file writable, as a
//! start does, so redb repairs a file that was not closed cleanly, then runs every start-up step
//! of `Db::connect` on it: the schema upgrade, the compaction, the start-up passes and the
//! attachment check. It prints `pomb: FILE upgrades from schema version N to M` (or `is at schema
//! version M`) and exits 0, or prints one error line and exits 1, naming the stamped and the
//! newest supported version for a file from a newer build. It changes the file and the attachments
//! directory named after it and no other file, and stops with an error while a server holds the
//! file, so run it only on a copy.
//!
//! Under `pomb serve`, without `--auth`, a public URL whose host is not loopback stops the start,
//! since a proxy in front would open the board to everyone it serves, and `--auth none` with a
//! `--trust-proxy` other than `none` stops it for the same reason. Under `--auth passkey` the owner
//! registers the first passkey on the /setup page with the setup code the server prints.

mod ai;
mod api_error;
mod archive;
mod auth;
mod backup;
mod board_cli;
mod client;
mod csrf;
mod db;
mod disk;
mod egress;
mod image;
mod labels;
mod layouts;
mod limit;
mod markdown;
mod models;
mod passkey;
mod permissions;
mod routes;
mod rules;
mod search;
mod taskjson;
mod text;
mod webhook;

use std::fmt;
use std::future::IntoFuture;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ai::{AiClient, AiUrlProblem};
use anyhow::Context;
use auth::{AuthChoice, AuthMode, SignIn, SignInProblem};
use board_cli::BoardArgs;
use clap::parser::ValueSource;
use clap::{ArgMatches, CommandFactory, FromArgMatches, Parser, Subcommand};
pub use db::{AppState, Db};
use db::{ModeSwitch, OfflineDb};
use directories::ProjectDirs;
use limit::TrustProxy;
use models::{InstanceMode, count_noun};
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::sync::watch;

/// How long in-flight requests get to finish after SIGTERM or SIGINT before
/// the server drops them; systemd's 90 s stop timeout must stay above it.
const SHUTDOWN_DRAIN: Duration = Duration::from_secs(10);

/// Longest DNS name, in characters.
const MAX_DNS_NAME_LEN: usize = 253;

/// Longest label between the dots of a DNS name, in characters.
const MAX_DNS_LABEL_LEN: usize = 63;

#[cfg(test)]
pub(crate) const BODY_LIMIT_BYTES: usize = 1024 * 1024;

/// The `--help` text after the options: what each sign-in mode means and how to recover.
const AFTER_LONG_HELP: &str = "\
Sign-in:
  --auth none     No sign-in. Every browser request is the owner's, so pomb refuses to start
                  unless --host is loopback (127.0.0.0/8, ::1 or localhost) and --trust-proxy is
                  none. API tokens still need to be valid. It is the default, but without --auth
                  pomb also refuses a POMB_PUBLIC_URL whose host is not loopback: name --auth none
                  to serve such a URL through a trusted network, or use --auth passkey.
  --auth passkey  The owner signs in with a passkey. POMB_PUBLIC_URL is required, and its host
                  is the passkey relying party. While no passkey exists, pomb prints a one-time
                  setup code at each start, and /setup registers the first passkey with it.

Accounts:
  --mode single   One account, the admin, which owns every board. It is the default.
  --mode multi    The admin invites members from Settings > Invites, and each account sees only
                  its own boards, tasks and tokens. It needs --auth passkey. Switching a single
                  instance to multi keeps its data with the admin. Switching back is refused while
                  more than one account exists.

Lost every passkey:
  1. Restart with --auth none and --trust-proxy none on a loopback --host, keeping
     POMB_PUBLIC_URL.
  2. Open Settings > Passkeys at the public URL and add a passkey. Until step 3 anyone who
     reaches that URL is the owner, so keep this window short.
  3. Restart with --auth passkey.
  Under --mode multi an account instead recovers at /recover with its handle and recovery code.";

#[derive(Parser)]
#[command(
    name = "pomb",
    version,
    about = "Pomb: a self-hosted kanban board with pomodoro time tracking",
    arg_required_else_help = true
)]
struct Args {
    /// The command to run.
    #[command(subcommand)]
    command: Command,
}

/// What `pomb serve` starts the server with.
#[derive(clap::Args)]
struct ServeArgs {
    /// How browsers sign in: `none` (no sign-in, loopback only) or `passkey`. API tokens work in
    /// both.
    #[arg(long, env = "POMB_AUTH", value_enum, default_value = "none")]
    auth: AuthMode,

    /// How many accounts the instance serves: `single` (one, the admin) or `multi` (the admin plus
    /// the members it invites). `multi` needs `--auth passkey`.
    #[arg(long, env = "POMB_MODE", value_enum, default_value = "single")]
    mode: InstanceMode,

    /// IP address or host name to bind to; `--auth none` allows only loopback.
    #[arg(long, env = "HOST", default_value = "127.0.0.1")]
    host: String,

    /// HTTP port to listen on; 0 picks a free port.
    #[arg(long, env = "PORT", default_value_t = 3000)]
    port: u16,

    /// Path to the database file.
    #[arg(long, env = "DATABASE_PATH")]
    database_path: Option<PathBuf>,

    /// Directory that database backups are written to, by default a `backups` directory beside
    /// the database file. The schedule is a setting in the browser, off until turned on.
    #[arg(long, env = "POMB_BACKUP_DIR")]
    backup_dir: Option<PathBuf>,

    /// File where the host's update agent records the result of its last run. `GET
    /// /api/v1/version` then reports that result's status and release id. Unset, it reports none.
    #[arg(long, env = "POMB_UPDATE_RECORD")]
    update_record: Option<PathBuf>,

    /// Externally visible base URL: `http://` or `https://`, then host and optional port, with no
    /// path. It sets the device-flow verification link and the OpenAPI server entry. Unset, the
    /// request `Host` header is used. `--auth passkey` needs it, and its host is the passkey
    /// relying party.
    #[arg(long, env = "POMB_PUBLIC_URL")]
    public_url: Option<String>,

    /// Which proxy on this host names the client of each request, for the per-address limits:
    /// `none` (the peer address), `cloudflare` (`CF-Connecting-IP` from cloudflared) or
    /// `forwarded` (the last `X-Forwarded-For` entry from a reverse proxy). The header counts
    /// only from a loopback peer.
    #[arg(long, env = "POMB_TRUST_PROXY", value_enum, default_value = "none")]
    trust_proxy: TrustProxy,

    /// Base URL of an OpenAI-compatible endpoint for AI calls, `http://` or `https://` and a host,
    /// such as `http://127.0.0.1:11434/v1`. Unset, AI is off: no client is built and no call is
    /// made.
    #[arg(long, env = "POMB_AI_URL")]
    ai_url: Option<String>,

    /// The model every AI call names.
    #[arg(long, env = "POMB_AI_MODEL", default_value = "review")]
    ai_model: String,

    /// Comma-separated ids of models that the endpoint reports as loaded and that an AI call waits
    /// for, up to 10 minutes, instead of evicting.
    #[arg(long, env = "POMB_AI_BUSY_MODELS", value_delimiter = ',')]
    ai_busy_models: Vec<String>,
}

/// The commands of `pomb`.
#[derive(Subcommand)]
enum Command {
    /// Starts the server.
    ///
    /// Every option has an environment variable, and the defaults serve one account on loopback
    /// port 3000.
    #[command(after_long_help = AFTER_LONG_HELP)]
    Serve(Box<ServeArgs>),

    /// Writes every board of every account in a database file as a `.tar.gz` of `board.json` and
    /// the board's attachment files, without a server.
    Archive(ArchiveArgs),

    /// Reads a board from a running server.
    ///
    /// The server is `POMB_URL` and the token is `POMB_API_TOKEN`, or with --token-stdin the first
    /// line of stdin. Neither holds the token as a flag value, so it never shows in a process list
    /// or in this help.
    #[command(after_long_help = board_cli::AFTER_LONG_HELP)]
    Board(BoardArgs),

    /// Checks a database file against this build before an upgrade.
    Upgrade(UpgradeArgs),
}

/// What `pomb upgrade` runs.
#[derive(clap::Args)]
struct UpgradeArgs {
    /// The upgrade step to run.
    #[command(subcommand)]
    command: UpgradeCommand,
}

/// The steps of `pomb upgrade`.
#[derive(Subcommand)]
enum UpgradeCommand {
    /// Opens a scratch copy of a database file writable, as a start does, and runs every start-up
    /// step of the database on it.
    ///
    /// It repairs a file that was not closed cleanly, upgrades its schema and runs the start-up
    /// passes and the attachment check. It changes the file and the attachments directory named
    /// after it and no other file, and refuses one that a running pomb holds open. Run it on a
    /// copy, never on the live file. It prints one line and exits 0 when the file passes, and
    /// prints one line and exits 1 when it cannot, for example on a file from a newer schema
    /// version or a task row this build cannot decode.
    Check(UpgradeCheckArgs),
}

/// What `pomb upgrade check` opens.
#[derive(clap::Args)]
struct UpgradeCheckArgs {
    /// Path to the copy of the database file to upgrade. There is no default, so a bare run never
    /// changes the live file.
    #[arg(long)]
    database_path: PathBuf,
}

/// What `pomb archive` reads and writes.
#[derive(clap::Args)]
struct ArchiveArgs {
    /// Path to the database file to read.
    #[arg(long, env = "DATABASE_PATH")]
    database_path: Option<PathBuf>,

    /// Directory the archives go to, as `<account handle>/<board name>-<board id>.tar.gz` and
    /// `<account handle>/account.json`.
    #[arg(long)]
    out: PathBuf,
}

/// What is wrong with a public URL.
#[derive(Debug, PartialEq, Eq)]
enum PublicUrlProblem {
    /// When the URL does not start with http:// or https://.
    Scheme,
    /// When the URL has an empty host.
    EmptyHost,
    /// When the URL has an IPv6 host without brackets.
    UnbracketedIpv6,
    /// When the URL contains user information.
    Userinfo,
    /// When the URL has a path, query or fragment.
    Path,
    /// When the URL contains whitespace.
    Whitespace,
    /// When the host is not a valid DNS name or IP address.
    BadHost(String),
    /// When the port is not a number from 1 to 65535.
    BadPort(String),
}

impl fmt::Display for PublicUrlProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scheme => f.write_str("must start with http:// or https://"),
            Self::EmptyHost => f.write_str("has an empty host"),
            Self::UnbracketedIpv6 => f.write_str("has an IPv6 host without brackets"),
            Self::Userinfo => f.write_str("must not contain user information (user@)"),
            Self::Path => f.write_str("must not have a path, query or fragment"),
            Self::Whitespace => f.write_str("must not contain whitespace"),
            Self::BadHost(host) => {
                write!(
                    f,
                    "has host `{host}`, which is not a valid DNS name or IP address"
                )
            }
            Self::BadPort(port) => {
                write!(
                    f,
                    "has port `{port}`, which is not a number from 1 to 65535"
                )
            }
        }
    }
}

/// Where the public URL setting came from, for the startup error.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum PublicUrlSource {
    Flag,
    Env,
}

impl fmt::Display for PublicUrlSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Flag => "--public-url",
            Self::Env => "POMB_PUBLIC_URL",
        })
    }
}

impl PublicUrlSource {
    fn of(matches: &ArgMatches) -> Self {
        match matches.value_source("public_url") {
            Some(ValueSource::EnvVariable) => Self::Env,
            _ => Self::Flag,
        }
    }
}

/// Trims the public URL and drops trailing slashes. A blank value counts as unset. Anything but
/// `http://` or `https://` followed by a DNS name, IPv4 or bracketed IPv6 address and an optional
/// port from 1 to 65535 is an error.
fn normalize_public_url(raw: Option<&str>) -> Result<Option<String>, PublicUrlProblem> {
    let Some(raw) = raw.map(str::trim) else {
        return Ok(None);
    };
    if raw.trim_end_matches('/').is_empty() {
        return Ok(None);
    }
    let Some((scheme, rest)) = raw
        .strip_prefix("https://")
        .map(|rest| ("https://", rest))
        .or_else(|| raw.strip_prefix("http://").map(|rest| ("http://", rest)))
    else {
        return Err(PublicUrlProblem::Scheme);
    };
    let authority = rest.trim_end_matches('/');
    if authority.contains(char::is_whitespace) {
        return Err(PublicUrlProblem::Whitespace);
    }
    if authority.contains(['/', '?', '#']) {
        return Err(PublicUrlProblem::Path);
    }
    if authority.contains('@') {
        return Err(PublicUrlProblem::Userinfo);
    }
    if !authority.starts_with('[') && authority.matches(':').count() > 1 {
        return Err(PublicUrlProblem::UnbracketedIpv6);
    }
    let (host, port) = split_host_port(authority);
    if host.is_empty() {
        return Err(PublicUrlProblem::EmptyHost);
    }
    if !is_valid_host(host) {
        return Err(PublicUrlProblem::BadHost(host.to_string()));
    }
    if let Some(port) = port
        && !is_valid_port(port)
    {
        return Err(PublicUrlProblem::BadPort(port.to_string()));
    }
    Ok(Some(format!("{scheme}{authority}")))
}

/// Splits `host`, `host:port` and `[v6]:port`; the host keeps its brackets.
fn split_host_port(authority: &str) -> (&str, Option<&str>) {
    let colon = if authority.starts_with('[') {
        authority
            .find(']')
            .and_then(|close| authority[close..].find(':').map(|at| close + at))
    } else {
        authority.find(':')
    };
    match colon {
        Some(at) => (&authority[..at], Some(&authority[at + 1..])),
        None => (authority, None),
    }
}

fn is_valid_port(port: &str) -> bool {
    port.bytes().all(|byte| byte.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|port| port >= 1)
}

fn is_valid_host(host: &str) -> bool {
    if let Some(inner) = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    {
        return inner.parse::<Ipv6Addr>().is_ok();
    }
    if host.parse::<Ipv4Addr>().is_ok() {
        return true;
    }
    let labels: Vec<&str> = host.split('.').collect();
    let numeric_tld = labels
        .last()
        .is_some_and(|tld| tld.bytes().all(|b| b.is_ascii_digit()));
    host.len() <= MAX_DNS_NAME_LEN && !numeric_tld && labels.iter().all(|label| is_dns_label(label))
}

fn is_dns_label(label: &str) -> bool {
    (1..=MAX_DNS_LABEL_LEN).contains(&label.len())
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// Default database location: `~/.local/share/pomb/pomb.redb`
/// (or `$XDG_DATA_HOME/pomb/pomb.redb` when set).
fn default_database_path() -> PathBuf {
    let base = ProjectDirs::from("", "", "pomb")
        .map(|dirs| dirs.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("pomb.redb")
}

/// Writes every board in the database file `args` names to the directory it names, and exits with
/// status 1 and a message when the file cannot be read or an archive cannot be written.
fn run_archive(args: ArchiveArgs) {
    let database_path = args.database_path.unwrap_or_else(default_database_path);
    let Some(path) = database_path.to_str() else {
        eprintln!("{}", database_path_refusal(&database_path));
        std::process::exit(1);
    };
    let db = match OfflineDb::open(path) {
        Ok(db) => db,
        Err(err) => {
            eprintln!("pomb: {err}");
            std::process::exit(1);
        }
    };
    let started = Instant::now();
    match archive::archive_database(&db, &args.out, chrono::Utc::now()) {
        Ok(totals) => println!("{}", archive_summary(&totals, &args.out, started.elapsed())),
        Err(err) => {
            eprintln!(
                "{}",
                failure("Pomb could not write the board archives", err)
            );
            std::process::exit(1);
        }
    }
}

/// The one line `pomb archive` prints: how many board archives it wrote, their size, where they
/// went and how long it took.
fn archive_summary(totals: &archive::ArchiveTotals, out: &Path, elapsed: Duration) -> String {
    format!(
        "Pomb wrote {} ({} bytes) to {} in {:.1} seconds.",
        count_noun(totals.boards as u64, "board archive"),
        totals.bytes,
        out.display(),
        elapsed.as_secs_f64()
    )
}

/// Upgrades the copy of a database file `args` names, prints the one line that says what happened,
/// and exits with status 1 when the copy cannot be opened or upgraded.
fn run_upgrade_check(args: UpgradeCheckArgs) {
    let Some(path) = args.database_path.to_str() else {
        eprintln!("{}", database_path_refusal(&args.database_path));
        std::process::exit(1);
    };
    match Db::upgrade_check(path) {
        Ok(line) => println!("{line}"),
        Err(err) => {
            eprintln!("pomb: {err}");
            std::process::exit(1);
        }
    }
}

/// Returns the sentence that tells the owner what is wrong with the AI URL.
#[must_use]
fn ai_url_refusal(problem: AiUrlProblem) -> &'static str {
    match problem {
        AiUrlProblem::Scheme => {
            "The AI URL in --ai-url or POMB_AI_URL must start with http:// or https://."
        }
        AiUrlProblem::NoHost => "The AI URL in --ai-url or POMB_AI_URL has no host.",
        AiUrlProblem::Userinfo => {
            "The AI URL in --ai-url or POMB_AI_URL must not contain user information."
        }
        AiUrlProblem::Query => "The AI URL in --ai-url or POMB_AI_URL must not have a query.",
        AiUrlProblem::Invalid => "The AI URL in --ai-url or POMB_AI_URL is not a valid URL.",
    }
}

/// What the server says when it cannot write when accounts were last seen.
const SEEN_FAILURE: &str = "Pomb could not record when accounts were last seen";

/// Returns one sentence that says what failed and why, with `cause` after a colon and one period
/// at the end even when `cause` already ends in one.
#[must_use]
fn failure(what: &str, cause: impl fmt::Display) -> String {
    format!("{what}: {}.", cause.to_string().trim_end_matches('.'))
}

/// Returns the sentence that tells the owner a database path is not text.
#[must_use]
fn database_path_refusal(path: &Path) -> String {
    format!("The database path {} is not valid UTF-8.", path.display())
}

/// Returns the sentences that tell the owner what is wrong with the public URL from `source`.
#[must_use]
fn public_url_refusal(source: PublicUrlSource, problem: &PublicUrlProblem) -> String {
    let hint = match problem {
        PublicUrlProblem::UnbracketedIpv6 => " Write it like [::1].",
        _ => "",
    };
    format!("The public URL in {source} {problem}.{hint}")
}

/// Returns the sentences that tell the owner why the sign-in mode cannot start.
#[must_use]
fn sign_in_refusal(problem: &SignInProblem) -> String {
    match problem {
        SignInProblem::NotLoopback(host) => format!(
            "Pomb refuses --auth none on the host {host}, which is not loopback. Use a loopback \
             --host (127.0.0.1, ::1 or localhost), or use --auth passkey to serve other addresses."
        ),
        SignInProblem::MissingPublicUrl => "Pomb needs a public URL for --auth passkey. Set \
             POMB_PUBLIC_URL or --public-url, whose host is the passkey relying party."
            .to_string(),
        SignInProblem::RelyingParty(why) => {
            format!("The public URL cannot be the passkey relying party. The check said: {why}.")
        }
        SignInProblem::ImplicitNone(url) => format!(
            "No sign-in mode was chosen, but the public URL is {url}, which is not loopback. Set \
             --auth passkey (POMB_AUTH=passkey), or --auth none (POMB_AUTH=none) if everyone who \
             can reach that URL is trusted."
        ),
        SignInProblem::MultiNeedsPasskey => "Pomb refuses --mode multi without --auth passkey, \
             since each account signs in with its own passkey. Set --auth passkey \
             (POMB_AUTH=passkey)."
            .to_string(),
        SignInProblem::ProxiedNone(proxy) => format!(
            "Pomb refuses --auth none with --trust-proxy {}, since everyone the proxy serves \
             would be the owner. Use --auth passkey (POMB_AUTH=passkey), or --trust-proxy none \
             (POMB_TRUST_PROXY=none) on a server nothing forwards to.",
            proxy.as_str()
        ),
    }
}

fn main() -> anyhow::Result<()> {
    let matches = Args::command().get_matches();
    let args = Args::from_arg_matches(&matches).unwrap_or_else(|err| err.exit());
    match args.command {
        Command::Serve(serve) => {
            let serve_matches = matches
                .subcommand_matches("serve")
                .context("The serve command has no matches")?;
            run_serve(*serve, serve_matches)
        }
        Command::Archive(archive) => {
            run_archive(archive);
            Ok(())
        }
        Command::Board(board) => std::process::exit(board_cli::execute(&board)),
        Command::Upgrade(UpgradeArgs {
            command: UpgradeCommand::Check(check),
        }) => {
            run_upgrade_check(check);
            Ok(())
        }
    }
}

/// Starts the server `args` describes and runs it until SIGTERM or SIGINT, with `matches` telling
/// which flags came from the environment or a default.
fn run_serve(args: ServeArgs, matches: &ArgMatches) -> anyhow::Result<()> {
    let public_url_source = PublicUrlSource::of(matches);

    // Catch SIGTERM and SIGINT first, before the database opens, so a stop during startup still
    // closes the file cleanly.
    let runtime = tokio::runtime::Runtime::new().context("Failed to start the async runtime")?;
    let signals = {
        let _context = runtime.enter();
        ShutdownSignals::install().context("Failed to listen for stop signals")?
    };
    let database_path = args.database_path.unwrap_or_else(default_database_path);
    let public_url = match normalize_public_url(args.public_url.as_deref()) {
        Ok(url) => url,
        Err(problem) => {
            eprintln!("{}", public_url_refusal(public_url_source, &problem));
            std::process::exit(1);
        }
    };

    let ai =
        match AiClient::from_config(args.ai_url.as_deref(), &args.ai_model, &args.ai_busy_models) {
            Ok(ai) => ai,
            Err(problem) => {
                eprintln!("{}", ai_url_refusal(problem));
                std::process::exit(1);
            }
        };
    let auth = match matches.value_source("auth") {
        Some(ValueSource::DefaultValue) | None => AuthChoice::Default,
        Some(_) => AuthChoice::Chosen(args.auth),
    };
    let sign_in = match SignIn::new(auth, &args.host, public_url.as_deref())
        .and_then(|sign_in| sign_in.check_mode(args.mode).map(|()| sign_in))
        .and_then(|sign_in| sign_in.check_proxy(args.trust_proxy).map(|()| sign_in))
    {
        Ok(sign_in) => sign_in,
        Err(problem) => {
            eprintln!("{}", sign_in_refusal(&problem));
            std::process::exit(1);
        }
    };

    let bootstrap_token = db::BootstrapToken::from_env();
    if bootstrap_token.is_some() && args.mode == InstanceMode::Multi {
        eprintln!(
            "POMB_BOOTSTRAP_TOKEN would be a standing admin credential, so --mode multi \
             refuses it. Unset it."
        );
        std::process::exit(1);
    }

    let Some(path) = database_path.to_str() else {
        eprintln!("{}", database_path_refusal(&database_path));
        std::process::exit(1);
    };

    // Bind before the database opens, so a busy port exits without stamping a newer schema version
    // into the file.
    let listener = match runtime.block_on(tokio::net::TcpListener::bind(format!(
        "{}:{}",
        args.host, args.port
    ))) {
        Ok(listener) => listener,
        Err(err) => {
            let what = format!("Pomb cannot bind {}:{}", args.host, args.port);
            eprintln!("{}", failure(&what, err));
            std::process::exit(1);
        }
    };
    println!("Pomb is opening the database {path}.");
    let db = match Db::connect(path) {
        Ok(db) => db,
        Err(err) => {
            eprintln!("{}", failure("Pomb could not open the database", err));
            std::process::exit(1);
        }
    };
    match db.apply_mode(args.mode) {
        Ok(ModeSwitch::Kept) => {}
        Ok(ModeSwitch::Switched { from }) => {
            println!(
                "Pomb switched the instance from {from} mode to {} mode.",
                args.mode
            );
        }
        Ok(ModeSwitch::Refused { accounts }) => {
            eprintln!(
                "This instance has {accounts} accounts, but --mode single serves one account. \
                 Keep --mode multi, or delete the other accounts first."
            );
            std::process::exit(1);
        }
        Err(err) => {
            eprintln!("{}", failure("Pomb cannot store the instance mode", err));
            std::process::exit(1);
        }
    }

    let config = ServeConfig {
        public_url,
        sign_in,
        mode: args.mode,
        backup_dir: args.backup_dir,
        update_record: args.update_record,
        bootstrap_token,
        trust_proxy: args.trust_proxy,
        ai,
    };
    let store = db.close_watch();
    runtime
        .block_on(serve(listener, &database_path, db, config, signals))
        .context("Failed to serve requests")?;

    // Blocking tasks keep their `Db` clones until they finish, so give them the drain bound, then
    // check that redb closed the file before claiming a clean stop
    runtime.shutdown_timeout(SHUTDOWN_DRAIN);
    if !database_closed_cleanly(&store, &database_path, SHUTDOWN_DRAIN) {
        eprintln!(
            "Pomb found that the database was still in use at shutdown. The next start repairs it."
        );
        std::process::exit(1);
    }
    println!("Pomb shut down cleanly.");
    Ok(())
}

/// Waits up to `bound` for the store to finish closing, then opens the file read-only. Returns
/// true only when the file opens without needing redb's crash repair.
fn database_closed_cleanly(store: &db::CloseWatch, path: &Path, bound: Duration) -> bool {
    store.wait_closed(bound) && redb::ReadOnlyDatabase::open(path).is_ok()
}

/// What the server runs with beyond its listener and database.
struct ServeConfig {
    /// The normalized public URL.
    public_url: Option<String>,
    /// The checked sign-in mode.
    sign_in: SignIn,
    /// The stored instance mode.
    mode: InstanceMode,
    /// Where backups go when `--backup-dir` names a directory.
    backup_dir: Option<PathBuf>,
    /// Where the host's update agent records its last result.
    update_record: Option<PathBuf>,
    /// The token `POMB_BOOTSTRAP_TOKEN` sets, which single mode accepts.
    bootstrap_token: Option<db::BootstrapToken>,
    /// Which proxy on this host names the client.
    trust_proxy: TrustProxy,
    /// The AI client, which `--ai-url` turns on.
    ai: Option<AiClient>,
}

/// Serve until SIGTERM or SIGINT, then let in-flight requests finish for up
/// to [`SHUTDOWN_DRAIN`]; a second signal drops them at once.
async fn serve(
    listener: tokio::net::TcpListener,
    database_path: &Path,
    db: Db,
    config: ServeConfig,
    mut signals: ShutdownSignals,
) -> anyhow::Result<()> {
    let bootstrap_token = config.bootstrap_token;
    if bootstrap_token.is_some() {
        println!(
            "POMB_BOOTSTRAP_TOKEN is set. That token acts as the admin account with full \
             API access."
        );
    }
    let mode = config.sign_in.mode();
    if let SignIn::Passkey(relying_party) = &config.sign_in
        && db
            .passkey_count()
            .map_err(|error| anyhow::anyhow!("{error}"))
            .context("Failed to count the passkeys")?
            == 0
    {
        relying_party.announce_setup_code();
    }
    let mut state = AppState::new(db.clone(), bootstrap_token, config.sign_in)
        .with_mode(config.mode)
        .with_trust_proxy(config.trust_proxy)
        .with_ai(config.ai);
    if let Some(dir) = config.backup_dir {
        state = state.with_backup_dir(dir);
    }
    if let Some(path) = config.update_record {
        state = state.with_update_record(path);
    }
    println!("Pomb writes backups to {}.", state.backups.dir().display());
    if let Some(ai) = &state.ai {
        println!(
            "pomb: AI calls go to {} with model {}",
            ai.host(),
            ai.model()
        );
    }
    tokio::spawn(backup::run_schedule(db.clone(), state.backups.clone()));
    tokio::spawn(run_upkeep(db.clone()));
    tokio::spawn(state.egress.clone().run_report());
    tokio::spawn(state.disk.clone().run_sampler());
    tokio::spawn(webhook::Dispatcher::new(db.clone(), webhook::is_public_address).run());
    let app = routes::router(state.with_public_url(config.public_url));
    println!(
        "Pomb is listening on http://{} with {mode} in {} mode. The database is {}.",
        listener
            .local_addr()
            .context("Failed to read the listening address")?,
        config.mode,
        database_path.display()
    );

    let (stops, mut stop_count) = watch::channel(0u32);
    tokio::spawn(async move {
        signals.recv().await;
        println!("Pomb is shutting down.");
        stops.send_replace(1);
        signals.recv().await;
        stops.send_replace(2);
    });
    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown({
        let mut stop_count = stop_count.clone();
        async move {
            let _ = stop_count.wait_for(|count| *count >= 1).await;
        }
    });
    tokio::select! {
        result = server.into_future() => result.context("Failed to run the server")?,
        message = async {
            let _ = stop_count.wait_for(|count| *count >= 1).await;
            tokio::select! {
                () = tokio::time::sleep(SHUTDOWN_DRAIN) => format!(
                    "Requests still open after {}s. Dropping them.",
                    SHUTDOWN_DRAIN.as_secs()
                ),
                _ = stop_count.wait_for(|count| *count >= 2) => {
                    "Second stop signal. Dropping open requests.".to_string()
                }
            }
        } => println!("{message}"),
    }
    let flushed = tokio::task::spawn_blocking(move || {
        if let Err(error) = db.flush_activity() {
            eprintln!("{}", failure(SEEN_FAILURE, error));
        }
    })
    .await;
    if let Err(error) = flushed {
        eprintln!("{}", failure(SEEN_FAILURE, error));
    }
    Ok(())
}

/// How often the server writes when accounts and boards were last used, ends expired sessions,
/// deletes expired requests to join, and checks whether the daily cleanup of unused boards is due.
const UPKEEP_INTERVAL_SECS: u64 = 300;

/// Writes when accounts and boards were last used, ends the sessions past their age, deletes the
/// requests to join that waited longer than [`Db::PENDING_REQUEST_DAYS`] and runs the daily
/// cleanup of unused boards, every [`UPKEEP_INTERVAL_SECS`] until the runtime stops. The work runs
/// on a blocking thread, since it holds the database writer.
async fn run_upkeep(db: Db) {
    let mut ticker = tokio::time::interval(Duration::from_secs(UPKEEP_INTERVAL_SECS));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        ticker.tick().await;
        let db = db.clone();
        if let Err(error) = tokio::task::spawn_blocking(move || upkeep(&db)).await {
            eprintln!("{}", failure("The upkeep pass failed", error));
        }
    }
}

/// Writes when accounts and boards were last used, ends expired sessions, deletes the expired
/// issued tokens and requests to join and runs the cleanup of unused boards when it is due, once.
fn upkeep(db: &Db) {
    if let Err(error) = db.flush_activity() {
        eprintln!("{}", failure(SEEN_FAILURE, error));
    }
    let now = chrono::Utc::now().timestamp();
    match db.prune_sessions(now) {
        Ok(0) => {}
        Ok(ended) => println!("Pomb ended {}.", count_noun(ended, "expired session")),
        Err(error) => eprintln!("{}", failure("Pomb could not end expired sessions", error)),
    }
    match db.prune_expired_issued_tokens(now) {
        Ok(0) => {}
        Ok(removed) => println!(
            "Pomb deleted {}.",
            count_noun(removed, "expired issued token")
        ),
        Err(error) => eprintln!(
            "{}",
            failure("Pomb could not delete expired issued tokens", error)
        ),
    }
    let expired = db.expire_pending_requests(now, |handle| {
        println!("Pomb deleted the expired request to join from {handle}.");
    });
    if let Err(error) = expired {
        eprintln!(
            "{}",
            failure("Pomb could not delete expired requests to join", error)
        );
    }
    match db.purge_bin(now) {
        Ok(Some(purged)) if purged > 0 => println!(
            "Pomb deleted {} from the recycle bin.",
            count_noun(purged, "task")
        ),
        Ok(_) => {}
        Err(error) => eprintln!("{}", failure("Pomb could not empty the recycle bin", error)),
    }
    match db.create_repeat_copies(now) {
        Ok(0) => {}
        Ok(1) => println!("Pomb created 1 repeat copy."),
        Ok(made) => println!("Pomb created {made} repeat copies."),
        Err(error) => eprintln!("{}", failure("Pomb could not create repeat copies", error)),
    }
    match db.prune_unused_boards(now) {
        Ok(Some(status)) => println!(
            "Pomb deleted {} and {} left without a board.",
            count_noun(status.boards_deleted, "unused board"),
            count_noun(status.accounts_deleted, "account")
        ),
        Ok(None) => {}
        Err(error) => eprintln!("{}", failure("Pomb could not delete unused boards", error)),
    }
}

/// SIGTERM (`systemctl stop`) and SIGINT (Ctrl-C), registered up front so
/// none is lost before the server runs.
struct ShutdownSignals {
    terminate: Signal,
    interrupt: Signal,
}

impl ShutdownSignals {
    /// Registers both handlers; must run inside a Tokio runtime context.
    fn install() -> std::io::Result<Self> {
        Ok(Self {
            terminate: signal(SignalKind::terminate())?,
            interrupt: signal(SignalKind::interrupt())?,
        })
    }

    /// Resolves on the next SIGTERM or SIGINT, including one that arrived
    /// before the first call.
    async fn recv(&mut self) {
        tokio::select! {
            _ = self.terminate.recv() => {}
            _ = self.interrupt.recv() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use super::{
        PublicUrlProblem, PublicUrlSource, SignInProblem, TrustProxy, archive_summary,
        database_closed_cleanly, database_path_refusal, failure, normalize_public_url,
        public_url_refusal, sign_in_refusal,
    };
    use crate::archive::ArchiveTotals;
    use crate::db::Db;

    #[test]
    fn archive_summary_should_name_boards_bytes_and_elapsed_time() {
        let two = ArchiveTotals {
            boards: 2,
            bytes: 1234,
        };
        assert_eq!(
            archive_summary(&two, Path::new("/out"), Duration::from_millis(1500)),
            "Pomb wrote 2 board archives (1234 bytes) to /out in 1.5 seconds."
        );
        let one = ArchiveTotals {
            boards: 1,
            bytes: 10,
        };
        assert_eq!(
            archive_summary(&one, Path::new("/out"), Duration::from_millis(40)),
            "Pomb wrote 1 board archive (10 bytes) to /out in 0.0 seconds."
        );
    }

    fn temp_db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("pomb.redb");
        let db = Db::connect(path.to_str().expect("utf-8 path")).expect("connect");
        (dir, db)
    }

    #[test]
    fn database_closed_cleanly_should_report_clean_after_a_late_release() {
        for round in 0..20 {
            let (dir, db) = temp_db();
            let path = dir.path().join("pomb.redb");
            let store = db.close_watch();
            let held = db.clone();
            drop(db);
            let holder = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                drop(held);
            });
            assert!(
                !store.wait_closed(Duration::ZERO),
                "round {round} released too early"
            );
            assert!(
                database_closed_cleanly(&store, &path, Duration::from_secs(5)),
                "round {round} reported an unclean close"
            );
            holder.join().expect("holder thread");
            assert!(redb::ReadOnlyDatabase::open(&path).is_ok());
        }
    }

    #[test]
    fn database_closed_cleanly_should_report_a_database_still_in_use() {
        let (dir, db) = temp_db();
        let path = dir.path().join("pomb.redb");
        let store = db.close_watch();
        assert!(!database_closed_cleanly(
            &store,
            &path,
            Duration::from_millis(100)
        ));
        drop(db);
        assert!(database_closed_cleanly(&store, &path, Duration::ZERO));
    }

    #[test]
    fn database_closed_cleanly_should_report_a_file_that_does_not_open_once_every_handle_dropped() {
        let (dir, db) = temp_db();
        let path = dir.path().join("pomb.redb");
        let store = db.close_watch();
        drop(db);
        std::fs::write(&path, b"not a database").expect("write file");
        assert!(!database_closed_cleanly(&store, &path, Duration::ZERO));
    }

    #[test]
    fn normalize_public_url_should_trim_and_drop_trailing_slashes() {
        assert_eq!(normalize_public_url(None), Ok(None));
        assert_eq!(normalize_public_url(Some("  ")), Ok(None));
        assert_eq!(
            normalize_public_url(Some(" https://pomb.example.com:8443/ ")),
            Ok(Some("https://pomb.example.com:8443".to_string()))
        );
    }

    #[test]
    fn normalize_public_url_should_accept_dns_names_and_ip_addresses() {
        for good in [
            "http://localhost",
            "https://pomb.example.com",
            "https://a-b.example.com:65535",
            "http://192.168.1.10:3000",
            "http://[::1]:8080",
            "https://[2001:db8::1]",
            "https://xn--bcher-kva.example",
        ] {
            assert_eq!(
                normalize_public_url(Some(good)),
                Ok(Some(good.to_string())),
                "{good}"
            );
        }
    }

    #[test]
    fn normalize_public_url_should_name_the_actual_problem() {
        let problem = |raw| normalize_public_url(Some(raw)).expect_err(raw);
        assert_eq!(problem("pomb.example.com"), PublicUrlProblem::Scheme);
        assert_eq!(problem("ftp://pomb.example.com"), PublicUrlProblem::Scheme);
        assert_eq!(problem("https://"), PublicUrlProblem::EmptyHost);
        assert_eq!(problem("https:///"), PublicUrlProblem::EmptyHost);
        assert_eq!(problem("http:////"), PublicUrlProblem::EmptyHost);
        assert_eq!(problem("https://::1"), PublicUrlProblem::UnbracketedIpv6);
        assert_eq!(
            problem("https://2001:db8::1:8080"),
            PublicUrlProblem::UnbracketedIpv6
        );
        assert_eq!(problem("https://:8080"), PublicUrlProblem::EmptyHost);
        assert_eq!(problem("https://example.com/app"), PublicUrlProblem::Path);
        assert_eq!(problem("https://example.com?x=1"), PublicUrlProblem::Path);
        assert_eq!(problem("https://example.com#top"), PublicUrlProblem::Path);
        assert_eq!(
            problem("https://user@example.com"),
            PublicUrlProblem::Userinfo
        );
        assert_eq!(
            problem("https://exa mple.com"),
            PublicUrlProblem::Whitespace
        );
        for bad_host in [
            "<x>",
            "-a.example",
            "a-.example",
            "a..example",
            "under_score.example",
            "example.123",
            "999.1.1.1",
            "[::1",
            "[not-v6]",
            "a.b.",
            &"a".repeat(64),
        ] {
            let raw = format!("https://{bad_host}");
            assert_eq!(
                normalize_public_url(Some(&raw)),
                Err(PublicUrlProblem::BadHost(bad_host.to_string())),
                "{bad_host}"
            );
        }
        for bad_port in ["notaport", "0", "65536", "-1", "+80", "", "80a"] {
            let raw = format!("https://example.com:{bad_port}");
            assert_eq!(
                normalize_public_url(Some(&raw)),
                Err(PublicUrlProblem::BadPort(bad_port.to_string())),
                "{bad_port}"
            );
        }
        let long_name = format!("https://{}", ["a".repeat(60).as_str(); 5].join("."));
        assert!(normalize_public_url(Some(&long_name)).is_err());
    }

    #[test]
    fn public_url_refusal_should_read_as_sentences_after_the_source() {
        let message = |raw| {
            let problem = normalize_public_url(Some(raw)).expect_err(raw);
            public_url_refusal(PublicUrlSource::Env, &problem)
        };
        assert_eq!(
            message("https://host:notaport"),
            "The public URL in POMB_PUBLIC_URL has port `notaport`, which is not a number from 1 \
             to 65535."
        );
        assert_eq!(
            message("https://<x>"),
            "The public URL in POMB_PUBLIC_URL has host `<x>`, which is not a valid DNS name or \
             IP address."
        );
    }

    #[test]
    fn public_url_refusal_should_name_every_problem_in_a_sentence() {
        let refusal = |problem| public_url_refusal(PublicUrlSource::Flag, &problem);
        assert_eq!(
            refusal(PublicUrlProblem::Scheme),
            "The public URL in --public-url must start with http:// or https://."
        );
        assert_eq!(
            refusal(PublicUrlProblem::EmptyHost),
            "The public URL in --public-url has an empty host."
        );
        assert_eq!(
            refusal(PublicUrlProblem::UnbracketedIpv6),
            "The public URL in --public-url has an IPv6 host without brackets. Write it like [::1]."
        );
        assert_eq!(
            refusal(PublicUrlProblem::Userinfo),
            "The public URL in --public-url must not contain user information (user@)."
        );
        assert_eq!(
            refusal(PublicUrlProblem::Path),
            "The public URL in --public-url must not have a path, query or fragment."
        );
        assert_eq!(
            refusal(PublicUrlProblem::Whitespace),
            "The public URL in --public-url must not contain whitespace."
        );
        assert_eq!(
            refusal(PublicUrlProblem::BadHost("<x>".to_string())),
            "The public URL in --public-url has host `<x>`, which is not a valid DNS name or IP \
             address."
        );
        assert_eq!(
            refusal(PublicUrlProblem::BadPort("0".to_string())),
            "The public URL in --public-url has port `0`, which is not a number from 1 to 65535."
        );
    }

    #[test]
    fn sign_in_refusal_should_name_every_problem_in_sentences() {
        assert_eq!(
            sign_in_refusal(&SignInProblem::NotLoopback("0.0.0.0".to_string())),
            "Pomb refuses --auth none on the host 0.0.0.0, which is not loopback. Use a loopback \
             --host (127.0.0.1, ::1 or localhost), or use --auth passkey to serve other addresses."
        );
        assert_eq!(
            sign_in_refusal(&SignInProblem::MissingPublicUrl),
            "Pomb needs a public URL for --auth passkey. Set POMB_PUBLIC_URL or --public-url, \
             whose host is the passkey relying party."
        );
        assert_eq!(
            sign_in_refusal(&SignInProblem::RelyingParty(
                "has no DNS name, which passkeys need as their RP ID".to_string()
            )),
            "The public URL cannot be the passkey relying party. The check said: has no DNS \
             name, which passkeys need as their RP ID."
        );
        assert_eq!(
            sign_in_refusal(&SignInProblem::ImplicitNone(
                "https://pomb.example.com".to_string()
            )),
            "No sign-in mode was chosen, but the public URL is https://pomb.example.com, which \
             is not loopback. Set --auth passkey (POMB_AUTH=passkey), or --auth none \
             (POMB_AUTH=none) if everyone who can reach that URL is trusted."
        );
        assert_eq!(
            sign_in_refusal(&SignInProblem::MultiNeedsPasskey),
            "Pomb refuses --mode multi without --auth passkey, since each account signs in with \
             its own passkey. Set --auth passkey (POMB_AUTH=passkey)."
        );
        assert_eq!(
            sign_in_refusal(&SignInProblem::ProxiedNone(TrustProxy::Cloudflare)),
            "Pomb refuses --auth none with --trust-proxy cloudflare, since everyone the proxy \
             serves would be the owner. Use --auth passkey (POMB_AUTH=passkey), or \
             --trust-proxy none (POMB_TRUST_PROXY=none) on a server nothing forwards to."
        );
    }

    #[test]
    fn failure_should_end_in_one_period_whether_or_not_the_cause_does() {
        assert_eq!(
            failure("Pomb could not open the database", "disk is full"),
            "Pomb could not open the database: disk is full."
        );
        assert_eq!(
            failure("Pomb could not open the database", "upgrade pomb."),
            "Pomb could not open the database: upgrade pomb."
        );
    }

    #[test]
    fn database_path_refusal_should_name_the_path_in_a_sentence() {
        assert_eq!(
            database_path_refusal(Path::new("/data/pomb.redb")),
            "The database path /data/pomb.redb is not valid UTF-8."
        );
    }
}
