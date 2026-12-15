--!strict
local command = require("@dev/command")
local os = require("@dev/os")
local argv = require("@lib/pomb/argv")

return command({
    summary = "Check that the candidate pages do not scroll sideways at a phone width",
    remote = false,
    positional = true,
    args = {
        { name = "state_file", required = true, help = "State file of the candidate server" },
        { name = "width", required = true, help = "Viewport width in pixels" },
    },
    run = function(_opts: unknown, _args: unknown, ctx: command.Ctx): number
        return os.run(argv.node(ctx, "overflow")) or 1
    end,
})
