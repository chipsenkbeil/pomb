--!strict
local command = require("@dev/command")
local fs = require("@dev/fs")
local os = require("@dev/os")
local vcs = require("@lib/pomb/vcs")
local wasmstamp = require("@lib/pomb/wasmstamp")

type Flags = {
    ---compare the build with the committed files and write nothing
    check: boolean?,
}

local OUT_DIR = "static/wasm"

local function run_job(root: string, log: string, tree: string): number
    local argv = {
        "bash",
        "-o",
        "pipefail",
        "-c",
        'ci -C "$2" run wasm --tree local --job wasm -f | tee "$1"',
        "bash",
        log,
        tree,
    }
    return os.run(argv, { cwd = root, env = { DEV_AGENT = "pomb/wasm" } }) or 1
end

local function artifact(root: string, run: string, name: string): string?
    local listing = os.capture({ "ci", "ps", run }, { cwd = root, stderr = "null" })
    for line in listing:gmatch("[^\n]+") do
        local field = line:match("^%s*(%S+)")
        if field and (field == name or field:sub(-#name - 1) == `/{name}`) then
            return field
        end
    end
    return nil
end

local function fetch(root: string, run: string, dest: string): number
    for _, output in ipairs(wasmstamp.OUTPUTS) do
        local name = fs.basename(output)
        local path = artifact(root, run, name)
        if not path then
            command.note(
                `The wasm job left no {name} in the run's artifacts. Run ci ps {run} to list them.`
            )
            return 1
        end
        local code = os.run({ "ci", "cp", `{run}:{path}`, dest }, { cwd = root }) or 1
        if code ~= 0 then
            return code
        end
    end
    return 0
end

---Build the three files on ci from a staged copy of the working copy.
---@param root absolute path of the project root
---@param dir scratch directory that holds the staged tree and the fetched files
---@return exit code of the build
---@return the file contents by repo path, nil when the build failed
local function build(root: string, dir: string): (number, { [string]: string }?)
    -- Stage the tree and run the wasm job on it
    local tree = `{dir}/tree`
    if not fs.mkdir(tree) then
        return 1, nil
    end
    local staged = vcs.stage(root, tree)
    if staged ~= 0 then
        return staged, nil
    end
    local log = `{dir}/log`
    local status = run_job(root, log, tree)
    local first_line = (fs.read(log) or ""):match("^[^\n]*") or ""
    local run = first_line:match("^run (.*)$")
    if run ~= nil and run ~= "" then
        command.note(`run: {run}`)
    end
    if status ~= 0 then
        return status, nil
    end
    if run == nil or run == "" then
        command.note("The wasm job printed no run id.")
        return 1, nil
    end

    -- Fetch the job's two files into a copy of the output folder
    local fetched = `{dir}/fetched`
    if not fs.mkdir(`{fetched}/{OUT_DIR}`, { parents = true }) then
        return 1, nil
    end
    local code = fetch(root, run, `{fetched}/{OUT_DIR}`)
    if code ~= 0 then
        return code, nil
    end

    -- Hash the staged sources that were built and the fetched files, and render the stamp from both
    local digests, why = wasmstamp.digest(tree, wasmstamp.source_paths(tree))
    local built, built_why = wasmstamp.digest(fetched, wasmstamp.OUTPUTS)
    if digests == nil or built == nil then
        command.note(why or built_why or "A stamped file cannot be read.")
        return 1, nil
    end
    for path, sum in pairs(built) do
        digests[path] = sum
    end
    local files: { [string]: string } = { [wasmstamp.STAMP] = wasmstamp.render(digests) }
    for _, path in ipairs(wasmstamp.OUTPUTS) do
        files[path] = fs.read(`{fetched}/{path}`) or ""
    end
    return 0, files
end

local function differing(root: string, files: { [string]: string }): { string }
    local paths: { string } = {}
    for path, text in pairs(files) do
        if fs.read(`{root}/{path}`) ~= text then
            paths[#paths + 1] = path
        end
    end
    table.sort(paths)
    return paths
end

local function write_files(root: string, files: { [string]: string }): number
    if not fs.mkdir(`{root}/{OUT_DIR}`, { parents = true }) then
        command.note(`Cannot make {OUT_DIR}.`)
        return 1
    end
    for path, text in pairs(files) do
        if not fs.write(`{root}/{path}`, text) then
            command.note(`Cannot write {path}.`)
            return 1
        end
        command.say(`wrote {path}`)
    end
    return 0
end

return command({
    summary = "Build web/card-menu to wasm on ci and write static/wasm, or check the committed files",
    runs_local = true,
    remote = false,
    requires = { "workspace" },
    flags = {
        {
            name = "check",
            kind = "boolean",
            help = "rebuild and exit 1 when a committed file differs, writing nothing",
        },
    },
    long = [[
Usage: dev wasm [--check]
A temporary directory holds a copy of the working copy's tracked and unignored files, and the ci wasm job builds web/card-menu on it under `.dev/nix/wasm.nix`. The job's `card_menu.js` and `card_menu_bg.wasm` are fetched with `ci cp`, and the stamp `card_menu.stamp` is made from the sha256 of the crate's files, its Cargo.lock, `.dev/nix/wasm.nix` and the two fetched files. The three files are written to `static/wasm`. The run id prints to stderr, and the directory is removed on every exit.

With `--check` nothing is written. The command names each committed file that differs from the build and exits 1, so a build that is not byte for byte the committed one fails.
]],
    run = function(opts: Flags, _: unknown, ctx: command.Ctx): number
        -- Make a scratch directory
        local root = ctx.root
        local dir, why = fs.mktemp({ prefix = "dev-wasm", dir = true })
        if not dir then
            return command.die(why or "")
        end

        -- Build the files on ci, then write them or compare them with the committed ones
        local ok, code = pcall(function(): number
            local status, files = build(root, dir)
            if files == nil then
                return status
            end
            if not opts.check then
                return write_files(root, files)
            end
            local paths = differing(root, files)
            for _, path in ipairs(paths) do
                command.note(`The committed {path} differs from the ci build.`)
            end
            if #paths > 0 then
                return 1
            end
            command.say("The committed wasm files match the ci build.")
            return 0
        end)

        -- Remove the scratch directory and pass on the result
        fs.remove(dir, { recursive = true })
        if not ok then
            error(code, 0)
        end
        return code
    end,
})
