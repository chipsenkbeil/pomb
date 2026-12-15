--!strict
local command = require("@dev/command")
local site = require("@lib/pomb/site")

return command({
    summary = "Make the next update real.",
    runs_local = true,
    remote = false,
    positional = true,
    flags = {
        { name = "bad", kind = "boolean", help = "stage a release that fails to start" },
    },
    args = {
        { name = "channel", required = true, help = "only nightly" },
    },
    run = function(opts: command.Opts, args: command.Args, ctx: command.Ctx): number
        if args.channel ~= site.CHANNEL.NIGHTLY then
            return command.usage_error(ctx, "Only the nightly channel can be restaged.")
        end

        local script = site.read_script(ctx, "restage")
        local bad = if opts.bad then "1" else ""
        return site.ssh_script(script, { `BAD={bad}`, "bash", "-s" })
    end,
})
