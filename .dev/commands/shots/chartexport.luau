--!strict
local command = require("@dev/command")
local os = require("@dev/os")
local argv = require("@lib/pomb/argv")

return command({
    summary = "Check the PDF export of a chart report on a candidate server against its state file",
    remote = false,
    positional = true,
    flags = {
        { name = "candidate", kind = "string", help = "State file of the candidate server" },
    },
    run = function(_opts: unknown, _args: unknown, ctx: command.Ctx): number
        return os.run(argv.node(ctx, "chartexport")) or 1
    end,
})
