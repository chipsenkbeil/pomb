--!strict
local fs = require("@dev/fs")
local gitenv = require("@lib/pomb/gitenv")
local os = require("@dev/os")
local regress_baseline = require("@lib/pomb/regress_baseline")
local regress_paths = require("@lib/pomb/regress_paths")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

os.defaults.env = gitenv.env

local git = gitenv.git

local REV_FILES: { [string]: string } = {
    ["src/lib.rs"] = "lib\n",
    ["static/app.js"] = "app\n",
    ["Cargo.toml"] = "version 1\n",
    [".dev/parity/regress.mjs"] = "old harness\n",
    [".dev/lib/pomb/argv.luau"] = "old lib\n",
    [".ci/jobs.lua"] = "old jobs\n",
    [".dev/commands/build.luau"] = "old build\n",
    [".dev/commands/shots/regress.luau"] = "old command\n",
    [".dev/commands/tools/seedgoldenmaster.luau"] = "old seeder\n",
    [".dev/golden-master-board.json"] = "old board\n",
    ["rust-toolchain.toml"] = "old toolchain\n",
}

local function write(dir: string, files: { [string]: string })
    for path, body in pairs(files) do
        local folder = path:match("^(.*)/[^/]+$")
        if folder then
            assert(fs.mkdir(`{dir}/{folder}`, { parents = true }))
        end
        assert(fs.write(`{dir}/{path}`, body))
    end
end

type Fixture = {
    ---the temporary folder that holds everything the test makes
    dir: string,
    ---the repository whose commit is the baseline revision
    work: string,
    ---the baseline revision
    rev: string,
}

local function fixture(): Fixture
    local dir = assert(fs.realpath(testenv.tempdir()))
    local work = `{dir}/work`
    git(dir, "init", "-q", "work")
    write(work, REV_FILES)
    git(work, "add", "-A")
    git(work, "commit", "-q", "-m", "base")
    return { dir = dir, work = work, rev = git(work, "rev-parse", "HEAD") }
end

-- Make a candidate folder that holds the revision's files with the edits on top
local function candidate(fix: Fixture, name: string, edits: { [string]: string }): string
    local path = `{fix.dir}/{name}`
    write(path, REV_FILES)
    write(path, edits)
    return path
end

local function stage(fix: Fixture, from: string): string
    local dir, why = regress_baseline.stage({
        root = fix.work,
        rev = fix.rev,
        candidate = from,
        cache = `{fix.dir}/cache`,
    })
    return assert(dir, why)
end

test("regress baseline tree changes with the harness and not with the candidate source", function()
    -- Stage the tree of a candidate with no edit
    local fix = fixture()
    local same = stage(fix, candidate(fix, "same", {}))

    -- A change under a listed path gives another tree
    local edits: { [string]: { [string]: string } } = {
        harness = { [".dev/parity/regress.mjs"] = "new harness\n" },
        lib = { [".dev/lib/pomb/argv.luau"] = "new lib\n" },
        jobs = { [".ci/jobs.lua"] = "new jobs\n" },
        added = { [".dev/parity/extra.mjs"] = "extra\n" },
        build = { [".dev/commands/build.luau"] = "new build\n" },
        command = { [".dev/commands/shots/regress.luau"] = "new command\n" },
        seeder = { [".dev/commands/tools/seedgoldenmaster.luau"] = "new seeder\n" },
        board = { [".dev/golden-master-board.json"] = "new board\n" },
        toolchain = { ["rust-toolchain.toml"] = "new toolchain\n" },
    }
    for name, edit in pairs(edits) do
        local changed = stage(fix, candidate(fix, name, edit))
        ok(changed ~= same, `a change of the {name} left the tree as it was`)
    end

    -- A change to the source, static files or Cargo.toml gives the same tree
    local other = stage(
        fix,
        candidate(fix, "source", {
            ["src/lib.rs"] = "edited\n",
            ["static/app.js"] = "edited\n",
            ["Cargo.toml"] = "version 2\n",
            ["src/new.rs"] = "new\n",
        })
    )
    eq(other, same)
    eq(fs.read(`{same}/src/lib.rs`), "lib\n")
    eq(fs.read(`{same}/Cargo.toml`), "version 1\n")
    ok(not fs.exists(`{same}/src/new.rs`))
end)

