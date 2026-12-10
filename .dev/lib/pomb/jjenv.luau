--!nonstrict
-- Strict fails on untyped parameters and string? results of fs and env reads: add Luau types to the signatures and narrow the optionals, then switch to --!strict
local devos = require("@dev/os")
local fs = require("@dev/fs")
local t = require("@dev/testing")

local M = {}

export type Kind = "git" | "jj"

-- The casts narrow each value to the Kind literal type that a bare string would widen
M.Kind = { GIT = "git" :: Kind, JJ = "jj" :: Kind }

---Register one test per checkout kind, named after `name` and the kind.
---@param name test name
---@param body the test, given the kind it runs in
function M.case(name: string, body: (kind: Kind) -> ())
    for _, kind in ipairs({ M.Kind.GIT, M.Kind.JJ }) do
        t.test(name .. " in a " .. kind .. " checkout", function()
            body(kind)
        end)
    end
end

local JJ_STUB = [[
[ "$1" = root ] && exit 1
case " $* " in
*" git remote list "*) echo "gerrit x"; exit 0 ;;
*" git root "*) echo '@work@/.git'; exit 0 ;;
esac
echo "$*" >>'@bin@/jj.log'
[ "$1" = --no-pager ] || exit 64
shift
case "$1" in
file)
    case "$*" in
    "file list -r "*) exec '@git@' ls-tree -r --name-only "$4" ;;
    "file show -r "*) exec '@git@' show "$4:$5" ;;
    *) exec '@git@' ls-files --cached --others --exclude-standard ;;
    esac
    ;;
tag)
    x=${4#'heads(::'}
    x=${x%%' & tags('*}
    g=${4#*'tags(glob:"'}
    g=${g%'"))'}
    found=$('@git@' describe --tags --match "$g" --abbrev=0 "$x") || exit 1
    exec '@git@' tag --points-at "$found^{commit}"
    ;;
log) ;;
*) exit 0 ;;
esac
rev="$4"
case "$rev" in
*..*) exec '@git@' rev-list "$rev" ;;
'@-') exec '@git@' rev-parse HEAD ;;
'heads(::@- & ::'*')')
    x=${rev#'heads(::@- & ::'}
    x=${x%')'}
    exec '@git@' merge-base HEAD "${x#*@}/${x%@*}"
    ;;
*' & ::'*)
    x=${rev#*' & ::'}
    '@git@' merge-base --is-ancestor "${rev%%' & '*}" "${x#*@}/${x%@*}" && echo "${rev%%' & '*}"
    exit 0
    ;;
*@*) exec '@git@' rev-parse --verify --quiet "${rev#*@}/${rev%@*}^{commit}" ;;
*) exec '@git@' rev-parse --verify --quiet "$rev^{commit}" ;;
esac
]]

local GIT_LOGGER = [[
echo "$*" >>'@bin@/git.log'
exec '@git@' "$@"
]]

local function script(path, body, subs)
    local text = body:gsub("@(%w+)@", subs)
    assert(fs.write(path, "#!/bin/sh\n" .. text))
    assert(devos.run({ "chmod", "755", path }) == 0)
end

---Turn the git repository at `work` into a jj fixture.
---
---It adds a `.jj` directory, a `jj` in `work/bin` that answers from the git repository, and a
---logging `git` there.
---@param work string absolute path of an existing git repository
function M.install(work)
    local bin = work .. "/bin"
    assert(fs.mkdir(bin, { parents = true }))
    assert(fs.mkdir(work .. "/.jj"))
    local found = assert(devos.capture({ "sh", "-c", "command -v git" }))
    local git = found:gsub("%s+$", "")
    local subs = { bin = bin, git = git, work = work }
    script(bin .. "/jj", JJ_STUB, subs)
    script(bin .. "/git", GIT_LOGGER, subs)
end

---Read the calls the fixture's `jj` or `git` logged, in order, none when it never ran.
---@param work the path given to `install`
---@param name the command whose log to read
function M.calls(work: string, name: Kind): { string }
    local lines = {}
    for line in (fs.read(work .. "/bin/" .. name .. ".log") or ""):gmatch("([^\n]*)\n") do
        table.insert(lines, line)
    end
    return lines
end

return M
