--!strict
local command = require("@dev/command")
local fs = require("@dev/fs")
local os = require("@dev/os")
local project = require("@dev/project")
local testenv = require("@dev/testenv")

local M = {}

---Absolute path of the checkout that holds this module.
M.root = project.root()

---Write an executable `#!/bin/sh` script.
---@param path absolute path of the script
---@param body script text after the shebang line
function M.stub(path: string, body: string)
    assert(fs.write(path, `#!/bin/sh\n{body}\n`))
    assert(os.run({ "chmod", "755", path }) == 0)
end

---Poll `ready` until it holds or `secs` seconds pass.
---@param ready the condition to wait for
---@param secs the longest wait in seconds
---@return whether the condition held by the end
function M.wait_until(ready: () -> boolean, secs: number): boolean
    local POLL_SECS = 0.05
    for _ = 1, math.ceil(secs / POLL_SECS) do
        if ready() then
            return true
        end
        os.nap(POLL_SECS)
    end
    return ready()
end

---Build the context of a command run in `root` with `words` after the command words.
---@param root absolute path of the project root
---@param words the words after the command words
function M.context(root: string, words: { string }): command.Ctx
    return {
        name = "parity",
        words = { "parity" },
        root = root,
        argv = words,
        args = words,
        vars = {},
        passthrough = {},
        verbose = 0,
    }
end

---Link this checkout's `.dev` and `.luaurc` into a directory.
---@param dir existing directory to link into, default a new temporary directory
---@return the directory that holds the links, with symlinks resolved
function M.project(dir: string?): string
    local root = dir or assert(fs.realpath(testenv.tempdir()))
    assert(fs.symlink(M.root .. "/.dev", root .. "/.dev"))
    assert(fs.symlink(M.root .. "/.luaurc", root .. "/.luaurc"))
    return root
end

---Read the dated nightly that `.dev/rust-nightly` names in this checkout.
---@return the toolchain name, such as the word after the plus sign in a cargo call
function M.nightly(): string
    return assert(assert(fs.read(`{M.root}/.dev/rust-nightly`)):match("^%s*(%S+)"))
end

---Link this checkout's `.dev` entry by entry, with its own `.dev/rust-nightly` text.
---@param pin_text the file text, or nil to leave the file out
---@return the directory that holds the links, with symlinks resolved
function M.project_with_pin(pin_text: string?): string
    local root = assert(fs.realpath(testenv.tempdir()))
    assert(fs.mkdir(`{root}/.dev`))
    for _, name in ipairs(assert(fs.list(`{M.root}/.dev`))) do
        if name ~= "rust-nightly" and name ~= "worktrees" then
            assert(fs.symlink(`{M.root}/.dev/{name}`, `{root}/.dev/{name}`))
        end
    end
    if pin_text then
        assert(fs.write(`{root}/.dev/rust-nightly`, pin_text))
    end
    assert(fs.symlink(`{M.root}/.luaurc`, `{root}/.luaurc`))
    return root
end

return M
