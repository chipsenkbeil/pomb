--!strict
local fs = require("@dev/fs")
local os = require("@dev/os")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local DRIVER = table.concat({
    "set -euo pipefail",
    "status=$1",
    "recorded=0",
    [[if [ -n "${2:-}" ]; then id=$2; fi]],
    "no_db_note() { :; }",
    [[. "$3"]],
    [[record_failed "$4"]],
}, "\n")

--- Return the record-writing functions of pomb-update, `record()` through `record_failed()`.
local function writer(): string
    local script = assert(fs.read(`{testkit.root}/.dev/standalone/pomb-update`))
    local from = script:find("record() {", 1, true)
    assert(from, "the record function is missing")
    local start = script:find("record_failed() {", from, true)
    assert(start, "the record_failed function is missing")
    local stop = script:find("\n}\n", start, true)
    assert(stop, "the record_failed function does not end")
    return script:sub(from, stop + 2)
end

--- Run the record writer with `id` (or none) and return the record it wrote.
local function written(id: string?, message: string): string
    local root = assert(fs.realpath(testenv.tempdir()))
    assert(fs.write(`{root}/writer.sh`, writer()))
    local out, code = os.capture({
        "bash",
        "-c",
        DRIVER,
        "driver",
        `{root}/record`,
        id or "",
        `{root}/writer.sh`,
        message,
    }, { stderr = "null" })
    eq(code, 0, out)
    return assert(fs.read(`{root}/record`))
end

test("pomb-update records a failure with the release id the Pomb record reader expects", function()
    local line = written("v1.2.3", "cannot stop the unit")
    ok(
        line:match("^%d+%-%d+%-%d+T%d+:%d+:%d+Z failed: v1%.2%.3 cannot stop the unit\n$") ~= nil,
        line
    )
end)

test("pomb-update records a failure before any release is named as unknown", function()
    local line = written(nil, "cannot read the latest release")
    ok(line:match("^%S+ failed: unknown cannot read the latest release\n$") ~= nil, line)
end)

test("pomb-update records a bad release id as unknown", function()
    local line = written("../etc", "bad tag name")
    ok(line:match("^%S+ failed: unknown bad tag name\n$") ~= nil, line)
    local null_line = written("null", "bad tag name")
    ok(null_line:match("^%S+ failed: unknown bad tag name\n$") ~= nil, null_line)
end)
