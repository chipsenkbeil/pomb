--!strict
local fs = require("@dev/fs")
local gitenv = require("@lib/pomb/gitenv")
local jjenv = require("@lib/pomb/jjenv")
local os = require("@dev/os")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local vcs = require("@lib/pomb/vcs")
local test, eq, ok = testing.test, testing.eq, testing.ok

os.defaults.env = gitenv.env

local git = gitenv.git
local Kind = jjenv.Kind

type Fixture = {
    ---the work tree on the card branch
    work: string,
    ---the commit the remote main started from
    base: string,
    ---the commit the card branch ends on
    head: string,
    ---the commit the remote main moved to
    moved: string,
}

local function with_path(work: string, body: () -> ())
    local env: { [string]: number | string } = {}
    for name, value in pairs(gitenv.env) do
        env[name] = value
    end
    env.PATH = `{work}/bin:{assert(os.getenv("PATH"))}`
    local saved = os.defaults.env
    os.defaults.env = env
    local passed: boolean, err: any = pcall(body)
    os.defaults.env = saved
    assert(passed, err)
end

local function fixture(kind: jjenv.Kind): Fixture
    local dir = assert(fs.realpath(testenv.tempdir()))
    local work = dir .. "/work"
    git(dir, "init", "-q", "--bare", "remote.git")
    git(dir, "clone", "-q", "remote.git", "work")
    git(work, "remote", "rename", "origin", "gerrit")
    git(work, "checkout", "-q", "-b", "main")
    assert(fs.write(work .. "/tracked", "tracked\n"))
    git(work, "add", "tracked")
    git(work, "commit", "-q", "-m", "base")
    local base = git(work, "rev-parse", "HEAD")
    git(work, "push", "-q", "gerrit", "main")
    git(work, "checkout", "-q", "-b", "card")
    assert(fs.write(work .. "/tracked", "card\n"))
    git(work, "commit", "-q", "-am", "card")
    local head = git(work, "rev-parse", "HEAD")
    git(work, "checkout", "-q", "main")
    assert(fs.write(work .. "/other", "other\n"))
    git(work, "add", "other")
    git(work, "commit", "-q", "-m", "moved")
    local moved = git(work, "rev-parse", "HEAD")
    git(work, "push", "-q", "gerrit", "main")
    git(work, "checkout", "-q", "card")
    assert(fs.write(work .. "/.gitignore", "ignored\n"))
    assert(fs.write(work .. "/ignored", "x\n"))
    assert(fs.write(work .. "/extra", "extra\n"))
    if kind == Kind.JJ then
        jjenv.install(work)
    end
    return { work = work, base = base, head = head, moved = moved }
end

local function case(name: string, body: (fix: Fixture, kind: jjenv.Kind) -> ())
    jjenv.case(name, function(kind: jjenv.Kind)
        local fix = fixture(kind)
        with_path(fix.work, function()
            body(fix, kind)
        end)
    end)
end

local function jj_calls(fix: Fixture): string
    return table.concat(jjenv.calls(fix.work, "jj"), "\n")
end

case(
    "stage copies the tracked and new files but not the ignored ones",
    function(fix: Fixture, kind: jjenv.Kind)
        local tree = assert(fs.realpath(testenv.tempdir()))
        eq(vcs.stage(fix.work, tree), 0)
        eq(fs.read(tree .. "/tracked"), "card\n")
        eq(fs.read(tree .. "/extra"), "extra\n")
        ok(not fs.exists(tree .. "/ignored"))
        eq(jj_calls(fix):find("file list", 1, true) ~= nil, kind == Kind.JJ)
    end
)

case("stage skips a listed file that is gone", function(fix: Fixture)
    assert(fs.remove(fix.work .. "/extra"))
    git(fix.work, "add", "-N", "tracked")
    assert(fs.remove(fix.work .. "/tracked"))
    local tree = assert(fs.realpath(testenv.tempdir()))
    eq(vcs.stage(fix.work, tree), 0)
    ok(not fs.exists(tree .. "/tracked"))
end)

case("head names the checked-out commit in full", function(fix: Fixture, kind: jjenv.Kind)
    eq(vcs.head(fix.work), fix.head)
    eq(jj_calls(fix):find("-r @-", 1, true) ~= nil, kind == Kind.JJ)
end)

test("head is nil outside a repository", function()
    local dir = assert(fs.realpath(testenv.tempdir()))
    eq(vcs.head(dir), nil)
end)

case(
    "merge_base finds the common ancestor with the remote main",
    function(fix: Fixture, kind: jjenv.Kind)
        eq(vcs.merge_base(fix.work, "gerrit/main"), fix.base)
        eq(jj_calls(fix):find("main@gerrit", 1, true) ~= nil, kind == Kind.JJ)
    end
)

case("merge_base is nil for an unknown remote branch", function(fix: Fixture)
    eq(vcs.merge_base(fix.work, "gerrit/missing"), nil)
end)

case("is_ancestor holds for a commit on the remote main", function(fix: Fixture, kind: jjenv.Kind)
    eq(vcs.is_ancestor(fix.work, fix.base, "gerrit/main"), true)
    eq(vcs.is_ancestor(fix.work, fix.moved, "gerrit/main"), true)
    eq(jj_calls(fix):find("::main@gerrit", 1, true) ~= nil, kind == Kind.JJ)
end)

case("is_ancestor fails for a commit the remote main lacks", function(fix: Fixture)
    eq(vcs.is_ancestor(fix.work, fix.head, "gerrit/main"), false)
end)

