# Rust style

Rule ids are permanent, and a new rule takes the next free number in its scope.
S-X rules apply in every language and S-R rules apply to Rust.

This guide states how Rust is written here, one rule per section with an
example. The lint set that `dev init` installs enforces the mechanical rules,
and each rule names its check on a `Lint:` line or says `Review` when a reviewer
checks it. A project adds its own rules under the `## This project` section that
`dev init` appends.

## At a glance

| Context | Mood | Case | Trailing period |
|---|---|---|---|
| `///` summary | third person ("Creates", "Returns") | Capitalized | yes |
| `///` on a const or field | noun phrase | Capitalized | yes |
| Inline `//` comment | present tense, "we" welcome | Capitalized | no |
| `// NOTE:` and `// TODO:` | marker, then a sentence | Capitalized | no |
| Error `Display` message | phrase | lowercase | no |
| Person-facing message (S-X4) | full sentences, no semicolon | Capitalized | yes |
| Rustdoc section | `# Examples`, `# Errors`, `# Panics`, `# Safety` | h1 | |

## Every language

### S-X1. Name a thing for its purpose in as few words as tell it apart

A Java-length name usually means two concerns in one thing.

Review

```rust
// Good
pub struct Retry {
    pub attempts: u32,
}

// Bad
pub struct ConnectionRetryAttemptCounterState {
    pub attempts: u32,
}
```

### S-X2. Write a durable comment as a principle, never as a pointer to another place in the code

Say what the code is and why, in the module's own vocabulary. Never narrate
history, speculate about the future, name the code that calls it, or point at a
file, a line or a task id. Every comment, `//`, `///` and `//!` alike, also
follows the project's prose rules.

A pointer to another place in the code rots the moment that code moves. A module
doc never names the code it was ported from. Agent directives never go into
human-facing prose.

Review

```rust
// Good
// Separators are normalized first so both slash forms parse the same

// Bad
// Moved here from parser.rs, see TODO-142
```

### S-X3. Put a blank line before a full-line comment that follows code

A full-line comment that follows code at the same or a deeper indent, such as
the last line of a method chain, gets a blank line above it. An end-of-line
comment needs none. The lint skips a comment inside a Rust method chain or a
literal, where rustfmt removes blank lines.

Lint: `lint.luau` comment spacing

```rust
// Good
let config = load_config()?;

// Apply overrides from the environment
config.apply_env_overrides();
let timeout = 30; // seconds

// Bad
let config = load_config()?;
// Apply overrides from the environment
config.apply_env_overrides();
```

### S-X4. Write a person-facing message as full sentences

A person-facing message is a refusal, a hint or a nothing-changed note that a
CLI prints for a person. Write it as full sentences: capitalized, ending in a
period, with no semicolon and no program prefix. Split a reason from its
consequence into two sentences. A usage synopsis line, such as
`usage: tool <command> ...`, is exempt from this rule and stays lowercase. It names
a form, not a sentence. A message may also end on a bare command introduced by
a colon, as in `Lift it with: tool drain off`, with no final period and no
backticks, to keep the command clean for a reader who copies it from the
terminal.

An error `Display` message stays a lowercase phrase with no period (S-R6).
Another error wraps it, and the application code at the boundary turns it into
the sentences a person reads.

Review

```rust
// Good
eprintln!("The config file is missing. Run `tool init` to create it.");

// Bad
eprintln!("config file is missing, run `tool init` to create it");
```

### S-X5. Name a limit once, with its unit

Name a threshold, timeout or limit as one constant carrying its unit. A
multiplier over a base is a coding failure that `coding` C-X6 bans.

A sentinel such as `NO_TARGET_FRAME` measures nothing, so its name needs no
unit and its doc says what it marks. A constant that measures something, an
initial value included, keeps its unit.

Review

```rust
// Good
const READ_TIMEOUT_SECS: u64 = 30;

// Bad
const READ_TIMEOUT: u64 = 30;
```

### S-X6. Group imports std, external, then the crate

Import a function through its module and a type directly. A constant is
imported at the top and used by its bare name, in tests too. A constant whose
bare name is ambiguous, such as `TIMEOUT` from both `udp` and `tcp`, is
renamed on import with `use udp::TIMEOUT as UDP_TIMEOUT`. Writing
`udp::TIMEOUT` through its module is the fallback when a rename reads worse.

