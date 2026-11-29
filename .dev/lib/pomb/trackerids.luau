--!nonstrict
-- Strict fails on untyped parameters and string? results of fs and env reads: add Luau types to the signatures and narrow the optionals, then switch to --!strict
---@class pomb.trackerids
local M = {}

M.PATTERN = [[\b(GM|KF)-[0-9]+\b]]

---Build the `rg` command line that lists the GM and KF tracker ids under `paths`.
---@param paths string[] files or directories to search
---@return string[] argv
function M.argv(paths)
    local argv = { "rg", "-n", "-P", M.PATTERN }
    for _, path in ipairs(paths) do
        argv[#argv + 1] = path
    end
    return argv
end

return M
