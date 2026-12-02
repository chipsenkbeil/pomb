--!nonstrict
-- Strict fails on untyped parameters and string? results of fs and env reads: add Luau types to the signatures and narrow the optionals, then switch to --!strict
local dev_command = require("@dev/command")
local json = require("@dev/json")
local seeder = require("@lib/pomb/seeder")

local ORDER = { "name", "column_id" }

local function question_body(first_column, second_column)
    local ship = `\{"label":"Ship it","column_id":"{first_column}"}`
    local review = `\{"label":"Review it first","column_id":"{second_column}"}`
    local stay = '{"label":"Leave it where it is"}'
    local why = '"recommended":2,"why":"The rollback path is untested"'
    return `\{"question":\{"text":"Ship the migration now?","choices":[{ship},{review},{stay}],{why}}}`
end

local function seed(client)
    -- Make the board with a Blocked column
    local api, get, mk = client.api, client.get, client.mk
    local board = json.decode(api("POST", "/api/boards", '{"name":"Pomb Question Test"}')).id
    local cols = get(`/api/boards/{board}/columns`)
    local todo = cols[1].id
    local review = cols[2].id
    local blocked = cols[3].id
    local done_col = cols[#cols].id
    api("PATCH", `/api/columns/{done_col}`, '{"is_done":true}')
    api("PUT", `/api/boards/{board}/config`, `\{"blocked_column_id":"{blocked}"}`)

    -- Post the question on a card and return its comment id
    local function ask(task)
        local body = question_body(done_col, review)
        return json.decode(api("POST", `/api/tasks/{task}/comments`, body)).id
    end

    -- Leave one question open, answer one with a choice and one with an Other text
    local open = mk({ name = "Open question", column_id = todo })
    ask(open)
    local answered = mk({ name = "Answered question", column_id = todo })
    local picked = ask(answered)
    api("POST", `/api/tasks/{answered}/comments/{picked}/answer`, '{"choice":2}')
    local other = mk({ name = "Other answer", column_id = todo })
    local typed = ask(other)
    api(
        "POST",
        `/api/tasks/{other}/comments/{typed}/answer`,
        '{"other":"Wait for the next release"}'
    )
    return board
end

return dev_command({
    summary = 'Seed the "Pomb Question Test" board behind the question comment regress entries',
    positional = true,
    long = [[
Seed the "Pomb Question Test" board, the small board behind the question
comment regress entries.

Prints the new board id as the last line of stdout.

Layout: the board has a Blocked column. "Open question" holds an unanswered
question for the owner with three choices, two naming a column, and a
recommendation. "Answered question" holds the same question with choice 2
picked, and "Other answer" holds it answered with an Other text.
]],
    args = {
        { name = "base_url", required = true, help = "The server to seed" },
        {
            name = "cookie_jar",
            required = true,
            help = "A curl cookie jar sent with every request",
        },
    },
    run = function(opts, args, ctx)
        return seeder.run(args, ORDER, seed)
    end,
})
