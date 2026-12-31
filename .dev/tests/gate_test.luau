--!strict
local fs = require("@dev/fs")
local jjenv = require("@lib/pomb/jjenv")
local os = require("@dev/os")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local WORKTREE = "release-1"
local REPO = "pomb"
local AGENT = "pomb/land/0123abcd"
local HEAD = "0123456789abcdef0123456789abcdef01234567"
local OTHER = "89abcdef0123456789abcdef0123456789abcdef"
local SOURCE = "local@" .. HEAD:sub(1, 12)

local function row(id: string, status: string, source: string?, by: string?): string
    return ('{"run":"%s","repo":"%s","source":"%s","kind":"run","created_by":"%s","status":"%s"}'):format(
        id,
        REPO,
        source or SOURCE,
        by or AGENT,
        status
    )
end

local function doc(rows: { string }): string
    return `\{"protocol":48,"runs":[{table.concat(rows, ",")}]}`
end

type Opts = {
    ---run rows before the gate runs
    before: { string },
    ---run rows the dev stub leaves behind
    after: { string },
    ---exit code of the dev stub
    dev_exit: number,
    ---rows a listing under 2000 runs returns after the dev stub, default after
    narrow: { string }?,
    ---repository kind of the worktree
    kind: string?,
    ---whether the gate is asked to start its run with priority and a job timeout
    bounded: boolean?,
}

