--!nonstrict
-- Strict fails on untyped parameters and string? results of fs and env reads: add Luau types to the signatures and narrow the optionals, then switch to --!strict
local devos = require("@dev/os")
local fs = require("@dev/fs")
local runtime = require("@dev/runtime")
local t = require("@dev/testing")
local testenv = require("@dev/testenv")
local gitenv = require("@lib/pomb/gitenv")
local jjenv = require("@lib/pomb/jjenv")
local testkit = require("@lib/pomb/testkit")

local ROOT = testkit.root

devos.defaults.env = gitenv.env
devos.defaults.unset = { "DEV_AGENT" }

local RELEASE = { "release", "--batch", "7", "--summary", "cut it" }
local LOCAL, REMOTE = "local", "remote"
local ALL_GATES = "build,lint,nixcheck,test"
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
    "lib/pomb/syncgate.luau",
    "lib/pomb/vcs.luau",
    "helpers/bump_version.luau",
    "helpers/version_guard.luau",
}

local STUB_DEV = [[
case "$1" in -l) case "$2" in */release_gate.luau) echo "$PWD" >>'@dir@/gate_cwd.log';; esac; exec '@dev@' "$@";; esac
if [ "$1" = sync ]; then [ -z "$SYNC_DRIFT" ] || { echo "$SYNC_DRIFT"; exit 1; }; echo 'up to date'; exit 0; fi
case "$1" in lint|test|nixcheck|build) echo "dev: the gate $1 needs --remote before it" >&2; exit 64;; esac
[ "$1" != --remote ] || shift
echo "$1" >>'@dir@/gates.log'
[ ! -e '@dir@/repo/.dev/release.lock' ] || cat '@dir@/repo/.dev/release.lock' >>'@dir@/locked.log'
[ -z "$MOVE_MAIN" ] || git -C "$MOVE_MAIN" push -q origin HEAD:main
[ -z "$SLOW" ] || { echo "start $1" >>'@dir@/events.log'; sleep 1; echo "end $1" >>'@dir@/events.log'; }
[ "$1" != "$FAIL_GATE" ] || exit 1
[ "$1" != "$DRAIN_GATE" ] || [ "$(grep -c "^$1\$" '@dir@/gates.log')" -gt "${DRAIN_TIMES:-1}" ] || { echo 'Error: the hub is draining since 1m ago by agent:ci: deploy. Running jobs finish and nothing new starts until `ci fleet drain off`.'; exit 1; }
touch '@dir@/runs.jsonl'
printf '{"run":"run-%s","repo":"%s-0123","source":"local@%s","kind":"run","created_by":"%s","status":"passed"}\n' "$1" "$(basename "$PWD")" "$(git rev-parse HEAD | cut -c1-12)" "$DEV_AGENT" >>'@dir@/runs.jsonl'
echo 'Summary [1s] 1 tests run: 1 passed'
]]

local STUB_CI = [[
touch '@dir@/runs.jsonl'
jq -s '{protocol: 48, runs: .}' '@dir@/runs.jsonl'
]]

local STUB_GUARD = [[
[ "$1" != push ] || shift
[ "$1" != -- ] || shift
exec git push "$@"
]]

local function manifest(version)
    return ('[package]\nname = "pomb"\nversion = "%s"\nedition = "2024"\n'):format(version)
end

local function lock(version)
    return ('[[package]]\nname = "other"\nversion = "9.9.9"\n\n[[package]]\nname = "pomb"\nversion = "%s"\n'):format(
        version
    )
end

local git = gitenv.git

local function stub(dir, name, body)
    local path = dir .. "/bin/" .. name
    local text = body:gsub("@(%w+)@", { dir = dir, dev = runtime.exe })
    assert(fs.write(path, "#!/bin/sh\n" .. text))
    assert(devos.run({ "chmod", "755", path }) == 0)
end

local function commit_version(repo, version, message)
    assert(fs.write(repo .. "/Cargo.toml", manifest(version)))
    assert(fs.write(repo .. "/Cargo.lock", lock(version)))
    git(repo, "add", "Cargo.toml", "Cargo.lock")
    git(repo, "commit", "-q", "-m", message)
