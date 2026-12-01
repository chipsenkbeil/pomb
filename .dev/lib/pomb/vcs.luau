--!nonstrict
-- Strict fails on untyped parameters and string? results of fs and env reads: add Luau types to the signatures and narrow the optionals, then switch to --!strict
local devos = require("@dev/os")
local fs = require("@dev/fs")

local M = {}

local function quiet(dir)
    return { cwd = dir, stderr = "null" }
end

---File-listing commands by checkout kind
local STAGE = {
    git = "git ls-files -z --cached --others --exclude-standard",
    jj = "jj --no-pager file list | tr '\\n' '\\0'",
}

local function is_jj(dir)
    return fs.is_dir(dir .. "/.jj")
end

local function jj_revset(rev)
    local remote, name = rev:match("^([^/@]+)/([^@]+)$")
    if remote then
        return name .. "@" .. remote
    end
    return rev
end

local function jj_commit(dir, revset)
    local out, code = devos.capture(
        { "jj", "--no-pager", "log", "--no-graph", "-r", revset, "-T", 'commit_id ++ "\\n"' },
        quiet(dir)
    )
    return code == 0 and out:match("^%x+") or nil
end

---Copy the tracked and new unignored files of the working copy at `root` into `tree`.
---
---Leave a git checkout of the head commit with a clean status in `tree`.
---@param root string absolute path of the repository, a jj one when `.jj` exists there
---@param tree string existing directory that receives the files
---@return integer code exit status of the copy
function M.stage(root, tree)
    local lister = is_jj(root) and STAGE.jj or STAGE.git
    local copied = devos.run({
        "bash",
        "-o",
        "pipefail",
        "-c",
        lister
            .. ' | while IFS= read -r -d "" path; do '
            .. 'if [ -e "$path" ] || [ -L "$path" ]; then printf "%s\\0" "$path"; fi; done '
            .. '| tar -cf - --null -T - | tar -xf - -C "$1"',
        "bash",
        tree,
    }, { cwd = root }) or 1
    if copied ~= 0 then
        return copied
    end
    local sha = M.head(root)
    local store: string?
    if is_jj(root) then
        store = devos.capture({ "jj", "--no-pager", "git", "root" }, quiet(root))
    else
        store = devos.capture(
            { "git", "rev-parse", "--path-format=absolute", "--git-common-dir" },
            quiet(root)
        )
    end
    store = store and store:gsub("%s+$", "")
    if not sha or not store or store == "" then
        return 1
    end
    return devos.run({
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

---Write the files of commit `rev` under `tree/prefix`.
---@param root string absolute path of the repository, a jj one when `.jj` exists there
---@param rev string full commit id
---@param tree string existing directory that receives the files
---@param prefix string path under `tree`, ending in `/`
---@return integer code exit status of the export
function M.export(root, rev, tree, prefix)
    local script, dest
    if is_jj(root) then
        dest = tree .. "/" .. prefix
        script = 'jj --no-pager file list -r "$1" | while IFS= read -r path; do '
            .. 'mkdir -p "$2/$(dirname "$path")" '
            .. '&& jj --no-pager file show -r "$1" "$path" >"$2/$path" || exit 1; done'
    else
        dest = tree
        script = 'git archive --prefix="$3" "$1" | tar -xf - -C "$2"'
    end
    return devos.run(
        { "bash", "-o", "pipefail", "-c", script, "bash", rev, dest, prefix },
        { cwd = root }
    ) or 1
end

---Name the commit the checkout at `dir` sits on.
---
---That is the git HEAD, or the parent of the working-copy commit in jj.
---@param dir string absolute path of the repository or worktree
---@return string? sha full commit id, nil when it cannot be read
function M.head(dir)
    if is_jj(dir) then
        return jj_commit(dir, "@-")
    end
    local out, code = devos.capture({ "git", "-C", dir, "rev-parse", "HEAD" }, quiet())
    return code == 0 and out:match("^%x+") or nil
end

---Find the newest common ancestor of the current commit and `remote_main`.
---@param root string absolute path of the repository
---@param remote_main string remote branch as `remote/main`
---@return string? sha full commit id, nil when there is none
function M.merge_base(root, remote_main)
    if is_jj(root) then
        return jj_commit(root, ("heads(::@- & ::%s)"):format(jj_revset(remote_main)))
    end
    local out, code = devos.capture({ "git", "merge-base", "HEAD", remote_main }, quiet(root))
    return code == 0 and out:match("^%x+") or nil
end

---Tell whether commit `rev` is `remote_main` or one of its ancestors.
---@param root string absolute path of the repository
---@param rev string full commit id
---@param remote_main string remote branch as `remote/main`
---@return boolean ancestor false when it is not, or when either side names no commit
function M.is_ancestor(root, rev, remote_main)
    if is_jj(root) then
        return jj_commit(root, ("%s & ::%s"):format(rev, jj_revset(remote_main))) ~= nil
    end
    return devos.run({ "git", "merge-base", "--is-ancestor", rev, remote_main }, quiet(root)) == 0
end

---Update the remote-tracking branches of `remote`.
---@param root string absolute path of the repository, a jj one when `.jj` exists there
---@param remote string remote name
---@return integer code exit status of the fetch
function M.fetch(root, remote)
    local argv = is_jj(root) and { "jj", "--no-pager", "git", "fetch", "--remote", remote }
        or { "git", "fetch", "-q", remote }
    return devos.run(argv, { cwd = root }) or 1
end

---Resolve `rev` to a full commit id.
---@param root string absolute path of the repository
---@param rev string revision, where `remote/branch` means `branch@remote` in jj
---@return string? sha full commit id, nil when `rev` names no commit
function M.resolve(root, rev)
    if is_jj(root) then
        return jj_commit(root, jj_revset(rev))
    end
    local out, code = devos.capture(
        { "git", "rev-parse", "--verify", "--quiet", rev .. "^{commit}" },
        quiet(root)
    )
    return code == 0 and out:match("^%x+") or nil
end

---Read the file at `path` in commit `rev`.
---@param root string absolute path of the repository, a jj one when `.jj` exists there
---@param rev string full commit id
---@param path string path of the file from the repository root
---@return string? content file content, nil when the commit or the file is missing
function M.show(root, rev, path)
    local argv = is_jj(root) and { "jj", "--no-pager", "file", "show", "-r", rev, path }
        or { "git", "show", rev .. ":" .. path }
    local out, code = devos.capture(argv, quiet(root))
    return code == 0 and out or nil
end

---Find the main checkout of the repository that holds `dir`, even from a linked worktree or workspace.
---@param dir string absolute path inside the repository, a jj one when `.jj` exists there
---@return string? root absolute path of the main checkout, nil when `dir` is in no repository
function M.repo_root(dir)
    local argv = is_jj(dir) and { "jj", "--no-pager", "git", "root" }
        or { "git", "rev-parse", "--path-format=absolute", "--git-common-dir" }
    local out, code = devos.capture(argv, quiet(dir))
    local path = out:gsub("%s+$", "")
    if code ~= 0 or path == "" then
        return nil
    end
    path = path:gsub("/%.jj/repo/store/git$", "")
    path = path:gsub("/%.git$", "")
    return path
end

---Find the nearest tag matching `glob` in the history of `rev`.
---@param root string absolute path of the repository
---@param rev string full commit id
---@param glob string tag name glob such as `v*`
---@return string? tag tag name, nil when no matching tag is in the history
function M.last_tag(root, rev, glob)
    if is_jj(root) then
        local out, code = devos.capture({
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
        local pattern = "^" .. glob:gsub("%p", "%%%0"):gsub("%%%*", ".*") .. "$"
        for name in out:gmatch("[^\n]+") do
            if name:find(pattern) then
                return name
            end
        end
        return nil
    end
    local out, code = devos.capture(
        { "git", "describe", "--tags", "--match", glob, "--abbrev=0", rev },
        quiet(root)
    )
    return code == 0 and out:match("^[^\n]+") or nil
end

---Find a workspace that `dev ws ls` lists for the repository at `root`.
---@param root absolute path of the repository
---@param matches tells whether a workspace name and path are the one wanted
---@return name the workspace folder's name, nil when none matches
---@return path absolute path of the workspace
local function listed_workspace(
    root: string,
    matches: (string, string) -> boolean
): (string?, string?)
    local out, code = devos.capture({ "dev", "ws", "ls" }, quiet(root))
    if code ~= 0 then
        return nil, nil
    end
    for line in out:gmatch("[^\n]+") do
        local name, path = line:match("^([^\t]+)\t(.+)$")
        if name and matches(name, path) then
            return name, path
        end
    end
    return nil, nil
end

---Find the `dev ws` workspace named for a card.
---@param root absolute path of the repository
---@param card the card id, in full or as a prefix
---@return name the workspace folder's name, nil when the card has none
---@return path absolute path of the workspace
function M.card_workspace(root: string, card: string): (string?, string?)
    return listed_workspace(root, function(name)
        return name:sub(1, #card) == card or card:sub(1, #name) == name
    end)
end

---Find the `dev ws` workspace that a name or a path points at.
---@param root absolute path of the repository
---@param word a workspace folder's name or its path
---@return name the workspace folder's name, nil when none matches
---@return path absolute path of the workspace
function M.named_workspace(root: string, word: string): (string?, string?)
    word = word:gsub("/+$", "")
    return listed_workspace(root, function(name, path)
        return name == word or path == word
    end)
end

---Remove a `dev ws` workspace with `dev ws rm`, which keeps a folder holding unsaved changes.
---@param root absolute path of the repository
---@param name the workspace folder's name
---@return removed false when dev ws rm refused
---@return why the first line dev ws rm printed, without its final period
function M.remove_workspace(root: string, name: string): (boolean, string?)
    local out, code = devos.capture({ "dev", "ws", "rm", name }, { cwd = root, stderr = "stdout" })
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
    local listing, code = devos.capture(
        { "jj", "--no-pager", "bookmark", "list", "-T", 'name ++ "\\n"' },
        quiet(root)
    )
    if code ~= 0 then
        return ("Could not list jj bookmarks, so the bookmark %s is left in jj."):format(name)
    end
    for found in listing:gmatch("[^\n]+") do
        if found == name then
            local delete = { "jj", "--no-pager", "bookmark", "delete", name }
            if devos.run(delete, { cwd = root }) ~= 0 then
                return ("Could not delete jj bookmark %s."):format(name)
            end
            return nil
        end
    end
    return nil
end

---Count the commits reachable from `to` and not from `from`.
---@param root string absolute path of the repository
---@param from string revision to exclude, a tag name or a full commit id
---@param to string revision to count up to
---@return integer? count number of commits, nil when either side names no commit
function M.count_between(root, from, to)
    if is_jj(root) then
        local out, code = devos.capture({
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
            count = count + 1
        end
        return count
    end
    local out, code =
        devos.capture({ "git", "rev-list", "--count", ("%s..%s"):format(from, to) }, quiet(root))
    return code == 0 and tonumber(out) or nil
end

return M
