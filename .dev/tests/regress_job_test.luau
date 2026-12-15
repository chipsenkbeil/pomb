--!nonstrict
-- Strict fails on untyped parameters and string? results of fs and env reads: add Luau types to the signatures and narrow the optionals, then switch to --!strict
local fs = require("@dev/fs")
local t = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")

local ROOT = testkit.root

local JOBS = assert(fs.read(ROOT .. "/.ci/jobs.lua"))
local SERVER = assert(fs.read(ROOT .. "/.dev/commands/parity/startserver.luau"))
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

t.test("the regress job names no seeder log", function()
    for _, log in ipairs(LOGS) do
        t.ok(not JOBS:find(log, 1, true), "jobs.lua still names " .. log)
    end
end)

t.test("the regress job copies seed-*.err by glob", function()
    t.ok(JOBS:find(GLOB, 1, true), "jobs.lua has no " .. GLOB .. " loop")
end)

t.test("seeder logs are read from start-server", function()
    t.ok(#LOGS > 0, "startserver.luau names no seeder log")
    for _, log in ipairs(LOGS) do
        t.ok(glob_copies(log), `{log} does not match seed-*.err`)
    end
end)

t.test("seeder log collection takes names with dashes and underscores", function()
    local logs = collect_logs("a seed-a-b.err b seed-a_b.err c seed-a-b.err")
    t.eq(logs, { "seed-a-b.err", "seed-a_b.err" })
end)

t.test("a seeder log the glob cannot copy fails the check", function()
    t.ok(not glob_copies("other-a.err"), "other-a.err passed the glob check")
    t.ok(not glob_copies("seed-a.log"), "seed-a.log passed the glob check")
    t.ok(glob_copies("seed-a-b.err"), "seed-a-b.err failed the glob check")
end)
