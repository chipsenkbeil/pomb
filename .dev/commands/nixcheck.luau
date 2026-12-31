--!strict
local command = require("@dev/command")
local os = require("@dev/os")
local vcs = require("@lib/pomb/vcs")

type Args = {
    ---words for cargo nextest
    args: { string }?,
}

local function trimmed(out: string): string
    return (out:gsub("\n$", ""))
end

local function within(path: string, dir: string): boolean
    return path == dir or path:sub(1, #dir + 1) == dir .. "/"
end

return command({
    summary = "Emulate the Nix build in user, mount and network namespaces, Linux only",
    long = [[
The archive is built with POMB_BUILD_SHA set. The real, sandboxed build is dev nixbuild.
]],
    positional = true,
    pass_unknown = true,
    args = { { name = "args", list = true, rest = true, help = "words for cargo nextest" } },
    run = function(_: unknown, args: Args, ctx: command.Ctx): number
        -- Pick the archive path
        local configured = os.getenv("CARGO_TARGET_DIR")
        local target = if configured == nil or configured == ""
            then `{ctx.root}/target`
            else configured
        local archive = `{target}/nixcheck.tar.zst`

        -- Refuse an archive the sandbox hides, one under /var/tmp outside the checkout
        local out, code = os.capture({ "realpath", "-m", "--", archive }, { cwd = ctx.root })
        if code ~= 0 then
            command.note(`Cannot resolve {archive}.`)
            return 1
        end
        local resolved = trimmed(out)
        if within(resolved, "/var/tmp") then
            local checkout, root_code = os.capture({ "realpath", "-m", "--", ctx.root })
            if root_code ~= 0 then
                command.note(`Cannot resolve {ctx.root}.`)
                return 1
            end
            if not within(resolved, trimmed(checkout)) then
                command.note(
                    `The archive {archive} is under /var/tmp outside the checkout, `
                        .. "and the sandbox covers /var/tmp with a private mount that holds only "
                        .. "the checkout. Point CARGO_TARGET_DIR inside the checkout or outside "
                        .. "/var/tmp."
                )
                return 1
            end
        end

        -- Check that user namespaces work here
        if os.run({ "unshare", "--user", "--map-root-user", "--mount", "--net", "true" }) ~= 0 then
            command.note("Unprivileged user, mount and network namespaces are not available here.")
            return 1
        end

        -- Name the commit under test, or a placeholder where the tree has no history
        local sha = vcs.head(ctx.root) or string.rep("0", 40)

        -- Build the nextest archive
        local status = os.run(
            { "cargo", "nextest", "archive", "--all-features", "--archive-file", archive },
            { cwd = ctx.root, env = { POMB_BUILD_SHA = sha } }
        )
        if status ~= 0 then
            return status
        end

        -- Find cargo-nextest
        local nextest = os.which("cargo-nextest")
        if nextest == nil then
            command.note("cargo-nextest is not on PATH.")
            return 1
        end

        -- Read the user and group ids
        out = os.capture({ "id", "-u" })
        local uid = trimmed(out)
        out = os.capture({ "id", "-g" })
        local gid = trimmed(out)

        -- Run the archive inside the sandbox
        local argv = {
            "unshare",
            "--user",
            "--map-root-user",
            "--mount",
            "--net",
            `{ctx.root}/.dev/standalone/__nixcheck_sandbox.sh`,
            archive,
            ctx.root,
            uid,
            gid,
            nextest,
        }
        for _, arg in ipairs(args.args or {}) do
            argv[#argv + 1] = arg
        end
        local _, message = os.exec(argv, { cwd = ctx.root })
        command.note(tostring(message))
        return os.EXEC_FAILED
    end,
})
