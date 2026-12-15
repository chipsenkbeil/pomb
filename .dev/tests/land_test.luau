--!nonstrict
-- Strict fails on untyped parameters and string? results of fs and env reads: add Luau types to the signatures and narrow the optionals, then switch to --!strict
local dev_board = require("@dev/board")
local board_check = require("@dev/board/check")
local board_review = require("@dev/board/review")
local devos = require("@dev/os")
local fs = require("@dev/fs")
local json = require("@dev/json")
local runtime = require("@dev/runtime")
local scm = require("@dev/scm")
local t = require("@dev/testing")
local testenv = require("@dev/testenv")
local gitenv = require("@lib/pomb/gitenv")
local testkit = require("@lib/pomb/testkit")

local ROOT = testkit.root

devos.defaults.env = gitenv.env

local CARD = ""
local BOARD = "land"
local LINT, TEST = "dev --remote lint", "dev --remote test"
local COMMANDS = {
    "commands/land.luau",
    "helpers/gate.luau",
    "helpers/push_main.luau",
    "helpers/push_tag.luau",
    "lib/pomb/cargo.luau",
    "lib/pomb/drain.luau",
    "lib/pomb/forge.luau",
    "lib/pomb/lock.luau",
    "lib/pomb/syncgate.luau",
    "lib/pomb/vcs.luau",
}

local STUB_DEV = [[
case "$1" in -l) exec '@dev@' "$@";; esac
if [ "$1" = sync ]; then [ -z "$SYNC_DRIFT" ] || { echo "$SYNC_DRIFT"; exit 1; }; echo 'up to date'; exit 0; fi
case "$1" in lint|test|nixcheck|build) echo "dev: the gate $1 needs --remote before it" >&2; exit 64;; esac
[ "$1" != --remote ] || shift
[ "$1" != ws ] || exec '@dir@/bin/ws-stub' "$@"
if [ "$1" = board ] && [ "$2" = ls ]; then [ -e '@dir@/fail-show' ] && exit 1; case ",$(cat '@dir@/labels' 2>/dev/null)," in *,standalone-ok,*) printf '@card@  Ready  1 Pomodoro  name\n';; *) echo 'No cards.';; esac; exit 0; fi
if [ "$1" = board ] && [ "$2" = show ] && [ -e '@dir@/move-on-show' ]; then
g='@dir@/remote.git'
c=$(git --git-dir="$g" commit-tree -p main -m moved "$(git --git-dir="$g" rev-parse 'main^{tree}')")
git --git-dir="$g" update-ref refs/heads/main "$c"
rm '@dir@/move-on-show'
fi
if [ "$1" = board ] && [ "$2" = show ]; then [ -e '@dir@/fail-show' ] && exit 1; printf 'abc123  Ready  1 Pomodoro  -  name\n'; cat '@dir@/check-note' 2>/dev/null; cat '@dir@/reviews' 2>/dev/null; exit 0; fi
if [ "$1" = board ] && [ "$2" = note ] && [ "$(cat '@dir@/note-fails' 2>/dev/null || echo 0)" -gt 0 ]; then
echo $(($(cat '@dir@/note-fails') - 1)) >'@dir@/note-fails'
echo "$*" >>'@dir@/note-failures'
echo 'dev: Pomb answered 502' >&2
exit 1
fi
if [ "$1" = board ] && [ "$2" = note ] && [ -e '@dir@/note-warns' ]; then echo 'dev: card prose holds a hex id or hash' >&2; fi
if [ "$1" = board ]; then echo "$*" >>'@dir@/notes'; echo "${DEV_CI_PRIORITY:-unset}" >>'@dir@/board-priority'; exit 0; fi
touch '@dir@/runs.jsonl'
echo "$1" >>'@dir@/calls'
echo "$1 $(cat '@dir@/work/.dev/land.lock' 2>/dev/null)" >>'@dir@/gate-locks'
echo "$1 ${DEV_CI_PRIORITY:-unset}" >>'@dir@/priority'
if [ -e '@dir@/drain-'"$1" ] && [ "$(cat '@dir@/drain-'"$1")" -gt 0 ]; then
echo $(($(cat '@dir@/drain-'"$1") - 1)) >'@dir@/drain-'"$1"
if [ -e '@dir@/drain-text' ]; then cat '@dir@/drain-text'; else echo 'The hub is draining since 1m ago by agent:ci: deploy. Running jobs finish and nothing new starts until `ci fleet drain off`.'; fi
exit 1
fi
if [ "$1" = lint ] && [ -e '@dir@/lock-on-lint' ]; then
printf 'batch=9 pid=%s\n' "$(cat '@dir@/lock-on-lint')" >'@dir@/work/.dev/release.lock'
rm '@dir@/lock-on-lint'
fi
if [ "$1" = lint ] && [ -e '@dir@/move-on-lint' ]; then
g='@dir@/remote.git'
c=$(git --git-dir="$g" commit-tree -p main -m moved "$(git --git-dir="$g" rev-parse 'main^{tree}')")
git --git-dir="$g" update-ref refs/heads/main "$c"
rm '@dir@/move-on-lint'
fi
if [ -e '@dir@/gate-sleep' ]; then sleep "$(cat '@dir@/gate-sleep')"; fi
status=passed
code=0
if [ -e '@dir@/fail-'"$1" ]; then status=failed; code=1; fi
printf '{"run":"r%s","repo":"%s-0123456789abcdef","source":"local@%s","created_by":"%s","status":"%s"}\n' "$(wc -l <'@dir@/runs.jsonl' | tr -d ' ')" "$(basename "$PWD")" "$(git rev-parse HEAD | cut -c1-12)" "$DEV_AGENT" "$status" >>'@dir@/runs.jsonl'
exit $code
]]

local STUB_WS = table.concat({
    "echo \"$*\" >>'@dir@/wscalls'",
    "if [ \"$2\" = ls ]; then cat '@dir@/ws-list' 2>/dev/null; exit 0; fi",
    "if [ -e '@dir@/ws-refuse' ]; then",
    "echo 'The folder holds changes that are in no commit.'",
    "exit 1",
    "fi",
    [[rm -rf "$(awk -F'\t' -v n="$3" '$1 == n { print $2 }' '@dir@/ws-list')"]],
    'echo "Moved $3 to the trash."',
    "",
}, "\n")

local STUB_CI = [[
if [ "$1 $2 $3" = 'fleet drain --json' ]; then
echo drain >>'@dir@/drain-asks'
[ ! -e '@dir@/drain-unreadable' ] || { echo 'not json'; exit 0; }
n=$(cat '@dir@/hub-drain' 2>/dev/null || echo 0)
if [ "$n" -gt 0 ]; then
echo $((n - 1)) >'@dir@/hub-drain'
echo '{"hub":{"draining":true},"targets":[]}'
else
echo '{"hub":{"draining":false},"targets":[]}'
fi
exit 0
fi
touch '@dir@/runs.jsonl'
jq -s '{runs: .}' '@dir@/runs.jsonl'
]]

local STUB_JJ = table.concat({
    [[[ "$1" != root ] || exit 1]],
    [[case " $* " in *" git remote list "*) cat '@dir@/jj-remotes' 2>/dev/null || echo "origin x"; exit 0;; *" git root "*) echo "@dir@/work/.git"; exit 0;; esac]],
    [[echo "$*" >>'@dir@/jjcalls']],
    [[[ "$1" = --no-pager ] && shift]],
    [[case " $* " in *" log "*) cat '@dir@/jj-trailer' 2>/dev/null || exit 1; exit 0;; esac]],
    [[if [ "$1 $2" = 'workspace list' ]; then cat '@dir@/workspaces' 2>/dev/null; fi]],
    [[if [ "$1 $2" = 'bookmark list' ]; then cat '@dir@/bookmarks' 2>/dev/null; fi]],
    "exit 0",
    "",
}, "\n")

local STUB_GUARD = [[
echo "$*" >>'@dir@/pushes'
if [ -e '@dir@/fail-push' ]; then echo 'remote: denied' >&2; exit 1; fi
n=$(cat '@dir@/refuse' 2>/dev/null || echo 0)
if [ "$n" -gt 0 ]; then
echo $((n - 1)) >'@dir@/refuse'
g='@dir@/remote.git'
c=$(git --git-dir="$g" commit-tree -p main -m moved "$(git --git-dir="$g" rev-parse 'main^{tree}')")
git --git-dir="$g" update-ref refs/heads/main "$c"
echo '! [rejected] main -> main (fetch first)' >&2
exit 1
fi
shift 2
exec git push "$@"
]]

local function manifest(version)
    return ('[package]\nname = "pomb"\nversion = "%s"\n'):format(version)
end

local function lock(version)
    return ('[[package]]\nname = "pomb"\nversion = "%s"\n'):format(version)
end

local git = gitenv.git

local function git_ok(dir, ...)
    return devos.run({ "git", "-C", dir, ... }, { stdout = "null", stderr = "null" }) == 0
end

local function stub(dir, name, body)
    local path = dir .. "/bin/" .. name
    local text = body:gsub("@(%w+)@", { dir = dir, dev = runtime.exe, card = CARD })
    assert(fs.write(path, "#!/bin/sh\n" .. text))
    assert(devos.run({ "chmod", "755", path }) == 0)
end

local function home_env(dir)
    return {
        HOME = dir,
        XDG_CONFIG_HOME = dir .. "/config",
        XDG_STATE_HOME = dir .. "/state",
        DEV_AGENT = "pomb/lander",
        DEV_BOARD_TOKEN = "",
        DEV_SELF = runtime.exe,
    }
end

