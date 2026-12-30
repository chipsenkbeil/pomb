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
    ---how many clients read export-data at once
    exporters: number,
    ---how many export-data reads each exporter sends
    exports: number,
    ---how many notes the one writing client posts in each export run
    notes: number,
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
        "serve",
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
        local out = `{dir}/client-{index}.out`
        assert(fs.write(config, load.curl_config(base, requests)))
        fs.remove(out)
        local proc = os.spawn(
            { "curl", "-K", config },
            { stdin = "null", stdout = out, stderr = "null" }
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

local function measure_exports(flags: Flags, base: string, dir: string, corpus: load.Corpus): number
    -- Post the notes with no export running
    local quiet = run_clients(base, dir, { load.note_plan(corpus, flags.notes) })

    -- Post them again while the exporters read the Done board
    local plan = load.export_plan(corpus, flags.exporters, flags.exports)
    table.insert(plan, 1, load.note_plan(corpus, flags.notes))
    local loaded: { load.Sample } = {}
    local exports: { load.Sample } = {}
    local mixed = run_clients(base, dir, plan)
    for _, sample in ipairs(mixed) do
        local list = if sample.route == load.EXPORT_ROUTE then exports else loaded
        list[#list + 1] = sample
    end

    -- Report the two runs side by side
    command.say(load.render_comparison(load.compare(quiet, loaded, exports)))
    local expected = flags.notes * 2 + flags.exporters * flags.exports
    if #quiet + #mixed ~= expected then
        command.note(`{expected - #quiet - #mixed} export scenario requests wrote no result line.`)
        return 1
    end
    return 0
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
        local status = 0
        if #samples ~= expected then
            command.note(`{expected - #samples} requests wrote no result line.`)
            status = 1
        end

        -- Read export-data while one client posts notes and report both runs
        return math.max(status, measure_exports(flags, base, dir, corpus))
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
        {
            name = "exporters",
            kind = "number",
            default = 4,
            help = "how many clients read export-data at once",
        },
        {
            name = "exports",
            kind = "number",
            default = 10,
            help = "how many export-data reads each exporter sends",
        },
        {
            name = "notes",
            kind = "number",
            default = 300,
            help = "how many notes the writing client posts in each export run",
        },
    },
    long = [[
usage: dev load [--base-url URL] [--binary PATH] [--clients N] [--ops N]
                [--exporters N] [--exports N] [--notes N]

Start a release pomb on the loopback address of URL with no sign-in, seed it
with 6 boards, 1500 cards in one Done column and one card with a 44 KB note
thread, run N clients at once, and print p50, p99 and max seconds per route.
Each client loops show, note, ls and move picks from a fixed seed, with the dev
board client limits of 30 seconds per request and 10 seconds to connect. A request
that runs out of those 30 seconds counts as a timeout, the way curl exit 28
does for dev board. The command measures only and changes no setting.

The routes are show (the card), show-comments (its notes), note, ls-board (the
board), ls-page (a page of one column's cards) and move.

Then the export scenario posts N notes from one client twice, once alone and
once while the exporters each read the export-data of the Done board the given
number of times, and prints note p50 and p99 for both runs, the time and bytes
per export call, and whether the notes stalled behind the reads.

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
        local least = math.min(opts.clients, opts.ops, opts.exporters, opts.exports, opts.notes)
        if least < 1 then
            return command.die(
                "The clients, ops, exporters, exports and notes options need a number from 1 up."
            )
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
