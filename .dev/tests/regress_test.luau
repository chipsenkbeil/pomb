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
if [ "$1" = ps ]; then
  case "$2" in
  base-run) echo "regress-baseline.tgz  1 KiB" ;;
  *) echo "regress-report.tgz  1 KiB" ;;
  esac
  exit 0
fi
if [ "$1" = cp ]; then
  echo "$2" >>'@dir@/cp'
  if [ -e '@dir@/fail_cp' ]; then exit 1; fi
  [ -d "$3" ] || exit 1
  name="${2#*:}"
  tar czf "$3/${name##*/}" -C '@dir@/kept' shots baseline.json seeders
  exit 0
fi
if [ "$1" = -C ]; then cd "$2" || exit 2; fi
job="$7"
echo "$job" >>'@dir@/jobs'
words=
after=
for word in "$@"; do
  if [ -n "$after" ]; then words="$words$word|"; fi
  if [ "$word" = -- ]; then after=1; fi
done
if [ "$job" = regress-baseline ]; then
  echo "run base-run"
  printf '%s' "$words" >'@dir@/baseline_words'
  printf '%s|' "$@" >'@dir@/baseline_args'
  cat marker >>'@dir@/seen'
  pwd -P >'@dir@/baseline_where'
  git show -s --format=%T HEAD >'@dir@/baseline_tree'
  if [ -e extra ]; then echo yes >'@dir@/baseline_extra'; fi
  if [ -e .ci-shipped ]; then echo yes >'@dir@/baseline_shipped'; fi
  if [ -e '@dir@/fail_baseline' ]; then exit 1; fi
  exit 0
fi
echo "run regress-run"
printf '%s' "$words" >'@dir@/words'
printf '%s|' "$@" >'@dir@/args'
pwd -P >'@dir@/where'
cat marker >'@dir@/staged_marker'
cat extra >'@dir@/staged_extra'
if [ -e ignored ]; then echo yes >'@dir@/staged_ignored'; fi
git status --porcelain >'@dir@/staged_status'
git log -1 --format=%H >'@dir@/staged_head'
cat .ci-shipped >'@dir@/shipped'
cat .ci-baseline-shots/baseline.json >'@dir@/shots_seen'
git -C '@work@' status --porcelain >'@dir@/status_during'
if [ -e '@dir@/fail' ]; then exit 1; fi
exit 0
]]

local KEPT_META = '{"chromium":"stub","entries":[],"failed":[]}\n'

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
    assert(fs.mkdir(`{dir}/kept/shots`, { parents = true }))
    assert(fs.mkdir(`{dir}/kept/seeders`))
    assert(fs.write(`{dir}/kept/baseline.json`, KEPT_META))
    local body = STUB_CI:gsub("@dir@", dir):gsub("@work@", work)
    testkit.stub(`{work}/bin/ci`, body)
    if kind == Kind.JJ then
        jjenv.install(work)
    end
    return { dir = dir, work = work, base = base, moved = moved }
end

local function regress(fix: Fixture, ...: string): (string, number, string)
    local words = { "regress", ... }
    return testenv.command(fix.work, words, { env = { HOME = `{fix.dir}/home` } })
end

local function seen(fix: Fixture): string?
    return (fs.read(`{fix.dir}/seen`))
end

local function slurp(path: string): string
    return assert(fs.read(path))
end

local function trimmed(path: string): string
    return (slurp(path):gsub("%s+$", ""))
end

case("regress exports the merge-base when the candidate is behind main", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = regress(fix)
    eq(code, 0, err)
    eq(seen(fix), "base\n")
end)

case("regress prints the full baseline sha for the default", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = regress(fix)
    eq(code, 0, err)
    ok(err:find(`baseline: {fix.base}\n`, 1, true), err)
end)

case("regress prints the full baseline sha for an explicit REV", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = regress(fix, "gerrit/main")
    eq(code, 0, err)
    ok(err:find(`baseline: {fix.moved}\n`, 1, true), err)
end)

case("regress uses an explicit REV unchanged", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = regress(fix, "gerrit/main")
    eq(code, 0, err)
    eq(seen(fix), "moved\n")
end)

case("regress leaves the working tree untouched", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local before = git(fix.work, "status", "--porcelain")
    local _, code, err = regress(fix)
    eq(code, 0, err)
    eq((slurp(`{fix.dir}/status_during`):gsub("%s+$", "")), before)
    eq(git(fix.work, "status", "--porcelain"), before)
    ok(not fs.exists(`{fix.work}/.ci-baseline-shots`))
end)