Lint: rustfmt `group_imports`, `imports_granularity`

```rust
use std::io;
use std::path::PathBuf;

use anyhow::Context;

use crate::config::Config;
use crate::config::GIVE_UP_SECS;
use crate::fs;
use crate::udp::TIMEOUT as UDP_TIMEOUT;

let config = Config::load_from_path(&path)?;
let bytes = fs::read_all(&path)?;
let deadline = GIVE_UP_SECS.max(UDP_TIMEOUT);
```

### S-X7. Name a file with one lowercase word

Let the folder carry the context. A second word needs a real ambiguity in the
same folder.

Review

```text
Good: src/pdf/object/circle.rs
Bad:  src/pdf/object/pdf_circle.rs
```

### S-X8. Use a four-space indent

Every language indents with four spaces, except where a format requires tabs.

Lint: rustfmt `tab_spaces`, whose default is 4

```rust
// Good
fn run() {
    start();
}

// Bad
fn run() {
  start();
}
```

## Rust

### Naming

A name says what a thing is for, and the folder or crate carries the context.

### S-R1. Name a type the way its crate already does

In a multi-crate workspace, use plain names inside the crate (`Client`,
`Server`). In a single crate, prefix the type with its module path in
PascalCase.

In a single crate every type is re-exported at the root, so the prefix is the
namespace and `clippy::module_name_repetitions` stays off.

A type that never reaches the crate root (private, or `pub(crate)` used only
inside its module) is named for its role in its own file, with no module
prefix: `wire.rs` holds `WireTask` and `WireComment`.
The prefix keeps a name unambiguous at the root, and a type that stays in its
file never meets another there. Once a type is re-exported at the root, the
module-path prefix applies and it takes the full path (`BoardRemote`).

A `pub(crate)` type that a sibling module names by path is not re-exported
at the root. It keeps its module-path prefix, and the sibling module
imports it by path.

Review

```rust
// Single crate, src/pdf/object/circle.rs
pub struct PdfObjectCircle {
    pub center: PdfPoint,
    pub radius: f32,
}
```

### S-R2. Flatten a generic type with an alias

Give each common instantiation of a generic type its own name.

Review

```rust
pub type UnixPath = Path<UnixEncoding>;
pub type ParseResult<'a, T> = Result<(&'a [u8], T), ParseError>;
```

### S-R3. Name a conversion by whether it borrows or consumes

`as_*` borrows, `to_*` converts, `into_*` consumes, `with_*` makes a variant,
and `*_checked` is the fallible twin. Sourced constructors read `load_from_*`
and `add_from_*`, and an accessor takes the bare noun with no `get_`.

Lint: `clippy::wrong_self_convention` for `as_`, `to_`, `into_` and `is_`.
`lint.luau` getters for `get_`.

```rust
// Good
fn as_path(&self) -> &Path;
fn to_string_lossy(&self) -> Cow<'_, str>;
fn into_string(self) -> String;
fn with_extension(&self, extension: &str) -> PathBuf;
fn push_checked(&mut self, path: impl AsRef<Path>) -> Result<(), CheckedPathError>;
fn file_name(&self) -> Option<&str>;

// Bad
fn get_file_name(&self) -> Option<&str>;
```

### S-R4. Name an extension trait `*Ext`

A trait that adds methods to a foreign type ends in `Ext`.

Review

```rust
pub trait LuaTableExt {
    fn raw_get_ext<V: FromLua>(&self, key: &str) -> LuaResult<V>;
}

impl LuaTableExt for LuaTable {
```

### S-R5. Use a leading underscore only to discard a value or hold a guard

An underscore marks a value nothing reads, never a private name.

Review

```rust
pub struct Path<T> {
    _encoding: PhantomData<T>,
    inner: [u8],
}
```

### Error message form

### S-R6. Write an error message as a lowercase phrase with no period

Give a derived `Display` a `#[display("...")]` string on every variant, or the
variant prints as its bare name.

An error's `Display` text stays lowercase with no period in every case, and the
screen or CLI layer that shows it to a person turns it into a full sentence.

Review

```rust
#[derive(Clone, Debug, PartialEq, Eq, Display, Error)]
pub enum SizeParseError {
    #[display("missing rows")]
    MissingRows,
    #[display("invalid rows: {_0}")]
    InvalidRows(ParseIntError),
}
```

### Rustdoc

