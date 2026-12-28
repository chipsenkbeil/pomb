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
nextest flag such as `-j 1`. A run with a filter word accepts a nextest run that finds no tests when
the project has a `.dev/project/test.luau` or a word names no path. Words that match only project
suites or doctests therefore do not fail nextest. The run still fails unless the project module
selected a suite or a doctest the filter selects ran. A module that returns no second value leaves
a filtered run with no nextest test passing, and a module that returns `false` makes it fail unless
a doctest ran. The filter works on nextest test names. To narrow a run to one file's tests,
name a test (`dev test -- lintset::`) or give a suite path (`dev test -- tests/lua/vcs_test.luau`).
A filter word with a slash, or one that ends in `.bats`, `.sh` or `.luau`, is a suite path. The run
refuses a suite path that names no file or folder under the project root with `There is no suite at
WORD.` and exit code 2 before nextest builds anything. A run whose filter words all name suite files
skips nextest when the project has a `.dev/project/test.luau`, so no nextest error line shows. A run
with no filter word still fails when nextest finds no tests. Nextest runs with `INSTA_UPDATE=new`,
so a failed run prints the path and text of each pending `.snap.new` file.]]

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

local function all_suite_paths(filters: { string }): boolean
    for _, word in ipairs(filters) do
        if not is_suite_path(word) then
            return false
        end
    end
    return #filters > 0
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
            command.note(`There is no suite at {missing}.`)
            return 2
        end

        -- Pick the filter words that name no path, which the doctests take
        local doc_filters: { string } = {}
        for _, word in ipairs(lintset.test_filters(words)) do
            if not fs.exists(fs.join(root, word)) then
                doc_filters[#doc_filters + 1] = word
            end
        end

        -- Skip nextest when the project module owns every filter word
        local suite_only = run_project ~= nil and all_suite_paths(lintset.test_filters(words))

        -- Run nextest and stop on its failure
        local code = 0
        local nextest_empty = suite_only
        if not suite_only then
            clear_pending_snapshots(root)
            local env: { [string]: string | number } = { INSTA_UPDATE = "new" }
            code = os.run(argv, { cwd = root, env = env }) or 1
            if
                code == NO_TESTS_RUN
                and #lintset.test_filters(words) > 0
                and (run_project or #doc_filters > 0)
            then
                nextest_empty = true
                code = 0
            end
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

        -- Run the project module
        local suite_selected = false
        if run_project then
            local project_code, selected = run_project(ctx, words)
            code = project_code or 0
            suite_selected = selected ~= false
        end

        -- Run the doctests for the filter words that name no path and count the ones that ran
        local doc_code = 0
        local doc_selected = false
        if code == 0 and #doc_filters > 0 then
            local doc = { "cargo", "test", "--doc", "--all-features", "--" }
            for _, word in ipairs(doc_filters) do
                doc[#doc + 1] = word
            end
            local out, status = os.capture(doc, { cwd = root, stderr = "stdout" })
            if out ~= "" then
                print((out:gsub("\n+$", "")))
            end
            doc_code = status or 1
            code = doc_code
            for count in out:gmatch("running (%d+) tests?") do
                if (tonumber(count) or 0) > 0 then
                    doc_selected = true
                end
            end
        end

        -- Fail a filtered run that selected no test, suite or doctest
        if nextest_empty and not suite_selected and not doc_selected and doc_code == 0 then
            if run_project then
                command.say(
                    "The filter matched nothing. Nextest filters by test name, so name a test or give a suite path."
                )
                code = 1
            else
                code = NO_TESTS_RUN
            end
        end

        -- --- project-specific tests below ---

        return code
    end,
})