local function board_card(fix)
    for name, value in pairs(home_env(fix.dir)) do
        devos.setenv(name, value)
    end
    local found = assert(dev_board.find(scm.workspace(fix.work)))
    return found, assert(found:find_card(fix.card))
end

local function board_dev(fix, words)
    local argv = { runtime.exe, table.unpack(words) }
    local out, code =
        devos.capture(argv, { cwd = fix.work, env = home_env(fix.dir), stderr = "stdout" })
    assert(code == 0, out)
    return out
end

local function board_comments(fix)
    local found, card = board_card(fix)
    local bodies = {}
    for _, comment in ipairs(assert(found.backend:comments(card.card.id))) do
        bodies[#bodies + 1] = comment.body
    end
    return bodies
end

local function board_note(fix, body)
    if fix.mirror then
        local found, card = board_card(fix)
        assert(found.backend:note(card.card.id, body))
    end
end

local function make_board(fix)
    assert(fs.mkdir(fix.dir .. "/config/dev", { parents = true }))
    assert(fs.write(fix.dir .. "/config/dev/config.toml", ""))
    board_dev(fix, { "board", "init" })
    local added = board_dev(fix, {
        "board",
        "add",
        "Land",
        "--problem",
        "x",
        "--change",
        "x",
        "--out-of-scope",
        "y",
        "--size",
        "1",
        "--column",
        "verify",
        "--done-when",
        "It works",
    })
    local id = assert(added:match("added (%x+)"), added)
    fix.card = id:sub(1, 8)
    CARD = fix.card
    board_dev(fix, { "board", "outcome", id, "--tick", "1", "--as", "verifier" })
    local found, card = board_card(fix)
    assert(found.backend:set_checks(card.card.id, { LINT, TEST }))
end

local function fixture()
    local dir = assert(fs.realpath(testenv.tempdir()))
    local work = dir .. "/work"
    git(dir, "init", "-q", "--bare", "remote.git")
    git(dir, "clone", "-q", "remote.git", "work")
    git(work, "checkout", "-q", "-b", "main")
    assert(fs.mkdir(work .. "/.dev", { parents = true }))
    assert(
        fs.write(
            work .. "/.dev/config.toml",
            ('[board]\nbackend = "local"\nname = "%s"\n'):format(BOARD)
        )
    )
    assert(fs.write(work .. "/Cargo.toml", manifest("1.0.0")))
    assert(fs.write(work .. "/Cargo.lock", lock("1.0.0")))
    for _, command in ipairs(COMMANDS) do
        local to = work .. "/.dev/" .. command
        assert(fs.mkdir(fs.dirname(to), { parents = true }))
        assert(fs.write(to, assert(fs.read(ROOT .. "/.dev/" .. command))))
    end
    assert(fs.write(work .. "/.luaurc", assert(fs.read(ROOT .. "/.luaurc"))))
    git(work, "add", "-f", ".")
    git(work, "commit", "-q", "-m", "base")
    git(work, "push", "-q", "origin", "main")
    assert(fs.mkdir(dir .. "/bin"))
    stub(dir, "ci", STUB_CI)
    stub(dir, "jj", STUB_JJ)
    stub(dir, "jj-git-guard", STUB_GUARD)
    local fix = { dir = dir, work = work, remote = dir .. "/remote.git", name = "origin" }
    make_board(fix)
    stub(dir, "dev", STUB_DEV)
    stub(dir, "ws-stub", STUB_WS)
    fix.mirror = true
    return fix
end

local function lines(fix, name)
    local text = fs.read(fix.dir .. "/" .. name) or ""
    local found = {}
    for line in text:gmatch("[^\n]+") do
        found[#found + 1] = line
    end
    return found
end

local function check_notes(fix, checks, records)
    local text = { "checks:" }
    for _, command in ipairs(checks) do
        text[#text + 1] = ("- %s"):format(command)
    end
    text[#text + 1] = ""
    for _, record in ipairs(records) do
        text[#text + 1] = ("2d2adabc  agents  status  -  2026-11-09 18:58  dev-check: commit=%s change=- mode=%s rows=%d sum=%s"):format(
            record.commit,
            record.mode or "run",
            #record.rows,
            record.sum or board_check.fingerprint(checks)
        )
        for i, result in ipairs(record.rows) do
            text[#text + 1] = ("%s%d %s %s %s"):format(
                (" "):rep(40),
                i,
                result,
                result == "pass" and "34b701" or "-",
                checks[i] or "dev --remote lint"
            )
        end
    end
    text[#text + 1] = ""
    assert(fs.write(fix.dir .. "/check-note", table.concat(text, "\n")))
end

local function check_note(fix, commit, rows, mode, checks)
    local commands, results = {}, {}
    for i, row in ipairs(rows) do
        results[i] = row[1]
        commands[i] = row[2]
    end
    check_notes(fix, checks or commands, { { commit = commit, mode = mode, rows = results } })
end

local PASSED = { { "pass", LINT }, { "pass", TEST } }

local function refuse_pushes(fix, count)
    assert(fs.write(fix.dir .. "/refuse", tostring(count)))
end

local function mark(fix, name)
    assert(fs.write(fix.dir .. "/" .. name, ""))
end

local function record_reviews(fix, commit, records, change)
    change = change or "-"
    local text = fs.read(fix.dir .. "/reviews") or ""
    for _, record in ipairs(records) do
        text ..= ("2d2adabc  %s  review  -  2026-11-09 18:58  dev-review: kind=%s by=pomb/reviewer/abc123/%s commit=%s change=%s%s verdict=clean\n"):format(
            record.who or "agents",
            record.kind,
            record.kind,
            commit,
            change,
            if record.of then " of=" .. record.of else ""
        )
        board_note(
            fix,
            board_review.record(
                record.kind,
                ("pomb/reviewer/%s/%s"):format(fix.card, record.kind),
                { commit = commit, change = change },
                "clean",
                record.of
            )
        )
    end
    assert(fs.write(fix.dir .. "/reviews", text))
end

local function record_clean_reviews_of(fix, commit, change)
    record_reviews(fix, commit, { { kind = "code" }, { kind = "style" } }, change)
end

local function record_clean_reviews(fix, commit)
    record_clean_reviews_of(fix, commit, "-")
end

local function candidate(fix, files, message, unreviewed, change)
    git(fix.work, "checkout", "-q", "-B", "card", fix.name .. "/main")
    for name, body in pairs(files) do
        assert(fs.mkdir(fs.dirname(fix.work .. "/" .. name), { parents = true }))
        assert(fs.write(fix.work .. "/" .. name, body))
        git(fix.work, "add", "--", name)
    end
    git(fix.work, "commit", "-q", "-m", message)
    local sha = git(fix.work, "rev-parse", "HEAD")
    git(fix.work, "checkout", "-q", "main")
    local rows = {}
    for i, command in ipairs({ LINT, TEST }) do
        rows[i] = { run = command, result = board_check.Result.PASS, run_id = "34b701" }
    end
    board_note(fix, board_check.record({ commit = sha, change = change or "-" }, rows, false))
    if not unreviewed then
        record_clean_reviews(fix, sha)
    end
    return sha
end

local function advance_remote_main(fix, name)
    git(fix.dir, "clone", "-q", "-b", "main", "remote.git", "other")
    local other = fix.dir .. "/other"
    assert(fs.write(other .. "/" .. name, "x"))
    git(other, "add", ".")
    git(other, "commit", "-q", "-m", "main moved on")
    git(other, "push", "-q", "origin", "HEAD:refs/heads/main")
end

local function land_env(fix, env)
    local vars = home_env(fix.dir)
    vars.TMPDIR = fix.dir
    vars.PATH = fix.dir .. "/bin:" .. devos.getenv("PATH")
    for name, value in pairs(env or {}) do
        vars[name] = value
    end
    return vars
end

local function land_in(fix, dir, argv, env)
    return testenv.command(dir, argv, { env = land_env(fix, env) })
end

local function land(fix, commit, env)
    return land_in(fix, fix.work, { "land", commit, "--card", CARD }, env)
end

local STUB_SLEEP = [=[
echo "$*" >>'@dir@/sleeps'
]=]

local STUB_TICK_SLEEP = [=[
echo "$*" >>'@dir@/sleeps'
n=$(cat '@dir@/sleeps-until-tick' 2>/dev/null || echo 0)
if [ "$n" -gt 1 ]; then echo $((n - 1)) >'@dir@/sleeps-until-tick'; fi
if [ "$n" -eq 1 ]; then
echo 0 >'@dir@/sleeps-until-tick'
'@dev@' board outcome '@card@' --tick 1 --as verifier
fi
]=]

local WAIT_ENV = { POMB_LAND_WAIT_INTERVAL = "0.2" }
local BOUND_ENV = { POMB_LAND_WAIT_INTERVAL = "0.2", POMB_LAND_WAIT_BOUND = "0.4" }
local POLL_SECS = 0.05
local MARKER_WAIT_SECS = 30
local LAND_WAIT_SECS = 60
local TERM_WAIT_SECS = 10
local LOCK_HOLD_SECS = 0.7
local TERM_EXIT = 143

local function lock_path(fix)
    return fix.work .. "/.dev/release.lock"
end

local function land_lock_path(fix)
    return fix.work .. "/.dev/land.lock"
end

local function hold_lock(fix, pid)
    assert(fs.write(lock_path(fix), ("batch=9 pid=%d\n"):format(pid)))
end

local function wait_until(ready, secs)
    for _ = 1, math.ceil(secs / POLL_SECS) do
        if ready() then
            return true
        end
        devos.nap(POLL_SECS)
    end
    return ready()
end

local function land_output(fix)
    return fs.read(fix.dir .. "/land-out") or ""
end

local function land_spawn(fix, commit, env)
    return assert(devos.spawn({ runtime.exe, "land", commit, "--card", CARD }, {
        cwd = fix.work,
        env = land_env(fix, env),
        stdout = fix.dir .. "/land-out",
        stderr = fix.dir .. "/land-err",
    }))
end

local function land_waiting(fix, proc, marker)
    local seen = wait_until(function()
        return land_output(fix):find(marker, 1, true) ~= nil
    end, MARKER_WAIT_SECS)
    if not seen then
        proc:kill()
    end
    t.ok(seen, land_output(fix))
end

local function land_released(fix, commit, env, marker, release)
    local proc = land_spawn(fix, commit, env)
    land_waiting(fix, proc, marker)
    release()
    local code = proc:wait(LAND_WAIT_SECS)
    if code == nil then
        proc:kill()
    end
    return land_output(fix), code, fs.read(fix.dir .. "/land-err") or ""
end

local function dead_pid()
    local out = devos.capture({ "sh", "-c", "echo $$" })
    return tonumber(out)
end

local function remote_main(fix)
    return git(fix.remote, "rev-parse", "refs/heads/main")
end

local function show(fix, spec)
    return git(fix.remote, "show", spec)
end

local function card_worktree(fix, name, branch)
    local path = fix.work .. "/.dev/worktrees/" .. name
    git(fix.work, "worktree", "add", "-q", path, branch)
    return path
end

local function jj_repo(fix, workspaces, bookmarks)
    assert(fs.mkdir(fix.work .. "/.jj"))
    local rows = {}
    for _, row in ipairs(workspaces) do
        rows[#rows + 1] = row[1] .. " " .. row[2] .. "\n"
    end
    assert(fs.write(fix.dir .. "/workspaces", table.concat(rows)))
    assert(fs.write(fix.dir .. "/bookmarks", table.concat(bookmarks, "\n") .. "\n"))
end

local function candidate_with_refused_pushes(refusals)
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    refuse_pushes(fix, refusals)
    return fix, cand
end

local function done(fix)
    fs.remove(fix.dir, { recursive = true })
end

local function gerrit_fixture()
    local fix = fixture()
    fix.name = "gerrit"
    git(fix.work, "remote", "rename", "origin", fix.name)
    return fix
end

local function change_ids(fix)
    local body = git(fix.remote, "log", "-1", "--format=%B", "refs/heads/main")
    local found = {}
    for id in body:gmatch("Change%-Id: (I%x+)") do
        found[#found + 1] = id
    end
    return found
end

local function eq_list(got, want)
    t.eq(table.concat(got, ","), table.concat(want, ","))
end

local function contains(list, value)
    for _, item in ipairs(list) do
        if item == value then
            return true
        end
    end
    return false
end

t.test("land pushes the commit onto current main after lint and test pass", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    advance_remote_main(fix, "other.txt")
    local moved = remote_main(fix)
    local out, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.eq(git(fix.remote, "rev-parse", "refs/heads/main^"), moved)
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    t.eq(show(fix, "refs/heads/main:other.txt"), "x")
    eq_list(lines(fix, "calls"), { "lint", "test" })
    t.ok(out:find("Landed " .. remote_main(fix) .. ".", 1, true), out)
    t.ok(not fs.exists(fix.work .. "/.dev/worktrees/land-" .. CARD))
    done(fix)
end)

t.test("land hides the note prose warning", function()
    local fix = fixture()
    mark(fix, "note-warns")
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.ok(not err:find("hex id", 1, true), err)
    done(fix)
end)

t.test("land runs lint before test and stops at the first failure", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    mark(fix, "fail-lint")
    local before = remote_main(fix)
    local out, code, err = land(fix, cand)
    t.ok(code ~= 0)
    t.ok(out:find("Running dev --remote lint.", 1, true), out)
    t.ok(err:find("The dev --remote lint gate did not pass on this worktree", 1, true), err)
    eq_list(lines(fix, "calls"), { "lint" })
    t.eq(remote_main(fix), before)
    done(fix)
end)

t.test("land refuses a commit with an attribution trailer before any gate", function()
    local fix = fixture()
    local cand =
        candidate(fix, { ["feature.txt"] = "feature" }, "add feature\n\nClaude-Session: abc123")
    local before = remote_main(fix)
    local _, code, err = land(fix, cand)
    t.ok(code ~= 0)
    t.ok(err:find("Claude-Session", 1, true), err)
    t.eq(#lines(fix, "calls"), 0)
    t.eq(remote_main(fix), before)
    done(fix)
end)

t.test("land refuses before any gate when the dev commands are behind the templates", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local before = remote_main(fix)
    local drift = "This project is behind the lint templates"
    local _, code, err = land(fix, cand, { SYNC_DRIFT = drift })
    t.ok(code ~= 0)
    t.ok(err:find("sync-rev", 1, true), err)
    t.eq(#lines(fix, "calls"), 0)
    t.eq(remote_main(fix), before)
    done(fix)
end)

t.test("land goes on when dev sync cannot run", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local _, code, err = land(fix, cand, { SYNC_DRIFT = "dev: unknown command sync" })
    t.eq(code, 0, err)
    done(fix)
end)

t.test("land refuses a commit that bumps the package version", function()
    local fix = fixture()
    local cand = candidate(fix, {
        ["Cargo.toml"] = manifest("1.0.1"),
        ["Cargo.lock"] = lock("1.0.1"),
    }, "bump the version")
    local before = remote_main(fix)
    local _, code, err = land(fix, cand)
    t.ok(code ~= 0)
    t.ok(err:find("changes the package version", 1, true), err)
    t.eq(#lines(fix, "calls"), 0)
    t.eq(remote_main(fix), before)
    done(fix)
end)

t.test("land does not push when a gate fails", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    mark(fix, "fail-test")
    local before = remote_main(fix)
    local _, code = land(fix, cand)
    t.ok(code ~= 0)
    eq_list(lines(fix, "calls"), { "lint", "test" })
    t.eq(remote_main(fix), before)
    t.eq(#lines(fix, "notes"), 0)
    done(fix)
end)

t.test("land skips the gates when the card's check passed on the landed commit", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    check_note(fix, cand, PASSED)
    local out, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.eq(#lines(fix, "calls"), 0)
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    t.ok(out:find("The gates are skipped because", 1, true), out)
    t.ok(out:find("on commit " .. cand, 1, true), out)
    done(fix)
end)

t.test("land skips the gates on a moved main when the patch-id matches", function()
    local fix = fixture()
    local checked = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    advance_remote_main(fix, "other.txt")
    git(fix.work, "fetch", "-q", fix.name)
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    t.ok(cand ~= checked)
    check_note(fix, checked, PASSED)
    local out, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.eq(#lines(fix, "calls"), 0)
    t.eq(show(fix, "refs/heads/main:other.txt"), "x")
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    t.ok(out:find("same patch-id", 1, true), out)
    done(fix)
end)

t.test("land skips the gates on a race retry", function()
    local fix, cand = candidate_with_refused_pushes(1)
    check_note(fix, cand, PASSED)
    local out, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.eq(#lines(fix, "calls"), 0)
    t.eq(#lines(fix, "pushes"), 2)
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    local _, skips = out:gsub("The gates are skipped because", "")
    t.eq(skips, 2)
    done(fix)
end)

t.test("land still refuses attribution when the gates are skipped", function()
    local fix = fixture()
    local cand =
        candidate(fix, { ["feature.txt"] = "feature" }, "add feature\n\nClaude-Session: abc123")
    check_note(fix, cand, PASSED)
    local before = remote_main(fix)
    local _, code, err = land(fix, cand)
    t.ok(code ~= 0)
    t.ok(err:find("Claude-Session", 1, true), err)
    t.eq(remote_main(fix), before)
    done(fix)
end)

local function gated(name, setup, reason)
    t.test("land gates as today " .. name, function()
        local fix = fixture()
        local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
        setup(fix, cand)
        local out, code, err = land(fix, cand)
        t.ok(code == 0, err)
        eq_list(lines(fix, "calls"), { "lint", "test" })
        t.ok(out:find("The gates run because " .. reason, 1, true), out)
        done(fix)
    end)
end

gated("without a check note", function() end, "the card has no dev-check note")

gated("when a check row failed", function(fix, cand)
    check_note(fix, cand, { { "pass", "dev --remote lint" }, { "fail", "dev --remote test" } })
end, "its latest dev-check has no pass for dev --remote test")

gated("when a check row is missing", function(fix, cand)
    check_note(fix, cand, { { "pass", LINT } }, nil, { LINT, TEST })
end, "its latest dev-check has no result for row 2, dev --remote test")

gated("when the check was not a run", function(fix, cand)
    check_note(fix, cand, PASSED, "expect-fail")
end, "its latest dev-check has mode expect-fail")

gated("when the check names a different patch", function(fix)
    local other = candidate(fix, { ["other.txt"] = "other" }, "add other")
    check_note(fix, other, PASSED)
end, "its latest dev-check commit ")

gated("when the check names a commit that cannot be read", function(fix)
    check_note(fix, ("0"):rep(40), PASSED)
end, "its latest dev-check commit ")

t.test("land skips gates for board show rows", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    check_notes(fix, { LINT, TEST, "rg -c x y" }, {
        { commit = cand, rows = { "pass", "pass", "pass" } },
    })
    local out, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.eq(#lines(fix, "calls"), 0)
    t.ok(out:find("The gates are skipped because", 1, true), out)
    done(fix)
end)

t.test("land reads a check row that ends with its command", function()
    local fix = fixture()
    local first = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    check_notes(fix, { LINT, TEST }, {
        { commit = first, rows = { "pass", "pass" } },
    })
    local out, code, err = land(fix, first)
    t.ok(code == 0, err)
    t.eq(#lines(fix, "calls"), 0)
    t.ok(out:find("The gates are skipped because", 1, true), out)
    t.ok(fs.read(fix.dir .. "/check-note"):find("pass 34b701 dev --remote lint", 1, true))
    done(fix)
end)

t.test("land ignores an expect-fail note after a passing run", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    check_notes(fix, { LINT, TEST }, {
        { commit = cand, rows = { "pass", "pass" } },
        { commit = cand, mode = "expect-fail", rows = { "fail", "pass" } },
    })
    local out, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.eq(#lines(fix, "calls"), 0)
    t.ok(out:find("The gates are skipped because", 1, true), out)
    done(fix)
end)

t.test("land names the judged check commit and mode", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local other = candidate(fix, { ["other.txt"] = "other" }, "add other")
    check_note(fix, other, PASSED)
    local out, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.ok(out:find("commit " .. other .. " is not this patch (mode run)", 1, true), out)
    done(fix)
end)

t.test("land gates when the checks rows changed since the note", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    check_notes(fix, { LINT, TEST }, {
        { commit = cand, rows = { "pass", "pass" }, sum = board_check.fingerprint({ "a", "b" }) },
    })
    local out, code, err = land(fix, cand)
    t.ok(code == 0, err)
    eq_list(lines(fix, "calls"), { "lint", "test" })
    t.ok(out:find("checks rows changed", 1, true), out)
    done(fix)
end)

t.test("land names the failed row by position", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    check_note(fix, cand, { { "pass", LINT }, { "fail", TEST } })
    local out, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.ok(out:find("no pass for dev --remote test (row 2,", 1, true), out)
    done(fix)
end)

t.test("land runs nixcheck for a change under tests or dev", function()
    for _, path in ipairs({ "tests/a.txt", ".dev/b.txt", "extra/Cargo.toml" }) do
        local fix = fixture()
        local cand = candidate(fix, { [path] = "x" }, "touch " .. path)
        local _, code, err = land(fix, cand)
        t.ok(code == 0, err)
        eq_list(lines(fix, "calls"), { "lint", "test", "nixcheck" })
        done(fix)
    end
    local fix = fixture()
    local cand = candidate(fix, { ["tests/a.txt"] = "x" }, "add a test")
    mark(fix, "fail-nixcheck")
    local before = remote_main(fix)
    local _, code = land(fix, cand)
    t.ok(code ~= 0)
    eq_list(lines(fix, "calls"), { "lint", "test", "nixcheck" })
    t.eq(remote_main(fix), before)
    done(fix)
    fix = fixture()
    cand = candidate(fix, { [".dev/b.txt"] = "x" }, "touch dev")
    check_note(fix, cand, PASSED)
    local out
    out, code = land(fix, cand)
    t.ok(code == 0)
    eq_list(lines(fix, "calls"), { "nixcheck" })
    t.ok(out:find("The gates are skipped because", 1, true), out)
    done(fix)
end)

t.test("land should record each gate in the land lock before it runs", function()
    local fix = fixture()
    local cand = candidate(fix, { ["tests/a.txt"] = "x" }, "add a test")
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    local seen = lines(fix, "gate-locks")
    t.eq(#seen, 3)
    for i, gate in ipairs({ "lint", "test", "nixcheck" }) do
        t.ok(seen[i]:find("^" .. gate .. " card=%S+ pid=%d+ gate=" .. gate .. "$"), seen[i])
    end
    done(fix)
    fix = fixture()
    cand = candidate(fix, { [".dev/b.txt"] = "x" }, "touch dev")
    check_note(fix, cand, PASSED)
    _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    seen = lines(fix, "gate-locks")
    t.eq(#seen, 1)
    t.ok(seen[1]:find("^nixcheck card=%S+ pid=%d+ gate=nixcheck$"), seen[1])
    done(fix)
end)

t.test("land skips nixcheck for a change to src", function()
    local fix = fixture()
    local cand = candidate(fix, { ["src/lib.rs"] = "x" }, "touch src")
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    eq_list(lines(fix, "calls"), { "lint", "test" })
    done(fix)
end)

t.test("land refuses a standalone script without the standalone-ok label", function()
    local fix = fixture()
    local cand =
        candidate(fix, { [".dev/standalone/x.sh"] = "#!/bin/sh\n" }, "add a standalone script")
    local before = remote_main(fix)
    local _, code, err = land(fix, cand)
    t.ok(code ~= 0)
    t.ok(err:find(".dev/standalone/x.sh", 1, true), err)
    t.ok(err:find("standalone-ok", 1, true), err)
    t.eq(#lines(fix, "calls"), 0)
    t.eq(remote_main(fix), before)
    done(fix)
end)

t.test("land lets a standalone script through with the standalone-ok label", function()
    local fix = fixture()
    assert(fs.write(fix.dir .. "/labels", "docs,standalone-ok"))
    local cand =
        candidate(fix, { [".dev/standalone/x.sh"] = "#!/bin/sh\n" }, "add a standalone script")
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.eq(show(fix, "refs/heads/main:.dev/standalone/x.sh"), "#!/bin/sh")
    done(fix)
end)

t.test("land should read the standalone label from board ls", function()
    local fix = fixture()
    assert(fs.write(fix.dir .. "/labels", "standalone-ok"))
    local cand =
        candidate(fix, { [".dev/standalone/x.sh"] = "#!/bin/sh\n" }, "add a standalone script")
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.eq(show(fix, "refs/heads/main:.dev/standalone/x.sh"), "#!/bin/sh")
    done(fix)
end)

t.test("land refuses a standalone script whose name needs quoting", function()
    local fix = fixture()
    local name = '.dev/standalone/caf\195\169 "x".sh'
    local cand = candidate(fix, { [name] = "#!/bin/sh\n" }, "add a standalone script")
    local before = remote_main(fix)
    local _, code, err = land(fix, cand)
    t.ok(code ~= 0)
    t.ok(err:find("standalone-ok", 1, true), err)
    t.eq(#lines(fix, "calls"), 0)
    t.eq(remote_main(fix), before)
    done(fix)
end)

t.test("land refuses a standalone script when the card cannot be read", function()
    local fix = fixture()
    local cand =
        candidate(fix, { [".dev/standalone/x.sh"] = "#!/bin/sh\n" }, "add a standalone script")
    local before = remote_main(fix)
    mark(fix, "fail-show")
    local _, code = land(fix, cand)
    t.ok(code ~= 0)
    t.eq(#lines(fix, "calls"), 0)
    t.eq(remote_main(fix), before)
    done(fix)
end)

t.test("land refuses a commit that is more than one commit past main", function()
    local fix = fixture()
    candidate(fix, { ["first.txt"] = "first" }, "add first")
    git(fix.work, "checkout", "-q", "card")
    assert(fs.write(fix.work .. "/second.txt", "second"))
    git(fix.work, "add", "--", "second.txt")
    git(fix.work, "commit", "-q", "-m", "add second")
    local cand = git(fix.work, "rev-parse", "HEAD")
    git(fix.work, "checkout", "-q", "main")
    local before = remote_main(fix)
    local _, code, err = land(fix, cand)
    t.ok(code ~= 0)
    t.ok(err:find("expected exactly one", 1, true), err)
    t.eq(#lines(fix, "calls"), 0)
    t.eq(remote_main(fix), before)
    done(fix)
end)

t.test("land reapplies and reruns both gates when the first push is refused", function()
    local fix, cand = candidate_with_refused_pushes(1)
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    eq_list(lines(fix, "calls"), { "lint", "test", "lint", "test" })
    t.eq(#lines(fix, "pushes"), 2)
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    t.ok(show(fix, "refs/heads/main^"):find("moved", 1, true))
    t.ok(not fs.exists(fix.work .. "/.dev/worktrees/land-" .. CARD))
    done(fix)
end)

t.test("land gives up after three refused pushes without forcing", function()
    local fix, cand = candidate_with_refused_pushes(3)
    local _, code, err = land(fix, cand)
    t.ok(code ~= 0)
    t.ok(err:find("moved on 3 times", 1, true), err)
    t.eq(#lines(fix, "calls"), 6)
    t.eq(#lines(fix, "pushes"), 3)
    t.eq(#lines(fix, "notes"), 0)
    local tree = git(fix.remote, "ls-tree", "--name-only", "refs/heads/main")
    t.ok(not tree:find("feature.txt", 1, true))
    done(fix)
end)

t.test("land never passes a force flag to the push", function()
    local fix, cand = candidate_with_refused_pushes(2)
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    local pushes = lines(fix, "pushes")
    t.eq(#pushes, 3)
    for _, push in ipairs(pushes) do
        for arg in push:gmatch("%S+") do
            t.ok(arg:sub(1, 1) ~= "+" and not arg:find("force", 1, true) and arg ~= "-f", push)
        end
    end
    done(fix)
end)

t.test("land notes the landed sha on the card", function()
    local fix, cand = candidate_with_refused_pushes(1)
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    local notes = lines(fix, "notes")
    t.eq(#notes, 1, table.concat(notes, "|"))
    t.eq(
        notes[1],
        "board note "
            .. CARD
            .. " landed "
            .. remote_main(fix)
            .. " on origin/main, waited 0 s for the land lock"
    )
    local found, card = board_card(fix)
    t.eq(card.card.column, found:release_column())
    done(fix)
end)

local function checked_at(fix, commit)
    for _, body in ipairs(board_comments(fix)) do
        if body:find("dev-check: commit=" .. commit, 1, true) then
            return true
        end
    end
    return false
end

local function move_worktree_exists(fix)
    return fs.exists(fix.work .. "/.dev/worktrees/move-" .. fix.card)
        or fs.exists(fix.work .. "/.git/worktrees/move-" .. fix.card)
end

t.test("land should carry the check onto the landed commit", function()
    local failing = fixture()
    local failing_cand = candidate(failing, { ["feature.txt"] = "feature" }, "add feature")
    advance_remote_main(failing, "other.txt")
    mark(failing, "fail-push")
    local _, failing_code = land(failing, failing_cand)
    t.ok(failing_code ~= 0)
    local pending =
        git(failing.work .. "/.dev/worktrees/land-" .. failing.card, "rev-parse", "HEAD")
    t.ok(pending ~= failing_cand)
    t.ok(checked_at(failing, pending))
    t.ok(not move_worktree_exists(failing))
    done(failing)

    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    advance_remote_main(fix, "other.txt")
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    local landed = remote_main(fix)
    t.ok(landed ~= cand)
    t.ok(checked_at(fix, landed))
    local found, card = board_card(fix)
    t.eq(card.card.column, found:release_column())
    t.ok(not move_worktree_exists(fix))
    done(fix)
end)

local function untick_outcomes(fix)
    local path = fix.dir .. "/state/dev/boards/" .. BOARD .. ".json"
    local doc = assert(json.decode(assert(fs.read(path))))
    for _, listed in ipairs(doc.cards) do
        if listed.id:sub(1, #fix.card) == fix.card then
            for _, outcome in ipairs(listed.outcomes) do
                outcome.done = false
            end
        end
    end
    assert(fs.write(path, json.encode(doc)))
end

t.test("land warns when the move to release fails", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    stub(fix.dir, "sleep", STUB_SLEEP)
    untick_outcomes(fix)
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.ok(err:find("the move of card " .. fix.card .. " to release failed", 1, true), err)
    local found, card = board_card(fix)
    t.ok(card.card.column ~= found:release_column())
    t.ok(not move_worktree_exists(fix))
    done(fix)
end)

t.test("land should retry the note and the move after a failure", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    stub(fix.dir, "sleep", STUB_TICK_SLEEP)
    assert(fs.write(fix.dir .. "/note-fails", "1"))
    assert(fs.write(fix.dir .. "/sleeps-until-tick", "2"))
    untick_outcomes(fix)
    local out, code, err = land(fix, cand, { POMB_LAND_RETRY_INTERVAL = "7" })
    t.ok(code == 0, err)
    t.ok(out:find("The landing note failed", 1, true), out)
    t.ok(out:find("The move to release failed", 1, true), out)
    t.ok(not err:find("Landed, but", 1, true), err)
    eq_list(lines(fix, "sleeps"), { "7", "7" })
    t.eq(#lines(fix, "note-failures"), 1)
    local notes = lines(fix, "notes")
    t.eq(#notes, 1, table.concat(notes, "|"))
    t.eq(
        notes[1],
        "board note "
            .. CARD
            .. " landed "
            .. remote_main(fix)
            .. " on origin/main, waited 0 s for the land lock"
    )
    local found, card = board_card(fix)
    t.eq(card.card.column, found:release_column())
    done(fix)
end)

t.test(
    "land should print only the note command when the note stays down and the move works",
    function()
        local fix = fixture()
        local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
        stub(fix.dir, "sleep", STUB_SLEEP)
        assert(fs.write(fix.dir .. "/note-fails", "99"))
        local _, code, err = land(fix, cand, { POMB_LAND_RETRY_INTERVAL = "7" })
        t.ok(code == 0, err)
        t.eq(#lines(fix, "note-failures"), 5)
        local found, card = board_card(fix)
        t.eq(card.card.column, found:release_column())
        t.ok(err:find(('dev board note %s "landed '):format(CARD), 1, true), err)
        t.ok(not err:find("dev board move", 1, true), err)
        done(fix)
    end
)

t.test("land should print the finish commands when pomb stays down", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    stub(fix.dir, "sleep", STUB_SLEEP)
    assert(fs.write(fix.dir .. "/note-fails", "99"))
    untick_outcomes(fix)
    local _, code, err = land(fix, cand, { POMB_LAND_RETRY_INTERVAL = "7" })
    t.ok(code == 0, err)
    eq_list(lines(fix, "sleeps"), { "7", "7", "7", "7", "7", "7", "7", "7" })
    t.eq(#lines(fix, "note-failures"), 5)
    t.eq(#lines(fix, "notes"), 0)
    local found, card = board_card(fix)
    t.ok(card.card.column ~= found:release_column())
    local note = ('dev board note %s "landed %s on origin/main, waited 0 s for the land lock"'):format(
        CARD,
        remote_main(fix)
    )
    t.ok(err:find(note, 1, true), err)
    t.ok(err:find(("dev board move %s %s"):format(CARD, found:release_column()), 1, true), err)
    done(fix)
end)

local function uncarryable()
    local fix = fixture()
    fix.mirror = false
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    fix.mirror = true
    candidate(fix, { ["feature.txt"] = "different" }, "add other")
    return fix, cand, remote_main(fix)
end

t.test(
    "land should refuse before any gate when no check can carry onto the landed commit",
    function()
        local fix, cand, before = uncarryable()
        local out, code, err = land(fix, cand)
        t.ok(code ~= 0)
        t.ok(err:find("could not be carried onto commit", 1, true), err)
        t.ok(err:find("nothing was pushed", 1, true), err)
        t.ok(not out:find("Running dev --remote", 1, true), out)
        t.eq(#lines(fix, "calls"), 0)
        t.eq(#lines(fix, "pushes"), 0)
        t.eq(remote_main(fix), before)
        t.ok(not fs.exists(fix.work .. "/.dev/land.lock"))
        done(fix)
    end
)

t.test("land should apply again when main moved before the carry check", function()
    local fix, cand = uncarryable()
    mark(fix, "move-on-show")
    local out, code, err = land(fix, cand)
    t.ok(code ~= 0)
    t.ok(out:find("moved on, so the commit is applied again", 1, true), out)
    t.ok(err:find("could not be carried onto commit", 1, true), err)
    t.ok(not out:find("Running dev --remote", 1, true), out)
    t.eq(#lines(fix, "calls"), 0)
    t.eq(#lines(fix, "pushes"), 0)
    t.ok(not fs.exists(fix.work .. "/.dev/land.lock"))
    done(fix)
end)

t.test("land should refuse when the carry fails", function()
    local fix, cand, before = uncarryable()
    local _, code, err = land(fix, cand)
    t.ok(code ~= 0)
    t.ok(err:find("could not be carried onto commit", 1, true), err)
    t.ok(err:find("nothing was pushed", 1, true), err)
    t.eq(#lines(fix, "pushes"), 0)
    t.eq(remote_main(fix), before)
    t.ok(not fs.exists(fix.work .. "/.dev/land.lock"))
    done(fix)
end)

t.test("land should apply again when main moved during the gates", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    advance_remote_main(fix, "other.txt")
    mark(fix, "move-on-lint")
    local out, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.ok(out:find("moved on, so the commit is applied again", 1, true), out)
    t.eq(#lines(fix, "pushes"), 1)
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    t.ok(not fs.exists(fix.work .. "/.dev/land.lock"))
    done(fix)
end)

t.test("land removes the card worktree and deletes its branch", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local worktree = card_worktree(fix, "feat", "card")
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.ok(not fs.exists(worktree))
    t.ok(not git_ok(fix.work, "rev-parse", "--verify", "-q", "refs/heads/card"))
    eq_list(lines(fix, "calls"), { "lint", "test" })
    local found, card = board_card(fix)
    t.eq(card.card.column, found:release_column())
    t.eq(#lines(fix, "jjcalls"), 0)
    done(fix)
end)

t.test("land forgets the jj workspace and deletes the bookmark of the card worktree", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local worktree = card_worktree(fix, "feat", "card")
    jj_repo(fix, { { "default", fix.work }, { "feat", worktree } }, { "main", "card" })
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.ok(not fs.exists(worktree))
    t.ok(not git_ok(fix.work, "rev-parse", "--verify", "-q", "refs/heads/card"))
    local jj = lines(fix, "jjcalls")
    local text = table.concat(jj, "\n")
    t.ok(contains(jj, "--no-pager workspace forget feat"), text)
    t.ok(not text:find("forget default", 1, true), text)
    t.ok(contains(jj, "--no-pager bookmark delete card"), text)
    t.ok(not text:find("bookmark delete main", 1, true), text)
    done(fix)
end)

local function ws_workspace(fix, name)
    local path = fix.dir .. "/workspaces-root/" .. name
    assert(fs.mkdir(path, { parents = true }))
    assert(fs.write(path .. "/file.txt", "x"))
    local text = fs.read(fix.dir .. "/ws-list") or ""
    assert(fs.write(fix.dir .. "/ws-list", text .. name .. "\t" .. path .. "\n"))
    return path
end

t.test("land removes the dev ws workspace of the card and its bookmark", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local name = CARD:sub(1, 8)
    local path = ws_workspace(fix, name)
    local other = ws_workspace(fix, "other")
    jj_repo(fix, { { "default", fix.work }, { name, path } }, { "main", name })
    local out, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.ok(not fs.exists(path))
    t.ok(fs.exists(other))
    local ws = lines(fix, "wscalls")
    t.ok(contains(ws, "ws rm " .. name), table.concat(ws, "\n"))
    t.ok(not contains(ws, "ws rm other"), table.concat(ws, "\n"))
    local jj = lines(fix, "jjcalls")
    t.ok(contains(jj, "--no-pager bookmark delete " .. name), table.concat(jj, "\n"))
    t.ok(out:find("Removed " .. path .. " and deleted its bookmark.", 1, true), out)
    done(fix)
end)

t.test("land keeps a dev ws workspace that dev ws rm refuses and says why", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local name = CARD:sub(1, 8)
    local path = ws_workspace(fix, name)
    jj_repo(fix, { { "default", fix.work }, { name, path } }, { "main", name })
    mark(fix, "ws-refuse")
    local out, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.ok(fs.exists(path))
    t.ok(
        out:find(
            "Kept "
                .. path
                .. " because dev ws rm refused it: The folder holds changes that are in no commit.",
            1,
            true
        ),
        out
    )
    t.ok(not table.concat(lines(fix, "jjcalls"), "\n"):find("bookmark delete", 1, true))
    done(fix)
end)

t.test("land leaves other dev ws workspaces alone when the card has none", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local other = ws_workspace(fix, "other")
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.ok(fs.exists(other))
    t.ok(not contains(lines(fix, "wscalls"), "ws rm other"))
    done(fix)
end)

local JJ_CHANGE = "kkmpptxz"
local OTHER_CHANGE = "zzzzzzzz"

t.test(
    "land should accept reviews recorded for the jj change id its commit's records name",
    function()
        local fix = fixture()
        local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature", true, JJ_CHANGE)
        record_clean_reviews_of(fix, cand, JJ_CHANGE)
        local _, code, err = land(fix, cand)
        t.ok(code == 0, err)
        t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
        done(fix)
    end
)

t.test(
    "land should refuse a kind whose review names another change than the newest record",
    function()
        local fix = fixture()
        local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature", true, JJ_CHANGE)
        record_reviews(fix, cand, { { kind = "code" } }, JJ_CHANGE)
        record_reviews(fix, cand, { { kind = "style" } }, OTHER_CHANGE)
        local before = remote_main(fix)
        local _, code, err = land(fix, cand)
        t.ok(code ~= 0, err)
        t.ok(err:find("No code review of change " .. OTHER_CHANGE, 1, true), err)
        t.eq(#lines(fix, "pushes"), 0)
        t.eq(remote_main(fix), before)
        done(fix)
    end
)

t.test("land keeps the worktrees it did not land from", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    git(fix.work, "branch", "-q", "other", "origin/main")
    git(fix.work, "branch", "-q", "outside", "card")
    local landed = card_worktree(fix, "feat", "card")
    local other = card_worktree(fix, "other", "other")
    local detached = fix.work .. "/.dev/worktrees/detached"
    git(fix.work, "worktree", "add", "-q", "--detach", detached, cand)
    local outside = fix.dir .. "/outside"
    git(fix.work, "worktree", "add", "-q", outside, "outside")
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.ok(not fs.exists(landed))
    t.ok(not git_ok(fix.work, "rev-parse", "--verify", "-q", "refs/heads/card"))
    t.ok(fs.exists(other))
    t.ok(git_ok(fix.work, "rev-parse", "--verify", "-q", "refs/heads/other"))
    t.ok(fs.exists(detached))
    t.ok(fs.exists(outside))
    t.ok(git_ok(fix.work, "rev-parse", "--verify", "-q", "refs/heads/outside"))
    done(fix)
end)

t.test("land keeps a card worktree with uncommitted changes", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local worktree = card_worktree(fix, "feat", "card")
    assert(fs.write(worktree .. "/scratch.txt", "wip"))
    local out, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.ok(fs.exists(worktree))
    t.ok(git_ok(fix.work, "rev-parse", "--verify", "-q", "refs/heads/card"))
    t.ok(out:find("uncommitted changes", 1, true), out)
    done(fix)
end)

t.test("land removes a clean land worktree left by an aborted attempt", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local stale = fix.work .. "/.dev/worktrees/land-" .. CARD
    git(fix.work, "worktree", "add", "-q", "--detach", stale, "origin/main")
    local out, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.ok(not fs.exists(stale))
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    t.ok(out:find("Landed " .. remote_main(fix) .. ".", 1, true), out)
    done(fix)
end)

t.test("land refuses a land worktree with uncommitted changes and keeps it", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local stale = fix.work .. "/.dev/worktrees/land-" .. CARD
    git(fix.work, "worktree", "add", "-q", "--detach", stale, "origin/main")
    assert(fs.write(stale .. "/scratch.txt", "wip"))
    local before = remote_main(fix)
    local _, code, err = land(fix, cand)
    t.ok(code ~= 0)
    t.ok(err:find(".dev/worktrees/land-" .. CARD, 1, true), err)
    t.ok(err:find("uncommitted changes", 1, true), err)
    t.ok(fs.exists(stale))
    t.eq(remote_main(fix), before)
    done(fix)
end)

t.test("land leaves the card worktree and column alone when the push is denied", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local worktree = card_worktree(fix, "feat", "card")
    mark(fix, "fail-push")
    local _, code = land(fix, cand)
    t.ok(code ~= 0)
    t.eq(#lines(fix, "notes"), 0)
    t.ok(fs.exists(worktree))
    t.ok(git_ok(fix.work, "rev-parse", "--verify", "-q", "refs/heads/card"))
    done(fix)
end)

t.test("land does not retry on an exit one push failure", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    mark(fix, "fail-push")
    local before = remote_main(fix)
    local _, code = land(fix, cand)
    t.ok(code ~= 0)
    eq_list(lines(fix, "calls"), { "lint", "test" })
    t.eq(#lines(fix, "pushes"), 1)
    t.eq(#lines(fix, "notes"), 0)
    t.eq(remote_main(fix), before)
    done(fix)
end)

t.test("land should wait for the release lock before applying", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    hold_lock(fix, devos.getpid())
    local out, code, err = land_released(
        fix,
        cand,
        WAIT_ENV,
        "Waiting for the release of batch 9",
        function()
            fs.remove(lock_path(fix))
        end
    )
    t.ok(code == 0, err)
    t.ok(out:find("Waiting for the release of batch 9", 1, true), out)
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    t.ok(not fs.exists(lock_path(fix)))
    done(fix)
end)

t.test("land should give up when the release lock outlasts the wait bound", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    hold_lock(fix, devos.getpid())
    local before = remote_main(fix)
    local _, code, err = land(fix, cand, BOUND_ENV)
    t.ok(code ~= 0)
    t.ok(err:find("still held the release lock after 0.4 seconds", 1, true), err)
    t.eq(#lines(fix, "calls"), 0)
    t.eq(remote_main(fix), before)
    done(fix)
end)

t.test("land should take over a stale lock from a dead process", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    hold_lock(fix, dead_pid())
    local out, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.ok(out:find("is gone, so it is taken over", 1, true), out)
    t.ok(not fs.exists(lock_path(fix)))
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    done(fix)
end)

t.test("land should apply again when a release takes the lock during its gates", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    assert(fs.write(fix.dir .. "/lock-on-lint", tostring(devos.getpid())))
    local out, code, err = land_released(
        fix,
        cand,
        WAIT_ENV,
        "Waiting for the release of batch 9",
        function()
            fs.remove(lock_path(fix))
        end
    )
    t.ok(code == 0, err)
    t.ok(out:find("A release took the land lock while the gates ran", 1, true), out)
    eq_list(lines(fix, "calls"), { "lint", "test", "lint", "test" })
    t.eq(#lines(fix, "pushes"), 1)
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    done(fix)
end)

local function land_lock_marker()
    return "Waiting for the land of card other (pid " .. devos.getpid() .. ")"
end

t.test("land should wait while a live land holds the land lock", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    assert(fs.write(land_lock_path(fix), ("card=other pid=%d\n"):format(devos.getpid())))
    local before = remote_main(fix)
    local during, applied, gated
    local out, code, err = land_released(fix, cand, WAIT_ENV, land_lock_marker(), function()
        during = remote_main(fix)
        applied = fs.exists(fix.work .. "/.dev/worktrees/land-" .. CARD)
        gated = fs.exists(fix.dir .. "/calls")
        fs.remove(land_lock_path(fix))
    end)
    t.ok(code == 0, err)
    t.ok(out:find(land_lock_marker(), 1, true), out)
    t.eq(during, before)
    t.ok(not applied)
    t.ok(not gated)
    eq_list(lines(fix, "calls"), { "lint", "test" })
    t.eq(#lines(fix, "pushes"), 1)
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    t.ok(not fs.exists(land_lock_path(fix)))
    done(fix)
end)

local MOVING_BOUND_ENV = { POMB_LAND_WAIT_INTERVAL = "0.2", POMB_LAND_WAIT_BOUND = "1" }
local MOVING_WRITER = [=[
i=0
while [ "$i" -lt 25 ]; do
    i=$((i + 1))
    printf 'card=other pid=%s gate=g%s\n' "$1" "$i" >"$2.tmp"
    mv -f "$2.tmp" "$2"
    sleep 0.1
done
rm -f "$2"
]=]

t.test("land should keep waiting while the holder moves between gates", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    assert(fs.write(land_lock_path(fix), ("card=other pid=%d\n"):format(devos.getpid())))
    local writer
    local out, code, err = land_released(fix, cand, MOVING_BOUND_ENV, land_lock_marker(), function()
        writer = assert(devos.spawn({
            "sh",
            "-c",
            MOVING_WRITER,
            "sh",
            tostring(devos.getpid()),
            land_lock_path(fix),
        }))
    end)
    if writer then
        writer:wait(LAND_WAIT_SECS)
    end
    t.ok(code == 0, err)
    t.ok(out:find("now in the g", 1, true), out)
    local note = lines(fix, "notes")[1]
    local waited = tonumber(note:match("waited ([%d.]+) s for the land lock$"))
    t.ok(waited ~= nil and waited > 1, note)
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    t.ok(not fs.exists(land_lock_path(fix)))
    done(fix)
end)

t.test("land should name the holders gate while waiting", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    assert(fs.write(land_lock_path(fix), ("card=other pid=%d gate=lint\n"):format(devos.getpid())))
    local marker = land_lock_marker() .. ", now in the lint gate, to finish before landing."
    local out, code, err = land_released(fix, cand, WAIT_ENV, marker, function()
        fs.remove(land_lock_path(fix))
    end)
    t.ok(code == 0, err)
    t.ok(out:find(marker, 1, true), out)
    done(fix)
end)

t.test("land should print the land lock wait once", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    assert(fs.write(land_lock_path(fix), ("card=other pid=%d\n"):format(devos.getpid())))
    local out, code, err = land_released(fix, cand, WAIT_ENV, land_lock_marker(), function()
        devos.nap(LOCK_HOLD_SECS)
        fs.remove(land_lock_path(fix))
    end)
    t.ok(code == 0, err)
    local phrase = land_lock_marker()
    local first = out:find(phrase, 1, true)
    t.ok(first ~= nil, out)
    t.ok(first == nil or not out:find(phrase, first + 1, true), out)
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    t.ok(not fs.exists(land_lock_path(fix)))
    done(fix)
end)

t.test("land notes the land lock wait", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    assert(fs.write(land_lock_path(fix), ("card=other pid=%d\n"):format(devos.getpid())))
    local _, code, err = land_released(fix, cand, WAIT_ENV, land_lock_marker(), function()
        fs.remove(land_lock_path(fix))
    end)
    t.ok(code == 0, err)
    local prefix = "board note "
        .. CARD
        .. " landed "
        .. remote_main(fix)
        .. " on origin/main, waited "
    local note = lines(fix, "notes")[1]
    t.eq(note:sub(1, #prefix), prefix)
    local waited = tonumber(note:match("^([%d.]+) s for the land lock$", #prefix + 1))
    t.ok(waited ~= nil and waited > 0, note)
    done(fix)
end)

t.test("land notes a zero lock wait", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.eq(
        lines(fix, "notes")[1],
        "board note "
            .. CARD
            .. " landed "
            .. remote_main(fix)
            .. " on origin/main, waited 0 s for the land lock"
    )
    done(fix)
end)

t.test("land should give up when the land lock outlasts the wait bound", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    assert(fs.write(land_lock_path(fix), ("card=other pid=%d\n"):format(devos.getpid())))
    local before = remote_main(fix)
    local _, code, err = land(fix, cand, BOUND_ENV)
    t.ok(code ~= 0)
    t.ok(
        err:find("The land of card other still held the land lock after 0.4 seconds", 1, true),
        err
    )
    t.eq(#lines(fix, "calls"), 0)
    t.eq(remote_main(fix), before)
    t.ok(fs.read(land_lock_path(fix)):find("card=other", 1, true))
    done(fix)
end)

t.test("land should take over a land lock naming a dead pid and drop it after landing", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    assert(fs.write(land_lock_path(fix), ("card=other pid=%d\n"):format(dead_pid())))
    local out, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.ok(out:find("The land lock of card other names a process that is gone", 1, true), out)
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    t.ok(not fs.exists(land_lock_path(fix)))
    done(fix)
end)

t.test("land should drop the land lock when a gate refuses it", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    assert(fs.write(land_lock_path(fix), ("card=other pid=%d\n"):format(dead_pid())))
    mark(fix, "fail-lint")
    local _, code = land(fix, cand)
    t.ok(code ~= 0)
    t.ok(not fs.exists(land_lock_path(fix)))
    done(fix)
end)

t.test("land should drop the land lock when the push fails", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    mark(fix, "fail-push")
    local _, code = land(fix, cand)
    t.ok(code ~= 0)
    t.ok(not fs.exists(land_lock_path(fix)))
    done(fix)
end)

t.test("land should drop the land lock between attempts when main moved", function()
    local fix = candidate_with_refused_pushes(1)
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.eq(#lines(fix, "pushes"), 2)
    t.ok(not fs.exists(land_lock_path(fix)))
    done(fix)
end)

t.test("land should exit on term while waiting for the land lock", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    assert(fs.write(land_lock_path(fix), ("card=other pid=%d\n"):format(devos.getpid())))
    local before = remote_main(fix)
    local proc = land_spawn(fix, cand, { POMB_LAND_WAIT_INTERVAL = "30" })
    land_waiting(fix, proc, land_lock_marker())
    proc:kill()
    t.eq(proc:wait(TERM_WAIT_SECS), TERM_EXIT)
    t.eq(remote_main(fix), before)
    t.ok(fs.read(land_lock_path(fix)):find("card=other", 1, true))
    done(fix)
end)

t.test("land should drop the land lock when terminated", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    assert(fs.write(fix.dir .. "/gate-sleep", "3"))
    local before = remote_main(fix)
    local proc = land_spawn(fix, cand)
    local held = wait_until(function()
        local text = fs.read(land_lock_path(fix)) or ""
        return text:find("card=" .. CARD, 1, true) ~= nil and fs.exists(fix.dir .. "/calls")
    end, MARKER_WAIT_SECS)
    if not held then
        proc:kill()
    end
    t.ok(held, land_output(fix))
    proc:kill()
    t.eq(proc:wait(TERM_WAIT_SECS), TERM_EXIT)
    t.ok(not fs.exists(land_lock_path(fix)))
    t.eq(remote_main(fix), before)
    done(fix)
end)

t.test("land should apply on the main a release pushed while it waited", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    git(fix.dir, "clone", "-q", "-b", "main", "remote.git", "other")
    assert(fs.write(fix.dir .. "/other/released.txt", "released"))
    git(fix.dir .. "/other", "add", ".")
    git(fix.dir .. "/other", "commit", "-q", "-m", "release batch 9")
    assert(fs.write(lock_path(fix), ("batch=9 pid=%d\n"):format(devos.getpid())))
    local out, code, err = land_released(
        fix,
        cand,
        WAIT_ENV,
        "Waiting for the release of batch 9",
        function()
            git(fix.dir .. "/other", "push", "-q", "origin", "HEAD:refs/heads/main")
            fs.remove(lock_path(fix))
        end
    )
    t.ok(code == 0, err)
    t.ok(out:find("Waiting for the release of batch 9", 1, true), out)
    eq_list(lines(fix, "calls"), { "lint", "test" })
    t.eq(#lines(fix, "pushes"), 1)
    t.eq(show(fix, "refs/heads/main:released.txt"), "released")
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    done(fix)
end)

t.test("land should add a change id on gerrit", function()
    local fix = gerrit_fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.eq(#change_ids(fix), 1)
    done(fix)
end)

t.test("land should keep an existing change id on gerrit", function()
    local fix = gerrit_fixture()
    local id = "I0123456789abcdef0123456789abcdef01234567"
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature\n\nChange-Id: " .. id)
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    eq_list(change_ids(fix), { id })
    done(fix)
end)

local JJ_ID = "I89abcdef0123456789abcdef0123456789abcdef"

local function jj_gerrit_fixture(trailer)
    local fix = gerrit_fixture()
    jj_repo(fix, {}, {})
    assert(fs.write(fix.dir .. "/jj-remotes", "gerrit x\n"))
    if trailer then
        assert(fs.write(fix.dir .. "/jj-trailer", trailer))
    end
    return fix
end

t.test("land should derive the change id from the jj change on gerrit", function()
    local fix = jj_gerrit_fixture("Change-Id: " .. JJ_ID .. "\n")
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    eq_list(change_ids(fix), { JJ_ID })
    local body = git(fix.remote, "log", "-1", "--format=%B", "refs/heads/main")
    t.eq(body:match("[^\n]+$"), "Change-Id: " .. JJ_ID)
    local call = table.concat(lines(fix, "jjcalls"), "\n")
    t.ok(call:find("format_gerrit_change_id_trailer(self)", 1, true), call)
    t.ok(call:find(cand, 1, true), call)
    done(fix)
end)

t.test("land should fall back to the hashed change id when jj cannot name the change", function()
    local unnamed = {
        { name = "no output", trailer = nil },
        {
            name = "two lines",
            trailer = "Change-Id: " .. JJ_ID .. "\nChange-Id: " .. JJ_ID .. "\n",
        },
        { name = "another line", trailer = "Reviewed-by: someone\n" },
        { name = "a short id", trailer = "Change-Id: I0123\n" },
    }
    for _, case in ipairs(unnamed) do
        local fix = jj_gerrit_fixture(case.trailer)
        local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
        local _, code, err = land(fix, cand)
        t.ok(code == 0, case.name .. ": " .. err)
        local ids = change_ids(fix)
        t.eq(#ids, 1, case.name)
        t.ok(ids[1] ~= JJ_ID, case.name)
        t.ok(#lines(fix, "jjcalls") > 0, case.name)
        done(fix)
    end
end)

t.test("land should keep an existing change id in a jj repo", function()
    local fix = jj_gerrit_fixture("Change-Id: " .. JJ_ID .. "\n")
    local id = "I0123456789abcdef0123456789abcdef01234567"
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature\n\nChange-Id: " .. id)
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    eq_list(change_ids(fix), { id })
    done(fix)
end)

t.test("land should carry one change id after a moved main retry on gerrit", function()
    local fix = gerrit_fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    refuse_pushes(fix, 1)
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.eq(#lines(fix, "pushes"), 2)
    t.eq(#change_ids(fix), 1)
    done(fix)
end)

t.test("land should run gates with ci priority", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    eq_list(lines(fix, "priority"), { "lint 1", "test 1" })
    done(fix)
end)

t.test("land should not prioritise other remote runs", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.ok(#lines(fix, "board-priority") > 0)
    for _, line in ipairs(lines(fix, "board-priority")) do
        t.eq(line, "unset")
    end
    done(fix)
end)

t.test("land should retry a gate refused by a drain", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    stub(fix.dir, "sleep", STUB_SLEEP)
    assert(fs.write(fix.dir .. "/drain-lint", "1"))
    local env = { POMB_DRAIN_INTERVAL = "1", POMB_DRAIN_BOUND = "5" }
    local out, code, err = land(fix, cand, env)
    t.ok(code == 0, err)
    t.ok(
        out:find(
            "The dev --remote lint run waits 1 seconds because the ci hub is draining.",
            1,
            true
        ),
        out
    )
    eq_list(lines(fix, "calls"), { "lint", "lint", "test" })
    t.eq(#lines(fix, "pushes"), 1)
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    done(fix)
end)

t.test("land should retry a gate refused by a target drain", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    stub(fix.dir, "sleep", STUB_SLEEP)
    assert(fs.write(fix.dir .. "/drain-lint", "1"))
    assert(
        fs.write(
            fix.dir .. "/drain-text",
            "Target linux is draining since 1m ago by agent:ci: image swap. Running jobs finish and nothing new starts on it until `ci fleet drain off linux`.\n"
        )
    )
    local env = { POMB_DRAIN_INTERVAL = "1", POMB_DRAIN_BOUND = "5" }
    local out, code, err = land(fix, cand, env)
    t.ok(code == 0, err)
    t.ok(
        out:find(
            "The dev --remote lint run waits 1 seconds because the ci hub is draining.",
            1,
            true
        ),
        out
    )
    eq_list(lines(fix, "calls"), { "lint", "lint", "test" })
    t.eq(#lines(fix, "pushes"), 1)
    done(fix)
end)

t.test("land should abort naming the drain when it outlasts the bound", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    stub(fix.dir, "sleep", STUB_SLEEP)
    assert(fs.write(fix.dir .. "/drain-lint", "99"))
    local before = remote_main(fix)
    local env = { POMB_DRAIN_INTERVAL = "1", POMB_DRAIN_BOUND = "2" }
    local _, code, err = land(fix, cand, env)
    t.ok(code ~= 0)
    t.ok(err:find("still draining after 2 seconds, so dev --remote lint did not run", 1, true), err)
    eq_list(lines(fix, "calls"), { "lint", "lint", "lint" })
    t.eq(#lines(fix, "pushes"), 0)
    t.eq(remote_main(fix), before)
    done(fix)
end)

t.test("land should hold its push while the hub drains", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    stub(fix.dir, "sleep", STUB_SLEEP)
    assert(fs.write(fix.dir .. "/hub-drain", "2"))
    local env = { POMB_DRAIN_INTERVAL = "1", POMB_DRAIN_BOUND = "5" }
    local out, code, err = land(fix, cand, env)
    t.ok(code == 0, err)
    local _, held = out:gsub("held for the drain", "")
    t.eq(held, 1)
    t.eq(#lines(fix, "drain-asks"), 3)
    t.eq(#lines(fix, "sleeps"), 2)
    t.eq(#lines(fix, "pushes"), 1)
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    done(fix)
end)

t.test("land should refuse without a push when the drain outlasts the bound", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    stub(fix.dir, "sleep", STUB_SLEEP)
    assert(fs.write(fix.dir .. "/hub-drain", "99"))
    local before = remote_main(fix)
    local env = { POMB_DRAIN_INTERVAL = "1", POMB_DRAIN_BOUND = "2" }
    local _, code, err = land(fix, cand, env)
    t.ok(code ~= 0)
    t.ok(err:find("still draining after 2 seconds, so the push was held", 1, true), err)
    t.eq(#lines(fix, "pushes"), 0)
    t.eq(remote_main(fix), before)
    done(fix)
end)

t.test("land should warn once and push when the drain answer is unreadable", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    assert(fs.write(fix.dir .. "/drain-unreadable", ""))
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    local _, warned = err:gsub("drain answer could not be read", "")
    t.eq(warned, 1)
    t.eq(#lines(fix, "pushes"), 1)
    done(fix)
end)

local function changed_since_reviews()
    local fix = fixture()
    local reviewed = candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    advance_remote_main(fix, "other.txt")
    git(fix.work, "fetch", "-q", fix.name)
    local cand = candidate(fix, { ["feature.txt"] = "changed" }, "add feature", true)
    t.ok(cand ~= reviewed)
    return fix, cand
end

t.test("land should refuse a patch changed since its reviews", function()
    local fix, cand = changed_since_reviews()
    local before = remote_main(fix)
    local _, code, err = land(fix, cand)
    t.ok(code ~= 0)
    t.ok(err:find("earlier commit", 1, true), err)
    t.ok(err:find("Record a recheck", 1, true), err)
    t.ok(err:find("nothing was pushed", 1, true), err)
    t.eq(#lines(fix, "calls"), 0)
    t.eq(#lines(fix, "pushes"), 0)
    t.eq(remote_main(fix), before)
    t.ok(not fs.exists(land_lock_path(fix)))
    done(fix)
end)

t.test("land should refuse a commit with no code review", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature", true)
    record_reviews(fix, cand, { { kind = "style" } })
    local before = remote_main(fix)
    local _, code, err = land(fix, cand)
    t.ok(code ~= 0)
    t.ok(err:find("No code review", 1, true), err)
    t.ok(err:find("nothing was pushed", 1, true), err)
    t.eq(#lines(fix, "calls"), 0)
    t.eq(#lines(fix, "pushes"), 0)
    t.eq(remote_main(fix), before)
    t.ok(not fs.exists(land_lock_path(fix)))
    done(fix)
end)

t.test("land should land when a recheck covers the changed patch", function()
    local fix, cand = changed_since_reviews()
    record_reviews(
        fix,
        cand,
        { { kind = "recheck", of = "code" }, { kind = "recheck", of = "style" } }
    )
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.eq(show(fix, "refs/heads/main:feature.txt"), "changed")
    eq_list(lines(fix, "calls"), { "lint", "test" })
    t.ok(not fs.exists(land_lock_path(fix)))
    done(fix)
end)

local function record_claim(fix, who)
    local text = fs.read(fix.dir .. "/reviews") or ""
    text ..= ("0a33f8b8  %s  status  -  2026-11-09 18:50  dev-claim: by=pomb/runner/abc123\n"):format(
        who
    )
    assert(fs.write(fix.dir .. "/reviews", text))
end

local function set_reviewer_token(fix)
    assert(fs.mkdir(fix.dir .. "/.config/dev", { parents = true }))
    assert(
        fs.write(
            fix.dir .. "/.config/dev/config.toml",
            '[board.pomb]\nreviewer_token = "reviewer-token"\n'
        )
    )
end

t.test("land should refuse a review recorded on the claiming credential", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature", true)
    record_claim(fix, "agents")
    set_reviewer_token(fix)
    record_reviews(fix, cand, { { kind = "code" }, { kind = "style" } })
    local before = remote_main(fix)
    local _, code, err = land(fix, cand)
    t.ok(code ~= 0)
    t.ok(
        err:find(
            "The code review by pomb/reviewer/abc123/code was recorded on the credential of pomb/runner/abc123",
            1,
            true
        ),
        err
    )
    t.ok(err:find("The style review by", 1, true), err)
    t.ok(err:find("nothing was pushed", 1, true), err)
    t.eq(#lines(fix, "calls"), 0)
    t.eq(#lines(fix, "pushes"), 0)
    t.eq(remote_main(fix), before)
    done(fix)
end)

t.test("land should pass reviews from the named reviewer credentials", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature", true)
    record_claim(fix, "agents")
    set_reviewer_token(fix)
    record_reviews(fix, cand, {
        { kind = "code", who = "pomb/code-reviewer/abc123" },
        { kind = "style", who = "pomb/style-reviewer/abc123" },
    })
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    eq_list(lines(fix, "calls"), { "lint", "test" })
    done(fix)
end)

t.test("land should not check credentials when no reviewer token is set", function()
    local fix = fixture()
    local cand = candidate(fix, { ["feature.txt"] = "feature" }, "add feature", true)
    record_claim(fix, "agents")
    record_reviews(fix, cand, { { kind = "code" }, { kind = "style" } })
    local _, code, err = land(fix, cand)
    t.ok(code == 0, err)
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    done(fix)
end)

local function bare_land(fix)
    local worktree = card_worktree(fix, fix.card, "card")
    local _, code, err = land_in(fix, worktree, { "land" })
    return code, err
end

t.test("land should find the card from the workspace name", function()
    local fix = fixture()
    candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local code, err = bare_land(fix)
    t.ok(code == 0, err)
    t.eq(show(fix, "refs/heads/main:feature.txt"), "feature")
    t.ok(not fs.exists(land_lock_path(fix)))
    local notes = lines(fix, "notes")
    t.ok(notes[1]:find("board note " .. CARD .. " landed ", 1, true), table.concat(notes, "|"))
    done(fix)
end)

t.test("land should move the card to release once", function()
    local fix = fixture()
    candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local code, err = bare_land(fix)
    t.ok(code == 0, err)
    t.eq(#lines(fix, "notes"), 1)
    local found, card = board_card(fix)
    t.eq(card.card.column, found:release_column())
    done(fix)
end)

t.test("land should refuse a bare land from a workspace that is not a card", function()
    local fix = fixture()
    candidate(fix, { ["feature.txt"] = "feature" }, "add feature")
    local before = remote_main(fix)
    local _, code = land_in(fix, fix.work, { "land" })
    t.ok(code ~= 0)
    t.eq(remote_main(fix), before)
    t.eq(#lines(fix, "pushes"), 0)
    t.ok(not fs.exists(land_lock_path(fix)))
    done(fix)
end)
