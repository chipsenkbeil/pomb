--!nonstrict
-- Strict fails on untyped parameters and string? results of fs and env reads: add Luau types to the signatures and narrow the optionals, then switch to --!strict
local devos = require("@dev/os")
local fs = require("@dev/fs")
local t = require("@dev/testing")
local testenv = require("@dev/testenv")
local gitenv = require("@lib/pomb/gitenv")
local jjenv = require("@lib/pomb/jjenv")
local testkit = require("@lib/pomb/testkit")

devos.defaults.env = gitenv.env

local case = jjenv.case
local Kind = jjenv.Kind

local STUB_CI = [[
if [ "$1" = -C ]; then cd "$2" || exit 2; fi
cat .ci-baseline/marker >>'@dir@/seen'
pwd -P >'@dir@/where'
cat marker >'@dir@/staged_marker'
cat extra >'@dir@/staged_extra'
if [ -e ignored ]; then echo yes >'@dir@/staged_ignored'; fi
git status --porcelain >'@dir@/staged_status'
git log -1 --format=%H >'@dir@/staged_head'
git -C '@work@' status --porcelain >'@dir@/status_during'
if [ -e '@dir@/fail' ]; then exit 1; fi
exit 0
]]

local git = gitenv.git

local function commit(work, body)
    assert(fs.write(work .. "/marker", body .. "\n"))
    git(work, "add", "marker")
    git(work, "commit", "-q", "-m", body)
    return git(work, "rev-parse", "HEAD")
end

local function fixture(kind)
    local dir = assert(fs.realpath(testenv.tempdir()))
    local work = dir .. "/work"
    git(dir, "init", "-q", "--bare", "remote.git")
    git(dir, "clone", "-q", "remote.git", "work")
    git(work, "remote", "rename", "origin", "gerrit")
    git(work, "checkout", "-q", "-b", "main")
    assert(fs.symlink(testkit.root .. "/.dev", work .. "/.dev"))
    assert(fs.symlink(testkit.root .. "/.luaurc", work .. "/.luaurc"))
    local base = commit(work, "base")
    git(work, "push", "-q", "gerrit", "main")
    git(work, "checkout", "-q", "-b", "card")
    commit(work, "card")
    git(work, "checkout", "-q", "main")
    local moved = commit(work, "moved")
    git(work, "push", "-q", "gerrit", "main")
    git(work, "checkout", "-q", "card")
    assert(fs.write(work .. "/.gitignore", "ignored\n"))
    assert(fs.write(work .. "/ignored", "x\n"))
    assert(fs.write(work .. "/extra", "extra\n"))
    assert(fs.mkdir(work .. "/bin"))
    local body = STUB_CI:gsub("@dir@", dir):gsub("@work@", work)
    testkit.stub(work .. "/bin/ci", body)
    if kind == Kind.JJ then
        jjenv.install(work)
    end
    return { dir = dir, work = work, base = base, moved = moved }
end

local function seen(fix)
    return fs.read(fix.dir .. "/seen")
end

case("regress exports the merge-base when the candidate is behind main", function(kind)
    local fix = fixture(kind)
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    t.eq(code, 0, err)
    t.eq(seen(fix), "base\n")
end)

case("regress prints the full baseline sha for the default", function(kind)
    local fix = fixture(kind)
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    t.eq(code, 0, err)
    t.ok(err:find("baseline: " .. fix.base .. "\n", 1, true), err)
end)

case("regress prints the full baseline sha for an explicit REV", function(kind)
    local fix = fixture(kind)
    local _, code, err = testenv.command(fix.work, { "regress", "gerrit/main" }, { env = {} })
    t.eq(code, 0, err)
    t.ok(err:find("baseline: " .. fix.moved .. "\n", 1, true), err)
end)

case("regress uses an explicit REV unchanged", function(kind)
    local fix = fixture(kind)
    local _, code, err = testenv.command(fix.work, { "regress", "gerrit/main" }, { env = {} })
    t.eq(code, 0, err)
    t.eq(seen(fix), "moved\n")
end)

case("regress leaves the working tree untouched", function(kind)
    local fix = fixture(kind)
    local before = git(fix.work, "status", "--porcelain")
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    t.eq(code, 0, err)
    t.eq((fs.read(fix.dir .. "/status_during"):gsub("%s+$", "")), before)
    t.eq(git(fix.work, "status", "--porcelain"), before)
    t.ok(not fs.exists(fix.work .. "/.ci-baseline"))
end)

