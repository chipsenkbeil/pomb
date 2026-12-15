--!strict
local cargo = require("@lib/pomb/cargo")
local testing = require("@dev/testing")
local test, eq = testing.test, testing.eq

test("manifest_version reads the version under [package]", function()
    local text = '[package]\nname = "pomb"\nversion = "0.5.82"\nedition = "2024"\n'
    eq(cargo.manifest_version(text), "0.5.82")
end)

test("manifest_version skips a version outside [package]", function()
    local text =
        '[dependencies]\nversion = "9.9.9"\n\n[package]\nname = "pomb"\nversion = "0.5.82"\n'
    eq(cargo.manifest_version(text), "0.5.82")
end)

test("manifest_version is nil when [package] has no version", function()
    local text = '[dependencies]\nversion = "9.9.9"\n\n[package]\nname = "pomb"\n'
    eq(cargo.manifest_version(text), nil)
end)

test("lock_version reads the version of the pomb entry", function()
    local text =
        '[[package]]\nname = "other"\nversion = "9.9.9"\n\n[[package]]\nname = "pomb"\nversion = "0.5.82"\n'
    eq(cargo.lock_version(text), "0.5.82")
end)

test("lock_version is nil when the lock has no pomb entry", function()
    local text = '[[package]]\nname = "other"\nversion = "9.9.9"\n'
    eq(cargo.lock_version(text), nil)
end)
