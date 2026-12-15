--!strict
local command = require("@dev/command")
local json = require("@dev/json")
local seeder = require("@lib/pomb/seeder")

local ORDER = { "name", "column_id", "color_id", "due_at" }
local Color = {
    YELLOW = "yellow",
    GREEN = "green",
    BLUE = "blue",
    RED = "red",
    ORANGE = "orange",
    PURPLE = "purple",
    MAGENTA = "magenta",
    CYAN = "cyan",
}
local PALETTE = {
    Color.YELLOW,
    Color.GREEN,
    Color.BLUE,
    Color.RED,
    Color.ORANGE,
    Color.PURPLE,
    Color.MAGENTA,
    Color.CYAN,
}
local WANTED = {
    { "Personal To-do", json.null },
    { "Do today", json.null },
    { "In progress", 3 },
    { "Done", json.null },
}
local COLUMN_ORDER = { "board_id", "name", "wip_limit", "is_done" }

type Color = {
    ---id the server gives the color
    id: string,
    ---name shown for the color
    label: string,
}

local function color_id(colors: { Color }, label: string): string?
    for _, color in ipairs(colors) do
        if color.label:lower() == label then
            return color.id
        end
    end
    return nil
end

local function seed(client: seeder.Client): string
    -- Create the board and shape its columns
    local api, get, mk = client.api, client.get, client.mk
    local board = json.decode(api("POST", "/api/boards", '{"name":"Pomb Visual Test"}')).id
    local todo = get(`/api/boards/{assert(board)}/columns`)[1].id
    local existing = {}
    for i, col in ipairs(get(`/api/boards/{board}/columns`)) do
        existing[i] = col.id
    end
    for i, spec in ipairs(WANTED) do
        local name, limit = spec[1], spec[2]
        if existing[i] then
            local body = json.encode(
                { name = name, wip_limit = limit, is_done = false },
                { order = COLUMN_ORDER }
            )
            api("PATCH", `/api/columns/{existing[i]}`, body)
        else
            local body = json.encode(
                { board_id = board, name = name, wip_limit = limit },
                { order = COLUMN_ORDER }
            )
            api("POST", "/api/columns", body)
        end
    end
    local cols = get(`/api/boards/{board}/columns`)
    local today = cols[2].id
    local done_col = cols[#cols].id
    api("PATCH", `/api/columns/{assert(done_col)}`, '{"is_done":true}')

    -- Trim the board's colors to the palette
    local colors = get(`/api/boards/{board}/colors`)
    local keep = {}
    for _, name in ipairs(PALETTE) do
        keep[name] = true
    end
    for _, color in ipairs(colors) do
        if not keep[color.label:lower()] then
            api("DELETE", `/api/boards/{board}/colors/{assert(color.id)}`)
        end
    end
    for order, name in ipairs(PALETTE) do
        local id = assert(color_id(colors, name))
        api("PATCH", `/api/boards/{board}/colors/{id}`, `\{"sort_order":{order}}`)
    end

    -- Create the tasks
    local alpha = mk({
        name = "Task Alpha",
        column_id = todo,
        color_id = color_id(colors, Color.GREEN),
        due_at = "2026-10-02 17:00",
    })
    api("PATCH", `/api/tasks/{assert(alpha)}`, `\{"due_target_column_id":"{done_col}"}`)
    mk({ name = "Task Beta", column_id = todo, color_id = color_id(colors, Color.YELLOW) })
    mk({ name = "Task Delta", column_id = todo, color_id = color_id(colors, Color.YELLOW) })
    mk({ name = "Task Epsilon", column_id = todo, color_id = color_id(colors, Color.YELLOW) })
    local long = mk({
        name = "GM long title: Refactor the authentication middleware so it validates tokens, refreshes sessions and logs every failure for audit",
        column_id = todo,
        color_id = color_id(colors, Color.BLUE),
    })
    api(
        "PATCH",
        `/api/tasks/{assert(long)}`,
        [[{"description":"Golden master **bold** and *italic* text.\n\n- item one\n  - item two [link](https://example.com)"}]]
    )
    local created = api("POST", `/api/tasks/{long}/subtasks`, '{"name":"First subtask"}')
    local first = json.decode(created).id
    api("PATCH", `/api/tasks/{long}/subtasks/{assert(first)}`, '{"done":true}')
    api(
        "POST",
        `/api/tasks/{long}/subtasks`,
        '{"name":"Second subtask with a much longer name that should wrap onto another line in the modal"}'
    )
    api("POST", `/api/tasks/{long}/subtasks`, '{"name":"Third subtask"}')
    mk({ name = "Task Gamma", column_id = today, color_id = color_id(colors, Color.YELLOW) })
    return board
end

return command({
    summary = 'Seed the "Pomb Visual Test" board behind the KanbanFlow timer, modal and card goldens',
    positional = true,
    long = [[
Seed the "Pomb Visual Test" board, the small board behind the
KanbanFlow timer, modal and card goldens (FQhhSs1).

Prints the new board id as the last line of stdout.

Layout: Personal To-do holds Task Alpha (green, due
2026-10-02 17:00), Task Beta, Task Delta, Task Epsilon and the long-title
blue task (the modal goldens' task: markdown description, three subtasks);
Do today holds Task Gamma; In progress has WIP limit 3; Done is
the done column.
]],
    args = {
        { name = "base_url", required = true, help = "The server to seed" },
        {
            name = "cookie_jar",
            required = true,
            help = "A curl cookie jar sent with every request",
        },
    },
    run = function(_opts: unknown, args: { [string]: string }, _ctx: unknown): number
        return seeder.run(args, ORDER, seed)
    end,
})