Rustdoc follows std: third person, linked, and limited to what the caller can
observe.

### S-R7. Write the summary as one third-person sentence

Open with "Creates", "Returns", "Represents a" and the like, never a bare
imperative.

Rust docs follow std's third person even though Lua doc summaries are
imperative.

A failing variant's doc opens with a When clause and a trailing period,
in any enum that reports a failing condition, whether or not it is an error
type ("When the path holds neither a jj nor a git repo."). In a mixed enum, an
ordinary outcome variant keeps the noun phrase.

A `pub fn` that returns `Option` names its None case in the summary sentence
("Returns the final component of this path, if there is one.") and has no
`# Errors` section, which is for `Result` only.

A const or field doc is a noun phrase ("Maximum size of ..."), never a verb
phrase such as "Sets the ..." or "Represents the ...". A bool field or flag
may open its doc with `Whether`, as std does, and every other field stays a
noun phrase.

Review

```rust
// Good
/// Returns the final component of this path, if there is one.
pub fn file_name(&self) -> Option<&str> {
    self.components().next_back().and_then(Component::as_normal)
}

// Bad
/// Return the file name.

// Good
/// When the path holds neither a jj nor a git repo.
#[display("path holds neither a jj nor a git repo")]
NoRepo,

// Bad
/// The path holds neither a jj nor a git repo.
#[display("path holds neither a jj nor a git repo")]
NoRepo,
```

### S-R8. Add a paragraph only for what the caller can observe

After the summary, write only an edge case, a no-op condition, an equivalence to
another method, or what stays unchanged. Mechanism, history and a restatement of
the signature never appear.

Review

```rust
/// Updates [`self.extension`] to `extension`.
///
/// Returns `false` and does nothing if [`self.file_name`] is [`None`],
/// returns `true` and updates the extension otherwise.
pub fn set_extension(&mut self, extension: &str) -> bool {
```

### S-R9. Pick the doc register by crate type

A library documents every public item, gives nearly every `pub fn` an
`# Examples` section, and doctests its README. An application gives every item,
every field included, a one-line `///` summary and has no doctests.

Test-support code (`tests/common/*`, helpers inside an integration-test crate,
`#[cfg(test)]` modules) needs no `///` summary. Where one helps, `//` and `///`
both do. The `///` above is required only on code the crate ships.

Review.

```rust
#[doc = include_str!("../README.md")]
#[cfg(doctest)]
pub struct ReadmeDoctests;
```

### S-R10. Link items and backtick parameters

Name every item in a doc with an intra-doc link, and backtick a parameter or a
literal value. A parameter cannot be linked, which is the whole split.

Review

```rust
/// Joins `path` onto this [`PathBuf`], returning [`CheckedPathError`] if `path`
/// would escape it.
pub fn join_checked(&self, path: impl AsRef<Path>) -> Result<PathBuf, CheckedPathError> {
```

### S-R11. Head rustdoc sections at h1

Use `# Examples`, `# Errors`, `# Panics` and `# Safety`, never a smaller
heading.

Lint: `clippy::missing_errors_doc`, `missing_panics_doc`, `missing_safety_doc`
for presence, and `lint.luau` doc headings for the level.

```rust
// Good
/// Parses `input` as a terminal size in `ROWSxCOLS` form.
///
/// # Errors
///
/// Returns [`SizeParseError::MissingRows`] if `input` has no rows.

// Bad
/// ### Errors
```

### S-R12. Document a module as an essay or one line

A public module that is a real API surface gets a `//!` essay with at least one
`#` section, as `std::io` has. Any other `pub mod` gets one `///` line at its
declaration. A private module and a `#[cfg(test)]` module get nothing.

A module doc never names the code it was ported from, whether a file in
another repo, an archive or an older implementation. That pointer rots like
any other pointer to code elsewhere.

Lint: `lint.luau` module docs, which flags a `//!` block under four lines

```rust
// Good
/// Contains constants associated with different path formats.
pub mod constants;

mod parser;

// Bad
//! Ported from the love2d original in `old/path.lua`.
pub mod constants;
```

### Modules and imports

A module file keeps its paths at the top.

### S-R13. Import a type with `use` at the top of the file, and never import a crate's `Result` over std's

Never write `super::` or `crate::` inline in a signature, a field or an
expression. `self::` is no exception: when a binding shadows a helper, rename
the binding or the helper.

