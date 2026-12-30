--!strict
local command = require("@dev/command")
local forge = require("@lib/pomb/forge")
local fs = require("@dev/fs")
local os = require("@dev/os")
local regress_baseline = require("@lib/pomb/regress_baseline")
local regress_paths = require("@lib/pomb/regress_paths")
local vcs = require("@lib/pomb/vcs")

local SHOTS = ".ci-baseline-shots"
local SHOTS_ARCHIVE = "regress-baseline.tgz"
local SHIPPED = ".ci-shipped"
local INTERRUPTED = 130

type Args = {
    ---the baseline revision, the merge-base with main when nil
    rev: string?,
}

type Flags = {
    ---the entry ids to run, all entries when nil
    only: string?,
    ---the entry ids that must differ from the baseline, none when nil
    expect: string?,
    ---tell whether the change touches a path the job reads, when set
    touches: boolean?,
    ---the commit a regress row was checked on, when asking whether it carries
    carries: string?,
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

local function fetched_main(root: string): (string?, number?)
    local remote, why = forge.remote(root)
    if not remote then
        return command.die(command.vcs_sentence(why or "", root)), nil
    end
    local code = vcs.fetch(root, remote)
    if code ~= 0 then
        return nil, code
    end
    return `{remote}/main`, nil
end

local function baseline_rev(root: string, requested: string?): (string?, number?)
    if requested ~= nil and requested ~= "" then
        return resolve_sha(root, requested), nil
    end
    local remote_main, code = fetched_main(root)
    if not remote_main then
        return nil, code
    end
    return merge_base(root, remote_main), nil
end

local function fork_of(root: string, rev: string, remote_main: string): string
    local sha = vcs.fork_point(root, rev, remote_main)
    if not sha then
        return command.die(`{rev} and {remote_main} have no merge-base.`)
    end
    return sha
end

local function changed(root: string, from: string, to: string): { string }
    local paths = vcs.changed_paths(root, from, to)
    if not paths then
        return command.die(`Cannot list the paths that differ between {from} and {to}.`)
    end
    return paths
end

local function say_not_read(paths: { string })
    for _, path in ipairs(paths) do
        local entry = regress_paths.entry_for(path)
        if entry then
            command.say(`not read: {path} ({entry.reason})`)
        end
    end
end

local function say_read(paths: { string })
    for _, path in ipairs(paths) do
        command.say(`read: {path}`)
    end
end

local function tip_commit(root: string): string
    local tip = vcs.tip(root)
    if not tip then
        return command.die("Cannot read the commit of this checkout.")
    end
    return tip
end

local function touches(root: string): number
    local remote_main, code = fetched_main(root)
    if not remote_main then
        return code or 1
    end
    local tip = tip_commit(root)
    local base = fork_of(root, tip, remote_main)
    local paths = changed(root, base, tip)
    local read = regress_paths.read_paths(paths)
    if #read > 0 then
        command.say("regress needed: the change touches paths the job reads")
        say_read(read)
        return 1
    end
    command.say(`no regress needed: {#paths} changed paths, none read by the job`)
    say_not_read(paths)
    return 0
end

local function carries(root: string, checked_rev: string): number
    -- Find both commits and their fork points with main
    local remote_main, code = fetched_main(root)
    if not remote_main then
        return code or 1
    end
    local checked = resolve_sha(root, checked_rev)
    local tip = tip_commit(root)
    local old_base = fork_of(root, checked, remote_main)
    local new_base = fork_of(root, tip, remote_main)

    -- Compare the patches
    local old_patch = vcs.patch_id(root, old_base, checked)
    local new_patch = vcs.patch_id(root, new_base, tip)
    if not old_patch or not new_patch then
        command.say("no carry: a patch id could not be read, so the row does not carry")
        return 1
    end
    if old_patch ~= new_patch then
        command.say(
            `no carry: the patch differs ({old_patch} on the checked commit, {new_patch} here)`
        )
        return 1
    end

    -- Compare what main changed from the checked fork point to main now
    local moved = changed(root, old_base, resolve_sha(root, remote_main))
    local read = regress_paths.read_paths(moved)
    if #read > 0 then
        command.say("no carry: main moved in paths the job reads")
        say_read(read)
        return 1
    end
    command.say(
        `carry: the patch is the same and main moved in {#moved} paths, none read by the job`
    )
    say_not_read(moved)
    return 0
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

type JobOpts = {
    ---the repository whose checkout the ci command runs in
    root: string,
    ---the file that keeps the job's output
    log: string,
    ---the staged tree the job runs on
    tree: string,
    ---the ci job name
    job: string,
    ---the tree id the run vouches for, nil when it vouches for none
    source_tree: string?,
    ---the entry ids to replay, nil for every entry
    only: string?,
    ---the entry ids that must differ from the baseline, nil for none
    expect: string?,
    ---the text each printed line starts with, empty for none
    prefix: string,
}

local function run_job(opts: JobOpts): number
    local argv = {
        "bash",
        "-o",
        "pipefail",
        "-c",
        'ci -C "$2" run --local --job "$3" -f "${@:5}" | tee "$1" | sed "s/^/$4/"',
        "bash",
        opts.log,
        opts.tree,
        opts.job,
        opts.prefix,
    }
    if opts.source_tree then
        table.insert(argv, "--source-tree")
        table.insert(argv, opts.source_tree)
    end
    if opts.only or opts.expect then
        table.insert(argv, "--")
    end
    if opts.only then
        table.insert(argv, "--only")
        table.insert(argv, opts.only)
    end
    if opts.expect then
        table.insert(argv, "--expect")
        table.insert(argv, opts.expect)
    end
    return os.run(argv, { cwd = opts.root, env = { DEV_AGENT = "pomb/regress" } }) or 1
end

local function run_id(log: string): string?
    local text = fs.read(log) or ""
    local first_line = text:match("^[^\n]*") or ""
    local run = first_line:match("^run (.*)$")
    if run == nil or run == "" then
        return nil
    end
    return run
end

local function artifact_path(root: string, run: string, name: string): string?
    local listing = os.capture({ "ci", "ps", run }, { cwd = root, stderr = "null" })
    for line in listing:gmatch("[^\n]+") do
        local field = line:match("^%s*(%S+)")
        if field and field:sub(-#name) == name then
            return field
        end
    end
    return nil
end

type PullOpts = {
    ---the repository whose checkout the ci command runs in
    root: string,
    ---the id of the baseline run
    run: string,
    ---the staged copy that receives the shots
    tree: string,
    ---a folder that holds the downloaded archive
    scratch: string,
}

local function pull_shots(opts: PullOpts): (boolean?, string?)
    local run = opts.run
    local path = artifact_path(opts.root, run, SHOTS_ARCHIVE)
    if not path then
        return nil,
            `The baseline run {run} kept no {SHOTS_ARCHIVE}. Run ci ps {run} to list its artifacts.`
    end
    local archive = `{opts.scratch}/{SHOTS_ARCHIVE}`
    if os.run({ "ci", "cp", `{run}:{path}`, opts.scratch }, { cwd = opts.root }) ~= 0 then
        return nil, `Cannot copy {SHOTS_ARCHIVE} from the baseline run {run}.`
    end
    local shots = `{opts.tree}/{SHOTS}`
    if not fs.mkdir(shots) then
        return nil, `Cannot make {SHOTS}/ in the staged copy.`
    end
    if os.run({ "tar", "xzf", archive, "-C", shots }) ~= 0 then
        return nil, `Cannot unpack {SHOTS_ARCHIVE} of the baseline run {run}.`
    end
    return true, nil
end

local function report(root: string, log: string)
    local run = run_id(log)
    if run == nil then
        return
    end
    command.note(`run: {run}`)
    local path = artifact_path(root, run, "regress-report.tgz")
    if path then
        command.note(`report: ci cp {run}:{path} DST`)
    else
        command.note(
            `The regress report is not in the run's artifacts. Run ci ps {run} to list them.`
        )
    end
end

return command({
    summary = "Diff this tree's screenshots against a baseline revision's cached shots on a ci browser runner",
    runs_local = true,
    remote = false,
    positional = true,
    flags = {
        {
            name = "only",
            kind = "string",
            help = "entry ids to run, separated by commas, every entry by default",
        },
        {
            name = "expect",
            kind = "string",
            help = "entry ids that must differ from the baseline, "
                .. "separated by commas, none by default",
        },
        {
            name = "touches",
            kind = "boolean",
            help = "tell whether the change since main touches a path the job reads, and run nothing",
        },
        {
            name = "carries",
            kind = "string",
            help = "tell whether a regress row checked on COMMIT carries to this commit, and run nothing",
        },
    },
    args = {
        { name = "rev", help = "the baseline revision, the merge-base with main by default" },
    },
    long = [[
usage: dev regress [REV] [--only IDS] [--expect IDS]
       dev regress --touches
       dev regress --carries COMMIT
Two questions start no ci run, take no REV, --only or --expect and work in a git and a jj checkout. Both compare against main on the remote of record, fetched first, and the tip of this checkout (the git HEAD, or the jj working-copy commit). Exit 0 answers no regress or a carry, exit 1 answers regress or no carry. The first line on stdout starts with one of the labels `regress needed`, `no regress needed`, `carry` or `no carry`, and the lines after it name the paths (`read:` or `not read:`) or the reason.

--touches asks whether the change since the fork point with main touches a path the regress job reads. The job reads every path except the ones listed in .dev/lib/pomb/regress_paths.luau, each with the reason it cannot, so a new file or folder counts as read until someone lists it. A rename lists both of its paths. A card whose change touches only listed paths needs no regress row.

--carries COMMIT asks whether a regress row checked on COMMIT holds for this commit after a rebase. It answers yes only when both commits carry the same git patch id over their own fork points with main and every path main changed from the fork point of COMMIT to main now is not read by the job, whether or not this commit was rebased onto it. A change in Cargo.toml, such as a version bump, is read, so it never carries.

IDS is a comma-separated list of manifest entry ids, and an id also matches every entry that starts with it and a dash. The job runs only those entries and its report lists the entries it ran and the ones it skipped. An id that matches no entry fails the run.

--expect IDS lists entries, by exact id with no prefix match, that the change is meant to alter, so a card that changes how a screen looks can still carry a regress row. A listed entry passes when it comes back as `differs` or `size` and fails the run when it comes back as `same`, `skipped` or `error`, and every other entry keeps the rule that any difference fails. An id that names no manifest entry, or that --only leaves out, exits 2 before a browser starts. report.json marks each listed entry expected and counts them in its summary, and the output ends with an expected: line that names each with its status. Only the regress job gets the list, so the regress-baseline job is still reused when no --only is given. An empty list is refused before any job starts.

The baseline side runs first as its own ci job, regress-baseline, which replays every entry on REV and keeps its shots as regress-baseline.tgz. ci reuses that job when its key matches an earlier passed run. The key is the tree the job runs on, the image and the dev digest. The tree is REV exported at its root with the candidate's own copy of .ci/jobs.lua, .dev/parity, .dev/lib, .dev/golden-master-board.json, rust-toolchain.toml, the dev build and shots commands and tools/seedgoldenmaster (the paths listed in .dev/lib/pomb/regress_baseline.luau), so a change to src, static, templates or Cargo files never changes the key and a change to a listed path does. The tree is staged in a folder named for its tree id under ~/.cache/pomb/regress-baseline, because ci names a local run's project from the folder path, and the folder is removed on every exit. A hit costs no machine time and its log says reused from run. The first run after a main landing is a miss, which costs the baseline build and replay as before, and a run is kept 30 days and then swept, so a hit needs a run of the same key from the last 30 days. With --only the words reach the baseline job too, so ci never reuses it and the run costs what it did before. The command stops with the baseline run id and starts no regress job when the baseline job fails, which includes an entry that fails to replay, or when its artifact cannot be pulled, and a failed job is never reused. The regress job refuses shots made by another Chromium or for another entry list before it replays an entry.

REV defaults to the merge-base of HEAD and main on the remote of record, so a candidate behind main reports only its own diffs. The baseline sha prints to stderr before the run, and a `shipped:` line then names the tree the run vouches for and the commit of the staged copy, or says the run vouches for no tree. The shipped line and the baseline line go to .ci-shipped in the staged copy, and the first step of the job prints that file. A temporary directory holds a copy of the working copy's tracked and unignored files, the ci regress job runs on that directory with the baseline shots unpacked into .ci-baseline-shots/, and the directory is removed on every exit, so the working tree is never written. When the copy has no uncommitted change, the run is started with `--source-tree` set to the tree of its head commit, which lets a board check hold the run to the checked commit. A copy with an uncommitted change gets no such flag and a note says so. The report, diff images included, is kept as a ci artifact, and the run id and the `ci cp` command that fetches it print at the end.
]],
    run = function(opts: Flags, args: Args, ctx: command.Ctx): number
        -- Check the arguments
        local root = ctx.root
        local only = opts.only
        local expect = opts.expect
        if opts.touches or opts.carries then
            if opts.touches and opts.carries then
                return command.die("Give --touches or --carries, not both.")
            end
            if only or (args.rev and args.rev ~= "") then
                return command.die("The --touches and --carries questions take no REV or --only.")
            end
            if expect then
                return command.die("The --touches and --carries questions take no --expect.")
            end
            if opts.carries == "" then
                return command.die("The --carries option needs a commit.")
            end
            if opts.carries then
                return carries(root, opts.carries)
            end
            return touches(root)
        end
        if only == "" then
            return command.die("The --only option needs at least one entry id.")
        end
        if expect == "" then
            return command.die("The --expect option needs at least one entry id.")
        end
        if only then
            command.note(`only: {only}`)
        end
        if expect then
            command.note(`expect: {expect}`)
        end

        -- Resolve the baseline revision
        local rev, fetch_code = baseline_rev(root, args.rev)
        if not rev then
            return fetch_code or 1
        end
        command.note(`baseline: {rev}`)

        -- Refuse when a baseline shots directory is already there
        if fs.exists(`{root}/{SHOTS}`) then
            return command.die(`Refusing to start because {SHOTS}/ already exists.`)
        end

        -- Make a scratch directory
        local dir, why = fs.mktemp({ prefix = "dev-regress", dir = true })
        if not dir then
            return command.die(why or "")
        end

        -- Stage the tree, run the baseline job, pull its shots and run the job
        local baseline_dir: string? = nil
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
            local staged_baseline, stage_why = regress_baseline.stage({
                root = root,
                rev = rev,
                candidate = tree,
                cache = regress_baseline.cache_root(),
            })
            if not staged_baseline then
                command.note(stage_why or "Cannot stage the baseline tree.")
                return 1
            end
            baseline_dir = staged_baseline

            local baseline_log = `{dir}/baseline-log`
            local baseline_status = run_job({
                root = root,
                log = baseline_log,
                tree = staged_baseline,
                job = "regress-baseline",
                source_tree = nil,
                only = only,
                expect = nil,
                prefix = "baseline: ",
            })
            local baseline_run = run_id(baseline_log)
            if baseline_run then
                command.note(`baseline run: {baseline_run}`)
            end
            if baseline_status == INTERRUPTED then
                return baseline_status
            end
            if baseline_status ~= 0 or not baseline_run then
                command.note(
                    `The regress-baseline job failed in run {baseline_run or "unknown"}, so no regress job was started.`
                )
                return 1
            end
            local pulled, pull_why =
                pull_shots({ root = root, run = baseline_run, tree = tree, scratch = dir })
            if not pulled then
                command.note(pull_why or "Cannot pull the baseline shots.")
                return 1
            end

            local log = `{dir}/log`
            local status = run_job({
                root = root,
                log = log,
                tree = tree,
                job = "regress",
                source_tree = source_tree,
                only = only,
                expect = expect,
                prefix = "",
            })
            if status ~= INTERRUPTED then
                report(root, log)
            end
            return status
        end)

        -- Remove the scratch and baseline directories and pass on the result
        fs.remove(dir, { recursive = true })
        if baseline_dir then
            fs.remove(baseline_dir, { recursive = true })
        end
        if not ok then
            error(code, 0)
        end
        return code
    end,
})
