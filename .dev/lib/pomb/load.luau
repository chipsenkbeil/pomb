--!strict
local json = require("@dev/json")

local M = {}

---The dev board client limits a request over which exit 28 reports, in seconds.
M.REQUEST_SECONDS = 30
M.CONNECT_SECONDS = 10

---A route whose p99 passes this many seconds is named slow.
M.SLOW_SECONDS = 15

---The sizes of the seeded corpus.
M.BOARDS = 6
M.DONE_CARDS = 1500
M.OTHER_CARDS = 30
M.THREAD_NOTES = 44
M.THREAD_NOTE_BYTES = 1000

---The share of shows and notes that hit the card with the long note thread.
M.HEAVY_SHARE = 0.125

---The route name of a board export-data read.
M.EXPORT_ROUTE = "export"

---The multiple of the quiet note p99 that the loaded note p99 must pass to count as a stall.
M.STALL_FACTOR = 3

---The note p99 in seconds under which the notes never count as stalled.
M.STALL_FLOOR_SECONDS = 0.5

---The routes in the order the table prints them.
M.ROUTES = { "show", "show-comments", "note", "ls-board", "ls-page", "move" }

export type Request = {
    ---the route name the sample is counted under
    route: string,
    ---the HTTP method
    method: string,
    ---the path and query after the base URL
    path: string,
    ---the JSON body of a write
    body: string?,
}

export type Board = {
    ---the board id
    id: string,
    ---column ids in board order, the Done column last
    columns: { string },
    ---ids of the cards on the board
    tasks: { string },
}

export type Corpus = {
    ---the seeded boards
    boards: { Board },
    ---the card that holds the long note thread
    heavy: string,
}

export type Sample = {
    ---the route the request belongs to
    route: string,
    ---curl exit code, 28 when a limit ran out
    exit: number,
    ---HTTP status, 0 when none came back
    status: number,
    ---the time the request took
    seconds: number,
    ---the bytes of the response body, nil when the line carried none
    bytes: number?,
}

export type Comparison = {
    ---how many notes the run without exports wrote
    quiet_notes: number,
    ---the median note seconds without exports
    quiet_p50: number,
    ---the 99th percentile note seconds without exports
    quiet_p99: number,
    ---how many notes the run with exports wrote
    loaded_notes: number,
    ---the median note seconds while exports ran
    loaded_p50: number,
    ---the 99th percentile note seconds while exports ran
    loaded_p99: number,
    ---how many export calls answered with a status under 400
    exports: number,
    ---how many export calls failed or timed out
    export_failures: number,
    ---the median seconds of an answered export call
    export_p50: number,
    ---the slowest answered export call in seconds
    export_max: number,
    ---the mean bytes of an answered export call, rounded to a whole number
    bytes_per_call: number,
    ---whether the notes while exports ran passed the stall limit
    stalled: boolean,
}

export type Stat = {
    ---the route the numbers belong to
    route: string,
    ---how many requests finished or failed on the route
    count: number,
    ---how many ran past the request limit or hit exit 28
    timeouts: number,
    ---how many failed or got a status of 400 or more, timeouts apart
    failures: number,
    ---how many the server refused with 429, which the seconds below leave out
    limited: number,
    ---the median seconds, 0 when every request was refused with 429
    p50: number,
    ---the 99th percentile seconds
    p99: number,
    ---the slowest seconds
    max: number,
}

export type Target = {
    ---the host as written in the URL
    host: string,
    ---the TCP port
    port: number,
}

local function octet(text: string): boolean
    local value = tonumber(text)
    return value ~= nil and value <= 255 and tostring(value) == text
end

local function is_loopback(host: string): boolean
    if host == "localhost" or host == "[::1]" then
        return true
    end
    local a, b, c, d = host:match("^(%d+)%.(%d+)%.(%d+)%.(%d+)$")
    if not a then
        return false
    end
    return a == "127" and octet(b :: string) and octet(c :: string) and octet(d :: string)
end

