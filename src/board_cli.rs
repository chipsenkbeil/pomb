mod table;
mod wire;

use std::collections::HashMap;
use std::io::{self, BufRead, IsTerminal};
use std::path::PathBuf;
use std::{fmt, fs};

use anyhow::Context;
use chrono::{DateTime, Utc};
use clap::Subcommand;
use serde_json::{Value, json};
use wire::{
    Attachment, BoardDetail, BoardEntry, Color, Column, Comment, Created, Export, Holder, Parent,
    Sent, ServerLimits, Subtask, Task, TaskDetail, TaskKind, TaskLabels,
};

use crate::client::{Client, Failure, Kind};

/// The help text after the options of `pomb board`.
pub const AFTER_LONG_HELP: &str = "\
Environment:
  POMB_URL        Base URL of the running server, such as http://127.0.0.1:3000
  POMB_API_TOKEN  API token the requests sign in with, unless --token-stdin reads it from stdin
  POMB_BOARD      Board to read, the same as --board

Examples:
  pomb board ls
  pomb board ls --column Doing --label cli
  pomb board show 75ecb314
  pomb board add 'Fix the login page' --column Backlog --size 2 --label ui
  pomb board move 75ecb314 Doing
  pomb board move 75ecb314 Doing --fence 3
  pomb board note 75ecb314 'Started on the parser' --kind status
  pomb board outcome 75ecb314 'The parser reads a file'
  pomb board outcome 75ecb314 --tick 1
  pomb board link 75ecb314 blocked_by 1ad5463a
  pomb board label 75ecb314 cli --remove draft
  pomb board attach 75ecb314 ./trace.log
  pomb board --json show 75ecb314

JSON output, with --json before or after the command:
  A result is one JSON document on stdout, and the exit status is 0. ls prints the selected
  cards as the export sends them, an empty array when none match. show prints the answer of
  GET /api/tasks/{id}. Every other command prints the server's answer to its write.
  A failure is one JSON object on stdout, nothing on stderr, and the exit status is 1, or 2 when
  the command line asks for what the board does not hold. Its fields are status, code, message
  and retry_after. A refusal by the server is the server's error body as sent, with status added,
  and retry_after in seconds when the server sent Retry-After as whole seconds. A body with no
  string code prints code null, and one with no string message prints its first characters as
  message. Every other failure has a null status, except unreadable, and a code:
    usage            exit 2  the command line asks for what the board does not hold
    no_such_outcome  exit 2  the card has no outcome with that number
    ambiguous_board  exit 2  the account has several boards and none is named
    unreachable      exit 1  nothing was sent: the host is unknown or the connection was refused
    no_answer        exit 1  the request failed on the way
    timeout          exit 1  a time limit ran out
    unreadable       exit 1  the server answered below 400 with a body that is not the JSON
                             expected, and its status is in status
    failed           exit 1  any other failure
  unreachable means the server received nothing. no_answer, timeout and unreadable may follow a
  write the server applied, so never repeat the write blindly. A line the parser cannot read
  prints its usage text on stderr, nothing on stdout, and exits 2.";

/// The fewest characters of a card id that name a card.
const MIN_PREFIX: usize = 8;

/// Most characters of a comment's time that show: the date and the minute.
const STAMP_CHARS: usize = 16;

/// The author the server gives a comment whose writer named none.
const DEFAULT_AUTHOR: &str = "api-token";

/// The size a card without a color has.
const UNSIZED: &str = "unsized";

/// The palette word of a card without a color.
const WHITE: &str = "white";

/// The palette word of a card whose color is not in the palette.
const UNKNOWN_COLOR: &str = "unknown";

/// What stands in a cell that has nothing to show.
const BLANK: &str = "-";

/// The `actor_kind` of a comment written by a signed-in person.
const ACTOR_USER: &str = "user";

/// The `actor_kind` of a comment written through an API token.
const ACTOR_API_TOKEN: &str = "api_token";

/// The key under which a card keeps its list of check commands, without the `agentctl.` prefix.
const CHECKS: &str = "checks";

/// The keys of the custom field lists `show` prints, without the `agentctl.` prefix.
const LIST_FIELDS: [&str; 4] = [CHECKS, "allow", "tests", "files"];

/// The size words and the palette color each names.
const SIZES: [(&str, &str); 5] = [
    ("1", "yellow"),
    ("2", "green"),
    ("3", "blue"),
    ("3+", "red"),
    (UNSIZED, WHITE),
];

/// What `pomb board` takes before its subcommand.
#[derive(Debug, clap::Args)]
pub struct BoardArgs {
    /// Name of the board to read. Optional while the account has exactly one board.
    #[arg(long, env = "POMB_BOARD", value_name = "NAME", global = true)]
    pub board: Option<String>,

    /// Print one JSON document on stdout, for a result and for a failure.
    #[arg(long, global = true)]
    pub json: bool,

    /// Whether to read the API token from the first line of stdin, trimmed, in place of
    /// `POMB_API_TOKEN`, which is then never read. A stdin that is a terminal, empty, blank or not
    /// UTF-8 is refused.
    #[arg(long, global = true)]
    pub token_stdin: bool,

    /// The subcommand to run.
    #[command(subcommand)]
    pub command: BoardCommand,
}

/// The subcommands of `pomb board`.
#[derive(Debug, Subcommand)]
pub enum BoardCommand {
    /// Lists the cards that are not done, one line each.
    ///
    /// Each line holds the first 8 characters of the card id, its column, its size, its labels,
    /// and its name. A ticks column (`ticked/total`) and a holder column appear when any listed
    /// card has outcomes or a live owner. Cards in a done column are left out unless --column
    /// names one.
    Ls(LsArgs),

    /// Shows one card in full.
    ///
    /// Prints its line, its parent and children, its description, its outcomes, its checks,
    /// allow, tests and files lists, and its comments. The card is named by its id or by the
    /// first 8 or more characters of it.
    Show(ShowArgs),