case("regress ships the candidate with the baseline shots unpacked", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = regress(fix)
    eq(code, 0, err)
    ok(fs.read(`{fix.dir}/where`) ~= fix.work)
    eq(fs.read(`{fix.dir}/staged_marker`), "card\n")
    eq(fs.read(`{fix.dir}/staged_extra`), "extra\n")
    ok(not fs.exists(`{fix.dir}/staged_ignored`))
    eq(fs.read(`{fix.dir}/shots_seen`), KEPT_META)
end)

case("regress runs the baseline job before the regress job", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local out, code, err = regress(fix)
    eq(code, 0, err)
    local first_bare: string? = nil
    local prefixed = 0
    for line in out:gmatch("[^\n]+") do
        if line:sub(1, 4) == "run " and first_bare == nil then
            first_bare = line
        end
        if line:find("base-run", 1, true) then
            ok(line:sub(1, 10) == "baseline: ", `a baseline line has no prefix: {line}`)
            prefixed += 1
        end
    end
    eq(first_bare, "run regress-run")
    ok(prefixed > 0, out)
    eq(fs.read(`{fix.dir}/jobs`), "regress-baseline\nregress\n")
    eq(fs.read(`{fix.dir}/cp`), "base-run:regress-baseline.tgz\n")
    ok(err:find("baseline run: base-run\n", 1, true), err)
end)

case(
    "regress builds the baseline tree from the revision, not the candidate",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        local _, code, err = regress(fix)
        eq(code, 0, err)
        eq(seen(fix), "base\n")
        ok(not fs.exists(`{fix.dir}/baseline_extra`))
        ok(not fs.exists(`{fix.dir}/baseline_shipped`))
        ok(slurp(`{fix.dir}/baseline_args`):find("|run|--tree|local|--job|", 1, true) ~= nil)
    end
)

case(
    "regress stages the baseline tree in a folder named for its tree id",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        local _, code, err = regress(fix)
        eq(code, 0, err)
        local folder =
            `{fix.dir}/home/.cache/pomb/regress-baseline/{trimmed(`{fix.dir}/baseline_tree`)}`
        eq(trimmed(`{fix.dir}/baseline_where`), folder)
    end
)

case("regress stages the same baseline folder for the same files", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, first_code, first_err = regress(fix)
    eq(first_code, 0, first_err)
    local first = trimmed(`{fix.dir}/baseline_where`)
    assert(fs.remove(`{fix.dir}/baseline_where`))
    local _, second_code, second_err = regress(fix)
    eq(second_code, 0, second_err)
    eq(trimmed(`{fix.dir}/baseline_where`), first)
end)

case("regress removes the staged tree after a passing run", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = regress(fix)
    eq(code, 0, err)
    ok(not fs.exists(trimmed(`{fix.dir}/where`)))
    ok(not fs.exists(trimmed(`{fix.dir}/baseline_where`)))
end)

case("regress removes the staged tree after a failing run", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    assert(fs.write(`{fix.dir}/fail`, ""))
    local _, code = regress(fix)
    ok(code ~= 0)
    ok(not fs.exists(trimmed(`{fix.dir}/where`)))
    ok(not fs.exists(trimmed(`{fix.dir}/baseline_where`)))
end)

case("regress passes only the named entries to both jobs", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = regress(fix, "--only", "a-1,b-2")
    eq(code, 0, err)
    eq(slurp(`{fix.dir}/words`), "--only|a-1,b-2|")
    eq(slurp(`{fix.dir}/baseline_words`), "--only|a-1,b-2|")
    ok(err:find("only: a-1,b-2\n", 1, true), err)
    eq(seen(fix), "base\n")
end)

case("regress passes the expected entries to the regress job only", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = regress(fix, "--expect", "a-1,b-2")
    eq(code, 0, err)
    eq(slurp(`{fix.dir}/words`), "--expect|a-1,b-2|")
    eq(slurp(`{fix.dir}/baseline_words`), "")
    ok(err:find("expect: a-1,b-2\n", 1, true), err)
end)

case("regress passes the only and expect words in that order", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = regress(fix, "--only", "a-1", "--expect", "a-1")
    eq(code, 0, err)
    eq(slurp(`{fix.dir}/words`), "--only|a-1|--expect|a-1|")
    eq(slurp(`{fix.dir}/baseline_words`), "--only|a-1|")
end)

