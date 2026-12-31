--!strict
local os = require("@dev/os")
local fs = require("@dev/fs")

local M = {}

local function quiet(dir: string?): os.RunOpts
    return { cwd = dir, stderr = "null" }
end

---File-listing commands by checkout kind
local STAGE = {
    git = "git ls-files -z --cached --others --exclude-standard",
    jj = "jj --no-pager file list | tr '\\n' '\\0'",
}

local function is_jj(dir: string): boolean
    return fs.is_dir(dir .. "/.jj")
end

local function jj_revset(rev: string): string
    local remote, name = rev:match("^([^/@]+)/([^@]+)$")
    if remote then
        return `{name}@{remote}`
    end
    return rev
end

local function jj_commit(dir: string, revset: string): string?
    local out, code = os.capture(
        { "jj", "--no-pager", "log", "--no-graph", "-r", revset, "-T", 'commit_id ++ "\\n"' },
        quiet(dir)
    )
    return if code == 0 then out:match("^%x+") else nil
end

---Copy the tracked and new unignored files of the working copy at `root` into `tree`.
---
---Leave a git checkout in `tree` with a clean status. Its head is the git head commit, or the
---working-copy commit in jj, whose files are the ones copied.
---@param root absolute path of the repository, a jj one when `.jj` exists there
---@param tree existing directory that receives the files
---@return code exit status of the copy
function M.stage(root: string, tree: string): number
    -- Copy the listed files of the working copy into tree
    local lister = if is_jj(root) then STAGE.jj else STAGE.git
    local copied = os.run({
        "bash",
        "-o",
        "pipefail",
        "-c",
        `{lister} | while IFS= read -r -d "" path; do if [ -e "$path" ] || [ -L "$path" ]; then printf "%s\\0" "$path"; fi; done | tar -cf - --null -T - | tar -xf - -C "$1"`,
        "bash",
        tree,
    }, { cwd = root }) or 1
    if copied ~= 0 then
        return copied
    end

    -- Find the commit the copy stands on and the object store that holds it
    local sha = if is_jj(root) then jj_commit(root, "@") else M.head(root)
    local store: string?
    if is_jj(root) then
        store = os.capture({ "jj", "--no-pager", "git", "root" }, quiet(root))
    else
        store = os.capture(
            { "git", "rev-parse", "--path-format=absolute", "--git-common-dir" },
            quiet(root)
        )
    end
    store = store and store:gsub("%s+$", "")
    if not sha or not store or store == "" then
        return 1
    end

    -- Make tree a git checkout at that commit, with untracked files hidden
    return os.run({
        "bash",
        "-o",
        "pipefail",
        "-c",
        'git init -q "$1" && printf "%s/objects\\n" "$2" >"$1/.git/objects/info/alternates" '
            .. '&& git -C "$1" update-ref HEAD "$3" && git -C "$1" reset -q '
            .. '&& git -C "$1" config status.showUntrackedFiles no',
        "bash",
        tree,
        store,
        sha,
    }) or 1
end

---Name the git tree of the head commit in a copy that `stage` made, when that copy is clean.
---@param tree directory that `stage` filled
---@return id tree id, nil when the status lists a change or git could not answer
function M.staged_tree(tree: string): string?
    local status, status_code =
        os.capture({ "git", "-C", tree, "status", "--porcelain", "--untracked-files=all" }, quiet())
    if status_code ~= 0 or status ~= "" then
        return nil
    end
    local out, code =
        os.capture({ "git", "-C", tree, "show", "-s", "--format=%T", "HEAD" }, quiet())
    return if code == 0 then out:match("^%x+") else nil
end

---Write the files of commit `rev` under `tree/prefix`.
---@param root absolute path of the repository, a jj one when `.jj` exists there
---@param rev full commit id
---@param tree existing directory that receives the files
---@param prefix path under `tree`, ending in `/`
---@return code exit status of the export
function M.export(root: string, rev: string, tree: string, prefix: string): number
    local script: string
    local dest: string
    if is_jj(root) then
        dest = `{tree}/{prefix}`
        script = 'jj --no-pager file list -r "$1" | while IFS= read -r path; do '
            .. 'mkdir -p "$2/$(dirname "$path")" '
            .. '&& jj --no-pager file show -r "$1" "$path" >"$2/$path" || exit 1; done'
    else
        dest = tree
        script = 'git archive --prefix="$3" "$1" | tar -xf - -C "$2"'
    end
    return os.run(
        { "bash", "-o", "pipefail", "-c", script, "bash", rev, dest, prefix },
        { cwd = root }
    ) or 1