    /// Adds a card.
    ///
    /// The card goes to the first column of the board unless --column names another, in any
    /// case. Prints the first 8 characters of the new card's id and its column.
    Add(AddArgs),

    /// Moves a card to the top of a column.
    ///
    /// The column is named in any case. When the server refuses the move, such as a column at
    /// its WIP limit, its reason is printed and the exit status is 1.
    Move(MoveArgs),

    /// Adds a comment to a card.
    ///
    /// The comment is of kind agent unless --kind names another. The server rejects a
    /// label --as that matches the token's own username.
    Note(NoteArgs),

    /// Adds an outcome to a card, or ticks or unticks one.
    ///
    /// With TEXT the outcome is appended to the card's done-when list. With --tick N or
    /// --untick N the Nth outcome, counted from 1 as show lists them, is marked done or not.
    Outcome(OutcomeArgs),

    /// Links a card to another card of the same board.
    ///
    /// KIND is blocked_by, blocks, related, parent or child. The server's reason is printed
    /// when it refuses the link, such as one that would make a cycle.
    Link(LinkArgs),

    /// Adds labels to a card and removes others.
    ///
    /// A label may be written with a leading +. A label the card stores with a leading + is
    /// removed by that exact name. The card keeps the labels it has besides.
    Label(LabelArgs),

    /// Attaches a file to a card.
    ///
    /// The file goes up under its own name, and the card shows it in `show`.
    Attach(AttachArgs),
}

/// What `pomb board add` creates.
#[derive(Debug, clap::Args)]
pub struct AddArgs {
    /// Name of the new card.
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Column to add the card to, by name. The board's first column when left out.
    #[arg(long, value_name = "NAME")]
    pub column: Option<String>,

    /// Size of the card: 1, 2, 3, 3+ or unsized.
    #[arg(long, value_name = "SIZE")]
    pub size: Option<String>,

    /// Label to put on the card. May be given more than once.
    #[arg(long, value_name = "LABEL")]
    pub label: Vec<String>,

    /// Description of the card.
    #[arg(long, value_name = "TEXT")]
    pub description: Option<String>,
}

/// The fence of the owner lease that a write to a card holds.
#[derive(Debug, Default, clap::Args)]
pub struct FenceArgs {
    /// Fence of the card's owner lease, sent as `If-Owner-Fence`. The server refuses the write
    /// while a live lease holds another fence. No header is sent when left out.
    #[arg(long, value_name = "N")]
    pub fence: Option<u64>,
}

/// What `pomb board move` moves where.
#[derive(Debug, clap::Args)]
pub struct MoveArgs {
    /// Id of the card, or the first 8 or more characters of it.
    #[arg(value_name = "CARD")]
    pub card: String,

    /// Name of the column to move the card to.
    #[arg(value_name = "COLUMN")]
    pub column: String,

    /// The owner lease the move holds.
    #[command(flatten)]
    pub guard: FenceArgs,
}

/// What `pomb board note` writes.
#[derive(Debug, clap::Args)]
pub struct NoteArgs {
    /// Id of the card, or the first 8 or more characters of it.
    #[arg(value_name = "CARD")]
    pub card: String,

    /// Text of the comment.
    #[arg(value_name = "TEXT")]
    pub text: String,

    /// Kind of the comment, such as decision, question, blocked, status or done.
    #[arg(long, value_name = "KIND", value_enum, default_value_t = CommentKind::Agent)]
    pub kind: CommentKind,

    /// Label the comment is written under, such as "reviewer".
    #[arg(long = "as", value_name = "ROLE")]
    pub role: Option<String>,

    /// The owner lease the comment holds.
    #[command(flatten)]
    pub guard: FenceArgs,
}

/// The kinds of comment a card holds.
#[derive(Copy, Clone, Debug, clap::ValueEnum)]
#[value(rename_all = "snake_case")]
pub enum CommentKind {
    /// A note from an agent, the default.
    Agent,
    /// A decision made.
    Decision,
    /// A question to answer.
    Question,
    /// A reason the card cannot go on.
    Blocked,
    /// A progress report.
    Status,
    /// A report that the work is finished.
    Done,
}

impl CommentKind {
    /// The word the server and the command line use.
    fn word(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Decision => "decision",
            Self::Question => "question",
            Self::Blocked => "blocked",
            Self::Status => "status",
            Self::Done => "done",
        }
    }
}

/// What `pomb board outcome` does to a card's outcomes.
#[derive(Debug, clap::Args)]
pub struct OutcomeArgs {
    /// Id of the card, or the first 8 or more characters of it.
    #[arg(value_name = "CARD")]
    pub card: String,

    /// Text of the outcome to append.
    #[arg(value_name = "TEXT", required_unless_present_any = ["tick", "untick"])]
    pub text: Option<String>,

    /// Number of the outcome to mark done, counted from 1.
    #[arg(long, value_name = "N", conflicts_with_all = ["text", "untick"])]
    pub tick: Option<usize>,

    /// Number of the outcome to mark not done, counted from 1.
    #[arg(long, value_name = "N", conflicts_with = "text")]
    pub untick: Option<usize>,

    /// The owner lease the change holds.
    #[command(flatten)]
    pub guard: FenceArgs,
}

/// The kinds of link between two cards.
#[derive(Copy, Clone, Debug, clap::ValueEnum)]
#[value(rename_all = "snake_case")]
pub enum LinkKind {
    /// The card waits for the other.
    BlockedBy,
    /// The other card waits for this one.
    Blocks,
    /// The cards are related.
    Related,
    /// The other card is the umbrella of this one.
    Parent,
    /// The other card is part of this one.
    Child,
}

impl LinkKind {
    /// The word the server and the command line use.
    fn word(self) -> &'static str {
        match self {
            Self::BlockedBy => "blocked_by",
            Self::Blocks => "blocks",
            Self::Related => "related",
            Self::Parent => "parent",
            Self::Child => "child",
        }
    }
}

