--!strict
local fs = require("@dev/fs")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local FMT_CHECK_FAILS = table.concat({
    [[if [ "$1" = "+nightly" ] && [ "$2" = "fmt" ] && [ "$3" = "--check" ]; then]],
    [[    echo "Diff in src/main.rs" >&2]],
    "    exit 1",
    "fi",
    "exit 0",
}, "\n")

local function lint(words: { string }, cargo_body: string?): (string, number, string)
    local root = testkit.project()
    assert(fs.mkdir(`{root}/bin`, { parents = true }))
    testkit.stub(`{root}/bin/cargo`, cargo_body or "exit 0")
    local argv = { "lint" }
    for _, word in ipairs(words) do
        argv[#argv + 1] = word
    end
    return testenv.command(root, argv, { env = { CI = "", DEV_REMOTE = "0" } })
end

test("lint refuses a stray argument that is a flag", function()
    local _, code, err = lint({ "--bogus" })
    eq(code, 2, err)
    ok(err:find("Unknown flag --bogus.", 1, true), err)
end)

test("lint refuses a stray argument that is a word", function()
    local _, code, err = lint({ "extra" })
    eq(code, 2, err)
    ok(
        err:find("Unknown argument extra. This command takes no positional arguments.", 1, true),
        err
    )
end)

test("lint names a failed check and keeps going", function()
    local out, code, err = lint({}, FMT_CHECK_FAILS)
    eq(code, 1, err)
    ok(err:find("These checks failed: cargo fmt", 1, true), err)
    ok(out:find("> cargo fmt", 1, true), out)
    ok(out:find("> cargo clippy", 1, true), out)
end)