Inline paths hide a signature's real dependencies.

A `use` of a crate's `Result` shadows std's `Result` for the whole file, so a
signature with another error type has to spell std's out. Write the crate's
type qualified in the signature (`mlua::Result<T>`, as `io::Result` and
`anyhow::Result` are written). Where a file must import it, rename it to the
crate name plus `Result` (`use mlua::Result as MluaResult;`).

Review

```rust
// Good
use crate::config::PasswordFeedback;

fn prompt(feedback: PasswordFeedback) -> Result<String> {

// Bad
fn prompt(feedback: super::PasswordFeedback) -> Result<String> {

// Good
fn load(lua: &Lua) -> mlua::Result<Config> { ... }

use mlua::Result as MluaResult;
fn load(lua: &Lua) -> MluaResult<Config> { ... }

// Bad
use mlua::Result;
fn load(lua: &Lua) -> Result<Config> { ... }
```

### S-R14. Put an import behind `#[cfg]` inside the item it serves

Put an import behind `#[cfg(...)]` inside the item it serves: a `mod`, a
function body, or a cfg block inside a function body. Never put it at the top
level of a file. rustfmt never moves an import between scopes, so the attribute
stays on the right import. A `pub use` or `pub(crate) use` re-export behind
`#[cfg(...)]` stays at the top level.

Lint: `lint.luau` cfg imports

```rust
// Good
use std::io;
use std::process::Command;

#[cfg(windows)]
fn detach(command: &mut Command) -> io::Result<()> {
    use std::os::windows::process::CommandExt;

    command.creation_flags(DETACHED_PROCESS);
    Ok(())
}

fn spawn(command: &mut Command) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        command.creation_flags(DETACHED_PROCESS);
    }
    Ok(())
}

// Bad
use std::io;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::process::Command;
```

### S-R15. Declare a module as a named file plus a directory

Keep `mod.rs` only under `tests/`, as a shared helper for integration-test
binaries.

Lint: `clippy::mod_module_files`

```text
Good: src/parser.rs, src/parser/lexer.rs
Bad:  src/parser/mod.rs, src/parser/lexer.rs
```

### S-R16. Order a module file as mods, re-exports, then items

The `mod` list comes first, its `pub use` re-exports next, the file's own items
last.

Review

```rust
mod lexer;
mod token;

pub use lexer::Lexer;
pub use token::{Token, TokenKind};

pub struct Parser {
    lexer: Lexer,
}
```

### S-R17. Glob-import only preludes, macro packs, the domain module and a test module's parent

Every other import names its items. A `#[cfg(test)]` module may glob-import its
parent with `use super::*` (`testing` T-R1).

Review (`clippy::wildcard_imports` stays off)

```rust
use log::*;
use mlua::prelude::*;

use crate::pdf::*;

#[cfg(test)]
mod tests {
    use super::*;
}
```

### Comments

Make the code say it first, and comment only what the code cannot say.

### S-R18. Restructure instead of writing a long comment

Restructure the code when a `//` comment runs to three or more consecutive lines
of solid prose. A bare comment line ends a run, and each paragraph counts on
its own. Lint fails a run of seven or more lines and a reviewer judges a run
of three to six lines. Never split a paragraph into bullets to get under the
limit. A long doc comment is fine.

Lint: `lint.luau` comment runs, which fails a run of seven or more lines, warns
from three and passes a run that holds a numbered list item

```rust
// Good
let normalized = path.components().fold(PathBuf::new(), push_normalized);

// Bad
// Walk every component, skip `.` entirely, and pop the last pushed
// component on `..` unless only the root is left, in which case the `..`
// is dropped so the result never climbs above the root.
let mut normalized = PathBuf::new();
```

### S-R19. List separate cases as a numbered list

Enumerate cases inside a comment as a numbered list, one line per case, and only
when the cases are genuinely separate.

Review

```rust
// Load order matters for the script:
// 1. Fonts are registered first so the script can name them
// 2. Pages are created after it runs so they see its settings
let fonts = Fonts::load_from_dir(&config.font_dir)?;
```

### S-R20. Write a one-liner capitalized, present tense, no period

A `//` one-liner starts with a capital, reads in the present tense and has no
trailing period. "We" is welcome. `dev fmt` removes the period from a one-liner
and leaves a multi-line run, a doc comment and an ellipsis alone.