/// What `pomb board link` joins.
#[derive(Debug, clap::Args)]
pub struct LinkArgs {
    /// Id of the card, or the first 8 or more characters of it.
    #[arg(value_name = "CARD")]
    pub card: String,

    /// Kind of the link.
    #[arg(value_name = "KIND")]
    pub kind: LinkKind,

    /// Id of the other card, or the first 8 or more characters of it.
    #[arg(value_name = "OTHER")]
    pub other: String,

    /// The owner lease of the first card that the link holds.
    #[command(flatten)]
    pub guard: FenceArgs,
}

/// What `pomb board label` changes.
#[derive(Debug, clap::Args)]
pub struct LabelArgs {
    /// Id of the card, or the first 8 or more characters of it.
    #[arg(value_name = "CARD")]
    pub card: String,

    /// Labels to add.
    #[arg(value_name = "LABEL")]
    pub add: Vec<String>,

    /// Label to remove. May be given more than once.
    #[arg(long, value_name = "LABEL")]
    pub remove: Vec<String>,

    /// The owner lease the change holds.
    #[command(flatten)]
    pub guard: FenceArgs,
}

/// What `pomb board attach` uploads.
#[derive(Debug, clap::Args)]
pub struct AttachArgs {
    /// Id of the card, or the first 8 or more characters of it.
    #[arg(value_name = "CARD")]
    pub card: String,

    /// Path of the file to attach.
    #[arg(value_name = "FILE")]
    pub file: PathBuf,

    /// MIME type of the file. The server stores application/octet-stream when left out.
    #[arg(long, value_name = "TYPE")]
    pub mime: Option<String>,
}

/// What `pomb board ls` filters by.
#[derive(Debug, clap::Args)]
pub struct LsArgs {
    /// Only the cards in this column, in any case. A done column is listed only this way.
    #[arg(long, value_name = "NAME")]
    pub column: Option<String>,

    /// Only the cards with this label.
    #[arg(long, value_name = "LABEL")]
    pub label: Option<String>,

    /// Only the cards of this size: 1, 2, 3, 3+ or unsized.
    #[arg(long, value_name = "SIZE")]
    pub size: Option<String>,
}

/// What `pomb board show` names.
#[derive(Debug, clap::Args)]
pub struct ShowArgs {
    /// Id of the card, or the first 8 or more characters of it.
    #[arg(value_name = "CARD")]
    pub card: String,
}

/// The code a failure carries under `--json`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Code {
    /// When the command line asks for what the board does not hold.
    Usage,
    /// When the card has no outcome with the number given.
    NoSuchOutcome,
    /// When the account has several boards and none is named.
    AmbiguousBoard,
    /// When the request never reached the server.
    Unreachable,
    /// When the request failed on the way and may have arrived.
    NoAnswer,
    /// When a time limit ran out and the request may have arrived.
    Timeout,
    /// When the server answered below 400 with a body that is not the JSON expected.
    Unreadable,
    /// When nothing above fits.
    Failed,
}

impl Code {
    /// The word the failure object carries.
    #[must_use]
    fn word(self) -> &'static str {
        match self {
            Self::Usage => "usage",
            Self::NoSuchOutcome => "no_such_outcome",
            Self::AmbiguousBoard => "ambiguous_board",
            Self::Unreachable => "unreachable",
            Self::NoAnswer => "no_answer",
            Self::Timeout => "timeout",
            Self::Unreadable => "unreadable",
            Self::Failed => "failed",
        }
    }
}

/// What a command line asks for that the board does not hold.
#[derive(Debug)]
struct UsageError {
    /// The code the failure object carries.
    code: Code,
    /// The reason, in a line.
    text: String,
}

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for UsageError {}

/// An error that makes the process exit with status 2.
fn usage(text: String) -> anyhow::Error {
    usage_with(Code::Usage, text)
}

/// An error that makes the process exit with status 2 and carries `code`.
#[must_use]
fn usage_with(code: Code, text: String) -> anyhow::Error {
    anyhow::Error::new(UsageError { code, text })
}

/// The exit status of the process: 2 for a usage error, 1 for the rest.
fn exit_status(error: &anyhow::Error) -> i32 {
    if error.downcast_ref::<UsageError>().is_some() {
        2
    } else {
        1
    }
}

/// Runs the board command, prints its output or its error, and returns the exit status.
pub fn execute(args: &BoardArgs) -> i32 {
    let stdin = io::stdin();
    let is_terminal = stdin.is_terminal();
    let (source, env_token) = if args.token_stdin {
        (TokenSource::Stdin, None)
    } else {
        (TokenSource::Variable, Client::token_from_env())
    };
    let outcome = connect(
        source,
        Client::url_from_env(),
        env_token,
        &mut stdin.lock(),
        is_terminal,
    )
    .context("Failed to read the server settings")
    .and_then(|client| run(&client, args, Utc::now()));
    match outcome {
        Ok(output) => {
            println!("{output}");
            0
        }
        Err(error) => {
            if args.json {
                println!("{}", failure_object(&error));
            } else {
                eprintln!("{}", report(&error));
            }
            exit_status(&error)
        }
    }
}

/// Where the API token comes from.
#[derive(Copy, Clone, Debug)]
enum TokenSource {
    /// `POMB_API_TOKEN`.
    Variable,
    /// The first line of stdin, under `--token-stdin`.
    Stdin,
}

/// Builds the client from the values of `POMB_URL` and `POMB_API_TOKEN`, or under
/// [`TokenSource::Stdin`] from `POMB_URL` and the first line of `stdin`, never looking at `token`.
fn connect(
    source: TokenSource,
    url: Option<String>,
    token: Option<String>,
    stdin: &mut impl BufRead,
    is_terminal: bool,
) -> anyhow::Result<Client> {
    match source {
        TokenSource::Stdin => {
            let token = token_from_stdin(stdin, is_terminal)
                .context("Failed to take the token from stdin")?;
            Client::from_vars(url, Some(token))
        }
        TokenSource::Variable => Client::from_vars(url, token),
    }
}

