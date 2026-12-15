--!nonstrict
-- Strict fails on untyped parameters and string? results of fs and env reads: add Luau types to the signatures and narrow the optionals, then switch to --!strict
local devos = require("@dev/os")
local fs = require("@dev/fs")
local t = require("@dev/testing")
local testenv = require("@dev/testenv")
local testkit = require("@lib/pomb/testkit")

local SANDBOX_FAILS = table.concat({
    [[if [ "$(eval echo \${$#})" = true ]; then exit 0; fi]],
    "exit 5",
}, "\n")

local LOGS_ARGUMENTS = table.concat({
    [[echo "$*" >>"${0%/*}/../unshare.log"]],
    "exit 0",
}, "\n")

local function stub(root, name, body)
    local path = root .. "/bin/" .. name
    assert(fs.write(path, "#!/bin/sh\n" .. body .. "\n"))
    assert(devos.run({ "chmod", "755", path }) == 0, "chmod failed")
end

local function nixcheck(target, unshare_body, words)
    local root = assert(fs.realpath(testenv.tempdir()))
    assert(fs.mkdir(root .. "/bin", { parents = true }))
    assert(fs.symlink(testkit.root .. "/.dev", root .. "/.dev"))
    assert(fs.symlink(testkit.root .. "/.luaurc", root .. "/.luaurc"))
    stub(root, "unshare", unshare_body)
    stub(root, "cargo", "exit 0")
    stub(root, "cargo-nextest", "exit 0")
    local out, code, err =
        testenv.command(root, words or { "nixcheck" }, { env = { CARGO_TARGET_DIR = target } })
    return out, code, err, root
end

t.test("dev nixcheck refuses a target directory under /var/tmp", function()
    local _, code, err = nixcheck("/var/tmp/pomb-nixcheck-target", "exit 0")
    t.eq(code, 1)
    t.ok(err:find("under /var/tmp", 1, true), err)
    t.ok(err:find("CARGO_TARGET_DIR", 1, true), err)
end)

t.test("dev nixcheck refuses /var/tmp reached through dot dot", function()
    local _, code, err = nixcheck("/var/tmp/../tmp/pomb-nixcheck-target", "exit 0")
    t.eq(code, 1)
    t.ok(err:find("under /var/tmp", 1, true), err)
end)

t.test("dev nixcheck passes the sandbox exit code with the default target directory", function()
    local _, code, err = nixcheck("", SANDBOX_FAILS)
    t.eq(code, 5, err)
end)

t.test("dev nixcheck runs the sandbox for a target directory outside /var/tmp", function()
    local _, code, err = nixcheck("/tmp/pomb-nixcheck-target", SANDBOX_FAILS)
    t.eq(code, 5, err)
end)

t.test("dev nixcheck passes a flag after the archive to the sandbox", function()
    local _, code, err, root =
        nixcheck("/tmp/pomb-nixcheck-target", LOGS_ARGUMENTS, { "nixcheck", "-j", "1" })
    t.eq(code, 0, err)
    local log = assert(fs.read(root .. "/unshare.log"))
    t.ok(log:find(" -j 1\n$"), log)
end)