case("is_ancestor fails for an unknown remote branch", function(fix: Fixture)
    eq(vcs.is_ancestor(fix.work, fix.base, "gerrit/missing"), false)
end)

case(
    "fetch updates the remote branch through its checkout kind",
    function(fix: Fixture, kind: jjenv.Kind)
        local dir = assert(fix.work:match("^(.*)/work$"))
        git(dir, "clone", "-q", "-b", "main", "remote.git", "other")
        local other = dir .. "/other"
        assert(fs.write(other .. "/newer", "newer\n"))
        git(other, "add", "newer")
        git(other, "commit", "-q", "-m", "newer")
        local newer = git(other, "rev-parse", "HEAD")
        git(other, "push", "-q", "origin", "HEAD:main")
        eq(vcs.fetch(fix.work, "gerrit"), 0)
        eq(git(fix.work, "rev-parse", "gerrit/main") == newer, kind == Kind.GIT)
        eq(jj_calls(fix):find("git fetch --remote gerrit", 1, true) ~= nil, kind == Kind.JJ)
    end
)

case("resolve names a revision as a full commit id", function(fix: Fixture, kind: jjenv.Kind)
    eq(vcs.resolve(fix.work, "gerrit/main"), fix.moved)
    eq(vcs.resolve(fix.work, fix.base), fix.base)
    eq(jj_calls(fix):find("-r main@gerrit", 1, true) ~= nil, kind == Kind.JJ)
end)

case("resolve is nil for a revision that names no commit", function(fix: Fixture)
    eq(vcs.resolve(fix.work, "nowhere"), nil)
end)

case("show reads a file at a commit", function(fix: Fixture, kind: jjenv.Kind)
    eq(vcs.show(fix.work, fix.head, "tracked"), "card\n")
    eq(vcs.show(fix.work, fix.base, "tracked"), "tracked\n")
    eq(vcs.show(fix.work, fix.moved, "other"), "other\n")
    eq(jj_calls(fix):find(`file show -r {fix.head} tracked`, 1, true) ~= nil, kind == Kind.JJ)
end)

case("show is nil for a missing file or commit", function(fix: Fixture)
    eq(vcs.show(fix.work, fix.base, "other"), nil)
    eq(vcs.show(fix.work, "nowhere", "tracked"), nil)
end)

case("repo_root names the main checkout", function(fix: Fixture, kind: jjenv.Kind)
    eq(vcs.repo_root(fix.work), fix.work)
    eq(jj_calls(fix):find("git root", 1, true) ~= nil, kind == Kind.JJ)
end)

case("repo_root names the main checkout from a linked worktree", function(fix: Fixture)
    local linked = assert(fix.work:match("^(.*)/work$")) .. "/linked"
    git(fix.work, "worktree", "add", "-q", "--detach", linked, fix.base)
    eq(vcs.repo_root(linked), fix.work)
end)

test("repo_root is nil outside a repository", function()
    local dir = assert(fs.realpath(testenv.tempdir()))
    eq(vcs.repo_root(dir), nil)
end)

case("last_tag names the nearest tag matching the glob", function(fix: Fixture, kind: jjenv.Kind)
    git(fix.work, "tag", "-a", "v1", "-m", "first", fix.base)
    git(fix.work, "tag", "-a", "batch-1", "-m", "batch", fix.base)
    git(fix.work, "tag", "-a", "batch-2", "-m", "batch", fix.moved)
    eq(vcs.last_tag(fix.work, fix.moved, "v*"), "v1")
    eq(jj_calls(fix):find('tags(glob:"v*")', 1, true) ~= nil, kind == Kind.JJ)
end)

case("last_tag is nil when no tag matches", function(fix: Fixture)
    git(fix.work, "tag", "-a", "batch-1", "-m", "batch", fix.moved)
    eq(vcs.last_tag(fix.work, fix.moved, "v*"), nil)
end)

case(
    "count_between counts the commits past the exclusive side",
    function(fix: Fixture, kind: jjenv.Kind)
        git(fix.work, "tag", "-a", "v1", "-m", "first", fix.base)
        eq(vcs.count_between(fix.work, "v1", fix.moved), 1)
        eq(vcs.count_between(fix.work, fix.moved, fix.moved), 0)
        eq(jj_calls(fix):find("-r v1..", 1, true) ~= nil, kind == Kind.JJ)
    end
)

case("count_between is nil for a revision that names no commit", function(fix: Fixture)
    eq(vcs.count_between(fix.work, "nowhere", fix.moved), nil)
end)

case("export writes the files of REV under the prefix", function(fix: Fixture, kind: jjenv.Kind)
    local tree = assert(fs.realpath(testenv.tempdir()))
    eq(vcs.export(fix.work, fix.moved, tree, "base/"), 0)
    eq(fs.read(tree .. "/base/tracked"), "tracked\n")
    eq(fs.read(tree .. "/base/other"), "other\n")
    ok(not fs.exists(tree .. "/base/extra"))
    ok(not fs.exists(tree .. "/base/ignored"))
    eq(jj_calls(fix):find("file show", 1, true) ~= nil, kind == Kind.JJ)
end)

case("export fails for a revision that does not exist", function(fix: Fixture)
    local tree = assert(fs.realpath(testenv.tempdir()))
    ok(vcs.export(fix.work, "nowhere", tree, "base/") ~= 0)
end)
