--!strict
local command = require("@dev/command")
local dev_os = require("@dev/os")
local fs = require("@dev/fs")
local json = require("@dev/json")

local CAPTURE_DATE = "2026-09-30"
local MAX_LOGGED_MINUTES = 15 * 60
local LOG_START_HOUR = 9

type Flags = {
    ---the day the board is seeded as of, today when nil
    as_of: string?,
}

type Args = {
    ---the server to seed
    base_url: string,
    ---a curl cookie jar sent with every request
    cookie_jar: string,
    ---the fixture, the project's own when nil
    fixture_json: string?,
}

type Named = {
    ---the id the server gave it
    id: string,
    ---the name it carries
    name: string,
}

type Color = {
    ---the id the server gave it
    id: string,
    ---the label it carries
    label: string,
    ---the color value it carries
    value: string,
}

type Member = {
    ---the id the server gave it
    id: string,
    ---the username it carries
    username: string,
}

type FixtureColumn = {
    ---the column name
    name: string,
    ---the work in progress limit, falsy when none
    wip_limit: unknown,
    ---the card property settings, falsy when none
    card_properties: unknown,
}

type FixtureSubtask = {
    ---the subtask name
    name: string,
    ---whether it is done
    done: unknown,
}

type FixtureTask = {
    ---the task name
    name: string,
    ---the name of its column
    column: string,
    ---the label of its color
    color: string,
    ---the estimate, falsy when none
    estimate_hours: unknown,
    ---the due date, falsy when none
    due: string?,
    ---its labels, falsy when none
    labels: unknown,
    ---its description, falsy when none
    description: unknown,
    ---the username of its assignee, falsy when none
    assignee: string?,
    ---the name of its due target column, falsy when none
    due_target_column: string?,
    ---its subtasks
    subtasks: { FixtureSubtask }?,
    ---its comments
    comments: { string }?,
    ---the hours logged on it, falsy when none
    logged_hours: number?,
}

type Fixture = {
    ---the board name
    board_name: string,
    ---the columns in order
    columns: { FixtureColumn },
    ---the board colors
    colors: { string },
    ---the tasks in order
    tasks: { FixtureTask },
}

local function log(message: string)
    command.note(message)
end

local function truthy(value: unknown): boolean
    return value ~= nil and value ~= false and value ~= json.null
end

local function number_of(digits: string?): number
    return tonumber(digits or "") or 0
end

local function days_from_civil(year: number, month: number, day: number): number
    if month <= 2 then
        year -= 1
    end
    local era = math.floor(year / 400)
    local year_of_era = year - era * 400
    local shifted_month = if month > 2 then month - 3 else month + 9
    local day_of_year = math.floor((153 * shifted_month + 2) / 5) + day - 1
    local day_of_era = year_of_era * 365
        + math.floor(year_of_era / 4)
        - math.floor(year_of_era / 100)
        + day_of_year
    return era * 146097 + day_of_era - 719468
end

local function civil_from_days(days: number): (number, number, number)
    days += 719468
    local era = math.floor(days / 146097)
    local day_of_era = days - era * 146097
    local year_of_era = math.floor(
        (
            day_of_era
            - math.floor(day_of_era / 1460)
            + math.floor(day_of_era / 36524)
            - math.floor(day_of_era / 146096)
        ) / 365
    )
    local day_of_year = day_of_era
        - (365 * year_of_era + math.floor(year_of_era / 4) - math.floor(year_of_era / 100))
    local shifted_month = math.floor((5 * day_of_year + 2) / 153)
    local day = day_of_year - math.floor((153 * shifted_month + 2) / 5) + 1
    local month = if shifted_month < 10 then shifted_month + 3 else shifted_month - 9
    local year = year_of_era + era * 400 + (if month <= 2 then 1 else 0)
    return year, month, day
end

local function parse_date(text: string): number?
    local year, month, day = text:match("^(%d%d%d%d)-(%d%d)-(%d%d)$")
    if not year then
        return nil
    end
    local days = days_from_civil(number_of(year), number_of(month), number_of(day))
    local back_year, back_month, back_day = civil_from_days(days)
    if string.format("%04d-%02d-%02d", back_year, back_month, back_day) ~= text then
        return nil
    end
    return days
end

local function format_date(days: number): string
    return string.format("%04d-%02d-%02d", civil_from_days(days))
end

local function find_by_name(list: { Named }, name: string): Named?
    for _, item in ipairs(list) do
        if item.name == name then
            return item
        end
    end
    return nil
end

