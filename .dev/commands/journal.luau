--!strict
local command = require("@dev/command")
local os = require("@dev/os")

type Opts = {
    ---the first UTC time
    since: string?,
    ---the last UTC time
    ["until"]: string?,
    ---pomb or caddy, pomb when nil
    unit: string?,
}

local HOST = "green-box"
local UNITS = { pomb = true, caddy = true }
local SECONDS_PER_MINUTE = 60
local MINUTES_PER_HOUR = 60
local HOURS_PER_DAY = 24
local MONTHS_PER_YEAR = 12
local MAX_DAY = 31

local function number_of(digits: string?): number
    return tonumber(digits or "") or 0
end

local function utc_time(text: string): string?
    local stamp = text:match("^(%d%d%d%d%-%d%d%-%d%d %d%d:%d%d:%d%d)$")
        or text:match("^(%d%d%d%d%-%d%d%-%d%d %d%d:%d%d:%d%d) UTC$")
        or text:match("^(%d%d%d%d%-%d%d%-%d%d %d%d:%d%d:%d%d)Z$")
    if stamp == nil then
        return nil
    end
    local month, day, hour, minute, second = stamp:match("^%d+%-(%d+)%-(%d+) (%d+):(%d+):(%d+)$")
    local ok = number_of(month) >= 1
        and number_of(month) <= MONTHS_PER_YEAR
        and number_of(day) >= 1
        and number_of(day) <= MAX_DAY
        and number_of(hour) < HOURS_PER_DAY
        and number_of(minute) < MINUTES_PER_HOUR
        and number_of(second) < SECONDS_PER_MINUTE
    return ok and stamp or nil
end

return command({
    summary = "Print the green-box journal for pomb or caddy between two UTC times.",
    remote = false,
    flags = {
        {
            name = "since",
            kind = "string",
            help = "the first UTC time, as 2026-11-11 16:30:00",
        },
        {
            name = "until",
            kind = "string",
            help = "the last UTC time, as 2026-11-11 17:30:00",
        },
        {
            name = "unit",
            kind = "string",
            help = "pomb (the default) or caddy, the proxy",
        },
    },
    long = [[
Read-only: runs one ssh to green-box with journalctl for the unit between the two times, and prints the lines. Both times are UTC, written as YYYY-MM-DD HH:MM:SS, and --since must come before --until. A missing, unordered or non-UTC time exits 2 with a message.
]],
    run = function(opts: Opts, _: unknown, ctx: command.Ctx): number
        -- Check the unit and both times
        local unit = opts.unit or "pomb"
        if not UNITS[unit] then
            command.usage_error(ctx, "The --unit option takes pomb or caddy.")
        end
        local first, last = opts.since, opts["until"]
        if first == nil or last == nil then
            return command.usage_error(ctx, "Both --since and --until are needed.")
        end
        local since = utc_time(first)
        local stop = utc_time(last)
        if since == nil or stop == nil then
            return command.usage_error(ctx, "Each time must be UTC, as YYYY-MM-DD HH:MM:SS.")
        end
        if since >= stop then
            command.usage_error(ctx, "The --since time must be before the --until time.")
        end

        -- Read the journal over one ssh
        local remote_command = table.concat({
            "journalctl",
            "-u",
            unit,
            "--utc",
            "--no-pager",
            "--since",
            os.quote(`{since} UTC`),
            "--until",
            os.quote(`{stop} UTC`),
        }, " ")
        return os.run({ "ssh", HOST, remote_command })
    end,
})
