--!strict
local fs = require("@dev/fs")
local os = require("@dev/os")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local PROVISION_DRIVER = table.concat({
    "set -euo pipefail",
    [[here=$1; log=$2; changed_files=$3; failing=$4; changes=0]],
    "declare -A port=([stable]=3001 [nightly]=3002)",
    "declare -A url=([stable]=https://pomb.app [nightly]=https://nightly.pomb.app)",
    [[put() { case " $changed_files " in *" $2 "*) changed "$2" ;; esac; }]],
    [=[systemctl() { echo "$*" >>"$log"; [[ -z "${2:-}" || " $failing " != *" $2 "* ]]; }]=],
    [[. "$5"]],
    [[echo "reached the end"]],
}, "\n")

local PUT_DRIVER = table.concat({
    "set -euo pipefail",
    "changes=0",
    [[install() { cp "${@: -2:1}" "${@: -1}"; }]],
    [[. "$1"]],
    [[src=$2; dst=$3]],
    [[put "$src" "$dst" "$(stat -c '%a' "$dst" 2>/dev/null || echo 644)" "$(id -un):$(id -gn)"]],
    [[put "$src" "$dst" "$(stat -c '%a' "$dst")" "$(id -un):$(id -gn)"]],
    [[echo "changes=$changes"]],
}, "\n")

local function setup_script(): string
    return assert(fs.read(`{testkit.root}/.dev/standalone/setup.sh`))
end

--- Return the text of the shell function `name`, from its opening line through its closing brace.
local function function_of(script: string, name: string): string
    local from = script:find(name .. "() {", 1, true)
    assert(from, `the {name} function is missing`)
    local stop = script:find("\n}\n", from, true)
    assert(stop, `the {name} function does not end`)
    return script:sub(from, stop + 2)
end

--- Return the env files and units section of setup.sh.
local function section(): string
    local script = setup_script()
    local from = script:find('echo "== env files and units"', 1, true)
    assert(from, "the env files and units section is missing")
    local stop = script:find('echo "== state"', from, true)
    assert(stop, "the env files and units section does not end")
    return script:sub(from, stop - 1)
end

--- Run the section with the given files changed and the given units failing to restart.
--- Pass the same `root_dir` to several runs to keep the pending restart markers between them.
---@return what it printed
---@return its exit code
---@return the systemctl calls, one per line
local function provision(
    changed_files: { string },
    failing: { string },
    root_dir: string?
): (string, number, string)
    local root = root_dir or assert(fs.realpath(testenv.tempdir()))
    local setup = setup_script()
    local state = `{root}/state`
    assert(fs.mkdir(state, { parents = true }))
    local text = section():gsub("/var/lib/pomb", function()
        return state
    end)
    assert(fs.write(`{root}/section.sh`, `{function_of(setup, "changed")}\n{text}`))
    assert(fs.write(`{root}/systemctl.log`, ""))
    local out, code = os.capture({
        "bash",
        "-c",
        PROVISION_DRIVER,
        "driver",
        `{testkit.root}/.dev/site`,
        `{root}/systemctl.log`,
        table.concat(changed_files, " "),
        table.concat(failing, " "),
        `{root}/section.sh`,
    }, { stderr = "stdout" })
    return out, code, assert(fs.read(`{root}/systemctl.log`))
end

test("provision restarts a channel whose env file changed and leaves the other running", function()
    local out, code, calls = provision({ "/etc/pomb/stable.env" }, {})
    eq(code, 0, out)
    eq(calls, "daemon-reload\ntry-restart pomb-stable\n")
    ok(out:find("changed: restarted pomb-stable\n", 1, true) ~= nil, out)
    ok(out:find("pomb-nightly", 1, true) == nil, out)
end)

test("provision restarts a channel whose unit changed and leaves the other running", function()
    local out, code, calls = provision({ "/etc/systemd/system/pomb-nightly.service" }, {})
    eq(code, 0, out)
    eq(calls, "daemon-reload\ntry-restart pomb-nightly\n")
    ok(out:find("pomb-stable", 1, true) == nil, out)
end)

test("provision restarts both channels when both changed", function()
    local out, code, calls = provision({ "/etc/pomb/stable.env", "/etc/pomb/nightly.env" }, {})
    eq(code, 0, out)
    eq(calls, "daemon-reload\ntry-restart pomb-stable\ntry-restart pomb-nightly\n")
end)

