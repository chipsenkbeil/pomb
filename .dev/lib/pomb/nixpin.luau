--!strict
---Compare the nixpkgs rev of the nixbuild recipe with the one homelab pins.
local json = require("@dev/json")
local os = require("@dev/os")

local M = {}

local RECIPE = ".dev/nix/pomb.nix"
local LOCK_URL =
    "https://gerrit.chip.network/projects/homelab/branches/main/files/flake.lock/content"
local FETCH_SECS = 20
local REV_LENGTH = 40
local QUIET: os.RunOpts = { stderr = "null" }

local function full_rev(text: unknown): string?
    if type(text) == "string" and #text == REV_LENGTH and not text:find("%X") then
        return text
    end
    return nil
end

local function field(value: any, key: string): any
    if type(value) ~= "table" then
        return nil
    end
    return value[key]
end

---Read the nixpkgs rev from the text of `.dev/nix/pomb.nix`.
---@param source the text of the recipe
---@return rev the 40 hex characters of its nixpkgs tarball URL, nil when there is none
function M.recipe_rev(source: string): string?
    return full_rev(source:match("nixpkgs/archive/(%x+)%.tar%.gz"))
end

---Read the locked nixpkgs rev from the text of homelab's `flake.lock`.
---@param source the text of the lock
---@return rev the rev of the node that the root nixpkgs input names, nil when there is none
function M.lock_rev(source: string): string?
    local nodes = field(json.decode(source), "nodes")
    local name = field(field(field(nodes, "root"), "inputs"), "nixpkgs")
    if type(name) ~= "string" then
        return nil
    end
    return full_rev(field(field(field(nodes, name), "locked"), "rev"))
end

local function fetch_lock(): string?
    local body, fetched =
        os.capture({ "curl", "-fsS", "--max-time", tostring(FETCH_SECS), LOCK_URL }, QUIET)
    if fetched ~= 0 then
        return nil
    end
    local text, decoded = os.capture_input({ "base64", "-d" }, body, QUIET)
    return decoded == 0 and text or nil
end

---Refuse a release whose recipe pins another nixpkgs rev than homelab does.
---
---Read the lock from homelab main on Gerrit once.
---@param recipe the text of `.dev/nix/pomb.nix` at main, nil when it cannot be read
---@return refusal nil when the revs match, else one line that names what is wrong
function M.check(recipe: string?): string?
    -- Read the recipe rev
    local have = recipe and M.recipe_rev(recipe)
    if not have then
        return `Cannot read a 40 character nixpkgs rev from {RECIPE} at main.`
    end

    -- Read the homelab pin
    local text = fetch_lock()
    if not text then
        return `Cannot fetch the homelab flake.lock from {LOCK_URL}.`
    end
    local pin = M.lock_rev(text)
    if not pin then
        return `The homelab flake.lock from {LOCK_URL} names no nixpkgs rev for its root nixpkgs input.`
    end

    -- Compare the two
    if have ~= pin then
        return `The nixpkgs rev in {RECIPE} ({have}) differs from the homelab pin ({pin}, from the flake.lock at {LOCK_URL}). Bump the rev in {RECIPE}.`
    end
    return nil
end

return M