/// Reads the token from the first line of `stdin`, trimmed, and leaves the rest of it unread.
/// No error text holds a byte of what was read.
fn token_from_stdin(stdin: &mut impl BufRead, is_terminal: bool) -> anyhow::Result<String> {
    if is_terminal {
        anyhow::bail!("stdin is a terminal, so pipe the token into stdin");
    }
    let mut line = Vec::new();
    let read = stdin
        .read_until(b'\n', &mut line)
        .context("Failed to read stdin")?;
    if read == 0 {
        anyhow::bail!("stdin is empty, so it holds no token");
    }
    let Ok(line) = String::from_utf8(line) else {
        anyhow::bail!("the first line of stdin is not UTF-8");
    };
    let token = line.trim();
    if token.is_empty() {
        anyhow::bail!("the first line of stdin is blank");
    }
    Ok(token.to_string())
}

/// The one line that carries an error's context and its cause.
fn report(error: &anyhow::Error) -> String {
    format!("pomb: {error:#}")
}

/// The object a failure prints under `--json`.
#[must_use]
fn failure_object(error: &anyhow::Error) -> Value {
    let failure = error.downcast_ref::<Failure>().map(Failure::kind);
    if let Some(Kind::Refused {
        status,
        body,
        retry_after,
    }) = failure
    {
        let mut object = body.clone();
        object.insert("status".to_string(), json!(status));
        if let Some(seconds) = retry_after {
            object.insert("retry_after".to_string(), json!(seconds));
        }
        return Value::Object(object);
    }
    let (code, status) = match (error.downcast_ref::<UsageError>(), failure) {
        (Some(usage), _) => (usage.code, None),
        (None, Some(Kind::Unreachable)) => (Code::Unreachable, None),
        (None, Some(Kind::NoAnswer)) => (Code::NoAnswer, None),
        (None, Some(Kind::Timeout)) => (Code::Timeout, None),
        (None, Some(Kind::Unreadable { status })) => (Code::Unreadable, Some(*status)),
        (None, _) => (Code::Failed, None),
    };
    json!({"status": status, "code": code.word(), "message": format!("{error:#}")})
}

/// What a command prints: its text, and the answer of the server that `--json` prints.
struct Answer {
    /// What the command prints without `--json`.
    text: String,
    /// What the command prints with `--json`.
    json: Value,
}

/// Runs the subcommand against the server `client` reaches and returns what it prints. A lease
/// counts as live when it ends after `now`.
pub fn run(client: &Client, args: &BoardArgs, now: DateTime<Utc>) -> anyhow::Result<String> {
    let board = args.board.as_deref();
    let answer = match &args.command {
        BoardCommand::Ls(ls) => list(client, board, ls, now),
        BoardCommand::Show(show) => show_card(client, board, show, now),
        BoardCommand::Add(add) => add_card(client, board, add),
        BoardCommand::Move(target) => move_card(client, board, target, now),
        BoardCommand::Note(note) => note_card(client, board, note, now),
        BoardCommand::Outcome(outcome) => outcome_card(client, board, outcome, now),
        BoardCommand::Link(link) => link_cards(client, board, link, now),
        BoardCommand::Label(label) => label_card(client, board, label, now),
        BoardCommand::Attach(attach) => attach_file(client, board, attach, now),
    }?;
    Ok(if args.json {
        answer.json.to_string()
    } else {
        answer.text
    })
}

/// Lists the cards `args` selects.
fn list(
    client: &Client,
    board: Option<&str>,
    args: &LsArgs,
    now: DateTime<Utc>,
) -> anyhow::Result<Answer> {
    let color = args
        .size
        .as_deref()
        .map(size_color)
        .transpose()
        .context("Failed to read the size")?;
    let (id, columns) = open_board(client, board).context("Failed to open the board")?;
    let want = args
        .column
        .as_deref()
        .map(|name| named_column(&columns, name))
        .transpose()
        .context("Failed to find the column")?;
    let cards = load_cards(client, &id, &columns, now).context("Failed to load the cards")?;
    let shown: Vec<&Card> = cards
        .iter()
        .filter(|card| match want {
            Some(column) => card.task.column_id == column.id,
            None => !card.done,
        })
        .filter(|card| {
            args.label
                .as_ref()
                .is_none_or(|label| card.task.labels.contains(label))
        })
        .filter(|card| color.is_none_or(|color| card.color.as_deref().unwrap_or(WHITE) == color))
        .collect();
    let json = Value::Array(shown.iter().map(|card| card.raw.clone()).collect());
    if shown.is_empty() {
        return Ok(Answer {
            text: "no cards".to_string(),
            json,
        });
    }
    let extras = Extras {
        ticks: shown.iter().any(|card| !card.task.subtasks.is_empty()),
        holders: shown.iter().any(|card| card.holder.is_some()),
    };
    let rows: Vec<Vec<String>> = shown.iter().map(|card| card.cells(extras)).collect();
    Ok(Answer {
        text: table::lines(&rows).join("\n"),
        json,
    })
}

/// Shows the card `args` names, with its family, outcomes, lists and comments, and answers with
/// the card as the server sends it.
fn show_card(
    client: &Client,
    board: Option<&str>,
    args: &ShowArgs,
    now: DateTime<Utc>,
) -> anyhow::Result<Answer> {
    let card = open_card(client, board, &args.card, now).context("Failed to open the card")?;
    let comments: Vec<Comment> = client
        .get(&format!("/api/tasks/{}/comments", card.task.id))
        .context("Failed to read the comments")?;
    let Sent { value: detail, raw } = client
        .get::<Sent<TaskDetail>>(&format!("/api/tasks/{}", card.task.id))
        .context("Failed to read the card")?;

    let description = card.task.description.as_deref().unwrap_or_default().trim();
    let description = if description.is_empty() {
        "no description"
    } else {
        description
    };
    Ok(Answer {
        text: format!(
            "{}\n{}\n{description}\n\n{}{}{}{}",
            table::lines(&[card.cells(Extras::default())]).join(""),
            kin_lines(&detail),
            outcome_block(&card.task.subtasks),
            list_blocks(&card.task),
            attachment_block(&card.task.attachments),
            comment_lines(&comments),
        ),
        json: raw,
    })
}

