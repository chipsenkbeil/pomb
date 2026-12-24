--!strict
local command = require("@dev/command")
local os = require("@dev/os")
local fs = require("@dev/fs")
local glob = require("@dev/glob")
local lintset = require("@dev/lintset")

local LONG = [[
Nextest skips doctests, so they get their own step. Arguments go to nextest (`dev test -- -j 1
module`). A run with no filter word runs all the doctests after nextest. A run with filter words
runs `cargo test --doc` after nextest and the project module, with the words that do not name an
existing path under the project root given as filters after `--`. A run whose words all name paths
skips the doctests. A filter word is one that does not start with `-` and is not the value of a
nextest flag such as `-j 1`. A run with a filter word in a project with a `.dev/project/test.luau`
accepts a nextest run that finds no tests. Words that match only project suites therefore do not
fail nextest. The run still fails unless the project module selected a suite. A module that returns
no second value leaves a filtered run with no nextest test passing, and a module that returns
`false` makes it fail. The filter works on nextest test names. To narrow a run to one file's tests,
name a test (`dev test -- lintset::`) or give a suite path (`dev test -- tests/lua/vcs_test.luau`).
A filter word with a slash, or one that ends in `.bats`, `.sh` or `.luau`, is a suite path. The run
refuses a suite path that names no file or folder under the project root with `dev test: There is
no suite at WORD.` and exit code 2 before nextest builds anything. A run with no filter word still
fails when nextest finds no tests. Nextest runs with `INSTA_UPDATE=new`, so a failed run prints the
path and text of each pending `.snap.new` file.]]

local NO_TESTS_RUN = 4

local function find_pending_snapshots(root: string): { string }
    return assert(glob.walk(root, {
        hidden = true,
        gitignore = false,
        include = { "*.snap.new" },
        exclude = { "target/**" },
    }))
end

local function is_suite_path(word: string): boolean
    local SUITE_SUFFIXES = { ".bats", ".sh", ".luau" }
    if word:find("/", 1, true) then
        return true
    end
    for _, suffix in ipairs(SUITE_SUFFIXES) do
        if word:sub(-#suffix) == suffix then
            return true
        end
    end
    return false
end

local function missing_suite(root: string, filters: { string }): string?
    for _, word in ipairs(filters) do
        if is_suite_path(word) then
            local path = (word:gsub("^%./", ""):gsub("/+$", ""))
            if not fs.exists(fs.join(root, path)) then
                return word
            end
        end
    end
    return nil
end

local function clear_pending_snapshots(root: string)
    for _, path in ipairs(find_pending_snapshots(root)) do
        assert(fs.remove(fs.join(root, path)))
    end
end

local function print_pending_snapshots(root: string)
    for _, path in ipairs(find_pending_snapshots(root)) do
        local text = fs.read(fs.join(root, path)) or ""
        command.say(`pending snapshot {path}\n{text}`)
    end
end

return command({
    summary = "Run the Rust tests with nextest and the doctests",
    long = LONG,
    group = "Check your work",
    args = { { name = "nextest", list = true, rest = true, help = "arguments for nextest" } },
    run = function(_: unknown, args: { nextest: { string }? }, ctx: lintset.TestCtx): number
        -- Read the words and build the nextest command
        local root = ctx.root
        local words = args.nextest or {}
        local run_project: lintset.TestProject? = lintset.project_module(root, "test")
        local argv = { "cargo", "nextest", "run", "--all-features" }
        for _, word in ipairs(words) do
            argv[#argv + 1] = word
        end

        -- Refuse a suite path that does not exist before anything builds
        local missing = missing_suite(root, lintset.test_filters(words))
        if missing then
            command.note(`dev test: There is no suite at {missing}.`)
            return 2
        end

        -- Run nextest and stop on its failure
        clear_pending_snapshots(root)
        local env: { [string]: string | number } = { INSTA_UPDATE = "new" }
        local code = os.run(argv, { cwd = root, env = env }) or 1
        local nextest_empty = false
        if code == NO_TESTS_RUN and run_project and #lintset.test_filters(words) > 0 then
            nextest_empty = true
            code = 0
        end
        if code ~= 0 then
            print_pending_snapshots(root)
            return code
        end

        -- Run every doctest when the run has no words
        if #words == 0 then
            local doc = os.run({ "cargo", "test", "--doc", "--all-features" }, { cwd = root })
            if doc ~= 0 then
                return doc or 1
            end
        end

        -- Run the project module and judge whether the filter matched
        if run_project then
            local project_code, selected = run_project(ctx, words)
            code = project_code or 0
            if nextest_empty and selected == false then
                command.say(
                    "The filter matched nothing. Nextest filters by test name, so name a test or give a suite path."
                )
                code = 1
            end
        end

        -- Run the doctests for the filter words that name no path
        local doc_filters: { string } = {}
        for _, word in ipairs(lintset.test_filters(words)) do
            if not fs.exists(fs.join(root, word)) then
                doc_filters[#doc_filters + 1] = word
            end
        end
        if code == 0 and #doc_filters > 0 then
            local doc = { "cargo", "test", "--doc", "--all-features", "--" }
            for _, word in ipairs(doc_filters) do
                doc[#doc + 1] = word
            end
            code = os.run(doc, { cwd = root }) or 1
        end

        -- --- project-specific tests below ---

        return code
    end,
})
