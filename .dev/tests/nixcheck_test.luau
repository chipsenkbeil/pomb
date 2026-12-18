--!strict
local fs = require("@dev/fs")
local os = require("@dev/os")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local gitenv = require("@lib/pomb/gitenv")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

os.defaults.env = gitenv.env

local SANDBOX_FAILS = table.concat({
    [[if [ "$(eval echo \${$#})" = true ]; then exit 0; fi]],
    "exit 5",
}, "\n")

local LOGS_ARGUMENTS = table.concat({
    [[echo "$*" >>"${0%/*}/../unshare.log"]],
    "exit 0",
}, "\n")

local function nixcheck(
    target: string,
    unshare_body: string,
    words: { string }?
): (string, number, string, string)
    local root = testkit.project()
    gitenv.git(root, "init", "-q")
    gitenv.git(root, "commit", "-q", "--allow-empty", "-m", "base")
    assert(fs.mkdir(`{root}/bin`, { parents = true }))
    testkit.stub(`{root}/bin/unshare`, unshare_body)
    testkit.stub(`{root}/bin/cargo`, [[echo "$POMB_BUILD_SHA" >>"${0%/*}/../cargo.log"]])
    testkit.stub(`{root}/bin/cargo-nextest`, "exit 0")
    local out, code, err =
        testenv.command(root, words or { "nixcheck" }, { env = { CARGO_TARGET_DIR = target } })
    return out, code, err, root
end

test("dev nixcheck refuses a target directory under /var/tmp", function()
    local _, code, err = nixcheck("/var/tmp/pomb-nixcheck-target", "exit 0")
    eq(code, 1)
    ok(err:find("under /var/tmp", 1, true), err)
    ok(err:find("CARGO_TARGET_DIR", 1, true), err)
end)

test("dev nixcheck refuses /var/tmp reached through dot dot", function()
    local _, code, err = nixcheck("/var/tmp/../tmp/pomb-nixcheck-target", "exit 0")
    eq(code, 1)
    ok(err:find("under /var/tmp", 1, true), err)
end)

test("dev nixcheck passes the sandbox exit code with the default target directory", function()
    local _, code, err = nixcheck("", SANDBOX_FAILS)
    eq(code, 5, err)
end)

test("dev nixcheck runs the sandbox for a target directory outside /var/tmp", function()
    local _, code, err = nixcheck("/tmp/pomb-nixcheck-target", SANDBOX_FAILS)
    eq(code, 5, err)
end)

test("dev nixcheck builds the archive with POMB_BUILD_SHA set to the commit under test", function()
    local _, code, err, root = nixcheck("/tmp/pomb-nixcheck-target", SANDBOX_FAILS)
    eq(code, 5, err)
    local log = assert(fs.read(`{root}/cargo.log`))
    eq(log, gitenv.git(root, "rev-parse", "HEAD") .. "\n")
end)

test("dev nixcheck sets POMB_BUILD_SHA to a placeholder when the tree has no history", function()
    local root = testkit.project()
    assert(fs.mkdir(`{root}/bin`, { parents = true }))
    testkit.stub(`{root}/bin/unshare`, SANDBOX_FAILS)
    testkit.stub(`{root}/bin/cargo`, [[echo "$POMB_BUILD_SHA" >>"${0%/*}/../cargo.log"]])
    testkit.stub(`{root}/bin/cargo-nextest`, "exit 0")
    local _, code, err = testenv.command(
        root,
        { "nixcheck" },
        { env = { CARGO_TARGET_DIR = "/tmp/pomb-nixcheck-target" } }
    )
    eq(code, 5, err)
    eq(assert(fs.read(`{root}/cargo.log`)), string.rep("0", 40) .. "\n")
end)

test("dev nixcheck passes a flag after the archive to the sandbox", function()
    local _, code, err, root =
        nixcheck("/tmp/pomb-nixcheck-target", LOGS_ARGUMENTS, { "nixcheck", "-j", "1" })
    eq(code, 0, err)
    local log = assert(fs.read(`{root}/unshare.log`))
    ok(log:find(" -j 1\n$"), log)
end)