end

---Name the commit the checkout at `dir` sits on.
---
---That is the git HEAD, or the parent of the working-copy commit in jj.
---@param dir absolute path of the repository or worktree
---@return sha full commit id, nil when it cannot be read
function M.head(dir: string): string?
    if is_jj(dir) then
        return jj_commit(dir, "@-")
    end
    local out, code = os.capture({ "git", "-C", dir, "rev-parse", "HEAD" }, quiet())
    return if code == 0 then out:match("^%x+") else nil
end

---Name the first parent of a commit.
---@param root absolute path of the repository, a jj one when `.jj` exists there
---@param rev full commit id
---@return sha full commit id, nil when `rev` has no parent
function M.parent(root: string, rev: string): string?
    if is_jj(root) then
        return jj_commit(root, `{rev}-`)
    end
    local out, code =
        os.capture({ "git", "rev-parse", "--verify", "--quiet", `{rev}^` }, quiet(root))
    return if code == 0 then out:match("^%x+") else nil
end

---Find the newest common ancestor of the current commit and `remote_main`.
---@param root absolute path of the repository
---@param remote_main remote branch as `remote/main`
---@return sha full commit id, nil when there is none
function M.merge_base(root: string, remote_main: string): string?
    if is_jj(root) then
        return jj_commit(root, ("heads(::@- & ::%s)"):format(jj_revset(remote_main)))
    end
    local out, code = os.capture({ "git", "merge-base", "HEAD", remote_main }, quiet(root))
    return if code == 0 then out:match("^%x+") else nil
end

---Name the commit that holds the change under test.
---@param root absolute path of the repository, a jj one when `.jj` exists there
---@return sha full commit id, the git HEAD or the jj working-copy commit, nil when unreadable
function M.tip(root: string): string?
    if is_jj(root) then
        return jj_commit(root, "@")
    end
    return M.head(root)
end

---Find the newest common ancestor of a commit and `remote_main`.
---@param root absolute path of the repository, a jj one when `.jj` exists there
---@param rev full commit id
---@param remote_main remote branch as `remote/main`
---@return sha full commit id, nil when there is none
function M.fork_point(root: string, rev: string, remote_main: string): string?
    if is_jj(root) then
        return jj_commit(root, `heads(::{rev} & ::{jj_revset(remote_main)})`)
    end
    local out, code = os.capture({ "git", "merge-base", rev, remote_main }, quiet(root))
    return if code == 0 then out:match("^%x+") else nil
end

local JJ_DIFF_ENTRY =
    'self.source().path().display() ++ "\\n" ++ self.target().path().display() ++ "\\n"'

---List every path that differs between two commits.
---
---A rename or a copy lists both of its paths. Git quotes an unusual path, which the caller then
---finds on no list.
---@param root absolute path of the repository, a jj one when `.jj` exists there
---@param from full commit id of the older side
---@param to full commit id of the newer side
---@return paths sorted and without repeats, nil when the diff could not be read
function M.changed_paths(root: string, from: string, to: string): { string }?
    local argv = if is_jj(root)
        then { "jj", "--no-pager", "diff", "--from", from, "--to", to, "-T", JJ_DIFF_ENTRY }
        else { "git", "diff", "--name-only", "--no-renames", from, to }
    local out, code = os.capture(argv, quiet(root))
    if code ~= 0 then
        return nil
    end
    local seen: { [string]: boolean } = {}
    local paths = {}
    for path in out:gmatch("[^\n]+") do
        if not seen[path] then
            seen[path] = true
            table.insert(paths, path)
        end
    end
    table.sort(paths)
    return paths
end

---Name the git patch id of the change between two commits.
---@param root absolute path of the repository, a jj one when `.jj` exists there
---@param base full commit id the change starts from
---@param rev full commit id the change ends at
---@return id patch id, nil when the diff is empty or could not be read
function M.patch_id(root: string, base: string, rev: string): string?
    local argv = if is_jj(root)
        then { "jj", "--no-pager", "diff", "--git", "--from", base, "--to", rev }
        else { "git", "diff", base, rev }
    local diff, code = os.capture(argv, quiet(root))
    if code ~= 0 or diff == "" then
        return nil
    end
    local out = os.capture_input({ "git", "patch-id", "--stable" }, diff, quiet(root))
    return out:match("^(%x+)")
