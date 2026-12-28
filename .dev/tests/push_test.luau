--!strict
local fs = require("@dev/fs")
local gitenv = require("@lib/pomb/gitenv")
local jjenv = require("@lib/pomb/jjenv")
local os = require("@dev/os")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

os.defaults.env = gitenv.env

local CHANGE_ID = "Change-Id: I0123456789abcdef0123456789abcdef01234567"

local git = gitenv.git
local case = jjenv.case
local Kind = jjenv.Kind

type Fixture = {
    ---the temporary folder that holds the remote and the work tree
    dir: string,
    ---the clone that runs this checkout's `.dev`
    work: string,
    ---the bare repository the clone pushes to
    remote: string,
}

local function commit(dir: string, message: string)
    git(dir, "commit", "-q", "--allow-empty", "-m", message)
end

local function fixture(kind: jjenv.Kind?): Fixture
    local dir = assert(fs.realpath(testenv.tempdir()))
    local remote = dir .. "/remote.git"
    local work = dir .. "/work"
    git(dir, "init", "-q", "--bare", "remote.git")
    git(dir, "clone", "-q", "remote.git", "work")
    git(work, "remote", "rename", "origin", "gerrit")
    git(work, "checkout", "-q", "-b", "main")
    commit(work, "base")
    git(work, "push", "-q", "gerrit", "main")
    if kind == Kind.JJ then
        jjenv.install(work)
    else
        assert(fs.mkdir(work .. "/bin"))
    end
    local guard = work .. "/bin/jj-git-guard"
    assert(fs.write(guard, '#!/bin/sh\nshift 2\nexec git push "$@"\n'))
    assert(os.run({ "chmod", "755", guard }) == 0)
    testkit.project(work)
    return { dir = dir, work = work, remote = remote }
end

local function helper(fix: Fixture, name: string, ...: string): (string, number?, string)
    local words = { "-l", `{fix.work}/.dev/helpers/{name}.luau`, ... }
    return testenv.command(fix.work, words, { env = {} })
end

local function jj_calls(fix: Fixture): string
    return table.concat(jjenv.calls(fix.work, "jj"), "\n")
end

local function remote_main(fix: Fixture): string
    return git(fix.remote, "rev-parse", "refs/heads/main")
end

test("push_main pushes HEAD to main when clean", function()
    local fix = fixture()
    commit(fix.work, "add a change")
    local _, code, err = helper(fix, "push_main", fix.work)
    ok(code == 0, err)
    eq(remote_main(fix), git(fix.work, "rev-parse", "HEAD"))
    fs.remove(fix.dir, { recursive = true })
end)

test("push_main exits three when the remote refuses non-fast-forward", function()
    local fix = fixture()
    local other = fix.dir .. "/other"
    git(fix.dir, "clone", "-q", "-b", "main", "remote.git", "other")
    commit(other, "main moved on")
    git(other, "push", "-q", "origin", "HEAD:refs/heads/main")
    commit(fix.work, "add a change")
    local _, code, err = helper(fix, "push_main", fix.work)
    eq(code, 3, err)
    eq(remote_main(fix), git(other, "rev-parse", "HEAD"))
    fs.remove(fix.dir, { recursive = true })
end)

test("push_main exits one for a Claude-Session trailer", function()
    local fix = fixture()
    commit(fix.work, "add a change\n\nClaude-Session: abc123")
    local _, code, err = helper(fix, "push_main", fix.work)
    eq(code, 1, err)
    ok(err:find("Claude-Session", 1, true), err)
    fs.remove(fix.dir, { recursive = true })
end)

test("push_main exits one for a trailer other than Change-Id", function()
    local fix = fixture()
    commit(fix.work, "add a change\n\nReviewed-by: Someone <someone@example.com>")
    local _, code, err = helper(fix, "push_main", fix.work)
    eq(code, 1, err)
    ok(err:find("Reviewed-by", 1, true), err)
    fs.remove(fix.dir, { recursive = true })
end)

