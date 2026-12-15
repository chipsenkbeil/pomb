--!strict
local fs = require("@dev/fs")
local os = require("@dev/os")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local trackerids = require("@lib/pomb/trackerids")
local test, eq = testing.test, testing.eq

local function search(files: { [string]: string }): (paths: { string }) -> number
    local dir = assert(fs.realpath(testenv.tempdir()))
    for name, text in pairs(files) do
        assert(fs.write(`{dir}/{name}`, text))
    end
    return function(paths: { string }): number
        return os.run(trackerids.argv(paths), { cwd = dir })
    end
end

test("argv is the rg command with the shared pattern and the paths", function()
    eq(
        trackerids.argv({ "templates", "x.html" }),
        { "rg", "-n", "-P", [[\b(GM|KF)-[0-9]+\b]], "templates", "x.html" }
    )
end)

test("the shared command hits a file that names a tracker id", function()
    local run = search({ ["with.html"] = "<!-- see KF-609 -->\n" })
    eq(run({ "with.html" }), 0)
end)

test("the shared command misses a file with no tracker id", function()
    local run = search({ ["without.html"] = "<!-- plain comment -->\n" })
    eq(run({ "without.html" }), 1)
end)