---Read the host and port of a plain http base URL that points at this machine.
---@param url the base URL the load runs against
---@return the host and port, nil when the URL is refused
---@return the reason the URL is refused
function M.loopback(url: string): (Target?, string?)
    local host, port = url:match("^http://([^/:@%[]+):(%d+)/?$")
    if not host then
        host, port = url:match("^http://(%[[%x:]+%]):(%d+)/?$")
    end
    if not host then
        return nil, `The base URL {url} is not http://HOST:PORT.`
    end
    if not is_loopback(host) then
        return nil, `The base URL {url} is not a loopback address, so dev load never touches it.`
    end
    return { host = host, port = tonumber(port) :: number }, nil
end

---Make a deterministic generator of numbers from 0 up to but not including 1.
---@param seed the start of the sequence, a whole number from 1 up
---@return the generator
function M.rng(seed: number): () -> number
    local modulus = 2147483647
    local multiplier = 48271
    local state = seed % modulus
    if state == 0 then
        state = 1
    end
    return function(): number
        state = (state * multiplier) % modulus
        return state / modulus
    end
end

---Name the action a roll between 0 and 1 picks, by the weights of the mix.
---@param roll a number from 0 up to but not including 1
---@return show, note, ls or move
function M.action_for(roll: number): string
    local actions = {
        { name = "show", weight = 4 },
        { name = "note", weight = 2 },
        { name = "ls", weight = 2 },
        { name = "move", weight = 2 },
    }
    local total = 0
    for _, action in ipairs(actions) do
        total += action.weight
    end
    local edge = 0
    for _, action in ipairs(actions) do
        edge += action.weight
        if roll * total < edge then
            return action.name
        end
    end
    return actions[#actions].name
end

local function pick<T>(list: { T }, roll: number): T
    return list[1 + math.floor(roll * #list)]
end

local function target(corpus: Corpus, rand: () -> number): string
    if rand() < M.HEAVY_SHARE then
        return corpus.heavy
    end
    return pick(pick(corpus.boards, rand()).tasks, rand())
end

local function board_page(board: Board, column: string): string
    return `/api/boards/{board.id}/tasks?limit=50&claimed=false&column_id={column}`
end

local function note_request(id: string): Request
    local text = string.rep("The review is clean at this commit. ", 10)
    local body = json.encode({ body = text, kind = "agent" }, { order = { "body", "kind" } })
    return { route = "note", method = "POST", path = `/api/tasks/{id}/comments`, body = body }
end

---List the requests of one agent step, picked from the corpus.
---@param corpus the seeded boards
---@param rand the generator that picks the action and its targets
---@return the requests in the order the client sends them
function M.operation(corpus: Corpus, rand: () -> number): { Request }
    local action = M.action_for(rand())
    if action == "show" then
        local id = target(corpus, rand)
        return {
            { route = "show", method = "GET", path = `/api/tasks/{id}` },
            { route = "show-comments", method = "GET", path = `/api/tasks/{id}/comments` },
        }
    elseif action == "note" then
        return { note_request(target(corpus, rand)) }
    elseif action == "ls" then
        local board = pick(corpus.boards, rand())
        local column = pick(board.columns, rand())
        return {
            { route = "ls-board", method = "GET", path = `/api/boards/{board.id}` },
            { route = "ls-page", method = "GET", path = board_page(board, column) },
        }
    end
    local board = pick(corpus.boards, rand())
    local id = pick(board.tasks, rand())
    local column = pick(board.columns, rand())
    local body = json.encode(
        { column_id = column, position = 0 },
        { order = { "column_id", "position" } }
    )
    return { { route = "move", method = "POST", path = `/api/tasks/{id}/move`, body = body } }
end

---Plan what each client sends, the same plan for the same seed.
---@param corpus the seeded boards
---@param clients how many clients run in parallel
---@param ops how many agent steps each client runs
---@param seed the generator seed
---@return one request list per client
function M.schedule(corpus: Corpus, clients: number, ops: number, seed: number): { { Request } }
    local rand = M.rng(seed)
    local plan: { { Request } } = {}
    for client = 1, clients do
        local list: { Request } = {}
        for _ = 1, ops do
            for _, request in ipairs(M.operation(corpus, rand)) do
                list[#list + 1] = request
            end
        end
        plan[client] = list
    end
    return plan
end

---Plan the one client that posts notes while the export scenario runs.
---@param corpus the seeded boards, where the second board's first card takes the notes
---@param notes how many notes the client posts, one after the other
---@return the requests in the order the client sends them
function M.note_plan(corpus: Corpus, notes: number): { Request }
    local id = corpus.boards[2].tasks[1]
    local list: { Request } = {}
    for _ = 1, notes do
        list[#list + 1] = note_request(id)
    end
    return list
end

---Plan the clients that read the export-data of the first board, the one with the Done column.
---@param corpus the seeded boards
---@param exporters how many clients read at once
---@param exports how many reads each client sends, one after the other
---@return one request list per client
function M.export_plan(corpus: Corpus, exporters: number, exports: number): { { Request } }
    local path = `/api/boards/{corpus.boards[1].id}/export-data`
    local plan: { { Request } } = {}
    for client = 1, exporters do
        local list: { Request } = {}
        for _ = 1, exports do
            list[#list + 1] = { route = M.EXPORT_ROUTE, method = "GET", path = path }
        end
        plan[client] = list
    end
    return plan
end

local function quote(text: string): string
    return '"' .. text:gsub("\\", "\\\\"):gsub('"', '\\"') .. '"'
end

---Write the curl config that sends one client's requests one after the other.
---@param base the base URL of the server
---@param requests the client's requests in order
---@return the config text for `curl -K`
function M.curl_config(base: string, requests: { Request }): string
    local lines: { string } = {}
    for index, request in ipairs(requests) do
        if index > 1 then
            lines[#lines + 1] = "next"
        end
        lines[#lines + 1] = `url = {quote(base .. request.path)}`
        lines[#lines + 1] = `request = {quote(request.method)}`
        lines[#lines + 1] = 'header = "Accept: application/json"'
        if request.body then
            lines[#lines + 1] = 'header = "Content-Type: application/json"'
            lines[#lines + 1] = `data-binary = {quote(request.body)}`
        end
        lines[#lines + 1] = `max-time = {M.REQUEST_SECONDS}`
        lines[#lines + 1] = `connect-timeout = {M.CONNECT_SECONDS}`
        lines[#lines + 1] = "silent"
        lines[#lines + 1] = 'noproxy = "*"'
        lines[#lines + 1] = 'output = "/dev/null"'
        lines[#lines + 1] =
            `write-out = "{request.route} %\{exitcode} %\{http_code} %\{time_total} %\{size_download}\\n"`
    end
    return table.concat(lines, "\n") .. "\n"
end

---Read the write-out lines of the clients into samples, skipping any line that is not one.
---@param text the lines `route exit status seconds`, with the bytes after them or not
---@return the samples in the order read
function M.parse(text: string): { Sample }
    local samples: { Sample } = {}
    for line in text:gmatch("[^\n]+") do
        local route, exit, status, seconds, bytes =
            line:match("^(%S+) (%d+) (%d+) ([%d%.]+) (%d+)$")
        if not route then
            route, exit, status, seconds = line:match("^(%S+) (%d+) (%d+) ([%d%.]+)$")
        end
        if route then
            samples[#samples + 1] = {
                route = route,
                exit = tonumber(exit) :: number,
                status = tonumber(status) :: number,
                seconds = tonumber(seconds) :: number,
                bytes = if bytes then tonumber(bytes) else nil,
            }
        end
    end
    return samples
end

---Tell whether the dev board client would give up on the request with exit 28.
---@param sample the finished request
function M.timed_out(sample: Sample): boolean
    return sample.exit == 28 or sample.seconds > M.REQUEST_SECONDS
end

---Take the nearest-rank percentile of a list sorted from small to large.
---@param sorted the values in ascending order
---@param percent a number from 0 to 100
---@return the value, nil when the list is empty
function M.percentile(sorted: { number }, percent: number): number?
    local count = #sorted
    if count == 0 then
        return nil
    end
    local rank = math.ceil(percent / 100 * count)
    return sorted[math.max(1, math.min(count, rank))]
end

---Count the failed requests that were not timeouts by status or curl exit.
---@param samples the finished requests
---@return one line such as `status 429: 12, exit 7: 3`, empty when none failed
function M.failure_codes(samples: { Sample }): string
    local counts: { [string]: number } = {}
    for _, sample in ipairs(samples) do
        if not M.timed_out(sample) and (sample.exit ~= 0 or sample.status >= 400) then
            local key = if sample.exit ~= 0 then `exit {sample.exit}` else `status {sample.status}`
            counts[key] = (counts[key] or 0) + 1
        end
    end
    local keys: { string } = {}
    for key in pairs(counts) do
        keys[#keys + 1] = key
    end
    table.sort(keys)
    local parts: { string } = {}
    for _, key in ipairs(keys) do
        parts[#parts + 1] = `{key}: {counts[key]}`
    end
    return table.concat(parts, ", ")
end

---Group the samples by route and take p50, p99 and max of each.
---A 429 refusal counts as limited and is left out of the seconds.
---@param samples the finished requests
---@return one stat per route that has a sample, in table order
function M.summarise(samples: { Sample }): { Stat }
    local by_route: { [string]: { Sample } } = {}
    for _, sample in ipairs(samples) do
        local list = by_route[sample.route] or {}
        list[#list + 1] = sample
        by_route[sample.route] = list
    end
    local stats: { Stat } = {}
    for _, route in ipairs(M.ROUTES) do
        local list = by_route[route]
        if not list then
            continue
        end
        local times: { number } = {}
        local timeouts, failures, limited = 0, 0, 0
        for _, sample in ipairs(list) do
            if not M.timed_out(sample) and sample.status == 429 then
                limited += 1
                continue
            end
            times[#times + 1] = sample.seconds
            if M.timed_out(sample) then
                timeouts += 1
            elseif sample.exit ~= 0 or sample.status >= 400 then
                failures += 1
            end
        end
        table.sort(times)
        stats[#stats + 1] = {
            route = route,
            count = #list,
            timeouts = timeouts,
            failures = failures,
            limited = limited,
            p50 = M.percentile(times, 50) or 0,
            p99 = M.percentile(times, 99) or 0,
            max = times[#times] or 0,
        }
    end
    return stats
end

---Find the route with the highest p99, and the highest max among equal p99 values.
---@param stats the route stats
---@return the slowest stat, nil when there is none
function M.slowest(stats: { Stat }): Stat?
    local found: Stat? = nil
    for _, stat in ipairs(stats) do
        if
            found == nil
            or stat.p99 > found.p99
            or (stat.p99 == found.p99 and stat.max > found.max)
        then
            found = stat
        end
    end
    return found
end

---List the routes whose p99 passes the slow limit.
---@param stats the route stats
function M.slow_routes(stats: { Stat }): { string }
    local names: { string } = {}
    for _, stat in ipairs(stats) do
        if stat.p99 > M.SLOW_SECONDS then
            names[#names + 1] = stat.route
        end
    end
    return names
end

---Print the table, the slowest route and the verdict on the slow limit.
---@param stats the route stats
---@return the report text
function M.render(stats: { Stat }): string
    local lines = { "route          n  timeouts  failures  limited  p50 s    p99 s    max s" }
    for _, stat in ipairs(stats) do
        lines[#lines + 1] = string.format(
            "%-13s  %d  %d  %d  %d  %.3f  %.3f  %.3f",
            stat.route,
            stat.count,
            stat.timeouts,
            stat.failures,
            stat.limited,
            stat.p50,
            stat.p99,
            stat.max
        )
    end
    local slowest = M.slowest(stats)
    if not slowest then
        lines[#lines + 1] = "No request finished."
        return table.concat(lines, "\n")
    end
    lines[#lines + 1] = string.format("slowest route: %s, p99 %.3f s", slowest.route, slowest.p99)
    local slow = M.slow_routes(stats)
    if #slow == 0 then
        lines[#lines + 1] = `No route p99 passes {M.SLOW_SECONDS} s.`
    else
        lines[#lines + 1] = `Routes with a p99 over {M.SLOW_SECONDS} s: {table.concat(slow, ", ")}.`
    end
    return table.concat(lines, "\n")
end

local function sorted_seconds(samples: { Sample }, answered: (Sample) -> boolean): { number }
    local times: { number } = {}
    for _, sample in ipairs(samples) do
        if answered(sample) then
            times[#times + 1] = sample.seconds
        end
    end
    table.sort(times)
    return times
end

local function not_refused(sample: Sample): boolean
    return M.timed_out(sample) or sample.status ~= 429
end

local function export_answered(sample: Sample): boolean
    return sample.exit == 0 and sample.status < 400
end

---Compare the note writes with and without export-data reads, and size an export call.
---
---A 429 refusal is left out of the note seconds, and a note over the stall limit marks a stall.
---@param quiet the note samples of the run with no export
---@param loaded the note samples of the run with the exports going
---@param exports the export samples of the run with the exports going
---@return the figures for both runs and whether the notes stalled
function M.compare(quiet: { Sample }, loaded: { Sample }, exports: { Sample }): Comparison
    local quiet_times = sorted_seconds(quiet, not_refused)
    local loaded_times = sorted_seconds(loaded, not_refused)
    local export_times = sorted_seconds(exports, export_answered)
    local bytes = 0
    for _, sample in ipairs(exports) do
        if export_answered(sample) then
            bytes += sample.bytes or 0
        end
    end
    local answered = #export_times
    local quiet_p99 = M.percentile(quiet_times, 99) or 0
    local loaded_p99 = M.percentile(loaded_times, 99) or 0
    return {
        quiet_notes = #quiet_times,
        quiet_p50 = M.percentile(quiet_times, 50) or 0,
        quiet_p99 = quiet_p99,
        loaded_notes = #loaded_times,
        loaded_p50 = M.percentile(loaded_times, 50) or 0,
        loaded_p99 = loaded_p99,
        exports = answered,
        export_failures = #exports - answered,
        export_p50 = M.percentile(export_times, 50) or 0,
        export_max = export_times[answered] or 0,
        bytes_per_call = if answered > 0 then math.floor(bytes / answered + 0.5) else 0,
        stalled = loaded_p99 > math.max(quiet_p99 * M.STALL_FACTOR, M.STALL_FLOOR_SECONDS),
    }
end

---Print the note figures with and without exports, the export call figures and the stall verdict.
---@param comparison the figures from compare
---@return the report text
function M.render_comparison(comparison: Comparison): string
    local lines = {
        "notes          n  p50 s    p99 s",
        string.format(
            "no export      %d  %.3f  %.3f",
            comparison.quiet_notes,
            comparison.quiet_p50,
            comparison.quiet_p99
        ),
        string.format(
            "with export    %d  %.3f  %.3f",
            comparison.loaded_notes,
            comparison.loaded_p50,
            comparison.loaded_p99
        ),
        string.format(
            "export calls: %d answered, %d failed, p50 %.3f s, max %.3f s, %d bytes per call",
            comparison.exports,
            comparison.export_failures,
            comparison.export_p50,
            comparison.export_max,
            comparison.bytes_per_call
        ),
    }
    if comparison.stalled then
        lines[#lines + 1] = string.format(
            "Notes stall behind export-data: p99 %.3f s against %.3f s.",
            comparison.loaded_p99,
            comparison.quiet_p99
        )
    else
        lines[#lines + 1] = "Notes do not stall behind export-data."
    end
    return table.concat(lines, "\n")
end

return M
