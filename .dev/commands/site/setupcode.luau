--!strict
local command = require("@dev/command")
local site = require("@lib/pomb/site")

return command({
    summary = "Print the setup code each channel logged at its first start.",
    runs_local = true,
    remote = false,
    positional = true,
    run = function(_opts: unknown, _args: unknown, ctx: command.Ctx): number
        return site.ssh_script(site.read_script(ctx, "setupcode"), { "bash", "-s" })
    end,
})
