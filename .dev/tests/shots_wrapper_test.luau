--!strict
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local WRAPPERS = { "cardmenu", "chartexport", "finder", "overflow", "regress" }

local WORDS: { [string]: { string } } = {
    cardmenu = { "--candidate", "alpha" },
    chartexport = { "--candidate", "alpha" },
    finder = { "--candidate", "alpha" },
    overflow = { "alpha", "beta" },
    regress = { "--candidate", "alpha", "--baseline-dir", "beta", "--out", "gamma" },
}

local OUT_TEXT = "node-stdout-marker\n"
local ERR_TEXT = "node-stderr-marker\n"

local function wrapper(name: string, code: number): (string, number, string, string)
    local root = testkit.project()
    testenv.fake(root, "node", { code = code, out = OUT_TEXT, err = ERR_TEXT })
    local out, status, err = testenv.command(root, { "shots", name, table.unpack(WORDS[name]) })
    return root, status, err, out
end

test("shots wrappers call node with their script", function()
    for _, name in ipairs(WRAPPERS) do
        local root, _, err = wrapper(name, 0)
        local calls = testenv.calls(root, "node")
        eq(#calls, 1, `{name}: {err}`)
        local want = `{root}/.dev/parity/{name}.mjs {table.concat(WORDS[name], " ")}`
        eq(calls[1], want, name)
    end
end)

test("shots regress hands the expect list to node", function()
    local root = testkit.project()
    testenv.fake(root, "node", { code = 0, out = OUT_TEXT, err = ERR_TEXT })
    local words = {
        "--candidate",
        "alpha",
        "--baseline-dir",
        "beta",
        "--out",
        "gamma",
        "--expect",
        "board-01,modal-02",
    }
    local _, status, err = testenv.command(root, { "shots", "regress", table.unpack(words) })
    eq(status, 0, err)
    local calls = testenv.calls(root, "node")
    eq(#calls, 1, err)
    eq(calls[1], `{root}/.dev/parity/regress.mjs {table.concat(words, " ")}`)
end)

test("shots wrappers return the node exit code", function()
    for _, name in ipairs(WRAPPERS) do
        local _, failed, failed_err = wrapper(name, 4)
        eq(failed, 4, `{name}: {failed_err}`)
        local _, passed, passed_err = wrapper(name, 0)
        eq(passed, 0, `{name}: {passed_err}`)
    end
end)

test("shots wrappers pass node stdout and stderr through", function()
    for _, name in ipairs(WRAPPERS) do
        local _, _, err, out = wrapper(name, 0)
        ok(string.find(out, OUT_TEXT, 1, true) ~= nil, `{name} dropped node stdout: {out}`)
        ok(string.find(err, ERR_TEXT, 1, true) ~= nil, `{name} dropped node stderr: {err}`)
    end
end)
