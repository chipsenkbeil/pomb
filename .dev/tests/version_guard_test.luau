--!strict
local fs = require("@dev/fs")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local function manifest(version: string): string
    return ('[package]\nname = "pomb"\nversion = "%s"\nedition = "2024"\n'):format(version)
end

local function lock(version: string): string
    return ('[[package]]\nname = "other"\nversion = "9.9.9"\n\n[[package]]\nname = "pomb"\nversion = "%s"\n'):format(
        version
    )
end

local function guard(base: string, cand_manifest: string, cand_lock: string): (number?, string)
    local dir = testkit.project()
    assert(fs.write(dir .. "/base.toml", manifest(base)))
    assert(fs.write(dir .. "/cand.toml", manifest(cand_manifest)))
    assert(fs.write(dir .. "/cand.lock", lock(cand_lock)))
    local _, code, err = testenv.command(dir, {
        "-l",
        dir .. "/.dev/helpers/version_guard.luau",
        dir .. "/base.toml",
        dir .. "/cand.toml",
        dir .. "/cand.lock",
    }, { env = {} })
    fs.remove(dir, { recursive = true })
    return code, err
end

test("guard accepts a bumped version with a matching lock", function()
    local code, err = guard("0.5.81", "0.5.82", "0.5.82")
    eq(code, 0, err)
end)

test("guard refuses a version equal to the base", function()
    local code, err = guard("0.5.81", "0.5.81", "0.5.81")
    ok(code ~= 0)
    ok(
        err:find(
            "Cargo.toml version 0.5.81 equals the base version 0.5.81, so bump and commit it.",
            1,
            true
        ),
        err
    )
end)

test("guard refuses a lock that differs from the manifest", function()
    local code, err = guard("0.5.81", "0.5.82", "0.5.81")
    ok(code ~= 0)
    ok(
        err:find(
            "Cargo.lock pomb version 0.5.81 differs from Cargo.toml version 0.5.82, so commit the lock update.",
            1,
            true
        ),
        err
    )
end)
