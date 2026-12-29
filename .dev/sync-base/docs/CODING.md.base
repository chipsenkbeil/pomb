# Rust coding

Rule ids are permanent, and a new rule takes the next free number in its scope.
C-X rules apply in every language and C-R rules apply to Rust.

This guide states how Rust code is written here to stay correct and cheap to
change, one rule per section with an example. The lint set that `dev init`
installs enforces the mechanical rules, and each rule names its check on a
`Lint:` line or says `Review` when a reviewer checks it. A project adds its own
rules under the `## This project` section that `dev init` appends.

## Every language

### C-X1. Never reach into another class's private surface, in production or in tests

A caller that reads private state breaks when the owner changes its layout, and
each reach marks a public operation that is missing. Redesign the public API,
merge the two types, or extract the shared piece. In Rust, keep items private by
default and reach for `pub(crate)` sparingly. Never use `pub(super)`,
`pub(self)` or `pub(in path)`. Control access with module visibility and root
re-exports, and use `pub(crate)` for an item that other modules of the crate
need. Expose plain-data fields as `pub` and keep invariant-bearing fields
private on the same type.

Lint: ast-grep `pub-restricted`

```rust
// Good
pub struct Page {
    pub id: PageId,
    pub title: String,
    objects: Arc<RwLock<Vec<Object>>>,
}

pub(crate) fn render(page: &Page) -> String {
    String::new()
}

fn escape(text: &str) -> String {
    String::new()
}

// Bad
pub(super) fn render(page: &Page) -> String {
    String::new()
}
```

### C-X2. Keep deliberately private state private

State exposed for convenience is state every reader can mutate. Readers get a
snapshot through the type that holds the state, and writers go through its
methods, in production and in tests. The owner's API stays small and
allocation-free on hot paths.

Review

```rust
// Good
let stats = cache.stats();
assert_eq!(stats.hits, 1);

// Bad
assert_eq!(cache.entries.len(), 1);
```

### C-X3. Put nothing in a production module that exists only for tests

A field or branch that only tests reach is code production never exercises. The
test drives the real path, or the seam is injected and production uses it too. A
code path only tests ever take is the same smell. The one exception is a
simulation entry that runs the whole program, set out in the coding skill's
C-X3.

Review

```rust
// Good
client.send(Request::Shutdown).await?;

// Bad
server.force_shutdown_for_tests = true;
```

### C-X4. Make an invariant impossible to violate by structure, rather than a comment asking callers to uphold it

A comment states the invariant and enforces nothing. When a comment asks callers
to uphold an invariant, change the structure so the invariant cannot be broken,
for example an object whose lifetime is the valid window.

Review

```rust
// Good: each parse gets fresh scratch space
pub fn parse(input: &str) -> Result<Ast, ParseError> {
    Scratch::new().parse(input)
}

// Bad
pub struct Parser {
    // NOTE: Callers must clear this before every parse
    scratch: Vec<Token>,
}
```

### C-X5. Give a closed set of named values an enum or named constants, never raw strings spread through the code

An open string admits values outside the set, and a typo in one copy fails at
run time. Ids, paths and user-supplied keys are open-ended and not a set. A name
the program registers itself, such as a component, event or command name, is a
closed set, so it lives as a named constant in one module.

Review

```rust
// Good
pub enum Separator {
    Slash,
    Backslash,
}

let parts = split(path, Separator::Slash);

// Bad
let parts = split(path, "slash");
```

### C-X6. Never write a threshold, timeout or limit as a multiplier over a base

Two numbers drift apart, and no one reads the effective value in the code. Name
the limit as one constant carrying its unit. A genuine ratio stays a ratio.

A sentinel such as `NO_TARGET_FRAME` measures nothing, so its name needs no unit
and its doc says what it marks. A constant that measures something, an initial
value included, keeps its unit.

Review