case("regress passes no only word by default", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = regress(fix)
    eq(code, 0, err)
    eq(slurp(`{fix.dir}/words`), "")
    eq(slurp(`{fix.dir}/baseline_words`), "")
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
    local _, code, err = regress(fix)
    eq(code, 0, err)
    eq(seen(fix), "base\n")
    eq(tree_of(fix, (slurp(`{fix.dir}/staged_head`):gsub("%s+$", ""))), tree_of(fix, card))
    eq(fs.read(`{fix.dir}/staged_status`), "")
    eq(fs.read(`{fix.dir}/staged_extra`), "extra\n")
end)

case("regress vouches for the head tree of a copy with no change", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    commit_extras(fix)
    local tree = git(fix.work, "show", "-s", "--format=%T", "HEAD")
    local _, code, err = regress(fix, "--only", "a-1")
    eq(code, 0, err)
    local args = slurp(`{fix.dir}/args`)
    ok(args:find(`|run|--tree|{tree}|--job|regress|-f|--|--only|a-1|`, 1, true), args)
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
    local _, code, err = regress(fix, "--only", "a-1")
    eq(code, 0, err)
    local snapshot = tree_of(fix, (slurp(`{fix.dir}/staged_head`):gsub("%s+$", "")))
    ok(snapshot ~= head_tree)
    ok(git(fix.work, "ls-tree", "--name-only", snapshot):find("fresh", 1, true) ~= nil)
    local args = slurp(`{fix.dir}/args`)
    ok(args:find(`|run|--tree|{snapshot}|--job|regress|-f|--|--only|a-1|`, 1, true), args)
    eq(fs.read(`{fix.dir}/staged_marker`), "edited\n")
    ok(not err:find("uncommitted", 1, true), err)
end)

test("regress vouches for no tree when a tracked file is edited", function()
    local fix = fixture(Kind.GIT)
    commit_extras(fix)
    assert(fs.write(`{fix.work}/marker`, "edited\n"))
    local _, code, err = regress(fix)
    eq(code, 0, err)
    eq(fs.read(`{fix.dir}/staged_marker`), "edited\n")
    local args = slurp(`{fix.dir}/args`)
    ok(args:find("|run|--tree|local|--job|regress|", 1, true), args)
    ok(err:find("uncommitted changes", 1, true), err)
end)

case("regress names the shipped tree and commit apart from the baseline", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    commit_extras(fix)
    local _, code, err = regress(fix)
    eq(code, 0, err)
    local head = (slurp(`{fix.dir}/staged_head`):gsub("%s+$", ""))
    local line = `shipped: tree {tree_of(fix, head)} of commit {head}`
    ok(err:find(`{line}\n`, 1, true), err)
    ok(err:find(`baseline: {fix.base}\n`, 1, true), err)
    eq(fs.read(`{fix.dir}/shipped`), `{line}\nbaseline: {fix.base}\n`)
    local args = slurp(`{fix.dir}/args`)
    ok(args:find(`|run|--tree|{tree_of(fix, head)}|--job|regress|`, 1, true), args)
end)

test("regress names no shipped tree for a copy with uncommitted changes", function()
    local fix = fixture(Kind.GIT)
    commit_extras(fix)
    assert(fs.write(`{fix.work}/marker`, "edited\n"))
    local _, code, err = regress(fix)
    eq(code, 0, err)
    local line = "shipped: no tree, the working copy has uncommitted changes"
    ok(err:find(`{line}\n`, 1, true), err)
    ok(not err:find("of commit", 1, true), err)
    eq(fs.read(`{fix.dir}/shipped`), `{line}\nbaseline: {fix.base}\n`)
    local args = slurp(`{fix.dir}/args`)
    ok(args:find("|run|--tree|local|--job|regress|", 1, true), args)
end)

test("regress vouches for no tree when a new file is added", function()
    local fix = fixture(Kind.GIT)
    commit_extras(fix)
    assert(fs.write(`{fix.work}/fresh`, "fresh\n"))
    local _, code, err = regress(fix)
    eq(code, 0, err)
    local args = slurp(`{fix.dir}/args`)
    ok(args:find("|run|--tree|local|--job|regress|", 1, true), args)
    ok(err:find("uncommitted changes", 1, true), err)
end)

