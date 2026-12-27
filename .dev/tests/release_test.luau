--!strict
local fs = require("@dev/fs")
local gitenv = require("@lib/pomb/gitenv")
local jjenv = require("@lib/pomb/jjenv")
local nixpin = require("@lib/pomb/nixpin")
local os = require("@dev/os")
local runtime = require("@dev/runtime")
local schema = require("@lib/pomb/schema")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local ROOT = testkit.root

os.defaults.env = gitenv.env
os.defaults.unset = { "DEV_AGENT" }

local RELEASE = { "release", "--batch", "7", "--summary", "cut it" }
local LOCAL, REMOTE = "local", "remote"
local ALL_GATES = "build,lint,nixcheck,test"
local PIN = string.rep("a", 40)
local OTHER_PIN = string.rep("b", 40)
local LOCK_PATH = "projects/homelab/branches/main/files/flake.lock/content"
local FILES = {
    "commands/release.luau",
    "helpers/gate.luau",
    "helpers/release_gate.luau",
    "helpers/push_main.luau",
    "helpers/push_tag.luau",
    "lib/pomb/cargo.luau",
    "lib/pomb/drain.luau",
    "lib/pomb/forge.luau",
    "lib/pomb/lock.luau",
    "lib/pomb/nixpin.luau",
    "lib/pomb/schema.luau",
    "lib/pomb/syncgate.luau",
    "lib/pomb/vcs.luau",
    "helpers/bump_version.luau",
    "helpers/version_guard.luau",
}

local STUB_DEV = table.concat({
    [[case "$1" in -l) case "$2" in */release_gate.luau) echo "$PWD" >>'@dir@/gate_cwd.log';; esac; exec '@dev@' "$@";; esac]],
    [[if [ "$1" = sync ]; then echo "$PWD" >>'@dir@/sync_cwd.log'; [ -z "$SYNC_DRIFT" ] || { echo "$SYNC_DRIFT"; exit 1; }; echo 'up to date'; exit 0; fi]],
    [[case "$1" in lint|test|nixcheck|build) echo "dev: the gate $1 needs --remote before it" >&2; exit 64;; esac]],
    [[[ "$1" != --remote ] || shift]],
    [[echo "$1" >>'@dir@/gates.log']],
    [[[ ! -e '@dir@/repo/.dev/release.lock' ] || cat '@dir@/repo/.dev/release.lock' >>'@dir@/locked.log']],
    [[[ -z "$MOVE_MAIN" ] || git -C "$MOVE_MAIN" push -q origin HEAD:main]],
    [[[ -z "$HIDE_REMOTE" ] || [ ! -d '@dir@/remote.git' ] || mv '@dir@/remote.git' '@dir@/remote.away']],
    [[[ -z "$SLOW" ] || { echo "start $1" >>'@dir@/events.log'; sleep 1; echo "end $1" >>'@dir@/events.log'; }]],
    [[[ "$1" != "$FAIL_GATE" ] || exit 1]],
    [[[ "$1" != "$DRAIN_GATE" ] || [ "$(grep -c "^$1\$" '@dir@/gates.log')" -gt "${DRAIN_TIMES:-1}" ] || { echo 'Error: the hub is draining since 1m ago by agent:ci: deploy. Running jobs finish and nothing new starts until `ci fleet drain off`.'; exit 1; }]],
    [[touch '@dir@/runs.jsonl']],
    [[printf '{"run":"run-%s","repo":"%s-0123","source":"local@%s","kind":"run","created_by":"%s","status":"passed"}\n' "$1" "$(basename "$PWD")" "$(git rev-parse HEAD | cut -c1-12)" "$DEV_AGENT" >>'@dir@/runs.jsonl']],
    [[echo 'Summary [1s] 1 tests run: 1 passed']],
    "",
}, "\n")

local STUB_CI = table.concat({
    [[touch '@dir@/runs.jsonl']],
    [[jq -s '{protocol: 48, runs: .}' '@dir@/runs.jsonl']],
    "",
}, "\n")

local STUB_RESTORE_SLEEP = table.concat({
    [[echo "$*" >>'@dir@/sleeps']],
    [[n=$(wc -l <'@dir@/sleeps')]],
    [[[ "$n" -lt "${RESTORE_AFTER:-99}" ] || [ ! -d '@dir@/remote.away' ] || mv '@dir@/remote.away' '@dir@/remote.git']],
    "",
}, "\n")

local STUB_GUARD = table.concat({
    [[[ "$1" != push ] || shift]],
    [[[ "$1" != -- ] || shift]],
    [[exec git push "$@"]],
    "",
}, "\n")

type Fixture = {
    ---the temporary folder that holds the remote and the repo
    dir: string,
    ---the repo a release runs in
    repo: string,
    ---the bare remote the repo pushes to
    remote: string,
    ---the checkout kind, nil for a git checkout
    kind: jjenv.Kind?,
}

