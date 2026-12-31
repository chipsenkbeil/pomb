# AGENTS.md — Pomb

## What this is

Pomb: a self-hosted kanban board with pomodoro timer and time tracking.
Single Rust binary (axum + Askama + SortableJS), pure-Rust `redb`
storage with an additive schema guarded by `SCHEMA_VERSION`, no SQL, no
Docker required.

## Work board

The Pomb board "pomb" (`dev board`) is the single list of work, and each card holds its done-when
outcomes. Release pipeline: build in a worktree, the orchestrator inspects the
diff, a different worker verifies blind, `dev land` merges it into main and
moves the card to Release, then `dev release`, the homelab switch,
`dev verify`, and the Release cards move to Done. Contracts: `.dev/BUILD_CONTRACT.md`
(L0-L4 gates) and `.dev/VERIFIER_SPEC.md` (adversarial evidence protocol,
with the scratchpad mutant runs and the ci mutant runs for Rust tests in its
section 8). The fixture is `.dev/golden-master-board.json`.

## Build & check

Run everything through `dev`, which runs the commands in `.dev/commands/`. Those
commands are the sanctioned entry point: do not call `cargo fmt`, `cargo clippy`
or `cargo test` directly. `dev sync` owns `.dev/commands/lint.luau`, `fmt.luau` and
`test.luau`, so do not edit them. Pomb's own checks live in `.dev/project/lint.luau` and
`.dev/project/test.luau`, which each command runs after its template steps and `dev sync` never
touches.

