--!strict
---The paths the ci regress job does not read.
---
---The job builds the candidate and the baseline with `dev build`, runs the `dev parity` commands
---against both and loads `.ci/jobs.lua`, so it reads the sources, the templates, the static files,
---the manifests, the `.dev` commands and modules those steps load, `.dev/parity` and the seed
---data. Every path that is not listed here counts as read, a new top-level folder included, so a
---missing entry costs a rerun and never a stale verdict. Add an entry only with the reason that
---neither `dev build`, a `dev parity` command, `.dev/parity` nor `.ci/jobs.lua` can read it.
local M = {}

type Entry = {
    ---a file path, or a folder path that ends in a slash
    path: string,
    ---why the job cannot read it
    reason: string,
}

---The paths the regress job does not read, each with its reason
local NOT_READ: { Entry } = {
    {
        path = "AGENTS.md",
        reason = "no build or parity step opens it, and the binary embeds only static/, templates/ and src/routes/docs/",
    },
    {
        path = "tests/",
        reason = "the Rust integration tests and tests/js suites run only under dev test, and a release build compiles no test target",
    },
    {
        path = ".dev/tests/",
        reason = "the Luau suites run only under dev test, and neither dev build nor a dev parity command requires one",
    },
}

---Find the entry that covers a path.
---@param path path from the repository root, with forward slashes
---@return entry the not-read entry that holds the path, nil when the job reads it
function M.entry_for(path: string): Entry?
    for _, entry in ipairs(NOT_READ) do
        local folder = entry.path:sub(-1) == "/"
        if path == entry.path or (folder and path:sub(1, #entry.path) == entry.path) then
            return entry
        end
    end
    return nil
end

---Pick the paths the job reads out of a list.
---@param paths paths from the repository root
---@return read the paths that are not on the not-read list, in their order
function M.read_paths(paths: { string }): { string }
    local read = {}
    for _, path in ipairs(paths) do
        if not M.entry_for(path) then
            table.insert(read, path)
        end
    end
    return read
end

return M
