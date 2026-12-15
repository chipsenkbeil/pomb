--!strict
---Run one dev gate on ci and fail unless ci tested the worktree.
---Usage: dev -l gate.luau <worktree> <command> <log>. Exactly one new ci run must appear whose source is local@ plus the first 12 characters of the worktree's HEAD and, when DEV_AGENT is set, whose creator is that agent, and it must have passed.
local command = require("@dev/command")
local os = require("@dev/os")
local fs = require("@dev/fs")
local json = require("@dev/json")
local vcs = require("@lib/pomb/vcs")

local words: { string } = { ... }

type Row = {
    ---the ci run id
    run: string,
    ---the repo the run tested
    repo: string,
    ---the run status
    status: string,
    ---where the run's source came from
    source: string,
    ---who started the run
    created_by: string?,
}

local function fail(...: string | number): number
    command.note(table.concat({ ... }))
    return 1
end

local function runs(wt: string, source: string, agent: string?): { Row }
    local out = os.capture({ "ci", "-C", wt, "--json", "ps", "-a", "-n", "2000" })
    local doc: { runs: { Row }? } = json.decode(out) or {}
    local rows: { Row } = {}
    for _, row in ipairs(doc.runs or {}) do
        if row.source == source and (not agent or row.created_by == agent) then
            rows[#rows + 1] = row
        end
    end
    return rows
end

local wt, gate, log = words[1], words[2], words[3]
if not (wt and gate and log) or wt == "" or gate == "" or log == "" then
    return fail("usage: gate.luau <worktree> <command> <log>")
end

local head = vcs.head(wt)
if not head then
    return fail("Could not read the HEAD commit of ", wt, ", so no ci run can be matched to it.")
end
local source = "local@" .. head:sub(1, 12)
local agent = os.getenv("DEV_AGENT")
if agent == "" then
    agent = nil
end

local known: { [string]: boolean } = {}
for _, row in ipairs(runs(wt, source, agent)) do
    known[row.run] = true
end
fs.remove(log)
local status = os.run({ "dev", "--remote", gate }, { cwd = wt, stdout = log, stderr = "stdout" })
if status ~= 0 then
    return fail("The command dev --remote ", gate, " failed in ", wt, ".")
end

local fresh: { Row } = {}
for _, row in ipairs(runs(wt, source, agent)) do
    if not known[row.run] then
        fresh[#fresh + 1] = row
    end
end
if #fresh ~= 1 then
    return fail(
        "The command dev --remote ",
        gate,
        " left ",
        #fresh,
        " new ci runs from ",
        source,
        ", where 1 was expected, so it did not test this worktree."
    )
end

local row = fresh[1]
if row.status ~= "passed" then
    return fail(
        "The ci run ",
        row.run,
        " of ",
        row.repo,
        " is ",
        row.status,
        " from ",
        row.source,
        ", and only a passed run counts."
    )
end
command.say(`{row.run} {row.repo} {row.source}`)
return 0
