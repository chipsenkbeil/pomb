--!strict
local command = require("@dev/command")
local os = require("@dev/os")
local fs = require("@dev/fs")
local shape = require("@dev/shape")
local ciruns = require("@lib/pomb/ciruns")
local forge = require("@lib/pomb/forge")
local lock = require("@lib/pomb/lock")
local nixpin = require("@lib/pomb/nixpin")
local schema = require("@lib/pomb/schema")
local syncgate = require("@lib/pomb/syncgate")
local vcs = require("@lib/pomb/vcs")

local QUIET: os.RunOpts = { stderr = "null" }
local GATES = { "lint", "test", "nixcheck", "build" }
local FETCH_TRIES = 5
local FETCH_WAIT_SECS = 15

local lock_repo: string?

type Found = {
    ---the pomb.service env changes as KEY=VALUE
    envs: { string },
    ---whether to skip the push, the tags and the hash
    dry_run: boolean,
    ---the batch number
    batch: string,
    ---the release commit's summary
    summary: string,
    ---the pushed sha to print the request block for
    hash_only: string,
}

local function say(...: string)
    os.stdout:write(...)
    os.stdout:flush()
end

local function die(message: string): never
    if lock_repo then
        lock.drop(lock_repo)
    end
    command.note(message)
    return os.exit(1)
end

local function trim(text: string): string
    return (text:gsub("%s+$", ""))
end

local function git(dir: string, ...: string): { string }
    return { "git", "-C", dir, ... }
end

local function read_git(dir: string, ...: string): (string, number)
    local out, code = os.capture(git(dir, ...), QUIET)
    return trim(out), code
end

local function helper(ctx: command.Ctx, name: string): string
    return `{ctx.root}/.dev/helpers/{name}.luau`
end

local function tag_taken(repo: string, remote: string, tag: string): boolean
    local _, local_code = read_git(repo, "rev-parse", "-q", "--verify", "refs/tags/" .. tag)
    if local_code == 0 then
        return true
    end
    local listed, code = read_git(repo, "ls-remote", "--tags", remote, "refs/tags/" .. tag)
    if code ~= 0 then
        die(("Cannot list the tags of %s."):format(remote))
    end
    return listed ~= ""
end

local function parse(opts: command.Opts, ctx: command.Ctx): Found
    local found: Found = {
        envs = shape.words(opts.env),
        dry_run = opts.dry_run == true,
        batch = shape.text(opts.batch) or "",
        summary = shape.text(opts.summary) or "",
        hash_only = shape.text(opts.hash_only) or "",
    }
    if found.hash_only ~= "" then
        if found.summary ~= "" then
            command.usage_error(ctx, "The --hash-only option takes no --summary.")
        end
    elseif found.batch == "" or found.summary == "" then
        command.usage_error(ctx, "Give --batch and --summary, or --hash-only.")
    end
    if found.batch:find("%D") then
        die(("The --batch value must be a number, got '%s'."):format(found.batch))
    end
    for _, kv in ipairs(found.envs) do
        if not kv:find("^[A-Za-z_][^=]*=") then
            die(("The --env value must be KEY=VALUE, got '%s'."):format(kv))
        end
    end
    return found
end

local function nix_hash(repo: string, sha: string): string?
    local dir = assert(fs.mktemp({ prefix = "release-hash", dir = true }))
    local out = ""
    local archive = os.run({
        "bash",
        "-c",
        ("set -o pipefail; git -C %s archive %s | tar -x -C %s"):format(
            os.quote(repo),
            os.quote(sha),
            os.quote(dir)
        ),
    })
    if archive == 0 then
        local hashed, code = os.capture(
            { "nix", "--extra-experimental-features", "nix-command", "hash", "path", dir },
            QUIET
        )
        if code == 0 then
            out = trim(hashed)
        end
    end
    fs.remove(dir, { recursive = true })
    if out ~= "" then
        return out
    end
    return nil
end

local function git_schema(dir: string, rev: string): number?
    local text, code = read_git(dir, "show", `{rev}:src/db.rs`)
    return code == 0 and schema.version(text) or nil
end

local function fetch_before_push(repo: string, remote: string, wt: string)
    for tried = 1, FETCH_TRIES do
        if vcs.fetch(repo, remote) == 0 then
            return
        end
        if tried < FETCH_TRIES then
            say(
                `The fetch of {remote} failed on try {tried} of {FETCH_TRIES}. Waiting {FETCH_WAIT_SECS} seconds.\n`
            )
            os.run({ "sleep", tostring(FETCH_WAIT_SECS) })
        end
    end
    die(
        `The fetch of {remote} failed on all {FETCH_TRIES} tries, so nothing was pushed. The worktree is left at {wt}.`
    )
