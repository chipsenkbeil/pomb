--!strict
local load = require("@lib/pomb/load")
local command = require("@dev/command")
local fs = require("@dev/fs")
local json = require("@dev/json")
local os = require("@dev/os")
local seeder = require("@lib/pomb/seeder")

local POLL_SECS = 0.2
local POLLS = 150

type Flags = {
    ---the loopback address the measured server listens on
    base_url: string,
    ---the release pomb to start
    binary: string,
    ---how many clients run at once
    clients: number,
    ---how many steps each client runs
    ops: number,
}

local function column_ids(client: seeder.Client, board: string): { string }
    local ids: { string } = {}
    for _, column in ipairs(client.get(`/api/boards/{board}/columns`)) do
        ids[#ids + 1] = assert(column.id)
    end
    return ids
end

local function add_thread(client: seeder.Client, task: string)
    local text = string.rep("x", load.THREAD_NOTE_BYTES)
    local body = json.encode({ body = text, kind = "agent" }, { order = { "body", "kind" } })
    for _ = 1, load.THREAD_NOTES do
        client.api("POST", `/api/tasks/{task}/comments`, body)
    end
end

local function seed_board(client: seeder.Client, index: number): load.Board
    local name = json.encode({ name = `Load board {index}` }, { order = { "name" } })
    local id = assert(json.decode(client.api("POST", "/api/boards", name)).id)
    local columns = column_ids(client, id)
    local done = columns[#columns]
    client.api("PATCH", `/api/columns/{done}`, '{"is_done":true}')
    local tasks: { string } = {}
    if index == 1 then
        for number = 1, load.DONE_CARDS do
            tasks[#tasks + 1] = client.mk({ name = `Done card {number}`, column_id = done })
        end
    end
    for position = 1, #columns - 1 do
        for number = 1, load.OTHER_CARDS do
            local card = { name = `Card {position}.{number}`, column_id = columns[position] }
            tasks[#tasks + 1] = client.mk(card)
        end
    end
    return { id = id, columns = columns, tasks = tasks }
end

local function seed_corpus(client: seeder.Client): load.Corpus
    local boards: { load.Board } = {}
    for index = 1, load.BOARDS do
        boards[index] = seed_board(client, index)
    end
    local first = boards[1]
    local heavy = client.mk({ name = "Long note thread", column_id = first.columns[1] })
    first.tasks[#first.tasks + 1] = heavy
    add_thread(client, heavy)
    return { boards = boards, heavy = heavy }
end

local function server_up(base: string): boolean
    local _, code =
        os.capture({ "curl", "-s", "--noproxy", "*", "-o", "/dev/null", `{base}/login` })
    return code == 0
end

local function start_server(binary: string, target: load.Target, dir: string): os.Process
    local log = `{dir}/server.log`
    local host = target.host:gsub("^%[(.*)%]$", "%1")
    local argv = {
        binary,
        "--auth",
        "none",
        "--host",
        host,
        "--port",
        tostring(target.port),
        "--database-path",
        `{dir}/load.redb`,
    }
    local base = `http://{target.host}:{target.port}`
    if server_up(base) then
        return command.die(`Something already answers at {base}, so dev load starts nothing.`)
    end
    local proc = os.spawn(argv, { stdin = "null", stdout = log, stderr = log })
    if not proc then
        return command.die(`Cannot start {binary}.`)
    end
    for _ = 1, POLLS do
        if proc:wait(0) ~= nil then
            return command.die(`The server exited at start. Its log is {log}.`)
        end
        if server_up(base) then
            return proc
        end
        os.nap(POLL_SECS)
    end
    proc:kill()
    return command.die(`The server did not come up. Its log is {log}.`)
end

local function run_clients(base: string, dir: string, plan: { { load.Request } }): { load.Sample }
    local procs: { os.Process } = {}
    for index, requests in ipairs(plan) do
        local config = `{dir}/client-{index}.conf`
        assert(fs.write(config, load.curl_config(base, requests)))
        local proc = os.spawn(
            { "curl", "-K", config },
            { stdin = "null", stdout = `{dir}/client-{index}.out`, stderr = "null" }
        )
        if not proc then
            return command.die("Cannot start curl.")
        end
        procs[index] = proc
    end
    local samples: { load.Sample } = {}
    for index, proc in ipairs(procs) do
        proc:wait()
        for _, sample in ipairs(load.parse(fs.read(`{dir}/client-{index}.out`) or "")) do
            samples[#samples + 1] = sample
        end
    end
    return samples
end

local function measure(flags: Flags, target: load.Target, binary: string, dir: string): number
    local base = `http://{target.host}:{target.port}`
    local server = start_server(binary, target, dir)
    local ok, code = pcall(function(): number
        -- Seed boards, a long Done column and a card with a long note thread
        assert(fs.write(`{dir}/jar.txt`, ""))
        local client = seeder.client(base, `{dir}/jar.txt`, { "name", "column_id" })
        local started = os.monotonic()
        local corpus = seed_corpus(client)
        command.note(`seeded in {string.format("%.1f", os.monotonic() - started)} s`)

        -- Run the clients and report
        local plan = load.schedule(corpus, flags.clients, flags.ops, 7)
        local expected = 0
        for _, requests in ipairs(plan) do
            expected += #requests
        end
        started = os.monotonic()
        local samples = run_clients(base, dir, plan)
        local wall = string.format("%.1f", os.monotonic() - started)
        command.say(`{flags.clients} clients, {#samples} of {expected} requests in {wall} s`)
        command.say(load.render(load.summarise(samples)))
        local codes = load.failure_codes(samples)
        if codes ~= "" then
            command.say(`failures by code: {codes}`)
        end
        if #samples ~= expected then
            command.note(`{expected - #samples} requests wrote no result line.`)
            return 1
        end
        return 0
    end)
    server:kill()
    server:wait(POLL_SECS * POLLS)
    if not ok then
        error(code, 0)
    end
    return code
end

return command({
    summary = "Measure Pomb request latency under parallel agent clients on a seeded corpus",
    flags = {
        {
            name = "base-url",
            kind = "string",
            default = "http://127.0.0.1:3431",
            help = "the loopback address the measured server listens on",
        },
        {
            name = "binary",
            kind = "string",
            default = "target/release/pomb",
            help = "the release pomb to start, relative to the project root",
        },
        { name = "clients", kind = "number", default = 40, help = "how many clients run at once" },
        { name = "ops", kind = "number", default = 300, help = "how many steps each client runs" },
    },
    long = [[
usage: dev load [--base-url URL] [--binary PATH] [--clients N] [--ops N]

Start a release pomb on the loopback address of URL with no sign-in, seed it
with 6 boards, 1500 cards in one Done column and one card with a 44 KB note
thread, run N clients at once, and print p50, p99 and max seconds per route.
Each client loops show, note, ls and move picks from a fixed seed, with the dev
board client limits of 30 seconds per request and 10 seconds to connect. A request
that runs out of those 30 seconds counts as a timeout, the way curl exit 28
does for dev board. The command measures only and changes no setting.

The routes are show (the card), show-comments (its notes), note, ls-board (the
board), ls-page (a page of one column's cards) and move.

The command refuses a URL that is not http://HOST:PORT with a loopback HOST, so
it never touches the live service. It runs on ci as `dev --remote load`, which
builds the release binary first.
]],
    run = function(opts: Flags, _: unknown, ctx: command.Ctx): number
        -- Refuse a base URL that is not loopback
        local target, why = load.loopback(opts.base_url)
        if not target then
            return command.die(why or "")
        end
        if opts.clients < 1 or opts.ops < 1 then
            return command.die("The clients and ops options need a number from 1 up.")
        end

        -- Find the binary
        local binary = opts.binary
        if binary:sub(1, 1) ~= "/" then
            binary = `{ctx.root}/{binary}`
        end
        if not fs.is_exec(binary) then
            return command.die(`There is no executable at {binary}. Build it with dev build.`)
        end

        -- Measure in a scratch directory and remove it again
        local dir, reason = fs.mktemp({ prefix = "dev-load", dir = true })
        if not dir then
            return command.die(reason or "")
        end
        local ok, code = pcall(measure, opts, target, binary, dir)
        fs.remove(dir, { recursive = true })
        if not ok then
            error(code, 0)
        end
        return code
    end,
})
