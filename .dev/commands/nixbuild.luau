--!strict
local command = require("@dev/command")
local os = require("@dev/os")

return command({
    summary = "Build the tree with the pinned nixpkgs and run the derivation's check phase.",
    run = function(_: unknown, _: unknown, ctx: command.Ctx): number
        -- Refuse a host with no nix
        if os.which("nix") == nil then
            command.note("The `nix` tool is not on PATH.")
            return 1
        end

        -- Build the derivation
        return os.run({
            "nix",
            "build",
            "--impure",
            "--no-link",
            "--option",
            "sandbox",
            "true",
            "--option",
            "sandbox-fallback",
            "false",
            "--file",
            ".dev/nix/pomb.nix",
        }, { cwd = ctx.root })
    end,
})