/// Adds the card `args` describes and returns its short id and column.
fn add_card(client: &Client, board: Option<&str>, args: &AddArgs) -> anyhow::Result<Answer> {
    let color = args
        .size
        .as_deref()
        .map(size_color)
        .transpose()
        .context("Failed to read the size")?;
    let (id, columns) = open_board(client, board).context("Failed to open the board")?;
    let column = match args.column.as_deref() {
        Some(name) => named_column(&columns, name).context("Failed to find the column")?,
        None => columns
            .first()
            .ok_or_else(|| anyhow::anyhow!("the board has no columns"))
            .context("Failed to pick the first column")?,
    };
    let mut body = json!({"column_id": column.id, "name": args.name});
    if let Some(color) = color {
        let export: Export = client
            .get(&format!("/api/boards/{id}/export-data"))
            .context("Failed to read the board colors")?;
        let entry = export
            .colors
            .iter()
            .find(|entry| entry.value == color)
            .ok_or_else(|| anyhow::anyhow!("the board has no {color} color for the size"))
            .context("Failed to find the size color")?;
        body["color_id"] = json!(entry.id);
    }
    if !args.label.is_empty() {
        body["labels"] = json!(args.label);
    }
    if let Some(description) = &args.description {
        body["description"] = json!(description);
    }
    let created: Sent<Created> = client
        .post("/api/tasks", &body, None)
        .context("Failed to add the card")?;
    Ok(Answer {
        text: format!("added {} to {}", short(&created.value.id), column.name),
        json: created.raw,
    })
}

/// The parts of a card that take a POST.
#[derive(Copy, Clone)]
enum CardPart {
    Move,
    Comments,
    Subtasks,
    Links,
}

impl CardPart {
    /// The path segment of the part.
    fn word(self) -> &'static str {
        match self {
            Self::Move => "move",
            Self::Comments => "comments",
            Self::Subtasks => "subtasks",
            Self::Links => "links",
        }
    }
}

/// Posts `body` to the `part` of the card `id`, such as its comments, under `fence`, and returns
/// the answer.
fn post_to_card(
    client: &Client,
    id: &str,
    part: CardPart,
    body: &Value,
    fence: Option<u64>,
) -> anyhow::Result<Value> {
    client
        .post(&format!("/api/tasks/{id}/{}", part.word()), body, fence)
        .context("Failed to update the card")
}

/// Moves the card `args` names to the top of the column it names.
fn move_card(
    client: &Client,
    board: Option<&str>,
    args: &MoveArgs,
    now: DateTime<Utc>,
) -> anyhow::Result<Answer> {
    let (columns, cards) = open_cards(client, board, now).context("Failed to load the board")?;
    let column = named_column(&columns, &args.column).context("Failed to find the column")?;
    let card = resolve(&cards, &args.card).context("Failed to pick the card to move")?;
    let body = json!({"column_id": column.id, "position": 0});
    let json = post_to_card(
        client,
        &card.task.id,
        CardPart::Move,
        &body,
        args.guard.fence,
    )
    .context("Failed to move the card")?;
    Ok(Answer {
        text: format!("moved {} to {}", short(&card.task.id), column.name),
        json,
    })
}

/// Writes the comment `args` holds on the card it names.
fn note_card(
    client: &Client,
    board: Option<&str>,
    args: &NoteArgs,
    now: DateTime<Utc>,
) -> anyhow::Result<Answer> {
    let card = open_card(client, board, &args.card, now).context("Failed to open the card")?;
    let mut body = json!({"body": args.text, "kind": args.kind.word()});
    if let Some(role) = &args.role {
        body["author"] = json!(role);
    }
    let json = post_to_card(
        client,
        &card.task.id,
        CardPart::Comments,
        &body,
        args.guard.fence,
    )
    .context("Failed to write the comment")?;
    Ok(Answer {
        text: format!("noted {}", short(&card.task.id)),
        json,
    })
}

/// Appends, ticks or unticks the outcome `args` names on the card it names.
fn outcome_card(
    client: &Client,
    board: Option<&str>,
    args: &OutcomeArgs,
    now: DateTime<Utc>,
) -> anyhow::Result<Answer> {
    let card = open_card(client, board, &args.card, now).context("Failed to open the card")?;
    let id = &card.task.id;
    let subtasks = &card.task.subtasks;
    if let Some(text) = &args.text {
        let body = json!({"name": text});
        let json = post_to_card(client, id, CardPart::Subtasks, &body, args.guard.fence)
            .context("Failed to add the outcome")?;
        return Ok(Answer {
            text: format!("added outcome {} to {}", subtasks.len() + 1, short(id)),
            json,
        });
    }
    let (number, done) = match (args.tick, args.untick) {
        (Some(number), _) => (number, true),
        (None, Some(number)) => (number, false),
        (None, None) => return Err(usage("give the text of an outcome".to_string())),
    };
    let outcome = number
        .checked_sub(1)
        .and_then(|index| subtasks.get(index))
        .ok_or_else(|| {
            usage_with(
                Code::NoSuchOutcome,
                format!(
                    "{} has no outcome {number}, it has {}",
                    short(id),
                    subtasks.len()
                ),
            )
        })
        .context("Failed to find the outcome")?;
    let path = format!("/api/tasks/{id}/subtasks/{}", outcome.id);
    let json: Value = client
        .patch(&path, &json!({"done": done}), args.guard.fence)
        .context("Failed to tick the outcome")?;
    let word = if done { "ticked" } else { "unticked" };
    Ok(Answer {
        text: format!("{word} outcome {number} of {}", short(id)),
        json,
    })
}

