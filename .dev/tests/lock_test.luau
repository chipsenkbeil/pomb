--!strict
local fs = require("@dev/fs")
local gitenv = require("@lib/pomb/gitenv")
local jjenv = require("@lib/pomb/jjenv")
local lock = require("@lib/pomb/lock")
local os = require("@dev/os")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

os.defaults.env = gitenv.env
os.defaults.unset = { "DEV_AGENT" }

local case = jjenv.case
local Kind = jjenv.Kind

local git = gitenv.git

local STUB_CI = [[
case "$1" in
-C)
    cd "$2" || exit 2
    pwd -P >'@dir@/where'
    echo "$@" >'@dir@/args'
    git -C '@work@' status --porcelain >'@dir@/status_during'
    echo "run 7"
    if [ -e '@dir@/fail' ]; then exit 1; fi
    exit 0
    ;;
ps)
    echo "  Cargo.lock  1 KiB"
    exit 0
    ;;
cp)
    echo "$2" >'@dir@/copied'
    printf 'fetched\n' >"$3/Cargo.lock"
    exit 0
    ;;
esac
exit 3
]]

type Fixture = {
    ---the temporary folder that holds the work tree
    dir: string,
    ---the git work tree that runs this checkout's `.dev`
    work: string,
}

local function fixture(kind: jjenv.Kind): Fixture
    local dir = assert(fs.realpath(testenv.tempdir()))
    local work = dir .. "/work"
    assert(fs.mkdir(work))
    git(work, "init", "-q")
    testkit.project(work)
    assert(fs.write(work .. "/Cargo.lock", "original\n"))
    assert(fs.write(work .. "/other", "other\n"))
    git(work, "add", "Cargo.lock", "other")
    git(work, "commit", "-q", "-m", "base")
    assert(fs.mkdir(work .. "/bin"))
    local body = STUB_CI:gsub("@dir@", dir):gsub("@work@", work)
    testkit.stub(work .. "/bin/ci", body)
    if kind == Kind.JJ then
        jjenv.install(work)
    end
    return { dir = dir, work = work }
end

case("lock refuses a missing package", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code = testenv.command(fix.work, { "lock" })
    eq(code, 2)
    ok(not fs.exists(fix.dir .. "/where"))
    eq(fs.read(fix.work .. "/Cargo.lock"), "original\n")
end)

case("lock writes the fetched lock file", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local before = git(fix.work, "status", "--porcelain")
    local words = { "lock", "webauthn-rs", "--precise", "0.6.2" }
    local _, code, err = testenv.command(fix.work, words)
    eq(code, 0, err)
    eq(fs.read(fix.work .. "/Cargo.lock"), "fetched\n")
    eq(fs.read(fix.work .. "/other"), "other\n")
    local expected = " M Cargo.lock\n" .. before
    eq(git(fix.work, "status", "--porcelain"), expected)
    ok(err:find("run: 7\n", 1, true), err)
    ok(
        (
            assert(fs.read(fix.dir .. "/args")):find(
                "run --tree local --job lock -f -- webauthn-rs 0.6.2",
                1,
                true
            )
        )
    )
end)

case("lock removes the temp dir after a passing run", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = testenv.command(fix.work, { "lock", "webauthn-rs" })
    eq(code, 0, err)
    ok(not fs.exists((assert(fs.read(fix.dir .. "/where")):gsub("%s+$", ""))))
end)

case("lock removes the temp dir after a failing run", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    assert(fs.write(fix.dir .. "/fail", ""))
    local _, code = testenv.command(fix.work, { "lock", "webauthn-rs" })
    ok(code ~= 0)
    ok(not fs.exists((assert(fs.read(fix.dir .. "/where")):gsub("%s+$", ""))))
    eq(fs.read(fix.work .. "/Cargo.lock"), "original\n")
end)

test("lock stages the working copy through jj when .jj exists", function()
    local fix = fixture(Kind.JJ)
    local _, code, err = testenv.command(fix.work, { "lock", "webauthn-rs" })
    eq(code, 0, err)
    local jj = table.concat(jjenv.calls(fix.work, "jj"), "\n")
    ok(jj:find("file list", 1, true), jj)
    ok(not table.concat(jjenv.calls(fix.work, "git"), "\n"):find("ls-files", 1, true))
end)

test("lock stages the working copy through git when .jj is absent", function()
    local fix = fixture(Kind.GIT)
    local _, code, err = testenv.command(fix.work, { "lock", "webauthn-rs" })
    eq(code, 0, err)
    ok(not fs.exists(fix.work .. "/bin/jj.log"))
end)

local function lock_repo(): string
    local dir = assert(fs.realpath(testenv.tempdir()))
    assert(fs.mkdir(dir .. "/.dev"))
    return dir
end

local function exited_pid(): number
    local out = os.capture({ "sh", "-c", "echo $$" })
    return assert(tonumber(out))
end

local function holder_of(repo: string): lock.LandHolder
    return assert(lock.land.holder(repo))
end

test("the land lock should name the card and pid of its taker", function()
    local repo = lock_repo()
    eq(lock.land.holder(repo), nil)
    ok(lock.land.take(repo, "abc123"))
    eq(lock.land.path(repo), repo .. "/.dev/land.lock")
    local holder = holder_of(repo)
    eq(holder.card, "abc123")
    eq(holder.pid, os.getpid())
    ok(lock.land.alive(holder))
    fs.remove(repo, { recursive = true })
end)

