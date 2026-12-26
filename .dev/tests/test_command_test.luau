--!strict
local fs = require("@dev/fs")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local LOCAL: testenv.CommandOpts = { env = { DEV_REMOTE = "0" } }

type Fakes = {
    ---exit code of the cargo fake
    cargo: number?,
    ---exit code of the node fake
    node: number?,
    ---output of the node fake
    out: string?,
    ---output of the cargo fake, which a nextest list call prints
    listed: string?,
}

local function project(fakes: Fakes): string
    local root = assert(fs.realpath(testenv.tempdir()))
    assert(fs.mkdir(`{root}/.dev/tests`, { parents = true }))
    assert(fs.symlink(`{testkit.root}/.dev/commands`, `{root}/.dev/commands`))
    assert(fs.symlink(`{testkit.root}/.dev/lib`, `{root}/.dev/lib`))
    assert(fs.symlink(`{testkit.root}/.dev/project`, `{root}/.dev/project`))
    assert(fs.symlink(`{testkit.root}/.luaurc`, `{root}/.luaurc`))
    assert(fs.mkdir(`{root}/tests/js`, { parents = true }))
    assert(fs.write(`{root}/tests/js/alpha.js`, ""))
    assert(fs.write(`{root}/tests/js/beta.js`, ""))
    testenv.fake(root, "cargo", { code = fakes.cargo or 0, out = fakes.listed })
    testenv.fake(root, "node", { code = fakes.node or 0, out = fakes.out or "ok\n" })
    return root
end

test("the test command runs every step without arguments", function()
    local root = project({})
    local _, code, err = testenv.command(root, { "test" }, LOCAL)
    eq(code, 0, err)
    eq(testenv.calls(root, "cargo"), {
        "nextest run --all-features",
        "test --doc --all-features",
    })
    eq(testenv.calls(root, "node"), {
        "tests/js/alpha.js static/app.js",
        "tests/js/beta.js static/app.js",
    })
end)

test(
    "the test command skips the JavaScript suites and filters the doc tests with arguments",
    function()
        local root = project({ listed = "pomb module::case\n" })
        local _, code, err = testenv.command(root, { "test", "--", "-j", "1", "module" }, LOCAL)
        eq(code, 0, err)
        eq(testenv.calls(root, "cargo"), {
            "nextest run --all-features -j 1 module",
            "nextest list --all-features --message-format oneline module",
            "test --doc --all-features -- module",
        })
        eq(testenv.calls(root, "node"), {})
    end
)

test("the test command passes flags after -- on to nextest", function()
    local root = project({})
    local _, code, err = testenv.command(root, { "test", "--", "-j", "1", "--no-fail-fast" }, LOCAL)
    eq(code, 0, err)
    eq(testenv.calls(root, "cargo"), { "nextest run --all-features -j 1 --no-fail-fast" })
end)

test("the test command skips the JavaScript and Luau suites when only flags are given", function()
    local root = project({})
    local out, code, err = testenv.command(root, { "test", "--", "-j", "1" }, LOCAL)
    eq(code, 0, err)
    eq(testenv.calls(root, "node"), {})
    ok((out:find("Skipped the JavaScript and Luau suites.", 1, true)))
end)

test("the test command stops at the first failing step", function()
    local root = project({ cargo = 3 })
    local _, code, err = testenv.command(root, { "test" }, LOCAL)
    eq(code, 3, err)
    eq(testenv.calls(root, "cargo"), { "nextest run --all-features" })
    eq(testenv.calls(root, "node"), {})

    root = project({ node = 5 })
    _, code, err = testenv.command(root, { "test" }, LOCAL)
    eq(code, 5, err)
    eq(testenv.calls(root, "node"), { "tests/js/alpha.js static/app.js" })
end)

test("test should name each javascript file", function()
    local root = project({})
    local out, code, err = testenv.command(root, { "test" }, LOCAL)
    eq(code, 0, err)
    local alpha = assert((out:find("tests/js/alpha.js\nok\n", 1, true)))
    local beta = assert((out:find("tests/js/beta.js\nok\n", 1, true)))
    ok(alpha < beta)
end)

test("test should print a pass line with the path and name after each ok line", function()
    local root = project({})
    local out, code, err = testenv.command(root, { "test" }, LOCAL)
    eq(code, 0, err)
    ok((out:find("tests/js/alpha.js\nok\nPASS tests/js/alpha.js alpha.js\n", 1, true)))
    ok((out:find("tests/js/beta.js\nok\nPASS tests/js/beta.js beta.js\n", 1, true)))
end)

test("test should select one javascript file by its bare name or its path", function()
    for _, word in ipairs({ "beta.js", "tests/js/beta.js" }) do
        local root = project({})
        local out, code, err = testenv.command(root, { "test", "--", word }, LOCAL)
        eq(code, 0, err)
        eq(testenv.calls(root, "node"), { "tests/js/beta.js static/app.js" })
        ok((out:find("PASS tests/js/beta.js beta.js\n", 1, true)))
        ok(not out:find("PASS tests/js/alpha.js", 1, true))
    end
end)

test("test should print a fail line that names a javascript file that exits non-zero", function()
    local root = project({ node = 5, out = "FAIL a thing\n" })
    local out, code = testenv.command(root, { "test" }, LOCAL)
    eq(code, 5)
    ok((out:find("FAIL a thing\nFAIL tests/js/alpha.js alpha.js\n", 1, true)))
    ok(not out:find("PASS", 1, true))
end)

test("test should print a fail line that names a javascript file with no ok line", function()
    local root = project({ out = "FAIL a thing\n" })
    local out, code = testenv.command(root, { "test" }, LOCAL)
    eq(code, 1)
    ok((out:find("FAIL tests/js/alpha.js alpha.js\n", 1, true)))
    ok(not out:find("PASS", 1, true))
end)

test("test should die when a filter names no javascript file or path", function()
    local root = project({})
    local _, code, err = testenv.command(root, { "test", "--", "gamma.js" }, LOCAL)
    eq(code, 1)
    ok((err:find("No test matches the filter gamma.js.", 1, true)))
    eq(testenv.calls(root, "node"), {})
end)

test("the test command fails a javascript file whose ok line is not the last", function()
    local root = project({ out = "ok\nFAIL a thing\n" })
    local _, code, err = testenv.command(root, { "test" }, LOCAL)
    eq(code, 1)
    ok((err:find("tests/js/alpha.js exited without printing its ok line.", 1, true)))
end)

test("test should fail a javascript file with no ok line", function()
    local root = project({ out = "FAIL a thing\n" })
    local out, code, err = testenv.command(root, { "test" }, LOCAL)
    eq(code, 1)
    ok((out:find("FAIL a thing", 1, true)))
    ok((err:find("tests/js/alpha.js exited without printing its ok line.", 1, true)))
    eq(testenv.calls(root, "node"), { "tests/js/alpha.js static/app.js" })
end)