/// Links the card `args` names to the other card it names.
fn link_cards(
    client: &Client,
    board: Option<&str>,
    args: &LinkArgs,
    now: DateTime<Utc>,
) -> anyhow::Result<Answer> {
    let (_, cards) = open_cards(client, board, now).context("Failed to load the board")?;
    let card = resolve(&cards, &args.card).context("Failed to pick the card to link")?;
    let other = resolve(&cards, &args.other).context("Failed to pick the card to link to")?;
    let body = json!({"kind": args.kind.word(), "target_id": other.task.id});
    let json = post_to_card(
        client,
        &card.task.id,
        CardPart::Links,
        &body,
        args.guard.fence,
    )
    .context("Failed to link the cards")?;
    Ok(Answer {
        text: format!(
            "linked {} {} {}",
            short(&card.task.id),
            args.kind.word(),
            short(&other.task.id)
        ),
        json,
    })
}

/// Returns a label without its leading plus and surrounding space.
fn label_name(raw: &str) -> anyhow::Result<String> {
    let name = raw.strip_prefix('+').unwrap_or(raw).trim();
    if name.is_empty() {
        return Err(usage(format!("a label needs a name, got {raw:?}")));
    }
    Ok(name.to_string())
}

/// Adds and removes the labels `args` holds on the card it names.
fn label_card(
    client: &Client,
    board: Option<&str>,
    args: &LabelArgs,
    now: DateTime<Utc>,
) -> anyhow::Result<Answer> {
    if args.add.is_empty() && args.remove.is_empty() {
        return Err(usage(
            "give a label to add or one to remove with --remove".to_string(),
        ));
    }
    let add = args
        .add
        .iter()
        .map(|label| label_name(label))
        .collect::<anyhow::Result<Vec<_>>>()
        .context("Failed to read the labels to add")?;
    let stripped = args
        .remove
        .iter()
        .map(|label| label_name(label))
        .collect::<anyhow::Result<Vec<_>>>()
        .context("Failed to read the labels to remove")?;
    let card = open_card(client, board, &args.card, now).context("Failed to open the card")?;
    let remove: Vec<String> = args
        .remove
        .iter()
        .zip(stripped)
        .map(|(raw, name)| {
            let trimmed = raw.trim();
            if card.task.labels.iter().any(|label| label == trimmed) {
                trimmed.to_string()
            } else {
                name
            }
        })
        .collect();
    if let Some(name) = add.iter().find(|name| remove.contains(name)) {
        return Err(usage(format!("label {name} is both added and removed")));
    }
    let updated: Sent<TaskLabels> = client
        .patch(
            &format!("/api/tasks/{}", card.task.id),
            &json!({"labels_add": add, "labels_remove": remove}),
            args.guard.fence,
        )
        .context("Failed to change the labels")?;
    let labels = updated.value.labels;
    Ok(Answer {
        text: format!(
            "labels of {}: {}",
            short(&card.task.id),
            if labels.is_empty() {
                BLANK.to_string()
            } else {
                labels.join(",")
            }
        ),
        json: updated.raw,
    })
}

/// Uploads the file `args` names to the card it names.
fn attach_file(
    client: &Client,
    board: Option<&str>,
    args: &AttachArgs,
    now: DateTime<Utc>,
) -> anyhow::Result<Answer> {
    let name = args
        .file
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| usage(format!("{} has no file name", args.file.display())))
        .context("Failed to read the file name")?;
    let bytes = fs::read(&args.file)
        .map_err(|err| anyhow::anyhow!("cannot read {}: {err}", args.file.display()))
        .context("Failed to read the file")?;
    let limit = client
        .get::<ServerLimits>("/api/v1/version")
        .context("Failed to read the attachment limit")?
        .max_attachment_bytes;
    if bytes.len() as u64 > limit {
        return Err(anyhow::anyhow!(
            "{} exceeds the {} MiB attachment limit",
            args.file.display(),
            limit / (1024 * 1024)
        ));
    }
    let card = open_card(client, board, &args.card, now).context("Failed to open the card")?;
    let mut query = vec![("name", name)];
    if let Some(mime) = &args.mime {
        query.push(("mime", mime));
    }
    let attachment: Sent<Attachment> = client
        .post_bytes(
            &format!("/api/tasks/{}/attachments", card.task.id),
            &query,
            &bytes,
        )
        .context("Failed to upload the file")?;
    Ok(Answer {
        text: format!(
            "attached {} ({}) to {}",
            attachment.value.name,
            short(&attachment.value.id),
            short(&card.task.id)
        ),
        json: attachment.raw,
    })
}

/// The parent and children lines of a card, each ending in a newline.
fn kin_lines(detail: &TaskDetail) -> String {
    let mut lines = String::new();
    if detail.kind == TaskKind::Epic {
        let state = if detail.closed { ", closed" } else { "" };
        lines.push_str(&format!("epic{state}\n"));
    }
    if let Some(Parent { id, name }) = &detail.parent {
        lines.push_str(&format!("parent: {} {name}\n", short(id)));
    }
    if detail.children_total > 0 {
        lines.push_str(&format!(
            "children: {} of {} done\n",
            detail.children_done, detail.children_total
        ));
    }
    lines
}

/// The `done when:` block of a card's outcomes, empty when it has none.
fn outcome_block(subtasks: &[Subtask]) -> String {
    if subtasks.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = subtasks
        .iter()
        .map(|outcome| {
            format!(
                "- [{}] {}",
                if outcome.done { "x" } else { " " },
                outcome.name
            )
        })
        .collect();
    format!("done when:\n{}\n\n", lines.join("\n"))
}

/// The `attachments:` block of a card's files, empty when it has none.
fn attachment_block(attachments: &[Attachment]) -> String {
    if attachments.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = attachments
        .iter()
        .map(|file| format!("- {} {} {} bytes", short(&file.id), file.name, file.size))
        .collect();
    format!("attachments:\n{}\n\n", lines.join("\n"))
}

