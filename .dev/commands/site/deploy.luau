--!strict
local command = require("@dev/command")
local site = require("@lib/pomb/site")

return command({
    summary = "Run the box's pull agent now.",
    runs_local = true,
    remote = false,
    positional = true,
    args = {
        { name = "channel", required = true, help = "stable or nightly" },
        { name = "tag", help = "the release tag to pull" },
    },
    run = function(_opts: unknown, args: command.Args, ctx: command.Ctx): number
        local channel = args.channel
        if type(channel) ~= "string" or not site.is_channel(channel) then
            return command.usage_error(ctx, "The channel must be stable or nightly.")
        end

        local words = { "/usr/local/sbin/pomb-update", channel }
        local tag = args.tag or ""
        if type(tag) == "string" and tag ~= "" then
            words[#words + 1] = tag
        end
        return site.ssh(words)
    end,
})
