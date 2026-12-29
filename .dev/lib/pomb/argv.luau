--!strict
local command = require("@dev/command")

local M = {}

---Append each of `words` to `argv` in place.
---@param argv command line to extend
---@param words words to append
---@return argv the same list, extended
function M.extend(argv: { string }, words: { string }): { string }
    for _, word in ipairs(words) do
        argv[#argv + 1] = word
    end
    return argv
end

---Build the `node` command line for the screenshot script `name`.
---@param ctx the command's context
---@param name script name under `.dev/parity`, without the extension
function M.node(ctx: command.Ctx, name: string): { string }
    return M.extend({ "node", `{ctx.root}/.dev/parity/{name}.mjs` }, ctx.argv)
end

return M
