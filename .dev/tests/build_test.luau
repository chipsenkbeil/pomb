--!strict
local fs = require("@dev/fs")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq = testing.test, testing.eq

local function build(words: { string }): (string, string, number, string)
    local root = testkit.project()
    assert(fs.mkdir(`{root}/bin`, { parents = true }))
    testkit.stub(`{root}/bin/cargo`, `echo "$@" >'{root}/args'`)
    local out, code, err = testenv.command(root, words, {
        env = { CI = "true", DEV_REMOTE = "0" },
    })
    return root, out, code, err
end

test("dev build runs cargo build --release --locked", function()
    local root, _, code, err = build({ "build" })
    eq(code, 0, err)
    eq(fs.read(`{root}/args`), "build --release --locked\n")
end)

test("dev build passes the extra words, flags included, to cargo", function()
    local root, _, code, err = build({ "build", "--manifest-path", "X" })
    eq(code, 0, err)
    eq(fs.read(`{root}/args`), "build --release --locked --manifest-path X\n")
end)
