--!strict
local command = require("@dev/command")
local site = require("@lib/pomb/site")

return command({
    summary = "Show service states, current releases, last update results and disk use.",
    runs_local = true,
    remote = false,
    positional = true,
    run = function(_opts: unknown, _args: unknown, ctx: command.Ctx): number
        return site.ssh_script(site.read_script(ctx, "status"), { "bash", "-s" })
    end,
})
