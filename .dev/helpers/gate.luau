--!strict
---Run one dev gate on ci and fail unless ci tested the worktree.
---A fourth word, bounded, starts the run with priority and a job timeout of JOB_TIMEOUT_SECS.
---The timeout runs from the start of the job's command, so a hung gate ends as failed.
---Usage: dev -l gate.luau <worktree> <command> <log> [bounded].
---Exactly one new ci run must appear whose source is local@ plus the first 12 characters of
---the worktree's HEAD and, when DEV_AGENT is set, whose creator is that agent, and it must
---have passed. A refusal by ci's draining exit 12 with no new run exits 12, which the drain retry
---reads.
local command = require("@dev/command")
local os = require("@dev/os")
local fs = require("@dev/fs")
local ciruns = require("@lib/pomb/ciruns")
local vcs = require("@lib/pomb/vcs")

local JOB_TIMEOUT_SECS = 1200
local DRAINING_EXIT = 12

local words: { string } = { ... }

local function fail(...: string | number): number
    command.note(table.concat({ ... }))
    return 1
end

local wt, gate, log = words[1], words[2], words[3]
if not (wt and gate and log) or wt == "" or gate == "" or log == "" then
    return fail("usage: gate.luau <worktree> <command> <log> [bounded]")
end
local bounded = words[4] == "bounded"

local head = vcs.head(wt)
if not head then
    return fail("Could not read the HEAD commit of ", wt, ", so no ci run can be matched to it.")
end
local source = ciruns.source(head)
local agent = os.getenv("DEV_AGENT")
if agent == "" then
    agent = nil
end

local known: { [string]: boolean } = {}
for _, row in ipairs(ciruns.list(wt, source, agent)) do
    known[row.run] = true
end
fs.remove(log)
local argv = { "dev", "--remote" }
if bounded then
    for _, word in ipairs({ "--priority", "--job-timeout", tostring(JOB_TIMEOUT_SECS) }) do
        argv[#argv + 1] = word
    end
end
argv[#argv + 1] = gate
local status = os.run(argv, { cwd = wt, stdout = log, stderr = "stdout" })

local fresh: { ciruns.Row } = {}
for _, row in ipairs(ciruns.list(wt, source, agent)) do
    if not known[row.run] then
        fresh[#fresh + 1] = row
    end
end
if status == DRAINING_EXIT and #fresh == 0 then
    fail("The command dev --remote ", gate, " was refused by the ci hub in ", wt, ".")
    return DRAINING_EXIT
end
if status ~= 0 then
    local started = fresh[1]
    if #fresh == 1 and started then
        return fail(
            "The command dev --remote ",
            gate,
            " failed in ",
            wt,
            ", and its ci run ",
            started.run,
            " is ",
            started.status,
            "."
        )
    end
    return fail("The command dev --remote ", gate, " failed in ", wt, ".")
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
