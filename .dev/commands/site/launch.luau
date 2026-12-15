--!strict
local command = require("@dev/command")
local site = require("@lib/pomb/site")

return command({
    summary = "Enable and start a channel's service and update timer.",
    runs_local = true,
    remote = false,
    positional = true,
    args = {
        { name = "channel", required = true, help = "stable or nightly" },
    },
    run = function(_opts: unknown, args: command.Args, ctx: command.Ctx): number
        local channel = args.channel
        if type(channel) ~= "string" or not site.is_channel(channel) then
            return command.usage_error(ctx, "The channel must be stable or nightly.")
        end

        local service = `pomb-{channel}.service`
        local timer = `pomb-update@{channel}.timer`
        local code = site.ssh({ "systemctl", "enable", "--now", service, timer })
        if code ~= 0 then
            return code
        end
        return site.ssh({ "systemctl", "is-active", service, timer })
    end,
})
