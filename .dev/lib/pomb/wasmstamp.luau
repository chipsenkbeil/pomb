--!strict
local fs = require("@dev/fs")
local hash = require("@dev/hash")

local M = {}

---The crate that `.dev/nix/wasm.nix` builds.
M.CRATE = "web/card-menu"

---The Nix recipe whose wasm-bindgen-cli attribute the crate's lock file must match.
M.NIX = ".dev/nix/wasm.nix"

---The crate's lock file, which names the wasm-bindgen version the build links.
M.LOCK = "web/card-menu/Cargo.lock"

---The stamp that records what the committed wasm files were built from.
M.STAMP = "static/wasm/card_menu.stamp"

---The built files, glue first, kept under `static/wasm`.
M.OUTPUTS = { "static/wasm/card_menu.js", "static/wasm/card_menu_bg.wasm" }

---Read the version of the wasm-bindgen package out of a Cargo.lock text.
---@param lock text of the crate's Cargo.lock
---@return the version, nil when the lock lists no wasm-bindgen package
function M.crate_version(lock: string): string?
    return lock:match('%[%[package%]%]\nname = "wasm%-bindgen"\nversion = "([^"]+)"')
end

---Read the version of the wasm-bindgen-cli attribute out of the Nix recipe text.
---@param nix text of `.dev/nix/wasm.nix`
---@return the version with dots, nil when the recipe names no versioned attribute
function M.cli_version(nix: string): string?
    local major, minor, patch = nix:match("wasm%-bindgen%-cli_(%d+)_(%d+)_(%d+)")
    if major == nil then
        return nil
    end
    return `{major}.{minor}.{patch}`
end

---List what is wrong with the pairing of the crate's wasm-bindgen and the Nix CLI attribute.
---@param lock text of the crate's Cargo.lock, nil when the file is missing
---@param nix text of `.dev/nix/wasm.nix`, nil when the file is missing
---@return one sentence for each problem, empty when the two versions agree
function M.pin_problems(lock: string?, nix: string?): { string }
    local problems: { string } = {}
    local crate = if lock then M.crate_version(lock) else nil
    local cli = if nix then M.cli_version(nix) else nil
    if crate == nil then
        problems[#problems + 1] =
            `The lock file {M.LOCK} is missing or lists no wasm-bindgen package.`
    end
    if cli == nil then
        problems[#problems + 1] =
            `The recipe {M.NIX} is missing or names no wasm-bindgen-cli_X_Y_Z attribute.`
    end
    if crate ~= nil and cli ~= nil and crate ~= cli then
        problems[#problems + 1] =
            `{M.LOCK} pins wasm-bindgen {crate} but {M.NIX} builds with wasm-bindgen-cli {cli}.`
    end
    return problems
end

---Write a stamp: one `sha256  path` line for each file, ordered by path.
---@param digests the sha256 of each file, by repo path
function M.render(digests: { [string]: string }): string
    local paths: { string } = {}
    for path in pairs(digests) do
        paths[#paths + 1] = path
    end
    table.sort(paths)
    local lines: { string } = {}
    for _, path in ipairs(paths) do
        lines[#lines + 1] = `{digests[path]}  {path}\n`
    end
    return table.concat(lines)
end

---Read the digests out of a stamp text.
---@param text the stamp's contents
---@return the sha256 of each file, by repo path
function M.parse(text: string): { [string]: string }
    local digests: { [string]: string } = {}
    for digest, path in text:gmatch("(%x+)  ([^\n]+)\n") do
        digests[path :: string] = digest :: string
    end
    return digests
end

---List how the files differ from what a stamp recorded.
---@param stamp the stamp's text, nil when the file is missing
---@param current the sha256 of each file now, by repo path
---@return one sentence for each file that changed, appeared or went, empty when they agree
function M.drift(stamp: string?, current: { [string]: string }): { string }
    if stamp == nil then
        return { `The stamp {M.STAMP} is missing.` }
    end
    local recorded = M.parse(stamp)
    local paths: { string } = {}
    for path in pairs(current) do
        paths[#paths + 1] = path
    end
    for path in pairs(recorded) do
        if current[path] == nil then
            paths[#paths + 1] = path
        end
    end
    table.sort(paths)
    local problems: { string } = {}
    for _, path in ipairs(paths) do
        if recorded[path] == nil then
            problems[#problems + 1] = `The file {path} is not in the stamp {M.STAMP}.`
        elseif current[path] == nil then
            problems[#problems + 1] =
                `The file {path} is in the stamp {M.STAMP} but gone from the tree.`
        elseif recorded[path] ~= current[path] then
            problems[#problems + 1] =
                `The file {path} changed since the stamp {M.STAMP} was written.`
        end
    end
    return problems
end

local function walk(root: string, dir: string, found: { string })
    local names = fs.list(`{root}/{dir}`) or {}
    for _, name in ipairs(names) do
        local path = `{dir}/{name}`
        if fs.is_dir(`{root}/{path}`) then
            if not (dir == M.CRATE and name == "target") then
                walk(root, path, found)
            end
        elseif fs.is_file(`{root}/{path}`) then
            found[#found + 1] = path
        end
    end
end

---List the files the stamp covers besides the built ones: every file of the crate except its
---`target` directory, and the Nix recipe.
---@param root absolute path of the project root
---@return repo paths in sorted order
function M.source_paths(root: string): { string }
    local found: { string } = {}
    walk(root, M.CRATE, found)
    found[#found + 1] = M.NIX
    table.sort(found)
    return found
end

---Hash files, each named by its repo path and read from `dir`.
---@param dir absolute path of the folder that holds the files
---@param paths repo paths to hash
---@return the sha256 of each file by path, nil when a file cannot be read
---@return why a file could not be read
function M.digest(dir: string, paths: { string }): ({ [string]: string }?, string?)
    local digests: { [string]: string } = {}
    for _, path in ipairs(paths) do
        local sum, why = hash.sha256_file(`{dir}/{path}`)
        if sum == nil then
            return nil, why or `Cannot read {path}.`
        end
        digests[path] = sum
    end
    return digests, nil
end

---List what is wrong with the pinned wasm-bindgen version in the tree at `root`.
---@param root absolute path of the project root
function M.pin_problems_at(root: string): { string }
    return M.pin_problems(fs.read(`{root}/{M.LOCK}`), fs.read(`{root}/{M.NIX}`))
end

---List how the sources and built files in the tree at `root` differ from their stamp.
---@param root absolute path of the project root
function M.drift_at(root: string): { string }
    local paths = M.source_paths(root)
    for _, output in ipairs(M.OUTPUTS) do
        paths[#paths + 1] = output
    end
    local digests, why = M.digest(root, paths)
    if digests == nil then
        return { why or "A stamped file cannot be read." }
    end
    return M.drift(fs.read(`{root}/{M.STAMP}`), digests)
end

return M
