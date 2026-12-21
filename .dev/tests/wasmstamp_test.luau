--!strict
local fs = require("@dev/fs")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local wasmstamp = require("@lib/pomb/wasmstamp")
local test, eq, ok = testing.test, testing.eq, testing.ok

local LOCK = [=[
version = 4

[[package]]
name = "wasm-bindgen"
version = "0.2.129"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "wasm-bindgen-futures"
version = "0.4.79"
]=]

local NIX = "nativeBuildInputs = [ pkgs.lld pkgs.wasm-bindgen-cli_0_2_129 pkgs.binaryen ];"

local function lock_with(version: string): string
    return (LOCK:gsub('version = "0.2.129"', `version = "{version}"`))
end

local function nix_with(attribute: string): string
    return (NIX:gsub("wasm%-bindgen%-cli_0_2_129", attribute))
end

test("the pin check should accept a lock and a recipe that name the same version", function()
    eq(wasmstamp.pin_problems(LOCK, NIX), {})
end)

test("the pin check should name both versions when they differ", function()
    local problems = wasmstamp.pin_problems(lock_with("0.2.130"), NIX)
    eq(#problems, 1)
    ok(problems[1]:find("wasm-bindgen 0.2.130", 1, true), problems[1])
    ok(problems[1]:find("wasm-bindgen-cli 0.2.129", 1, true), problems[1])

    local other = wasmstamp.pin_problems(LOCK, nix_with("wasm-bindgen-cli_0_2_130"))
    eq(#other, 1)
    ok(other[1]:find("wasm-bindgen 0.2.129", 1, true), other[1])
    ok(other[1]:find("wasm-bindgen-cli 0.2.130", 1, true), other[1])
end)

test("the pin check should fail when the lock file is missing", function()
    local problems = wasmstamp.pin_problems(nil, NIX)
    eq(#problems, 1)
    ok(problems[1]:find("Cargo.lock is missing", 1, true), problems[1])
end)

test("the pin check should fail when the lock lists no wasm-bindgen package", function()
    local without_bindgen = LOCK:gsub('name = "wasm%-bindgen"', 'name = "js-sys"')
    local problems = wasmstamp.pin_problems(without_bindgen, NIX)
    eq(#problems, 1)
    ok(problems[1]:find("lists no wasm-bindgen package", 1, true), problems[1])
end)

test("the pin check should fail when the recipe is missing", function()
    local problems = wasmstamp.pin_problems(LOCK, nil)
    eq(#problems, 1)
    ok(problems[1]:find("wasm.nix is missing", 1, true), problems[1])
end)

test("the pin check should fail when the recipe names no versioned attribute", function()
    local problems = wasmstamp.pin_problems(LOCK, nix_with("wasm-bindgen-cli"))
    eq(#problems, 1)
    ok(problems[1]:find("names no wasm-bindgen-cli_X_Y_Z attribute", 1, true), problems[1])
end)

test("the pin check should name each missing side when both are missing", function()
    eq(#wasmstamp.pin_problems(nil, nil), 2)
end)

test("the crate version should skip a package whose name only starts with wasm-bindgen", function()
    local futures_first = [=[
[[package]]
name = "wasm-bindgen-futures"
version = "0.4.79"

[[package]]
name = "wasm-bindgen"
version = "0.2.129"
]=]
    eq(wasmstamp.crate_version(futures_first), "0.2.129")
end)

test("a stamp should parse back into the digests it was rendered from", function()
    local digests = { ["b/two"] = "bb", ["a/one"] = "aa" }
    local text = wasmstamp.render(digests)
    eq(text, "aa  a/one\nbb  b/two\n")
    eq(wasmstamp.parse(text), digests)
end)

test("the drift check should name a changed, a new and a gone file and a missing stamp", function()
    local stamp = wasmstamp.render({ a = "11", b = "22", c = "33" })
    eq(wasmstamp.drift(stamp, { a = "11", b = "22", c = "33" }), {})
    eq(wasmstamp.drift(stamp, { a = "11", b = "99", c = "33" }), {
        `The file b changed since the stamp {wasmstamp.STAMP} was written.`,
    })
    eq(wasmstamp.drift(stamp, { a = "11", b = "22", c = "33", d = "44" }), {
        `The file d is not in the stamp {wasmstamp.STAMP}.`,
    })
    eq(wasmstamp.drift(stamp, { a = "11", b = "22" }), {
        `The file c is in the stamp {wasmstamp.STAMP} but gone from the tree.`,
    })
    eq(wasmstamp.drift(nil, { a = "11" }), { `The stamp {wasmstamp.STAMP} is missing.` })
end)

local function put(root: string, path: string, text: string)
    local dir = path:match("^(.*)/[^/]*$")
    if dir then
        assert(fs.mkdir(`{root}/{dir}`, { parents = true }))
    end
    assert(fs.write(`{root}/{path}`, text))
end

local function stamped_tree(): string
    local root = assert(fs.realpath(testenv.tempdir()))
    put(root, "web/card-menu/Cargo.toml", "[package]\n")
    put(root, "web/card-menu/Cargo.lock", LOCK)
    put(root, "web/card-menu/src/lib.rs", "fn main() {}\n")
    put(root, "web/card-menu/target/debug/junk", "junk\n")
    put(root, wasmstamp.NIX, NIX)
    put(root, wasmstamp.OUTPUTS[1], "glue\n")
    put(root, wasmstamp.OUTPUTS[2], "wasm\n")
    local paths = wasmstamp.source_paths(root)
    paths[#paths + 1] = wasmstamp.OUTPUTS[1]
    paths[#paths + 1] = wasmstamp.OUTPUTS[2]
    local digests = assert(wasmstamp.digest(root, paths))
    put(root, wasmstamp.STAMP, wasmstamp.render(digests))
    return root
end

test("the stamp check should pass on a tree whose files match the stamp", function()
    local root = stamped_tree()
    eq(wasmstamp.drift_at(root), {})
    fs.remove(root, { recursive = true })
end)

test("the stamp should cover the crate files and the recipe but not the target folder", function()
    local root = stamped_tree()
    eq(wasmstamp.source_paths(root), {
        ".dev/nix/wasm.nix",
        "web/card-menu/Cargo.lock",
        "web/card-menu/Cargo.toml",
        "web/card-menu/src/lib.rs",
    })
    fs.remove(root, { recursive = true })
end)

local CHANGES = {
    { path = "web/card-menu/src/lib.rs", name = "a crate file" },
    { path = "web/card-menu/Cargo.toml", name = "the crate manifest" },
    { path = "web/card-menu/Cargo.lock", name = "the crate lock file" },
    { path = wasmstamp.NIX, name = "the nix recipe" },
    { path = wasmstamp.OUTPUTS[1], name = "the glue output" },
    { path = wasmstamp.OUTPUTS[2], name = "the wasm output" },
}

for _, change in ipairs(CHANGES) do
    test(`the stamp check should fail when {change.name} changes`, function()
        local root = stamped_tree()
        assert(fs.write(`{root}/{change.path}`, "changed\n"))
        eq(wasmstamp.drift_at(root), {
            `The file {change.path} changed since the stamp {wasmstamp.STAMP} was written.`,
        })
        fs.remove(root, { recursive = true })
    end)
end

test("the stamp check should fail when a crate file is added", function()
    local root = stamped_tree()
    put(root, "web/card-menu/src/extra.rs", "fn extra() {}\n")
    eq(wasmstamp.drift_at(root), {
        `The file web/card-menu/src/extra.rs is not in the stamp {wasmstamp.STAMP}.`,
    })
    fs.remove(root, { recursive = true })
end)

test("the stamp check should fail when the stamp is missing", function()
    local root = stamped_tree()
    assert(fs.remove(`{root}/{wasmstamp.STAMP}`))
    eq(wasmstamp.drift_at(root), { `The stamp {wasmstamp.STAMP} is missing.` })
    fs.remove(root, { recursive = true })
end)

test("the stamp check should fail when a built file is missing", function()
    local root = stamped_tree()
    assert(fs.remove(`{root}/{wasmstamp.OUTPUTS[2]}`))
    local problems = wasmstamp.drift_at(root)
    eq(#problems, 1)
    ok(problems[1]:find("card_menu_bg.wasm", 1, true), problems[1])
    fs.remove(root, { recursive = true })
end)

test("the pin check at a tree should read the lock and the recipe from their paths", function()
    local root = stamped_tree()
    eq(wasmstamp.pin_problems_at(root), {})
    put(root, wasmstamp.NIX, nix_with("wasm-bindgen-cli_0_2_130"))
    eq(#wasmstamp.pin_problems_at(root), 1)
    fs.remove(root, { recursive = true })
end)
