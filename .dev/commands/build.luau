--!strict
local command = require("@dev/command")
local os = require("@dev/os")
local argv = require("@lib/pomb/argv")

type Args = {
    ---words for cargo build
    args: { string }?,
}

return command({
    summary = "Build the release binary.",
    positional = true,
    pass_unknown = true,
    args = { { name = "args", list = true, rest = true, help = "words for cargo build" } },
    run = function(_: unknown, args: Args, ctx: command.Ctx): number
        local cmd = argv.extend({ "cargo", "build", "--release", "--locked" }, args.args or {})
        return os.run(cmd, { cwd = ctx.root }) or 1
    end,
})
