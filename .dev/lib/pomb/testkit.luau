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

return M