end

---Tell whether commit `rev` is `remote_main` or one of its ancestors.
---@param root absolute path of the repository
---@param rev full commit id
---@param remote_main remote branch as `remote/main`
---@return ancestor false when it is not, or when either side names no commit
function M.is_ancestor(root: string, rev: string, remote_main: string): boolean
    if is_jj(root) then
        return jj_commit(root, ("%s & ::%s"):format(rev, jj_revset(remote_main))) ~= nil
    end
    return os.run({ "git", "merge-base", "--is-ancestor", rev, remote_main }, quiet(root)) == 0
end

---Update the remote-tracking branches of `remote`.
---@param root absolute path of the repository, a jj one when `.jj` exists there
---@param remote remote name
---@return code exit status of the fetch
function M.fetch(root: string, remote: string): number
    local argv = if is_jj(root)
        then { "jj", "--no-pager", "git", "fetch", "--remote", remote }
        else { "git", "fetch", "-q", remote }
    return os.run(argv, { cwd = root }) or 1
end

---Resolve `rev` to a full commit id.
---@param root absolute path of the repository
---@param rev revision, where `remote/branch` means `branch@remote` in jj
---@return sha full commit id, nil when `rev` names no commit
function M.resolve(root: string, rev: string): string?
    if is_jj(root) then
        return jj_commit(root, jj_revset(rev))
    end
    local out, code =
        os.capture({ "git", "rev-parse", "--verify", "--quiet", rev .. "^{commit}" }, quiet(root))
    return if code == 0 then out:match("^%x+") else nil
end

---Read the file at `path` in commit `rev`.
---@param root absolute path of the repository, a jj one when `.jj` exists there
---@param rev full commit id
---@param path path of the file from the repository root
---@return content file content, nil when the commit or the file is missing
function M.show(root: string, rev: string, path: string): string?
    local argv = if is_jj(root)
        then { "jj", "--no-pager", "file", "show", "-r", rev, path }
        else { "git", "show", `{rev}:{path}` }
    local out, code = os.capture(argv, quiet(root))
    return if code == 0 then out else nil
end

---Find the main checkout of the repository that holds `dir`, even from a linked worktree or
---workspace.
---@param dir absolute path inside the repository, a jj one when `.jj` exists there
---@return root absolute path of the main checkout, nil when `dir` is in no repository
function M.repo_root(dir: string): string?
    local argv = if is_jj(dir)
        then { "jj", "--no-pager", "git", "root" }
        else { "git", "rev-parse", "--path-format=absolute", "--git-common-dir" }
    local out, code = os.capture(argv, quiet(dir))
    local path = out:gsub("%s+$", "")
    if code ~= 0 or path == "" then
        return nil
    end
    path = path:gsub("/%.jj/repo/store/git$", "")
    path = path:gsub("/%.git$", "")
    return path
end

---Find the nearest tag matching `glob` in the history of `rev`.
---@param root absolute path of the repository
---@param rev full commit id
---@param glob tag name glob such as `v*`
---@return tag tag name, nil when no matching tag is in the history
function M.last_tag(root: string, rev: string, glob: string): string?
    if is_jj(root) then
        local out, code = os.capture({
            "jj",
            "--no-pager",
            "tag",
            "list",
            "-r",
            ('heads(::%s & tags(glob:"%s"))'):format(rev, glob),
            "-T",
            'name ++ "\\n"',
        }, quiet(root))
        if code ~= 0 then
            return nil
        end
        local escaped = glob:gsub("%p", "%%%0"):gsub("%%%*", ".*")
        local pattern = `^{escaped}$`
        for name in out:gmatch("[^\n]+") do
            if name:find(pattern) then
                return name
            end
        end
        return nil
    end
    local out, code =
        os.capture({ "git", "describe", "--tags", "--match", glob, "--abbrev=0", rev }, quiet(root))
    return if code == 0 then out:match("^[^\n]+") else nil
end

export type Workspace = {
    ---the workspace folder's name
    name: string,
    ---absolute path of the workspace
    path: string,
}

