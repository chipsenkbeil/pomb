--!strict
---Read and word the stored schema version of a release.
local M = {}

---Read `SCHEMA_VERSION` from the text of `src/db.rs`.
---@param source the text of the file
---@return version the number, nil when the constant is missing
function M.version(source: string): number?
    return tonumber(source:match("pub const SCHEMA_VERSION: u64 = (%d+);"))
end

---Word the `schema:` line of the homelab request.
---@param old schema version at the last release tag, nil when unreadable
---@param new schema version at the release commit, nil when unreadable
---@return line the line without its newline
function M.line(old: number?, new: number?): string
    if not old or not new then
        return "schema: unknown"
    end
    if old == new then
        return `schema: {new} (unchanged)`
    end
    return `schema: {old} -> {new}`
end

return M