```rust
// Good
const READ_TIMEOUT_SECS: u64 = 30;

// Bad
const READ_TIMEOUT_SECS: u64 = BASE_TIMEOUT_SECS * TIMEOUT_SCALE;
```

### C-X7. Fix the code a check complains about, and suppress a check only for a genuine false positive

A suppression hides a real finding from every later reader of the line. Suppress
with a local `#[expect(lint, reason = "...")]`, never a bare `#[allow]`. An
`#[expect]` errors once the lint stops firing.

A temporary `expect(dead_code)` is banned, and the caller lands in the same
change as the code it calls.

Cargo builds each file under `tests/` as its own crate, so a crate that uses a
subset of a helper module it shares with other crates may carry one permanent
`#[expect(dead_code, reason = "...")]` on the line that declares that module.
The reason names that cause.

Lint: `clippy::allow_attributes`, `allow_attributes_without_reason`

```rust
// Good
#[expect(clippy::cast_possible_truncation, reason = "frame lengths are capped at 16 KiB")]
let len = frame.len() as u16;

// Bad
#[allow(clippy::cast_possible_truncation)]
let len = frame.len() as u16;
```

### C-X8. Keep one mechanism per concept

Two mechanisms for one concept double what a reader learns and drift apart on
the first change. Two surfaces for one feature share one shape with a
discriminator, never a simple form here and a full form there.

Review

```rust
// Good
pub struct Length {
    pub value: f32,
    pub unit: Unit,
}

// Bad
pub struct Layout {
    pub width_px: u32,
    pub width: Option<Length>,
}
```

### C-X9. Look for an extraction point when a function passes about 40 lines

The number prompts a look and is never a finding on its own. The finding is a
second job with a name of its own inside the function. A long `match` or a
builder is one job and stays whole.

Review

```rust
// Good: each step is a named function
pub fn build(config: &Config) -> anyhow::Result<Document> {
    let fonts = load_fonts(config)?;
    let pages = render_pages(config, &fonts)?;
    Ok(Document::new(fonts, pages))
}
```

### C-X10. Give a persistent identifier a stable unique value at creation

A folder, a config id, a key reference or a runtime instance name never takes a
placeholder default, a mutable display name or a hardcoded suffix. A placeholder
as an id collides on the second item, and a display name as an id breaks every
reference when the name changes.

Review

```rust
// Good
let id = format!("openrouter-{}", Uuid::new_v4().simple());
let provider = Provider { id, name: "Open Router".into() };

// Bad
let provider = Provider { id: "new provider".into(), name: "Open Router".into() };
```

### C-X11. Default a quantity that cannot be measured to a value that contributes nothing, and mark it unknown wherever it shows

An estimate reads as a measurement downstream, and a budget built on it is wrong
with no sign. Never estimate it.

Review

```rust
// Good
pub struct Model {
    pub vram_gb: u32,
    pub vram_known: bool,
}

let model = Model { vram_gb: 0, vram_known: false };

// Bad
let model = Model { vram_gb: 42, vram_known: true };
```

### C-X12. Never paste a value into text a shell parses

