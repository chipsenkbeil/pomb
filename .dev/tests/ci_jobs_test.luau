--!strict
local fs = require("@dev/fs")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")

local test, eq, ok = testing.test, testing.eq, testing.ok

local JOBS = assert(fs.read(testkit.root .. "/.ci/jobs.lua"))

local function reuse_by_job(text: string): { [string]: boolean }
    local found: { [string]: boolean } = {}
    local current: string? = nil
    for line in text:gmatch("[^\n]*") do
        local key = line:match("^        (%w+) = {$")
        if key then
            current = key
            found[key] = false
        elseif current and line:match("^            reuse = true,$") then
            found[current] = true
        end
    end
    return found
end

local function names(set: { [string]: boolean }, wanted: boolean): { string }
    local list: { string } = {}
    for name, value in pairs(set) do
        if value == wanted then
            list[#list + 1] = name
        end
    end
    table.sort(list)
    return list
end

local FOUND = reuse_by_job(JOBS)

test("only the lint, test and nix check jobs set reuse", function()
    eq(names(FOUND, true), { "lint", "nixcheck", "test" })
end)

test("the jobs that return a patch, an artifact or a build leave reuse off", function()
    eq(names(FOUND, false), { "build", "lock", "regress" })
end)

test("no job names the undated nightly toolchain", function()
    ok(not JOBS:find("%+nightly%s"), "a job names the undated nightly")
end)

test("a job block with reuse is told from one without in sample text", function()
    local sample = table.concat({
        "    jobs = {",
        "        a = {",
        "            reuse = true,",
        "            matrix = { X },",
        "        },",
        "        b = {",
        "            matrix = { X },",
        "        },",
        "    },",
    }, "\n")
    eq(reuse_by_job(sample), { a = true, b = false })
end)