type RefuseExistingTagOpts = {
    ---the tag that already exists
    tag: string,
    ---the side that holds it, local or remote
    on: string,
}

local function manifest(version: string): string
    return ('[package]\nname = "pomb"\nversion = "%s"\nedition = "2024"\n'):format(version)
end

local function lock(version: string): string
    return ('[[package]]\nname = "other"\nversion = "9.9.9"\n\n[[package]]\nname = "pomb"\nversion = "%s"\n'):format(
        version
    )
end

local function recipe(rev: string): string
    return ('# recipe\nlet\n    pkgs = import (fetchTarball {\n        url = "https://github.com/NixOS/nixpkgs/archive/%s.tar.gz";\n    }) { };\nin\npkgs\n'):format(
        rev
    )
end

local function flake_lock(rev: string): string
    return ('{"nodes":{"nixpkgs":{"locked":{"rev":"%s"}},"root":{"inputs":{"nixpkgs":"nixpkgs"}}},"root":"root","version":7}'):format(
        rev
    )
end

local function serve_lock(dir: string, text: string)
    local encoded = os.capture_input({ "base64" }, text)
    testenv.fake(dir, "curl", { out = encoded })
end

local git = gitenv.git

local function stub(dir: string, name: string, body: string)
    local path = `{dir}/bin/{name}`
    local text = body:gsub("@(%w+)@", { dir = dir, dev = runtime.exe })
    assert(fs.write(path, `#!/bin/sh\n{text}`))
    assert(os.run({ "chmod", "755", path }) == 0)
end

local function commit_version(repo: string, version: string, message: string)
    assert(fs.write(`{repo}/Cargo.toml`, manifest(version)))
    assert(fs.write(`{repo}/Cargo.lock`, lock(version)))
    git(repo, "add", "Cargo.toml", "Cargo.lock")
    git(repo, "commit", "-q", "-m", message)
end

local function commit_card(repo: string, name: string)
    assert(fs.write(`{repo}/{name}`, "card\n"))
    git(repo, "add", name)
    git(repo, "commit", "-q", "-m", `Add {name}`)
end

local function commit_schema(repo: string, version: number)
    assert(fs.mkdir(`{repo}/src`, { parents = true }))
    assert(fs.write(`{repo}/src/db.rs`, `pub const SCHEMA_VERSION: u64 = {version};\n`))
    git(repo, "add", "src/db.rs")
    git(repo, "commit", "-q", "-m", `Set the schema to {version}`)
end

local function fixture(
    tagged: string,
    current: string,
    cards: number,
    kind: jjenv.Kind?,
    schemas: { number }?,
    pomb_nix: string?
): Fixture
    local dir = assert(fs.realpath(testenv.tempdir()))
    local repo = `{dir}/repo`
    git(dir, "init", "-q", "--bare", "-b", "main", "remote.git")
    git(dir, "init", "-q", "-b", "main", "repo")
    git(repo, "remote", "add", "origin", `{dir}/remote.git`)
    for _, file in ipairs(FILES) do
        local to = `{repo}/.dev/{file}`
        assert(fs.mkdir(fs.dirname(to), { parents = true }))
        assert(fs.write(to, assert(fs.read(`{ROOT}/.dev/{file}`))))
    end
    assert(fs.mkdir(`{repo}/.dev/nix`, { parents = true }))
    assert(fs.write(`{repo}/.dev/nix/pomb.nix`, pomb_nix or recipe(PIN)))
    assert(fs.write(`{repo}/.luaurc`, assert(fs.read(`{ROOT}/.luaurc`))))
    git(repo, "add", "-f", ".dev", ".luaurc")
    git(repo, "commit", "-q", "-m", "Add dev commands")
    if schemas then
        commit_schema(repo, schemas[1])
    end
    commit_version(repo, tagged, "Release batch-1: first")
    git(repo, "tag", "-a", `v{tagged}`, "-m", "release")
    for n = 0, cards - 1 do
        commit_card(repo, `card{n}`)
    end
    if schemas and schemas[2] ~= schemas[1] then
        commit_schema(repo, schemas[2])
    end
    if current ~= tagged then
        commit_version(repo, current, "Change the version by hand")
    end
    git(repo, "push", "-q", "origin", "main", "--tags")
    assert(fs.write(`{repo}/.git/info/exclude`, ".dev/\n"))
    assert(fs.mkdir(`{dir}/bin`))
    stub(dir, "dev", STUB_DEV)
    stub(dir, "ci", STUB_CI)
    stub(dir, "jj-git-guard", STUB_GUARD)
    stub(dir, "nix", "echo sha256-stubhash\n")
    serve_lock(dir, flake_lock(PIN))
    if kind == jjenv.Kind.JJ then
        git(repo, "remote", "rename", "origin", "gerrit")
        jjenv.install(repo)
    end
    return { dir = dir, repo = repo, remote = `{dir}/remote.git`, kind = kind }
end