local function gate(opts: Opts): (string, number?, string)
    local before, after, dev_exit, kind = opts.before, opts.after, opts.dev_exit, opts.kind
    local root = testkit.project()
    assert(fs.mkdir(root .. "/bin"))
    assert(fs.mkdir(`{root}/{WORKTREE}`))
    assert(fs.write(root .. "/runs.json", doc(before)))
    assert(fs.write(root .. "/next.json", doc(after)))
    local found = os.capture({ "sh", "-c", "command -v git" })
    local real_git = found:gsub("%s+$", "")
    local wt = `{root}/{WORKTREE}`
    local git_head = HEAD
    if kind == jjenv.Kind.JJ then
        git_head = OTHER
        assert(fs.mkdir(wt .. "/.jj"))
        local words = [[[ "$1 $2 $3 $4 $5" = '--no-pager log --no-graph -r @-' ] && echo %s]]
        testkit.stub(root .. "/bin/jj", words:format(HEAD))
    end
    testkit.stub(
        root .. "/bin/git",
        ([[if [ "$1" = -C ] && [ "$2" = '%s' ] && [ "$3" = rev-parse ] && [ "$4" = HEAD ]; then
echo %s
exit 0
fi
exec '%s' "$@"]]):format(wt, git_head, real_git)
    )
    assert(fs.write(root .. "/narrow.json", doc(before)))
    assert(fs.write(root .. "/narrow_next.json", doc(opts.narrow or after)))
    local list = [[if [ "$7" -lt 2000 ]; then cat '%s/narrow.json'; else cat '%s/runs.json'; fi]]
    testkit.stub(root .. "/bin/ci", list:format(root, root))
    local copy = ("cp '%s/next.json' '%s/runs.json'\ncp '%s/narrow_next.json' '%s/narrow.json'\nexit %d"):format(
        root,
        root,
        root,
        root,
        dev_exit
    )
    local expected = if opts.bounded
        then "--remote --priority --job-timeout 1200 lint"
        else "--remote lint"
    testkit.stub(root .. "/bin/dev", `[ "$*" = "{expected}" ] || exit 64\n{copy}`)
    local words = {
        "-l",
        root .. "/.dev/helpers/gate.luau",
        `{root}/{WORKTREE}`,
        "lint",
        root .. "/gate.log",
    }
    if opts.bounded then
        words[#words + 1] = "bounded"
    end
    local out, code, err = testenv.command(root, words, { env = { DEV_AGENT = AGENT } })
    fs.remove(root, { recursive = true })
    return out, code, err
end

local function line(id: string, source: string?): string
    return `{id} {REPO} {source or SOURCE}\n`
end

test("gate accepts one new passed run of the worktree head", function()
    local old = row("aaaaaa", "passed")
    local out, code, err =
        gate({ before = { old }, after = { old, row("bbbbbb", "passed") }, dev_exit = 0 })
    eq(code, 0, err)
    eq(out, line("bbbbbb"))
end)

test("gate starts a bounded run with priority and a job timeout when asked", function()
    local out, code, err =
        gate({ before = {}, after = { row("bbbbbb", "passed") }, dev_exit = 0, bounded = true })
    eq(code, 0, err)
    eq(out, line("bbbbbb"))
end)

test("gate ignores new runs of other commits", function()
    local after = {
        row("aaaaaa", "running", "local@" .. OTHER:sub(1, 12)),
        row("bbbbbb", "passed"),
        row("cccccc", "passed", "local@" .. OTHER:sub(1, 12)),
    }
    local out, code, err = gate({ before = {}, after = after, dev_exit = 0 })
    eq(code, 0, err)
    eq(out, line("bbbbbb"))
end)

test("gate ignores a run under another created_by", function()
    local after = { row("aaaaaa", "failed", SOURCE, "pomb/land/ffffffff"), row("bbbbbb", "passed") }
    local out, code, err = gate({ before = {}, after = after, dev_exit = 0 })
    eq(code, 0, err)
    eq(out, line("bbbbbb"))
end)

test("gate does not count a run of the same commit from another agent", function()
    local after = { row("aaaaaa", "passed", SOURCE, "pomb/land/ffffffff") }
    local _, code, err = gate({ before = {}, after = after, dev_exit = 0 })
    ok(code ~= 0)
    ok(err:find("did not test this worktree", 1, true), err)
end)

test("gate refuses when no new run appears for the worktree head", function()
    local runs = { row("aaaaaa", "passed") }
    local _, code, err = gate({ before = runs, after = runs, dev_exit = 0 })
    ok(code ~= 0)
    ok(err:find("did not test this worktree", 1, true), err)
end)

test("gate refuses two new runs", function()
    local after = { row("aaaaaa", "passed"), row("bbbbbb", "passed") }
    local _, code = gate({ before = {}, after = after, dev_exit = 0 })
    ok(code ~= 0)
end)

test("gate finds a run past the newest 200", function()
    local after = { row("bbbbbb", "passed") }
    local out, code, err = gate({ before = {}, after = after, dev_exit = 0, narrow = {} })
    eq(code, 0, err)
    eq(out, line("bbbbbb"))
end)

test("gate refuses a run that did not pass", function()
    local _, code, err = gate({ before = {}, after = { row("aaaaaa", "failed") }, dev_exit = 0 })
    ok(code ~= 0)
    ok(err:find("only a passed run counts.", 1, true), err)
end)

test("gate refuses a dirty source", function()
    local source = "local(dirty)@" .. HEAD:sub(1, 12)
    local _, code, err =
        gate({ before = {}, after = { row("aaaaaa", "passed", source) }, dev_exit = 0 })
    ok(code ~= 0)
    ok(err:find("did not test this worktree", 1, true), err)
end)

test("gate refuses a source with no commit", function()
    local _, code, err =
        gate({ before = {}, after = { row("aaaaaa", "passed", "local") }, dev_exit = 0 })
    ok(code ~= 0)
    ok(err:find("did not test this worktree", 1, true), err)
end)

test("gate refuses a local source naming another commit", function()
    local _, code, err = gate({
        before = {},
        after = { row("bbbbbb", "passed", "local@" .. OTHER:sub(1, 12)) },
        dev_exit = 0,
    })
    ok(code ~= 0)
    ok(err:find("did not test this worktree", 1, true), err)
end)

test("gate refuses when dev fails", function()
    local _, code, err = gate({ before = {}, after = { row("aaaaaa", "passed") }, dev_exit = 1 })
    ok(code ~= 0)
    ok(err:find("The command dev --remote lint failed in", 1, true), err)
end)

test("gate exits 12 when ci refuses the run for a drain and starts none", function()
    local _, code, err = gate({ before = {}, after = {}, dev_exit = 12 })
    eq(code, 12, err)
    ok(err:find("was refused by the ci hub", 1, true), err)
end)

test("gate fails with its run when dev exits 12 after ci started one", function()
    local _, code, err = gate({ before = {}, after = { row("aaaaaa", "failed") }, dev_exit = 12 })
    eq(code, 1, err)
    ok(err:find("and its ci run aaaaaa is failed.", 1, true), err)
end)

test("gate names the new run when dev fails", function()
    local _, code, err = gate({ before = {}, after = { row("aaaaaa", "failed") }, dev_exit = 1 })
    ok(code ~= 0)
    ok(err:find("and its ci run aaaaaa is failed.", 1, true), err)
end)

test("gate names the dev --remote command when it leaves two new runs", function()
    local after = { row("aaaaaa", "passed"), row("bbbbbb", "passed") }
    local _, code, err = gate({ before = {}, after = after, dev_exit = 0 })
    ok(code ~= 0)
    ok(err:find("The command dev --remote lint left 2 new ci runs from", 1, true), err)
end)

test("gate reads head through jj when the worktree has a jj directory", function()
    local out, code, err = gate({
        before = {},
        after = { row("bbbbbb", "passed") },
        dev_exit = 0,
        kind = jjenv.Kind.JJ,
    })
    eq(code, 0, err)
    eq(out, line("bbbbbb"))
end)

test("gate refuses a source naming the git head in a jj worktree", function()
    local _, code, err = gate({
        before = {},
        after = { row("bbbbbb", "passed", "local@" .. OTHER:sub(1, 12)) },
        dev_exit = 0,
        kind = jjenv.Kind.JJ,
    })
    ok(code ~= 0)
    ok(err:find("did not test this worktree", 1, true), err)
end)

test("gate reads head through git without a jj directory", function()
    local _, code, err = gate({
        before = {},
        after = { row("bbbbbb", "passed") },
        dev_exit = 0,
        kind = jjenv.Kind.GIT,
    })
    eq(code, 0, err)
end)
