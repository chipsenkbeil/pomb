--!strict
local command = require("@dev/command")
local fs = require("@dev/fs")
local lintset = require("@dev/lintset")
local os = require("@dev/os")

return command({
    summary = "Format the Rust workspace and the Lua under .dev and .ci",
    long = [[
Nightly rustfmt formats the Rust workspace, stylua formats the Lua under `.dev` and `.ci`, and each
`//` one-liner then loses its trailing period. Nightly is needed for the unstable rustfmt.toml
options, and `.dev/rust-nightly` names the one dated nightly that formats and checks. The command
runs on this machine, never on ci.]],
    group = "Check your work",
    see_also = { "conventions" },
    remote = false,
    run = function(_: unknown, _: unknown, ctx: lintset.FmtCtx): number
        -- Start from the project root
        local root = ctx.root

        -- Read the pinned nightly from the synced file
        local pin = (fs.read(fs.join(root, ".dev/rust-nightly")) or ""):match("^%s*(%S+)")
        if not pin then
            command.die(
                "The `.dev/rust-nightly` file is missing or empty. Run `dev sync` to write it."
            )
        end

        -- Format the Rust sources with the pinned nightly rustfmt
        local code = os.run({ "cargo", `+{pin}`, "fmt" }, { cwd = root })
        if code ~= 0 then
            return code or 1
        end

        -- Format the dev Lua files with stylua
        local run = lintset.new(ctx)
        local dev_lua = run:dev_lua()
        if #dev_lua > 0 then
            local argv = lintset.with_files({ "stylua", "--config-path", "stylua.toml" }, dev_lua)
            code = os.run(argv, { cwd = root })
            if code ~= 0 then
                return code or 1
            end
        end

        -- Strip the period from each one-line comment
        for _, file in ipairs(run:files({ "*.rs" })) do
            local ok, err = lintset.fix_comment_periods(root, file)
            if not ok then
                command.die(tostring(err))
            end
        end

        -- Run the project's own formatting steps
        local run_project: lintset.FmtProject? = lintset.project_module(root, "fmt")
        if run_project then
            return run_project(ctx) or 0
        end
        return 0
    end,
})
