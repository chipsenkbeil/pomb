--!strict
local command = require("@dev/command")
local fs = require("@dev/fs")
local os = require("@dev/os")
local seeder = require("@lib/pomb/seeder")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local test, eq, ok = testing.test, testing.eq, testing.ok

local function stub(code: number): string
    local dir = assert(fs.realpath(testenv.tempdir()))
    testenv.fake(dir, "curl", { code = code, out = '{"id":"b1"}' })
    return dir
end

local function run(
    dir: string,
    args: { [string]: string },
    seed: (client: seeder.Client) -> string
): (boolean, any, string)
    local saved = os.defaults.env
    os.defaults.env = { PATH = `{dir}/bin:{assert(os.getenv("PATH"))}` }
    local written: { string } = {}
    local say = command.say
    command.say = function(text: string)
        written[#written + 1] = text .. "\n"
    end
    local passed, result = pcall(seeder.run, args, { "name" }, seed)
    command.say = say
    os.defaults.env = saved
    return passed, result, table.concat(written)
end

test("seeder should print the board id the seed returns", function()
    local dir = stub(0)
    local args = { base_url = "http://x", cookie_jar = "jar" }
    local passed, code, out = run(dir, args, function(client: seeder.Client)
        return client.get("/api/boards").id .. client.mk({ name = "Card" })
    end)
    ok(passed, code)
    eq(code, 0)
    eq(out, "b1b1\n")
    local calls = testenv.calls(dir, "curl")
    local want = "-sS -f -X POST -b jar -H Accept: application/json"
        .. ' -H Content-Type: application/json --data-binary {"name":"Card"} http://x/api/tasks'
    eq(calls[2], want)
end)

test("seeder should return curl's code when a request is refused", function()
    local dir = stub(22)
    local args = { base_url = "http://x", cookie_jar = "jar" }
    local passed, code, out = run(dir, args, function(client: seeder.Client)
        client.api("GET", "/api/boards")
        return "never"
    end)
    ok(passed, code)
    eq(code, 22)
    eq(out, "")
end)
