--!strict
local fs = require("@dev/fs")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local ROOT = testkit.root

local JOBS = assert(fs.read(`{ROOT}/.ci/jobs.lua`))
local SERVER = assert(fs.read(`{ROOT}/.dev/commands/parity/startserver.luau`))
local GLOB = '"$out/$src"/seed-*.err'

local function collect_logs(text: string): { string }
    local logs: { string } = {}
    local seen: { [string]: boolean } = {}
    for name in text:gmatch("seed%-[%w_%.%-]*%.err") do
        if not seen[name] then
            seen[name] = true
            logs[#logs + 1] = name
        end
    end
    return logs
end

local function glob_copies(name: string): boolean
    return name:find("^seed%-.*%.err$") ~= nil
end

local LOGS = collect_logs(SERVER)

test("the regress job names no seeder log", function()
    for _, log in ipairs(LOGS) do
        ok(not JOBS:find(log, 1, true), `jobs.lua still names {log}`)
    end
end)

test("the regress job copies seed-*.err by glob", function()
    ok(JOBS:find(GLOB, 1, true), `jobs.lua has no {GLOB} loop`)
end)

test("the regress job quotes its words into the parity regress call", function()
    ok(JOBS:find("regress_script(ci.args)", 1, true), "the job does not pass ci.args")
    ok(
        JOBS:find('--out "$out/report" ]=] .. table.concat(quoted, " ")', 1, true),
        "the words do not follow the parity regress call"
    )
    ok(JOBS:find("quoted[#quoted + 1] = shell_quote(word)", 1, true), "words are not quoted")
end)

test("seeder logs are read from start-server", function()
    ok(#LOGS > 0, "startserver.luau names no seeder log")
    for _, log in ipairs(LOGS) do
        ok(glob_copies(log), `{log} does not match seed-*.err`)
    end
end)

test("seeder log collection takes names with dashes and underscores", function()
    local logs = collect_logs("a seed-a-b.err b seed-a_b.err c seed-a-b.err")
    eq(logs, { "seed-a-b.err", "seed-a_b.err" })
end)

test("a seeder log the glob cannot copy fails the check", function()
    ok(not glob_copies("other-a.err"), "other-a.err passed the glob check")
    ok(not glob_copies("seed-a.log"), "seed-a.log passed the glob check")
    ok(glob_copies("seed-a-b.err"), "seed-a-b.err failed the glob check")
end)
