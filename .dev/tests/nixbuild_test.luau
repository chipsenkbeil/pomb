--!nonstrict
-- Strict fails on untyped parameters and string? results of fs and env reads: add Luau types to the signatures and narrow the optionals, then switch to --!strict
local fs = require("@dev/fs")
local t = require("@dev/testing")
local testenv = require("@dev/testenv")
local testkit = require("@lib/pomb/testkit")

local function nixbuild(
    nix: testenv.Fake?
): { root: string, out: string, code: number, err: string }
    local root = assert(fs.realpath(testenv.tempdir()))
    assert(fs.mkdir(root .. "/bin", { parents = true }))
    assert(fs.symlink(testkit.root .. "/.dev", root .. "/.dev"))
    assert(fs.symlink(testkit.root .. "/.luaurc", root .. "/.luaurc"))
    if nix then
        testenv.fake(root, "nix", nix)
    end
    local out, code, err = testenv.command(
        root,
        { "nixbuild" },
        { env = { PATH = root .. "/bin" } }
    )
    return { root = root, out = out, code = code, err = err }
end

t.test("dev nixbuild refuses a host with no nix on PATH", function()
    local run = nixbuild(nil)
    t.eq(run.code, 1)
    t.ok(run.err:find("The `nix` tool is not on PATH.", 1, true), run.err)
end)

t.test("dev nixbuild passes the exit code of nix build through", function()
    local failing = nixbuild({ code = 7 })
    t.eq(failing.code, 7, failing.err)
    t.eq(testenv.calls(failing.root, "nix"), {
        "build --impure --no-link --option sandbox true --option sandbox-fallback false"
            .. " --file .dev/nix/pomb.nix",
    })

    local passing = nixbuild({ code = 0 })
    t.eq(passing.code, 0, passing.err)
end)
