--!strict
local fs = require("@dev/fs")
local goldens = require("@lib/pomb/goldens")
local t = require("@dev/testing")
local testenv = require("@dev/testenv")
local testkit = require("@lib/pomb/testkit")

local DEV_STUB = table.concat({
    'echo "$*" >> %s/dev.log',
    'case "$3" in',
    "held)",
    "    printf 'attached' > \"$6/$4\"",
    '    echo "$6/$4" ;;',
    "broken)",
    '    echo "The board is unreachable." >&2',
    "    exit 1 ;;",
    "*)",
    '    echo "The card holds no attachment with the id or name $4." >&2',
    "    exit 1 ;;",
    "esac",
}, "\n")

type Fixture = {
    --- the temporary folder that holds the fixture
    root: string,
    --- the folder the fixture writes its output to
    out: string,
    --- the folder that stands in for the board folder
    folder: string,
}

local function fixture(manifest: string): Fixture
    local root = assert(fs.realpath(testenv.tempdir()))
    local source = assert(testkit.root)
    assert(fs.symlink(source .. "/.dev", root .. "/.dev"))
    assert(fs.symlink(source .. "/.luaurc", root .. "/.luaurc"))
    assert(fs.mkdir(root .. "/bin"))
    testkit.stub(root .. "/bin/dev", DEV_STUB:format(root))
    assert(fs.mkdir(root .. "/folder/board", { parents = true }))
    assert(fs.write(root .. "/manifest.json", manifest))
    return { root = root, out = root .. "/out", folder = root .. "/folder" }
end

local function with_entries(entries: string): Fixture
    return fixture(`\{"entries":{entries}}`)
end

local function keep(fix: Fixture, name: string, text: string)
    assert(fs.write(`{fix.folder}/board/{name}.styles.json`, text))
end

local function fetch(fix: Fixture, manifest: string?): (string, number?, string)
    return testenv.command(fix.root, {
        "parity",
        "fetchgoldens",
        "--out",
        fix.out,
        "--manifest",
        manifest or `{fix.root}/manifest.json`,
    }, { env = { POMB_GOLDENS = fix.folder } })
end

local function downloads(fix: Fixture): { string }
    local lines: { string } = {}
    for line in (fs.read(`{fix.root}/dev.log`) or ""):gmatch("[^\n]+") do
        lines[#lines + 1] = line
    end
    return lines
end

t.test("goldens fetch should take a styles file from the card attachment", function()
    local fix = with_entries('[{"id":"a","golden":"board/01-a","card":"held"}]')
    keep(fix, "01-a", "folder")
    local out, code, err = fetch(fix)
    local path = `{fix.out}/board/01-a.styles.json`
    t.eq(code, 0, err)
    t.eq(out, `attachment {path}\n`)
    t.eq(fs.read(path), "attached")
    local calls = downloads(fix)
    t.eq(#calls, 1)
    t.ok(calls[1]:find("^board download held board%-01%-a%.styles%.json %-%-out "), calls[1])
    fs.remove(fix.root, { recursive = true })
end)

t.test("goldens fetch should fall back to the folder when the card holds no file", function()
    local fix = with_entries(
        '[{"id":"b","golden":"board/02-b","card":"empty"},{"id":"c","golden":"board/03-c"}]'
    )
    keep(fix, "02-b", "folder b")
    keep(fix, "03-c", "folder c")
    local out, code, err = fetch(fix)
    local first = `{fix.out}/board/02-b.styles.json`
    local second = `{fix.out}/board/03-c.styles.json`
    t.eq(code, 0, err)
    t.eq(out, `folder {first}\nfolder {second}\n`)
    t.eq(fs.read(first), "folder b")
    t.eq(fs.read(second), "folder c")
    t.eq(#downloads(fix), 1)
    fs.remove(fix.root, { recursive = true })
end)

t.test("goldens fetch should report a golden found nowhere as missing", function()
    local fix = with_entries(
        '[{"id":"d","golden":"board/04-d","card":"empty"},'
            .. '{"id":"e","golden":"board/05-e","skip":"later"}]'
    )
    local out, code = fetch(fix)
    local path = `{fix.out}/board/04-d.styles.json`
    t.eq(code, 1)
    t.eq(out, `missing {path}\n`)
    t.ok(not fs.exists(path))
    fs.remove(fix.root, { recursive = true })
end)

t.test("goldens fetch should list each golden of an included file and a borrow once", function()
    local fix = fixture('{"entries":[],"include":["entries/one.json"]}')
    assert(fs.mkdir(`{fix.root}/entries`))
    assert(
        fs.write(
            `{fix.root}/entries/one.json`,
            '{"entries":[{"id":"f","golden":"board/06-f","comparisons":[{"from":"board/07-g"}]},'
                .. '{"id":"g","golden":"board/06-f","card":"held"}]}'
        )
    )
    keep(fix, "06-f", "folder f")
    keep(fix, "07-g", "folder g")
    local out, code, err = fetch(fix)
    local first = `{fix.out}/board/06-f.styles.json`
    local second = `{fix.out}/board/07-g.styles.json`
    t.eq(code, 0, err)
    t.eq(out, `attachment {first}\nfolder {second}\n`)
    fs.remove(fix.root, { recursive = true })
end)

t.test("goldens fetch should name the attachment after the whole golden path", function()
    t.eq(goldens.attachment_name("dark/board/02-x"), "dark-board-02-x.styles.json")
end)

t.test("goldens wanted should skip an entry marked noGolden and keep the first card", function()
    local wanted = goldens.wanted({
        { golden = "board/08-h", noGolden = "no capture" },
        { golden = "board/09-i", comparisons = { { from = "board/10-j" } } },
        { golden = "board/10-j", card = "held" },
        { golden = "board/10-j", card = "other" },
    })
    t.eq(#wanted, 2)
    t.eq(wanted[1].golden, "board/09-i")
    t.eq(wanted[2].golden, "board/10-j")
    t.eq(wanted[2].card, "held")
end)

t.test("goldens fetch should fail with the reason when the download fails otherwise", function()
    local fix = with_entries('[{"id":"k","golden":"board/11-k","card":"broken"}]')
    keep(fix, "11-k", "folder k")
    local out, code, err = fetch(fix)
    t.ok(code ~= 0, err)
    t.eq(out, "")
    t.ok(err:find("The board is unreachable.", 1, true), err)
    fs.remove(fix.root, { recursive = true })
end)

t.test("goldens fetch should exit one when the manifest cannot be read", function()
    local fix = with_entries("[]")
    local _, code, err = fetch(fix, `{fix.root}/absent.json`)
    t.eq(code, 1)
    t.ok(err:find("Cannot read", 1, true), err)
    fs.remove(fix.root, { recursive = true })
end)