end

local function commit_card(repo, name)
    assert(fs.write(repo .. "/" .. name, "card\n"))
    git(repo, "add", name)
    git(repo, "commit", "-q", "-m", "Add " .. name)
end

local function fixture(tagged, current, cards, kind)
    local dir = assert(fs.realpath(testenv.tempdir()))
    local repo = dir .. "/repo"
    git(dir, "init", "-q", "--bare", "-b", "main", "remote.git")
    git(dir, "init", "-q", "-b", "main", "repo")
    git(repo, "remote", "add", "origin", dir .. "/remote.git")
    for _, file in ipairs(FILES) do
        local to = repo .. "/.dev/" .. file
        assert(fs.mkdir(fs.dirname(to), { parents = true }))
        assert(fs.write(to, assert(fs.read(ROOT .. "/.dev/" .. file))))
    end
    assert(fs.write(repo .. "/.luaurc", assert(fs.read(ROOT .. "/.luaurc"))))
    git(repo, "add", "-f", ".dev", ".luaurc")
    git(repo, "commit", "-q", "-m", "Add dev commands")
    commit_version(repo, tagged, "Release batch-1: first")
    git(repo, "tag", "-a", "v" .. tagged, "-m", "release")
    for n = 0, cards - 1 do
        commit_card(repo, "card" .. n)
    end
    if current ~= tagged then
        commit_version(repo, current, "Change the version by hand")
    end
    git(repo, "push", "-q", "origin", "main", "--tags")
    assert(fs.write(repo .. "/.git/info/exclude", ".dev/\n"))
    assert(fs.mkdir(dir .. "/bin"))
    stub(dir, "dev", STUB_DEV)
    stub(dir, "ci", STUB_CI)
    stub(dir, "jj-git-guard", STUB_GUARD)
    stub(dir, "nix", "echo sha256-stubhash\n")
    if kind == jjenv.Kind.JJ then
        git(repo, "remote", "rename", "origin", "gerrit")
        jjenv.install(repo)
    end
    return { dir = dir, repo = repo, remote = dir .. "/remote.git", kind = kind }
end

local function release(fix, args, env)
    local path = fix.dir .. "/bin:" .. devos.getenv("PATH")
    if fix.kind == jjenv.Kind.JJ then
        path = fix.repo .. "/bin:" .. path
    end
    local vars = { TMPDIR = fix.dir, PATH = path }
    for name, value in pairs(env or {}) do
        vars[name] = value
    end
    return testenv.command(fix.repo, args, { env = vars })
end

local function remote_ref(fix, spec)
    return git(fix.remote, "rev-parse", spec)
end

