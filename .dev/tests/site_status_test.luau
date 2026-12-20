--!strict
local fs = require("@dev/fs")
local os = require("@dev/os")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local site = require("@lib/pomb/site")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local ROOT = testkit.root
local KEY = "/keys/pomb_app"
local HOST = `deploy@{site.TUNNEL_HOST}`
local OPTIONS =
    `-i {KEY} -o IdentitiesOnly=yes -o BatchMode=yes -o ConnectTimeout=15 -o LogLevel=ERROR`
local SSH_LINE = `{OPTIONS} {HOST} bash -s\n`

local HEALTHY = table.concat({
    "== units (enabled / active)",
    "pomb-stable.service            enabled    active",
    "pomb-nightly.service           enabled    active",
    "pomb-update@stable.timer       enabled    active",
    "pomb-update@nightly.timer      enabled    active",
    "cloudflared.service            enabled    active",
    "== current release",
    "stable   /opt/pomb/stable/releases/v1.2.3",
    "nightly  /opt/pomb/nightly/releases/nightly-9",
    "== last update",
    "stable   never",
    "nightly  never",
    "== newest pre-update backup",
    "stable   none",
    "nightly  none",
    "== Pomb's own backups (newest file, journal lines mentioning backup)",
    "stable   none, journal lines: 0",
    "nightly  none, journal lines: 0",
    "== setup code in the journal (read it with journalctl -u pomb-<channel>)",
    "stable   absent",
    "nightly  absent",
    "== listening",
    "State  Recv-Q Send-Q Local Address:Port Peer Address:Port",
    "LISTEN 0      1024       127.0.0.1:3001      0.0.0.0:*",
    "== disk",
    "/dev/sda1        50G   12G   36G  25% /",
    "180M    /opt/pomb",
    "42M     /var/lib/pomb",
    "",
}, "\n")

type Box = {
    --- what the fake ssh prints on standard output
    out: string,
    --- what the fake ssh prints on standard error
    err: string,
    --- the exit code of the fake ssh
    code: number,
    --- the first line the fake pass prints, with the password store entry unset in the environment when given
    entry: string?,
}

type Run = {
    --- standard output of dev
    out: string,
    --- exit code of dev
    code: number,
    --- standard error of dev
    err: string,
    --- the arguments ssh was called with, one line per call, or nil when it never ran
    log: string?,
    --- what ssh read on standard input, or nil when it never ran
    stdin: string?,
}

local function status_with_fake_ssh(box: Box): Run
    local dir = assert(fs.realpath(testenv.tempdir()))
    local bin = `{dir}/bin`
    assert(fs.mkdir(bin, { parents = true }))
    assert(fs.write(`{dir}/box.out`, box.out))
    assert(fs.write(`{dir}/box.err`, box.err))
    testkit.stub(
        `{bin}/ssh`,
        table.concat({
            `printf '%s\\n' "$*" >>'{dir}/ssh.log'`,
            `cat >'{dir}/ssh.stdin'`,
            `cat '{dir}/box.out'`,
            `cat '{dir}/box.err' >&2`,
            `exit {box.code}`,
        }, "\n")
    )
    local env = { PATH = `{bin}:{os.getenv("PATH") or ""}`, POMB_KEY = KEY }
    local unset: { string }? = nil
    if box.entry == nil then
        env.POMB_HOST = HOST
    else
        local line = if box.entry == "" then "exit 1" else `echo '{box.entry}'`
        testkit.stub(`{bin}/pass`, line)
        unset = { "POMB_HOST" }
    end
    local out, code, err = testenv.command(ROOT, { "site", "status" }, { env = env, unset = unset })
    local run = {
        out = out,
        code = code,
        err = err,
        log = fs.read(`{dir}/ssh.log`),
        stdin = fs.read(`{dir}/ssh.stdin`),
    }
    fs.remove(dir, { recursive = true })
    return run
end

test("site status prints a healthy box's lines and exits 0", function()
    local run = status_with_fake_ssh({ out = HEALTHY, err = "", code = 0 })
    eq(run.code, 0)
    eq(run.out, HEALTHY)
    eq(run.log, SSH_LINE)
    eq(run.stdin, assert(fs.read(`{ROOT}/.dev/helpers/site_status.sh`)))
end)

test("site status passes a failing box's lines and exit code through", function()
    local err_line = `ssh: connect to host {site.TUNNEL_HOST} port 22: Connection refused\n`
    local run = status_with_fake_ssh({
        out = "== units (enabled / active)\n",
        err = err_line,
        code = 255,
    })
    eq(run.code, 255)
    eq(run.out, "== units (enabled / active)\n")
    ok(run.err:find(err_line, 1, true) ~= nil, run.err)
end)

test("site status takes the ssh user from the password store entry", function()
    local run =
        status_with_fake_ssh({ out = HEALTHY, err = "", code = 0, entry = "deploy@10.0.0.1" })
    eq(run.code, 0)
    eq(run.log, SSH_LINE)
end)

test("site status exits 1 with a message when the password store entry is empty", function()
    local run = status_with_fake_ssh({ out = "", err = "", code = 0, entry = "" })
    eq(run.code, 1)
    eq(run.log, nil)
    ok(
        run.err:find(`The password store entry {site.HOST_ENTRY} is missing or empty.`, 1, true)
            ~= nil,
        run.err
    )
end)

test("site status exits 1 with a message when the password store entry is not user@host", function()
    local run = status_with_fake_ssh({ out = "", err = "", code = 0, entry = "no-at-sign" })
    eq(run.code, 1)
    eq(run.log, nil)
    ok(
        run.err:find(`The password store entry {site.HOST_ENTRY} is not user@host.`, 1, true) ~= nil,
        run.err
    )
end)
