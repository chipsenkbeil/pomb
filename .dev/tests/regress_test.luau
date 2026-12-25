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

local case = jjenv.case
local Kind = jjenv.Kind

local STUB_CI = [[
if [ "$1" = -C ]; then cd "$2" || exit 2; fi
words=
after=
for word in "$@"; do
  if [ -n "$after" ]; then words="$words$word|"; fi
  if [ "$word" = -- ]; then after=1; fi
done
printf '%s' "$words" >'@dir@/words'
printf '%s|' "$@" >'@dir@/args'
cat .ci-baseline/marker >>'@dir@/seen'
pwd -P >'@dir@/where'
cat marker >'@dir@/staged_marker'
cat extra >'@dir@/staged_extra'
if [ -e ignored ]; then echo yes >'@dir@/staged_ignored'; fi
git status --porcelain >'@dir@/staged_status'
git log -1 --format=%H >'@dir@/staged_head'
cat .ci-shipped >'@dir@/shipped'
git -C '@work@' status --porcelain >'@dir@/status_during'
if [ -e '@dir@/fail' ]; then exit 1; fi
exit 0
]]

type Fixture = {
    ---the temporary folder that holds the remote and the work tree
    dir: string,
    ---the work tree on the card branch
    work: string,
    ---the commit the card branched from
    base: string,
    ---the commit main moved to
    moved: string,
}

local git = gitenv.git

local function commit(work: string, body: string): string
    assert(fs.write(`{work}/marker`, `{body}\n`))
    git(work, "add", "marker")
    git(work, "commit", "-q", "-m", body)
    return git(work, "rev-parse", "HEAD")
end

local function fixture(kind: jjenv.Kind): Fixture
    local dir = assert(fs.realpath(testenv.tempdir()))
    local work = `{dir}/work`
    git(dir, "init", "-q", "--bare", "remote.git")
    git(dir, "clone", "-q", "remote.git", "work")
    git(work, "remote", "rename", "origin", "gerrit")
    git(work, "checkout", "-q", "-b", "main")
    testkit.project(work)
    local base = commit(work, "base")
    git(work, "push", "-q", "gerrit", "main")
    git(work, "checkout", "-q", "-b", "card")
    commit(work, "card")
    git(work, "checkout", "-q", "main")
    local moved = commit(work, "moved")
    git(work, "push", "-q", "gerrit", "main")
    git(work, "checkout", "-q", "card")
    assert(fs.write(`{work}/.gitignore`, "ignored\nbin\n"))
    assert(fs.write(`{work}/ignored`, "x\n"))
    assert(fs.write(`{work}/extra`, "extra\n"))
    assert(fs.mkdir(`{work}/bin`))
    local body = STUB_CI:gsub("@dir@", dir):gsub("@work@", work)
    testkit.stub(`{work}/bin/ci`, body)
    if kind == Kind.JJ then
        jjenv.install(work)
    end
    return { dir = dir, work = work, base = base, moved = moved }
end

local function seen(fix: Fixture): string?
    return (fs.read(`{fix.dir}/seen`))
end

local function slurp(path: string): string
    return assert(fs.read(path))
end

case("regress exports the merge-base when the candidate is behind main", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    eq(code, 0, err)
    eq(seen(fix), "base\n")
end)

case("regress prints the full baseline sha for the default", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    eq(code, 0, err)
    ok(err:find(`baseline: {fix.base}\n`, 1, true), err)
end)

case("regress prints the full baseline sha for an explicit REV", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = testenv.command(fix.work, { "regress", "gerrit/main" }, { env = {} })
    eq(code, 0, err)
    ok(err:find(`baseline: {fix.moved}\n`, 1, true), err)
end)

case("regress uses an explicit REV unchanged", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = testenv.command(fix.work, { "regress", "gerrit/main" }, { env = {} })
    eq(code, 0, err)
    eq(seen(fix), "moved\n")
end)

case("regress leaves the working tree untouched", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local before = git(fix.work, "status", "--porcelain")
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    eq(code, 0, err)
    eq((slurp(`{fix.dir}/status_during`):gsub("%s+$", "")), before)
    eq(git(fix.work, "status", "--porcelain"), before)
    ok(not fs.exists(`{fix.work}/.ci-baseline`))
end)