local function release(
    fix: Fixture,
    args: { string },
    env: { [string]: string }?
): (string, number, string)
    local path = `{fix.dir}/bin:{os.getenv("PATH") or ""}`
    if fix.kind == jjenv.Kind.JJ then
        path = `{fix.repo}/bin:{path}`
    end
    local vars: { [string]: string } = { TMPDIR = fix.dir, PATH = path }
    for name, value in pairs(env or {}) do
        vars[name] = value
    end
    return testenv.command(fix.repo, args, { env = vars })
end

local function remote_ref(fix: Fixture, spec: string): string
    return git(fix.remote, "rev-parse", spec)
end

local function gates(fix: Fixture): string
    local found: { string } = {}
    for line in (fs.read(`{fix.dir}/gates.log`) or ""):gmatch("[^\n]+") do
        found[#found + 1] = line
    end
    table.sort(found)
    return table.concat(found, ",")
end

local function with(list: { string }, ...: string): { string }
    local joined: { string } = {}
    for i, item in ipairs(list) do
        joined[i] = item
    end
    for _, word in ipairs({ ... }) do
        joined[#joined + 1] = word
    end
    return joined
end

local function tags(repo: string): string
    return table.concat(
        (function(): { string }
            local found: { string } = {}
            for line in git(repo, "tag", "-l"):gmatch("[^\n]+") do
                found[#found + 1] = line
            end
            return found
        end)(),
        ","
    )
end

local function done(fix: Fixture)
    fs.remove(fix.dir, { recursive = true })
end

local function lock_path(fix: Fixture): string
    return `{fix.repo}/.dev/release.lock`
end

local function locked_gates(fix: Fixture): number
    local found = 0
    for line in (fs.read(`{fix.dir}/locked.log`) or ""):gmatch("[^\n]+") do
        if line:find("^batch=7 pid=%d+$") then
            found += 1
        end
    end
    return found
end

local function dead_pid(): number
    local out = os.capture({ "sh", "-c", "echo $$" })
    return assert(tonumber(out))
end

jjenv.case(
    "release should commit only the version bump on the remote main",
    function(kind: jjenv.Kind)
        local fix = fixture("0.5.85", "0.5.85", 2, kind)
        local card_head = remote_ref(fix, "main")
        local out, code, err = release(fix, RELEASE)
        eq(code, 0, err)
        local head = remote_ref(fix, "main")
        eq(remote_ref(fix, "main~1"), card_head)
        eq(git(fix.remote, "log", "-1", "--format=%s", "main"), "Release batch-7: cut it")
        eq(git(fix.remote, "diff", "--name-only", "main~1", "main"), "Cargo.lock\nCargo.toml")
        ok((git(fix.remote, "show", "main:Cargo.toml"):find('version = "0.5.86"', 1, true)))
        eq(gates(fix), ALL_GATES)
        ok(out:find(`Pomb sha: {head}`, 1, true), out)
        ok(out:find("sha256-stubhash", 1, true), out)
        local calls = table.concat(jjenv.calls(fix.repo, "jj"), "\n")
        eq(calls:find("tag list", 1, true) ~= nil, kind == jjenv.Kind.JJ)
        done(fix)
    end
)

jjenv.case(
    "release should refuse when main has no commit since the last tag",
    function(kind: jjenv.Kind)
        local fix = fixture("0.5.85", "0.5.85", 0, kind)
        local before = remote_ref(fix, "main")
        local _, code, err = release(fix, RELEASE)
        ok(code ~= 0)
        ok(err:find("no commit since v0.5.85", 1, true), err)
        eq(gates(fix), "")
        eq(remote_ref(fix, "main"), before)
        done(fix)
    end
)

jjenv.case(
    "release should refuse before any gate when the dev commands are behind",
    function(kind: jjenv.Kind)
        local fix = fixture("0.5.85", "0.5.85", 1, kind)
        local before = remote_ref(fix, "main")
        local drift = "This project is behind the lint templates"
        local _, code, err = release(fix, RELEASE, { SYNC_DRIFT = drift })
        ok(code ~= 0)
        ok(err:find("sync-rev", 1, true), err)
        eq(gates(fix), "")
        eq(remote_ref(fix, "main"), before)
        done(fix)
    end
)

local function expect_nothing_made(fix: Fixture, before: string)
    eq(gates(fix), "")
    eq(remote_ref(fix, "main"), before)
    ok(not fs.exists(`{fix.repo}/.dev/worktrees/release-7`))
    eq(tags(fix.remote), "v0.5.85")
end

jjenv.case(
    "release should refuse before the worktree when the nixpkgs rev differs from the homelab pin",
    function(kind: jjenv.Kind)
        local fix = fixture("0.5.85", "0.5.85", 1, kind)
        local before = remote_ref(fix, "main")
        serve_lock(fix.dir, flake_lock(OTHER_PIN))
        local _, code, err = release(fix, RELEASE)
        eq(code, 1)
        ok(err:find(PIN, 1, true), err)
        ok(err:find(OTHER_PIN, 1, true), err)
        ok(err:find(".dev/nix/pomb.nix", 1, true), err)
        expect_nothing_made(fix, before)
        done(fix)
    end
)

jjenv.case(
    "release dry run should refuse before the worktree when the nixpkgs rev differs from the homelab pin",
    function(kind: jjenv.Kind)
        local fix = fixture("0.5.85", "0.5.85", 1, kind)
        local before = remote_ref(fix, "main")
        serve_lock(fix.dir, flake_lock(OTHER_PIN))
        local _, code, err = release(fix, with(RELEASE, "--dry-run"))
        eq(code, 1)
        ok(err:find(PIN, 1, true), err)
        ok(err:find(OTHER_PIN, 1, true), err)
        expect_nothing_made(fix, before)
        done(fix)
    end
)

local function refuse_unread_pin(kind: jjenv.Kind, fake: testenv.Fake, want: string)
    local fix = fixture("0.5.85", "0.5.85", 1, kind)
    local before = remote_ref(fix, "main")
    testenv.fake(fix.dir, "curl", fake)
    local _, code, err = release(fix, RELEASE)
    eq(code, 1)
    ok(err:find(want, 1, true), err)
    expect_nothing_made(fix, before)
    done(fix)
end

jjenv.case(
    "release should refuse before the worktree when the homelab pin cannot be read",
    function(kind: jjenv.Kind)
        refuse_unread_pin(kind, { code = 22 }, "Cannot fetch the homelab flake.lock")
        refuse_unread_pin(
            kind,
            { out = os.capture_input({ "base64" }, "{}") },
            "names no nixpkgs rev"
        )
    end
)

jjenv.case(
    "release should refuse before the worktree when the recipe holds no nixpkgs rev",
    function(kind: jjenv.Kind)
        local fix = fixture("0.5.85", "0.5.85", 1, kind, nil, "# no pin here\n")
        local before = remote_ref(fix, "main")
        local _, code, err = release(fix, RELEASE)
        eq(code, 1)
        ok(err:find("Cannot read a 40 character nixpkgs rev from .dev/nix/pomb.nix", 1, true), err)
        eq(#testenv.calls(fix.dir, "curl"), 0)
        expect_nothing_made(fix, before)
        done(fix)
    end
)

jjenv.case(
    "release should go on when the nixpkgs rev matches the homelab pin",
    function(kind: jjenv.Kind)
        local fix = fixture("0.5.85", "0.5.85", 1, kind)
        local out, code, err = release(fix, RELEASE)
        eq(code, 0, err)
        local fetches = testenv.calls(fix.dir, "curl")
        eq(#fetches, 1)
        ok(fetches[1]:find(`https://gerrit.chip.network/{LOCK_PATH}`, 1, true), fetches[1])
        eq(gates(fix), ALL_GATES)
        ok(out:find("homelab request", 1, true), out)
        eq(tags(fix.remote), "batch-7,v0.5.85,v0.5.86")
        done(fix)
    end
)

test("nixpkgs pin should come from the lock node that the root nixpkgs input names", function()
    local function lock_with(root_inputs: string, nodes: string): string
        return ('{"nodes":{%s,"root":{"inputs":{%s}}}}'):format(nodes, root_inputs)
    end
    local named = '"nixpkgs":"nixpkgs"'
    local decoy = lock_with(
        '"nixpkgs":"nixpkgs_2"',
        ('"nixpkgs":{"locked":{"rev":"%s"}},"nixpkgs_2":{"locked":{"rev":"%s"}}'):format(
            PIN,
            OTHER_PIN
        )
    )
    eq(nixpin.lock_rev(decoy), OTHER_PIN)
    eq(nixpin.lock_rev(flake_lock(PIN)), PIN)
    local unnamed =
        lock_with('"other":"nixpkgs"', ('"nixpkgs":{"locked":{"rev":"%s"}}'):format(PIN))
    eq(nixpin.lock_rev(unnamed), nil)
    eq(nixpin.lock_rev(lock_with(named, '"nixpkgs":{"locked":{}}')), nil)
    eq(nixpin.lock_rev(lock_with(named, '"nixpkgs":{"locked":{"rev":"abc"}}')), nil)
    eq(nixpin.lock_rev("not json"), nil)
end)

test("release should run the sync gate in the release worktree", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code, err = release(fix, RELEASE)
    eq(code, 0, err)
    eq(fs.read(`{fix.dir}/sync_cwd.log`), `{fix.repo}/.dev/worktrees/release-7\n`)
    done(fix)
end)

test("release should leave the worktree uncommitted when its sync gate refuses", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local before = remote_ref(fix, "main")
    local wt = `{fix.repo}/.dev/worktrees/release-7`
    local _, code, err = release(fix, RELEASE, { SYNC_DRIFT = "This project is behind" })
    ok(code ~= 0)
    ok(err:find("(sync-rev unknown)", 1, true), err)
    ok(err:find(`The worktree is left at {wt}.`, 1, true), err)
    eq(git(wt, "rev-parse", "HEAD"), before)
    eq(git(wt, "status", "--porcelain"), "")
    eq(gates(fix), "")
    eq(remote_ref(fix, "main"), before)
    eq(tags(fix.remote), `v0.5.85`)
    done(fix)
end)

jjenv.case("release should refuse a version equal to the last tag", function(kind: jjenv.Kind)
    local fix = fixture("0.5.85", "0.5.84", 1, kind)
    local before = remote_ref(fix, "main")
    local _, code, err = release(fix, RELEASE)
    ok(code ~= 0)
    ok(err:find("equals the base version 0.5.85", 1, true), err)
    eq(gates(fix), "")
    eq(remote_ref(fix, "main"), before)
    done(fix)
end)

test("release should stop before the push when a gate fails", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local before = remote_ref(fix, "main")
    local _, code, err = release(fix, RELEASE, { FAIL_GATE = "test" })
    ok(code ~= 0)
    ok(err:find("dev --remote test", 1, true), err)
    eq(gates(fix), ALL_GATES)
    eq(remote_ref(fix, "main"), before)
    done(fix)
end)

test("release should retry a gate refused by a drain", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local out, code, err = release(
        fix,
        RELEASE,
        { DRAIN_GATE = "test", POMB_DRAIN_INTERVAL = "1", POMB_DRAIN_BOUND = "5" }
    )
    eq(code, 0, err)
    eq(gates(fix), "build,lint,nixcheck,test,test")
    ok(out:find("Running dev --remote test.", 1, true), out)
    ok(
        out:find(
            "The dev --remote test run waits 1 seconds because the ci hub is draining.",
            1,
            true
        ),
        out
    )
    done(fix)
end)

test("release should abort on a plain gate failure without retry", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code, err = release(
        fix,
        RELEASE,
        { FAIL_GATE = "test", POMB_DRAIN_INTERVAL = "1", POMB_DRAIN_BOUND = "5" }
    )
    ok(code ~= 0)
    ok(err:find("dev --remote test did not pass", 1, true), err)
    eq(gates(fix), ALL_GATES)
    done(fix)
end)

test("release should abort naming the drain when it outlasts the wait bound", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local before = remote_ref(fix, "main")
    local _, code, err = release(fix, RELEASE, {
        DRAIN_GATE = "test",
        DRAIN_TIMES = "99",
        POMB_DRAIN_INTERVAL = "1",
        POMB_DRAIN_BOUND = "2",
    })
    ok(code ~= 0)
    ok(err:find("still draining after 2 seconds, so dev --remote test did not run", 1, true), err)
    eq(gates(fix), "build,lint,nixcheck,test,test,test")
    eq(remote_ref(fix, "main"), before)
    done(fix)
end)

jjenv.case(
    "release dry run should skip the push and hash only should print the block",
    function(kind: jjenv.Kind)
        local fix = fixture("0.5.85", "0.5.85", 1, kind)
        local before = remote_ref(fix, "main")
        local dry, code, err = release(fix, with(RELEASE, "--dry-run"))
        eq(code, 0, err)
        ok(dry:find("Dry run, not pushed.", 1, true), dry)
        ok(not dry:find("homelab request", 1, true))
        eq(gates(fix), ALL_GATES)
        eq(remote_ref(fix, "main"), before)
        local out: string
        out, code, err = release(fix, { "release", "--hash-only", before, "--env", "KEY=VALUE" })
        eq(code, 0, err)
        ok(out:find(`Pomb sha: {before}`, 1, true), out)
        ok(out:find("nix hash:     sha256-stubhash", 1, true), out)
        ok(out:find("  KEY=VALUE", 1, true), out)
        done(fix)
    end
)

test("release should exit 2 for a commit argument", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code = release(fix, { "release", "HEAD", "--batch", "7", "--summary", "cut it" })
    eq(code, 2)
    eq(gates(fix), "")
    done(fix)
end)

test("release should refuse to push when main moved during the gates", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    git(fix.dir, "clone", "-q", "-b", "main", fix.remote, "rival")
    local rival = `{fix.dir}/rival`
    commit_card(rival, "late")
    local _, code, err = release(fix, RELEASE, { MOVE_MAIN = rival })
    ok(code ~= 0)
    ok(err:find("moved past", 1, true), err)
    eq(remote_ref(fix, "main"), git(rival, "rev-parse", "HEAD"))
    done(fix)
end)

test("release should retry the fetch before the push until it passes", function()
    -- Hide the remote after the gates and bring it back after two waits
    local fix = fixture("0.5.85", "0.5.85", 1)
    stub(fix.dir, "sleep", STUB_RESTORE_SLEEP)
    local out, code, err = release(fix, RELEASE, { HIDE_REMOTE = "1", RESTORE_AFTER = "2" })

    -- Two failed tries wait and print a line each
    eq(code, 0, err)
    eq(fs.read(`{fix.dir}/sleeps`), "15\n15\n")
    ok(out:find("The fetch of origin failed on try 1 of 5. Waiting 15 seconds.", 1, true), out)
    ok(out:find("The fetch of origin failed on try 2 of 5. Waiting 15 seconds.", 1, true), out)
    ok(not out:find("on try 3 of 5", 1, true), out)

    -- The release is pushed and tagged
    local head = remote_ref(fix, "main")
    eq(remote_ref(fix, "refs/tags/batch-7^{commit}"), head)
    eq(remote_ref(fix, "refs/tags/v0.5.86^{commit}"), head)
    done(fix)
end)

test(
    "release should stop with nothing pushed when the fetch before the push fails every try",
    function()
        -- Hide the remote after the gates and never bring it back
        local fix = fixture("0.5.85", "0.5.85", 1)
        local before = remote_ref(fix, "main")
        local tags_before = tags(fix.remote)
        stub(fix.dir, "sleep", STUB_RESTORE_SLEEP)
        local _, code, err = release(fix, RELEASE, { HIDE_REMOTE = "1" })

        -- Four waits, then the refusal names the remote, the tries and the worktree
        eq(code, 1)
        eq(fs.read(`{fix.dir}/sleeps`), "15\n15\n15\n15\n")
        ok(
            err:find("The fetch of origin failed on all 5 tries, so nothing was pushed.", 1, true),
            err
        )
        ok(err:find("The worktree is left at", 1, true), err)
        ok(not fs.exists(lock_path(fix)))

        -- Put the remote back and see that nothing was pushed
        assert(os.run({ "mv", `{fix.dir}/remote.away`, fix.remote }) == 0)
        eq(remote_ref(fix, "main"), before)
        eq(tags(fix.remote), tags_before)
        done(fix)
    end
)

test("release should tag batch and version at the pushed sha", function()
    local fix = fixture("0.5.85", "0.5.85", 2)
    local _, code, err = release(fix, RELEASE)
    eq(code, 0, err)
    local head = remote_ref(fix, "main")
    eq(remote_ref(fix, "refs/tags/batch-7^{commit}"), head)
    eq(remote_ref(fix, "refs/tags/v0.5.86^{commit}"), head)
    done(fix)
end)

test("release should not tag on a dry run", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code, err = release(fix, with(RELEASE, "--dry-run"))
    eq(code, 0, err)
    eq(tags(fix.remote), "v0.5.85")
    eq(tags(fix.repo), "v0.5.85")
    done(fix)
end)

test("release should print the tag rerun command when the tag push fails", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local hook = `{fix.remote}/hooks/pre-receive`
    testkit.stub(hook, 'while read o n r; do [ "$r" != refs/tags/batch-7 ] || exit 1; done')
    local _, code, err = release(fix, RELEASE)
    ok(code ~= 0)
    local head = remote_ref(fix, "main")
    ok(err:find(`dev -l .dev/helpers/push_tag.luau batch-7 {head}`, 1, true), err)
    eq(git(fix.repo, "tag", "-l", "batch-7"), "")
    eq(git(fix.remote, "tag", "-l", "batch-7"), "")
    eq(remote_ref(fix, "refs/tags/v0.5.86^{commit}"), head)
    done(fix)
end)

test("release should print the version tag rerun command when only that tag push fails", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local hook = `{fix.remote}/hooks/pre-receive`
    testkit.stub(hook, 'while read o n r; do [ "$r" != refs/tags/v0.5.86 ] || exit 1; done')
    local out, code, err = release(fix, RELEASE)
    ok(code ~= 0)
    local head = remote_ref(fix, "main")
    ok(err:find(`Rerun: dev -l .dev/helpers/push_tag.luau v0.5.86 {head}`, 1, true), err)
    ok(not err:find("push_tag.luau batch-7", 1, true), err)
    eq(remote_ref(fix, "refs/tags/batch-7^{commit}"), head)
    ok(not out:find("homelab request", 1, true), out)
    done(fix)
end)

local function refuse_existing_tag(opts: RefuseExistingTagOpts)
    local fix = fixture("0.5.85", "0.5.85", 1)
    local before = remote_ref(fix, "main")
    local dir = if opts.on == LOCAL then fix.repo else fix.remote
    local target = git(
        dir,
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "commit-tree",
        "main^{tree}",
        "-p",
        "main",
        "-m",
        "side"
    )
    git(dir, "tag", opts.tag, target)
    local _, code, err = release(fix, RELEASE)
    ok(code ~= 0)
    ok(err:find(`Tag {opts.tag} already exists`, 1, true), err)
    eq(gates(fix), "")
    eq(remote_ref(fix, "main"), before)
    done(fix)
end

test("release should refuse a batch tag that exists locally before the push", function()
    refuse_existing_tag({ tag = "batch-7", on = LOCAL })
end)

test("release should refuse a batch tag that exists on the remote before the push", function()
    refuse_existing_tag({ tag = "batch-7", on = REMOTE })
end)

test("release should refuse a version tag that exists locally before the push", function()
    refuse_existing_tag({ tag = "v0.5.86", on = LOCAL })
end)

test("release should refuse a version tag that exists on the remote before the push", function()
    refuse_existing_tag({ tag = "v0.5.86", on = REMOTE })
end)

test("release should print the block after both tags are pushed", function()
    local fix = fixture("0.5.85", "0.5.85", 2)
    local out, code, err = release(fix, RELEASE)
    eq(code, 0, err)
    local head = remote_ref(fix, "main")
    eq(remote_ref(fix, "refs/tags/batch-7^{commit}"), head)
    eq(remote_ref(fix, "refs/tags/v0.5.86^{commit}"), head)
    ok(out:find("homelab request", 1, true), out)
    ok(out:find(`Pomb sha: {head}`, 1, true), out)
    ok(out:find("batch:        7", 1, true), out)
    done(fix)
end)

local function schema_lines(out: string): string
    local found: { string } = {}
    for line in out:gmatch("schema:[^\n]*") do
        found[#found + 1] = line
    end
    return table.concat(found, "\n")
end

test("schema version should be read from the constant in src/db.rs", function()
    eq(schema.version("const A: u64 = 1;\npub const SCHEMA_VERSION: u64 = 141;\n"), 141)
    eq(schema.version("pub const OTHER: u64 = 7;\n"), nil)
end)

test("schema line should name both versions only when they differ", function()
    eq(schema.line(140, 141), "schema: 140 -> 141")
    eq(schema.line(141, 141), "schema: 141 (unchanged)")
    eq(schema.line(nil, 141), "schema: unknown")
    eq(schema.line(140, nil), "schema: unknown")
end)

jjenv.case("release should print the schema change in the request block", function(kind: jjenv.Kind)
    local fix = fixture("0.5.85", "0.5.85", 1, kind, { 140, 141 })
    local out, code, err = release(fix, RELEASE)
    eq(code, 0, err)
    eq(schema_lines(out), "schema: 140 -> 141")
    ok(out:find("dry run must show only pomb.service\nschema:", 1, true), out)
    done(fix)
end)

jjenv.case(
    "release should print the schema as unchanged when it did not move",
    function(kind: jjenv.Kind)
        local fix = fixture("0.5.85", "0.5.85", 1, kind, { 141, 141 })
        local out, code, err = release(fix, RELEASE)
        eq(code, 0, err)
        eq(schema_lines(out), "schema: 141 (unchanged)")
        done(fix)
    end
)

jjenv.case(
    "release should print an unknown schema when src/db.rs is missing",
    function(kind: jjenv.Kind)
        local fix = fixture("0.5.85", "0.5.85", 1, kind)
        local out, code, err = release(fix, RELEASE)
        eq(code, 0, err)
        eq(schema_lines(out), "schema: unknown")
        done(fix)
    end
)

jjenv.case(
    "release hash only should print the schema change of the sha it names",
    function(kind: jjenv.Kind)
        local fix = fixture("0.5.85", "0.5.85", 1, kind, { 140, 141 })
        local out, code, err = release(fix, { "release", "--hash-only", remote_ref(fix, "main") })
        eq(code, 0, err)
        eq(schema_lines(out), "schema: 140 -> 141")
        done(fix)
    end
)

jjenv.case(
    "release hash only should measure a tagged release sha against the tag before it",
    function(kind: jjenv.Kind)
        local fix = fixture("0.5.85", "0.5.85", 1, kind, { 140, 140 })
        commit_schema(fix.repo, 141)
        commit_version(fix.repo, "0.5.86", "Release batch-2: second")
        git(fix.repo, "tag", "-a", "v0.5.86", "-m", "release")
        local sha = git(fix.repo, "rev-parse", "HEAD")
        local out, code, err = release(fix, { "release", "--hash-only", sha })
        eq(code, 0, err)
        eq(schema_lines(out), "schema: 140 -> 141")
        done(fix)
    end
)

jjenv.case(
    "release hash only should print an unknown schema when src/db.rs is missing",
    function(kind: jjenv.Kind)
        local fix = fixture("0.5.85", "0.5.85", 1, kind)
        local out, code, err = release(fix, { "release", "--hash-only", remote_ref(fix, "main") })
        eq(code, 0, err)
        eq(schema_lines(out), "schema: unknown")
        done(fix)
    end
)

jjenv.case(
    "release hash only should print the schema as unchanged when it did not move",
    function(kind: jjenv.Kind)
        local fix = fixture("0.5.85", "0.5.85", 1, kind, { 141, 141 })
        local out, code, err = release(fix, { "release", "--hash-only", remote_ref(fix, "main") })
        eq(code, 0, err)
        eq(schema_lines(out), "schema: 141 (unchanged)")
        done(fix)
    end
)

test("release should hold the release lock while its gates run", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code, err = release(fix, RELEASE)
    eq(code, 0, err)
    eq(locked_gates(fix), 4)
    ok(not fs.exists(lock_path(fix)))
    done(fix)
end)

test("release should clear the release lock when a gate aborts it", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code = release(fix, RELEASE, { FAIL_GATE = "test" })
    ok(code ~= 0)
    eq(locked_gates(fix), 4)
    ok(not fs.exists(lock_path(fix)))
    done(fix)
end)

test("release should clear the release lock after a dry run", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code, err = release(fix, with(RELEASE, "--dry-run"))
    eq(code, 0, err)
    eq(locked_gates(fix), 4)
    ok(not fs.exists(lock_path(fix)))
    done(fix)
end)

test("release should refuse while a live release holds the release lock", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    assert(fs.write(lock_path(fix), ("batch=6 pid=%d\n"):format(os.getpid())))
    local _, code, err = release(fix, RELEASE)
    ok(code ~= 0)
    ok(err:find("Release batch 6", 1, true), err)
    eq(gates(fix), "")
    done(fix)
end)

test("release should take over a stale release lock from a dead process", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    assert(fs.write(lock_path(fix), ("batch=6 pid=%d\n"):format(dead_pid())))
    local _, code, err = release(fix, RELEASE)
    eq(code, 0, err)
    eq(locked_gates(fix), 4)
    ok(not fs.exists(lock_path(fix)))
    done(fix)
end)

local function lines(path: string): { string }
    local found: { string } = {}
    for line in (fs.read(path) or ""):gmatch("[^\n]+") do
        found[#found + 1] = line
    end
    return found
end

local function events(fix: Fixture): { string }
    return lines(`{fix.dir}/events.log`)
end

local function first_end(list: { string }): number
    for i, line in ipairs(list) do
        if line:find("^end ") then
            return i
        end
    end
    return #list + 1
end

local function count_of(list: { string }, text: string): number
    local found = 0
    for _, item in ipairs(list) do
        if item == text then
            found += 1
        end
    end
    return found
end

test("release should run the gates in parallel", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code, err = release(fix, RELEASE, { SLOW = "1" })
    eq(code, 0, err)
    local list = events(fix)
    eq(#list, 8)
    eq(first_end(list), 5)
    done(fix)
end)

test("release should run each gate on its own gate worktree", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code, err = release(fix, RELEASE)
    eq(code, 0, err)
    local repos: { string } = {}
    for i, line in ipairs(lines(`{fix.dir}/runs.jsonl`)) do
        repos[i] = assert(line:match('"repo":"([^"]+)"'))
    end
    table.sort(repos)
    eq(
        table.concat(repos, ","),
        "gate-7-build-0123,gate-7-lint-0123,gate-7-nixcheck-0123,gate-7-test-0123"
    )
    ok(not fs.exists(`{fix.repo}/.dev/worktrees/gate-7-lint`))
    done(fix)
end)

test("release should start each gate job in its own gate worktree", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code, err = release(fix, RELEASE)
    eq(code, 0, err)
    local dirs = lines(`{fix.dir}/gate_cwd.log`)
    table.sort(dirs)
    local want: { string } = {}
    for i, gate in ipairs({ "build", "lint", "nixcheck", "test" }) do
        want[i] = ("%s/.dev/worktrees/gate-7-%s"):format(fix.repo, gate)
    end
    eq(table.concat(dirs, ","), table.concat(want, ","))
    done(fix)
end)

test("release should wait out the other gates when one fails", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local before = remote_ref(fix, "main")
    local _, code, err = release(fix, RELEASE, { FAIL_GATE = "lint", SLOW = "1" })
    ok(code ~= 0)
    ok(err:find("dev --remote lint did not pass", 1, true), err)
    eq(#events(fix), 8)
    eq(remote_ref(fix, "main"), before)
    done(fix)
end)

test("release should retry only the drained gate", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code, err = release(
        fix,
        RELEASE,
        { DRAIN_GATE = "nixcheck", POMB_DRAIN_INTERVAL = "1", POMB_DRAIN_BOUND = "5" }
    )
    eq(code, 0, err)
    local list = lines(`{fix.dir}/gates.log`)
    eq(count_of(list, "nixcheck"), 2)
    eq(count_of(list, "lint"), 1)
    eq(count_of(list, "test"), 1)
    eq(count_of(list, "build"), 1)
    done(fix)
end)

test("release should hold the release lock until the push", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local hook = `{fix.remote}/hooks/pre-receive`
    local note = `{fix.dir}/push-lock.log`
    testkit.stub(
        hook,
        ("while read o n r; do [ \"$r\" != refs/heads/main ] || [ ! -e '%s' ] || echo held >>'%s'; done"):format(
            lock_path(fix),
            note
        )
    )
    local _, code, err = release(fix, RELEASE)
    eq(code, 0, err)
    eq(fs.read(note), "held\n")
    ok(not fs.exists(lock_path(fix)))
    done(fix)
end)