local function seed(ctx: command.Ctx, opts: Flags, args: Args): number
    -- Read the arguments
    local as_of = opts.as_of or tostring(os.date("%Y-%m-%d"))
    local base_url = args.base_url:gsub("/+$", "")
    local cookie_jar = args.cookie_jar
    local fixture_path = args.fixture_json or `{ctx.root}/.dev/golden-master-board.json`

    -- Check the date and the cookie jar
    local as_of_days = parse_date(as_of)
    if not as_of_days then
        return command.die(`--as-of must be YYYY-MM-DD, got '{as_of}'.`)
    end
    if not fs.is_file(cookie_jar) then
        return command.die(`The cookie jar is not readable: {cookie_jar}`)
    end

    -- Load and check the fixture
    local fixture_text = fs.read(fixture_path)
    if not fixture_text then
        return command.die(`The fixture is not readable: {fixture_path}`)
    end
    local decoded = json.decode(fixture_text)
    if
        type(decoded) ~= "table"
        or not truthy(decoded.board_name)
        or type(decoded.columns) ~= "table"
        or #decoded.columns == 0
        or type(decoded.tasks) ~= "table"
    then
        return command.die(`The fixture lacks board_name, columns and tasks: {fixture_path}`)
    end
    local fixture: Fixture = decoded

    -- Work out how far the fixture dates shift
    local capture_days = parse_date(CAPTURE_DATE)
    if capture_days == nil then
        return command.die(`The capture date {CAPTURE_DATE} is not YYYY-MM-DD.`)
    end
    local shift_days = as_of_days - capture_days
    log(string.format("As of %s, shifting fixture dates by %d day(s).", as_of, shift_days))

    -- Send one request with curl and decode the answer
    local function api(method: string, path: string, body: { [string]: unknown }?): any
        local argv = {
            "curl",
            "-sS",
            "-X",
            method,
            "-b",
            cookie_jar,
            "-H",
            "Accept: application/json",
            "-w",
            "\n%{http_code}",
        }
        local output: string, code: number
        if body ~= nil then
            local encoded, message = json.encode(body)
            if not encoded then
                return command.die(
                    `The request {method} {path} could not encode its body: {message}`
                )
            end
            argv[#argv + 1] = "-H"
            argv[#argv + 1] = "Content-Type: application/json"
            argv[#argv + 1] = "--data-binary"
            argv[#argv + 1] = "@-"
            argv[#argv + 1] = base_url .. path
            output, code = dev_os.capture_input(argv, encoded)
        else
            argv[#argv + 1] = base_url .. path
            output, code = dev_os.capture(argv)
        end
        if code ~= 0 then
            return command.die(`The request {method} {path} failed in curl.`)
        end
        local split = output:find("\n[^\n]*$")
        local status = if split then output:sub(split + 1) else ""
        local text = if split then output:sub(1, split - 1) else output
        if not status:match("^2%d%d$") then
            return command.die(`The request {method} {path} answered HTTP {status}. {text}`)
        end
        if method == "DELETE" or text == "" then
            return nil
        end
        local value, message = json.decode(text)
        if value == nil then
            return command.die(`The request {method} {path} answered invalid JSON. {message}`)
        end
        return value
    end

    -- Move a fixture date by the shift
    local function shift_due(value: string): string
        local day, time = value:match("^([^T]+)T?(.*)$")
        local days = parse_date(day or "")
        if not days then
            return command.die(`The fixture date '{value}' is not YYYY-MM-DD.`)
        end
        local shifted = format_date(days + shift_days)
        if time ~= nil and time ~= "" then
            return `{shifted} {time}`
        end
        return shifted
    end

    -- Create the board
    local board_name = fixture.board_name
    local board_id: string = api("POST", "/api/boards", { name = board_name }).id
    log(string.format("Created the board '%s' (%s).", board_name, board_id))

    -- Read the board's seeded columns
    local columns: { Named } = api("GET", `/api/boards/{board_id}/columns`)
    local existing_count = #columns
    if existing_count < 1 then
        return command.die("The new board has no columns.")
    end
    local column_count = #fixture.columns

    -- Rename or create each fixture column
    for i, spec in ipairs(fixture.columns) do
        local wip_limit = if truthy(spec.wip_limit) then spec.wip_limit else json.null
        if i <= existing_count then
            api("PATCH", `/api/columns/{columns[i].id}`, {
                name = spec.name,
                is_done = false,
                wip_limit = wip_limit,
            })
        else
            local body: { [string]: unknown } = { board_id = board_id, name = spec.name }
            if truthy(spec.wip_limit) then
                body.wip_limit = spec.wip_limit
            end
            api("POST", "/api/columns", body)
        end
    end

    -- Delete the spare seeded columns
    for i = column_count + 1, existing_count do
        api("DELETE", `/api/columns/{columns[i].id}`)
    end

    -- Check the column order after creation
    columns = api("GET", `/api/boards/{board_id}/columns`)
    local names: { string } = {}
    local wanted_names: { string } = {}
    for i, column in ipairs(columns) do
        names[i] = column.name
    end
    for i, spec in ipairs(fixture.columns) do
        wanted_names[i] = spec.name
    end
    if table.concat(names, "\0") ~= table.concat(wanted_names, "\0") then
        return command.die(
            `The column order does not match after creation: {table.concat(names, ", ")}`
        )
    end

    -- Set the card properties and mark the last column Done
    for _, spec in ipairs(fixture.columns) do
        if truthy(spec.card_properties) then
            local config, message = json.encode(spec.card_properties)
            if not config then
                return command.die(`The column card properties could not be encoded: {message}`)
            end
            local column = find_by_name(columns, spec.name)
            if not column then
                return command.die(`The column '{spec.name}' is missing after creation.`)
            end
            api("PATCH", `/api/columns/{column.id}`, { config_json = config })
        end
    end
    local done_column = columns[#columns].id
    local first_column = columns[1].id
    api("PATCH", `/api/columns/{done_column}`, { is_done = true })
    log(string.format("The columns are %s, and the last one is Done.", table.concat(names, " | ")))

    -- Match the fixture colors to the board palette
    local colors: { Color } = api("GET", `/api/boards/{board_id}/colors`)
    local color_map: { [string]: string } = {}
    local kept: { [string]: boolean } = {}
    local missing: { string } = {}
    for _, want in ipairs(fixture.colors) do
        local lowered = want:lower()
        local found: string? = nil
        for _, color in ipairs(colors) do
            if color.label:lower() == lowered or color.value == lowered then
                found = color.id
                break
            end
        end
        if found then
            color_map[want] = found
            kept[found] = true
        else
            missing[#missing + 1] = want
        end
    end
    if #missing > 0 then
        return command.die(
            `Fixture colors are not in the board palette: {table.concat(missing, ", ")}`
        )
    end

    -- Delete the colors the fixture lacks
    for _, color in ipairs(colors) do
        if not kept[color.id] then
            api("DELETE", `/api/boards/{board_id}/colors/{color.id}`)
        end
    end

    -- Order the colors as the fixture does
    for order, want in ipairs(fixture.colors) do
        api("PATCH", `/api/boards/{board_id}/colors/{color_map[want]}`, { sort_order = order })
    end
    log(`The palette is {table.concat(fixture.colors, ", ")}.`)

    -- Read the members
    local members: { Member } = api("GET", "/api/members")

    -- Find a member id by username
    local function member_id(username: string): string?
        for _, member in ipairs(members) do
            if member.username == username then
                return member.id
            end
        end
        if #members == 1 then
            return members[1].id
        end
        return nil
    end

    -- Set up the task seeding state
    local task_count = #fixture.tasks
    local log_date = format_date(capture_days - 1 + shift_days)
    local done_name = columns[#columns].name
    local done_position = 0

    -- Seed one fixture task
    local function seed_task(i: number, task: FixtureTask)
        -- Look up the task's column and color
        local name = task.name
        local column = find_by_name(columns, task.column)
        if not column then
            command.die(
                string.format("Task '%s' names the unknown column '%s'.", name, task.column)
            )
            return
        end
        local color_id = color_map[task.color]
        if not color_id then
            command.die(string.format("Task '%s' has a color outside the palette.", name))
            return
        end

        -- Create done tasks in the first column
        local create_column = column.id
        if task.column == done_name then
            create_column = first_column
        end

        -- Create the task
        local body: { [string]: unknown } =
            { name = name, column_id = create_column, color_id = color_id, force = true }
        if truthy(task.estimate_hours) then
            body.estimate_hours = task.estimate_hours
        end
        if task.due and truthy(task.due) then
            body.due_at = shift_due(task.due)
        end
        local task_id: string = api("POST", "/api/tasks", body).id

        -- Patch the labels, description, assignee and due target
        local patch: { [string]: unknown } =
            { labels = if truthy(task.labels) then task.labels else {} }
        if truthy(task.description) then
            patch.description = task.description
        end
        if task.assignee and truthy(task.assignee) then
            local assignee_id = member_id(task.assignee)
            if not assignee_id then
                command.die(string.format("Task '%s' has an assignee with no matching user.", name))
                return
            end
            patch.member_ids = { assignee_id }
        end
        if task.due_target_column and truthy(task.due_target_column) then
            local target = find_by_name(columns, task.due_target_column)
            if not target then
                command.die(
                    string.format(
                        "Task '%s' names the unknown due target column '%s'.",
                        name,
                        task.due_target_column
                    )
                )
                return
            end
            patch.due_target_column_id = target.id
        end
        api("PATCH", `/api/tasks/{task_id}`, patch)

        -- Add the subtasks
        for _, subtask in ipairs(task.subtasks or {}) do
            local sub_id: string =
                api("POST", `/api/tasks/{task_id}/subtasks`, { name = subtask.name }).id
            if truthy(subtask.done) then
                api("PATCH", `/api/tasks/{task_id}/subtasks/{sub_id}`, { done = true })
            end
        end

        -- Add the comments
        for _, comment in ipairs(task.comments or {}) do
            api("POST", `/api/tasks/{task_id}/comments`, { body = comment })
        end

        -- Log the task's hours as one manual entry
        local hours = if task.logged_hours and truthy(task.logged_hours)
            then task.logged_hours
            else 0
        local minutes = math.floor(hours * 60 + 0.5)
        if minutes > 0 then
            if minutes > MAX_LOGGED_MINUTES then
                command.die(
                    string.format("Task '%s' has logged_hours that do not fit in one day.", name)
                )
                return
            end
            api("POST", "/api/time/manual", {
                task_id = task_id,
                date = log_date,
                from = string.format("%02d:00", LOG_START_HOUR),
                to = string.format(
                    "%02d:%02d",
                    LOG_START_HOUR + math.floor(minutes / 60),
                    minutes % 60
                ),
            })
        end

        -- Move a done task into its column
        if create_column ~= column.id then
            api(
                "POST",
                `/api/tasks/{task_id}/move`,
                { column_id = column.id, position = done_position }
            )
            done_position += 1
        end
        log(string.format("Seeded task %d of %d, %s.", i, task_count, name))
    end

    -- Seed every task
    for i, task in ipairs(fixture.tasks) do
        seed_task(i, task)
    end

    -- Report what the API cannot reproduce and print the board id
    log("Fixture fields the API cannot reproduce exactly:")
    log("  kanbanflow_board_id, kanbanflow_url: KanbanFlow metadata, no Pomb field")
    log("  assignee: only registered users can be assigned; names map to the single admin")
    log("  board members (header avatars): no API, derived from registered users")
    log("  comments: author and timestamp are not in the fixture; posted now as the session user")
    log(
        string.format(
            "  logged_hours: the fixture has no log date; entry placed at %s %02d:00",
            log_date,
            LOG_START_HOUR
        )
    )
    log("  Done column: completion time is the seed time, not the capture time")
    command.say(board_id)
    return 0
end

return command({
    summary = "Reproduce the KanbanFlow Golden Master board on a Pomb instance",
    positional = true,
    long = [[
BASE_URL is the server, never production. COOKIE_JAR is a curl cookie jar sent with every request, which may be empty against a server without sign-in. FIXTURE_JSON defaults to .dev/golden-master-board.json.

It creates a new board and leaves existing boards alone, prints its id as the last line of standard output, and writes the progress and the fixture fields the API cannot reproduce to standard error.

The fixture was captured on 2026-09-30. Every fixture date shifts by the whole days between that day and --as-of, which defaults to today, so each task keeps its distance from today. Times of day are kept and read in the server's timezone. Pass --as-of 2026-09-30 to seed the literal dates.

The last fixture column becomes the Done column. Its tasks are created in the first column and moved in, so Pomb stamps a completion time. Columns, colors and members resolve by name from API responses, and board colors absent from the fixture palette are deleted. An assignee with no matching username falls back to the only registered user. logged_hours becomes one manual time entry starting 09:00 on the day before --as-of.
]],
    group = "Parity",
    runs_local = true,
    remote = false,
    flags = {
        {
            name = "as-of",
            kind = "string",
            help = "Day the board is seeded as of, YYYY-MM-DD, default today",
        },
    },
    args = {
        { name = "base_url", required = true, help = "The server to seed, never production" },
        {
            name = "cookie_jar",
            required = true,
            help = "A curl cookie jar sent with every request",
        },
        { name = "fixture_json", help = "The fixture, default .dev/golden-master-board.json" },
    },
    run = function(opts: Flags, args: Args, ctx: command.Ctx): number
        return seed(ctx, opts, args)
    end,
})
