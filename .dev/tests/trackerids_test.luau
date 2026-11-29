--!nonstrict
-- Strict fails on untyped parameters and string? results of fs and env reads: add Luau types to the signatures and narrow the optionals, then switch to --!strict
local devos = require("@dev/os")
local fs = require("@dev/fs")
local t = require("@dev/testing")
local testenv = require("@dev/testenv")
local trackerids = require("@lib/pomb/trackerids")

local function search(files)
    local dir = assert(fs.realpath(testenv.tempdir()))
    for name, text in pairs(files) do
        assert(fs.write(dir .. "/" .. name, text))
    end
    return function(paths)
        return devos.run(trackerids.argv(paths), { cwd = dir })
    end
end

t.test("argv is the rg command with the shared pattern and the paths", function()
    t.eq(
        trackerids.argv({ "templates", "x.html" }),
        { "rg", "-n", "-P", [[\b(GM|KF)-[0-9]+\b]], "templates", "x.html" }
    )
end)

t.test("the shared command hits a file that names a tracker id", function()
    local run = search({ ["with.html"] = "<!-- see KF-609 -->\n" })
    t.eq(run({ "with.html" }), 0)
end)

t.test("the shared command misses a file with no tracker id", function()
    local run = search({ ["without.html"] = "<!-- plain comment -->\n" })
    t.eq(run({ "without.html" }), 1)
end)