case("regress ships the baseline inside the staged tree", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    eq(code, 0, err)
    ok(fs.read(`{fix.dir}/where`) ~= fix.work)
    eq(seen(fix), "base\n")
    eq(fs.read(`{fix.dir}/staged_marker`), "card\n")
    eq(fs.read(`{fix.dir}/staged_extra`), "extra\n")
    ok(not fs.exists(`{fix.dir}/staged_ignored`))
end)

local function commit_extras(fix: Fixture)
    git(fix.work, "add", "-A")
    git(fix.work, "commit", "-q", "-m", "extras")
end

local function tree_of(fix: Fixture, rev: string): string
    return git(fix.work, "show", "-s", "--format=%T", rev)
end

case("regress should hand ci the staged tree", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    commit_extras(fix)
    local card = git(fix.work, "rev-parse", "HEAD")
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    eq(code, 0, err)
    eq(seen(fix), "base\n")
    eq(tree_of(fix, (slurp(`{fix.dir}/staged_head`):gsub("%s+$", ""))), tree_of(fix, card))
    eq(fs.read(`{fix.dir}/staged_status`), "")
    eq(fs.read(`{fix.dir}/staged_extra`), "extra\n")
end)

case("regress removes the staged tree after a passing run", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    eq(code, 0, err)
    ok(not fs.exists((slurp(`{fix.dir}/where`):gsub("%s+$", ""))))
end)

case("regress removes the staged tree after a failing run", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    assert(fs.write(`{fix.dir}/fail`, ""))
    local _, code = testenv.command(fix.work, { "regress" }, { env = {} })
    ok(code ~= 0)
    ok(not fs.exists((slurp(`{fix.dir}/where`):gsub("%s+$", ""))))
end)

case("regress passes only the named entries to the job", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = testenv.command(fix.work, { "regress", "--only", "a-1,b-2" }, { env = {} })
    eq(code, 0, err)
    eq(slurp(`{fix.dir}/words`), "--only|a-1,b-2|")
    ok(err:find("only: a-1,b-2\n", 1, true), err)
    eq(seen(fix), "base\n")
end)

case("regress passes no only word by default", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    eq(code, 0, err)
    eq(slurp(`{fix.dir}/words`), "")
end)

case("regress vouches for the head tree of a copy with no change", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    commit_extras(fix)
    local tree = git(fix.work, "show", "-s", "--format=%T", "HEAD")
    local _, code, err = testenv.command(fix.work, { "regress", "--only", "a-1" }, { env = {} })
    eq(code, 0, err)
    local args = slurp(`{fix.dir}/args`)
    ok(args:find(`|--source-tree|{tree}|--|--only|a-1|`, 1, true), args)
    ok(not err:find("uncommitted", 1, true), err)
    local jj = table.concat(jjenv.calls(fix.work, "jj"), "\n")
    eq(jj:find("-r @ -T", 1, true) ~= nil, kind == Kind.JJ)
end)

test("regress vouches for the tree of the working-copy commit after a jj edit", function()
    local fix = fixture(Kind.JJ)
    commit_extras(fix)
    local head_tree = tree_of(fix, "HEAD")
    assert(fs.write(`{fix.work}/marker`, "edited\n"))
    assert(fs.write(`{fix.work}/fresh`, "fresh\n"))
    local _, code, err = testenv.command(fix.work, { "regress", "--only", "a-1" }, { env = {} })
    eq(code, 0, err)
    local snapshot = tree_of(fix, (slurp(`{fix.dir}/staged_head`):gsub("%s+$", "")))
    ok(snapshot ~= head_tree)
    ok(git(fix.work, "ls-tree", "--name-only", snapshot):find("fresh", 1, true) ~= nil)
    local args = slurp(`{fix.dir}/args`)
    ok(args:find(`|--source-tree|{snapshot}|--|--only|a-1|`, 1, true), args)
    eq(fs.read(`{fix.dir}/staged_marker`), "edited\n")
    ok(not err:find("uncommitted", 1, true), err)
end)

test("regress vouches for no tree when a tracked file is edited", function()
    local fix = fixture(Kind.GIT)
    commit_extras(fix)
    assert(fs.write(`{fix.work}/marker`, "edited\n"))
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    eq(code, 0, err)
    eq(fs.read(`{fix.dir}/staged_marker`), "edited\n")
    local args = slurp(`{fix.dir}/args`)
    ok(not args:find("--source-tree", 1, true), args)
    ok(err:find("uncommitted changes", 1, true), err)
end)

