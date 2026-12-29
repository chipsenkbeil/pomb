# dev in this repo

## Using dev

`dev <command>` runs the script `.dev/commands/<command>.luau` or
`.dev/commands/<command>.sh` at the repo root, or a built-in of the same
name. Run `dev` for the curated help and `dev help <command>` for one
command.

`dev help -a` lists every command, hidden ones included, and marks a script
that replaces a built-in with `(override)`. `dev help --topics` lists the
topics and `dev help <topic>` prints one. The project's own topics are the
`.md` files in `.dev/help/`.

`-h` after a command prints its description, usage and flags. `--help` after a
command prints the long form.

Global flags work before the command word on every command, and `-v` and `-q`
also work after it:

- `-v` or `--verbose`: print each command before it runs
- `-vv`: also log every spawn with its folder, exit code and time
- `-vvv`: also trace every native `dev.*` call, and run each `.sh` command
  under `bash -x`
- `-vvvv`: also trace calls between dev's Luau modules
- `-q` or `--quiet`: show errors only
- `--remote`: run the command's job from `.ci/jobs.lua` on ci
- `--local`: run here, whatever `[remote] default` says
- `--detach`: with `--remote`, start the job and return
- `--priority`: with `--remote`, start the job ahead of normal ci jobs
- `--job-timeout DURATION`: with `--remote`, give the ci run a time limit
- `-C DIR`: run as if dev started in `DIR`
- `--agent NAME`: export `DEV_AGENT=NAME` to the command

A command with a ci job runs remote by default. `DEV_REMOTE=0` or `--local`
runs it here, and `--local` with `--remote` is a usage error.

Past the first command word, every other word belongs to the command. A
command gets a flag only when its spec declares it (or, in a `.sh` file, a
`# flag:` header line). Words after the first `--` are plain arguments, unless
the spec sets `passthrough`, and then they reach the command untouched.

## The dev modules

A Lua command loads each module below with `require("@dev/NAME")`. The
doc comments of the module hold every function.

### dev.command

The spec constructor and the helpers a command needs: `usage_error(ctx, msg)`
exits 2, `say(msg)` writes to standard output, `note(msg)` writes to standard
error, `die(msg)` exits 1, `show(ctx, argv)` prints `+ <argv>` at `-v`, and
`need(binary, install)` exits 1 when `binary` is not on `PATH`.

```lua
local dev_command = require("@dev/command")

return dev_command({
    summary = "Search the project",
    run = function(_opts, _args, ctx)
        dev_command.need("rg", "Install ripgrep and put it on PATH.")
        dev_command.note("searching " .. ctx.root)
        return 0
    end,
})
```

### dev.fs

File and path helpers: `exists`, `is_dir`, `is_file`, `is_link`, `is_exec`,
`read`, `write`, `mkdir`, `remove`, `list`, `stat`, `realpath`, `readlink`,
`mktemp`, `symlink`, `join`, `dirname` and `basename`. A call that can fail
returns nil and a message.

```lua
local fs = require("@dev/fs")

local path = fs.join(ctx.root, ".dev", "config.toml")
if fs.is_file(path) then
    local text, err = fs.read(path)
    print(text or err)
end
```

### dev.os

Run and capture commands with `run`, `capture`, `capture_input` and
`capture_timed`, and find a program with `which`. `exec`, `getuid`, `isatty`
and `quote` live here too.

```lua
local os = require("@dev/os")

local out, code = os.capture({ "git", "-C", ctx.root, "status", "--short" })
if code == 0 and out ~= "" then
    print(out)
end
```

### dev.ui

Terminal drawing: `context`, colors through `paint` and `mark`, `table`, `bar`,
`confirm` and `spin`. Color is on only when the stream is a terminal,
`NO_COLOR` is empty or unset and `TERM` is not `dumb`.

```lua
local ui = require("@dev/ui")

local view = ui.context()
local rows = { { "lint", "ok" }, { "test", "ok" } }
for _, line in ipairs(ui.table(view, { "job", "state" }, rows)) do
    print(line)
end
```

### dev.text

Display-width text helpers: `width`, `fit`, `words`, `wrap`, `trim` and
`contains`. `wrap` fills lines from a word list and leaves a word wider than
the width on a line of its own.