test(
    "regress baseline tree takes the listed paths from the candidate and the rest from the revision",
    function()
        local fix = fixture()
        local dir = stage(
            fix,
            candidate(fix, "edited", {
                [".dev/parity/regress.mjs"] = "new harness\n",
                ["src/lib.rs"] = "edited\n",
            })
        )
        eq(fs.read(`{dir}/.dev/parity/regress.mjs`), "new harness\n")
        eq(fs.read(`{dir}/src/lib.rs`), "lib\n")
        eq(fs.read(`{dir}/.ci/jobs.lua`), "old jobs\n")
    end
)

test("regress baseline tree drops a listed path the candidate no longer has", function()
    local fix = fixture()
    local from = candidate(fix, "dropped", {})
    assert(fs.remove(`{from}/.dev/parity/regress.mjs`))
    local dir = stage(fix, from)
    ok(not fs.exists(`{dir}/.dev/parity/regress.mjs`))
end)

test("regress baseline folder is a pure function of the staged tree", function()
    local fix = fixture()
    local first = stage(fix, candidate(fix, "one", { ["src/lib.rs"] = "edited\n" }))
    local second = stage(fix, candidate(fix, "two", {}))
    eq(first, second)
    eq(first, `{fix.dir}/cache/{git(first, "show", "-s", "--format=%T", "HEAD")}`)
    eq(git(first, "status", "--porcelain"), "")
end)

test("regress baseline staging reports a revision it cannot export", function()
    local fix = fixture()
    local dir, why = regress_baseline.stage({
        root = fix.work,
        rev = string.rep("0", 40),
        candidate = candidate(fix, "none", {}),
        cache = `{fix.dir}/cache`,
    })
    eq(dir, nil)
    ok(why ~= nil and why:find("Cannot export", 1, true) ~= nil, why)
end)

local function listed(path: string): boolean
    for _, entry in ipairs(regress_baseline.CANDIDATE_PATHS) do
        local folder = entry:sub(-1) == "/"
        if path == entry or (folder and path:sub(1, #entry) == entry) then
            return true
        end
    end
    return false
end

local function lib_requires(text: string): { string }
    local found: { string } = {}
    for name in text:gmatch('require%("@lib/pomb/([%w_]+)"%)') do
        table.insert(found, `.dev/lib/pomb/{name}.luau`)
    end
    return found
end

local function command_files(): { string }
    local files = { ".dev/commands/build.luau", ".dev/commands/tools/seedgoldenmaster.luau" }
    for _, name in ipairs(assert(fs.list(`{testkit.root}/.dev/commands/shots`))) do
        if name:match("%.luau$") then
            table.insert(files, `.dev/commands/shots/{name}`)
        end
    end
    return files
end

test("every module the baseline commands require is on the baseline list", function()
    local queue = command_files()
    local seen: { [string]: boolean } = {}
    local libs = 0
    while #queue > 0 do
        local path = table.remove(queue) :: string
        if not seen[path] then
            seen[path] = true
            ok(listed(path), `{path} is not on the baseline list`)
            local text = assert(fs.read(`{testkit.root}/{path}`), path)
            for _, lib in ipairs(lib_requires(text)) do
                libs += 1
                table.insert(queue, lib)
            end
        end
    end
    ok(libs > 0, "no command requires a lib module, so the scan found nothing")
end)

test("no path on the baseline list is on the not-read list and each exists", function()
    for _, path in ipairs(regress_baseline.CANDIDATE_PATHS) do
        eq(regress_paths.entry_for(path), nil, path)
        ok(fs.exists(`{testkit.root}/{path}`), `{path} is not in this checkout`)
    end
end)
