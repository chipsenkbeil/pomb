--!strict
local fs = require("@dev/fs")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local GLUE = "export default function init() {}\n"
local WASM = "\0asm\1\0\0\0"

type Run = {
    ---the project folder the command ran in
    root: string,
    ---the dev exit code
    code: number,
    ---what dev wrote to standard error
    err: string,
}

local function wasmbuild(root: string, nix: testenv.Fake?): Run
    assert(fs.mkdir(`{root}/bin`, { parents = true }))
    if nix then
        testenv.fake(root, "nix", nix)
    end
    local _, code, err = testenv.command(root, { "wasmbuild" }, { env = { PATH = `{root}/bin` } })
    return { root = root, code = code, err = err }
end

local function store(root: string, files: { [string]: string }): string
    local dir = `{root}/store`
    assert(fs.mkdir(dir, { parents = true }))
    for name, text in pairs(files) do
        assert(fs.write(`{dir}/{name}`, text))
    end
    return dir
end

test("dev wasmbuild refuses a host with no nix on PATH", function()
    local run = wasmbuild(testkit.project(), nil)
    eq(run.code, 1)
    ok(run.err:find("The `nix` tool is not on PATH.", 1, true), run.err)
end)

test("dev wasmbuild passes the exit code of nix build through and copies nothing", function()
    local run = wasmbuild(testkit.project(), { code = 7 })
    eq(run.code, 7, run.err)
    ok(not fs.exists(`{run.root}/card_menu.js`))
    eq(testenv.calls(run.root, "nix"), {
        "build --impure --no-link --print-out-paths --option sandbox true"
            .. " --option sandbox-fallback false --file .dev/nix/wasm.nix",
    })
end)

test("dev wasmbuild copies both built files byte for byte into the project root", function()
    local root = testkit.project()
    local dir = store(root, { ["card_menu.js"] = GLUE, ["card_menu_bg.wasm"] = WASM })
    local run = wasmbuild(root, { out = `{dir}\n` })
    eq(run.code, 0, run.err)
    eq(fs.read(`{root}/card_menu.js`), GLUE)
    eq(fs.read(`{root}/card_menu_bg.wasm`), WASM)
end)

test("dev wasmbuild fails when the build output lacks a file", function()
    local root = testkit.project()
    local dir = store(root, { ["card_menu.js"] = GLUE })
    local run = wasmbuild(root, { out = `{dir}\n` })
    eq(run.code, 1, run.err)
    ok(run.err:find("card_menu_bg.wasm", 1, true), run.err)
end)

test("dev wasmbuild fails when nix build prints no output path", function()
    local run = wasmbuild(testkit.project(), { code = 0 })
    eq(run.code, 1, run.err)
    ok(run.err:find("The `nix build` command printed no output path.", 1, true), run.err)
end)
