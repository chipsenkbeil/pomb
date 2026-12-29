--!strict
---The tree the cached regress baseline job runs on.
---
---The baseline job reads the baseline revision, the harness, the dev commands it calls and the
---seed data, and ci keys a reusable job on the tree it ships. The baseline tree is therefore the
---revision exported at its root, with each path on `CANDIDATE_PATHS` replaced by the candidate's
---copy. A candidate change to any other path never reaches the tree, and a change to a listed
---path does. A local run takes its project name from the directory of its tree, so the tree
---lives in a folder named for its tree id under a fixed cache root, and the same files always
---give the same folder and so the same ci key.
local fs = require("@dev/fs")
local os = require("@dev/os")
local vcs = require("@lib/pomb/vcs")

local M = {}

---The paths the baseline tree takes from the candidate, files or folders ending in a slash.
M.CANDIDATE_PATHS = {
    ".ci/jobs.lua",
    ".dev/commands/build.luau",
    ".dev/commands/shots/",
    ".dev/commands/tools/seedgoldenmaster.luau",
    ".dev/golden-master-board.json",
    ".dev/lib/",
    ".dev/parity/",
    "rust-toolchain.toml",
}

---What `build` and `stage` need to name a baseline tree.
export type StageOpts = {
    ---absolute path of the repository, a jj one when `.jj` exists there
    root: string,
    ---full commit id of the baseline revision
    rev: string,
    ---folder that holds the candidate's files
    candidate: string,
    ---folder that holds the baseline trees, made when it is missing
    cache: string,
}

---Name the folder that holds the baseline trees.
---@return folder a folder under HOME, the same for every checkout of the repository
function M.cache_root(): string
    local folder = ".cache/pomb/regress-baseline"
    return fs.join(os.getenv("HOME") or "", folder)
end

local function build(opts: StageOpts, dir: string): (string?, string?)
    local replace =
        'dst="$1/${3%/}"; rm -rf "$dst"; src="$2/${3%/}"; if [ -e "$src" ] || [ -L "$src" ]; then mkdir -p "$(dirname "$dst")" && cp -a "$src" "$dst"; fi'
    local commit = 'git init -q "$1" && git -C "$1" add -A -f && git -C "$1" -c core.hooksPath=/dev/null '
        .. "-c commit.gpgsign=false -c user.name=pomb -c user.email=pomb@localhost commit -q --no-verify -m baseline "
        .. '&& git -C "$1" show -s --format=%T HEAD'
    local exported = vcs.export(opts.root, opts.rev, dir, "")
    if exported ~= 0 then
        return nil, `Cannot export {opts.rev} into the baseline tree.`
    end
    for _, path in ipairs(M.CANDIDATE_PATHS) do
        local copied = os.run({ "bash", "-c", replace, "bash", dir, opts.candidate, path })
        if copied ~= 0 then
            return nil, `Cannot copy {path} into the baseline tree.`
        end
    end
    local out, code = os.capture({ "bash", "-o", "pipefail", "-c", commit, "bash", dir })
    local id = out:match("^(%x+)")
    if code ~= 0 or not id then
        return nil, "Cannot name the git tree of the baseline tree."
    end
    return id, nil
end

---Stage the baseline tree of a regress run in a folder named for its tree id.
---
---A folder that already holds the same tree is left as it is. The caller removes the folder when
---its run ends.
---@param opts the repository, the baseline revision, the candidate folder and the cache folder
---@return dir the folder of the staged tree, nil when staging failed
---@return why what failed, nil on success
function M.stage(opts: StageOpts): (string?, string?)
    local cache = opts.cache
    local made, made_why = fs.mkdir(cache, { parents = true })
    if not made then
        return nil, made_why
    end
    local scratch, scratch_why = fs.mktemp({ prefix = "regress-baseline", dir = true })
    if not scratch then
        return nil, scratch_why
    end
    local id, why = build(opts, scratch)
    if not id then
        fs.remove(scratch, { recursive = true })
        return nil, why
    end
    local dir = fs.join(cache, id)
    local part = fs.join(cache, `.part-{id}-{scratch:match("[^/]+$")}`)
    local copied, copy_why = fs.move(scratch, part)
    if not copied then
        fs.remove(scratch, { recursive = true })
        fs.remove(part, { recursive = true })
        return nil, copy_why
    end
    local moved, move_why, reason = fs.move(part, dir)
    if moved then
        return dir, nil
    end
    fs.remove(part, { recursive = true })
    if reason == fs.Reason.EXISTS then
        return dir, nil
    end
    return nil, move_why
end

return M
