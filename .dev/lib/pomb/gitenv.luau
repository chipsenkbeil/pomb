--!strict
local os = require("@dev/os")

local M = {}

local env: { [string]: number | string } = {
    GIT_CONFIG_GLOBAL = "/dev/null",
    GIT_CONFIG_NOSYSTEM = "1",
    GIT_AUTHOR_NAME = "Test",
    GIT_AUTHOR_EMAIL = "test@example.com",
    GIT_COMMITTER_NAME = "Test",
    GIT_COMMITTER_EMAIL = "test@example.com",
}

M.env = env

---Run git in `dir` and return its output with trailing whitespace trimmed.
---@param dir absolute path of the repository
---@param ... git arguments
---@return output of git with trailing whitespace trimmed
function M.git(dir: string, ...: string): string
    local out, code = os.capture({ "git", "-C", dir, ... })
    assert(code == 0, table.concat({ ... }, " "))
    return (out:gsub("%s+$", ""))
end

return M
