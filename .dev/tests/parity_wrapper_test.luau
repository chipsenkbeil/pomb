--!strict
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local WRAPPERS = { "cardmenu", "chartexport", "finder", "overflow", "regress", "run", "suggest" }

local WORDS: { [string]: { string } } = {
    cardmenu = { "--candidate", "alpha" },
    chartexport = { "--candidate", "alpha" },
    finder = { "--candidate", "alpha" },
    overflow = { "alpha", "beta" },
    regress = { "--candidate", "alpha", "--baseline", "beta", "--out", "gamma" },
    run = { "--state", "alpha" },
    suggest = { "--state", "alpha", "--entry", "beta" },
}

local OUT_TEXT = "node-stdout-marker\n"
local ERR_TEXT = "node-stderr-marker\n"

local function wrapper(name: string, code: number): (string, number, string, string)
    local root = testkit.project()
    testenv.fake(root, "node", { code = code, out = OUT_TEXT, err = ERR_TEXT })
    local out, status, err = testenv.command(root, { "parity", name, table.unpack(WORDS[name]) })
    return root, status, err, out
end

test("parity wrappers call node with their script", function()
    for _, name in ipairs(WRAPPERS) do
        local root, _, err = wrapper(name, 0)
        local calls = testenv.calls(root, "node")
        eq(#calls, 1, `{name}: {err}`)
        local want = `{root}/.dev/parity/{name}.mjs {table.concat(WORDS[name], " ")}`
        eq(calls[1], want, name)
    end
end)

test("parity wrappers return the node exit code", function()
    for _, name in ipairs(WRAPPERS) do
        local _, failed, failed_err = wrapper(name, 4)
        eq(failed, 4, `{name}: {failed_err}`)
        local _, passed, passed_err = wrapper(name, 0)
        eq(passed, 0, `{name}: {passed_err}`)
    end
end)

test("parity wrappers pass node stdout and stderr through", function()
    for _, name in ipairs(WRAPPERS) do
        local _, _, err, out = wrapper(name, 0)
        ok(string.find(out, OUT_TEXT, 1, true) ~= nil, `{name} dropped node stdout: {out}`)
        ok(string.find(err, ERR_TEXT, 1, true) ~= nil, `{name} dropped node stderr: {err}`)
    end
end)
