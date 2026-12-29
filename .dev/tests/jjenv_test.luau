--!strict
local fs = require("@dev/fs")
local gitenv = require("@lib/pomb/gitenv")
local jjenv = require("@lib/pomb/jjenv")
local os = require("@dev/os")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local vcs = require("@lib/pomb/vcs")
local test, eq, ok = testing.test, testing.eq, testing.ok

os.defaults.env = gitenv.env

local git = gitenv.git

local JJ_CONFIG = table.concat({
    "[user]",
    'name = "Test"',
    'email = "test@example.com"',
    "",
    "[snapshot]",
    'auto-track = "all()"',
    "",
}, "\n")

type Side = {
    ---the working copy that jj runs in
    work: string,
    ---the jj executable
    jj: string,
    ---the environment jj runs under
    env: { [string]: string | number },
}

type Observed = {
    ---the paths of jj file list without -r
    files: { string },
    ---the commit of @
    commit: string,
    ---the commit of @-
    previous: string,
    ---the parent of the commit of @
    parent: string,
    ---the modes, ids and paths of the files in the tree of @
    tree: string,
}

local function jj(side: Side, ...: string): string
    local out, code = os.capture(
        { side.jj, "--no-pager", ... },
        { cwd = side.work, env = side.env }
    )
    assert(code == 0, `jj {table.concat({ ... }, " ")} exited {code}`)
    return out
end

local function observe(side: Side): Observed
    local files: { string } = {}
    for path in jj(side, "file", "list"):gmatch("[^\n]+") do
        table.insert(files, path)
    end
    local template = 'commit_id ++ "\\n"'
    local commit = assert(jj(side, "log", "--no-graph", "-r", "@", "-T", template):match("^%x+"))
    local previous = assert(jj(side, "log", "--no-graph", "-r", "@-", "-T", template):match("^%x+"))
    return {
        files = files,
        commit = commit,
        previous = previous,
        parent = git(side.work, "rev-parse", `{commit}^`),
        tree = git(side.work, "ls-tree", "-r", commit),
    }
end

local function edit(work: string)
    assert(fs.write(work .. "/tracked", "edited\n"))
    assert(fs.write(work .. "/added", "added\n"))
    assert(fs.remove(work .. "/gone"))
    assert(fs.write(work .. "/ignored", "ignored\n"))
    assert(fs.write(work .. "/hidden", "edited and ignored\n"))
    assert(fs.write(work .. "/.gitignore", "bin\nignored\nhidden\n"))
end

test("the jj stub lists and deletes a bookmark as real jj does", function()
    -- Find the real jj and write the config that isolates it
    local real_jj = os.which("jj") or error("jj is not on PATH, and this contract test needs it")
    local dir = assert(fs.realpath(testenv.tempdir()))
    assert(fs.write(dir .. "/jj.toml", JJ_CONFIG))
    local base = dir .. "/base"
    git(dir, "init", "-q", "-b", "main", "base")
    assert(fs.write(base .. "/tracked", "tracked\n"))
    git(base, "add", "-A")
    git(base, "commit", "-q", "-m", "base")

    -- Copy the repository to a real jj side and a stub side
    local env: { [string]: string | number } = {}
    for name, value in pairs(gitenv.env) do
        env[name] = value
    end
    env.JJ_CONFIG = dir .. "/jj.toml"
    local real: Side = { work = dir .. "/real", jj = real_jj, env = env }
    local stub: Side = { work = dir .. "/stub", jj = dir .. "/stub/bin/jj", env = gitenv.env }
    for _, side in ipairs({ real, stub }) do
        assert(os.run({ "cp", "-a", base, side.work }) == 0)
    end
    jj(real, "git", "init", "--colocate")
    jjenv.install(stub.work)

    -- Make the same two bookmarks on each side, delete one and list after each step
    local template = 'name ++ "\\n"'
    jj(real, "bookmark", "delete", "main")
    jj(real, "bookmark", "create", "-r", "@-", "first", "second")
    jjenv.add_bookmark(stub.work, "first")
    jjenv.add_bookmark(stub.work, "second")
    eq(jj(stub, "bookmark", "list", "-T", template), jj(real, "bookmark", "list", "-T", template))
    eq(jj(real, "bookmark", "list", "-T", template), "first\nsecond\n")
    jj(real, "bookmark", "delete", "first")
    jj(stub, "bookmark", "delete", "first")
    eq(jj(stub, "bookmark", "list", "-T", template), jj(real, "bookmark", "list", "-T", template))
    eq(jj(real, "bookmark", "list", "-T", template), "second\n")
    eq(jjenv.bookmarks(stub.work), { "second" })

    -- Both accept deleting a bookmark they do not list
    for _, side in ipairs({ real, stub }) do
        jj(side, "bookmark", "delete", "nosuch")
    end
    eq(jj(stub, "bookmark", "list", "-T", template), jj(real, "bookmark", "list", "-T", template))
end)