Line comments wrap at 100 columns, rustfmt's default width.

Lint: `lint.luau` comment periods

```rust
// Good
// If output is not specified, we use the title with a .pdf extension
let output = args.output.unwrap_or_else(|| title.with_extension("pdf"));

// Bad
// output defaults to the title.
let output = args.output.unwrap_or_else(|| title.with_extension("pdf"));
```

### S-R21. Flag a caveat with NOTE and pending work with TODO

Use `// NOTE:` for a caveat and `// TODO:` for pending work, and hang-indent
continuation lines under the text.

Review

```rust
// NOTE: We keep the trailing separator so joining a file name onto this path
//       never has to check whether one is already there.
let mut base = root.as_os_str().to_owned();
```

### S-R22. Head each block of a long function with one intent line

When a function has three or more logical blocks, give each block one comment
line saying what it is for. A test function with three or more blocks takes one
intent line per block, like any other function.

Review

```rust
pub fn run(config: &Config) -> anyhow::Result<()> {
    // Load the fonts the script may reference
    let fonts = Fonts::load_from_dir(&config.font_dir).context("Failed to load fonts")?;

    // Run the script against a fresh document
    let document = Script::load_from_path(&config.script)
        .and_then(|script| script.run(&fonts))
        .context("Failed to run script")?;

    // Write the finished document to disk
    document.save(&config.output).context("Failed to save document")
}
```

### Constants

A constant lives with whatever owns it.

### S-R23. Keep a constant beside what uses it

A constant used by one file stays in that file. In a binary, a constant several
files share goes in a top-level `constants.rs`. In a library, it goes in the
module that owns the concept and is re-exported from the root.

A constant that several modules need and none owns is shared logic that wants a
module of its own.

Review

```rust
// Library, src/codec.rs, callers import it and use it as MAX_FRAME_SIZE
pub const MAX_FRAME_SIZE: usize = 16 * 1024;
```

### S-R24. Declare a type's own value as an associated const

A value that describes one type goes in that type's `impl`, like std's move of
`u32::MAX` onto `u32`.

Review

```rust
impl Frame {
    /// Length of the frame header in bytes.
    pub const HEADER_LEN: usize = 8;
}
```

### S-R25. Doc-comment a binary's constants

Fill `constants.rs` with doc-commented `pub const` and `static` items, grouped
into nested modules when they cluster. A lazy value is a std `LazyLock`, which
is `coding` C-R16.

Review

```rust
/// Maximum number of bytes read from a pipe per call.
pub const MAX_PIPE_CHUNK_SIZE: usize = 16384;

/// User-oriented paths.
pub mod user {
    /// Path to the configuration file.
    pub static CONFIG_FILE_PATH: LazyLock<PathBuf> =
        LazyLock::new(|| config_dir().join("config.toml"));
}
```

### Generics form

### S-R26. Put impl-header bounds in a `where` block

Use a `where` block even for one bound. Const generics stay inline.

Lint: ast-grep `impl-inline-bound`

```rust
// Good
impl<T> Utf8Path<T>
where
    T: Utf8Encoding,
{

impl<'a, const N: usize> TryFrom<&'a [u8; N]> for UnixComponent<'a> {

// Bad
impl<T: Utf8Encoding> Utf8Path<T> {
```

### S-R27. Inline a short fn-level bound

A function bound that fits on one line stays inline.

Review

```rust
pub fn new<S: AsRef<[u8]> + ?Sized>(s: &S) -> &Self {
```

### S-R28. Elide lifetimes wherever the compiler allows

Write `'_` for an opaque borrow in an impl header, and name a lifetime that is a
domain concept after the domain (`'lua`). Otherwise use `'a`.

Lint: `clippy::needless_lifetimes`, `elidable_lifetime_names`, rustc
`elided_lifetimes_in_paths`

```rust
// Good
impl fmt::Display for WindowsComponent<'_> {

// Bad
impl<'a> fmt::Display for WindowsComponent<'a> {
```

### Attributes and manifests form

### S-R29. Write derives in one order

`Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash`, then
external derives such as serde and `derive_more`.

Lint: `lint.luau` derive order

```rust
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PageId(u32);
```

### S-R30. List dependencies alphabetically

Trimming unused features with `default-features = false` is `coding` C-R38.

Lint: `cargo sort --check`

