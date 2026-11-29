--!nonstrict
-- Strict fails on untyped parameters and string? results of fs and env reads: add Luau types to the signatures and narrow the optionals, then switch to --!strict
local devos = require("@dev/os")
local fs = require("@dev/fs")
local json = require("@dev/json")

local M = {}

local DRAIN_TEXT = "is draining since"
local INTERVAL_SECS = 60
local BOUND_SECS = 3600

local function positive_env(name, default)
    local value = tonumber(devos.getenv(name))
    if value and value > 0 then
        return value
    end
    return default
end

local function drained(log)
    return (fs.read(log) or ""):find(DRAIN_TEXT, 1, true) ~= nil
end

export type Opts = {
    ---gate name for the wait message
    gate: string,
    ---path of the gate log
    log: string,
    ---runs the gate and returns its output and exit code
    run: () -> (string?, number?),
    ---prints a progress line
    say: (text: string) -> (),
}

---Run a gate, and run it again after each wait while it fails with a drain.
---POMB_DRAIN_INTERVAL sets the seconds between runs.
---POMB_DRAIN_BOUND sets the seconds a drain may last.
---@param opts the gate, its log and the run and say callbacks
---@return ran output of the last run, nil when the drain outlasted the bound
---@return code exit code of the last run, or the bound in seconds when ran is nil
function M.run(opts: Opts)
    local interval = positive_env("POMB_DRAIN_INTERVAL", INTERVAL_SECS)
    local bound = positive_env("POMB_DRAIN_BOUND", BOUND_SECS)
    local ran, code = opts.run()
    local waited = 0
    while code ~= 0 and drained(opts.log) do
        if waited >= bound then
            return nil, bound
        end
        opts.say(
            ("The dev %s --remote run waits %s seconds because the ci hub is draining.\n"):format(
                opts.gate,
                interval
            )
        )
        devos.run({ "sleep", tostring(interval) })
        waited = waited + interval
        ran, code = opts.run()
    end
    return ran, code
end

export type HoldOpts = {
    ---runs ci fleet drain --json and returns its output and exit code
    run: () -> (string?, number?),
    ---prints a progress line
    say: (text: string) -> (),
    ---prints a warning
    warn: (text: string) -> (),
}

local function hub_draining(opts: HoldOpts)
    local out, code = opts.run()
    local doc = code == 0 and out and json.decode(out) or nil
    if type(doc) ~= "table" or type(doc.hub) ~= "table" then
        opts.warn("The ci hub drain answer could not be read, so the push is not held.\n")
        return false
    end
    return doc.hub.draining == true
end

---Hold a push while the ci hub drains, checking again after each wait.
---POMB_DRAIN_INTERVAL sets the seconds between checks.
---POMB_DRAIN_BOUND sets the seconds a drain may last.
---@param opts the run, say and warn callbacks
---@return ok nil when the drain outlasted the bound
---@return bound the bound in seconds when ok is nil
function M.hold(opts: HoldOpts)
    local interval = positive_env("POMB_DRAIN_INTERVAL", INTERVAL_SECS)
    local bound = positive_env("POMB_DRAIN_BOUND", BOUND_SECS)
    local waited = 0
    local said = false
    while hub_draining(opts) do
        if waited >= bound then
            return nil, bound
        end
        if not said then
            opts.say(
                ("The push is held for the drain: the ci hub is draining, so it checks again every %s seconds.\n"):format(
                    interval
                )
            )
            said = true
        end
        devos.run({ "sleep", tostring(interval) })
        waited = waited + interval
    end
    return true
end

return M
