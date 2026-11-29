--!nonstrict
-- Strict fails on untyped parameters and string? results of fs and env reads: add Luau types to the signatures and narrow the optionals, then switch to --!strict
---Run one release gate with its own drain retry.
---Usage: dev -l release_gate.luau <worktree> <gate> <logs>. Writes <logs>/<gate>.log, <logs>/<gate>.err and <logs>/<gate>.ran. Exits 0 when the gate passed, 1 when it failed, 3 when a drain outlasted the bound, and then .ran holds the bound in seconds.
local dev_command = require("@dev/command")
local dev_os = require("@dev/os")
local drain = require("@lib/pomb/drain")
local fs = require("@dev/fs")
local project = require("@dev/project")

local words = { ... }

local wt, gate, logs = words[1], words[2], words[3]
if not (wt and gate and logs) or wt == "" or gate == "" or logs == "" then
    dev_command.note("usage: release_gate.luau <worktree> <gate> <logs>")
    return 2
end

local root = project.root()
local log = logs .. "/" .. gate .. ".log"
local ran, code = drain.run({
    gate = gate,
    log = log,
    say = function(text)
        dev_os.stdout:write(text)
        dev_os.stdout:flush()
    end,
    run = function()
        return dev_os.capture({ "dev", "-l", root .. "/.dev/helpers/gate.luau", wt, gate, log }, {
            cwd = wt,
            env = { CARGO_TARGET_DIR = wt .. "/target" },
            stderr = logs .. "/" .. gate .. ".err",
        })
    end,
})
if not ran then
    assert(fs.write(logs .. "/" .. gate .. ".ran", tostring(code)))
    return 3
end
assert(fs.write(logs .. "/" .. gate .. ".ran", ran))
if code ~= 0 then
    return 1
end
return 0
