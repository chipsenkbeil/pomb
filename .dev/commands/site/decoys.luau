--!strict
local command = require("@dev/command")
local site = require("@lib/pomb/site")

return command({
    summary = "Remove the files a verifier planted in the nightly backups directory.",
    hidden = true,
    runs_local = true,
    remote = false,
    positional = true,
    run = function(_opts: unknown, _args: unknown, ctx: command.Ctx): number
        return site.ssh_script(site.read_script(ctx, "decoys"), { "bash", "-s" })
    end,
})