```lua
local text = require("@dev/text")

local lines = text.wrap(text.words("one two three four"), 10)
for _, line in ipairs(lines) do
    print(text.fit(line, 8))
end
```

### dev.config

Reads `~/.config/dev/config.toml` and then `<root>/.dev/config.toml` over it.
`get(root, "a.b")` reads a dotted key, `prefer_user(root, "a.b")` lets the
user file win, and `user("a.b")` reads the user file alone.

```lua
local config = require("@dev/config")

local mode = config.get(ctx.root, "remote.default")
print(mode or "unset")
```

### dev.project

`root()` finds the project root, `detect_type(root)` names the project's
language from the files in its root, and `share` is dev's own share directory.

```lua
local project = require("@dev/project")

local root = project.root()
print(root, project.detect_type(root) or "no type")
```

### dev.vcs

Picks the project's backend and lists what it holds. `backend(root)` returns
the jj or git backend, and `remotes(root, backend)` and
`branches(root, backend)` list names.

```lua
local vcs = require("@dev/vcs")
local dev_command = require("@dev/command")

local backend, err = vcs.backend(ctx.root)
if not backend then
    return dev_command.die(err)
end
for _, name in ipairs(vcs.branches(ctx.root, backend)) do
    print(name)
end
```

## Adding a command, a subcommand or a flag in Lua

### A command

`.dev/commands/NAME.luau` is a command. A `.luau` file needs no exec bit and
wins over a `.sh` file of the same name. The file returns the table that
`require("@dev/command")` validates, called a spec, and its `run(opts, args,
ctx)` gets the parsed flags, the parsed arguments and the context.

- `ctx.name`: the command as typed
- `ctx.words`: the command words
- `ctx.root`: the project root, an absolute path
- `ctx.argv`: the unparsed words after the command words
- `ctx.passthrough`: the words after a `--`, when the spec sets `passthrough`
- `ctx.vars`: the `KEY=value` arguments whose key starts with an uppercase
  letter, by key, and empty when the spec sets `positional`
- `ctx.verbose`: 0 to 4

`run` returns the exit code as an integer, and nothing means 0. A Lua error
ends the run with `dev <name>: <message>` and exit 1. `summary` is the line
`dev help` shows. This command runs as `dev greet NAME=you`.

```lua
local dev_command = require("@dev/command")

return dev_command({
    summary = "Print a greeting",
    run = function(_opts, _args, ctx)
        dev_command.say("hello " .. (ctx.vars.NAME or "world"))
        return 0
    end,
})
```

### A subcommand

`.dev/commands/CMD/SUB.luau` runs as `dev CMD SUB`. A directory of scripts
is a command with subcommands, and the first line of
`.dev/commands/CMD/DESCRIPTION` describes it.

Such a command with no subcommand, or an unknown one, exits 2 and lists the
subcommands. Saved as `.dev/commands/cache/show.luau`, this subcommand runs as
`dev cache show` and prints `cache show`.

```lua
local dev_command = require("@dev/command")

return dev_command({
    summary = "Print the command's state",
    run = function(_opts, _args, ctx)
        dev_command.say(ctx.name)
        return 0
    end,
})
```

### A flag

A command gets a flag only when its spec declares it in `flags`. Each flag has
a `name`, a `kind` of `string`, `number` or `boolean`, and optional `short`,
`default`, `choices`, `repeatable`, `required`, `hidden` and `help` fields. Any
other word that starts with `-` stops dev with exit 2, and `-h` and `--help`
stay reserved, so a spec cannot declare them. `opts` holds each flag by name
with `-` as `_`. A `.sh` or `.ps1` command declares each flag on a `# flag:`
header line under the shebang, as in
`# flag: loud kind=boolean -- Shout the greeting`. The old `# flags:` and
`# local` lines fail at load, and `dev help commands` has the header grammar.

```lua
local dev_command = require("@dev/command")

return dev_command({
    summary = "Print a greeting",
    flags = {
        { name = "loud", kind = "boolean", help = "Shout the greeting" },
    },
    run = function(opts, _args, _ctx)
        dev_command.say(opts.loud and "HELLO" or "hello")
        return 0
    end,
})
```

### Group and hidden fields