test("regress refuses an empty only list before it runs the job", function()
    local fix = fixture(Kind.GIT)
    local _, code, err = regress(fix, "--only", "")
    ok(code ~= 0)
    ok(err:find("--only option needs at least one entry id", 1, true), err)
    ok(not fs.exists(`{fix.dir}/words`))
    ok(not fs.exists(`{fix.dir}/jobs`))
end)

test("regress refuses an empty expect list before it runs a job", function()
    local fix = fixture(Kind.GIT)
    local _, code, err = regress(fix, "--expect", "")
    eq(code, 1, err)
    ok(err:find("--expect option needs at least one entry id", 1, true), err)
    ok(not fs.exists(`{fix.dir}/jobs`))
end)

test("regress refuses the expect list beside a question", function()
    local fix = fixture(Kind.GIT)
    local _, code, err = regress(fix, "--touches", "--expect", "a-1")
    eq(code, 1, err)
    ok(err:find("questions take no --expect", 1, true), err)
    ok(not fs.exists(`{fix.dir}/jobs`))
end)

test("regress stops with the run id when the baseline job fails", function()
    local fix = fixture(Kind.GIT)
    assert(fs.write(`{fix.dir}/fail_baseline`, ""))
    local _, code, err = regress(fix)
    ok(code ~= 0)
    ok(err:find("baseline run: base-run\n", 1, true), err)
    ok(err:find("regress-baseline job failed in run base-run", 1, true), err)
    eq(fs.read(`{fix.dir}/jobs`), "regress-baseline\n")
    ok(not fs.exists(`{fix.dir}/cp`))
    ok(not fs.exists(`{fix.dir}/where`))
    ok(not fs.exists(trimmed(`{fix.dir}/baseline_where`)))
end)

test("regress stops with the run id when the baseline shots cannot be pulled", function()
    local fix = fixture(Kind.GIT)
    assert(fs.write(`{fix.dir}/fail_cp`, ""))
    local _, code, err = regress(fix)
    ok(code ~= 0)
    ok(err:find("Cannot copy regress-baseline.tgz from the baseline run base-run", 1, true), err)
    eq(fs.read(`{fix.dir}/jobs`), "regress-baseline\n")
    ok(not fs.exists(`{fix.dir}/where`))
end)

local function git_calls(fix: Fixture): string
    return table.concat(jjenv.calls(fix.work, "git"), "\n")
end

case("regress fetches the baseline through its checkout kind", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = regress(fix)
    eq(code, 0, err)
    local jj = table.concat(jjenv.calls(fix.work, "jj"), "\n")
    eq(jj:find("git fetch --remote gerrit", 1, true) ~= nil, kind == Kind.JJ)
    eq(git_calls(fix):find("fetch", 1, true) ~= nil, false)
end)

case("regress refuses a remote of record the checkout lacks", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    git(fix.work, "config", "forge.remote", "nosuch")
    local _, code, err = regress(fix)
    eq(code, 1, err)
    ok(
        err:lower():find("remote of record nosuch is not a remote of this repo.", 1, true) ~= nil,
        err
    )
    eq(seen(fix), nil)
    ok(not fs.exists(`{fix.dir}/jobs`))
    ok(not fs.exists(`{fix.dir}/cp`))
end)

test("regress reads the checkout through jj when .jj exists", function()
    local fix = fixture(Kind.JJ)
    local _, code, err = regress(fix)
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
    local _, code, err = regress(fix, "gerrit/main")
    eq(code, 0, err)
    eq(seen(fix), "moved\n")
    local jj = table.concat(jjenv.calls(fix.work, "jj"), "\n")
    ok(jj:find("-r main@gerrit", 1, true), jj)
    ok(not git_calls(fix):find("--verify", 1, true))
end)

test("regress reads the checkout through git when .jj is absent", function()
    local fix = fixture(Kind.GIT)
    local _, code, err = regress(fix)
    eq(code, 0, err)
    ok(not fs.exists(`{fix.work}/bin/jj.log`))
end)

test("regress exports the baseline through jj without git archive", function()
    local fix = fixture(Kind.JJ)
    local _, code, err = regress(fix)
    eq(code, 0, err)
    eq(seen(fix), "base\n")
    local jj = table.concat(jjenv.calls(fix.work, "jj"), "\n")
    ok(jj:find("file show", 1, true), jj)
    local gitlog = git_calls(fix)
    ok(not gitlog:find("archive", 1, true), gitlog)
end)