case("regress ships the baseline inside the staged tree", function(kind)
    local fix = fixture(kind)
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    t.eq(code, 0, err)
    t.ok(fs.read(fix.dir .. "/where") ~= fix.work)
    t.eq(seen(fix), "base\n")
    t.eq(fs.read(fix.dir .. "/staged_marker"), "card\n")
    t.eq(fs.read(fix.dir .. "/staged_extra"), "extra\n")
    t.ok(not fs.exists(fix.dir .. "/staged_ignored"))
end)

case("regress should hand ci the staged tree", function(kind)
    local fix = fixture(kind)
    local card = git(fix.work, "rev-parse", "HEAD")
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    t.eq(code, 0, err)
    t.eq(seen(fix), "base\n")
    t.eq((fs.read(fix.dir .. "/staged_head"):gsub("%s+$", "")), card)
    t.eq(fs.read(fix.dir .. "/staged_status"), "")
    t.eq(fs.read(fix.dir .. "/staged_extra"), "extra\n")
end)

case("regress removes the staged tree after a passing run", function(kind)
    local fix = fixture(kind)
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    t.eq(code, 0, err)
    t.ok(not fs.exists((fs.read(fix.dir .. "/where"):gsub("%s+$", ""))))
end)

case("regress removes the staged tree after a failing run", function(kind)
    local fix = fixture(kind)
    assert(fs.write(fix.dir .. "/fail", ""))
    local _, code = testenv.command(fix.work, { "regress" }, { env = {} })
    t.ok(code ~= 0)
    t.ok(not fs.exists((fs.read(fix.dir .. "/where"):gsub("%s+$", ""))))
end)

local function git_calls(fix)
    return table.concat(testenv.calls(fix.work, "git"), "\n")
end

case("regress fetches the baseline through its checkout kind", function(kind)
    local fix = fixture(kind)
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    t.eq(code, 0, err)
    local jj = table.concat(testenv.calls(fix.work, "jj"), "\n")
    t.eq(jj:find("git fetch --remote gerrit", 1, true) ~= nil, kind == Kind.JJ)
    t.eq(git_calls(fix):find("fetch", 1, true) ~= nil, false)
end)

t.test("regress reads the checkout through jj when .jj exists", function()
    local fix = fixture(Kind.JJ)
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    t.eq(code, 0, err)
    t.eq(seen(fix), "base\n")
    local jj = table.concat(testenv.calls(fix.work, "jj"), "\n")
    t.ok(jj:find("file list", 1, true), jj)
    t.ok(jj:find("heads(::@- & ::main@gerrit)", 1, true), jj)
    local gitlog = git_calls(fix)
    t.ok(not gitlog:find("ls-files", 1, true), gitlog)
    t.ok(not gitlog:find("merge-base", 1, true), gitlog)
    t.ok(not gitlog:find("rev-parse HEAD", 1, true), gitlog)
end)

t.test("regress resolves an explicit REV through jj when .jj exists", function()
    local fix = fixture(Kind.JJ)
    local _, code, err = testenv.command(fix.work, { "regress", "gerrit/main" }, { env = {} })
    t.eq(code, 0, err)
    t.eq(seen(fix), "moved\n")
    local jj = table.concat(testenv.calls(fix.work, "jj"), "\n")
    t.ok(jj:find("-r main@gerrit", 1, true), jj)
    t.ok(not git_calls(fix):find("--verify", 1, true))
end)

t.test("regress reads the checkout through git when .jj is absent", function()
    local fix = fixture(Kind.GIT)
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    t.eq(code, 0, err)
    t.ok(not fs.exists(fix.work .. "/bin/jj.log"))
end)

t.test("regress exports the baseline through jj without git archive", function()
    local fix = fixture(Kind.JJ)
    local _, code, err = testenv.command(fix.work, { "regress" }, { env = {} })
    t.eq(code, 0, err)
    t.eq(seen(fix), "base\n")
    local jj = table.concat(testenv.calls(fix.work, "jj"), "\n")
    t.ok(jj:find("file show", 1, true), jj)
    local gitlog = git_calls(fix)
    t.ok(not gitlog:find("archive", 1, true), gitlog)
end)