```toml
[dependencies]
anyhow = "1"
derive_more = { version = "1", default-features = false, features = ["display", "error", "from"] }
log = "0.4"
```

### Formatting

### S-R31. Format with nightly rustfmt and the lint set's `rustfmt.toml`

Its unstable block makes the import grouping of S-X6 mechanical. `cargo fmt
--check` runs as its own CI step.

Lint: `cargo +nightly fmt --check`

```toml
max_width = 100
newline_style = "unix"
indent_style = "Block"
use_field_init_shorthand = true

# Unstable features
unstable_features = true
imports_granularity = "Module"
group_imports = "StdExternalCrate"
reorder_impl_items = true
normalize_doc_attributes = true
```

## This project

Rules that apply only to this project go here.

### P1. Name a type without its module path

Name a type for the domain concept it holds (`Task`, `AuthUser`,
`CredentialKind`). This project is exempt from S-R1: its modules are few
and every type name is already unique in the crate.

Review

```rust
// src/models.rs
pub enum CredentialKind {
```

### P2. Keep the OpenAPI spec to the JSON API

Annotate only handlers an API client calls with `#[utoipa::path]`, and list
only them in `ApiDoc`. HTML pages and htmx fragments stay in the router and
out of the spec.

Lint: `src/routes/openapi.rs`

### P3. Put `operation_id` right after `path`

Every `#[utoipa::path]` sets an explicit snake_case `operation_id` on the line
after `path`, so renaming a handler leaves the contract unchanged.

Lint: `src/routes/openapi.rs` (presence and uniqueness), Review (order)

```rust
#[utoipa::path(
    get,
    path = "/api/tasks",
    operation_id = "list_tasks",
    tag = "Tasks",
```

### P4. Write plain backticks in docs that reach the spec

utoipa copies the `///` doc of a `ToSchema` type, its fields and an annotated
handler into the spec verbatim, so an intra-doc link reaches agents as raw
``[`Task`]`` text. Backtick the name there instead. This overrides S-R10 for
those docs only.

Review

```rust
/// A task as the API returns it, with its `Column` id.
#[derive(Clone, Debug, serde::Serialize, ToSchema)]
```

### P5. Write new JavaScript in modern syntax

New JavaScript in `static/` and `tests/js/` always uses `const`, `let` and
arrow functions, even beside ES5 neighbours. Old code converges as it is
touched, and an existing file is not converted for its own sake.

Review

```js
// Good
const columns = tasks.map((task) => task.column);

// Bad
var columns = tasks.map(function (task) { return task.column; });
```

### P6. Apply S-R13 in test code too

A test module imports a type with `use` at the top like any other code. A
`#[cfg(test)]` module has no exemption from the ban on inline `super::` and
`crate::` paths.

Review

```rust
// Good
#[cfg(test)]
mod tests {
    use crate::models::Quotas;

    #[test]
    fn default_should_pin_the_limit() {
        assert_eq!(Quotas::default().stored_mib_per_board, 65_536);
    }
}

// Bad
assert_eq!(crate::models::Quotas::default().stored_mib_per_board, 65_536);
```

### P8. Name a module file in snake_case, two words when one is not enough

A file may carry a two-word name when one word would be vague:
`src/routes/local_time.rs`, like `calendar_export.rs`. Do not rename it to a
single word. This overrides S-X7 for these files.

Review

```rust
// Good
mod local_time;

// Bad
mod time;
```

### P9. Add context to every `?` in main.rs, the CLI paths and src/db

Put context on every `?` in `main.rs` and the CLI paths, which take `anyhow`,
and in `src/db`, which takes the `DbContext` extension instead and never
`anyhow`. This is stricter than C-R3, which allows a bare `?` where the error
already reads well. Library code outside the db module keeps its own error
type and is exempt.

Review

```rust
// Good
let board = client.board(&id).context("Failed to load the board")?;
let row = self.read_row(&id).context("Failed to read the row")?;

// Bad
let row = self.read_row(&id)?;
```

### P10. Keep schema history out of doc comments

Schema history lives in git and the fingerprint list, never in a doc comment:
the doc above `SCHEMA_VERSION` says only what the current schema is and why an
older binary refuses a newer file.

Review

```rust
// Good
/// Bumped whenever a stored struct or table changes, so an older binary refuses a newer file.

// Bad
/// Version 7 added labels, version 8 added the bin.
```

