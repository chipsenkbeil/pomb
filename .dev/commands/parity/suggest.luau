--!strict
local command = require("@dev/command")
local os = require("@dev/os")
local argv = require("@lib/pomb/argv")

return command({
    summary = "Print the Pomb element that overlaps each golden element of a manifest entry",
    remote = false,
    positional = true,
    flags = {
        {
            name = "state",
            kind = "string",
            required = true,
            help = "State file of the running server",
        },
        { name = "entry", kind = "string", required = true, help = "Id of the manifest entry" },
        { name = "manifest", kind = "string", help = "Manifest file to read" },
    },
    run = function(_opts: unknown, _args: unknown, ctx: command.Ctx): number
        return os.run(argv.node(ctx, "suggest")) or 1
    end,
})