case(
    "push_main refuses a Claude-Session trailer and reads commits through git",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        commit(fix.work, "add a change\n\nClaude-Session: abc123")
        local _, code, err = helper(fix, "push_main", fix.work)
        eq(code, 1, err)
        ok(err:find("Claude-Session", 1, true), err)
        for _, call in ipairs(jjenv.calls(fix.work, "jj")) do
            ok(call:find("git root", 1, true) or call:find("git remote list", 1, true), call)
        end
        eq(remote_main(fix), git(fix.work, "rev-parse", "HEAD~1"))
        fs.remove(fix.dir, { recursive = true })
    end
)

test("jjenv calls returns one entry per logged call in order", function()
    local fix = fixture(Kind.JJ)
    assert(os.run({ fix.work .. "/bin/jj", "--no-pager", "first" }) == 0)
    assert(os.run({ fix.work .. "/bin/jj", "--no-pager", "second" }) == 0)
    eq(jjenv.calls(fix.work, "jj"), { "--no-pager first", "--no-pager second" })
    fs.remove(fix.dir, { recursive = true })
end)

test("push_main accepts a Change-Id trailer", function()
    local fix = fixture()
    commit(fix.work, "add a change\n\n" .. CHANGE_ID)
    local _, code, err = helper(fix, "push_main", fix.work, "--check")
    eq(code, 0, err)
    eq(remote_main(fix), git(fix.work, "rev-parse", "HEAD~1"))
    fs.remove(fix.dir, { recursive = true })
end)

case("push_tag tags a commit on main and pushes the tag", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local sha = git(fix.work, "rev-parse", "HEAD")
    local out, code, err = helper(fix, "push_tag", "v1.2.3", sha)
    eq(code, 0, err)
    eq(jj_calls(fix):find("::main@gerrit", 1, true) ~= nil, kind == Kind.JJ)
    eq(out, `Tagged v1.2.3 at {sha}.\n`)
    eq(git(fix.remote, "rev-parse", "v1.2.3^{commit}"), sha)
    fs.remove(fix.dir, { recursive = true })
end)

case("push_tag refuses a tag that exists on the remote", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local sha = git(fix.work, "rev-parse", "HEAD")
    eq(select(2, helper(fix, "push_tag", "v1.2.3", sha)), 0)
    git(fix.work, "tag", "-d", "v1.2.3")
    local _, code, err = helper(fix, "push_tag", "v1.2.3", sha)
    eq(code, 1)
    ok(err:find("Tag v1.2.3 already exists.", 1, true), err)
    fs.remove(fix.dir, { recursive = true })
end)

case("push_tag refuses a commit that is not on main", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    commit(fix.work, "unpushed")
    local sha = git(fix.work, "rev-parse", "HEAD")
    local _, code, err = helper(fix, "push_tag", "v1.2.3", sha)
    eq(code, 1)
    ok(err:find("is not on gerrit/main.", 1, true), err)
    fs.remove(fix.dir, { recursive = true })
end)

case("delete_remote_branch prints the tip and deletes the branch", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    git(fix.work, "push", "-q", "gerrit", "HEAD:refs/heads/topic")
    local tip = git(fix.remote, "rev-parse", "refs/heads/topic")
    local out, code, err = helper(fix, "delete_remote_branch", "topic")
    eq(code, 0, err)
    eq(out, `Deleting gerrit/topic at {tip}.\n`)
    eq(jj_calls(fix):find("git fetch --remote gerrit", 1, true) ~= nil, kind == Kind.JJ)
    local _, shown = os.capture({
        "git",
        "-C",
        fix.remote,
        "rev-parse",
        "-q",
        "--verify",
        "refs/heads/topic",
    })
    eq(shown, 1)
    fs.remove(fix.dir, { recursive = true })
end)

case("delete_remote_branch refuses main and a missing branch", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = helper(fix, "delete_remote_branch", "main")
    eq(code, 1)
    ok(err:find("Refused to delete main.", 1, true), err)
    _, code, err = helper(fix, "delete_remote_branch", "nope")
    eq(code, 1)
    ok(err:find("No branch nope exists on gerrit.", 1, true), err)
    eq(remote_main(fix), git(fix.work, "rev-parse", "HEAD"))
    fs.remove(fix.dir, { recursive = true })
end)
