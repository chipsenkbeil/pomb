--!strict
---Tag a released commit and push the tag to the remote of record.
---Usage: dev -l push_tag.luau <tag> <sha>. Refuses a tag that already exists here or on the
---remote, and a commit that is not on its main, so a tag only ever names something that shipped.
local command = require("@dev/command")
local os = require("@dev/os")
local forge = require("@lib/pomb/forge")
local project = require("@dev/project")
local vcs = require("@lib/pomb/vcs")

local words: { string } = { ... }

local tag, rev = words[1], words[2]
if tag == nil or tag == "" or rev == nil or rev == "" then
    command.note("usage: push_tag.luau <tag> <sha>")
    return 1
end

local root = project.root()
local remote, err = forge.remote(root)
if not remote then
    command.note(assert(err))
    return 1
end

local code = vcs.fetch(root, remote)
if code ~= 0 then
    return code
end
local sha = vcs.resolve(root, rev)
if not sha then
    command.note(`No commit named {rev} exists.`)
    return 1
end
if not vcs.is_ancestor(root, sha, remote .. "/main") then
    command.note(`Commit {sha} is not on {remote}/main.`)
    return 1
end
local ref = "refs/tags/" .. tag
local here = os.run(
    { "git", "rev-parse", "-q", "--verify", ref },
    { cwd = root, stdout = "null", stderr = "null" }
)
local there = os.run(
    { "git", "ls-remote", "--exit-code", "--tags", remote, ref },
    { cwd = root, stdout = "null", stderr = "null" }
)
if here == 0 or there == 0 then
    command.note(`Tag {tag} already exists.`)
    return 1
end

code = os.run({ "git", "tag", "-a", tag, sha, "-m", "Pomb " .. tag:gsub("^v", "") }, { cwd = root })
if code ~= 0 then
    return code or 1
end
command.say(`Tagged {tag} at {sha}.`)
os.stdout:flush()
if os.run({ "jj-git-guard", "push", "--", remote, ref }, { cwd = root }) ~= 0 then
    os.run({ "git", "tag", "-d", tag }, { cwd = root, stdout = "null" })
    return 1
end
return 0
