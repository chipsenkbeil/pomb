--!strict
local dev_command = require("@dev/command")
local lintset = require("@dev/lintset")
local dev_os = require("@dev/os")
local fs = require("@dev/fs")
local runtime = require("@dev/runtime")

type Ctx = {
    ---absolute path of the project root
    root: string,
    ---verbosity from 0 to 4
    verbose: number,
}

return dev_command({
    summary = "Format the Rust workspace and the Lua under .dev and .ci",
    long = [[
Nightly rustfmt formats the Rust workspace, stylua formats the Lua under `.dev` and `.ci`, and each
`//` one-liner then loses its trailing period. Nightly is needed for the unstable rustfmt.toml
options.]],
    group = "Check your work",
    see_also = { "conventions" },
    patch = { job = "fmt", file = "fmt.patch" },
    run = function(_: unknown, _: unknown, ctx: Ctx): number
        -- Start from the project root
        local root = ctx.root

        -- Format the Rust sources with nightly rustfmt
        local code = dev_os.run({ "cargo", "+nightly", "fmt" }, { cwd = root })
        if code ~= 0 then
            return code or 1
        end

        -- Format the dev Lua files with stylua
        local run = lintset.new(ctx)
        local dev_lua = run:dev_lua()
        if #dev_lua > 0 then
            local argv = lintset.with_files({ "stylua", "--config-path", "stylua.toml" }, dev_lua)
            code = dev_os.run(argv, { cwd = root })
            if code ~= 0 then
                return code or 1
            end
        end

        -- Strip the period from each one-line comment
        for _, file in ipairs(run:files({ "*.rs" })) do
            local ok, err = lintset.fix_comment_periods(root, file)
            if not ok then
                dev_command.die(tostring(err))
            end
        end

        -- Run the project's own formatting steps
        local extra = fs.join(root, ".dev/project/fmt.luau")
        if fs.is_file(extra) then
            local run_project: (ctx: Ctx) -> number? = runtime.dofile(extra)
            return run_project(ctx) or 0
        end
        return 0
    end,
})