### P12. Write a person-facing shell message as full sentences

A message a person reads from a `.dev` script is one or more short sentences,
each capitalized and ending in a period, with no semicolon and no program
prefix: the person ran the verb and knows which script speaks. Output another
script or a card note parses is exempt.

Review

```bash
# Good
printf 'Landed %s.\n' "$sha"
printf 'No commit since batch-%s. Nothing to release.\n' "$batch"

# Bad
printf 'land: landed %s\n' "$sha"
```

### P13. Doc a small enum on the enum, not on each variant

A small closed enum whose variant names explain themselves needs a doc comment
only on the enum. This overrides S-R9 for those variants. A variant whose
name does not explain itself keeps its own doc.

Review

```rust
// Good
/// A group a board page lists its templates under.
pub enum Category {
    Marketing,
    Sales,
    Finance,
}

// Bad
pub enum Category {
    /// Templates for marketing.
    Marketing,
    /// Templates for sales.
    Sales,
    /// Templates for finance.
    Finance,
}
```

### P14. Leave a handler's `?` on an `AppError` without context

P9 does not cover a handler returning `AppError` with `?`. `AppError::from`
already turns a typed database refusal into the right status and turns anything
else into a server error, so a `.context()` either reaches the client body or
needs a second wrapper type. A handler's `?` stays bare.

Review

```rust
// Good
db.set_active_timer(&timer).map_err(AppError::from)?;

// Bad
db.set_active_timer(&timer).context("Failed to set the active timer")?;
```

### P15. Let a test check static asset text read with `include_str!`

A test may assert on the text of a static file read with `include_str!`, for a
presence or absence check such as a required class or a banned glyph. Behavior
stays in the JS tests, and the rest of the test logic stays in Rust.

Review

```rust
#[test]
fn style_css_should_keep_the_stripe_inset() {
    assert!(include_str!("../../static/style.css").contains("inset 4px 0 0 var(--hl-stripe)"));
}
```

### P16. Keep a dry run on the `Commit` enum

A db function on a write path takes a `Commit` argument and ends its
transaction with `Commit::Write` or `Commit::Discard`. A dry run passes
`Commit::Discard`, so the function never takes a `bool` flag or a second
function for the dry run, and the dry run runs the same code as a real write.

Review

```rust
// Good
pub fn change_links_logged(
    &self,
    ids: &[String],
    edit: &LinkEdit<'_>,
    commit: Commit,
    actor: Actor<'_>,
) -> DbResult<ChangeOutcome<LinkRefusal>> {

// Bad
pub fn change_links_logged(
    &self,
    ids: &[String],
    edit: &LinkEdit<'_>,
    dry_run: bool,
    actor: Actor<'_>,
) -> DbResult<ChangeOutcome<LinkRefusal>> {
```

### P17. Write a version doc entry for one change as one sentence

A doc comment on a version-specific item that records a single change is one
plain sentence. A numbered list is for two or more items, so a list of one is
never written. P10 keeps schema history out of doc comments, so this covers only
an item that exists for one version, such as a per-version migration constant,
and its entry names that version and no other.

Review

```rust
// Good
/// The permissions the lead standard role gained in version 73.

// Bad
/// Version 73 changes:
/// 1. Adds `subtasks.check` to the lead standard role.
```

### P18. Name a closed set of string markers

A closed set of string markers in `static/` JavaScript, such as the submenu
names a menu opens or the kind a card carries, gets one frozen constant object,
and every comparison and assignment uses its members. A typo in a member then
fails loudly instead of silently never matching. Strings sent to or read from
the API keep their literal form.

Review

```javascript
// Good
const CARD_KIND = Object.freeze({ EPIC: 'epic' });
if (card.dataset.kind === CARD_KIND.EPIC) refreshMarks();

// Bad
if (card.dataset.kind === 'epic') refreshMarks();
```

### P19. End every multi-line JavaScript literal with a trailing comma

Every multi-line object and array literal in JavaScript takes a trailing comma,
so adding an entry changes one line.

Lint: ast-grep `js-trailing-comma`

```js
// Good
var config = {
  name: 'board',
  size: 3,
};

// Bad
var config = {
  name: 'board',
  size: 3
};
```

### P20. Keep helpers shared by route test files in `test_support.rs`

A helper that two or more route test files use lives in
`src/routes/test_support.rs`, and no test file imports from another test file.

Review

