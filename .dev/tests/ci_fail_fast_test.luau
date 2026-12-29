--!strict
local fs = require("@dev/fs")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")

local test, eq = testing.test, testing.eq

local JOBS = assert(fs.read(testkit.root .. "/.ci/jobs.lua"))

local function fail_fast_by_job(text: string): { [string]: boolean }
    local found: { [string]: boolean } = {}
    local current: string? = nil
    for line in text:gmatch("[^\n]*") do
        local key = line:match("^        (%w+) = {$") or line:match('^        %["([%w%-]+)"%] = {$')
        if key then
            current = key
            found[key] = false
        elseif current and line:match("^            fail_fast = true,$") then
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

local FOUND = fail_fast_by_job(JOBS)

test("only the lint job sets fail_fast", function()
    eq(names(FOUND, true), { "lint" })
end)

test("every job but lint leaves fail_fast off", function()
    eq(
        names(FOUND, false),
        { "build", "load", "lock", "nixcheck", "regress", "regress-baseline", "test" }
    )
end)

test("a job block with fail_fast is told from one without in sample text", function()
    local sample = table.concat({
        "    jobs = {",
        "        a = {",
        "            fail_fast = true,",
        "            matrix = { X },",
        "        },",
        "        b = {",
        "            matrix = { X },",
        "        },",
        "    },",
    }, "\n")
    eq(fail_fast_by_job(sample), { a = true, b = false })
end)
