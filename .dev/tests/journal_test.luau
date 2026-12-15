--!strict
local fs = require("@dev/fs")
local os = require("@dev/os")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local ROOT = testkit.root

local function journal_with_fake_ssh(args: { string }): (number, string, string?)
    local dir = assert(fs.realpath(testenv.tempdir()))
    local bin = `{dir}/bin`
    assert(fs.mkdir(bin, { parents = true }))
    testkit.stub(`{bin}/ssh`, `echo "$@" >>'{dir}/ssh.log'`)
    local words = { "journal" }
    for _, word in ipairs(args) do
        words[#words + 1] = word
    end
    local _, code, err = testenv.command(ROOT, words, {
        env = { PATH = `{bin}:{os.getenv("PATH") or ""}` },
    })
    local ssh = fs.read(`{dir}/ssh.log`)
    fs.remove(dir, { recursive = true })
    return code, err, ssh
end

test("journal builds one journalctl call for the unit and window", function()
    -- Check the default unit and window
    local window = { "--since", "2026-11-11 16:30:00", "--until", "2026-11-11 17:30:00" }
    local code, _, ssh = journal_with_fake_ssh(window)
    eq(code, 0)
    local expected = "green-box journalctl -u pomb --utc --no-pager"
        .. " --since '2026-11-11 16:30:00 UTC' --until '2026-11-11 17:30:00 UTC'\n"
    eq(ssh, expected)

    -- Check the caddy unit with the Z and UTC suffixes
    local caddy = {
        "--unit",
        "caddy",
        "--since",
        "2026-11-11 16:30:00Z",
        "--until",
        "2026-11-11 17:30:00 UTC",
    }
    local caddy_code, _, caddy_ssh = journal_with_fake_ssh(caddy)
    eq(caddy_code, 0)
    eq(caddy_ssh, (expected:gsub("%-u pomb", "-u caddy")))
end)

test("journal refuses a missing or unordered window", function()
    local cases: { { string } } = {
        {},
        { "--since", "2026-11-11 16:30:00" },
        { "--until", "2026-11-11 17:30:00" },
        { "--since", "2026-11-11 17:30:00", "--until", "2026-11-11 16:30:00" },
        { "--since", "2026-11-11 16:30:00", "--until", "2026-11-11 16:30:00" },
        { "--since", "2026-11-11 16:30:00 +0100", "--until", "2026-11-11 17:30:00" },
        { "--since", "yesterday", "--until", "2026-11-11 17:30:00" },
        { "--since", "2026-13-11 16:30:00", "--until", "2026-11-12 17:30:00" },
        { "--unit", "nginx", "--since", "2026-11-11 16:30:00", "--until", "2026-11-11 17:30:00" },
    }
    for _, args in ipairs(cases) do
        local code, err, ssh = journal_with_fake_ssh(args)
        eq(code, 2, table.concat(args, " "))
        eq(ssh, nil)
        ok(err:find("journal", 1, true) ~= nil, err)
    end
end)
