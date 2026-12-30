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

---Return the record-writing functions of pomb-update, `record()` through `record_failed()`.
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

---Run the record writer with `id` (or none) and return the record it wrote.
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

local UNIT_DRIVER = table.concat({
    "set -euo pipefail",
    [[unit_file="$1"]],
    [[channel=stable]],
    [[mode="${4:-}"]],
    [[saved_unit=""]],
    [[unit_saved=0]],
    [[unit_written=0]],
    [[. "$2"]],
    [[calls="$unit_file.calls"]],
    [=[systemctl() { echo "systemctl $*" >>"$calls"; [[ "$mode" != reload-fails ]]; }]=],
    [[log() { :; }]],
    [[fail() { echo "failed: $*"; exit 1; }]],
    [[serve_unit "$3"]],
    [=[if [[ "$mode" == rollback ]]; then restore_unit; fi]=],
    [[echo "written=$unit_written"]],
}, "\n")

---Return the text of the shell function `name` in pomb-update.
local function unit_function(script: string, name: string): string
    local from = script:find(name .. "() {", 1, true)
    assert(from, `the {name} function is missing`)
    local stop = script:find("\n}\n", from, true)
    assert(stop, `the {name} function does not end`)
    return script:sub(from, stop + 2)
end

type UnitRun = {
    ---The unit file afterwards, or nil when there is none.
    unit: string?,
    ---The systemctl calls the steps made, one per line.
    calls: string,
    ---The exit code of the driver.
    code: number,
    ---What the driver printed.
    out: string,
}

---Run the real `serve_unit` of pomb-update on `unit` text (nil for no unit file) against a fake new
---binary that answers `serve --help` as `has_serve` says, then the `mode` step (`rollback` runs
---`restore_unit`, `reload-fails` makes `systemctl` fail).
local function unit_after(unit: string?, has_serve: boolean, mode: string): UnitRun
    local script = assert(fs.read(`{testkit.root}/.dev/standalone/pomb-update`))
    local root = assert(fs.realpath(testenv.tempdir()))
    local functions = {}
    for _, name in { "unit_for_binary", "install_unit", "serve_unit", "restore_unit" } do
        table.insert(functions, unit_function(script, name))
    end
    assert(fs.write(`{root}/functions.sh`, table.concat(functions, "\n")))
    testkit.stub(`{root}/pomb`, if has_serve then "exit 0" else "exit 2")
    if unit then
        assert(fs.write(`{root}/pomb.service`, unit))
    end
    local out, code = os.capture({
        "bash",
        "-c",
        UNIT_DRIVER,
        "driver",
        `{root}/pomb.service`,
        `{root}/functions.sh`,
        root,
        mode,
    }, { stderr = "null" })
    return {
        unit = fs.read(`{root}/pomb.service`),
        calls = fs.read(`{root}/pomb.service.calls`) or "",
        code = code,
        out = out,
    }
end

local OLD_UNIT = "[Service]\nExecStart=/opt/pomb/stable/current/pomb\nRestart=always\n"
local NEW_UNIT = "[Service]\nExecStart=/opt/pomb/stable/current/pomb serve\nRestart=always\n"

test("pomb_update_test should add serve to the unit when the new binary has the command", function()
    local run = unit_after(OLD_UNIT, true, "")
    eq(run.code, 0, run.out)
    eq(run.unit, NEW_UNIT)
    eq(run.calls, "systemctl daemon-reload\n")
    eq(run.out, "written=1\n")
end)

test("pomb_update_test should put serve before the flags of an ExecStart line", function()
    local run = unit_after("ExecStart=/opt/pomb/stable/current/pomb --port 3001\n", true, "")
    eq(run.unit, "ExecStart=/opt/pomb/stable/current/pomb serve --port 3001\n")
end)

test("pomb_update_test should keep a unit that already names serve", function()
    local run = unit_after(NEW_UNIT, true, "rollback")
    eq(run.unit, NEW_UNIT)
    eq(run.calls, "")
    eq(run.out, "written=0\n")
end)

test("pomb_update_test should leave the unit alone when the binary has no serve command", function()
    local run = unit_after(OLD_UNIT, false, "")
    eq(run.unit, OLD_UNIT)
    eq(run.calls, "")
end)

test("pomb_update_test should touch no unit when the unit file is missing", function()
    local run = unit_after(nil, true, "")
    eq(run.code, 0, run.out)
    eq(run.unit, nil)
    eq(run.calls, "")
end)

test("pomb_update_test should restore the saved unit text on a rollback", function()
    local run = unit_after(OLD_UNIT, true, "rollback")
    eq(run.unit, OLD_UNIT)
    eq(run.calls, "systemctl daemon-reload\nsystemctl daemon-reload\n")
    eq(run.out, "written=0\n")

    local script = assert(fs.read(`{testkit.root}/.dev/standalone/pomb-update`))
    local swapped = script:find('swap "$previous"', 1, true)
    assert(swapped, "the rollback swap is missing")
    local restored = script:find("restore_unit\n", swapped, true)
    assert(restored, "the rollback does not restore the unit")
    local started = script:find('systemctl start "$unit" || started=0', swapped, true)
    assert(started, "the rollback does not start the unit")
    ok(restored < started, "the saved unit text goes back before the unit starts")
end)

test("pomb_update_test should put the saved unit text back when the reload fails", function()
    local run = unit_after(OLD_UNIT, true, "reload-fails")
    eq(run.code, 1, run.out)
    eq(run.unit, OLD_UNIT)
    ok(run.out:find("failed: cannot put serve", 1, true) ~= nil, run.out)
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