/// The blocks for the card's checks, allow, tests and files lists that are not empty.
fn list_blocks(task: &Task) -> String {
    let mut blocks = String::new();
    for name in LIST_FIELDS {
        let value = task.fields.get(&format!("agentctl.{name}"));
        let items = if name == CHECKS {
            runs(value)
        } else {
            names(value)
        };
        if !items.is_empty() {
            blocks.push_str(&format!("{name}:\n- {}\n\n", items.join("\n- ")));
        }
    }
    blocks
}

/// The `run` command of each row of a table field.
fn runs(value: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(rows)) = value else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|row| row.get("run")?.as_str())
        .map(str::to_string)
        .collect()
}

/// The entries of a multiline text field or an array of strings.
fn names(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::String(text)) => text
            .split(['\r', '\n'])
            .filter(|line| !line.trim().is_empty())
            .map(str::to_string)
            .collect(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

/// One aligned row per comment, with the lines after the first of a body indented under it.
fn comment_lines(comments: &[Comment]) -> String {
    if comments.is_empty() {
        return "no comments".to_string();
    }
    let bodies: Vec<Vec<String>> = comments
        .iter()
        .map(|comment| body_lines(&comment.body))
        .collect();
    let rows: Vec<Vec<String>> = comments
        .iter()
        .zip(&bodies)
        .map(|(comment, body)| {
            let author = comment
                .author
                .as_deref()
                .filter(|author| *author != DEFAULT_AUTHOR);
            vec![
                short(&comment.id),
                comment_actor(comment),
                comment.kind.clone().unwrap_or_else(|| BLANK.to_string()),
                author.unwrap_or(BLANK).to_string(),
                comment
                    .created_at
                    .chars()
                    .take(STAMP_CHARS)
                    .collect::<String>()
                    .replace('T', " "),
                body[0].clone(),
            ]
        })
        .collect();
    let indent_width: usize = table::widths(&rows)[..5]
        .iter()
        .map(|width| width + table::GAP.len())
        .sum();
    let indent = " ".repeat(indent_width);
    let mut out = Vec::new();
    for (line, body) in table::lines(&rows).into_iter().zip(&bodies) {
        out.push(line);
        for rest in &body[1..] {
            out.push(if rest.trim().is_empty() {
                String::new()
            } else {
                format!("{indent}{rest}")
            });
        }
    }
    out.join("\n")
}

/// Who wrote the comment: the token's name, else `human`, `agent` or the kind as it is.
fn comment_actor(comment: &Comment) -> String {
    if let Some(name) = &comment.token_name {
        return name.clone();
    }
    match comment.actor_kind.as_deref() {
        Some(ACTOR_USER) => "human".to_string(),
        Some(ACTOR_API_TOKEN) => "agent".to_string(),
        Some(other) => other.to_string(),
        None => "unknown".to_string(),
    }
}

/// The lines of a comment body, with line endings normalised and no trailing blank lines.
fn body_lines(body: &str) -> Vec<String> {
    let normal = body.replace("\r\n", "\n").replace('\r', "\n");
    normal
        .trim_end_matches('\n')
        .split('\n')
        .map(str::to_string)
        .collect()
}

/// The first characters of an id that `ls` and `show` print.
fn short(id: &str) -> String {
    id.chars().take(MIN_PREFIX).collect()
}

/// The palette word of a size word, in any case.
fn size_color(word: &str) -> anyhow::Result<&'static str> {
    let lowered = word.to_lowercase();
    SIZES
        .iter()
        .find(|(size, _)| *size == lowered)
        .map(|(_, color)| *color)
        .ok_or_else(|| {
            let words: Vec<&str> = SIZES.iter().map(|(size, _)| *size).collect();
            usage(format!(
                "unknown size {word}, the sizes are {}",
                words.join(", ")
            ))
        })
}

/// The column called `word`, in any case.
fn named_column<'a>(columns: &'a [Column], word: &str) -> anyhow::Result<&'a Column> {
    let lowered = word.to_lowercase();
    columns
        .iter()
        .find(|column| column.name.to_lowercase() == lowered)
        .ok_or_else(|| {
            let names: Vec<&str> = columns.iter().map(|column| column.name.as_str()).collect();
            usage(format!(
                "unknown column {word}, the columns are {}",
                names.join(", ")
            ))
        })
}

/// Reads the columns and cards of the board the command reads.
fn open_cards(
    client: &Client,
    board: Option<&str>,
    now: DateTime<Utc>,
) -> anyhow::Result<(Vec<Column>, Vec<Card>)> {
    let (id, columns) = open_board(client, board).context("Failed to open the board")?;
    let cards = load_cards(client, &id, &columns, now).context("Failed to load the cards")?;
    Ok((columns, cards))
}

/// Reads the card an id or the start of one names.
fn open_card(
    client: &Client,
    board: Option<&str>,
    word: &str,
    now: DateTime<Utc>,
) -> anyhow::Result<Card> {
    let (_, mut cards) = open_cards(client, board, now).context("Failed to load the board")?;
    let index = position(&cards, word).context("Failed to find the card")?;
    Ok(cards.swap_remove(index))
}