end

local function repo_schema(repo: string, rev: string): number?
    local text = vcs.show(repo, rev, "src/db.rs")
    return text and schema.version(text) or nil
end

local function request_block(found: Found, sha: string, hash: string, schema_line: string)
    say("\n===== homelab request =====\n")
    say(("Pomb sha: %s\n"):format(sha))
    say(("nix hash:     %s\n"):format(hash))
    if found.batch ~= "" then
        say(("batch:        %s\n"):format(found.batch))
    end
    if #found.envs > 0 then
        say("pomb.service env changes:\n")
        for _, kv in ipairs(found.envs) do
            say(("  %s\n"):format(kv))
        end
    end
    say("condition:    dry run must show only pomb.service\n")
    say(schema_line .. "\n")
    say("===========================\n")
end

local function gate_label(batch: string, gate: string): string
    return `pomb/release/{batch}/{gate}`
end

local function stop_gate_runs(trees: { [string]: string }, batch: string, sha: string)
    local source = ciruns.source(sha)
    for _, gate in ipairs(GATES) do
        local label = gate_label(batch, gate)
        for _, row in ipairs(ciruns.list(trees[gate], source, label)) do
            if ciruns.unfinished(row.status) then
                local code = os.run(
                    { "ci", "-C", trees[gate], "stop", row.run },
                    { env = { DEV_AGENT = label }, stdout = "null" }
                )
                if code ~= 0 then
                    command.note(`The ci stop of run {row.run} for {label} failed with {code}.`)
                end
            end
        end
    end
end