`group` sets the heading `dev help` lists the command under, and a command with
none lands in a group named after the project directory. `hidden = true` keeps
the command out of `dev help` and `dev help -a` still lists it. Scripts in
`helpers/` never appear in any listing.

```lua
local dev_command = require("@dev/command")

return dev_command({
    summary = "Print the checks this repo runs",
    group = "Check your work",
    hidden = true,
    run = function(_opts, _args, _ctx)
        dev_command.say("lint")
        return 0
    end,
})
```

### Your own modules

The `lib` alias of the project's `.luaurc` names `.dev/lib/`, so
`.dev/lib/myproj/checks.luau` loads with `require("@lib/myproj/checks")`. dev
never lists `lib`, `helpers` or `help` as a command.

## Commands in this repo

Pomb has the commands below, listed alphabetically, and the `parity`, `site`
and `tools` commands with their subcommands. The helpers are not listed.
`dev help <command>` prints the authoritative text for one command.

### dev build

Build the release binary with `cargo build --release --locked`. Arguments
after `--` go to cargo.

Example:

```sh
dev --remote build
```

### dev fmt

Format the workspace with `cargo +nightly fmt`, which the unstable options in
`rustfmt.toml` need, then drop the trailing period from each `//` one-liner.
It formats on ci and applies the patch here: dev starts the `fmt` job, which
keeps `fmt.patch`, and applies it to the working tree. `--local` formats on
this machine instead.

Example:

```sh
dev fmt
```

### dev journal

Print the green-box journal for `pomb` or `caddy` between two UTC times, over
one read-only ssh. `--since` must come before `--until`, and a missing,
unordered or non-UTC time exits 2.

Example:

```sh
dev journal --since "2026-11-11 16:30:00" --until "2026-11-11 17:30:00" --unit caddy
```

### dev land

Apply a verified commit onto the remote's main and push it once lint and test
pass on ci.

- `<verified-commit>`: positional, the commit to land
- `--card ID`: required, the card the commit belongs to

The commit must be exactly one commit past its merge-base with the remote's
main and must not change the package version. A commit that adds a file under
`.dev/standalone` needs the `standalone-ok` label on its card. Land takes the
lock `.dev/land.lock` to allow one land at a time to apply, test and push.
Waiting lands are served first come, first served: each joins once with a
ticket file `.dev/land.lock.ticket.N.PID`, N one past the highest present, and
takes the lock only as the oldest live ticket, so it waits behind an earlier
land even while the lock is free. A ticket whose pid is gone is removed. Land
drops its ticket with the lock after the push, on a refusal and on a TERM, and
keeps it when main moved or a release took its lock during the gates. It waits
for the lock and for `.dev/release.lock` to clear, polled every
`POMB_LAND_WAIT_INTERVAL` (default 30), and says whom it waits for and how many
lands are ahead of it. The bound `POMB_LAND_WAIT_BOUND` (default 21600) counts
seconds without a change in the holder, its gate or that number for the land
lock, and seconds of waiting for the release lock. Land refuses
attribution trailers. It skips the ci runs when the card's latest `dev-check`
note passed `dev --remote lint` and `dev --remote test` on the same patch.
Otherwise it runs `dev --remote lint` and then `dev --remote test`, and a run
refused while the ci hub is draining repeats every `POMB_DRAIN_INTERVAL`
seconds (default 60) up to `POMB_DRAIN_BOUND` (default 3600). Right before the
push it also holds while `ci fleet drain --json` says the hub is draining, on
the same interval and bound, and refuses with no push when the drain outlasts
the bound.

A push refused after main moved is applied again on the new main, 3
attempts in all, and never forced. On success the card moves to Release and
its worktree and branch are removed, and so is its `dev ws` workspace
unless that holds unsaved changes.

Example:

```sh
dev land 3f9c2ab --card 59d276ed
```

### dev lint

Run the Rust lint set. Cargo fmt, clippy, ast-grep, cargo-sort and cargo-deny
run first, then the manifest and source checks and the project checks. Every
failed check is named at the end, and the exit code is non-zero when any
failed. It takes no flags of its own.

Example:

```sh
dev --remote lint
```

### dev load

Measure Pomb request latency under parallel agent clients on a seeded corpus.
It measures only and fixes nothing.

- `--base-url URL`: the loopback address the measured server listens on
  (default `http://127.0.0.1:3431`), refused when the host is not loopback
