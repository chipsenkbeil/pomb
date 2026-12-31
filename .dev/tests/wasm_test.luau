--!strict
local fs = require("@dev/fs")
local gitenv = require("@lib/pomb/gitenv")
local hash = require("@dev/hash")
local jjenv = require("@lib/pomb/jjenv")
local os = require("@dev/os")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local wasmstamp = require("@lib/pomb/wasmstamp")
local eq, ok = testing.eq, testing.ok

os.defaults.env = gitenv.env
os.defaults.unset = { "DEV_AGENT" }

local case = jjenv.case
local git = gitenv.git

local LIB = "fn main() {}\n"
local GLUE = "built glue\n"
local WASM = "built wasm\n"

local STUB_CI = [[
case "$1" in
-C)
    cd "$2" || exit 2
    echo "$@" >'@dir@/args'
    echo "$DEV_AGENT" >'@dir@/agent'
    pwd -P >'@dir@/where'
    if [ -e '@dir@/edit' ]; then echo changed >'@dir@/work/web/card-menu/src/lib.rs'; fi
    echo "run 9"
    if [ -e '@dir@/fail' ]; then exit 1; fi
    exit 0
    ;;
ps)
    if [ -e '@dir@/no_artifacts' ]; then exit 0; fi
    echo "  card_menu.js  1 KiB"
    echo "  card_menu_bg.wasm  1 KiB"
    exit 0
    ;;
cp)
    name=${2#*:}
    case "$name" in
    card_menu.js) printf 'built glue\n' >"$3/$name" ;;
    card_menu_bg.wasm) printf 'built wasm\n' >"$3/$name" ;;
    esac
    exit 0
    ;;
esac
exit 3
]]

type Fixture = {
    ---the temporary folder that holds the work tree
    dir: string,
    ---the git work tree that runs this checkout's `.dev`
    work: string,
}

local function fixture(kind: jjenv.Kind): Fixture
    local dir = assert(fs.realpath(testenv.tempdir()))
    local work = dir .. "/work"
    assert(fs.mkdir(`{work}/web/card-menu/src`, { parents = true }))
    git(work, "init", "-q")
    testkit.project(work)
    assert(fs.write(`{work}/web/card-menu/Cargo.toml`, "[package]\n"))
    assert(fs.write(`{work}/web/card-menu/Cargo.lock`, "version = 4\n"))
    assert(fs.write(`{work}/web/card-menu/src/lib.rs`, LIB))
    git(work, "add", "web")
    git(work, "commit", "-q", "-m", "base")
    assert(fs.mkdir(work .. "/bin"))
    testkit.stub(work .. "/bin/ci", (STUB_CI:gsub("@dir@", dir)))
    if kind == jjenv.Kind.JJ then
        jjenv.install(work)
    end
    return { dir = dir, work = work }
end

local function committed(fix: Fixture)
    local _, code, err = testenv.command(fix.work, { "wasm" })
    eq(code, 0, err)
end

case("wasm writes the three files from the ci build", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = testenv.command(fix.work, { "wasm" })
    eq(code, 0, err)
    eq(fs.read(`{fix.work}/static/wasm/card_menu.js`), GLUE)
    eq(fs.read(`{fix.work}/static/wasm/card_menu_bg.wasm`), WASM)
    ok(err:find("run: 9\n", 1, true), err)
    ok((assert(fs.read(fix.dir .. "/args")):find("run wasm --tree local --job wasm -f", 1, true)))
    eq(fs.read(fix.dir .. "/agent"), "pomb/wasm\n")
end)

case("wasm stamps the crate files, the recipe and both built files", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    committed(fix)
    local stamp = wasmstamp.parse(assert(fs.read(`{fix.work}/{wasmstamp.STAMP}`)))
    eq(stamp["web/card-menu/src/lib.rs"], hash.sha256(LIB))
    eq(stamp[wasmstamp.OUTPUTS[1]], hash.sha256(GLUE))
    eq(stamp[wasmstamp.OUTPUTS[2]], hash.sha256(WASM))
    eq(stamp[wasmstamp.NIX], assert(hash.sha256_file(`{fix.work}/{wasmstamp.NIX}`)))
    eq(wasmstamp.drift_at(fix.work), {})
end)

case(
    "wasm stamps the sources that were built, not an edit made while ci ran",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        assert(fs.write(fix.dir .. "/edit", ""))
        committed(fix)
        local stamp = wasmstamp.parse(assert(fs.read(`{fix.work}/{wasmstamp.STAMP}`)))
        eq(stamp["web/card-menu/src/lib.rs"], hash.sha256(LIB))
        eq(fs.read(`{fix.work}/web/card-menu/src/lib.rs`), "changed\n")
        ok(#wasmstamp.drift_at(fix.work) > 0)
    end
)

case("wasm --check passes on the files a build wrote", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    committed(fix)
    local _, code, err = testenv.command(fix.work, { "wasm", "--check" })
    eq(code, 0, err)
end)

case(
    "wasm --check names a committed file that differs and writes nothing",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        committed(fix)
        assert(fs.write(`{fix.work}/static/wasm/card_menu.js`, "old glue\n"))
        local _, code, err = testenv.command(fix.work, { "wasm", "--check" })
        eq(code, 1, err)
        ok(err:find("static/wasm/card_menu.js differs from the ci build.", 1, true), err)
        ok(not err:find("card_menu_bg.wasm differs", 1, true), err)
        eq(fs.read(`{fix.work}/static/wasm/card_menu.js`), "old glue\n")
    end
)

case("wasm --check fails when a crate file changed since the stamp", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    committed(fix)
    assert(fs.write(`{fix.work}/web/card-menu/src/lib.rs`, "fn changed() {}\n"))
    local _, code, err = testenv.command(fix.work, { "wasm", "--check" })
    eq(code, 1, err)
    ok(err:find("static/wasm/card_menu.stamp differs from the ci build.", 1, true), err)
end)

case("wasm --check fails when no file is committed yet", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    local _, code, err = testenv.command(fix.work, { "wasm", "--check" })
    eq(code, 1, err)
    ok(err:find("static/wasm/card_menu.js differs from the ci build.", 1, true), err)
    ok(not fs.exists(`{fix.work}/static/wasm`))
end)

case("wasm writes nothing when the ci job fails", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    assert(fs.write(fix.dir .. "/fail", ""))
    local _, code = testenv.command(fix.work, { "wasm" })
    ok(code ~= 0)
    ok(not fs.exists(`{fix.work}/static/wasm`))
end)

case("wasm fails when the job leaves no artifact", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    assert(fs.write(fix.dir .. "/no_artifacts", ""))
    local _, code, err = testenv.command(fix.work, { "wasm" })
    eq(code, 1, err)
    ok(err:find("The wasm job left no card_menu.js", 1, true), err)
    ok(not fs.exists(`{fix.work}/static/wasm`))
end)

case("wasm removes its temp dir after a passing and a failing run", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    committed(fix)
    local passed = assert(fs.read(fix.dir .. "/where")):gsub("%s+$", "")
    ok(not fs.exists(passed))
    assert(fs.write(fix.dir .. "/fail", ""))
    local _, code = testenv.command(fix.work, { "wasm" })
    ok(code ~= 0)
    local failed = assert(fs.read(fix.dir .. "/where")):gsub("%s+$", "")
    ok(not fs.exists(failed))
end)
