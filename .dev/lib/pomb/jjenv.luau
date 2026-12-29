--!strict
local os = require("@dev/os")
local fs = require("@dev/fs")
local testing = require("@dev/testing")
local test = testing.test

local M = {}

export type Kind = "git" | "jj"

-- The casts narrow each value to the Kind literal type that a bare string would widen
M.Kind = { GIT = "git" :: Kind, JJ = "jj" :: Kind }

---Register one test per checkout kind, named after `name` and the kind.
---@param name test name
---@param body the test, given the kind it runs in
function M.case(name: string, body: (kind: Kind) -> ())
    for _, kind in ipairs({ M.Kind.GIT, M.Kind.JJ }) do
        test(`{name} in a {kind} checkout`, function()
            body(kind)
        end)
    end
end

local JJ_STUB = [[
snapshot_tree() (
    cd '@work@' || exit 1
    export GIT_INDEX_FILE='@bin@/snapshot.index'
    rm -f "$GIT_INDEX_FILE"
    '@git@' read-tree HEAD || exit 1
    '@git@' add -A || exit 1
    tree=$('@git@' write-tree) || exit 1
    rm -f "$GIT_INDEX_FILE"
    echo "$tree"
)
[ "$1" = root ] && exit 1
echo "$*" >>'@bin@/jj.log'
case " $* " in
*" git remote list "*) echo "gerrit x"; exit 0 ;;
*" git root "*) echo '@work@/.git'; exit 0 ;;
esac
[ "$1" = --no-pager ] || exit 64
shift
case "$1" in
file)
    case "$*" in
    "file list -r "*) exec '@git@' ls-tree -r --name-only "$4" ;;
    "file show -r "*) exec '@git@' show "$4:$5" ;;
    *)
        tree=$(snapshot_tree) || exit 1
        exec '@git@' ls-tree -r --name-only "$tree"
        ;;
    esac
    ;;
diff)
    case "$*" in
    "diff --git --from "*) exec '@git@' diff "$4" "$6" ;;
    "diff --from "*)
        '@git@' diff --name-status -M "$3" "$5" | awk -F'\t' '{ print $2; print $NF }'
        exit 0
        ;;
    esac
    exit 0
    ;;
tag)
    x=${4#'heads(::'}
    x=${x%%' & tags('*}
    g=${4#*'tags(glob:"'}
    g=${g%'"))'}
    found=$('@git@' describe --tags --match "$g" --abbrev=0 "$x") || exit 1
    exec '@git@' tag --points-at "$found^{commit}"
    ;;
bookmark)
    case "$2" in
    list) cat '@bin@/bookmarks' 2>/dev/null ;;
    delete)
        grep -vxF -- "$3" '@bin@/bookmarks' >'@bin@/bookmarks.new'
        mv '@bin@/bookmarks.new' '@bin@/bookmarks'
        ;;
    esac
    exit 0
    ;;
log) ;;
*) exit 0 ;;
esac
rev="$4"
case "$rev" in
*..*) exec '@git@' rev-list "$rev" ;;
'@-') exec '@git@' rev-parse HEAD ;;
'@')
    tree=$(snapshot_tree) || exit 1
    cd '@work@' || exit 1
    parent=$('@git@' rev-parse HEAD) || exit 1
    export GIT_AUTHOR_NAME=jj GIT_AUTHOR_EMAIL=jj GIT_AUTHOR_DATE='2001-01-01T00:00:00Z'
    export GIT_COMMITTER_NAME=jj GIT_COMMITTER_EMAIL=jj GIT_COMMITTER_DATE='2001-01-01T00:00:00Z'
    exec '@git@' commit-tree "$tree" -p "$parent" -m snapshot
    ;;
'heads(::@- & ::'*')')
    x=${rev#'heads(::@- & ::'}
    x=${x%')'}
    exec '@git@' merge-base HEAD "${x#*@}/${x%@*}"
    ;;
'heads(::'*' & ::'*')')
    x=${rev#*' & ::'}
    x=${x%')'}
    a=${rev#'heads(::'}
    exec '@git@' merge-base "${a%%' & ::'*}" "${x#*@}/${x%@*}"
    ;;
*' & ::'*)
    x=${rev#*' & ::'}
    '@git@' merge-base --is-ancestor "${rev%%' & '*}" "${x#*@}/${x%@*}" && echo "${rev%%' & '*}"
    exit 0
    ;;
*-) exec '@git@' rev-parse --verify --quiet "${rev%-}^" ;;
*@*) exec '@git@' rev-parse --verify --quiet "${rev#*@}/${rev%@*}^{commit}" ;;
*) exec '@git@' rev-parse --verify --quiet "$rev^{commit}" ;;
esac
]]

local GIT_LOGGER = [[
echo "$*" >>'@bin@/git.log'
exec '@git@' "$@"
]]

local function script(path: string, body: string, subs: { [string]: string })
    local text = body:gsub("@(%w+)@", subs)
    assert(fs.write(path, "#!/bin/sh\n" .. text))
    assert(os.run({ "chmod", "755", path }) == 0)
end

---Turn the git repository at `work` into a jj fixture.
---
---It adds a `.jj` directory, a `jj` in `work/bin` that answers from the git repository, and a
---logging `git` there. The stub's `@` is a commit of the work tree as jj snapshots it, so
---a new file joins, a deleted file leaves and a tracked file stays when an ignore rule matches
---it, and `@-` is the git HEAD. Its file list reads the tree of that commit.
---@param work absolute path of an existing git repository
function M.install(work: string)
    local bin = work .. "/bin"
    assert(fs.mkdir(bin, { parents = true }))
    assert(fs.mkdir(work .. "/.jj"))
    local found = os.capture({ "sh", "-c", "command -v git" })
    local git = found:gsub("%s+$", "")
    local subs: { [string]: string } = { bin = bin, git = git, work = work }
    script(bin .. "/jj", JJ_STUB, subs)
    script(bin .. "/git", GIT_LOGGER, subs)
end

---Read the bookmarks the fixture's `jj` lists, in the order they were added.
---@param work the path given to `install`
function M.bookmarks(work: string): { string }
    local names: { string } = {}
    for line in (fs.read(`{work}/bin/bookmarks`) or ""):gmatch("[^\n]+") do
        table.insert(names, line)
    end
    return names
end

---Give the fixture's `jj` one more bookmark to list, which `jj bookmark delete` removes again.
---@param work the path given to `install`
---@param name the bookmark name
function M.add_bookmark(work: string, name: string)
    local names = M.bookmarks(work)
    table.insert(names, name)
    table.insert(names, "")
    assert(fs.write(`{work}/bin/bookmarks`, table.concat(names, "\n")))
end

---Read the calls the fixture's `jj` or `git` logged, in order, none when it never ran.
---@param work the path given to `install`
---@param name the command whose log to read
function M.calls(work: string, name: Kind): { string }
    local lines: { string } = {}
    for line in (fs.read(`{work}/bin/{name}.log`) or ""):gmatch("([^\n]*)\n") do
        table.insert(lines, line)
    end
    return lines
end

return M
