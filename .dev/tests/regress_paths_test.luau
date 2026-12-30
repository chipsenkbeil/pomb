--!strict
local fs = require("@dev/fs")
local gitenv = require("@lib/pomb/gitenv")
local jjenv = require("@lib/pomb/jjenv")
local os = require("@dev/os")
local regress_paths = require("@lib/pomb/regress_paths")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

os.defaults.env = gitenv.env

local case = jjenv.case
local git = gitenv.git

test("a path that is not on the not read list counts as read", function()
    local read = {
        "src/lib.rs",
        "Cargo.toml",
        "docs/STYLE.md",
        "web/index.html",
        "brand_new_folder/file.txt",
        ".dev/commands/build.luau",
        ".dev/parity/lib.mjs",
        "AGENTS.md.bak",
        "tests-extra/file.rs",
    }
    for _, path in ipairs(read) do
        eq(regress_paths.entry_for(path), nil, path)
    end
    eq(regress_paths.read_paths(read), read)
end)

test("a path on the not read list says why the job cannot read it", function()
    local listed =
        { "AGENTS.md", "tests/a.rs", "tests/js/board.js", ".dev/tests/regress_test.luau" }
    for _, path in ipairs(listed) do
        local entry = regress_paths.entry_for(path)
        ok(entry ~= nil and #entry.reason > 0, path)
    end
    eq(regress_paths.read_paths(listed), {})
    eq(regress_paths.read_paths({ "AGENTS.md", "src/lib.rs", "tests/a.rs" }), { "src/lib.rs" })
end)

type Fixture = {
    ---the temporary folder that holds the remote and the work tree
    dir: string,
    ---the work tree on main
    work: string,
}

local function commit(work: string, files: { [string]: string }, message: string): string
    local names = {}
    for path, body in pairs(files) do
        local folder = path:match("^(.*)/[^/]+$")
        if folder then
            assert(fs.mkdir(`{work}/{folder}`, { parents = true }))
        end
        assert(fs.write(`{work}/{path}`, body))
        table.insert(names, path)
    end
    table.sort(names)
    git(work, "add", "--", table.unpack(names))
    git(work, "commit", "-q", "-m", message)
    return git(work, "rev-parse", "HEAD")
end

local function fixture(kind: jjenv.Kind): Fixture
    local dir = assert(fs.realpath(testenv.tempdir()))
    local work = `{dir}/work`
    git(dir, "init", "-q", "--bare", "remote.git")
    git(dir, "clone", "-q", "remote.git", "work")
    git(work, "remote", "rename", "origin", "gerrit")
    git(work, "checkout", "-q", "-b", "main")
    testkit.project(work)
    commit(work, {
        [".gitignore"] = table.concat({ ".dev", ".luaurc", ".jj", "bin", "" }, "\n"),
        ["Cargo.toml"] = "version 1\n",
        ["src/lib.rs"] = "lib\n",
        ["AGENTS.md"] = "agents\n",
        ["tests/a.rs"] = "test\n",
    }, "base")
    git(work, "push", "-q", "gerrit", "main")
    if kind == jjenv.Kind.JJ then
        jjenv.install(work)
    end
    return { dir = dir, work = work }
end

local function ask(fix: Fixture, ...: string): (string, number, string)
    local out, code, err = testenv.command(fix.work, { "regress", ... }, { env = {} })
    return out, code, err
end

local function start_card(fix: Fixture, files: { [string]: string }): string
    git(fix.work, "checkout", "-q", "-b", "card")
    return commit(fix.work, files, "card")
end

local function move_main_without_rebase(fix: Fixture, files: { [string]: string })
    git(fix.work, "checkout", "-q", "main")
    commit(fix.work, files, "main moved")
    git(fix.work, "push", "-q", "gerrit", "main")
    git(fix.work, "checkout", "-q", "card")
end

local function move_main(fix: Fixture, files: { [string]: string })
    move_main_without_rebase(fix, files)
    git(fix.work, "rebase", "-q", "main")
end

case(
    "regress says whether the change touches a read path when it changes no path",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        local out, code, err = ask(fix, "--touches")
        eq(code, 0, err)
        ok(out:find("no regress needed: 0 changed paths", 1, true), out)
    end
)

case(
    "regress says whether the change touches a read path when it changes one",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        start_card(fix, { ["src/lib.rs"] = "edited\n" })
        local out, code = ask(fix, "--touches")
        eq(code, 1)
        ok(out:find("regress needed", 1, true), out)
        ok(out:find("read: src/lib.rs\n", 1, true), out)
    end
)

case(
    "regress says whether the change touches a read path among not read ones",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        start_card(
            fix,
            { ["AGENTS.md"] = "edited\n", ["tests/b.rs"] = "new\n", ["src/new.rs"] = "n\n" }
        )
        local out, code = ask(fix, "--touches")
        eq(code, 1)
        ok(out:find("read: src/new.rs\n", 1, true), out)
        ok(not out:find("AGENTS.md", 1, true), out)
        ok(not out:find("tests/b.rs", 1, true), out)
    end
)

case(
    "regress says whether the change touches a read path when only not read ones change",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        start_card(fix, { ["AGENTS.md"] = "edited\n", ["tests/b.rs"] = "new\n" })
        local out, code, err = ask(fix, "--touches")
        eq(code, 0, err)
        ok(out:find("no regress needed: 2 changed paths", 1, true), out)
        ok(out:find("not read: AGENTS.md (", 1, true), out)
        ok(out:find("not read: tests/b.rs (", 1, true), out)
    end
)

case(
    "regress says whether the change touches a read path when a rename leaves the list",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        git(fix.work, "checkout", "-q", "-b", "card")
        git(fix.work, "mv", "tests/a.rs", "src/a.rs")
        git(fix.work, "commit", "-q", "-m", "rename")
        local out, code = ask(fix, "--touches")
        eq(code, 1)
        ok(out:find("read: src/a.rs\n", 1, true), out)
    end
)

case(
    "regress says whether the change touches a read path when a rename enters the list",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        git(fix.work, "checkout", "-q", "-b", "card")
        git(fix.work, "mv", "src/lib.rs", "tests/lib.rs")
        git(fix.work, "commit", "-q", "-m", "rename")
        local out, code = ask(fix, "--touches")
        eq(code, 1)
        ok(out:find("read: src/lib.rs\n", 1, true), out)
    end
)

case(
    "regress carries a row only for the same patch over not read paths when main moved there",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        local checked = start_card(fix, { ["src/card.rs"] = "card\n" })
        move_main(fix, { ["AGENTS.md"] = "moved\n", ["tests/a.rs"] = "moved\n" })
        local out, code, err = ask(fix, "--carries", checked)
        eq(code, 0, err)
        ok(out:find("carry: the patch is the same and main moved in 2 paths", 1, true), out)
        ok(out:find("not read: AGENTS.md (", 1, true), out)
    end
)

case(
    "regress carries a row only for the same patch over not read paths when main did not move",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        local checked = start_card(fix, { ["src/card.rs"] = "card\n" })
        local out, code, err = ask(fix, "--carries", checked)
        eq(code, 0, err)
        ok(out:find("main moved in 0 paths", 1, true), out)
    end
)

case(
    "regress carries a row only for the same patch over not read paths and refuses Cargo.toml",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        local checked = start_card(fix, { ["src/card.rs"] = "card\n" })
        move_main(fix, { ["Cargo.toml"] = "version 2\n" })
        local out, code = ask(fix, "--carries", checked)
        eq(code, 1)
        ok(out:find("no carry: main moved in paths the job reads", 1, true), out)
        ok(out:find("read: Cargo.toml\n", 1, true), out)
    end
)

case(
    "regress carries a row only for the same patch over not read paths and names only read ones",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        local checked = start_card(fix, { ["src/card.rs"] = "card\n" })
        move_main(fix, { ["AGENTS.md"] = "moved\n", ["src/lib.rs"] = "moved\n" })
        local out, code = ask(fix, "--carries", checked)
        eq(code, 1)
        ok(out:find("read: src/lib.rs\n", 1, true), out)
        ok(not out:find("AGENTS.md", 1, true), out)
    end
)

case(
    "regress carries a row only for the same patch over not read paths and refuses another patch",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        local checked = start_card(fix, { ["src/card.rs"] = "card\n" })
        move_main(fix, { ["AGENTS.md"] = "moved\n" })
        commit(fix.work, { ["src/card.rs"] = "changed\n" }, "edit")
        git(fix.work, "reset", "-q", "--soft", "main")
        git(fix.work, "commit", "-q", "-m", "card again")
        local out, code = ask(fix, "--carries", checked)
        eq(code, 1)
        ok(out:find("no carry: the patch differs", 1, true), out)
    end
)

case("regress refuses an unknown commit for the carry question", function(kind: jjenv.Kind)
    local fix = fixture(kind)
    start_card(fix, { ["src/card.rs"] = "card\n" })
    local _, code, err = ask(fix, "--carries", "0123456789abcdef0123456789abcdef01234567")
    ok(code ~= 0)
    ok(err:find("Cannot resolve", 1, true), err)
end)

test("regress refuses the two questions together and a REV beside one", function()
    local fix = fixture(jjenv.Kind.GIT)
    local _, both, both_err = ask(fix, "--touches", "--carries", "HEAD")
    ok(both ~= 0)
    ok(both_err:find("not both", 1, true), both_err)
    local _, rev, rev_err = ask(fix, "--touches", "main")
    ok(rev ~= 0)
    ok(rev_err:find("take no REV or --only", 1, true), rev_err)
    local _, only, only_err = ask(fix, "--touches", "--only", "a-1")
    ok(only ~= 0)
    ok(only_err:find("take no REV or --only", 1, true), only_err)
    local _, empty, empty_err = ask(fix, "--carries", "")
    ok(empty ~= 0)
    ok(empty_err:find("needs a commit", 1, true), empty_err)
end)

case(
    "regress carries a row only for the same patch over not read paths and refuses a stale base",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        local checked = start_card(fix, { ["src/card.rs"] = "card\n" })
        move_main_without_rebase(fix, { ["src/lib.rs"] = "moved\n" })
        local out, code = ask(fix, "--carries", checked)
        eq(code, 1)
        ok(out:find("no carry: main moved in paths the job reads", 1, true), out)
        ok(out:find("read: src/lib.rs\n", 1, true), out)
    end
)

case(
    "regress carries a row only for the same patch over not read paths for an unrebased card",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        local checked = start_card(fix, { ["src/card.rs"] = "card\n" })
        move_main_without_rebase(fix, { ["AGENTS.md"] = "moved\n" })
        local out, code, err = ask(fix, "--carries", checked)
        eq(code, 0, err)
        ok(out:find("carry: the patch is the same and main moved in 1 paths", 1, true), out)
        ok(out:find("not read: AGENTS.md (", 1, true), out)
    end
)

case(
    "regress carries a row only for the same patch over not read paths and refuses a late path",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        local checked = start_card(fix, { ["src/card.rs"] = "card\n" })
        move_main(fix, { ["AGENTS.md"] = "moved\n" })
        move_main_without_rebase(fix, { ["src/lib.rs"] = "moved\n" })
        local out, code = ask(fix, "--carries", checked)
        eq(code, 1)
        ok(out:find("read: src/lib.rs\n", 1, true), out)
        ok(not out:find("AGENTS.md", 1, true), out)
    end
)

case(
    "regress says whether the change touches a read path measured from the fork point",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        start_card(fix, { ["AGENTS.md"] = "edited\n" })
        move_main(fix, { ["Cargo.toml"] = "version 2\n" })
        git(fix.work, "checkout", "-q", "card")
        local out, code, err = ask(fix, "--touches")
        eq(code, 0, err)
        ok(out:find("no regress needed: 1 changed paths", 1, true), out)
    end
)

case(
    "regress carries a row only for the same patch over not read paths when the patch is empty",
    function(kind: jjenv.Kind)
        local fix = fixture(kind)
        local checked = start_card(fix, { ["src/card.rs"] = "card\n" })
        git(fix.work, "checkout", "-q", "main")
        local out, code = ask(fix, "--carries", checked)
        eq(code, 1)
        ok(out:find("no carry: a patch id could not be read", 1, true), out)
    end
)