```rust
// Good
use super::test_support::{Reply, call};

// Bad
use super::passkey_tests::{Reply, call};
```

### P21. Take a CSS colour from a named property, with a dark rule

A colour in `static/style.css` comes from a custom property such as `--bg`,
`--ink`, `--muted`, `--card-border` or `--btn-bg`, and a literal colour appears
only where a property is defined or in a `body.dark` rule. A new surface adds
a `body.dark` rule for its own colours in the same change.

Review

```css
/* Good */
.note-panel {
  background: var(--btn-bg);
  color: var(--ink);
  border: 1px solid var(--btn-border);
}
body.dark .note-panel { background: #3e3e3e; border-color: #555555; }

/* Bad */
.note-panel {
  background: #ffffff;
  color: #1f2937;
  border: 1px solid #d1d5db;
}
```

### P22. Import at the top of the file

Every `use` sits in the file's import block, or in a test module's, and never
inside a function body. A `#[cfg]`-gated import still follows S-R14 and goes
in the gated item, which may be a gated block inside a function. This extends
S-R13 to a trait or a type one function uses.

Review

```rust
// Good
use tokio::io::AsyncReadExt;

async fn read_prefix(file: &mut File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).await?;
    Ok(bytes)
}

// Bad
async fn read_prefix(file: &mut File) -> io::Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    ...
}
```

### P23. Leave a private module undocumented

A private module gets no `//!` block, as S-R12 says. Its text goes on the
item docs of what it exports.

Review

```rust
// Good
mod csrf;

/// Refuses a browser write that is not same-origin.
pub fn check_origin(request: &Request) -> Result<(), Refusal> {

// Bad
//! Same-origin checks for browser writes.
mod csrf;
```

### P24. Keep a short header value inline

A short response header value such as `nosniff` or `private, no-cache` stays
inline where it is read. Only a long security policy such as
`SECURITY_POLICY` gets a named constant.

Review

```rust
// Good
response.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));

// Bad
const IMAGE_CACHE: &str = "private, no-cache";
```

### P25. Refuse with a marker error and find it through the chain

A db refusal that has a status of its own is a marker type that implements
`Error`, such as `BoardDenied` or `QuotaExceeded`. `AppError::from` looks for
each marker anywhere in the source chain, so a `.context("Failed to X")` on the
result wraps the error without hiding the marker, and the reply keeps the
marker's own message. A new marker type joins the `From` conversion and the
`wrapped_markers_map_like_bare_markers` test.

Review

```rust
// Good
db.rename_token(&id, name).context("Failed to rename the token")?;

// Bad
db.rename_token(&id, name).map_err(|error| format!("Failed to rename the token: {error}"))?;
```

### P26. Mark an inline SVG icon by what it is

A decorative icon, one inside a control that has an `aria-label` or visible
text, carries `aria-hidden="true"` and `focusable="false"`, plus `width`,
`height`, `viewBox` and `currentColor` for its fill or stroke. A `class` goes on
the svg only when a rule in `static/style.css` targets it, such as `ico-kebab`,
and it never marks decoration. A meaningful icon with no text beside it has
`role="img"`, an `aria-label` and a `<title>`, and no `aria-hidden`. It may carry
its own colour, as the `flag` macro in `templates/flag.html` does.

Review

```html
<!-- Good -->
<button type="button" aria-label="Color options">
  <svg class="ico-kebab" width="4" height="16" viewBox="0 0 4 16" fill="currentColor" aria-hidden="true" focusable="false">...</svg>
</button>

<!-- Bad -->
<button type="button" aria-label="Color options">
  <svg width="4" height="16" viewBox="0 0 4 16" aria-hidden="true">...</svg>
</button>
```

### P27. Do not add a section divider comment

A `// ---- Name ----` line names a group but gives no reason, so write none.
Put a new handler under the existing divider that fits, or in a new module
file. Existing dividers stay until their file is split into modules, and nobody
edits or renames one in passing.

Review

```rust
// Good (placed under the existing "Agent API tokens" divider)
async fn revoke_own_token(account: AccountDb, Extension(user): Extension<AuthUser>) -> Result<Json<RevokeResult>, AppError> {

// Bad
// ---- Agent roles ----
async fn revoke_own_token(account: AccountDb, Extension(user): Extension<AuthUser>) -> Result<Json<RevokeResult>, AppError> {
```