test("provision restarts no channel when only the update units changed", function()
    local out, code, calls = provision({
        "/etc/systemd/system/pomb-update@.service",
        "/etc/systemd/system/pomb-update@.timer",
        "/usr/local/sbin/pomb-update",
    }, {})
    eq(code, 0, out)
    eq(calls, "daemon-reload\n")
end)

test("a second provision with nothing changed restarts nothing", function()
    local out, code, calls = provision({}, {})
    eq(code, 0, out)
    eq(calls, "daemon-reload\n")
    ok(out:find("restarted", 1, true) == nil, out)
end)

test(
    "provision names a channel that cannot restart and still restarts the next changed one",
    function()
        local out, code, calls = provision(
            { "/etc/pomb/stable.env", "/etc/pomb/nightly.env" },
            { "pomb-stable" }
        )
        eq(code, 1, out)
        eq(calls, "daemon-reload\ntry-restart pomb-stable\ntry-restart pomb-nightly\n")
        ok(out:find("Cannot restart pomb-stable.\n", 1, true) ~= nil, out)
        ok(out:find("restarted pomb-stable", 1, true) == nil, out)
        ok(out:find("changed: restarted pomb-nightly\n", 1, true) ~= nil, out)
        ok(out:find("reached the end", 1, true) == nil, out)
    end
)

test("a failed restart leaves an unchanged channel alone", function()
    local out, code, calls = provision({ "/etc/pomb/nightly.env" }, { "pomb-nightly" })
    eq(code, 1, out)
    eq(calls, "daemon-reload\ntry-restart pomb-nightly\n")
    ok(out:find("Cannot restart pomb-nightly.\n", 1, true) ~= nil, out)
    ok(out:find("restarted pomb-nightly", 1, true) == nil, out)
    ok(out:find("pomb-stable", 1, true) == nil, out)
end)

test("a provision after a failed restart retries it and clears the pending marker", function()
    local root = assert(fs.realpath(testenv.tempdir()))
    local _, first = provision({ "/etc/pomb/stable.env" }, { "pomb-stable" }, root)
    eq(first, 1)
    ok(fs.exists(`{root}/state/restart-pending-stable`))
    local out, code, calls = provision({}, {}, root)
    eq(code, 0, out)
    eq(calls, "daemon-reload\ntry-restart pomb-stable\n")
    ok(out:find("changed: restarted pomb-stable\n", 1, true) ~= nil, out)
    ok(not fs.exists(`{root}/state/restart-pending-stable`))
    local again_out, again_code, again_calls = provision({}, {}, root)
    eq(again_code, 0, again_out)
    eq(again_calls, "daemon-reload\n")
end)

test("a retried restart that fails again stays pending, is named and exits non-zero", function()
    local root = assert(fs.realpath(testenv.tempdir()))
    provision({ "/etc/pomb/nightly.env" }, { "pomb-nightly" }, root)
    local out, code, calls = provision({}, { "pomb-nightly" }, root)
    eq(code, 1, out)
    eq(calls, "daemon-reload\ntry-restart pomb-nightly\n")
    ok(out:find("Cannot restart pomb-nightly.\n", 1, true) ~= nil, out)
    ok(out:find("reached the end", 1, true) == nil, out)
    ok(fs.exists(`{root}/state/restart-pending-nightly`))
    ok(not fs.exists(`{root}/state/restart-pending-stable`))
    local last_out, last_code = provision({}, {}, root)
    eq(last_code, 0, last_out)
    ok(not fs.exists(`{root}/state/restart-pending-nightly`))
end)

test("put reports a changed line for a new file and none for an identical one", function()
    local root = assert(fs.realpath(testenv.tempdir()))
    local setup = setup_script()
    assert(
        fs.write(`{root}/put.sh`, `{function_of(setup, "changed")}\n{function_of(setup, "put")}`)
    )
    assert(fs.write(`{root}/src`, "content\n"))
    local out, code = os.capture({
        "bash",
        "-c",
        PUT_DRIVER,
        "driver",
        `{root}/put.sh`,
        `{root}/src`,
        `{root}/dst`,
    }, { stderr = "stdout" })
    eq(code, 0, out)
    eq(out, `changed: {root}/dst\nchanges=1\n`)
end)
