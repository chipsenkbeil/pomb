--!strict
local fs = require("@dev/fs")
local os = require("@dev/os")
local runtime = require("@dev/runtime")
local testenv = require("@dev/testenv")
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

test("regress job runs its quoted words", function()
    -- Record the script the job would run instead of sending it to ci
    local scripts: { [string]: string } = {}
    local env = {
        ci = {
            args = { "--only", "it's a b", "plain" },
            group = function(_: string, body: () -> ())
                body()
            end,
            sh = function(script: string, opts: { title: string })
                scripts[opts.title] = script
            end,
            artifact = function(_: string) end,
        },
        ipairs = ipairs,
        table = table,
    }
    local jobs = assert(runtime.load(JOBS, "@jobs.lua", env))()
    jobs.jobs.regress.run()
    local script = assert(scripts["Run regress"], "the job ran no Run regress script")

    -- Put logging stubs first on PATH so the script reaches no real dev or tar
    local dir = assert(fs.realpath(testenv.tempdir()))
    assert(fs.mkdir(`{dir}/bin`))
    assert(fs.mkdir(`{dir}/.ci-baseline`))
    testkit.stub(`{dir}/bin/dev`, `IFS='|'; echo "$*" >>'{dir}/dev.log'`)
    testkit.stub(`{dir}/bin/tar`, "exit 0")

    -- Run the recorded script under bash, where a badly quoted word fails
    local path = `{dir}/bin:{os.getenv("PATH") or ""}`
    local code = os.run({ "bash", "-c", script }, { cwd = dir, env = { PATH = path } })
    eq(code, 0)

    -- Find the parity regress call among the dev calls the script made
    local call: string? = nil
    for line in (fs.read(`{dir}/dev.log`) or ""):gmatch("[^\n]+") do
        if line:find("^parity|regress|") then
            call = line
        end
    end

    -- The words must arrive as separate arguments right after the report path
    local tail = `|--out|{dir}/regress-out/report|--only|it's a b|plain`
    ok(call ~= nil, "dev never got a parity regress call")
    ok(
        (call :: string):sub(-#tail) == tail,
        `the parity regress call does not end with the quoted words: {call}`
    )
end)

test("the regress job prints a timing line per phase and keeps a failing rc", function()
    -- Record the script the job would run instead of sending it to ci
    local scripts: { [string]: string } = {}
    local env = {
        ci = {
            args = {},
            group = function(_: string, body: () -> ())
                body()
            end,
            sh = function(script: string, opts: { title: string })
                scripts[opts.title] = script
            end,
            artifact = function(_: string) end,
        },
        ipairs = ipairs,
        table = table,
    }
    local jobs = assert(runtime.load(JOBS, "@jobs.lua", env))()
    jobs.jobs.regress.run()
    local script = assert(scripts["Run regress"], "the job ran no Run regress script")

    -- Stub dev so the finder step fails and tar leaves a marker
    local dir = assert(fs.realpath(testenv.tempdir()))
    assert(fs.mkdir(`{dir}/bin`))
    assert(fs.mkdir(`{dir}/.ci-baseline`))
    testkit.stub(`{dir}/bin/dev`, '[ "$2" = finder ] && exit 3; exit 0')
    testkit.stub(`{dir}/bin/tar`, `touch '{dir}/tar-ran'`)
    local path = `{dir}/bin:{os.getenv("PATH") or ""}`
    local out, code = os.capture({ "bash", "-c", script }, { cwd = dir, env = { PATH = path } })
    eq(code, 0)

    -- Read the phase names in the order the script printed them
    local phases: { string } = {}
    for name in out:gmatch("phase ([%a ]-): %d+ s") do
        table.insert(phases, name)
    end
    eq(phases, {
        "candidate build",
        "baseline build",
        "server start",
        "case replay",
        "overflow",
        "finder",
        "cardmenu",
        "chartexport",
    })

    -- The failing step sets rc and the report archive is still made
    eq(fs.read(`{dir}/regress-out/rc`), "3\n")
    ok(fs.exists(`{dir}/tar-ran`), "the script never reached the report archive")
end)

test("the regress job prints the shipped file before the toolchain checks", function()
    -- Record the steps in the order the job runs them
    local titles: { string } = {}
    local scripts: { [string]: string } = {}
    local env = {
        ci = {
            args = {},
            group = function(_: string, body: () -> ())
                body()
            end,
            sh = function(script: string, opts: { title: string })
                table.insert(titles, opts.title)
                scripts[opts.title] = script
            end,
            artifact = function(_: string) end,
        },
        ipairs = ipairs,
        table = table,
    }
    local jobs = assert(runtime.load(JOBS, "@jobs.lua", env))()
    jobs.jobs.regress.run()
    eq(titles[1], "Print shipped tree")
    eq(titles[2], "Check toolchain")
    local script = assert(scripts["Print shipped tree"])

    -- Run the step where the file exists and where it is missing
    local dir = assert(fs.realpath(testenv.tempdir()))
    assert(fs.mkdir(`{dir}/with`))
    assert(fs.mkdir(`{dir}/without`))
    assert(fs.write(`{dir}/with/.ci-shipped`, "shipped: line\nbaseline: sha\n"))
    local out, code = os.capture({ "bash", "-c", script }, { cwd = `{dir}/with` })
    eq(code, 0)
    eq(out, "shipped: line\nbaseline: sha\n")
    local said, missing = os.capture(
        { "bash", "-c", 'bash -c "$1" 2>&1', "bash", script },
        { cwd = `{dir}/without` }
    )
    ok(missing ~= 0, "the step passed with no .ci-shipped")
    ok(said:find("has no .ci-shipped file", 1, true) ~= nil, said)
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
