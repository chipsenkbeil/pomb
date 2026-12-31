--!strict
local command = require("@dev/command")
local os = require("@dev/os")
local fs = require("@dev/fs")
local forge = require("@dev/forge")

local M = {}

local QUIET: os.RunOpts = { stderr = "null" }
local TRAILER = `^Change%-Id: I{("%x"):rep(40)}$`
local MISSING = "^the remote of record (%S+) is not a remote of this project"

---Find the remote of record of the project at `root`.
---@param root absolute path of the project root
---@return remote name of the remote of record, nil on failure
---@return err why there is none
function M.remote(root: string): (string?, string?)
    local found, err = forge.resolve(root)
    if found then
        return found.remote, nil
    end
    local reason = assert(err)
    local name = reason:match(MISSING)
    if name then
        return nil, ("remote of record %s is not a remote of this repo"):format(name)
    end
    return nil, command.vcs_sentence(reason, root)
end

local function git(root: string, argv: { string }): { string }
    local words = { "git", "-C", root }
    for _, word in ipairs(argv) do
        words[#words + 1] = word
    end
    return words
end

---Ask jj for the Change-Id trailer of `commit`, never rebuilding jj's format.
---@param repo absolute path of the repository
---@param commit commit id jj can resolve
---@return the Change-Id line, nil when jj cannot name one change
function M.jj_change_id(repo: string, commit: string): string?
    if not fs.is_dir(repo .. "/.jj") then
        return nil
    end
    local argv = {
        "jj",
        "--no-pager",
        "--ignore-working-copy",
        "log",
        "--no-graph",
        "-r",
        commit,
        "-T",
        "format_gerrit_change_id_trailer(self)",
    }
    local out, code = os.capture(argv, { cwd = repo, stderr = "null" })
    if code ~= 0 then
        return nil
    end
    local line = out:gsub("%s+$", "")
    if line:find("\n", 1, true) or not line:match(TRAILER) then
        return nil
    end
    return line
end

---Amend HEAD with a Change-Id trailer, the given one or else one hashed from the commit as
---Gerrit's commit-msg hook does.
---@param root absolute path of the repository
---@param trailer a complete Change-Id line to append in place of the hashed one
---@return true when the amend succeeded
function M.add_change_id(root: string, trailer: string?): boolean
    local line = trailer
    if not line then
        local commit, commit_code = os.capture(git(root, { "cat-file", "commit", "HEAD" }), QUIET)
        if commit_code ~= 0 then
            return false
        end
        local hash = git(root, { "hash-object", "-t", "commit", "--stdin" })
        local id, hash_code = os.capture_input(hash, commit, QUIET)
        if hash_code ~= 0 then
            return false
        end
        local digest = id:gsub("%s+$", "")
        line = `Change-Id: I{digest}`
    end
    local body, body_code = os.capture(git(root, { "log", "-1", "--format=%B", "HEAD" }), QUIET)
    if body_code ~= 0 then
        return false
    end
    local message = `{body}\n{line}\n`
    local amend = git(root, { "commit", "-q", "--amend", "-F", "-" })
    local _, amended = os.capture_input(amend, message, QUIET)
    return amended == 0
end

return M
