--!strict
local argv = require("@lib/pomb/argv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq = testing.test, testing.eq

test("extend appends each word and returns the same list", function()
    local list = { "cargo", "build" }
    eq(argv.extend(list, { "--release", "-j", "2" }), { "cargo", "build", "--release", "-j", "2" })
    eq(list, { "cargo", "build", "--release", "-j", "2" })
end)

test("extend with no words leaves the list as it is", function()
    eq(argv.extend({ "cargo" }, {}), { "cargo" })
end)

test("node builds the node command for a screenshot script", function()
    local ctx = testkit.context("/repo", { "--candidate", "x" })
    eq(argv.node(ctx, "finder"), { "node", "/repo/.dev/parity/finder.mjs", "--candidate", "x" })
end)

test("node with no arguments is the bare command", function()
    eq(
        argv.node(testkit.context("/repo", {}), "regress"),
        { "node", "/repo/.dev/parity/regress.mjs" }
    )
end)

test("node keeps an argument with a space as one word", function()
    local ctx = testkit.context("/repo", { "two words" })
    eq(argv.node(ctx, "overflow"), { "node", "/repo/.dev/parity/overflow.mjs", "two words" })
end)
