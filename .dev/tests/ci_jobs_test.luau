--!strict
local fs = require("@dev/fs")
local runtime = require("@dev/runtime")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")

local test, eq, ok = testing.test, testing.eq, testing.ok

local JOBS = assert(fs.read(testkit.root .. "/.ci/jobs.lua"))

local function reuse_by_job(text: string): { [string]: boolean }
    local found: { [string]: boolean } = {}
    local current: string? = nil
    for line in text:gmatch("[^\n]*") do
        local key = line:match("^        (%w+) = {$") or line:match('^        %["([%w%-]+)"%] = {$')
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

local function test_job_script(words: { string }): string
    -- Record the script the job would run instead of sending it to ci
    local scripts: { [string]: string } = {}
    local env = {
        ci = {
            args = words,
            group = function(_: string, body: () -> ())
                body()
            end,
            sh = function(script: string, opts: { title: string })
                scripts[opts.title] = script
            end,
        },
        ipairs = ipairs,
        table = table,
    }
    local jobs = assert(runtime.load(JOBS, "@jobs.lua", env))()
    jobs.jobs.test.run()
    return assert(scripts["Run tests"], "the job ran no Run tests script")
end

local FOUND = reuse_by_job(JOBS)

test("only the lint, test, nix check and regress baseline jobs set reuse", function()
    eq(names(FOUND, true), { "lint", "nixcheck", "regress-baseline", "test" })
end)

test("the build, load, lock and regress jobs leave reuse off", function()
    eq(names(FOUND, false), { "build", "load", "lock", "regress" })
end)

test("the load job builds the release binary, then runs dev load with its quoted words", function()
    local scripts: { string } = {}
    local env = {
        ci = {
            args = { "--ops", "it's" },
            group = function(_: string, body: () -> ())
                body()
            end,
            sh = function(script: string, _: { title: string })
                scripts[#scripts + 1] = script
            end,
        },
        ipairs = ipairs,
        table = table,
    }
    local jobs = assert(runtime.load(JOBS, "@jobs.lua", env))()
    jobs.jobs.load.run()
    local tail = "dev load '--ops' 'it'\\''s'"
    ok(scripts[#scripts]:sub(-#tail) == tail, `the last step is not dev load: {scripts[#scripts]}`)
    ok(scripts[#scripts - 1]:sub(-#"dev build") == "dev build", "dev build does not come first")
end)

test("no job names the undated nightly toolchain", function()
    ok(not JOBS:find("%+nightly%s"), "a job names the undated nightly")
end)

test("the test job puts a double dash before its quoted words", function()
    local script = test_job_script({ "--no-fail-fast", "it's" })
    local tail = "dev test -- '--no-fail-fast' 'it'\\''s'"
    ok(script:sub(-#tail) == tail, `the Run tests script does not end with the words: {script}`)
end)

test("the test job runs plain dev test when ci.args is empty", function()
    local script = test_job_script({})
    local tail = "; dev test"
    ok(
        script:sub(-#tail) == tail,
        `the Run tests script does not end with plain dev test: {script}`
    )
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
        '        ["c-d"] = {',
        "            reuse = true,",
        "        },",
        "    },",
    }, "\n")
    eq(reuse_by_job(sample), { a = true, b = false, ["c-d"] = true })
end)
