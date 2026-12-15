--!strict
local fs = require("@dev/fs")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local function nixbuild(
    nix: testenv.Fake?
): { root: string, out: string, code: number, err: string }
    local root = testkit.project()
    assert(fs.mkdir(`{root}/bin`, { parents = true }))
    if nix then
        testenv.fake(root, "nix", nix)
    end
    local out, code, err = testenv.command(root, { "nixbuild" }, { env = { PATH = `{root}/bin` } })
    return { root = root, out = out, code = code, err = err }
end

test("dev nixbuild refuses a host with no nix on PATH", function()
    local run = nixbuild(nil)
    eq(run.code, 1)
    ok(run.err:find("The `nix` tool is not on PATH.", 1, true), run.err)
end)

test("dev nixbuild passes the exit code of nix build through", function()
    local failing = nixbuild({ code = 7 })
    eq(failing.code, 7, failing.err)
    eq(testenv.calls(failing.root, "nix"), {
        "build --impure --no-link --option sandbox true --option sandbox-fallback false"
            .. " --file .dev/nix/pomb.nix",
    })

    local passing = nixbuild({ code = 0 })
    eq(passing.code, 0, passing.err)
end)