- `--binary PATH`: the release pomb to start (default `target/release/pomb`)
- `--clients N`: how many clients run at once (default 40)
- `--ops N`: how many steps each client runs (default 300)
- `--exporters N`: how many clients read export-data at once in the export
  scenario (default 4)
- `--exports N`: how many export-data reads each exporter sends (default 10)
- `--notes N`: how many notes the writing client posts in each export run
  (default 300)

It starts the binary with no sign-in, seeds 6 boards, 1500 cards in one Done
column and one card with a 44 KB note thread, and runs the clients over show,
note, ls and move with the dev board client limits (30 seconds per request, 10
to connect). A request over 30 seconds counts as a timeout. It prints p50, p99
and max seconds per route, the slowest route, and whether any route's p99
passes 15 seconds.

Then the export scenario posts the notes from one client twice, alone and while
the exporters read the export-data of the Done board. It prints note p50 and
p99 for both runs, the time and bytes per export call, and whether the notes
stalled behind the reads.

Example:

```sh
dev --remote load
```

### dev lock

Resolve `Cargo.lock` for one dependency on ci, with no cargo run on this
machine.

- `PKG`: positional, the package to update
- `--precise VER`: pin the package to `VER`

A ci job runs `cargo update -p PKG` on a copy of the working copy and builds
and tests nothing. The job's `Cargo.lock` is fetched with `ci cp` and written
over this tree's `Cargo.lock`, and nothing else changes.

Example:

```sh
dev lock serde --precise 1.0.200
```

### dev nixbuild

Build the tree with the real derivation recipe in `.dev/nix/pomb.nix`, which
uses the nixpkgs rev that homelab's `flake.lock` pins, and run its check phase.
It refuses a host with no `nix`, builds with the Nix sandbox on, and returns
the exit code of `nix build`. Its ci pipeline, `.ci/nixbuild.lua`, has no
trigger, so it runs only when you name it with `dev --remote nixbuild`. Nothing
keeps the rev in step between releases, so `dev release` refuses when the rev
differs from homelab's pin.

Example:

```sh
dev --remote nixbuild
```

### dev wasm

Build the `web/card-menu` crate to wasm on ci under the pinned toolchain in
`.dev/nix/wasm.nix`, and write `static/wasm/card_menu.js`,
`static/wasm/card_menu_bg.wasm` and the stamp `static/wasm/card_menu.stamp`.

- `--check`: write nothing, and exit 1 naming each committed file that differs
  from the build

The ci job `wasm` in `.ci/wasm.lua` runs the hidden command `dev wasmbuild`
on a copy of the working copy, and the files are fetched with `ci cp`. The
stamp holds the sha256 of every crate file, its `Cargo.lock`, the recipe and the
two built files, and `dev lint` fails when one of them changed since it was
written or when the `wasm-bindgen` version in the crate's `Cargo.lock` differs
from the `wasm-bindgen-cli` attribute in `.dev/nix/wasm.nix`.

Example:

```sh
dev wasm --check
```

### dev nixcheck

Emulate the Nix build: run the test archive in user, mount and network
namespaces with only the tools the Nix derivation provides on `PATH`, so a
missing tool fails before release. The archive is built with `POMB_BUILD_SHA`
set to the commit under test, as the derivation does, or to a placeholder
where the tree has no history, as on ci. Linux only. Arguments
after `--` go to nextest. `dev nixbuild` is the real build.

Example:

```sh
dev --remote nixcheck
```

### dev parity

Check Pomb against the KanbanFlow Golden Master. The scripts run here and
drive Playwright through node, so run them where it is installed (set
`PW_NODE_MODULES` to a directory holding playwright 1.63).

- `dev parity startserver BINARY PORT WORKDIR`: start a Pomb binary with
  `--auth none` under a frozen server clock, seed the three parity boards and
  write `WORKDIR/state.json` (needs libfaketime, and `PARITY_SEED_TIME`,
  `PARITY_SERVE_TIME`, `PARITY_TZ` and `FAKETIME_LIB` tune it)
- `dev parity run --state FILE [--manifest FILE] [--out FILE] [--only ID,ID]
  [--debug-dir DIR]`: replay the parity manifest and compare it with the
  goldens
