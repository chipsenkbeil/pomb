--!strict
local fs = require("@dev/fs")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local LOCAL: testenv.CommandOpts = { env = { DEV_REMOTE = "0" } }

local PASSING = table.concat({
    'local testing = require("@dev/testing")',
    'testing.test("%s case", function() end)',
    "",
}, "\n")

local FAILING = table.concat({
    'local testing = require("@dev/testing")',
    'testing.test("failing case", function() error("broken") end)',
    "",
}, "\n")

local BROKEN = table.concat({
    "local = broken",
    "",
}, "\n")

type Fakes = {
    ---output of the cargo fake, which a nextest list call prints
    listed: string?,
    ---exit codes of the cargo fake for its first and second call
    cargo: { number }?,
    ---exit code of the node fake
    node: number?,
    ---output of the node fake
    out: string?,
}

local function project(fakes: Fakes?): string
    local given: Fakes = fakes or {}
    local root = assert(fs.realpath(testenv.tempdir()))
    assert(fs.mkdir(`{root}/.dev/tests`, { parents = true }))
    assert(fs.symlink(`{testkit.root}/.dev/commands`, `{root}/.dev/commands`))
    assert(fs.symlink(`{testkit.root}/.dev/lib`, `{root}/.dev/lib`))
    assert(fs.symlink(`{testkit.root}/.dev/project`, `{root}/.dev/project`))
    assert(fs.symlink(`{testkit.root}/.luaurc`, `{root}/.luaurc`))
    assert(fs.write(`{root}/.dev/tests/gamma_test.luau`, PASSING:format("gamma")))
    assert(fs.write(`{root}/.dev/tests/delta_test.luau`, PASSING:format("delta")))
    assert(fs.mkdir(`{root}/tests/js`, { parents = true }))
    assert(fs.write(`{root}/tests/js/alpha.js`, ""))
    assert(fs.write(`{root}/tests/js/beta.js`, ""))
    testenv.fake(root, "cargo", { code = given.cargo, out = given.listed })
    testenv.fake(root, "node", { code = given.node, out = given.out or "ok\n" })
    return root
end

test("a filtered run runs the matching luau suite", function()
    local root = project()
    local out, code, err = testenv.command(root, { "test", "--", "gamma" }, LOCAL)
    eq(code, 0, err)
    ok(out:find("ok - gamma case", 1, true), out)
    ok(not out:find("delta case", 1, true), out)
    eq(testenv.calls(root, "node"), {})
    eq(testenv.calls(root, "cargo"), {
        "nextest run --all-features gamma",
        "test --doc --all-features -- gamma",
    })
end)

test("a filtered run whose nextest finds no test still runs the matching luau suite", function()
    local root = project({ cargo = { 4, 0 } })
    local out, code, err = testenv.command(root, { "test", "--", "gamma" }, LOCAL)
    eq(code, 0, err)
    ok(out:find("ok - gamma case", 1, true), out)
    eq(testenv.calls(root, "cargo"), {
        "nextest run --all-features gamma",
        "test --doc --all-features -- gamma",
    })
end)

test("a filtered run that names suites by path runs them and skips the doc tests", function()
    local root = project({ cargo = { 4 } })
    local out, code, err = testenv.command(
        root,
        { "test", "--", ".dev/tests/gamma_test.luau", "tests/js/beta.js" },
        LOCAL
    )
    eq(code, 0, err)
    ok(out:find("ok - gamma case", 1, true), out)
    ok(not out:find("delta case", 1, true), out)
    eq(testenv.calls(root, "node"), { "tests/js/beta.js static/app.js" })
    eq(testenv.calls(root, "cargo"), {
        "nextest run --all-features .dev/tests/gamma_test.luau tests/js/beta.js",
    })
end)

test("a filtered run passes only the words that name no path to the doc tests", function()
    local root = project()
    local _, code, err =
        testenv.command(root, { "test", "--", "gamma", ".dev/tests/delta_test.luau" }, LOCAL)
    eq(code, 0, err)
    eq(testenv.calls(root, "cargo"), {
        "nextest run --all-features gamma .dev/tests/delta_test.luau",
        "test --doc --all-features -- gamma",
    })
end)

