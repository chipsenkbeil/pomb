--!strict
local os = require("@dev/os")
local json = require("@dev/json")

local M = {}

---The status words of a ci run that has not finished.
local UNFINISHED = { queued = true, waiting = true, launching = true, running = true }

---Report whether a ci run with `status` has not finished.
---@param status the status word that `ci ps` prints for the run
function M.unfinished(status: string): boolean
    return UNFINISHED[status] == true
end

export type Row = {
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

---Name the source of a ci run made from a local tree.
---@param head the full commit sha of the tree
function M.source(head: string): string
    return `local@{head:sub(1, 12)}`
end

---List the ci runs of a tree that came from `source`.
---@param tree the tree to ask ci about
---@param source the run source, as `source` names it
---@param agent only the runs this agent started, or nil for every run
function M.list(tree: string, source: string, agent: string?): { Row }
    local out = os.capture({ "ci", "-C", tree, "--json", "ps", "-a", "-n", "2000" })
    local doc: { runs: { Row }? } = json.decode(out) or {}
    local rows: { Row } = {}
    for _, row in ipairs(doc.runs or {}) do
        if row.source == source and (not agent or row.created_by == agent) then
            rows[#rows + 1] = row
        end
    end
    return rows
end

return M