| Command | Runs |
|---|---|
| `dev lint` | nightly `cargo fmt --check`, clippy with `-D warnings` (and a release pass when the source mentions `debug_assertions`), `ast-grep scan` and `ast-grep test`, `cargo sort --check`, `cargo deny check -W unmaintained`, the manifests check, the source checks (derive order, module docs, cfg imports, comment periods and runs, getters, doc headings, comment spacing, unsafe), then the project checks from `.dev/project/lint.luau`: `node --check` on `static/app.js`, `static/passkey.js`, `static/pages.js` and `static/docs.js`, no inline scripts, no C build tools in the dependency tree, comment width (no full-line Rust comment past 100 characters unless its text is one word), dev require names (an `@dev` require binds by the last segment of its path, with `dev_os` also passing for `@dev/os`), `shellcheck` and `shfmt` on `.dev/standalone` scripts, and private details |
| `dev test` | `cargo nextest run --all-features` (it takes any arguments), then `cargo test --doc --all-features` (no arguments runs every doctest, filter words that name no existing path run only the doctests that match them, and only flags or only paths skip them), then, from `.dev/project/test.luau`, each `tests/js/*.js` with `node` against `static/app.js` and the Luau suites (a run with filter words runs only the suites those words name, and a run with only flags skips them) |
| `dev fmt` | formats here, never on ci (the dated nightly `cargo fmt` that `.dev/rust-nightly` names, with `rustfmt.toml`, and `stylua` on the Lua under `.dev` and `.ci`) |
| `dev build` | `cargo build --release` |
| `dev land <commit> --card ID` | refuses a commit that is not exactly one commit past main on the remote of record, which mirrors to GitHub, or that changes the version, applies it onto main, refuses attribution, skips lint and test only when the card's passing check ran on a commit whose parent is that main and whose tree id equals the applied commit's, and otherwise runs `dev --remote lint` then `dev --remote test` on the applied commit on ci inside the land lock, each with `--priority` and a 1200 second job timeout, so a main that moved since the check is tested and a failed, timed-out or unreachable gate refuses with nothing pushed and the lock dropped, pushes without forcing (applying it again on the new main when main moved, 3 attempts in all), notes the sha on the card, moves the card to Release, then removes the card's worktree and branch (and in jj its workspace and bookmark), and the card's `dev ws` workspace unless it holds unsaved changes |
| `dev release --batch N --summary "..."` | refuses unless main on the remote of record has a commit since its last `v*` tag, refuses when the nixpkgs rev in `.dev/nix/pomb.nix` differs from the one homelab's `flake.lock` pins on Gerrit or either cannot be read (before it makes anything, `--dry-run` included), bumps the version in `.dev/worktrees/release-N` and commits `Release batch-N: ...` with only `Cargo.toml` and `Cargo.lock`, runs `dev --remote lint`, `dev --remote test`, `dev --remote nixcheck` and `dev --remote build` one at a time on ci, checks for attribution, refuses when main moved, pushes main, tags `batch-N` and `vX.Y.Z`, then prints the sha, nix hash and condition for the homelab request (`--hash-only <sha>` reprints the block for a pushed sha, `--env KEY=VALUE` lists service env changes, `--dry-run` skips the push, the tags and the hash) |
| `dev nixcheck` | builds a nextest archive, then runs the tests in a user, mount and network namespace with no `/usr/bin/env` and only the tools the Nix derivation provides on PATH, so a missing tool fails before release, with `POMB_BUILD_SHA` set to the commit under test as in the derivation (a placeholder where the tree has no history, as on ci). Linux only |
| `dev regress [REV]` | diffs this tree's screenshots against REV (default main on the remote of record) with the ci `regress` job on a browser runner and keeps the report as an artifact and prints the run id and the `ci cp` command that fetches it. The baseline side runs first as the reusable ci job `regress-baseline`, keyed on a staged tree (REV plus the candidate's `.ci/jobs.lua`, `.dev/parity`, `.dev/lib`, `.dev/golden-master-board.json`, `rust-toolchain.toml` and the dev build, shots and seedgoldenmaster commands, listed in `.dev/lib/pomb/regress_baseline.luau`), the image and the dev digest, so a change to `src`, `static`, templates or Cargo files never changes the key and a change to a listed path does. The first run after a main landing is a miss that costs the baseline build and replay, a run on the same key is a hit that costs no machine time, a run is kept 30 days and then swept, and `--only` is never a hit. The command stops with the run id when the baseline job fails or its shots cannot be pulled. Two questions start no ci run and work in a git and a jj checkout: `dev regress --touches` exits 0 when the change since main touches no path the regress job reads, and `dev regress --carries COMMIT` exits 0 when a regress row checked on COMMIT holds for this commit, which needs the same git patch-id and main moved only in paths the job does not read. The job reads every path except the ones listed with a reason in `.dev/lib/pomb/regress_paths.luau`. Rule 1: a card whose `--touches` answers 0 lists no `dev regress` row. Rule 2: a regress row carries across a rebase only when `--carries` answers 0, so a rebase that moves `Cargo.toml`, such as a version bump, reruns it |
| `dev load` | starts the release binary on loopback with no sign-in, seeds 6 boards, 1500 cards in one Done column and one 44 KB note thread, runs 40 parallel agent-shaped clients over show, note, ls and move, and prints p50, p99 and max seconds per route (a request over 30 s counts as a timeout, a non-loopback `--base-url` is refused), then posts notes from one client alone and while 4 clients read the Done board's export-data, and prints note p50 and p99 for both with the time and bytes per export call, measures only and runs on ci as `dev --remote load` |
| `dev verify <sha> --backup <file>` | read-only post-switch checks on green-box (build_sha, app.js, cross-site 403, journal, `/login`, OpenAPI server URL, `token_invalid`; `--cleanup <worktree>...` removes worktrees, `dev ws` workspaces and merged branches, `--delete-branch <branch>` also deletes an unmerged one) |

`dev lint` and `dev test` exit 0 before a change is done. Rust style follows
`docs/STYLE.md`, code conventions follow `docs/CODING.md` and tests follow `docs/TESTING.md`.
These three are Pomb's ratified convention docs, so they override the global style, coding and
testing skills where they conflict. `.cargo/config.toml` sets `TZ=UTC` for the test run.

Release embeds `static/` via rust-embed; debug serves it from disk.

## Architecture notes

`docs/ARCHITECTURE.md` maps the modules. Agents update it with the change that adds, moves or removes a module, without asking.

## Rules

