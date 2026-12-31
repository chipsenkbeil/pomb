--!strict
---Delete branches on the remote of record that the owner named as done.
---Usage: dev -l delete_remote_branch.luau <branch>... Prints each branch tip before deleting it, so
---a mistaken delete can be restored by pushing that sha back to the branch.
local command = require("@dev/command")
local os = require("@dev/os")
local forge = require("@lib/pomb/forge")
local project = require("@dev/project")
local vcs = require("@lib/pomb/vcs")

local words: { string } = { ... }

if #words == 0 then
    command.note("usage: delete_remote_branch.luau <branch>...")
    return 2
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
for _, branch in ipairs(words) do
    if branch == "main" or branch == "HEAD" or branch == "" then
        command.note(`Refused to delete {branch}.`)
        return 1
    end
    local tip = vcs.resolve(root, `{remote}/{branch}`)
    if not tip then
        command.note(`No branch {branch} exists on {remote}.`)
        return 1
    end
    command.say(`Deleting {remote}/{branch} at {tip}.`)
    os.stdout:flush()
    code = os.run(
        { "jj-git-guard", "push", "--", remote, ":refs/heads/" .. branch },
        { cwd = root }
    )
    if code ~= 0 then
        return code or 1
    end
end
return 0
