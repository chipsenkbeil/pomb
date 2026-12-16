--!strict
local command = require("@dev/command")
local fs = require("@dev/fs")
local os = require("@dev/os")
local runtime = require("@dev/runtime")
local testing = require("@dev/testing")
local testrun = require("@dev/testrun")

type Ctx = {
    ---absolute path of the project root
    root: string,
}

---Flags that take a separate value word
local VALUE_FLAGS: { [string]: boolean } = {}
for _, flag in ipairs({
    "-p",
    "--package",
    "--exclude",
    "--bin",
    "--example",
    "--test",
    "--bench",
    "-F",
    "--features",
    "--build-jobs",
    "--cargo-profile",
    "--target",
    "--target-dir",
    "--manifest-path",
    "--cargo-message-format",
    "--config",
    "-Z",
    "--color",
    "-R",
    "--rerun",
    "--run-ignored",
    "--partition",
    "-E",
    "--filterset",
    "--filter-expr",
    "--run-id",
    "-j",
    "--test-threads",
    "--jobs",
    "--retries",
    "--flaky-result",
    "--max-fail",
    "--debugger",
    "--tracer",
    "--no-tests",
    "--stress-count",
    "--stress-duration",
    "--failure-output",
    "--success-output",
    "--status-level",
    "--final-status-level",
    "--show-progress",
    "--max-progress-running",
    "--message-format",
    "--message-format-version",
    "--archive-file",
    "--archive-format",
    "--extract-to",
    "--cargo-metadata",
    "--workspace-remap",
    "--binaries-metadata",
    "--target-dir-remap",
    "--build-dir-remap",
    "--config-file",
    "--user-config-file",
    "--tool-config-file",
    "-P",
    "--profile",
}) do
    VALUE_FLAGS[flag] = true
end

---Return the words that name a test, skipping flags and the value that follows a flag taking one.
local function filter_words(words: { string }): { string }
    local found: { string } = {}
    local skip = false
    for _, word in ipairs(words) do
        if skip then
            skip = false
        elseif word:sub(1, 1) ~= "-" then
            found[#found + 1] = word
        else
            skip = VALUE_FLAGS[word] == true
        end
    end
    return found
end

local function wanted(name: string, filters: { string }): boolean
    if #filters == 0 then
        return true
    end
    for _, word in ipairs(filters) do
        if name:find(word, 1, true) then
            return true
        end
    end
    return false
end

local function list_names(dir: string): { string }
    local names, message = fs.list(dir)
    if not names then
        command.die(message or `Cannot list {dir}.`)
    end
    return names :: { string }
end

---Run each JavaScript test file the filters name against the app script.
---@return the failing exit code, nil when every file passed
---@return how many files ran
local function run_javascript(root: string, filters: { string }): (number?, number)
    local count = 0
    for _, name in ipairs(list_names(`{root}/tests/js`)) do
        if name:sub(1, 1) ~= "." and name:match("%.js$") and wanted(name, filters) then
            local file = `tests/js/{name}`
            command.say(file)
            count += 1
            local output, code = os.capture(
                { "node", file, "static/app.js" },
                { cwd = root, stderr = "stdout" }
            )
            command.relay(output)
            if code ~= 0 then
                return code, count
            end
            if not (`\n{output}`):find("\nok\n$") then
                command.die(`{file} exited without printing its ok line.`)
            end
        end
    end
    return nil, count
end

---Run the Luau suites the filters name.
---@return 1 when a case failed or a file failed to load, else 0
---@return how many files ran
local function run_luau(root: string, filters: { string }): (number, number)
    local dir = `{root}/.dev/tests`
    if not fs.is_dir(dir) then
        return 0, 0
    end
    local count = 0
    local failed = 0
    for _, name in ipairs(list_names(dir)) do
        if name:find("_test%.luau$") and wanted(name, filters) then
            command.say(`.dev/tests/{name}`)
            count += 1
            local from = #testing.tests()
            local loaded, err = pcall(runtime.dofile, `{dir}/{name}`)
            if loaded then
                failed += testrun.execute(from)
            else
                failed += 1
                print(`not ok - load {name}`)
                print(`    {tostring(err)}`)
            end
        end
    end
    return if failed == 0 then 0 else 1, count
end

---List the Rust tests the filters select.
---@return nextest's exit code
---@return whether it listed any test
local function list_rust(root: string, filters: { string }): (number, boolean)
    local argv = { "cargo", "nextest", "list", "--all-features", "--message-format", "oneline" }
    for _, word in ipairs(filters) do
        argv[#argv + 1] = word
    end
    local output, code = os.capture(argv, { cwd = root, stderr = "null" })
    return code, output:find("%S") ~= nil
end

return function(ctx: Ctx, words: { string }): number?
    local root = ctx.root

    -- A run with only flags has no name to match, so nextest alone decides
    local filters = filter_words(words)
    if #words > 0 and #filters == 0 then
        command.say("Skipped the JavaScript and Luau suites. A run with only flags runs nextest.")
        return 0
    end

    -- Run the JavaScript files the filters name
    local code, js_count = run_javascript(root, filters)
    if code then
        return code
    end

    -- Run every Luau suite when nothing narrows the run
    if #filters == 0 then
        return testrun.run(root)
    end

    -- Run the Luau suites the filters name
    local luau_code, luau_count = run_luau(root, filters)
    if js_count + luau_count > 0 then
        return luau_code
    end

    -- No project file matched, so the filter must select a Rust test
    local list_code, found = list_rust(root, filters)
    if list_code ~= 0 then
        return list_code
    end
    if not found then
        command.die(`No test matches the filter {table.concat(filters, " ")}.`)
    end
    return 0
end