---List the workspaces that `dev ws ls` prints for the repository at `root` and `matches` accepts.
---@param root absolute path of the repository
---@param matches tells whether a workspace name and path are one wanted
---@return found the matching workspaces in listed order, nil when dev ws ls failed
local function listed_workspaces(
    root: string,
    matches: (name: string, path: string) -> boolean
): { Workspace }?
    local out, code = os.capture({ "dev", "ws", "ls" }, quiet(root))
    if code ~= 0 then
        return nil
    end
    local found: { Workspace } = {}
    for line in out:gmatch("[^\n]+") do
        local name, path = line:match("^([^\t]+)\t(.+)$")
        if name and path and matches(name, path) then
            table.insert(found, { name = name, path = path })
        end
    end
    return found
end

---Find the `dev ws` workspaces named for a card, never one named by less than a card prefix.
---@param root absolute path of the repository
---@param card the card id, in full or as a prefix
---@return found the workspaces whose name starts with the card or is a prefix of it, nil when dev ws ls failed
function M.card_workspaces(root: string, card: string): { Workspace }?
    local CARD_PREFIX_CHARS = 8
    return listed_workspaces(root, function(name: string): boolean
        if name:sub(1, #card) == card then
            return true
        end
        return #name >= CARD_PREFIX_CHARS and card:sub(1, #name) == name
    end)
end

---Find the `dev ws` workspace that a name or a path points at.
---@param root absolute path of the repository
---@param word a workspace folder's name or its path
---@return found the workspace, nil when none matches
---@return listed false when dev ws ls failed
function M.named_workspace(root: string, word: string): (Workspace?, boolean)
    word = word:gsub("/+$", "")
    local found = listed_workspaces(root, function(name: string, path: string): boolean
        return name == word or path == word
    end)
    if not found then
        return nil, false
    end
    return found[1], true
end

---Remove a `dev ws` workspace with `dev ws rm`, which keeps a folder holding unsaved changes.
---@param root absolute path of the repository
---@param name the workspace folder's name
---@return removed false when dev ws rm refused
---@return why the first line dev ws rm printed, without its final period
function M.remove_workspace(root: string, name: string): (boolean, string?)
    local out, code = os.capture({ "dev", "ws", "rm", name }, { cwd = root, stderr = "stdout" })
    if code == 0 then
        return true, nil
    end
    local first = out:match("^[^\n]+") or "it printed nothing"
    return false, (first:gsub("%.$", ""))
end

---Delete the jj bookmark `name` when the repository lists it.
---@param root absolute path of the repository, a jj one when `.jj` exists there
---@param name the bookmark name
---@return problem what went wrong, nil when the bookmark is gone or never existed
function M.delete_bookmark(root: string, name: string): string?
    if not is_jj(root) then
        return nil
    end
    local listing, code =
        os.capture({ "jj", "--no-pager", "bookmark", "list", "-T", 'name ++ "\\n"' }, quiet(root))
    if code ~= 0 then
        return ("Could not list jj bookmarks, so the bookmark %s is left in jj."):format(name)
    end
    for found in listing:gmatch("[^\n]+") do
        if found == name then
            local delete = { "jj", "--no-pager", "bookmark", "delete", name }
            if os.run(delete, { cwd = root }) ~= 0 then
                return ("Could not delete jj bookmark %s."):format(name)
            end
            return nil
        end
    end
    return nil
end

---Count the commits reachable from `to` and not from `from`.
---@param root absolute path of the repository
---@param from revision to exclude, a tag name or a full commit id
---@param to revision to count up to
---@return count number of commits, nil when either side names no commit
function M.count_between(root: string, from: string, to: string): number?
    if is_jj(root) then
        local out, code = os.capture({
            "jj",
            "--no-pager",
            "log",
            "--no-graph",
            "-r",
            ("%s..%s"):format(from, to),
            "-T",
            'commit_id ++ "\\n"',
        }, quiet(root))
        if code ~= 0 then
            return nil
        end
        local count = 0
        for _ in out:gmatch("%x+\n") do
            count += 1
        end
        return count
    end
    local out, code =
        os.capture({ "git", "rev-list", "--count", ("%s..%s"):format(from, to) }, quiet(root))
    return if code == 0 then tonumber(out) else nil
end

return M
