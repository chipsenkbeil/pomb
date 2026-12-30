--!strict
local command = require("@dev/command")
local os = require("@dev/os")
local argv = require("@lib/pomb/argv")

return command({
    summary = "Screenshot every entry on a baseline build, or diff a candidate build against kept baseline shots",
    remote = false,
    positional = true,
    flags = {
        {
            name = "candidate",
            kind = "string",
            help = "State file of the candidate server, with --baseline-dir and no --baseline",
        },
        {
            name = "baseline",
            kind = "string",
            help = "State file of the baseline server, which makes the baseline shots",
        },
        {
            name = "baseline-dir",
            kind = "string",
            help = "Folder of the baseline shots and baseline.json that a candidate run compares with",
        },
        {
            name = "out",
            kind = "string",
            required = true,
            help = "Folder for the shots, or for the report and diff images",
        },
        { name = "manifest", kind = "string", help = "Manifest file to replay" },
        { name = "only", kind = "string", help = "Entry ids to run, separated by commas" },
        {
            name = "expect",
            kind = "string",
            help = "Exact entry ids that must differ from the baseline, separated by commas",
        },
        {
            name = "max-diff",
            kind = "number",
            help = "Pixels that may differ before an entry fails",
        },
        { name = "fuzz", kind = "string", help = "Per-channel tolerance, such as 1%" },
    },
    run = function(_opts: unknown, _args: unknown, ctx: command.Ctx): number
        return os.run(argv.node(ctx, "regress")) or 1
    end,
})