- `dev parity fetchgoldens --out DIR [--manifest FILE]`: put the styles file of
  each golden under DIR, from the card attachment when the entry names a
  `card` and from the goldens folder otherwise, and print `source path` per
  golden
- `dev parity regress --candidate FILE --baseline FILE --out DIR [--manifest
  FILE] [--only ID,ID] [--max-diff N] [--fuzz PCT%]`: diff the screenshots of
  two running builds entry by entry (`--max-diff`: differing pixels allowed,
  default 0, and `--fuzz`: per-channel tolerance, default 1%)
- `dev parity suggest --state FILE --entry ID [--manifest FILE]`: print the
  Pomb element that overlaps each golden element of a manifest entry
- `dev parity finder --candidate FILE`: check the task finder of a candidate
  server against its state file
- `dev parity cardmenu --candidate FILE`: check every action and case of the
  card right-click menu of a candidate server against its state file
- `dev parity chartexport --candidate FILE`: export the Throughput report of a
  candidate server as a PDF and check the file, its decoded JPEG and three
  control exports against its state file
- `dev parity overflow STATE_FILE WIDTH`: check that the candidate pages do
  not scroll sideways at a phone width
- `dev parity seedepic BASE_URL COOKIE_JAR`: seed the "Pomb Epic Test" board
- `dev parity seedpanel BASE_URL COOKIE_JAR`: seed the "Pomb Panel Test"
  board
- `dev parity seedquestion BASE_URL COOKIE_JAR`: seed the "Pomb Question
  Test" board
- `dev parity seedvisualtest BASE_URL COOKIE_JAR`: seed the "Pomb Visual
  Test" board

Each seed subcommand prints the new board id as the last line of standard
output.

Example:

```sh
dev parity startserver target/release/pomb 8099 /tmp/parity-a
dev parity run --state /tmp/parity-a/state.json --out report.json
```

### dev regress

Diff this tree's screenshots against a baseline revision on a ci browser
runner.

- `[REV]`: positional, the baseline revision (default: the merge-base of
  `HEAD` and main on the remote of record)

The baseline sha prints to stderr before the run, and a `shipped:` line then
names the tree the run vouches for and the commit of the staged copy, or says the
run vouches for no tree. The shipped line and the baseline line go to
`.ci-shipped` in the staged copy, and the first step of the job prints that file,
so `ci logs RUN` shows them after the agent rev line. The working tree is never
written. The report, diff images included, is kept as a ci artifact, and the
run id and the `ci cp` command that fetches it print at the end.

Example:

```sh
dev regress
```

### dev release

Cut a release from the remote's main as it stands and print the homelab
request.

- `--batch N`: the batch number, required unless `--hash-only` is given
- `--summary TEXT`: the release commit summary, required with `--batch`
- `--env KEY=VALUE`: list a `pomb.service` environment change in the request
  (repeatable)
- `--dry-run`: do everything except the push, the tags and the hash
- `--hash-only SHA`: print the request block for an already pushed full
  40-character sha

Release refuses unless main has a commit since its last `v*` tag. It then
reads the nixpkgs rev in `.dev/nix/pomb.nix` at main and the rev that the root
nixpkgs input of homelab's `flake.lock` locks on Gerrit, and refuses when they
differ or when either cannot be read, naming both revs and the file to bump.
That check comes before the release worktree is made, so a refusal leaves
nothing behind, and `--dry-run` runs it too. It bumps the version in
`.dev/worktrees/release-N` and commits `Release batch-N: SUMMARY` with only
`Cargo.toml` and `Cargo.lock`. It takes the lock
`.dev/release.lock` (which `dev land` waits on) and runs `dev --remote lint`,
`dev --remote test`, `dev --remote nixcheck` and `dev --remote build` at the
same time on ci, and pushes main only when all four pass and main has not
moved. It then tags `batch-N` and `vVERSION` and prints the nix hash and the
request block. A `--dry-run` leaves the release worktree behind, and
`dev verify --cleanup` removes it.