- **Pure Rust only.** No SQLite, no SQL, no C dependencies. The schema is
  additive and guarded by `SCHEMA_VERSION` in `src/db.rs`: bump it whenever
  a stored struct or table gains a field or table, so older binaries refuse
  the newer file. The `stored_schema_should_match_fingerprint` test hashes stored
  field names and types plus table names and key/value types, and fails
  until you bump it and append the fingerprint it prints. Add any new
  stored type to that test's type list, or its changes go unchecked.
- **Columns and swimlanes are runtime-customizable.** Never bolt behavior
  to seeded column/swimlane names — resolve the Done column (etc.) from
  runtime configuration.
- Auth: no passwords. `--auth none` (default) treats every browser request
  as the owner's and only starts on a loopback `--host`; `--auth passkey`
  needs `POMB_PUBLIC_URL` and signs the owner in with a passkey, which sets
  the browser session cookie. `Authorization: Bearer pomb_...` API tokens
  work in both modes (see `/skill.md` and `/docs/api.md`). `--mode multi` serves the admin plus
  invited or approved members, needs `--auth passkey`, and puts its routes (invites,
  registration, recovery, account deletion, the admin page and `/pending`) behind multi mode, so
  single mode answers them 404. A pending account reaches only `/pending` and sign-out.
  Token and passkey management endpoints require the browser. A token never mints a token, with
  one exception (the owner approved it on 28 October and the two-level rules on 3 November): a
  token holding `tokens.issue` (the lead preset, the admin preset and the lead role include it)
  creates child tokens through
  `POST /api/v1/auth/tokens/children`, and revoking the issuer revokes them. A child holds a
  subset of its issuer's permissions and boards. A root token is one made in the browser, by
  device approval or by an opted-in token (below). A child request that sets `preset` or `permissions` may give `tokens.issue`
  only when its issuer is a root token. A child created with `role_id` gets the role's
  permissions that its issuer also holds, and never `tokens.issue`. A child of a child never
  holds `tokens.issue`, so a child tree under one root stops at two levels. An issuer's `child_lifetime_hours`
  is 1 to 8, default 1, set when the owner creates it in the browser, and no edit changes it. A
  child's `expires_in_hours`
  defaults to 1 and may not exceed the issuer's `child_lifetime_hours` (the API answers 400
  above it), and a child never expires after its issuer. Child tokens do not count toward an
  account's 50 tokens and have no count limit. An issuer gets 429 `rate_limited` after a burst
  of 20 child creations, then one more every 2 seconds. A token holding `tokens.issue` also
  lists and revokes its own children over Bearer, and no other token's children. Any token, with no permission, revokes
  itself and every token it issued with `POST /api/v1/auth/tokens/revoke-self` over Bearer, and
  a browser session is refused there. A token never
  adds a passkey. The Settings page (`/settings`) is browser-only too, and the personal token list
  of the board settings API tab renders for the browser only. The device page (`/device`), reauth
  (`/api/v1/auth/reauth`), recovery codes (`/api/v1/account/recovery-code`), account deletion
  (`/api/v1/account/delete`) and auth sessions (`/api/v1/auth/sessions`) are browser-only on
  purpose: a token that could refresh its session proof, replace the
  recovery code, delete the account or end sessions would defeat the passkey check, so a Bearer
  request gets 403 `session_required`, an opted-in token included. One exception, the opt-in: the
  owner sets `issues_roots` on a token in the browser only, and only with the all grant (a
  checkbox in Settings, or on the device approval page). Such a root token creates root tokens with
  `POST /api/v1/auth/tokens` and approves or denies device pairings (`/device/approve`,
  `/device/deny`) over Bearer. Every other token, a child and any token an opted-in token made get
  403 `session_required` there, and no Bearer request or token edit sets the opt-in. A made token
  is a root token with `issued_by` naming its maker. It never exceeds its maker's permissions or
  boards, never carries the opt-in, never outlives its maker, never allows its children more
  `child_lifetime_hours` than its maker allows its own (a Bearer maker that sends more gets 400,
  one that sends none gives the made token its own value, and the owner in the browser still sets
  1 to 8) and counts toward the 50 tokens.
  Revoking the opted-in token revokes every token whose `issued_by` names it, root ones included,
  and their children. A made All token keeps `tokens.issue`, and the children it issues are
  revoked with it and with its maker. A root Admin preset or All token of the admin account lists
  and creates invites (GET and POST /api/v1/admin/invites) and lists and approves pending accounts (GET
  /api/v1/admin/accounts, POST /api/v1/admin/accounts/:id/approve) over Bearer; revoking an
  invite, suspend, unsuspend, delete account and the admin settings stay browser-only, and a
  Lead token, a child token or a member token gets 403.
  A token and an agent role can hold the all grant (the stored `all` flag, the `all` preset), which
  `effective_permissions` resolves at every check as every permission except the grant-only ones
  (`tasks.edit_locked`, `comments.decide_locked`, `bin.empty`, the ones with no preset), so a
  permission added later is covered. A token with a parent never gets `tokens.issue` through it. A
  child of an all issuer made with preset `all`, or as an all role, is an all token minus
  `tokens.issue`; a child of a non-all issuer made as an all role holds the issuer's cut and `all`
  false. Answers that list permissions carry `all` beside the expanded list.
  Only the owner in the browser, or a root token that holds the all grant (`RoleWriter` in
  `src/routes.rs`; a child token and a root token without all get 403 `session_required`, or
  the permission refusal when they lack `settings.write`), creates, edits, renames or deletes an
  agent role, under the same name rules and role limit. A token never writes a permission it lacks
  into a role template, so the grant-only ones stay with the browser (403 `exceeds_grant`). Any
  other Bearer token only creates the standard roles the account lacks and grants or revokes a role on
  boards it holds, and with `roles.grant` it revokes a role's tokens that reach a board it holds.
  A token acts as a role when it is issued from the Settings form or by device
  approval, or as the child of a token holding `tokens.issue` made with `role_id`. A token edit
  changes only the name and the owner mark, so a permission, board or lifetime change is a revoke
  and a new token. Every answer and comment stores a `credential_kind` that Pomb decides from the
  credential and never from the request: `owner` for the admin's browser session and for a root
  token the owner marked (`owner_integration`), `agent` for everything else, a member session, a
  child token, a token another token made, the bootstrap token and every row stored before the
  field. Only the admin in the browser sets or clears the mark, with `PATCH /api/v1/auth/tokens/:id`
  on a token that is neither a child nor made by another token, and no Bearer request, device
  approval or token creation sets or inherits it. An edit of a comment records the editor's kind.
  Browser writes (every non-Bearer write, with or without a cookie) must be
  same-origin (`src/csrf.rs`, the router's outermost layer), and Bearer requests skip that
  check.
- API prose lives in the utoipa annotations, `skill.md` covers workflow only,
  and the doc tests enforce both. The OpenAPI spec at `/api/v1/openapi.json`
  and the reference at `/docs/api.md` are generated from the
  `#[utoipa::path]` annotations, the tag descriptions and the `ToSchema` view
  structs in `src/routes.rs`, so update those. The skill (`/skill.md`) and the
  `/llms.txt` index live in `src/routes/docs/`. Any change to the skill text
  bumps `SKILL_VERSION` in `src/routes/docs.rs` and its `metadata.version`,
  and appends the fingerprint the skill test prints.
- **Data access is bound to its owner.** Handlers in `src/routes.rs` never touch
  the raw `Db` or `state.db` (the `routes-raw-db` ast-grep rule refuses both):
  they take an `AccountDb`, `InstanceDb` or `PublicDb` extractor, load every id
  from the path, body or query through an `AccountDb` getter, and pass the
  proof it returns to the mutation. Classify every new route in
  `ROUTE_ACCESS`; the cross-account matrix test then attacks it.
- Single mode: one account, the admin. Keep the schema mappable to org-mode
  concepts (future org-agenda/org-roam integration); don't add fields that
  fight that.
- Commit messages: short imperative summary, no fluff, no attribution and no trailers except `Change-Id:`.