test("a filtered run fails when its doc tests fail", function()
    local root = project({ cargo = { 0, 2 } })
    local _, code = testenv.command(root, { "test", "--", "gamma" }, LOCAL)
    eq(code, 2)
    eq(testenv.calls(root, "cargo"), {
        "nextest run --all-features gamma",
        "test --doc --all-features -- gamma",
    })
end)

test("a run with no filter word keeps the exit code of a nextest that finds no test", function()
    local root = project({ cargo = { 4 } })
    local _, code = testenv.command(root, { "test", "--", "--no-fail-fast" }, LOCAL)
    eq(code, 4)
    eq(testenv.calls(root, "cargo"), { "nextest run --all-features --no-fail-fast" })
end)

test(
    "a filtered run with no project module keeps the exit code of a nextest that finds no test",
    function()
        local root = project({ cargo = { 4 } })
        assert(fs.remove(`{root}/.dev/project`))
        local _, code = testenv.command(root, { "test", "--", "gamma" }, LOCAL)
        eq(code, 4)
        eq(testenv.calls(root, "cargo"), {
            "nextest run --all-features gamma",
            "test --doc --all-features -- gamma",
        })
    end
)

test("a filtered run fails a luau suite whose case fails", function()
    local root = project()
    assert(fs.write(`{root}/.dev/tests/failing_test.luau`, FAILING))
    local out, code = testenv.command(root, { "test", "--", "failing" }, LOCAL)
    eq(code, 1)
    ok(out:find("not ok - failing case", 1, true), out)
end)

test("a filtered run runs the matching javascript test", function()
    local root = project()
    local out, code, err = testenv.command(root, { "test", "--", "beta" }, LOCAL)
    eq(code, 0, err)
    ok(out:find("tests/js/beta.js", 1, true), out)
    ok(not out:find("ok - ", 1, true), out)
    eq(testenv.calls(root, "node"), { "tests/js/beta.js static/app.js" })
end)

test("a filter that matches no test fails", function()
    local root = project()
    local _, code, err = testenv.command(root, { "test", "--", "nothing" }, LOCAL)
    eq(code, 1)
    ok(err:find("No test matches the filter nothing.", 1, true), err)
    eq(testenv.calls(root, "node"), {})
    eq(testenv.calls(root, "cargo"), {
        "nextest run --all-features nothing",
        "nextest list --all-features --message-format oneline nothing",
    })
end)

test("a filter that matches only rust tests passes", function()
    local root = project({ listed = "pomb tests::site::renders\n" })
    local out, code, err = testenv.command(root, { "test", "--", "renders" }, LOCAL)
    eq(code, 0, err)
    ok(not out:find("ok - ", 1, true), out)
    eq(testenv.calls(root, "node"), {})
    eq(testenv.calls(root, "cargo"), {
        "nextest run --all-features renders",
        "nextest list --all-features --message-format oneline renders",
        "test --doc --all-features -- renders",
    })
end)

test("a filtered run fails a luau suite that does not load", function()
    local root = project()
    assert(fs.write(`{root}/.dev/tests/broken_test.luau`, BROKEN))
    local out, code = testenv.command(root, { "test", "--", "broken" }, LOCAL)
    eq(code, 1)
    ok(out:find("not ok - load broken_test.luau", 1, true), out)
end)

test("a filtered run fails a javascript test that exits with an error", function()
    local root = project({ node = 2 })
    local _, code = testenv.command(root, { "test", "--", "beta" }, LOCAL)
    eq(code, 2)
end)

test("a filtered run fails a javascript test that prints no ok line", function()
    local root = project({ out = "FAIL a thing\n" })
    local _, code, err = testenv.command(root, { "test", "--", "beta" }, LOCAL)
    eq(code, 1)
    ok(err:find("tests/js/beta.js exited without printing its ok line.", 1, true), err)
end)

test("a filter that matches no project file fails when nextest list fails", function()
    local root = project({ cargo = { 0, 3 } })
    local _, code = testenv.command(root, { "test", "--", "nothing" }, LOCAL)
    eq(code, 3)
end)

test("a run with only flags skips the project suites", function()
    local root = project()
    local _, code, err = testenv.command(root, { "test", "--", "--no-fail-fast" }, LOCAL)
    eq(code, 0, err)
    eq(testenv.calls(root, "node"), {})
    eq(testenv.calls(root, "cargo"), { "nextest run --all-features --no-fail-fast" })
end)
