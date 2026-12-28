--!strict
local fs = require("@dev/fs")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local syncgate = require("@lib/pomb/syncgate")

local test, eq, ok = testing.test, testing.eq, testing.ok

local function project(rev: string): string
    local dir = assert(fs.realpath(testenv.tempdir()))
    assert(fs.mkdir(dir .. "/.dev", { parents = true }))
    assert(fs.write(dir .. "/.dev/sync-rev", rev .. "\n"))
    return dir
end

local function answering(output: string, code: number): syncgate.Run
    return function(argv: { string })
        eq(argv, { "dev", "sync", "--check", "--strict" })
        return output, code
    end
end

test("a project behind the templates is refused naming the found sync-rev", function()
    local root = project("37")
    local refusal =
        syncgate.check(answering("This project is behind the lint templates\n", 1), root)
    ok(refusal ~= nil and refusal:find("sync-rev 37", 1, true) ~= nil, tostring(refusal))
end)

test("a project ahead of the templates is refused naming the found sync-rev", function()
    local root = project("41")
    local refusal =
        syncgate.check(answering("This project is ahead of the lint templates\n", 1), root)
    ok(refusal ~= nil and refusal:find("sync-rev 41", 1, true) ~= nil, tostring(refusal))
end)

test("a file that differs or is missing is refused", function()
    local root = project("37")
    ok(syncgate.check(answering("differs: .dev/commands/lint.luau\n", 1), root) ~= nil)
    ok(syncgate.check(answering("missing: .dev/commands/lint.luau\n", 1), root) ~= nil)
end)

test("a project that is up to date passes", function()
    eq(syncgate.check(answering("up to date\n", 0), project("37")), nil)
end)

test("a failure with no drift line passes", function()
    local root = project("37")
    eq(syncgate.check(answering("dev: unknown command sync\n", 1), root), nil)
    eq(syncgate.check(answering("", 127), root), nil)
end)

test("a drift line with a zero exit passes", function()
    eq(syncgate.check(answering("behind\n", 0), project("37")), nil)
end)

test("a refusal with no sync-rev file names it as unknown", function()
    local root = assert(fs.realpath(testenv.tempdir()))
    local refusal = syncgate.check(answering("behind\n", 1), root)
    ok(refusal ~= nil and refusal:find("sync-rev unknown", 1, true) ~= nil, tostring(refusal))
end)
