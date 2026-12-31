--!strict
local fs = require("@dev/fs")
local os = require("@dev/os")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local wasmstamp = require("@lib/pomb/wasmstamp")
local test, eq, ok = testing.test, testing.eq, testing.ok

os.defaults.unset = { "DEV_AGENT" }

local NIGHTLY = testkit.nightly()

local FMT_CHECK_FAILS = table.concat({
    `if [ "$1" = "+{NIGHTLY}" ] && [ "$2" = "fmt" ] && [ "$3" = "--check" ]; then`,
    [[    echo "Diff in src/main.rs" >&2]],
    "    exit 1",
    "fi",
    "exit 0",
}, "\n")

local FMT_VERSION_FAILS = table.concat({
    [[if [ "$2" = "fmt" ] && [ "$3" = "--version" ]; then]],
    "    exit 1",
    "fi",
    "exit 0",
}, "\n")

local CARD_MENU_FMT_FAILS = table.concat({
    `if [ "$1" = "+{NIGHTLY}" ] && [ "$2" = "fmt" ] && [ "$3" = "--manifest-path" ]; then`,
    [[    echo "Diff in web/card-menu" >&2]],
    "    exit 1",
    "fi",
    "exit 0",
}, "\n")

local function lint(
    words: { string },
    cargo_body: string?,
    root_dir: string?
): (string, number, string)
    local root = root_dir or testkit.project()
    assert(fs.mkdir(`{root}/bin`, { parents = true }))
    testkit.stub(`{root}/bin/cargo`, cargo_body or "exit 0")
    local argv = { "--local", "lint" }
    for _, word in ipairs(words) do
        argv[#argv + 1] = word
    end
    return testenv.command(root, argv, { env = { CI = "" } })
end

test("lint refuses a stray argument that is a flag", function()
    local _, code, err = lint({ "--bogus" })
    eq(code, 2, err)
    ok(err:find("Unknown flag --bogus.", 1, true), err)
end)

test("lint refuses a stray argument that is a word", function()
    local _, code, err = lint({ "extra" })
    eq(code, 2, err)
    ok(
        err:find("Unknown argument extra. This command takes no positional arguments.", 1, true),
        err
    )
end)

test("lint names a failed check and keeps going", function()
    local out, code, err = lint({}, FMT_CHECK_FAILS)
    eq(code, 1, err)
    ok(err:find("These checks failed: cargo fmt", 1, true), err)
    ok(out:find("> cargo fmt", 1, true), out)
    ok(out:find("> cargo clippy", 1, true), out)
end)

test("lint fails the cargo fmt check when the nightly pin file is missing", function()
    local _, code, err = lint({}, nil, testkit.project_with_pin(nil))
    eq(code, 1, err)
    ok(err:find(".dev/rust-nightly", 1, true), err)
    ok(err:find("These checks failed:.*cargo fmt"), err)
end)

test("lint fails the cargo fmt check when the nightly pin file is empty", function()
    local _, code, err = lint({}, nil, testkit.project_with_pin(" \n"))
    eq(code, 1, err)
    ok(err:find(".dev/rust-nightly", 1, true), err)
    ok(err:find("These checks failed:.*cargo fmt"), err)
end)

test("lint names the pinned nightly when its rustfmt is not installed", function()
    local root = testkit.project_with_pin("nightly-2000-01-02\n")
    local _, _, err = lint({}, FMT_VERSION_FAILS, root)
    ok(err:find("Install nightly-2000-01-02 with its rustfmt component.", 1, true), err)
end)

test("lint fails the card menu fmt check with the pinned nightly", function()
    local _, code, err = lint({}, CARD_MENU_FMT_FAILS)
    eq(code, 1, err)
    ok(err:find("These checks failed:.*card%-menu fmt"), err)
end)

test("lint fails the card menu fmt check when the nightly pin file is missing", function()
    local _, code, err = lint({}, nil, testkit.project_with_pin(nil))
    eq(code, 1, err)
    ok(err:find("These checks failed:.*card%-menu fmt"), err)
end)

local function put(root: string, path: string, text: string)
    local dir = path:match("^(.*)/[^/]*$")
    if dir then
        assert(fs.mkdir(`{root}/{dir}`, { parents = true }))
    end
    assert(fs.write(`{root}/{path}`, text))
end

local function lock_with(version: string): string
    return `[[package]]\nname = "wasm-bindgen"\nversion = "{version}"\n`
end

local function stamped(version: string): string
    local root = testkit.project()
    put(root, wasmstamp.LOCK, lock_with(version))
    put(root, "web/card-menu/src/lib.rs", "fn main() {}\n")
    put(root, wasmstamp.OUTPUTS[1], "glue\n")
    put(root, wasmstamp.OUTPUTS[2], "wasm\n")
    local paths = wasmstamp.source_paths(root)
    table.insert(paths, wasmstamp.OUTPUTS[1])
    table.insert(paths, wasmstamp.OUTPUTS[2])
    put(root, wasmstamp.STAMP, wasmstamp.render(assert(wasmstamp.digest(root, paths))))
    return root
end

test("lint fails the wasm pin when the lock and the recipe name different versions", function()
    local _, code, err = lint({}, nil, stamped("0.2.1"))
    eq(code, 1, err)
    ok(err:find("wasm-bindgen 0.2.1", 1, true), err)
    ok(err:find("These checks failed:.*wasm pin"), err)
end)

test("lint fails the wasm pin when the lock file is missing", function()
    local _, code, err = lint({})
    eq(code, 1, err)
    ok(err:find("The lock file web/card-menu/Cargo.lock is missing", 1, true), err)
end)

test("lint passes the wasm pin and the wasm stamp on a matching stamped tree", function()
    local root = stamped("0.2.129")
    local _, _, err = lint({}, nil, root)
    ok(not err:find("wasm pin", 1, true), err)
    ok(not err:find("wasm stamp", 1, true), err)
end)

test("lint fails the wasm stamp when a crate file changed after the stamp", function()
    local root = stamped("0.2.129")
    put(root, "web/card-menu/src/lib.rs", "fn changed() {}\n")
    local _, code, err = lint({}, nil, root)
    eq(code, 1, err)
    ok(err:find("The file web/card-menu/src/lib.rs changed since the stamp", 1, true), err)
    ok(err:find("These checks failed:.*wasm stamp"), err)
end)

test("lint fails a dev require bound to a name other than the last segment of its path", function()
    local root = testkit.project()
    put(
        root,
        ".ci/names.luau",
        table.concat({
            'local devos = require("@dev/os")',
            'local t: Testing = require("@dev/testing")',
            'local cmd = require("@dev/command")',
            "",
        }, "\n")
    )
    local _, code, err = lint({}, nil, root)
    eq(code, 1, err)
    ok(err:find("These checks failed:.*dev require names"), err)
    ok(
        err:find(".ci/names.luau:1: @dev/os is bound as devos. Bind it as os or dev_os", 1, true),
        err
    )
    ok(err:find(".ci/names.luau:2: @dev/testing is bound as t. Bind it as testing,", 1, true), err)
    ok(
        err:find(".ci/names.luau:3: @dev/command is bound as cmd. Bind it as command,", 1, true),
        err
    )
end)

test("lint passes a dev_os binding and a comment or string that names devos", function()
    local root = testkit.project()
    put(
        root,
        ".ci/names.luau",
        table.concat({
            'local dev_os = require("@dev/os")',
            'local check = require("@dev/board/check")',
            'local testing = require("@dev/testing")',
            '-- local devos = require("@dev/os")',
            'local note = [[local t = require("@dev/testing")]]',
            "",
        }, "\n")
    )
    local _, _, err = lint({}, nil, root)
    ok(not err:find("dev require names", 1, true), err)
end)

local function comment_of(lead: string, chars: number): string
    local fill = chars - (utf8.len(lead) or #lead) - 2
    return `{lead}{string.rep("x", fill)} y`
end

test("lint fails a Rust comment line wider than 100 columns", function()
    local root = testkit.project()
    local exact = comment_of("// ", 100)
    local wide = comment_of("    /// ", 101)
    put(root, "src/wide.rs", table.concat({ exact, wide, "" }, "\n"))
    local _, code, err = lint({}, nil, root)
    eq(code, 1, err)
    ok(err:find("These checks failed:.*comment width"), err)
    ok(err:find("src/wide.rs:2: comment wider than 100 columns, wrap it", 1, true), err)
    ok(not err:find("src/wide.rs:1:", 1, true), err)
end)

test("lint counts a multibyte Rust comment line of 100 characters as within the limit", function()
    local root = testkit.project()
    local line = comment_of("// \u{2026}", 100)
    ok(#line > 100, "the fixture line must run past 100 bytes")
    put(root, "src/ellipsis.rs", table.concat({ line, "" }, "\n"))
    local _, _, err = lint({}, nil, root)
    ok(not err:find("comment width", 1, true), err)
end)

test("lint passes a one-word Rust comment line past the limit", function()
    local root = testkit.project()
    put(root, "src/url.rs", table.concat({ `// https://{string.rep("a", 109)}`, "" }, "\n"))
    local _, _, err = lint({}, nil, root)
    ok(not err:find("comment width", 1, true), err)
end)

test("lint fails the wasm stamp when the stamp is missing", function()
    local root = stamped("0.2.129")
    assert(fs.remove(`{root}/{wasmstamp.STAMP}`))
    local _, code, err = lint({}, nil, root)
    eq(code, 1, err)
    ok(err:find("The stamp static/wasm/card_menu.stamp is missing.", 1, true), err)
end)