Substituted text parses as code, so a value with a quote or a `$` breaks the
script or runs the value. Run the program directly with each value as its own
argument where you can. Where a shell cannot be avoided (ssh, `sh -c`,
`os.execute`, `io.popen`, Rust's `Command::new("sh").arg("-c")`), keep the
script text fixed and pass each value as an environment variable, never as a
text placeholder such as `@NAME@`. ssh joins its arguments into one line that
the remote shell parses again, so an ssh value also takes the POSIX single-quote
form. Pass it on the command line as `ssh host NAME=<quoted> bash -s < script`,
inside single quotes with each embedded quote written as `'\''`. The remote
login shell parses the command line and may be POSIX sh, which cannot read the
`$'...'` form that bash quoting can emit.

Review

```rust
// Good
Command::new("tar").arg("-xf").arg(&archive).status()?;

Command::new("sh")
    .arg("-c")
    .arg(r#"tar -xf "$ARCHIVE""#)
    .env("ARCHIVE", &archive)
    .status()?;

// Bad
Command::new("sh")
    .arg("-c")
    .arg(format!("tar -xf {archive}"))
    .status()?;
```

### C-X13. Ship one CLI with subcommands and the same flag name for the same concept on every subcommand

A second binary or a renamed flag makes the user learn the same thing twice. For
anything that can block on a shared resource, fail fast by default, block with
`--wait`, and offer an async submit plus a `status` subcommand.

Review

```rust
// Good
#[derive(Subcommand)]
enum Command {
    Take {
        #[arg(long)]
        wait: Option<u64>,
    },
    Submit,
    Status,
}

// Bad: a second binary, `lease-take`, with its own `--timeout` flag
```

### C-X14. Put build, test and lint steps in the project's own scripts, and have CI only check out and invoke them

The same step then runs locally, under `ci run` and on hosted runners, and a
failure reproduces on a laptop. In a `dev` project the scripts are
`.dev/commands/<command>`.

Review

```yaml
# Good
- run: dev lint

# Bad
- run: cargo clippy --all-targets -- -D warnings
```

### C-X15. Trigger a CI suite once per commit: `pull_request` for branches, `push` limited to trunk and tags

A workflow with both triggers unscoped runs the suite twice for every pushed
commit that has a pull request.

Review

```yaml
# Good
on:
  pull_request:
  push:
    branches: [master]
    tags: ["v*"]

# Bad
on: [push, pull_request]
```

### C-X16. Delete a field, function or flag that shipped code does not use, and file the idea as a Backlog card

An unused member is read, kept in sync and tested for no caller. Tests alone are
not shipped usage, except for the C-X3 simulation entry, and symmetric halves
(encode and decode, save and load) ship together or both become cards in
Backlog.

Review

```rust
// Good
pub struct Pool {
    size: usize,
}

// Bad
pub struct Pool {
    size: usize,
    map_pool: Option<Vec<u8>>,
}
```

### C-X17. Write a person-facing sentence in the application code at the library boundary

Library code cannot know whether its reader is a CLI, a TUI or a web page, and a
fragment that a caller finishes with a helper splits one sentence across two
layers. Library code returns a value its caller can match, such as an enum
reason or an exit code, and the application code writes the sentence. A producer
never returns a fragment for a caller to finish.

Review

```rust
// Good
return Err(BoardError::Disabled);

// Bad
return Err("is not enabled".into());
```

### C-X18. Take a name another system owns from a shared constant in any code

A literal copy of a role, route or board column name drifts from the system that
owns it and keeps compiling against a stale value. The rule is `testing` T-X3
widened from test code to all code. A name the program registers itself is C-X5.

Review

```rust
// Good
if user.role == Role::ADMIN {

// Bad
if user.role == "admin" {
```

## Rust

### C-R1. Give a library its own error type, and binary code `anyhow`

A library returns a std error type when it is the only failure, or an enum with
`Display` and `Error` written by hand. Deriving them with `derive_more` is
allowed. Library code never uses `anyhow`, even in a lib+bin crate, and never
uses `thiserror`.

Binary code is `main.rs` and the modules only it declares. It returns
`anyhow::Result` with `.context()`, and may skip `anyhow` only while no error
needs context or merging. Binary code that branches on an error keeps a typed
error or downcasts. A lib+bin crate may list `anyhow` in its manifest, so the
finding is `anyhow` use in library code, not the manifest entry.

Lint: `lint.luau` thiserror for a direct `thiserror` dependency. `anyhow` is
Review.

```rust
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    UnexpectedEnd,
    InvalidByte(u8),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEnd => write!(f, "unexpected end of input"),
            Self::InvalidByte(byte) => write!(f, "invalid byte {byte:#04x}"),
        }
    }
}

impl std::error::Error for ParseError {}
```

### C-R2. Return `io::Error` only while every failure has a specific kind

The first `ErrorKind::Other` in library code means it is time for the crate's
own enum with an `Io(io::Error)` variant.

A caller matching on `kind()` learns nothing from `Other`.

Lint: `clippy::io_other_error`, ast-grep `io-error-other` on
`io::Error::other`

```rust
// Good
pub enum LoadError {
    Io(io::Error),
    MissingHeader,
}

// Bad
return Err(io::Error::other("missing header"));
```

### C-R3. Add context only where it adds clarity in a binary

A propagation whose error already reads well to a human needs no context, so it
keeps a bare `?`. A propagation that needs more clarity gets `.context()` or
`.with_context()` on its `?`, phrased "Failed to X".

Review

```rust
let config = Config::load_from_path(&path)
    .with_context(|| format!("Failed to load config from {}", path.display()))?;
```

```rust
check_job_keys(&name, &job)?;
```

### C-R4. Keep `unwrap()` for tests and doctests

Production paths return `Result`. A production `unwrap()` that must stay
carries an `#[expect]` with its reason.

Lint: `clippy::unwrap_used`, `clippy::allow_attributes_without_reason`

```rust
#[expect(clippy::unwrap_used, reason = "the pattern is a literal checked by tests")]
let pattern = Regex::new(r"^\d+x\d+$").unwrap();
```

### C-R5. Bundle related options in a config struct

Pass one struct instead of a run of loosely related arguments.

Review

```rust
// Good
pub fn connect(addr: SocketAddr, config: ClientConfig) -> io::Result<Client> {

// Bad
pub fn connect(
    addr: SocketAddr,
    retries: u32,
    timeout: Duration,
    nodelay: bool,
) -> io::Result<Client> {
```

### C-R6. Take `impl Into`, `impl AsRef` or `impl IntoIterator`

Accept the generic form so the caller never writes `Some(...)` or a clone at the
call site.

Keep a plain `Option<T>` where callers commonly pass None. Take
`impl Into<Option<T>>` only for a parameter callers almost always set, as
`connect_timeout` is.

Review

```rust
pub fn connect_timeout(mut self, timeout: impl Into<Option<Duration>>) -> Self {
    self.connect_timeout = timeout.into();
    self
}

// Good
builder.connect_timeout(Duration::from_secs(5));

// Bad, with an `Option<Duration>` parameter
builder.connect_timeout(Some(Duration::from_secs(5)));

// Good, a parameter callers commonly pass `None` for stays `Option<T>`
pub fn with_title(self, title: Option<&str>) -> Self;

// Bad
pub fn with_title(self, title: impl Into<Option<&str>>) -> Self;
```

### C-R7. Pass a mode as an enum, never as booleans

A domain enum names the mode at the call site where a `true` says nothing.

Lint: `clippy::fn_params_excessive_bools` at two or more parameters,
`struct_excessive_bools` at four or more fields

```rust
// Good
canvas.stroke(&shape, LineCap::Round, Winding::NonZero);

// Bad
canvas.stroke(&shape, true, false);
```

### C-R8. Close a trait set with a sealed supertrait

A private supertrait keeps other crates from implementing the trait.

Review

```rust
mod private {
    pub trait Sealed {}
}

pub trait Encoding: private::Sealed {
    fn label() -> &'static str;
}
```

### C-R9. Bind a guard held for its drop to `_guard`, never a bare `_`

A bare `_` drops the guard at once, and a name with a leading underscore holds
it to the end of the scope.

Review

```rust
// Good
let _guard = lock.lock();

// Bad
let _ = lock.lock();
```

### C-R10. Re-export from the root, and make a module public only for its namespace

Keep modules private and re-export their items from the crate root. Make a
module public only for a group of free functions and constants, for same-named
constants told apart by module, or for a facade crate's sub-crates.

Review

```rust
mod common;
mod unix;
mod windows;

pub mod utils; // read as utils::current_dir

pub use common::*;
pub use unix::*;
pub use windows::*;
```

### C-R11. Re-export a facade's sub-crates as short-named modules

One line per sub-crate, and nothing hoisted to the facade's root.

Review

```rust
pub use foo_core as core;
pub use foo_net as net;
```

### C-R12. Ship a prelude only when callers would import a handful of items

Fill `pub mod prelude` with types and traits only, under their own names. Free
functions and constants stay reachable through their module.

Review

```rust
pub mod prelude {
    pub use crate::{Client, ClientConfig, Request, Response, TransportExt};
}
```

### C-R13. Pair a borrowed type with an owned buffer, and return `Cow`

Follow std's `&Path` and `PathBuf` pairing, and return `Cow` when a result is
maybe-owned.

Review

```rust
pub fn to_string_lossy(&self) -> Cow<'_, str> {
    String::from_utf8_lossy(&self.inner)
}
```

### C-R14. Hand a long-lived closure a `Weak`

Downgrade before the closure captures the state and upgrade per call, so the
closure cannot keep the state alive.

Review

```rust
let pages = Arc::downgrade(&self.pages);
let count = move || pages.upgrade().map_or(0, |pages| pages.read().len());
```

### C-R15. Implement `Deref` only for a pointer-shaped wrapper

A wrapper that adds policy exposes an explicit accessor instead.

`Deref` to the inner value lets a caller bypass the policy.

Review

```rust
// Good
impl Sandbox {
    pub fn lua(&self) -> &Lua {
        &self.lua
    }
}

// Bad
impl Deref for Sandbox {
    type Target = Lua;

    fn deref(&self) -> &Lua {
        &self.lua
    }
}
```

### C-R16. Make a lazy value a std `LazyLock`, never a lazy crate

A static that builds its value on first use is a `LazyLock`. A direct
`once_cell` or `lazy_static` dependency is never added.

Lint: `clippy::non_std_lazy_statics`, and `lint.luau` manifests for a direct
`once_cell` or `lazy_static` dependency

```rust
// Good
pub static CONFIG_FILE_PATH: LazyLock<PathBuf> =
    LazyLock::new(|| config_dir().join("config.toml"));

// Bad
pub static CONFIG_FILE_PATH: Lazy<PathBuf> =
    Lazy::new(|| config_dir().join("config.toml"));
```

### C-R17. Model a state machine as a typestate, and a builder the same way

Each transition is a consuming method. A builder's setters take the field's
bare name and swap a type parameter when the field's type changes.

Review

```rust
impl<H, C> ClientBuilder<H, C> {
    pub fn auth_handler<U>(self, auth_handler: U) -> ClientBuilder<U, C> {
    pub fn config(self, config: ClientConfig) -> Self {
}
```

### C-R18. Abstract a backend only when a second one exists

Put a backend behind one small trait only when a second implementation exists
or the trait is a plugin boundary that several providers implement.

A trait with one implementation is indirection that only makes the code harder
to follow.

Review

```rust
pub trait Backend {
    fn read_file(&self, path: &Path) -> io::Result<Vec<u8>>;
}

impl Backend for LocalBackend {
impl Backend for SshBackend {
```

### C-R19. Give every public type `Debug`

Derive it or write it by hand.

Lint: rustc `missing_debug_implementations`

```rust
#[derive(Clone, Debug)]
pub struct ClientConfig {
    pub retries: u32,
}
```

### C-R20. Mark tiny hot methods `#[inline]` and borrowed wrappers `#[repr(transparent)]`

A wrapper over a borrowed slice is `repr(transparent)` so the cast to it is
sound.

Review

```rust
#[repr(transparent)]
pub struct Path<T> {
    _encoding: PhantomData<T>,
    inner: [u8],
}

impl<T> Path<T> {
    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        &self.inner
    }
}
```

### C-R21. Declare wire shape at the type

Use serde's `rename_all` on the type, never a rename on each field.

Review

```rust
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileInfo {
    pub file_name: String,
    pub modified_at: u64,
}
```

### C-R22. Put `#[must_use]` where ignoring the result is a bug

Mark a method that reads like in-place mutation (`with_*`, `to_*`, builder
setters), a pure function whose result is the only reason to call it, and a
type whose silent drop loses something. Never mark a unit function or one whose
return type is already `must_use`.

Pure here means the function's only effect is its returned value, so a
function that reads a file, the process table, the clock or the environment
is still pure and carries `must_use` when ignoring its result is a bug.

A private pure helper carries `must_use` on the same terms as a public one,
with no visibility exemption. A pure test helper in `tests/` or a
`#[cfg(test)]` module carries `must_use` like any private pure helper, under
the same two exceptions.

Lint: `clippy::return_self_not_must_use`, `double_must_use`, `must_use_unit`.
The rest is Review.

```rust
#[must_use]
pub fn with_extension(&self, extension: &str) -> PathBuf {
```

### C-R23. Explain every `unsafe` with why it is sound

An `unsafe fn` says it in a `# Safety` section, and an `unsafe` block in a
`// SAFETY:` comment directly above it. Keep it short and plain.

Lint: `clippy::undocumented_unsafe_blocks`, `clippy::missing_safety_doc`

```rust
// SAFETY: Path<T> is repr(transparent) over [u8], so the layouts match
unsafe { &*(bytes as *const [u8] as *const Self) }
```

### C-R24. Concentrate `unsafe` in one core and deny it elsewhere

The workspace lints deny `unsafe_code`. The core lifts it with a local
`#[expect]` only when the root `Cargo.toml` lists the crate's path under
`[workspace.metadata.style] allow-unsafe`, and only the owner adds an entry.

Lint: rustc `unsafe_code` at `deny`, `lint.luau` unsafe for an `allow` or
`expect` of `unsafe_code` in an unlisted crate,
`clippy::multiple_unsafe_ops_per_block`

```toml
[workspace.metadata.style]
allow-unsafe = ["foo-path"]
```

```rust
#[expect(unsafe_code, reason = "Path<T> is a transparent cast over [u8]")]
pub fn new<S: AsRef<[u8]> + ?Sized>(s: &S) -> &Self {
```

### C-R25. Keep the async runtime in binaries

Pure-logic crates carry no runtime. A binary takes `tokio` with the features it
needs.

Review

```toml
# Binary crate
[dependencies]
tokio = { version = "1", features = ["full"] }
```

### C-R26. Write async trait methods as native `async fn`

Never use the `async-trait` crate.

Lint: `lint.luau` manifests, for a direct `async-trait` dependency

```rust
pub trait Transport {
    async fn send(&mut self, frame: Frame) -> io::Result<()>;
}
```

### C-R27. Cross a value type as a table with Luau methods, and a handle as `UserData`

The rules from C-R27 to C-R34 apply when `mlua` is in the manifest. The
measurements behind them are in the `coding` skill's `references/rust-mlua.md`.

A value type crosses as a plain table whose methods are written in Luau and
shipped with the embedded stdlib, never as Rust closures on a table. A handle to
Rust-owned state crosses as `UserData`, never as a copy.

The Rust call boundary is the cost: Luau methods run `v:add(w)` in 207 ns
against about 750 ns for Rust methods or `UserData`. A per-frame copy of state
is the slowest option and the only one that can drift.

Review

```lua
-- Shipped with the embedded stdlib
function Vec2:add(other)
    return Vec2.new(self.x + other.x, self.y + other.y)
end
```

### C-R28. Convert a value type with manual `IntoLua` and `FromLua`

`IntoLua` mirrors the value into a plain table plus metatable methods, and
`FromLua` parses leniently with missing fields defaulted.

The orphan rule bars either impl on a type foreign to the crate. It crosses
through a local newtype such as `Luau<T>`, with `IntoLua` on the borrowed form
(`Luau<&T>`) and `FromLua` on the owned form (`Luau<T>`), never through free
`to_lua` and `from_lua` functions.

Review

```rust
impl IntoLua for PdfObjectCircle {
    fn into_lua(self, lua: &Lua) -> LuaResult<LuaValue> {
        let table = lua.create_table_ext(Some("pdf.object.circle"))?;
        table.raw_set("radius", self.radius)?;
        table.into_lua(lua)
    }
}
```

```rust
// Good
pub struct Luau<T>(pub T);

impl IntoLua for Luau<&Url> {
    fn into_lua(self, lua: &Lua) -> LuaResult<LuaValue> {
        self.0.as_str().into_lua(lua)
    }
}

impl FromLua for Luau<Url> {
    fn from_lua(value: LuaValue, lua: &Lua) -> LuaResult<Self> {
        let text = String::from_lua(value, lua)?;
        Url::parse(&text).map(Luau).map_err(LuaError::external)
    }
}

// Bad
fn url_to_lua(lua: &Lua, url: &Url) -> LuaResult<LuaValue> { ... }
fn url_from_lua(value: LuaValue) -> LuaResult<Url> { ... }
```

### C-R29. Put repeated boundary glue in extension traits

Pairing a table with its metatable, marking it read-only and naming the bad key
in an error each live in one helper.

Review

```rust
pub trait LuaExt {
    fn create_table_ext(&self, metatable: Option<&str>) -> LuaResult<LuaTable>;
}
```

### C-R30. Cross Rust state as app data or `Weak` handles

Give Lua read-only mirrors of the state, never the state itself.

Review

```rust
let fonts = lua.app_data_ref::<RuntimeFonts>().expect("fonts registered at startup");
```

### C-R31. Name the Lua-side type in a conversion error

Report the dotted Lua name, not the Rust type.

Review

```rust
// Good
let error = LuaError::FromLuaConversionError {
    from: value.type_name(),
    to: "pdf.object.circle".into(),
    message: None,
};

// Bad
let error = LuaError::FromLuaConversionError {
    from: value.type_name(),
    to: "PdfObjectCircle".into(),
    message: None,
};
```

### C-R32. Return `mlua::Result` only at the Luau boundary

Return it from a native function and the runtime glue that registers it, and
give every helper below it the crate's own error type with
`From<Error> for mlua::Error`. This is the one exception to C-R1. An expected
failure still reaches Luau as `nil, reason`, and only misuse raises.

Review

```rust
// Good
fn parse_color(text: &str) -> Result<Color, ColorError> { ... }

fn lua_parse_color(_lua: &Lua, text: String) -> mlua::Result<(Option<Color>, Option<String>)> {
    match parse_color(&text) {
        Ok(color) => Ok((Some(color), None)),
        Err(error) => Ok((None, Some(error.to_string()))),
    }
}

// Bad
fn parse_color(text: &str) -> mlua::Result<Color> { ... }
```

### C-R33. Expose one global entry table

Name the global in `constants.rs`, and layer the Lua stdlib over it from
`include_bytes!` assets before the user script runs.

Review

```rust
lua.globals().set(GLOBAL_NAME, pdf_table)?;
lua.load(STDLIB_SOURCE).exec()?;
lua.sandbox(true)?;
```

### C-R34. Keep userdata out of table keys in a deterministic program

Luau hashes a userdata key by address, so `pairs` order over userdata keys
differs between processes.

Review

```lua
-- Good
local by_id = {}
by_id[entry:id()] = entry

-- Bad
local by_entry = {}
by_entry[entry] = true
```

### C-R35. Lay out a workspace as a root binary plus library members

Name the members for their purpose, and inherit package, dependency and lint
settings from the workspace.

Review

```toml
[workspace]
members = ["foo-core", "foo-net"]

[lints]
workspace = true
```

### C-R36. Exact-pin internal dependencies

A caret range lets the members drift apart.

Lint: `lint.luau` manifests

```toml
# Good
foo-core = { version = "=0.20.0", path = "foo-core" }

# Bad
foo-core = { version = "0.20.0", path = "foo-core" }
```

### C-R37. Ship release builds small or fast by crate shape

Use `lto = true`, `codegen-units = 1` and `strip = true`, with `opt-level = "z"`
for a CLI and `opt-level = 3` for anything with a frame or request loop.

Review

```toml
[profile.release]
lto = true
codegen-units = 1
strip = true
opt-level = "z"
```

### C-R38. Trim unused features with `default-features = false`

Set `default-features = false` where the defaults go unused.

Review

```toml
[dependencies]
derive_more = { version = "1", default-features = false, features = ["display", "error", "from"] }
```

### C-R39. Point at a fork through `[patch.crates-io]`

Fork a blocked upstream and patch it in, so the rest of the manifest keeps the
registry name.

Review

```toml
[patch.crates-io]
printpdf = { git = "https://github.com/example/printpdf.git", branch = "fix-fonts" }
```

### C-R40. Put `std` behind a default feature in a library that can be `no_std`

A library that needs `std` declares no such feature.

Review

```toml
[features]
default = ["std"]
std = []
```

### C-R41. Let an application's features select backends

Forward each feature to its member crate, and enable an optional dependency as
`dep:name`.

Review

```toml
[features]
default = ["ssh"]
ssh = ["dep:foo-ssh", "foo-core/ssh"]
```

### C-R42. Declare `rust-version` on a published crate only

Test it in CI. An unpublished application pins `rust-toolchain.toml` instead.

Lint: `lint.luau` manifests

```toml
[package]
name = "foo-path"
rust-version = "1.85.0"
```

### C-R43. Use the latest stable edition for a new crate

The rule is relative on purpose, so it does not go stale at the next edition.

Lint: `lint.luau` manifests

```toml
[package]
edition = "2024"
```

### C-R44. Deny warnings everywhere and pin the compiler

The toolchain pin keeps a new compiler's new warning from breaking a build
nobody opted into.

Lint: rustc `warnings = "deny"`, clippy `-D warnings`

```toml
# rust-toolchain.toml
[toolchain]
channel = "1.90.0"
```

### C-R45. Run clippy on Linux and Windows

Run it on both `ubuntu-latest` and `windows-latest`. Linux clippy never sees
`#[cfg(windows)]` code.

Review

```yaml
strategy:
  matrix:
    os: [ubuntu-latest, windows-latest]
```

## This project

Rules that apply only to this project go here. Number them P1, P2, and so on, in one sequence across docs/STYLE.md, docs/CODING.md and docs/TESTING.md. The numbers above only grow, so a project rule never shares a number with a guide rule.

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

### P9. Add context to every `?` in main.rs, the CLI paths and src/db

Put context on every `?` in `main.rs` and the CLI paths, which take `anyhow`,
and in `src/db`, which takes the `DbContext` extension instead and never
`anyhow`. This is stricter than C-R3, which allows a bare `?` where the error
already reads well. Library code outside the db module keeps its own error
type and is exempt.

Lint: ast-grep `db-context` (src/db), Review (main.rs and the CLI paths)

```rust
// Good
let board = client.board(&id).context("Failed to load the board")?;
let row = self.read_row(&id).context("Failed to read the row")?;

// Bad
let row = self.read_row(&id)?;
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

### P25. Refuse with a marker error and find it through the chain

A db refusal that has a status of its own is a marker type that implements
`Error`, such as `BoardDenied` or `QuotaExceeded`. `AppError::from` looks for
each marker anywhere in the source chain, so a `.context("Failed to X")` on the
result wraps the error without hiding the marker, and the reply keeps the
marker's own message. A new marker type joins the `From` conversion and the
`wrapped_markers_should_map_like_bare_markers` test.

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
