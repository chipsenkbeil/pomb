--!strict
local M = {}

M.PATTERN = [[\b(GM|KF)-[0-9]+\b]]

---Build the `rg` command line that lists the GM and KF tracker ids under `paths`.
---@param paths files or directories to search
function M.argv(paths: { string }): { string }
    local argv = { "rg", "-n", "-P", M.PATTERN }
    for _, path in ipairs(paths) do
        argv[#argv + 1] = path
    end
    return argv
end

return M
