--!strict
local dev_command = require("@dev/command")
local dev_os = require("@dev/os")
local fs = require("@dev/fs")
local runtime = require("@dev/runtime")

type Ctx = {
    ---absolute path of the project root
    root: string,
}

local LONG = [[
nextest skips doctests, so they get their own step. Arguments go to nextest (`dev test -- -j 1
module`), and doctests run only when there are none. A run with a filter word (one that does not
start with `-` and is not the value of a nextest flag such as `-j 1`) in a project with a
`.dev/project/test.luau` passes `--no-tests=pass`, so words that match only project suites do not
fail nextest. A run with no filter word still fails when nextest finds no tests. nextest runs with
`INSTA_UPDATE=new`, so a failed run prints the path and text of each pending `.snap.new` file.]]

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

local function has_filter(words: { string }): boolean
    local skip = false
    for _, word in ipairs(words) do
        if skip then
            skip = false
        elseif word:sub(1, 1) ~= "-" then
            return true
        else
            skip = VALUE_FLAGS[word] == true
        end
    end
    return false
end

local function find_pending_snapshots(root: string): { string }
    local found = dev_os.capture({
        "find",
        ".",
        "-path",
        "./target",
        "-prune",
        "-o",
        "-name",
        "*.snap.new",
        "-type",
        "f",
        "-print",
    }, { cwd = root, stderr = "null" })
    local paths: { string } = {}
    for path in found:gmatch("[^\n]+") do
        paths[#paths + 1] = path
    end
    table.sort(paths)
    return paths
end

local function clear_pending_snapshots(root: string)
    for _, path in ipairs(find_pending_snapshots(root)) do
        assert(fs.remove(fs.join(root, path)))
    end
end

local function print_pending_snapshots(root: string)
    for _, path in ipairs(find_pending_snapshots(root)) do
        local text = fs.read(fs.join(root, path)) or ""
        dev_command.say(`pending snapshot {path}\n{text}`)
    end
end

return dev_command({
    summary = "Run the Rust tests with nextest and the doctests",
    long = LONG,
    group = "Check your work",
    args = { { name = "nextest", list = true, rest = true, help = "arguments for nextest" } },
    run = function(_: unknown, args: { nextest: { string }? }, ctx: Ctx): number
        local root = ctx.root
        local words = args.nextest or {}
        local extra = fs.join(root, ".dev/project/test.luau")
        local argv = { "cargo", "nextest", "run", "--all-features" }
        if has_filter(words) and fs.is_file(extra) then
            argv[#argv + 1] = "--no-tests=pass"
        end
        for _, word in ipairs(words) do
            argv[#argv + 1] = word
        end

        clear_pending_snapshots(root)
        local code = dev_os.run(argv, { cwd = root, env = { INSTA_UPDATE = "new" } }) or 1
        if code ~= 0 then
            print_pending_snapshots(root)
            return code
        end

        if #words == 0 then
            local doc = dev_os.run({ "cargo", "test", "--doc", "--all-features" }, { cwd = root })
            if doc ~= 0 then
                return doc or 1
            end
        end

        if fs.is_file(extra) then
            local run_project: (ctx: Ctx, args: { string }) -> number? = runtime.dofile(extra)
            code = run_project(ctx, words) or 0
        end

        -- --- project-specific tests below ---

        return code
    end,
})