A `TERM`, `INT` or `HUP` that ends the release while the four gates run (a
`timeout` that fires sends one) stops, in this order, the gate processes
(`TERM`, then `KILL` for a gate still alive 10 seconds later), each gate's
unfinished ci run (queued, waiting, launching or running, stopped as that
gate's agent `pomb/release/N/GATE`, so a run of another agent stays), and then
removes the gate worktrees and drops the lock. The release exits with 128 plus
the signal and names on stderr the release worktree and the logs folder, which
it keeps. A signal at any other time only drops the lock, and a `KILL` does
nothing.

Example:

```sh
dev release --batch 12 --summary "Add card filters" --env POMB_FOO=1
dev release --hash-only 3f9c2ab4d5e6f708192a3b4c5d6e7f8091a2b3c4
```

### dev site

Host the public Pomb sites. Each subcommand runs here and takes a channel,
`stable` or `nightly`, where it needs one.

- `dev site deploy <stable|nightly> [<tag>]`: run the box's pull agent now
- `dev site verify [<stable|nightly> [<expected>]] [--wait]`: check a channel
  after an update (`<expected>`: the release tag or commit sha to expect,
  `--wait`: poll for up to 1200 seconds)
- `dev site status`: show service states, current releases, last update
  results and disk use
- `dev site provision`: provision and harden the box over SSH (idempotent)
- `dev site launch <stable|nightly>`: enable and start a channel's service
  and update timer
- `dev site restage nightly [--bad]`: make the next update real (`--bad`:
  stage a binary that exits 1)
- `dev site setupcode`: print the setup code each channel logged at its
  first start
- `dev site firewall`: drop new connections to port 22 except from the box
  itself, so only the tunnel reaches sshd (idempotent)
- `dev site decoys` (hidden, listed by `dev help -a`): remove the files a
  verifier planted in the nightly backups directory

Example:

```sh
dev site verify nightly --wait
```

### dev test

Run the test suite. Arguments after `--` go to nextest, and doctests run only
when there are none. Without arguments each `tests/js` script then runs with
node against `static/app.js`, and every `.dev/tests/*_test.luau` runs last.

Example:

```sh
dev --remote test
dev test -- -j 1 module
```

### dev tools seedgoldenmaster

Reproduce the KanbanFlow Golden Master board on a Pomb instance.

- `--as-of YYYY-MM-DD`: shift every fixture date by the whole days between
  2026-09-30 and this day (default: today)
- `BASE_URL`: positional, the server, never production
- `COOKIE_JAR`: positional, a curl cookie jar (may be empty against a server
  without sign-in)
- `[FIXTURE_JSON]`: positional (default: `.dev/golden-master-board.json`)

It creates a new board, leaves existing boards alone and prints the board id
as the last line of standard output.

Example:

```sh
dev tools seedgoldenmaster --as-of 2026-09-30 http://127.0.0.1:8099 jar.txt
```

### dev verify

Check a release on green-box and clean up its worktrees.

- `SHA`: positional, the release sha
- `--backup FILE`: a file name or a path under `/var/lib/pomb-backups/`, also
  checks that the named database copy exists on the host
- `--cleanup WORKTREE...`: remove the named `.dev/worktrees/*` or `dev ws`
  workspace (a name or a path) and delete their branches when fully merged
  into main
- `--delete-branch BRANCH`: also delete the named branch when unmerged
  (repeatable)

The read-only checks run over ssh and print PASS or FAIL each: `build_sha`
equals the release sha, prod `app.js` equals the release tree's, a
cross-site POST gets 403, the journal shows the schema and listening lines,
the AI start check holds, the leak check holds, public `/login` answers,
`servers[0].url` in OpenAPI is the public URL, and a bad Bearer token gets
`token_invalid`. Any FAIL exits non-zero and nothing else happens.

The AI start check reads whether `pomb.service` sets a non-blank
`POMB_AI_URL`. With one set, the journal since the last start must hold the
line `pomb: AI calls go to HOST with model MODEL`, which verify prints. With
none, a blank value included, it must hold no such line. The leak check fails
when a journal line since the last start holds a prompt tag (`<instructions>`,
`<card prompt_version=` or `<part kind=`) or a reply key (`"brief"`, `"reply"`
or `"actions"` followed by a colon, raw or with escaped quotes). It prints how
many lines matched and never a line.

Example:

```sh
dev verify 3f9c2ab --backup pomb-2026-11-11.redb
dev verify 3f9c2ab --cleanup .dev/worktrees/release-12
```
