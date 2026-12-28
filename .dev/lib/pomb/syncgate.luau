--!strict
local os = require("@dev/os")
local fs = require("@dev/fs")

local M = {}

---Words in the dev sync output that report drift, as dotfiles' dev sync prints them
local DRIFT_WORDS = { "behind", "ahead", "differs:", "missing:" }

export type Run = (argv: { string }) -> (string, number)

---Run a command in the project root with its error output merged into its output.
---@param root absolute path of the project root
---@return a function that runs a command and returns its output and exit code
function M.runner(root: string): Run
    return function(argv: { string })
        return os.capture(argv, { cwd = root, stderr = "stdout" })
    end
end

---Fail when `dev sync --check --strict` reports drift, and name the sync-rev the project holds.
---@param run runs a command and returns its output and exit code
---@param root absolute path of the project root
---@return nil when the project is in sync or sync could not run, else one line of refusal
function M.check(run: Run, root: string): string?
    -- Pass when sync reports no problem
    local output, code = run({ "dev", "sync", "--check", "--strict" })
    if code == 0 then
        return nil
    end

    -- Look for a drift line in the output
    local drift = false
    for _, word in ipairs(DRIFT_WORDS) do
        drift = drift or output:find(word, 1, true) ~= nil
    end
    if not drift then
        return nil
    end

    -- Name the sync-rev the project holds
    local rev = (fs.read(fs.join(root, ".dev/sync-rev")) or "unknown"):gsub("%s+$", "")
    return `The dev commands are out of sync with the lint templates (sync-rev {rev}). Run \`dev sync\`.`
end

return M