local function gates(fix)
    local found = {}
    for line in (fs.read(fix.dir .. "/gates.log") or ""):gmatch("[^\n]+") do
        found[#found + 1] = line
    end
    table.sort(found)
    return table.concat(found, ",")
end

local function with(list, ...)
    local joined = {}
    for i, item in ipairs(list) do
        joined[i] = item
    end
    for _, word in ipairs({ ... }) do
        joined[#joined + 1] = word
    end
    return joined
end

local function tags(repo)
    return table.concat(
        (function()
            local found = {}
            for line in git(repo, "tag", "-l"):gmatch("[^\n]+") do
                found[#found + 1] = line
            end
            return found
        end)(),
        ","
    )
end

local function done(fix)
    fs.remove(fix.dir, { recursive = true })
end

local function lock_path(fix)
    return fix.repo .. "/.dev/release.lock"
end

local function locked_gates(fix)
    local found = 0
    for line in (fs.read(fix.dir .. "/locked.log") or ""):gmatch("[^\n]+") do
        if line:find("^batch=7 pid=%d+$") then
            found = found + 1
        end
    end
    return found
end

local function dead_pid()
    local out = devos.capture({ "sh", "-c", "echo $$" })
    return tonumber(out)
end

jjenv.case("release should commit only the version bump on the remote main", function(kind)
    local fix = fixture("0.5.85", "0.5.85", 2, kind)
    local card_head = remote_ref(fix, "main")
    local out, code, err = release(fix, RELEASE)
    t.eq(code, 0, err)
    local head = remote_ref(fix, "main")
    t.eq(remote_ref(fix, "main~1"), card_head)
    t.eq(git(fix.remote, "log", "-1", "--format=%s", "main"), "Release batch-7: cut it")
    t.eq(git(fix.remote, "diff", "--name-only", "main~1", "main"), "Cargo.lock\nCargo.toml")
    t.ok(git(fix.remote, "show", "main:Cargo.toml"):find('version = "0.5.86"', 1, true))
    t.eq(gates(fix), ALL_GATES)
    t.ok(out:find("Pomb sha: " .. head, 1, true), out)
    t.ok(out:find("sha256-stubhash", 1, true), out)
    local calls = table.concat(jjenv.calls(fix.repo, "jj"), "\n")
    t.eq(calls:find("tag list", 1, true) ~= nil, kind == jjenv.Kind.JJ)
    done(fix)
end)

jjenv.case("release should refuse when main has no commit since the last tag", function(kind)
    local fix = fixture("0.5.85", "0.5.85", 0, kind)
    local before = remote_ref(fix, "main")
    local _, code, err = release(fix, RELEASE)
    t.ok(code ~= 0)
    t.ok(err:find("no commit since v0.5.85", 1, true), err)
    t.eq(gates(fix), "")
    t.eq(remote_ref(fix, "main"), before)
    done(fix)
end)

jjenv.case("release should refuse before any gate when the dev commands are behind", function(kind)
    local fix = fixture("0.5.85", "0.5.85", 1, kind)
    local before = remote_ref(fix, "main")
    local drift = "This project is behind the lint templates"
    local _, code, err = release(fix, RELEASE, { SYNC_DRIFT = drift })
    t.ok(code ~= 0)
    t.ok(err:find("sync-rev", 1, true), err)
    t.eq(gates(fix), "")
    t.eq(remote_ref(fix, "main"), before)
    done(fix)
end)

jjenv.case("release should refuse a version equal to the last tag", function(kind)
    local fix = fixture("0.5.85", "0.5.84", 1, kind)
    local before = remote_ref(fix, "main")
    local _, code, err = release(fix, RELEASE)
    t.ok(code ~= 0)
    t.ok(err:find("equals the base version 0.5.85", 1, true), err)
    t.eq(gates(fix), "")
    t.eq(remote_ref(fix, "main"), before)
    done(fix)
end)

t.test("release should stop before the push when a gate fails", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local before = remote_ref(fix, "main")
    local _, code, err = release(fix, RELEASE, { FAIL_GATE = "test" })
    t.ok(code ~= 0)
    t.ok(err:find("dev --remote test", 1, true), err)
    t.eq(gates(fix), ALL_GATES)
    t.eq(remote_ref(fix, "main"), before)
    done(fix)
end)

t.test("release should retry a gate refused by a drain", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local out, code, err = release(
        fix,
        RELEASE,
        { DRAIN_GATE = "test", POMB_DRAIN_INTERVAL = "1", POMB_DRAIN_BOUND = "5" }
    )
    t.eq(code, 0, err)
    t.eq(gates(fix), "build,lint,nixcheck,test,test")
    t.ok(out:find("Running dev --remote test.", 1, true), out)
    t.ok(
        out:find(
            "The dev --remote test run waits 1 seconds because the ci hub is draining.",
            1,
            true
        ),
        out
    )
    done(fix)
end)

t.test("release should abort on a plain gate failure without retry", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code, err = release(
        fix,
        RELEASE,
        { FAIL_GATE = "test", POMB_DRAIN_INTERVAL = "1", POMB_DRAIN_BOUND = "5" }
    )
    t.ok(code ~= 0)
    t.ok(err:find("dev --remote test did not pass", 1, true), err)
    t.eq(gates(fix), ALL_GATES)
    done(fix)
end)

t.test("release should abort naming the drain when it outlasts the wait bound", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local before = remote_ref(fix, "main")
    local _, code, err = release(fix, RELEASE, {
        DRAIN_GATE = "test",
        DRAIN_TIMES = "99",
        POMB_DRAIN_INTERVAL = "1",
        POMB_DRAIN_BOUND = "2",
    })
    t.ok(code ~= 0)
    t.ok(err:find("still draining after 2 seconds, so dev --remote test did not run", 1, true), err)
    t.eq(gates(fix), "build,lint,nixcheck,test,test,test")
    t.eq(remote_ref(fix, "main"), before)
    done(fix)
end)

jjenv.case(
    "release dry run should skip the push and hash only should print the block",
    function(kind)
        local fix = fixture("0.5.85", "0.5.85", 1, kind)
        local before = remote_ref(fix, "main")
        local dry, code, err = release(fix, with(RELEASE, "--dry-run"))
        t.eq(code, 0, err)
        t.ok(dry:find("Dry run, not pushed.", 1, true), dry)
        t.ok(not dry:find("homelab request", 1, true))
        t.eq(gates(fix), ALL_GATES)
        t.eq(remote_ref(fix, "main"), before)
        local out
        out, code, err = release(fix, { "release", "--hash-only", before, "--env", "KEY=VALUE" })
        t.eq(code, 0, err)
        t.ok(out:find("Pomb sha: " .. before, 1, true), out)
        t.ok(out:find("nix hash:     sha256-stubhash", 1, true), out)
        t.ok(out:find("  KEY=VALUE", 1, true), out)
        done(fix)
    end
)

t.test("release should exit 2 for a commit argument", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code = release(fix, { "release", "HEAD", "--batch", "7", "--summary", "cut it" })
    t.eq(code, 2)
    t.eq(gates(fix), "")
    done(fix)
end)

t.test("release should refuse to push when main moved during the gates", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    git(fix.dir, "clone", "-q", "-b", "main", fix.remote, "rival")
    local rival = fix.dir .. "/rival"
    commit_card(rival, "late")
    local _, code, err = release(fix, RELEASE, { MOVE_MAIN = rival })
    t.ok(code ~= 0)
    t.ok(err:find("moved past", 1, true), err)
    t.eq(remote_ref(fix, "main"), git(rival, "rev-parse", "HEAD"))
    done(fix)
end)

t.test("release should tag batch and version at the pushed sha", function()
    local fix = fixture("0.5.85", "0.5.85", 2)
    local _, code, err = release(fix, RELEASE)
    t.eq(code, 0, err)
    local head = remote_ref(fix, "main")
    t.eq(remote_ref(fix, "refs/tags/batch-7^{commit}"), head)
    t.eq(remote_ref(fix, "refs/tags/v0.5.86^{commit}"), head)
    done(fix)
end)

t.test("release should not tag on a dry run", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code, err = release(fix, with(RELEASE, "--dry-run"))
    t.eq(code, 0, err)
    t.eq(tags(fix.remote), "v0.5.85")
    t.eq(tags(fix.repo), "v0.5.85")
    done(fix)
end)

t.test("release should print the tag rerun command when the tag push fails", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local hook = fix.remote .. "/hooks/pre-receive"
    assert(
        fs.write(
            hook,
            '#!/bin/sh\nwhile read o n r; do [ "$r" != refs/tags/batch-7 ] || exit 1; done\n'
        )
    )
    assert(devos.run({ "chmod", "755", hook }) == 0)
    local _, code, err = release(fix, RELEASE)
    t.ok(code ~= 0)
    local head = remote_ref(fix, "main")
    t.ok(err:find("dev -l .dev/helpers/push_tag.luau batch-7 " .. head, 1, true), err)
    t.eq(git(fix.repo, "tag", "-l", "batch-7"), "")
    t.eq(git(fix.remote, "tag", "-l", "batch-7"), "")
    t.eq(remote_ref(fix, "refs/tags/v0.5.86^{commit}"), head)
    done(fix)
end)

t.test(
    "release should print the version tag rerun command when only that tag push fails",
    function()
        local fix = fixture("0.5.85", "0.5.85", 1)
        local hook = fix.remote .. "/hooks/pre-receive"
        assert(
            fs.write(
                hook,
                '#!/bin/sh\nwhile read o n r; do [ "$r" != refs/tags/v0.5.86 ] || exit 1; done\n'
            )
        )
        assert(devos.run({ "chmod", "755", hook }) == 0)
        local out, code, err = release(fix, RELEASE)
        t.ok(code ~= 0)
        local head = remote_ref(fix, "main")
        t.ok(err:find("Rerun: dev -l .dev/helpers/push_tag.luau v0.5.86 " .. head, 1, true), err)
        t.ok(not err:find("push_tag.luau batch-7", 1, true), err)
        t.eq(remote_ref(fix, "refs/tags/batch-7^{commit}"), head)
        t.ok(not out:find("homelab request", 1, true), out)
        done(fix)
    end
)

local function refuse_existing_tag(opts)
    local fix = fixture("0.5.85", "0.5.85", 1)
    local before = remote_ref(fix, "main")
    local dir = opts.on == LOCAL and fix.repo or fix.remote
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
    t.ok(code ~= 0)
    t.ok(err:find("Tag " .. opts.tag .. " already exists", 1, true), err)
    t.eq(gates(fix), "")
    t.eq(remote_ref(fix, "main"), before)
    done(fix)
end

t.test("release should refuse a batch tag that exists locally before the push", function()
    refuse_existing_tag({ tag = "batch-7", on = LOCAL })
end)

t.test("release should refuse a batch tag that exists on the remote before the push", function()
    refuse_existing_tag({ tag = "batch-7", on = REMOTE })
end)

t.test("release should refuse a version tag that exists locally before the push", function()
    refuse_existing_tag({ tag = "v0.5.86", on = LOCAL })
end)

t.test("release should refuse a version tag that exists on the remote before the push", function()
    refuse_existing_tag({ tag = "v0.5.86", on = REMOTE })
end)

t.test("release should print the block after both tags are pushed", function()
    local fix = fixture("0.5.85", "0.5.85", 2)
    local out, code, err = release(fix, RELEASE)
    t.eq(code, 0, err)
    local head = remote_ref(fix, "main")
    t.eq(remote_ref(fix, "refs/tags/batch-7^{commit}"), head)
    t.eq(remote_ref(fix, "refs/tags/v0.5.86^{commit}"), head)
    t.ok(out:find("homelab request", 1, true), out)
    t.ok(out:find("Pomb sha: " .. head, 1, true), out)
    t.ok(out:find("batch:        7", 1, true), out)
    done(fix)
end)

t.test("release should hold the release lock while its gates run", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code, err = release(fix, RELEASE)
    t.eq(code, 0, err)
    t.eq(locked_gates(fix), 4)
    t.ok(not fs.exists(lock_path(fix)))
    done(fix)
end)

t.test("release should clear the release lock when a gate aborts it", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code = release(fix, RELEASE, { FAIL_GATE = "test" })
    t.ok(code ~= 0)
    t.eq(locked_gates(fix), 4)
    t.ok(not fs.exists(lock_path(fix)))
    done(fix)
end)

t.test("release should clear the release lock after a dry run", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code, err = release(fix, with(RELEASE, "--dry-run"))
    t.eq(code, 0, err)
    t.eq(locked_gates(fix), 4)
    t.ok(not fs.exists(lock_path(fix)))
    done(fix)
end)

t.test("release should refuse while a live release holds the release lock", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    assert(fs.write(lock_path(fix), ("batch=6 pid=%d\n"):format(devos.getpid())))
    local _, code, err = release(fix, RELEASE)
    t.ok(code ~= 0)
    t.ok(err:find("Release batch 6", 1, true), err)
    t.eq(gates(fix), "")
    done(fix)
end)

t.test("release should take over a stale release lock from a dead process", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    assert(fs.write(lock_path(fix), ("batch=6 pid=%d\n"):format(dead_pid())))
    local _, code, err = release(fix, RELEASE)
    t.eq(code, 0, err)
    t.eq(locked_gates(fix), 4)
    t.ok(not fs.exists(lock_path(fix)))
    done(fix)
end)

local function lines(path)
    local found = {}
    for line in (fs.read(path) or ""):gmatch("[^\n]+") do
        found[#found + 1] = line
    end
    return found
end

local function events(fix)
    return lines(fix.dir .. "/events.log")
end

local function first_end(list)
    for i, line in ipairs(list) do
        if line:find("^end ") then
            return i
        end
    end
    return #list + 1
end

local function count_of(list, text)
    local found = 0
    for _, item in ipairs(list) do
        if item == text then
            found = found + 1
        end
    end
    return found
end

t.test("release should run the gates in parallel", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code, err = release(fix, RELEASE, { SLOW = "1" })
    t.eq(code, 0, err)
    local list = events(fix)
    t.eq(#list, 8)
    t.eq(first_end(list), 5)
    done(fix)
end)

t.test("release should run each gate on its own gate worktree", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code, err = release(fix, RELEASE)
    t.eq(code, 0, err)
    local repos = {}
    for i, line in ipairs(lines(fix.dir .. "/runs.jsonl")) do
        repos[i] = line:match('"repo":"([^"]+)"')
    end
    table.sort(repos)
    t.eq(
        table.concat(repos, ","),
        "gate-7-build-0123,gate-7-lint-0123,gate-7-nixcheck-0123,gate-7-test-0123"
    )
    t.ok(not fs.exists(fix.repo .. "/.dev/worktrees/gate-7-lint"))
    done(fix)
end)

t.test("release should start each gate job in its own gate worktree", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code, err = release(fix, RELEASE)
    t.eq(code, 0, err)
    local dirs = lines(fix.dir .. "/gate_cwd.log")
    table.sort(dirs)
    local want = {}
    for i, gate in ipairs({ "build", "lint", "nixcheck", "test" }) do
        want[i] = ("%s/.dev/worktrees/gate-7-%s"):format(fix.repo, gate)
    end
    t.eq(table.concat(dirs, ","), table.concat(want, ","))
    done(fix)
end)

t.test("release should wait out the other gates when one fails", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local before = remote_ref(fix, "main")
    local _, code, err = release(fix, RELEASE, { FAIL_GATE = "lint", SLOW = "1" })
    t.ok(code ~= 0)
    t.ok(err:find("dev --remote lint did not pass", 1, true), err)
    t.eq(#events(fix), 8)
    t.eq(remote_ref(fix, "main"), before)
    done(fix)
end)

t.test("release should retry only the drained gate", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local _, code, err = release(
        fix,
        RELEASE,
        { DRAIN_GATE = "nixcheck", POMB_DRAIN_INTERVAL = "1", POMB_DRAIN_BOUND = "5" }
    )
    t.eq(code, 0, err)
    local list = lines(fix.dir .. "/gates.log")
    t.eq(count_of(list, "nixcheck"), 2)
    t.eq(count_of(list, "lint"), 1)
    t.eq(count_of(list, "test"), 1)
    t.eq(count_of(list, "build"), 1)
    done(fix)
end)

t.test("release should hold the release lock until the push", function()
    local fix = fixture("0.5.85", "0.5.85", 1)
    local hook = fix.remote .. "/hooks/pre-receive"
    local note = fix.dir .. "/push-lock.log"
    assert(
        fs.write(
            hook,
            ("#!/bin/sh\nwhile read o n r; do [ \"$r\" != refs/heads/main ] || [ ! -e '%s' ] || echo held >>'%s'; done\n"):format(
                lock_path(fix),
                note
            )
        )
    )
    assert(devos.run({ "chmod", "755", hook }) == 0)
    local _, code, err = release(fix, RELEASE)
    t.eq(code, 0, err)
    t.eq(fs.read(note), "held\n")
    t.ok(not fs.exists(lock_path(fix)))
    done(fix)
end)
