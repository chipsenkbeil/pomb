--!strict
local fs = require("@dev/fs")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local function manifest(version: string): string
    return ('[package]\nname = "pomb"\nversion = "%s"\nedition = "2024"\n\n[dependencies.helper]\nversion = "0.5.85"\n'):format(
        version
    )
end

local function lock(version: string): string
    return ('version = 4\n\n[[package]]\nname = "other"\nversion = "0.5.85"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n\n[[package]]\nname = "pomb"\nversion = "%s"\ndependencies = [\n "other",\n]\n\n[[package]]\nname = "extra"\nversion = "9.9.9"\n'):format(
        version
    )
end

local LOCK_WITHOUT_POMB = 'version = 4\n\n[[package]]\nname = "other"\nversion = "0.5.85"\n'

local function tree(manifest_text: string, lock_text: string): string
    local dir = testkit.project()
    assert(fs.mkdir(dir .. "/work"))
    assert(fs.write(dir .. "/work/Cargo.toml", manifest_text))
    assert(fs.write(dir .. "/work/Cargo.lock", lock_text))
    return dir
end

local function bump(dir: string): (string, number?, string)
    return testenv.command(
        dir,
        { "-l", dir .. "/.dev/helpers/bump_version.luau", dir .. "/work" },
        { env = {} }
    )
end

local function read(dir: string, name: string): string
    return assert(fs.read(`{dir}/work/{name}`))
end

test("bump raises the patch in manifest and lock", function()
    local dir = tree(manifest("0.5.85"), lock("0.5.85"))
    local _, code, err = bump(dir)
    eq(code, 0, err)
    eq(read(dir, "Cargo.toml"), manifest("0.5.86"))
    eq(read(dir, "Cargo.lock"), lock("0.5.86"))
    fs.remove(dir, { recursive = true })
end)

test("bump leaves other lock packages and dependency versions alone", function()
    local dir = tree(manifest("0.5.85"), lock("0.5.85"))
    local _, code, err = bump(dir)
    eq(code, 0, err)
    ok((read(dir, "Cargo.toml"):find('[dependencies.helper]\nversion = "0.5.85"\n', 1, true)))
    eq(read(dir, "Cargo.lock"), lock("0.5.86"))
    fs.remove(dir, { recursive = true })
end)

test("bump prints the new version", function()
    local dir = tree(manifest("0.5.85"), lock("0.5.85"))
    local out, code, err = bump(dir)
    eq(code, 0, err)
    eq(out, "0.5.86\n")
    fs.remove(dir, { recursive = true })
end)

test("bump refuses a lock without a pomb entry", function()
    local dir = tree(manifest("0.5.85"), LOCK_WITHOUT_POMB)
    local _, code, err = bump(dir)
    ok(code ~= 0)
    ok(err:find("No pomb entry in", 1, true), err)
    eq(read(dir, "Cargo.toml"), manifest("0.5.85"))
    eq(read(dir, "Cargo.lock"), LOCK_WITHOUT_POMB)
    fs.remove(dir, { recursive = true })
end)

test("bump refuses a version that is not three numbers", function()
    local dir = tree(manifest("0.5"), lock("0.5"))
    local _, code, err = bump(dir)
    ok(code ~= 0)
    ok(err:find("is not MAJOR.MINOR.PATCH", 1, true), err)
    eq(read(dir, "Cargo.toml"), manifest("0.5"))
    eq(read(dir, "Cargo.lock"), lock("0.5"))
    fs.remove(dir, { recursive = true })
end)

test("bump output passes the version guard against the old manifest", function()
    local dir = tree(manifest("0.5.85"), lock("0.5.85"))
    assert(fs.write(dir .. "/base.toml", manifest("0.5.85")))
    local _, code, err = bump(dir)
    eq(code, 0, err)
    _, code, err = testenv.command(dir, {
        "-l",
        dir .. "/.dev/helpers/version_guard.luau",
        dir .. "/base.toml",
        dir .. "/work/Cargo.toml",
        dir .. "/work/Cargo.lock",
    }, { env = {} })
    eq(code, 0, err)
    fs.remove(dir, { recursive = true })
end)
