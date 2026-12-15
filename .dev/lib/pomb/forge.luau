--!nonstrict
-- Strict fails on untyped parameters and string? results of fs and env reads: add Luau types to the signatures and narrow the optionals, then switch to --!strict
local dev_command = require("@dev/command")
local devos = require("@dev/os")
local fs = require("@dev/fs")
local forge = require("@dev/forge")

local M = {}

local QUIET = { stderr = "null" }
local TRAILER = "^Change%-Id: I" .. ("%x"):rep(40) .. "$"
local MISSING = "^the remote of record (%S+) is not a remote of this project"

---Find the remote of record of the project at `root`.
---@param root string absolute path of the project root
---@return string? remote name of the remote of record, nil on failure
---@return string? err why there is none
function M.remote(root)
    local found, err = forge.resolve(root)
    if found then
        return found.remote
    end
    local name = err and err:match(MISSING)
    if name then
        return nil, ("remote of record %s is not a remote of this repo"):format(name)
    end
    return nil, dev_command.vcs_sentence(err, root)
end

local function git(root, argv)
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
function M.jj_change_id(repo, commit)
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
    local out, code = devos.capture(argv, { cwd = repo, stderr = "null" })
    if code ~= 0 then
        return nil
    end
    local line = out:gsub("%s+$", "")
    if line:find("\n", 1, true) or not line:match(TRAILER) then
        return nil
    end
    return line
end

---Amend HEAD with a Change-Id trailer, the given one or else one hashed from the commit as Gerrit's commit-msg hook does.
---@param root absolute path of the repository
---@param trailer a complete Change-Id line to append in place of the hashed one
---@return true when the amend succeeded
function M.add_change_id(root, trailer)
    local line = trailer
    local code
    if not line then
        local commit
        commit, code = devos.capture(git(root, { "cat-file", "commit", "HEAD" }), QUIET)
        if code ~= 0 then
            return false
        end
        local hash = git(root, { "hash-object", "-t", "commit", "--stdin" })
        local id
        id, code = devos.capture_input(hash, commit, QUIET)
        if code ~= 0 then
            return false
        end
        line = "Change-Id: I" .. id:gsub("%s+$", "")
    end
    local body
    body, code = devos.capture(git(root, { "log", "-1", "--format=%B", "HEAD" }), QUIET)
    if code ~= 0 then
        return false
    end
    local message = body .. "\n" .. line .. "\n"
    local amend = git(root, { "commit", "-q", "--amend", "-F", "-" })
    local _, amended = devos.capture_input(amend, message, QUIET)
    return amended == 0
end

return M
