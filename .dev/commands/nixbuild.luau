--!nonstrict
-- Strict fails on untyped parameters and string? results of fs and env reads: add Luau types to the signatures and narrow the optionals, then switch to --!strict
local dev_command = require("@dev/command")
local devos = require("@dev/os")

return dev_command({
    summary = "Build the tree with the pinned nixpkgs and run the derivation's check phase.",
    run = function(_: unknown, _: unknown, ctx: { root: string }): number
        -- Refuse a host with no nix
        if devos.which("nix") == nil then
            dev_command.note("The `nix` tool is not on PATH.")
            return 1
        end

        -- Build the derivation
        return devos.run({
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
