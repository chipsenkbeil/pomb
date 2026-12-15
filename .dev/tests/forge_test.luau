--!strict
local forge = require("@lib/pomb/forge")
local fs = require("@dev/fs")
local gitenv = require("@lib/pomb/gitenv")
local os = require("@dev/os")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local test, eq = testing.test, testing.eq

os.defaults.env = gitenv.env

local git = gitenv.git

local function raw_commit(root: string): string
    local out, code = os.capture({ "git", "-C", root, "cat-file", "commit", "HEAD" })
    assert(code == 0, "cat-file commit HEAD")
    return out
end

local function repo(remotes: { string }, config: { { string } }?): string
    local root = assert(fs.realpath(testenv.tempdir()))
    git(root, "init", "-q")
    for _, name in ipairs(remotes) do
        git(root, "remote", "add", name, "/srv/git/r.git")
    end
    for _, pair in ipairs(config or {}) do
        git(root, "config", pair[1], pair[2])
    end
    return root
end

test("remote returns the gerrit remote when the project has one", function()
    local root = repo({ "origin", "gerrit" })
    eq(forge.remote(root), "gerrit")
    fs.remove(root, { recursive = true })
end)

test("remote returns forge.remote when set", function()
    local config = { { "forge.kind", "plain" }, { "forge.remote", "mirror" } }
    local root = repo({ "origin", "mirror" }, config)
    eq(forge.remote(root), "mirror")
    fs.remove(root, { recursive = true })
end)

test("remote refuses a remote the project lacks", function()
    local root = repo({})
    local got, err = forge.remote(root)
    eq(got, nil)
    eq(err, "remote of record origin is not a remote of this repo")
    fs.remove(root, { recursive = true })
end)

test("add_change_id appends the trailer hashed from the commit", function()
    local root = repo({})
    fs.write(root .. "/file", "content\n")
    git(root, "add", "file")
    git(root, "commit", "-q", "-m", "subject")
    local before = raw_commit(root)
    local hash = { "git", "-C", root, "hash-object", "-t", "commit", "--stdin" }
    local hashed = os.capture_input(hash, before)
    eq(forge.add_change_id(root), true)
    local body = git(root, "log", "-1", "--format=%B", "HEAD"):gsub("%s+$", "")
    eq(body, `subject\n\nChange-Id: I{(hashed:gsub("%s+$", ""))}`)
    fs.remove(root, { recursive = true })
end)

test("add_change_id appends the trailer it is given", function()
    local root = repo({})
    fs.write(root .. "/file", "content\n")
    git(root, "add", "file")
    git(root, "commit", "-q", "-m", "subject")
    local line = "Change-Id: I0123456789abcdef0123456789abcdef01234567"
    eq(forge.add_change_id(root, line), true)
    local body = git(root, "log", "-1", "--format=%B", "HEAD"):gsub("%s+$", "")
    eq(body, `subject\n\n{line}`)
    fs.remove(root, { recursive = true })
end)

test("jj_change_id returns nil in a repo without jj", function()
    local root = repo({})
    eq(forge.jj_change_id(root, "HEAD"), nil)
    fs.remove(root, { recursive = true })
end)
