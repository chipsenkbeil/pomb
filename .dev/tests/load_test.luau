--!strict
local load = require("@lib/pomb/load")
local fs = require("@dev/fs")
local os = require("@dev/os")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local CORPUS: load.Corpus = {
    boards = {
        { id = "b1", columns = { "c1", "c2" }, tasks = { "t1", "t2", "t3" } },
        { id = "b2", columns = { "c3", "c4" }, tasks = { "t4", "t5" } },
    },
    heavy = "t1",
}

local function sample(route: string, seconds: number, exit: number?, status: number?): load.Sample
    return { route = route, exit = exit or 0, status = status or 200, seconds = seconds }
end

local function paths(plan: { { load.Request } }): string
    local all: { string } = {}
    for _, requests in ipairs(plan) do
        for _, request in ipairs(requests) do
            all[#all + 1] = request.path
        end
    end
    return table.concat(all, " ")
end

local function refuses(url: string, sentence: string)
    local target, why = load.loopback(url)
    eq(target, nil)
    local reason = assert(why)
    ok(reason:find(sentence, 1, true) ~= nil, reason)
end

local function load_command(
    words: { string },
    prepare: ((root: string) -> ())?
): (number, string, string)
    local root = testkit.project()
    assert(fs.mkdir(`{root}/bin`, { parents = true }))
    testenv.fake(root, "curl", { code = 0 })
    if prepare then
        prepare(root)
    end
    local all = { "load" }
    for _, word in ipairs(words) do
        all[#all + 1] = word
    end
    local _, code, err = testenv.command(root, all, { env = {} })
    return code, err, root
end

test("loopback takes the addresses of this machine with a port", function()
    eq(load.loopback("http://127.0.0.1:3431"), { host = "127.0.0.1", port = 3431 })
    eq(load.loopback("http://127.8.9.10:80/"), { host = "127.8.9.10", port = 80 })
    eq(load.loopback("http://localhost:8080"), { host = "localhost", port = 8080 })
    eq(load.loopback("http://[::1]:9"), { host = "[::1]", port = 9 })
end)

test("loopback refuses an address that is not this machine", function()
    refuses("https://pomb.chip.network:443", "is not http://HOST:PORT")
    refuses("http://pomb.chip.network:3000", "not a loopback address")
    refuses("http://10.0.0.5:3000", "not a loopback address")
    refuses("http://0.0.0.0:3000", "not a loopback address")
    refuses("http://127.0.0.256:3000", "not a loopback address")
    refuses("http://0127.0.0.1:3000", "not a loopback address")
    refuses("http://127.00.0.1:3000", "not a loopback address")
    refuses("http://127.0.0.1.example.com:3000", "not a loopback address")
end)

test("loopback refuses a URL with no port, a path, or a user name", function()
    refuses("http://127.0.0.1", "is not http://HOST:PORT")
    refuses("http://127.0.0.1:3000/api", "is not http://HOST:PORT")
    refuses("http://127.0.0.1:3000@pomb.chip.network:80", "is not http://HOST:PORT")
    refuses("http://user@127.0.0.1:3000", "is not http://HOST:PORT")
end)

test("dev load refuses a base URL that is not loopback and starts nothing", function()
    local code, err, root = load_command({ "--base-url", "http://pomb.chip.network:3000" })
    eq(code, 1)
    ok(err:find("not a loopback address", 1, true), err)
    ok(not fs.exists(`{root}/bin/curl.log`), "dev load ran curl against a refused URL")
end)

test("dev load refuses no client and no step", function()
    local code, err = load_command({ "--clients", "0" })
    eq(code, 1)
    ok(err:find("number from 1 up", 1, true), err)
    code, err = load_command({ "--ops", "0" })
    eq(code, 1)
    ok(err:find("number from 1 up", 1, true), err)
    for _, flag in ipairs({ "--exporters", "--exports", "--notes" }) do
        code, err = load_command({ flag, "0" })
        eq(code, 1)
        ok(err:find("number from 1 up", 1, true), `{flag}: {err}`)
    end
end)

test("dev load refuses an address where something already answers", function()
    local code, err, root = load_command({ "--binary", "bin/pomb" }, function(dir: string)
        testkit.stub(`{dir}/bin/pomb`, `echo started >>"{dir}/started"`)
    end)
    eq(code, 1)
    ok(err:find("already answers", 1, true), err)
    ok(not fs.exists(`{root}/started`), "dev load started the binary over a live server")
end)

test("dev load refuses a binary that is not there", function()
    local code, err = load_command({})
    eq(code, 1)
    ok(err:find("There is no executable at", 1, true), err)
end)

test("rng repeats for one seed and stays under one", function()
    local a, b = load.rng(7), load.rng(7)
    for _ = 1, 1000 do
        local value = a()
        eq(value, b())
        ok(value >= 0 and value < 1, `rng gave {value}`)
    end
    eq(load.rng(0)(), load.rng(1)())
end)

test("percentile of no sample is nil", function()
    eq(load.percentile({}, 50), nil)
    eq(load.percentile({}, 99), nil)
end)

test("percentile of one sample is that sample", function()
    eq(load.percentile({ 4.5 }, 0), 4.5)
    eq(load.percentile({ 4.5 }, 50), 4.5)
    eq(load.percentile({ 4.5 }, 99), 4.5)
end)

test("percentile takes the nearest rank, and ties keep their value", function()
    local hundred: { number } = {}
    for value = 1, 100 do
        hundred[value] = value
    end
    eq(load.percentile(hundred, 50), 50)
    eq(load.percentile(hundred, 99), 99)
    eq(load.percentile(hundred, 100), 100)
    eq(load.percentile({ 1, 2 }, 50), 1)
    eq(load.percentile({ 1, 2, 3 }, 50), 2)
    eq(load.percentile({ 2, 2, 2, 9 }, 50), 2)
    eq(load.percentile({ 2, 2, 2, 9 }, 99), 9)
end)

test("summarise of no sample has no route", function()
    eq(load.summarise({}), {})
    eq(load.slowest({}), nil)
    eq(load.slow_routes({}), {})
    eq(
        load.render({}),
        "route          n  timeouts  failures  limited  p50 s    p99 s    max s\nNo request finished."
    )
end)

test("summarise of one sample reports it as p50, p99 and max", function()
    eq(load.summarise({ sample("note", 0.25) }), {
        {
            route = "note",
            count = 1,
            timeouts = 0,
            failures = 0,
            limited = 0,
            p50 = 0.25,
            p99 = 0.25,
            max = 0.25,
        },
    })
end)

test("summarise counts a request over 30 s as a timeout, as curl exit 28 does", function()
    local stats = load.summarise({
        sample("show", 30),
        sample("show", 30.001),
        sample("show", 30, 28, 0),
        sample("show", 1, 28, 0),
    })
    eq(stats[1].count, 4)
    eq(stats[1].timeouts, 3)
    eq(stats[1].failures, 0)
    eq(stats[1].max, 30.001)
end)

test("summarise counts a refused or error request as a failure, not a timeout", function()
    local stats = load.summarise({
        sample("move", 0.1, 0, 409),
        sample("move", 0, 7, 0),
        sample("move", 0.1),
    })
    eq(stats[1].timeouts, 0)
    eq(stats[1].failures, 2)
end)

test("summarise leaves a 429 refusal out of the seconds and counts it as limited", function()
    local stats = load.summarise({
        sample("note", 2),
        sample("note", 0.001, 0, 429),
        sample("note", 0.001, 0, 429),
    })
    eq(stats[1].count, 3)
    eq(stats[1].limited, 2)
    eq(stats[1].failures, 0)
    eq({ stats[1].p50, stats[1].p99, stats[1].max }, { 2, 2, 2 })
    local refused = load.summarise({ sample("note", 0.001, 0, 429) })
    eq({ refused[1].limited, refused[1].p99 }, { 1, 0 })
end)

test("failure codes count each status and curl exit apart from timeouts", function()
    eq(load.failure_codes({}), "")
    eq(load.failure_codes({ sample("show", 1), sample("show", 31, 28, 0) }), "")
    local codes = load.failure_codes({
        sample("move", 0.1, 0, 429),
        sample("move", 0.1, 0, 429),
        sample("note", 0, 7, 0),
        sample("note", 0.2, 0, 409),
    })
    eq(codes, "exit 7: 1, status 409: 1, status 429: 2")
end)

test("summarise lists the routes in table order", function()
    local stats = load.summarise({ sample("move", 1), sample("show", 2), sample("ls-page", 3) })
    eq({ stats[1].route, stats[2].route, stats[3].route }, { "show", "ls-page", "move" })
end)

test("the slowest route is the highest p99, then the highest max", function()
    local stats = load.summarise({
        sample("show", 1),
        sample("note", 3),
        sample("move", 3),
        sample("move", 3),
    })
    eq(assert(load.slowest(stats)).route, "note")
    local tied = load.summarise({ sample("show", 2), sample("note", 2), sample("note", 2) })
    eq(assert(load.slowest(tied)).route, "show")
end)

test("equal p99 values give the route with the higher max", function()
    local samples: { load.Sample } = {}
    for _ = 1, 100 do
        samples[#samples + 1] = sample("show", 1)
        samples[#samples + 1] = sample("note", 1)
    end
    samples[#samples + 1] = sample("show", 5)
    samples[#samples + 1] = sample("note", 9)
    local stats = load.summarise(samples)
    eq({ stats[1].p99, stats[2].p99 }, { 1, 1 })
    eq(assert(load.slowest(stats)).route, "note")
end)

test("render says no route passes 15 s when every p99 is under it", function()
    local text = load.render(load.summarise({ sample("show", 15), sample("note", 0.5) }))
    ok(text:find("slowest route: show, p99 15.000 s", 1, true), text)
    ok(text:find("No route p99 passes 15 s.", 1, true), text)
end)

test("render names each route whose p99 passes 15 s", function()
    local text = load.render(load.summarise({ sample("show", 15.5), sample("move", 20) }))
    ok(text:find("slowest route: move, p99 20.000 s", 1, true), text)
    ok(text:find("Routes with a p99 over 15 s: show, move.", 1, true), text)
end)

test("parse reads the write-out lines and skips any other line", function()
    local text = "show 0 200 0.012\nnote 28 000 30.001\nnoise\nmove 0 409 x\n\nls-page 0 200 1.5\n"
    eq(load.parse(text), {
        sample("show", 0.012),
        sample("note", 30.001, 28, 0),
        sample("ls-page", 1.5),
    })
end)

test("parse reads the bytes after the seconds when a line has them", function()
    local samples = load.parse("export 0 200 1.25 7900000\nshow 0 200 0.5\n")
    eq(samples[1].bytes, 7900000)
    eq(samples[2].bytes, nil)
end)

local function export_sample(seconds: number, bytes: number, status: number?): load.Sample
    return {
        route = load.EXPORT_ROUTE,
        exit = 0,
        status = status or 200,
        seconds = seconds,
        bytes = bytes,
    }
end

test("compare of no export reports no stall and no bytes", function()
    local notes = { sample("note", 0.1), sample("note", 0.2) }
    local figures = load.compare(notes, notes, {})
    eq({ figures.quiet_notes, figures.quiet_p50, figures.quiet_p99 }, { 2, 0.1, 0.2 })
    eq({ figures.loaded_notes, figures.loaded_p50, figures.loaded_p99 }, { 2, 0.1, 0.2 })
    eq({ figures.exports, figures.export_failures, figures.bytes_per_call }, { 0, 0, 0 })
    eq({ figures.export_p50, figures.export_max }, { 0, 0 })
    eq(figures.stalled, false)
end)

test("compare of one export gives its time and bytes and no stall for a small slowdown", function()
    local figures = load.compare(
        { sample("note", 0.1) },
        { sample("note", 0.3) },
        { export_sample(1.5, 7900000) }
    )
    eq({ figures.exports, figures.export_p50, figures.export_max }, { 1, 1.5, 1.5 })
    eq(figures.bytes_per_call, 7900000)
    eq(figures.stalled, false)
end)

test("compare averages the bytes of answered exports and counts a failed one apart", function()
    local figures = load.compare({}, {}, {
        export_sample(1, 100),
        export_sample(3, 201),
        export_sample(0.1, 5, 500),
        sample(load.EXPORT_ROUTE, 30, 28, 0),
    })
    eq({ figures.exports, figures.export_failures }, { 2, 2 })
    eq(figures.bytes_per_call, 151)
    eq({ figures.export_p50, figures.export_max }, { 1, 3 })
end)

test("compare calls the notes stalled when the p99 passes the factor and the floor", function()
    local quiet = { sample("note", 0.1) }
    local stalled = load.compare(quiet, { sample("note", 0.1), sample("note", 20) }, {})
    eq(stalled.stalled, true)
    eq(stalled.loaded_p99, 20)
    eq(load.compare(quiet, { sample("note", 0.3) }, {}).stalled, false)
    eq(load.compare(quiet, { sample("note", 0.6) }, {}).stalled, true)
    eq(load.compare({ sample("note", 1) }, { sample("note", 2.9) }, {}).stalled, false)
    eq(load.compare({ sample("note", 1) }, { sample("note", 3.1) }, {}).stalled, true)
end)

test("compare leaves a 429 refusal out of the note seconds", function()
    local figures = load.compare(
        { sample("note", 0.1) },
        { sample("note", 0.1), sample("note", 0.001, 0, 429) },
        {}
    )
    eq(figures.loaded_notes, 1)
    eq(figures.stalled, false)
end)

test("the comparison report names both runs and the stall verdict", function()
    local quiet = { sample("note", 0.1) }
    local text = load.render_comparison(
        load.compare(quiet, { sample("note", 0.1) }, { export_sample(1.5, 7900000) })
    )
    ok(text:find("no export      1  0.100  0.100", 1, true), text)
    ok(text:find("with export    1  0.100  0.100", 1, true), text)
    ok(text:find("1 answered, 0 failed, p50 1.500 s, max 1.500 s, 7900000 bytes", 1, true), text)
    ok(text:find("Notes do not stall behind export-data.", 1, true), text)
    local slow = load.render_comparison(load.compare(quiet, { sample("note", 20) }, {}))
    ok(slow:find("Notes stall behind export-data: p99 20.000 s against 0.100 s.", 1, true), slow)
end)

test("the export plans send notes to one card and reads to the Done board", function()
    local notes = load.note_plan(CORPUS, 3)
    eq(#notes, 3)
    for _, request in ipairs(notes) do
        eq(
            { request.route, request.method, request.path },
            { "note", "POST", "/api/tasks/t4/comments" }
        )
        ok(request.body ~= nil, "a note has no body")
    end
    local plan = load.export_plan(CORPUS, 2, 3)
    eq(#plan, 2)
    for _, requests in ipairs(plan) do
        eq(#requests, 3)
        for _, request in ipairs(requests) do
            eq(
                { request.route, request.method, request.path, request.body },
                { load.EXPORT_ROUTE, "GET", "/api/boards/b1/export-data", nil }
            )
        end
    end
end)

test("the action roll follows the weights of the mix", function()
    eq(load.action_for(0), "show")
    eq(load.action_for(0.399), "show")
    eq(load.action_for(0.4), "note")
    eq(load.action_for(0.599), "note")
    eq(load.action_for(0.6), "ls")
    eq(load.action_for(0.799), "ls")
    eq(load.action_for(0.8), "move")
    eq(load.action_for(0.999999), "move")
end)

test("a seeded run of rolls lands near the weights of the mix", function()
    local rand = load.rng(11)
    local counts: { [string]: number } = { show = 0, note = 0, ls = 0, move = 0 }
    local rolls = 10000
    for _ = 1, rolls do
        local action = load.action_for(rand())
        counts[action] += 1
    end
    local shares: { [string]: number } = { show = 0.4, note = 0.2, ls = 0.2, move = 0.2 }
    for action, share in pairs(shares) do
        local count = counts[action]
        ok(math.abs(count / rolls - share) < 0.03, `{action} got {count}`)
    end
end)

test("schedule makes one list per client and the same plan for the same seed", function()
    local plan = load.schedule(CORPUS, 40, 5, 3)
    eq(#plan, 40)
    for _, requests in ipairs(plan) do
        ok(#requests >= 5 and #requests <= 10, `a client has {#requests} requests`)
    end
    eq(load.schedule(CORPUS, 40, 5, 3), plan)
    ok(paths(load.schedule(CORPUS, 40, 5, 4)) ~= paths(plan), "another seed gave the same plan")
end)

test("schedule of no client or no step is empty", function()
    eq(load.schedule(CORPUS, 0, 5, 3), {})
    eq(load.schedule(CORPUS, 2, 0, 3), { {}, {} })
end)

test("each step sends its requests against ids of the corpus", function()
    local known: { [string]: boolean } = {}
    for _, board in ipairs(CORPUS.boards) do
        known[board.id] = true
        for _, id in ipairs(board.columns) do
            known[id] = true
        end
        for _, id in ipairs(board.tasks) do
            known[id] = true
        end
    end
    local routes: { [string]: number } = {}
    for _, requests in ipairs(load.schedule(CORPUS, 10, 40, 5)) do
        for _, request in ipairs(requests) do
            routes[request.route] = (routes[request.route] or 0) + 1
            local id = request.path:match("^/api/tasks/([^/]+)")
                or request.path:match("^/api/boards/([^/?]+)")
            ok(id ~= nil and known[id], `{request.path} names an id outside the corpus`)
            eq(request.body ~= nil, request.method == "POST")
        end
    end
    for _, route in ipairs(load.ROUTES) do
        ok((routes[route] or 0) > 0, `no {route} request in the plan`)
    end
    eq(routes.show, routes["show-comments"])
    eq(routes["ls-board"], routes["ls-page"])
end)

test(
    "curl config sends each request with the client limits and its route in the write-out",
    function()
        local config = load.curl_config("http://127.0.0.1:1", {
            { route = "show", method = "GET", path = "/api/tasks/t1" },
            {
                route = "note",
                method = "POST",
                path = "/api/tasks/t1/comments",
                body = '{"body":"a\\"b"}',
            },
        })
        local first, second = config:match("^(.-)\nnext\n(.*)$")
        assert(first and second, config)
        ok(first:find('url = "http://127.0.0.1:1/api/tasks/t1"', 1, true), first)
        ok(first:find("max-time = 30", 1, true), first)
        ok(first:find("connect-timeout = 10", 1, true), first)
        ok(first:find('noproxy = "*"', 1, true), first)
        ok(not first:find("data-binary", 1, true), first)
        ok(second:find('data-binary = "{\\"body\\":\\"a\\\\\\"b\\"}"', 1, true), second)
        ok(second:find("max-time = 30", 1, true), second)
    end
)

test("curl runs the config and prints one line per request that parse reads", function()
    local dir = assert(fs.realpath(testenv.tempdir()))
    local requests: { load.Request } = {
        { route = "show", method = "GET", path = "/api/tasks/t1" },
        {
            route = "move",
            method = "POST",
            path = "/api/tasks/t1/move",
            body = '{"column_id":"c1","position":0}',
        },
    }
    assert(fs.write(`{dir}/client.conf`, load.curl_config("http://127.0.0.1:1", requests)))
    local out = os.capture({ "curl", "-K", `{dir}/client.conf` })
    local samples = load.parse(out)
    eq(#samples, 2)
    eq({ samples[1].route, samples[1].exit, samples[1].status }, { "show", 7, 0 })
    eq({ samples[2].route, samples[2].exit, samples[2].status }, { "move", 7, 0 })
    eq({ samples[1].bytes, samples[2].bytes }, { 0, 0 })
end)
