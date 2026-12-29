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
local SERVER = assert(fs.read(`{ROOT}/.dev/commands/shots/startserver.luau`))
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

type Recorded = {
    ---the jobs table the pipeline file returns
    jobs: { jobs: { [string]: { reuse: boolean?, run: () -> () } } },
    ---the step titles in the order the job ran them
    titles: { string },
    ---the script of each step by title
    scripts: { [string]: string },
    ---the files the job kept as artifacts
    artifacts: { string },
}

-- Record the steps the job would run instead of sending them to ci
local function record(job: string, words: { string }): Recorded
    local titles: { string } = {}
    local scripts: { [string]: string } = {}
    local artifacts: { string } = {}
    local env = {
        ci = {
            args = words,
            group = function(_: string, body: () -> ())
                body()
            end,
            sh = function(script: string, opts: { title: string })
                table.insert(titles, opts.title)
                scripts[opts.title] = script
            end,
            artifact = function(path: string)
                table.insert(artifacts, path)
            end,
        },
        ipairs = ipairs,
        table = table,
    }
    local jobs = assert(runtime.load(JOBS, "@jobs.lua", env))()
    jobs.jobs[job].run()
    return { jobs = jobs, titles = titles, scripts = scripts, artifacts = artifacts }
end

-- Run a recorded script under bash with logging stubs first on PATH
local function stubbed(dir: string, script: string, dev: string): (string, number)
    assert(fs.mkdir(`{dir}/bin`))
    testkit.stub(`{dir}/bin/dev`, dev)
    testkit.stub(`{dir}/bin/tar`, `touch '{dir}/tar-ran'`)
    local path = `{dir}/bin:{os.getenv("PATH") or ""}`
    return os.capture({ "bash", "-c", script }, { cwd = dir, env = { PATH = path } })
end

local function phases_of(out: string): { string }
    local phases: { string } = {}
    for name in out:gmatch("phase ([%a ]-): %d+ s") do
        table.insert(phases, name)
    end
    return phases
end

test("the regress job names no seeder log", function()
    for _, log in ipairs(LOGS) do
        ok(not JOBS:find(log, 1, true), `jobs.lua still names {log}`)
    end
end)

test("the regress job copies seed-*.err by glob", function()
    ok(JOBS:find(GLOB, 1, true), `jobs.lua has no {GLOB} loop`)
end)

test("regress job runs its quoted words", function()
    -- Record the script the job would run
    local script =
        assert(record("regress", { "--only", "it's a b", "plain" }).scripts["Run regress"])

    -- Put logging stubs first on PATH so the script reaches no real dev or tar
    local dir = assert(fs.realpath(testenv.tempdir()))
    assert(fs.mkdir(`{dir}/.ci-baseline-shots/seeders`, { parents = true }))
    local _, code = stubbed(dir, script, `IFS='|'; echo "$*" >>'{dir}/dev.log'`)
    eq(code, 0)

    -- Find the shots regress call among the dev calls the script made
    local call: string? = nil
    for line in (fs.read(`{dir}/dev.log`) or ""):gmatch("[^\n]+") do
        if line:find("^shots|regress|") then
            call = line
        end
    end

    -- The words must arrive as separate arguments right after the report path
    local tail = `|--out|{dir}/regress-out/report|--only|it's a b|plain`
    ok(call ~= nil, "dev never got a shots regress call")
    ok(
        (call :: string):sub(-#tail) == tail,
        `the shots regress call does not end with the quoted words: {call}`
    )
    ok(
        (call :: string):find(`|--baseline-dir|{dir}/.ci-baseline-shots|`, 1, true) ~= nil,
        `the shots regress call names no baseline shots folder: {call}`
    )
end)

test("the regress job prints a timing line per phase and keeps a failing rc", function()
    -- Record the script the job would run
    local script = assert(record("regress", {}).scripts["Run regress"])

    -- Stub dev so the finder step fails and tar leaves a marker
    local dir = assert(fs.realpath(testenv.tempdir()))
    assert(fs.mkdir(`{dir}/.ci-baseline-shots/seeders`, { parents = true }))
    local out, code = stubbed(dir, script, '[ "$2" = finder ] && exit 3; exit 0')
    eq(code, 0)
    eq(phases_of(out), {
        "candidate build",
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

test("the regress job fails when the shipped tree has no baseline shots", function()
    local script = assert(record("regress", {}).scripts["Run regress"])
    local dir = assert(fs.realpath(testenv.tempdir()))
    local _, code = stubbed(dir, script, "exit 0")
    ok(code ~= 0, "the job passed with no .ci-baseline-shots")
    ok(not fs.exists(`{dir}/tar-ran`))
end)

test("the regress job prints the shipped file before the toolchain checks", function()
    local recorded = record("regress", {})
    eq(recorded.titles[1], "Print shipped tree")
    eq(recorded.titles[2], "Check toolchain")
    local script = assert(recorded.scripts["Print shipped tree"])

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

test("regress job has no baseline build and regress-baseline reuses", function()
    local regress = record("regress", {})
    local script = assert(regress.scripts["Run regress"])
    local _, builds = script:gsub("dev build", "")
    eq(builds, 1)
    for _, gone in ipairs({ ".ci-baseline/", "target-baseline", "--manifest-path", "--baseline " }) do
        ok(not script:find(gone, 1, true), `the regress script still holds {gone}`)
    end
    ok(regress.jobs.jobs.regress.reuse ~= true, "the regress job sets reuse")

    local baseline = record("regress-baseline", {})
    ok(baseline.jobs.jobs["regress-baseline"].reuse == true, "regress-baseline sets no reuse")
    eq(baseline.artifacts, { "regress-baseline.tgz" })
    local replay = assert(baseline.scripts["Run regress baseline"])
    ok(replay:find("dev shots regress --baseline ", 1, true) ~= nil, replay)
    ok(not replay:find("--candidate", 1, true), "the baseline script replays the candidate")
end)

test("the regress-baseline job replays the baseline and keeps its shots and seeder logs", function()
    local script =
        assert(record("regress-baseline", { "--only", "it's" }).scripts["Run regress baseline"])
    local dir = assert(fs.realpath(testenv.tempdir()))
    local out, code = stubbed(dir, script, `IFS='|'; echo "$*" >>'{dir}/dev.log'`)
    eq(code, 0)
    eq(phases_of(out), { "baseline build", "server start", "case replay" })
    local calls = fs.read(`{dir}/dev.log`) or ""
    ok(calls:find("^build\n") ~= nil, calls)
    ok(calls:find("shots|startserver|", 1, true) ~= nil, calls)
    local tail =
        `|--baseline|{dir}/regress-baseline-out/base/state.json|--out|{dir}/regress-baseline-out/kept|--only|it's\n`
    ok(calls:sub(-#tail) == tail, calls)
    ok(fs.exists(`{dir}/tar-ran`), "the script never reached the baseline archive")
    ok(fs.is_dir(`{dir}/regress-baseline-out/kept/seeders`), "the archive has no seeders folder")
end)

test("the regress-baseline job fails and keeps no archive when an entry fails to replay", function()
    local script = assert(record("regress-baseline", {}).scripts["Run regress baseline"])
    local dir = assert(fs.realpath(testenv.tempdir()))
    local _, code = stubbed(dir, script, '[ "$2" = regress ] && exit 1; exit 0')
    ok(code ~= 0, "the job passed with a failed entry")
    ok(not fs.exists(`{dir}/tar-ran`), "the job made an archive after a failed entry")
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