local function end_gates(procs: { [string]: os.Process })
    local term_wait_secs = 10
    local kill_wait_secs = 10
    for _, proc in pairs(procs) do
        proc:kill("TERM")
    end
    local deadline = os.monotonic() + term_wait_secs
    local late: { os.Process } = {}
    for _, proc in pairs(procs) do
        if proc:wait(math.max(deadline - os.monotonic(), 0)) == nil then
            late[#late + 1] = proc
        end
    end
    for _, proc in ipairs(late) do
        proc:kill("KILL")
    end
    for _, proc in ipairs(late) do
        proc:wait(kill_wait_secs)
    end
end

return command({
    summary = "Cut a release from the remote's main as it stands and print the homelab request",
    remote = false,
    positional = true,
    requires = { "workspace" },
    flags = {
        { name = "batch", kind = "string", help = "the batch number" },
        { name = "summary", kind = "string", help = "the release commit's summary" },
        {
            name = "env",
            kind = "string",
            repeatable = true,
            help = "a pomb.service environment change as KEY=VALUE",
        },
        { name = "dry-run", kind = "boolean", help = "do everything except push, tag and hash" },
        {
            name = "hash-only",
            kind = "string",
            help = "print the request block for this pushed sha",
        },
    },
    long = [[
Each card lands on main through dev land after its own verification, so a release adds only the version bump. Steps, any failure aborts before the push:
1. Refuse unless <remote>/main has a commit since its last v* tag.
2. Refuse unless the nixpkgs rev in .dev/nix/pomb.nix at <remote>/main equals the rev that the root nixpkgs input of homelab's flake.lock locks on Gerrit (read once from homelab main with curl), naming both revs and the file to bump, and refuse when either rev cannot be read. Nothing is made before this check, and --dry-run runs it too. Then make .dev/worktrees/release-<N> on <remote>/main. Refuse when dev sync --check --strict run there exits non-zero and reports that the dev commands are behind or ahead of the lint templates, naming the .dev/sync-rev found in that worktree and leaving it behind. A dev with no sync command or no template clone refuses nothing. Then bump the version with the bump_version helper in it and commit "Release batch-<N>: <summary>" with only Cargo.toml and Cargo.lock. Then refuse unless the new version differs from the last v* tag's and Cargo.lock's pomb entry matches it, and refuse when batch-<N> or v<version> already exists locally or on the remote.
3. Take the release lock .dev/release.lock in the main checkout, which names the batch and the pid and which dev land waits on, and drop it on every exit and once the push is done. A TERM, INT or HUP that ends dev release while the gates run (and so a timeout that fires) ends each gate process (TERM, then KILL for one still alive 10 seconds later), stops each of their unfinished ci runs (queued, waiting, launching or running) as its gate agent, removes the gate worktrees, drops the lock and exits with 128 plus the signal. It names the release worktree and the logs folder on stderr, which it keeps. A signal at any other time only drops the lock, and a KILL does nothing. Refuse when a live release holds it. Run dev --remote lint, dev --remote test, dev --remote nixcheck and dev --remote build through the release_gate helper at the same time on ci, each in its own gate worktree gate-<N>-<gate> of the release commit, logging to a temp dir, so the lock lasts about the slowest gate and is held until the push. A gate refused because the ci hub is draining is run again alone after POMB_DRAIN_INTERVAL seconds (default 60) until POMB_DRAIN_BOUND seconds (default 3600) have passed. Every gate is waited out first. Any other failing gate aborts before the push, and so does a gate whose ci run is not a new passed run from a clean local source at the gate worktree's HEAD (local@ and its first 12 characters) started by the gate's own agent, pomb/release/<N>/<gate>.
4. Refuse attribution trailers in the new commit and refuse when <remote>/main moved since step 1, then push to main on the remote of record. The fetch that checks this is tried up to 5 times, 15 seconds apart, whatever way it failed.
5. Tag batch-<N> and v<version> at the pushed commit with the push_tag helper, then compute the nix hash of the commit's tree and print the request block. A failed tag prints the `dev -l .dev/helpers/push_tag.luau` command to rerun for it.
The remote of record is forge.remote, else gerrit when that remote exists, else origin. On gerrit the release commit carries a Change-Id trailer.
The --hash-only <sha> flag fetches main from the remote of record and prints the request block for an already pushed sha: the recovery path when the hash step fails after the push.
The request block ends with a schema line that names SCHEMA_VERSION in src/db.rs at the last v* tag and at the release commit: `schema: OLD -> NEW`, or `schema: NEW (unchanged)`, or `schema: unknown` when either cannot be read. With --hash-only the old side is the last v* tag before the given sha.
The --dry-run flag does everything except the push, the tags and the hash. The release worktree stays behind. dev verify --cleanup removes it once the release is live.
Repeat --env to list pomb.service environment changes in the request.
]],
    run = function(opts: command.Opts, _: command.Args, ctx: command.Ctx): number
        -- Read the options
        local found = parse(opts, ctx)
        local repo = vcs.repo_root(ctx.root)
        if not repo then
            return os.exit(1)
        end

        -- Reprint the request block for a pushed sha
        if found.hash_only ~= "" then
            if not found.hash_only:find("^[0-9a-f]+$") or #found.hash_only ~= 40 then
                die("The --hash-only value must be a full 40 character sha.")
            end
            local remote, err = forge.remote(repo)
            if not remote then
                command.note(assert(err))
                return 1
            end
            if vcs.fetch(repo, remote) ~= 0 then
                die("The fetch of main failed.")
            end
            local hash = nix_hash(repo, found.hash_only)
            if not hash then
                return die(
                    ("The nix hash failed for %s. Rerun: dev release --hash-only %s."):format(
                        found.hash_only,
                        found.hash_only
                    )
                )
            end
            local parent = vcs.parent(repo, found.hash_only)
            local tag = parent and vcs.last_tag(repo, parent, "v*")
            local old = tag and repo_schema(repo, tag)
            request_block(
                found,
                found.hash_only,
                hash,
                schema.line(old, repo_schema(repo, found.hash_only))
            )
            return 0
        end

        -- Fetch the remote of record and find main
        local remote, rerr = forge.remote(repo)
        if not remote then
            command.note(assert(rerr))
            return 1
        end
        local fetched = vcs.fetch(repo, remote)
        if fetched ~= 0 then
            return fetched
        end
        local base = vcs.resolve(repo, remote .. "/main")
        if not base then
            return die(("Cannot resolve %s/main."):format(remote))
        end

        -- Refuse when main has no commit since the last tag
        local last_tag = vcs.last_tag(repo, base, "v*")
        if not last_tag then
            return die(("No v* tag is in the history of %s/main."):format(remote))
        end
        local ahead = vcs.count_between(repo, last_tag, base)
        if not ahead then
            return die(("Cannot count the commits of %s/main since %s."):format(remote, last_tag))
        end
        if ahead == 0 then
            die(
                ("The %s/main (%s) has no commit since %s. Nothing to release."):format(
                    remote,
                    base:sub(1, 7),
                    last_tag
                )
            )
        end

        -- Refuse when the nixbuild recipe pins another nixpkgs rev than homelab
        local pin_refusal = nixpin.check(vcs.show(repo, base, ".dev/nix/pomb.nix"))
        if pin_refusal then
            die(pin_refusal)
        end

        -- Make the release worktree
        local rel = ".dev/worktrees/release-" .. found.batch
        local wt = `{repo}/{rel}`
        if fs.exists(wt) then
            die(("The path %s already exists. Remove it first."):format(rel))
        end
        if
            os.run(git(repo, "worktree", "add", "-q", "--detach", rel, base), { cwd = repo })
            ~= 0
        then
            die(("The git worktree add failed for %s."):format(rel))
        end

        -- Refuse when the dev commands in the released tree drift from the lint templates
        local drift = syncgate.check(syncgate.runner(wt), wt)
        if drift then
            die(`{drift} The worktree is left at {wt}.`)
        end

        -- Bump the version and commit it
        local bumped, code = os.capture(
            { "dev", "-l", helper(ctx, "bump_version"), wt },
            { cwd = wt }
        )
        if code ~= 0 then
            die(("The version bump failed. The worktree is left at %s."):format(wt))
        end
        local new_version = trim(bumped)
        local message = ("Release batch-%s: %s"):format(found.batch, found.summary)
        if
            os.run(git(wt, "add", "Cargo.toml", "Cargo.lock")) ~= 0
            or os.run(git(wt, "commit", "-q", "-m", message)) ~= 0
        then
            die(("The commit of the version bump failed. The worktree is left at %s."):format(wt))
        end
        if remote == "gerrit" and not forge.add_change_id(wt) then
            die(("The Change-Id amend failed. The worktree is left at %s."):format(wt))
        end
        local sha = read_git(wt, "rev-parse", "HEAD")

        -- Check the new version against the last tag
        local tag_toml = assert(fs.mktemp({ prefix = "release-tag" }))
        local tagged, tagged_code = os.capture(git(wt, "show", last_tag .. ":Cargo.toml"), QUIET)
        if tagged_code ~= 0 then
            fs.remove(tag_toml)
            die(("Cannot read Cargo.toml at %s."):format(last_tag))
        end
        assert(fs.write(tag_toml, tagged))
        local guard = os.run(
            { "dev", "-l", helper(ctx, "version_guard"), tag_toml, "Cargo.toml", "Cargo.lock" },
            { cwd = wt }
        )
        fs.remove(tag_toml)
        if guard ~= 0 then
            die(
                ("The version %s fails the check against %s. The worktree is left at %s."):format(
                    new_version,
                    last_tag,
                    wt
                )
            )
        end

        -- Refuse a tag that is already taken
        for _, tag in ipairs({ "batch-" .. found.batch, "v" .. new_version }) do
            if tag_taken(repo, remote, tag) then
                die(
                    ("Tag %s already exists locally or on %s. The worktree is left at %s."):format(
                        tag,
                        remote,
                        wt
                    )
                )
            end
        end

        -- Take the release lock and name the gate worktrees
        local logs = assert(fs.mktemp({ prefix = "release-" .. found.batch, dir = true }))
        say(("Logs are in %s.\n"):format(logs))
        local holder = lock.holder(repo)
        if holder and lock.alive(holder) then
            die(
                ("Release batch %s (pid %s) already holds the release lock. The worktree is left at %s."):format(
                    holder.batch,
                    tostring(holder.pid),
                    wt
                )
            )
        end
        lock.take(repo, found.batch)
        lock_repo = repo
        local gate_trees: { [string]: string } = {}
        for _, gate in ipairs(GATES) do
            gate_trees[gate] = ("%s/.dev/worktrees/gate-%s-%s"):format(repo, found.batch, gate)
        end
        local procs: { [string]: os.Process } = {}
        local gates_armed = false

        -- Remove every gate worktree
        local function drop_gate_trees()
            for _, gate in ipairs(GATES) do
                os.run(git(repo, "worktree", "remove", "--force", gate_trees[gate]), QUIET)
            end
        end

        -- Remove every gate worktree and stop the signal cleanups that guard them
        local function finish_gates()
            drop_gate_trees()
            gates_armed = false
        end

        -- Register the signal cleanups, which the runtime runs newest first
        os.on_exit(function()
            lock.drop(repo)
        end)
        os.on_exit(function()
            if gates_armed then
                finish_gates()
                command.note(
                    `The release was stopped. The gate worktrees are removed, and the release worktree is kept at {wt} and the logs at {logs}.`
                )
            end
        end)
        os.on_exit(function()
            if gates_armed then
                stop_gate_runs(gate_trees, found.batch, sha)
            end
        end)

        -- Make a fresh worktree per gate
        drop_gate_trees()
        gates_armed = true
        for _, gate in ipairs(GATES) do
            if
                os.run(
                    git(repo, "worktree", "add", "-q", "--detach", gate_trees[gate], sha),
                    { cwd = repo }
                ) ~= 0
            then
                finish_gates()
                die(
                    ("The git worktree add failed for %s. The worktree is left at %s."):format(
                        gate_trees[gate],
                        wt
                    )
                )
            end
        end

        -- Run the gates on ci in parallel
        for _, gate in ipairs(GATES) do
            say(("Running dev --remote %s.\n"):format(gate))
            procs[gate] = assert(
                os.spawn(
                    { "dev", "-l", helper(ctx, "release_gate"), gate_trees[gate], gate, logs },
                    {
                        cwd = gate_trees[gate],
                        env = { DEV_AGENT = gate_label(found.batch, gate) },
                        stdout = "inherit",
                        stderr = "inherit",
                    }
                )
            )
        end

        -- Register the gate stop after the spawns, so it runs before dev's own stop
        os.on_exit(function()
            if gates_armed then
                end_gates(procs)
            end
        end)
        for _, gate in ipairs(GATES) do
            local status = procs[gate]:wait() or 1
            assert(fs.write(`{logs}/{gate}.code`, `{status}\n`))
        end
        finish_gates()

        -- Read one of a gate's result files
        local function gate_file(gate: string, ext: string): string
            return trim(fs.read(("%s/%s.%s"):format(logs, gate, ext)) or "")
        end

        -- Stop on a failed gate and report the passing ones
        local ran: { [string]: string } = {}
        for _, gate in ipairs(GATES) do
            local gate_code = gate_file(gate, "code")
            if gate_code == "3" then
                die(
                    ("The ci hub was still draining after %s seconds, so dev --remote %s did not run. See %s/%s.log. The worktree is left at %s."):format(
                        gate_file(gate, "ran"),
                        gate,
                        logs,
                        gate,
                        wt
                    )
                )
            elseif gate_code ~= "0" then
                die(
                    ("The command dev --remote %s did not pass on this worktree: %s. See %s/%s.log. The worktree is left at %s."):format(
                        gate,
                        gate_file(gate, "err"),
                        logs,
                        gate,
                        wt
                    )
                )
            end
            ran[gate] = gate_file(gate, "ran")
        end
        for _, gate in ipairs(GATES) do
            say(("The %s ci run is %s.\n"):format(gate, ran[gate]))
        end
        local summary = ""
        for line in (fs.read(logs .. "/test.log") or ""):gmatch("[^\n]+") do
            summary = line:match("Summary.*") or summary
        end
        local passed = "All gates passed."
        if summary ~= "" then
            passed = ("All gates passed. %s."):format(summary)
        end
        say(passed .. "\n")

        -- Check attribution and that main has not moved, then push
        if os.run({ "dev", "-l", helper(ctx, "push_main"), wt, "--check" }, { cwd = wt }) ~= 0 then
            die(("The attribution check failed. The worktree is left at %s."):format(wt))
        end
        fetch_before_push(repo, remote, wt)
        if vcs.resolve(repo, remote .. "/main") ~= base then
            die(
                ("The %s/main branch moved past %s while the gates ran. Rerun dev release. The worktree is left at %s."):format(
                    remote,
                    base:sub(1, 7),
                    wt
                )
            )
        end
        if found.dry_run then
            lock.drop(repo)
            say(("Dry run, not pushed. The release commit %s is in %s.\n"):format(sha, wt))
            return 0
        end
        if os.run({ "dev", "-l", helper(ctx, "push_main"), wt }, { cwd = wt }) ~= 0 then
            die(("The push failed. The worktree is left at %s."):format(wt))
        end
        lock.drop(repo)

        -- Push the tags and print the request block
        local reruns: { string } = {}
        for _, tag in ipairs({ "batch-" .. found.batch, "v" .. new_version }) do
            if os.run({ "dev", "-l", helper(ctx, "push_tag"), tag, sha }, { cwd = wt }) ~= 0 then
                reruns[#reruns + 1] = ("dev -l .dev/helpers/push_tag.luau %s %s"):format(tag, sha)
            end
        end
        if #reruns > 0 then
            die(
                ("Pushed %s but tagging failed. Rerun: %s. Then run: dev release --hash-only %s."):format(
                    sha,
                    table.concat(reruns, " && "),
                    sha
                )
            )
        end
        local hash = nix_hash(repo, sha)
        if not hash then
            return die(
                ("Pushed %s but the nix hash failed. Run: dev release --hash-only %s."):format(
                    sha,
                    sha
                )
            )
        end
        request_block(found, sha, hash, schema.line(git_schema(wt, last_tag), git_schema(wt, sha)))
        return 0
    end,
})
