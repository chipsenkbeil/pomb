--!strict
local os = require("@dev/os")
local json = require("@dev/json")

local M = {}

local DRAINING_EXIT = 12
local INTERVAL_SECS = 60
local BOUND_SECS = 3600

local function positive_env(name: string, default: number): number
    local value = tonumber(os.getenv(name))
    if value and value > 0 then
        return value
    end
    return default
end

export type RunOpts = {
    ---gate name for the wait message
    gate: string,
    ---runs the gate and returns its output and exit code, 12 when ci refused it for a drain
    run: () -> (string?, number?),
    ---prints a progress line
    say: (text: string) -> (),
}

---Run a gate, and run it again after each wait while it fails with a drain.
---POMB_DRAIN_INTERVAL sets the seconds between runs.
---POMB_DRAIN_BOUND sets the seconds a drain may last.
---@param opts the gate and the run and say callbacks
---@return ran output of the last run, nil when the drain outlasted the bound
---@return code exit code of the last run, or the bound in seconds when ran is nil
function M.run(opts: RunOpts): (string?, number?)
    local interval = positive_env("POMB_DRAIN_INTERVAL", INTERVAL_SECS)
    local bound = positive_env("POMB_DRAIN_BOUND", BOUND_SECS)
    local ran, code = opts.run()
    local waited = 0
    while code == DRAINING_EXIT do
        if waited >= bound then
            return nil, bound
        end
        opts.say(
            ("The dev --remote %s run waits %s seconds because the ci hub is draining.\n"):format(
                opts.gate,
                tostring(interval)
            )
        )
        os.run({ "sleep", tostring(interval) })
        waited += interval
        ran, code = opts.run()
    end
    return ran, code
end

export type HoldOpts = {
    ---runs ci host ls --json and returns its output and exit code
    run: () -> (string?, number?),
    ---prints a progress line
    say: (text: string) -> (),
    ---prints a warning
    warn: (text: string) -> (),
}

local function hub_closed(opts: HoldOpts): boolean
    local out, code = opts.run()
    local doc = code == 0 and out and json.decode(out) or nil
    local state = type(doc) == "table" and doc.hub or nil
    if type(state) ~= "table" then
        opts.warn("The ci hub state could not be read, so the push is not held.\n")
        return false
    end
    return state.draining == true
end

---Hold a push while the ci hub is closed, checking again after each wait.
---POMB_DRAIN_INTERVAL sets the seconds between checks.
---POMB_DRAIN_BOUND sets the seconds a close may last.
---@param opts the run, say and warn callbacks
---@return ok nil when the close outlasted the bound
---@return bound the bound in seconds when ok is nil
function M.hold(opts: HoldOpts): (boolean?, number?)
    local interval = positive_env("POMB_DRAIN_INTERVAL", INTERVAL_SECS)
    local bound = positive_env("POMB_DRAIN_BOUND", BOUND_SECS)
    local waited = 0
    local said = false
    while hub_closed(opts) do
        if waited >= bound then
            return nil, bound
        end
        if not said then
            opts.say(
                (
                    "The push is held for the close: the ci hub is closed, "
                    .. "so it checks again every %s seconds.\n"
                ):format(tostring(interval))
            )
            said = true
        end
        os.run({ "sleep", tostring(interval) })
        waited += interval
    end
    return true, nil
end

return M
