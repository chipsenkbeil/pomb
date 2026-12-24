--!strict
local fs = require("@dev/fs")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local LOCAL: testenv.CommandOpts = { env = { DEV_REMOTE = "0" } }

local CARGO_FMT = `+{testkit.nightly()} fmt`

local function project(fakes: { cargo: number?, stylua: number? }, root_dir: string?): string
    local root = root_dir or testkit.project()
    assert(fs.mkdir(`{root}/bin`, { parents = true }))
    testenv.fake(root, "cargo", { code = fakes.cargo or 0 })
    testenv.fake(root, "stylua", { code = fakes.stylua or 0 })
    return root
end

test("fmt refuses a stray flag", function()
    local root = project({})
    local _, code, err = testenv.command(root, { "fmt", "--bogus" }, LOCAL)
    eq(code, 2, err)
    ok(err:find("Unknown flag --bogus.", 1, true), err)
    eq(testenv.calls(root, "cargo"), {})
end)

test("fmt passes the cargo exit code through", function()
    local root = project({ cargo = 3 })
    local _, code, err = testenv.command(root, { "fmt" }, LOCAL)
    eq(code, 3, err)
    eq(testenv.calls(root, "cargo"), { CARGO_FMT })
    eq(testenv.calls(root, "stylua"), {})
end)

test("fmt runs nightly rustfmt and no stylua without a Lua file", function()
    local root = project({})
    local _, code, err = testenv.command(root, { "fmt" }, LOCAL)
    eq(code, 0, err)
    eq(testenv.calls(root, "cargo"), { CARGO_FMT })
    eq(testenv.calls(root, "stylua"), {})
end)

test("fmt refuses a missing nightly pin file and runs no cargo", function()
    local root = project({}, testkit.project_with_pin(nil))
    local _, code, err = testenv.command(root, { "fmt" }, LOCAL)
    eq(code, 1, err)
    ok(err:find(".dev/rust-nightly", 1, true), err)
    eq(testenv.calls(root, "cargo"), {})
end)

test("fmt refuses an empty nightly pin file and runs no cargo", function()
    local root = project({}, testkit.project_with_pin("\n"))
    local _, code, err = testenv.command(root, { "fmt" }, LOCAL)
    eq(code, 1, err)
    ok(err:find(".dev/rust-nightly", 1, true), err)
    eq(testenv.calls(root, "cargo"), {})
end)

test("fmt calls cargo with the pin its own pin file names", function()
    local root = project({}, testkit.project_with_pin("nightly-2000-01-02\n"))
    local _, code, err = testenv.command(root, { "fmt" }, LOCAL)
    eq(code, 0, err)
    eq(testenv.calls(root, "cargo"), { "+nightly-2000-01-02 fmt" })
end)

test("fmt runs stylua on the Lua files", function()
    local root = project({})
    assert(fs.mkdir(`{root}/.ci`, { parents = true }))
    assert(fs.write(`{root}/.ci/check.lua`, "return 1\n"))
    local _, code, err = testenv.command(root, { "fmt" }, LOCAL)
    eq(code, 0, err)
    eq(testenv.calls(root, "stylua"), { "--config-path stylua.toml .ci/check.lua" })
end)

test("fmt passes the stylua exit code through", function()
    local root = project({ stylua = 4 })
    assert(fs.mkdir(`{root}/.ci`, { parents = true }))
    assert(fs.write(`{root}/.ci/check.lua`, "return 1\n"))
    local _, code, err = testenv.command(root, { "fmt" }, LOCAL)
    eq(code, 4, err)
    eq(testenv.calls(root, "cargo"), { CARGO_FMT })
    eq(testenv.calls(root, "stylua"), { "--config-path stylua.toml .ci/check.lua" })
end)