test("the land lock should record the gate of its holder", function()
    local repo = lock_repo()
    ok(lock.land.take(repo, "abc123"))
    eq(holder_of(repo).gate, nil)
    lock.land.note_gate(repo, "lint")
    local holder = holder_of(repo)
    eq(holder.gate, "lint")
    eq(holder.card, "abc123")
    eq(holder.pid, os.getpid())
    lock.land.note_gate(repo, "test")
    eq(holder_of(repo).gate, "test")
    assert(fs.write(lock.land.path(repo), "card=first pid=1\n"))
    lock.land.note_gate(repo, "lint")
    eq(fs.read(lock.land.path(repo)), "card=first pid=1\n")
    fs.remove(repo, { recursive = true })
end)

test("the land lock should refuse a second take and keep the first holder", function()
    local repo = lock_repo()
    assert(fs.write(lock.land.path(repo), "card=first pid=1\n"))
    ok(not lock.land.take(repo, "second"))
    eq(holder_of(repo).card, "first")
    ok(not fs.exists(("%s.%d"):format(lock.land.path(repo), os.getpid())))
    fs.remove(repo, { recursive = true })
end)

test("the land lock should call a dead or unparsable holder not alive", function()
    local repo = lock_repo()
    assert(fs.write(lock.land.path(repo), ("card=old pid=%d\n"):format(exited_pid())))
    ok(not lock.land.alive(holder_of(repo)))
    assert(fs.write(lock.land.path(repo), "garbage\n"))
    local holder = holder_of(repo)
    eq(holder.card, "?")
    ok(not lock.land.alive(holder))
    fs.remove(repo, { recursive = true })
end)

test("the land lock should drop only a lock this process holds", function()
    local repo = lock_repo()
    assert(fs.write(lock.land.path(repo), "card=other pid=1\n"))
    lock.land.drop(repo)
    eq(holder_of(repo).card, "other")
    lock.land.clear(repo, { card = "mismatch", pid = 1 })
    eq(holder_of(repo).card, "other")
    lock.land.clear(repo, holder_of(repo))
    ok(not fs.exists(lock.land.path(repo)))
    ok(lock.land.take(repo, "mine"))
    lock.land.drop(repo)
    ok(not fs.exists(lock.land.path(repo)))
    fs.remove(repo, { recursive = true })
end)

local function ticket_file(repo: string, n: number, pid: number, card: string)
    local path = ("%s/.dev/land.lock.ticket.%d.%d"):format(repo, n, pid)
    assert(fs.write(path, ("card=%s pid=%d\n"):format(card, pid)))
end

local function numbers(queue: { lock.Ticket }): string
    local found: { string } = {}
    for _, ticket in ipairs(queue) do
        found[#found + 1] = tostring(ticket.n)
    end
    return table.concat(found, ",")
end

local SLEEPER_POLL_SECS = 0.05
local SLEEPER_WAIT_SECS = 20

local function sleeper(repo: string): (os.Process, number)
    local file = repo .. "/sleeper-pid"
    local proc = assert(
        os.spawn({ "sh", "-c", [[echo $$ >"$1.tmp"; mv "$1.tmp" "$1"; exec sleep 60]], "sh", file })
    )
    for _ = 1, math.ceil(SLEEPER_WAIT_SECS / SLEEPER_POLL_SECS) do
        local pid = tonumber((fs.read(file) or ""):match("^(%d+)"))
        if pid then
            return proc, pid
        end
        os.nap(SLEEPER_POLL_SECS)
    end
    proc:kill()
    error("the sleeper never wrote its pid")
end

test("the land queue should order tickets by number then pid", function()
    local repo = lock_repo()
    local other, other_pid = sleeper(repo)
    local me = os.getpid()
    ticket_file(repo, 10, me, "ten")
    ticket_file(repo, 2, me, "two")
    ticket_file(repo, 9, me, "nine-me")
    ticket_file(repo, 9, other_pid, "nine-other")
    ticket_file(repo, 5, exited_pid(), "gone")
    local queue = lock.land.queue(repo)
    other:kill()
    eq(numbers(queue), "2,9,9,10")
    eq(queue[2].pid < queue[3].pid, true)
    eq(queue[1].card, "two")
    eq(queue[4].card, "ten")
    fs.remove(repo, { recursive = true })
end)

test("the land queue should remove a ticket whose process is gone", function()
    local repo = lock_repo()
    local gone = exited_pid()
    ticket_file(repo, 1, gone, "gone")
    ticket_file(repo, 2, os.getpid(), "live")
    eq(numbers(lock.land.queue(repo)), "2")
    ok(not fs.exists(("%s/.dev/land.lock.ticket.1.%d"):format(repo, gone)))
    fs.remove(repo, { recursive = true })
end)

test("the land queue should join one past the highest ticket and leave only its own", function()
    local repo = lock_repo()
    local other, other_pid = sleeper(repo)
    eq(lock.land.join(repo, "first"), 1)
    ticket_file(repo, 7, other_pid, "other")
    eq(lock.land.join(repo, "second"), 8)
    eq(numbers(lock.land.queue(repo)), "1,7,8")
    lock.land.leave(repo)
    local left = lock.land.queue(repo)
    other:kill()
    eq(numbers(left), "7")
    eq(left[1].card, "other")
    fs.remove(repo, { recursive = true })
end)

test("gitignore should ignore the land lock and its staged files", function()
    local text = assert(fs.read(testkit.root .. "/.gitignore"))
    ok((text:find("\n.dev/land.lock\n", 1, true)))
    ok((text:find("\n.dev/land.lock.*\n", 1, true)))
end)