case("regress names the shipped tree and commit apart from the baseline", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    commit_extras(fix)
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    eq(code, 0, err)
    local head = (slurp(`{fix.dir}/staged_head`):gsub("%s+$", ""))
    local line = `shipped: tree {tree_of(fix, head)} of commit {head}`
    ok(err:find(`{line}\n`, 1, true), err)
    ok(err:find(`baseline: {fix.base}\n`, 1, true), err)
    eq(fs.read(`{fix.dir}/shipped`), `{line}\nbaseline: {fix.base}\n`)
    local args = slurp(`{fix.dir}/args`)
    ok(args:find(`|--source-tree|{tree_of(fix, head)}|`, 1, true), args)
end)

test("regress names no shipped tree for a copy with uncommitted changes", function()
    local fix = fixture(Kind.GIT)
    commit_extras(fix)
    assert(fs.write(`{fix.work}/marker`, "edited\n"))
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    eq(code, 0, err)
    local line = "shipped: no tree, the working copy has uncommitted changes"
    ok(err:find(`{line}\n`, 1, true), err)
    ok(not err:find("of commit", 1, true), err)
    eq(fs.read(`{fix.dir}/shipped`), `{line}\nbaseline: {fix.base}\n`)
    local args = slurp(`{fix.dir}/args`)
    ok(not args:find("--source-tree", 1, true), args)
end)

test("regress vouches for no tree when a new file is added", function()
    local fix = fixture(Kind.GIT)
    commit_extras(fix)
    assert(fs.write(`{fix.work}/fresh`, "fresh\n"))
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    eq(code, 0, err)
    local args = slurp(`{fix.dir}/args`)
    ok(not args:find("--source-tree", 1, true), args)
    ok(err:find("uncommitted changes", 1, true), err)
end)

test("regress refuses an empty only list before it runs the job", function()
    local fix = fixture(Kind.GIT)
    local _, code, err = testenv.command(fix.work, { "regress", "--only", "" }, { env = {} })
    ok(code ~= 0)
    ok(err:find("--only option needs at least one entry id", 1, true), err)
    ok(not fs.exists(`{fix.dir}/words`))
end)

local function git_calls(fix: Fixture): string
    return table.concat(jjenv.calls(fix.work, "git"), "\n")
end

case("regress fetches the baseline through its checkout kind", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    eq(code, 0, err)
    local jj = table.concat(jjenv.calls(fix.work, "jj"), "\n")
    eq(jj:find("git fetch --remote gerrit", 1, true) ~= nil, kind == Kind.JJ)
    eq(git_calls(fix):find("fetch", 1, true) ~= nil, false)
end)

test("regress reads the checkout through jj when .jj exists", function()
    local fix = fixture(Kind.JJ)
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    eq(code, 0, err)
    eq(seen(fix), "base\n")
    local jj = table.concat(jjenv.calls(fix.work, "jj"), "\n")
    ok(jj:find("file list", 1, true), jj)
    ok(jj:find("heads(::@- & ::main@gerrit)", 1, true), jj)
    local gitlog = git_calls(fix)
    ok(not gitlog:find("ls-files", 1, true), gitlog)
    ok(not gitlog:find("merge-base", 1, true), gitlog)
    ok(not gitlog:find(`-C {fix.work} rev-parse HEAD`, 1, true), gitlog)
end)

test("regress resolves an explicit REV through jj when .jj exists", function()
    local fix = fixture(Kind.JJ)
    local _, code, err = testenv.command(fix.work, { "regress", "gerrit/main" }, { env = {} })
    eq(code, 0, err)
    eq(seen(fix), "moved\n")
    local jj = table.concat(jjenv.calls(fix.work, "jj"), "\n")
    ok(jj:find("-r main@gerrit", 1, true), jj)
    ok(not git_calls(fix):find("--verify", 1, true))
end)

test("regress reads the checkout through git when .jj is absent", function()
    local fix = fixture(Kind.GIT)
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    eq(code, 0, err)
    ok(not fs.exists(`{fix.work}/bin/jj.log`))
end)

test("regress exports the baseline through jj without git archive", function()
    local fix = fixture(Kind.JJ)
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    eq(code, 0, err)
    eq(seen(fix), "base\n")
    local jj = table.concat(jjenv.calls(fix.work, "jj"), "\n")
    ok(jj:find("file show", 1, true), jj)
    local gitlog = git_calls(fix)
    ok(not gitlog:find("archive", 1, true), gitlog)
end)
