--!strict
local command = require("@dev/command")
local forge = require("@dev/forge")
local fs = require("@dev/fs")
local os = require("@dev/os")
local vcs = require("@lib/pomb/vcs")

local BASELINE = ".ci-baseline"
local SHIPPED = ".ci-shipped"
local INTERRUPTED = 130

type Args = {
    ---the baseline revision, the merge-base with main when nil
    rev: string?,
}

type Flags = {
    ---the entry ids to run, all entries when nil
    only: string?,
}

local function resolve_sha(root: string, rev: string): string
    local sha = vcs.resolve(root, rev)
    if not sha then
        return command.die(`Cannot resolve {rev} to a commit.`)
    end
    return sha
end

local function merge_base(root: string, remote_main: string): string
    local sha = vcs.merge_base(root, remote_main)
    if not sha then
        return command.die(`HEAD and {remote_main} have no merge-base.`)
    end
    return sha
end

local function baseline_rev(root: string, requested: string?): (string?, number?)
    if requested ~= nil and requested ~= "" then
        return resolve_sha(root, requested), nil
    end
    local found, why = forge.resolve(root)
    if not found then
        return command.die(command.vcs_sentence(why or "", root)), nil
    end
    local code = vcs.fetch(root, found.remote)
    if code ~= 0 then
        return nil, code
    end
    return merge_base(root, `{found.remote}/main`), nil
end

local function shipped_line(tree: string, source_tree: string?): string
    if not source_tree then
        return "shipped: no tree, the working copy has uncommitted changes"
    end
    local sha = vcs.head(tree)
    if not sha then
        return command.die("Cannot read the commit of the staged copy.")
    end
    return `shipped: tree {source_tree} of commit {sha}`
end

local function run_job(
    root: string,
    log: string,
    tree: string,
    source_tree: string?,
    only: string?
): number
    local argv = {
        "bash",
        "-o",
        "pipefail",
        "-c",
        'ci -C "$2" run --local --job regress -f "${@:3}" | tee "$1"',
        "bash",
        log,
        tree,
    }
    if source_tree then
        table.insert(argv, "--source-tree")
        table.insert(argv, source_tree)
    end
    if only then
        table.insert(argv, "--")
        table.insert(argv, "--only")
        table.insert(argv, only)
    end
    return os.run(argv, { cwd = root, env = { DEV_AGENT = "pomb/regress" } }) or 1
end

local function report(root: string, log: string)
    local text = fs.read(log) or ""
    local first_line = text:match("^[^\n]*") or ""
    local run = first_line:match("^run (.*)$")
    if run == nil or run == "" then
        return
    end
    command.note(`run: {run}`)
    local listing = os.capture({ "ci", "ps", run }, { cwd = root, stderr = "null" })
    local path: string? = nil
    for line in listing:gmatch("[^\n]+") do
        local field = line:match("^%s*(%S+)")
        if field and field:find("regress%-report%.tgz$") then
            path = field
            break
        end
    end
    if path then
        command.note(`report: ci cp {run}:{path} DST`)
    else
        command.note(
            `The regress report is not in the run's artifacts. Run ci ps {run} to list them.`
        )
    end
end

return command({
    summary = "Diff this tree's screenshots against a baseline revision on a ci browser runner",
    runs_local = true,
    remote = false,
    positional = true,
    flags = {
        {
            name = "only",
            kind = "string",
            help = "entry ids to run, separated by commas, every entry by default",
        },
    },
    args = {
        { name = "rev", help = "the baseline revision, the merge-base with main by default" },
    },
    long = [[
usage: dev regress [REV] [--only IDS]
IDS is a comma-separated list of manifest entry ids, and an id also matches every entry that starts with it and a dash. The job runs only those entries and its report lists the entries it ran and the ones it skipped. An id that matches no entry fails the run.

REV defaults to the merge-base of HEAD and main on the remote of record, so a candidate behind main reports only its own diffs. The baseline sha prints to stderr before the run, and a `shipped:` line then names the tree the run vouches for and the commit of the staged copy, or says the run vouches for no tree. The shipped line and the baseline line go to .ci-shipped in the staged copy, and the first step of the job prints that file. A temporary directory holds a copy of the working copy's tracked and unignored files plus the revision exported to .ci-baseline/, the ci regress job runs on that directory, and the directory is removed on every exit, so the working tree is never written. When the copy has no uncommitted change, the run is started with `--source-tree` set to the tree of its head commit, which lets a board check hold the run to the checked commit. A copy with an uncommitted change gets no such flag and a note says so. The report, diff images included, is kept as a ci artifact, and the run id and the `ci cp` command that fetches it print at the end.
]],
    run = function(opts: Flags, args: Args, ctx: command.Ctx): number
        -- Check the arguments
        local root = ctx.root
        local only = opts.only
        if only == "" then
            return command.die("The --only option needs at least one entry id.")
        end
        if only then
            command.note(`only: {only}`)
        end

        -- Resolve the baseline revision
        local rev, fetch_code = baseline_rev(root, args.rev)
        if not rev then
            return fetch_code or 1
        end
        command.note(`baseline: {rev}`)

        -- Refuse when a baseline directory is already there
        if fs.exists(`{root}/{BASELINE}`) then
            return command.die(`Refusing to start because {BASELINE}/ already exists.`)
        end

        -- Make a scratch directory
        local dir, why = fs.mktemp({ prefix = "dev-regress", dir = true })
        if not dir then
            return command.die(why or "")
        end

        -- Stage the tree, export the baseline and run the job
        local ok, code = pcall(function(): number
            local tree = `{dir}/tree`
            if not fs.mkdir(tree) then
                return 1
            end
            local staged = vcs.stage(root, tree)
            if staged ~= 0 then
                return staged
            end
            local source_tree = vcs.staged_tree(tree)
            local shipped = shipped_line(tree, source_tree)
            command.note(shipped)
            if not fs.write(`{tree}/{SHIPPED}`, `{shipped}\nbaseline: {rev}\n`) then
                return 1
            end
            if not source_tree then
                command.note(
                    "The working copy has uncommitted changes, so the run vouches for no tree and its board check row cannot pass until the change is committed."
                )
            end
            local exported = vcs.export(root, rev, tree, `{BASELINE}/`)
            if exported ~= 0 then
                return exported
            end
            local log = `{dir}/log`
            local status = run_job(root, log, tree, source_tree, only)
            if status ~= INTERRUPTED then
                report(root, log)
            end
            return status
        end)

        -- Remove the scratch directory and pass on the result
        fs.remove(dir, { recursive = true })
        if not ok then
            error(code, 0)
        end
        return code
    end,
})
