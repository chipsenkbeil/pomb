--!strict
local command = require("@dev/command")
local fs = require("@dev/fs")
local os = require("@dev/os")
local wasmstamp = require("@lib/pomb/wasmstamp")

return command({
    summary = "Build the card menu wasm with the pinned nixpkgs and copy its files here.",
    hidden = true,
    long = [[
Builds `.dev/nix/wasm.nix` with the Nix sandbox on, then copies `card_menu.js` and `card_menu_bg.wasm` from the build output into the project root, where the ci wasm job keeps them. The job runs it, and `dev wasm` is the command to run by hand.
]],
    run = function(_: unknown, _: unknown, ctx: command.Ctx): number
        -- Refuse a host with no nix
        if os.which("nix") == nil then
            command.note("The `nix` tool is not on PATH.")
            return 1
        end

        -- Build the derivation and find its output directory
        local out, code = os.capture({
            "nix",
            "build",
            "--impure",
            "--no-link",
            "--print-out-paths",
            "--option",
            "sandbox",
            "true",
            "--option",
            "sandbox-fallback",
            "false",
            "--file",
            ".dev/nix/wasm.nix",
        }, { cwd = ctx.root })
        if code ~= 0 then
            return code
        end
        local store = out:match("[^\n]+")
        if store == nil then
            command.note("The `nix build` command printed no output path.")
            return 1
        end

        -- Copy each output into the project root
        for _, output in ipairs(wasmstamp.OUTPUTS) do
            local name = fs.basename(output)
            local bytes, why = fs.read(`{store}/{name}`)
            if bytes == nil then
                command.note(why or `Cannot read {store}/{name}.`)
                return 1
            end
            local written, reason = fs.write(`{ctx.root}/{name}`, bytes)
            if not written then
                command.note(reason or `Cannot write {name}.`)
                return 1
            end
        end
        return 0
    end,
})