/// Finds the board the command reads and returns its id and columns.
fn open_board(client: &Client, name: Option<&str>) -> anyhow::Result<(String, Vec<Column>)> {
    let boards: Vec<BoardEntry> = client
        .get("/api/boards")
        .context("Failed to list the boards")?;
    let listed = || {
        boards
            .iter()
            .map(|board| board.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let board = match name {
        Some(name) => boards
            .iter()
            .find(|board| board.name == name)
            .ok_or_else(|| {
                usage(format!(
                    "no board named {name}, the boards are {}",
                    listed()
                ))
            })
            .context("Failed to find the board")?,
        None => match boards.as_slice() {
            [only] => only,
            [] => return Err(anyhow::anyhow!("the account has no boards")),
            _ => {
                return Err(usage_with(
                    Code::AmbiguousBoard,
                    format!(
                        "the account has more than one board, name one with --board: {}",
                        listed()
                    ),
                ));
            }
        },
    };
    let detail: BoardDetail = client
        .get(&format!("/api/boards/{}", board.id))
        .context("Failed to read the board")?;
    Ok((board.id.clone(), detail.columns))
}

/// Reads the cards of a board, ordered by column and then as the export sends them.
fn load_cards(
    client: &Client,
    board_id: &str,
    columns: &[Column],
    now: DateTime<Utc>,
) -> anyhow::Result<Vec<Card>> {
    let Export {
        mut tasks,
        colors,
        users,
    } = client
        .get(&format!("/api/boards/{board_id}/export-data"))
        .context("Failed to read the board export")?;
    tasks.sort_by_key(|sent| {
        columns
            .iter()
            .position(|column| column.id == sent.value.column_id)
            .unwrap_or(usize::MAX)
    });
    let palette: HashMap<&str, &Color> = colors
        .iter()
        .map(|color| (color.id.as_str(), color))
        .collect();
    let usernames: HashMap<&str, &str> = users
        .iter()
        .map(|user| (user.id.as_str(), user.username.as_str()))
        .collect();
    Ok(tasks
        .into_iter()
        .map(|Sent { value, raw }| Card::new(value, raw, columns, &palette, &usernames, now))
        .collect())
}

/// Finds the card an id or the start of one names.
fn resolve<'a>(cards: &'a [Card], word: &str) -> anyhow::Result<&'a Card> {
    let index = position(cards, word).context("Failed to find the card")?;
    Ok(&cards[index])
}

/// Finds where in `cards` the card an id or the start of one names sits.
fn position(cards: &[Card], word: &str) -> anyhow::Result<usize> {
    let prefix = word.to_lowercase();
    if prefix.len() < MIN_PREFIX || !prefix.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return Err(anyhow::anyhow!(
            "a card id needs at least {MIN_PREFIX} hex characters: {word}"
        ));
    }
    let mut found = None;
    for (index, card) in cards.iter().enumerate() {
        let id = card.task.id.to_lowercase();
        if id.starts_with(&prefix) {
            if id == prefix {
                return Ok(index);
            }
            if found.is_some() {
                return Err(anyhow::anyhow!(
                    "{word} matches more than one card, give more characters"
                ));
            }
            found = Some(index);
        }
    }
    found.ok_or_else(|| anyhow::anyhow!("no card starts with {word}"))
}

/// Which optional columns an `ls` line carries.
#[derive(Copy, Clone, Debug, Default)]
struct Extras {
    /// Whether the ticks column shows.
    ticks: bool,
    /// Whether the holder column shows.
    holders: bool,
}

/// A card with the names its ids stand for.
struct Card {
    /// The card as the export sent it.
    task: Task,
    /// The JSON the export sent for the card.
    raw: Value,
    /// Name of the column the card is in.
    column: String,
    /// Whether that column counts as done.
    done: bool,
    /// Size label of the card.
    size: String,
    /// Palette word of the card's color, if it has one.
    color: Option<String>,
    /// Who holds the card while a lease is live.
    holder: Option<String>,
}

/// Names who holds `task` at `now`: the agent's name or the member's username while the owner's
/// lease holds.
fn holder_of(task: &Task, usernames: &HashMap<&str, &str>, now: DateTime<Utc>) -> Option<String> {
    let live = |end: &str| DateTime::parse_from_rfc3339(end).is_ok_and(|at| at > now);
    let owner = task.owner.as_ref()?;
    (task.claim_fence > 0 && owner.lease_expires_at.as_deref().is_none_or(live)).then(|| {
        match &owner.holder {
            Holder::Agent { name } => name.clone(),
            Holder::Human { id } => usernames
                .get(id.as_str())
                .map_or_else(|| id.clone(), |name| (*name).to_string()),
        }
    })
}

impl Card {
    /// Names the ids of `task` and decides whether its lease is live at `now`.
    fn new(
        task: Task,
        raw: Value,
        columns: &[Column],
        palette: &HashMap<&str, &Color>,
        usernames: &HashMap<&str, &str>,
        now: DateTime<Utc>,
    ) -> Self {
        let column = columns.iter().find(|column| column.id == task.column_id);
        let color = task.color_id.as_deref().map(|id| palette.get(id));
        Self {
            column: column
                .map_or("?", |column| column.name.as_str())
                .to_string(),
            done: column.is_some_and(|column| column.is_done),
            size: color
                .flatten()
                .map(|color| color.label.as_str())
                .filter(|label| !label.is_empty())
                .unwrap_or(UNSIZED)
                .to_string(),
            color: color.map(|color| {
                color
                    .map_or(UNKNOWN_COLOR, |color| color.value.as_str())
                    .to_string()
            }),
            holder: holder_of(&task, usernames, now),
            raw,
            task,
        }
    }

    /// The cells of the card's row, with the optional columns `extras` asks for.
    fn cells(&self, extras: Extras) -> Vec<String> {
        let labels = if self.task.labels.is_empty() {
            BLANK.to_string()
        } else {
            self.task.labels.join(",")
        };
        let mut cells = vec![
            short(&self.task.id),
            self.column.clone(),
            self.size.clone(),
            labels,
        ];
        if extras.ticks {
            cells.push(self.ticks());
        }
        if extras.holders {
            cells.push(self.holder.clone().unwrap_or_else(|| BLANK.to_string()));
        }
        cells.push(self.task.name.clone());
        cells
    }

    /// Ticked outcomes over all outcomes, or a blank when there are none.
    fn ticks(&self) -> String {
        let total = self.task.subtasks.len();
        if total == 0 {
            return BLANK.to_string();
        }
        let ticked = self
            .task
            .subtasks
            .iter()
            .filter(|outcome| outcome.done)
            .count();
        format!("{ticked}/{total}")
    }
}

#[cfg(test)]
mod tests;