test("the jj stub diffs two commits as real jj does", function()
    -- Find the real jj and write the config that isolates it
    local real_jj = os.which("jj") or error("jj is not on PATH, and this contract test needs it")
    local dir = assert(fs.realpath(testenv.tempdir()))
    assert(fs.write(dir .. "/jj.toml", JJ_CONFIG))
    local base = dir .. "/base"
    git(dir, "init", "-q", "-b", "main", "base")
    assert(fs.write(base .. "/.gitignore", "bin\n"))
    local moved = table.concat({ "one", "two", "three", "four", "five", "six", "" }, "\n")
    local files: { [string]: string } = { edited = "old\n", gone = "gone\n", ren_src = moved }
    for name, body in pairs(files) do
        assert(fs.write(`{base}/{name}`, body))
    end
    git(base, "add", "-A")
    git(base, "commit", "-q", "-m", "first")
    local first = git(base, "rev-parse", "HEAD")

    -- Edit, add, delete and rename in a second commit
    assert(fs.write(base .. "/edited", "new\n"))
    assert(fs.write(base .. "/added", "added\n"))
    assert(fs.remove(base .. "/gone"))
    git(base, "mv", "ren_src", "ren_dst")
    git(base, "add", "-A")
    git(base, "commit", "-q", "-m", "second")
    local second = git(base, "rev-parse", "HEAD")

    -- Copy the repository to a real jj side and a stub side
    local env: { [string]: string | number } = {}
    for name, value in pairs(gitenv.env) do
        env[name] = value
    end
    env.JJ_CONFIG = dir .. "/jj.toml"
    local real: Side = { work = dir .. "/real", jj = real_jj, env = env }
    local stub: Side = { work = dir .. "/stub", jj = dir .. "/stub/bin/jj", env = gitenv.env }
    for _, side in ipairs({ real, stub }) do
        assert(os.run({ "cp", "-a", base, side.work }) == 0)
    end
    jj(real, "git", "init", "--colocate")
    jjenv.install(stub.work)

    -- Both list the source and target path of every change
    local want = { "added", "edited", "gone", "ren_dst", "ren_src" }
    eq(vcs.changed_paths(real.work, first, second), want, "the paths vcs reads from real jj")
    local seen: { [string]: boolean } = {}
    for path in jj(stub, "diff", "--from", first, "--to", second, "-T", "x"):gmatch("[^\n]+") do
        seen[path] = true
    end
    local listed = {}
    for path in pairs(seen) do
        table.insert(listed, path)
    end
    table.sort(listed)
    eq(listed, want, "the paths the stub lists")

    -- Both give a git diff that git patch-id reads, though the two ids differ in rename detail
    for _, side in ipairs({ real, stub }) do
        local diff = jj(side, "diff", "--git", "--from", first, "--to", second)
        local id = os.capture_input({ "git", "patch-id", "--stable" }, diff)
        ok(id:match("^%x+ ") ~= nil, `{side.work}: {id}`)
    end
    ok(vcs.patch_id(real.work, first, second) ~= nil, "the patch id vcs reads from real jj")
end)

test("the jj stub lists and snapshots the working copy as real jj does", function()
    -- Find the real jj and write the config that isolates it
    local real_jj = os.which("jj") or error("jj is not on PATH, and this contract test needs it")
    local dir = assert(fs.realpath(testenv.tempdir()))
    assert(fs.write(dir .. "/jj.toml", JJ_CONFIG))
    local base = dir .. "/base"
    git(dir, "init", "-q", "-b", "main", "base")
    assert(fs.write(base .. "/.gitignore", "bin\n"))
    for _, name in ipairs({ "tracked", "gone", "hidden" }) do
        assert(fs.write(`{base}/{name}`, `{name}\n`))
    end
    git(base, "add", "-A")
    git(base, "commit", "-q", "-m", "base")
    local base_id = git(base, "rev-parse", "HEAD")

    -- Copy the repository to a real jj side and a stub side, and edit both the same way
    local env: { [string]: string | number } = {}
    for name, value in pairs(gitenv.env) do
        env[name] = value
    end
    env.JJ_CONFIG = dir .. "/jj.toml"
    local real: Side = { work = dir .. "/real", jj = real_jj, env = env }
    local stub: Side = { work = dir .. "/stub", jj = dir .. "/stub/bin/jj", env = gitenv.env }
    for _, side in ipairs({ real, stub }) do
        assert(os.run({ "cp", "-a", base, side.work }) == 0)
        edit(side.work)
    end
    jj(real, "git", "init", "--colocate")
    jjenv.install(stub.work)

    -- Compare what vcs.stage reads from each side
    local got, want = observe(stub), observe(real)
    eq(want.files, { ".gitignore", "added", "hidden", "tracked" }, "the paths real jj lists")
    eq(got.files, want.files, "the paths of jj file list")
    eq(got.tree, want.tree, "the files in the tree of @")
    for _, seen in ipairs({ want, got }) do
        eq(seen.previous, base_id, "@- is the base commit")
        eq(seen.parent, base_id, "the parent of @ is the base commit")
    end
end)
