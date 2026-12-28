--!strict
local backup = require("@lib/pomb/backup")
local fs = require("@dev/fs")
local gitenv = require("@lib/pomb/gitenv")
local jjenv = require("@lib/pomb/jjenv")
local os = require("@dev/os")
local runtime = require("@dev/runtime")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local ROOT = testkit.root

os.defaults.env = gitenv.env

local git = gitenv.git
local case = jjenv.case
local Kind = jjenv.Kind

local STUB_HASH = "0123456789abcdef"

type Reply = {
    ---the curl answer, with its line breaks written as backslash escapes
    body: string,
    ---the exit code dev verify must return
    code: number,
    ---the text dev verify must print
    text: string,
}

local function release_fixture(kind: jjenv.Kind): (string, string)
    local dir = assert(fs.realpath(testenv.tempdir()))
    local work = `{dir}/work`
    git(dir, "init", "-q", "--bare", "remote.git")
    git(dir, "clone", "-q", "remote.git", "work")
    git(work, "remote", "rename", "origin", "gerrit")
    git(work, "checkout", "-q", "-b", "main")
    assert(fs.mkdir(`{work}/.dev`))
    assert(fs.symlink(`{ROOT}/.luaurc`, `{work}/.luaurc`))
    for _, name in ipairs(assert(fs.list(`{ROOT}/.dev`))) do
        if name ~= "worktrees" then
            assert(fs.symlink(`{ROOT}/.dev/{name}`, `{work}/.dev/{name}`))
        end
    end
    assert(fs.mkdir(`{work}/static`))
    assert(fs.write(`{work}/static/app.js`, "app\n"))
    git(work, "add", "static/app.js")
    git(work, "commit", "-q", "-m", "release")
    git(work, "push", "-q", "gerrit", "main")
    if kind == Kind.JJ then
        jjenv.install(work)
    end
    return dir, work
end

local login_reply = "HTTP/2 200\\r\\n\\r\\n"

local function write_stubs(dir: string, ssh_body: string?): string
    local bin = `{dir}/bin`
    assert(fs.mkdir(bin, { parents = true }))
    testkit.stub(`{bin}/ssh`, ssh_body or `echo ran >>'{dir}/ssh.log'`)
    testkit.stub(
        `{bin}/curl`,
        table.concat({ `echo "$@" >>'{dir}/curl.log'`, `printf '{login_reply}'` }, "\n")
    )
    testkit.stub(`{bin}/shasum`, table.concat({ "cat >/dev/null", `echo {STUB_HASH}  -` }, "\n"))
    return bin
end

local function verify_with_fake_ssh(args: { string }): (number, string, string?)
    local dir = assert(fs.realpath(testenv.tempdir()))
    local bin = write_stubs(dir)
    local _, code, err = testenv.command(ROOT, args, {
        env = { PATH = `{bin}:{os.getenv("PATH") or ""}` },
    })
    local ssh = fs.read(`{dir}/ssh.log`)
    fs.remove(dir, { recursive = true })
    return code, err, ssh
end

local BASE_JOURNAL = "pomb: schema v1\npomb: listening on 3000"

local function journal_ssh_body(sha: string, environment: string, journal: string): string
    return table.concat({
        'case "$*" in',
        `*version*) echo '\{"build_sha":"{sha}"}' ;;`,
        `*app.js*) echo {STUB_HASH} ;;`,
        "*http_code*) printf 403 ;;",
        `*pomb_nope*) echo '\{"code":"token_invalid"}' ;;`,
        `*openapi*) echo '\{"servers":[\{"url":"https://pomb.chip.network"}]}' ;;`,
        `*Environment*) echo '{environment}' ;;`,
        "*journalctl*) cat <<'JOURNAL'",
        journal,
        "JOURNAL",
        ";;",
        "*sudo\\ test*) exit 0 ;;",
        "esac",
    }, "\n")
end

local function passing_ssh_body(sha: string): string
    return journal_ssh_body(sha, "", BASE_JOURNAL)
end

local function verify_on_release_fixture(
    kind: jjenv.Kind,
    args: { string }?,
    ssh_for: ((sha: string) -> string)?,
    setup: ((work: string) -> ())?,
    inspect: ((work: string) -> ())?
): (number, string, string?, string)
    local dir, work = release_fixture(kind)
    if setup then
        setup(work)
    end
    local head = os.capture({ "git", "-C", work, "rev-parse", "HEAD" })
    local bin = write_stubs(dir, ssh_for and ssh_for(assert(head:match("%x+"))))
    local argv = { "dev", "verify" }
    for _, word in ipairs(args or { "HEAD" }) do
        argv[#argv + 1] = (word:gsub("@dir@", dir))
    end
    local both = `{dir}/both.txt`
    local path = `{bin}:{os.getenv("PATH") or ""}`
    if kind == Kind.JJ then
        path = `{work}/bin:{path}`
    end
    local code = os.run(argv, {
        cwd = work,
        env = { PATH = path },
        stdout = both,
        stderr = "stdout",
    })
    local text = assert(fs.read(both))
    local curl = fs.read(`{dir}/curl.log`)
    local jj = if kind == Kind.JJ then table.concat(jjenv.calls(work, "jj"), "\n") else ""
    if inspect then
        inspect(work)
    end
    fs.remove(dir, { recursive = true })
    return code, text, curl, jj
end

test("backup resolves a bare file name under the backup directory", function()
    local path, why = backup.resolve("pomb-1.redb")
    eq(path, "/var/lib/pomb-backups/pomb-1.redb")
    eq(why, nil)
end)

test("backup resolves a full path under the backup directory", function()
    local path, why = backup.resolve("/var/lib/pomb-backups/pomb-1.redb")
    eq(path, "/var/lib/pomb-backups/pomb-1.redb")
    eq(why, nil)
end)

test("backup refuses an absolute path outside the backup directory", function()
    local path, why = backup.resolve("/etc/passwd")
    eq(path, nil)
    local expected = "The --backup argument must be a file name or a path under "
        .. "/var/lib/pomb-backups, not /etc/passwd."
    eq(why, expected)
end)

test("backup refuses a path that climbs out of the backup directory", function()
    local path = backup.resolve("/var/lib/pomb-backups/../secrets")
    eq(path, nil)
    eq(backup.resolve("../secrets"), nil)
end)

test("backup refuses an empty argument and the bare directory", function()
    eq(backup.resolve(""), nil)
    eq(backup.resolve("/var/lib/pomb-backups/"), nil)
end)

test("bare_backup_usage refuses a --backup with no value before any ssh check", function()
    local cases: { { string } } = {
        { "verify", "HEAD", "--backup" },
        { "verify", "HEAD", "--backup", "" },
        { "verify", "HEAD", "--backup", "--cleanup", ".dev/worktrees/x" },
    }
    for _, args in ipairs(cases) do
        local code, _, ssh = verify_with_fake_ssh(args)
        eq(code, 2)
        eq(ssh, nil)
    end
end)

case("the verify login probe uses the curl on path", function(kind: jjenv.Kind)
    local code, text, curl = verify_on_release_fixture(kind)
    eq(code, 1)
    ok(curl ~= nil and curl:find("https://pomb.chip.network/login", 1, true) ~= nil, text)
end)

case("the verify summary follows every check line in one file", function(kind: jjenv.Kind)
    local code, text = verify_on_release_fixture(kind)
    local lines: { string } = {}
    for line in text:gmatch("[^\n]+") do
        lines[#lines + 1] = line
    end
    eq(code, 1)
    local expected = "check(s) failed, so the worktrees are untouched."
    ok(lines[#lines]:find(expected, 1, true) ~= nil, text)
    local checks = 0
    for i, line in ipairs(lines) do
        if line:match("^PASS ") or line:match("^FAIL ") then
            checks += 1
            ok(i < #lines, text)
        end
    end
    ok(checks > 0, text)
end)

local function is_sentence(line: string): boolean
    return line:match("^[A-Z%d].*%.$") ~= nil and not line:find(";", 1, true)
end

local function assert_every_line_is_a_sentence(text: string)
    for line in text:gmatch("[^\n]+") do
        if line:sub(1, 1) ~= " " then
            local body = line:match("^PASS (.+)$") or line:match("^FAIL (.+)$") or line
            ok(is_sentence(body), line)
        end
    end
end

case("verify messages are full sentences on every printed line", function(kind: jjenv.Kind)
    local _, text = verify_on_release_fixture(kind)
    assert_every_line_is_a_sentence(text)
end)

case("verify messages are full sentences when every check passes", function(kind: jjenv.Kind)
    local code, text, _, jj = verify_on_release_fixture(kind, {
        "HEAD",
        "--backup",
        "pomb-1.redb",
        "--cleanup",
        ".dev/worktrees/absent",
        "/elsewhere/x",
    }, passing_ssh_body)
    eq(code, 0, text)
    eq(jj:find("file show -r", 1, true) ~= nil, kind == Kind.JJ)
    eq(jj:find("git fetch --remote gerrit", 1, true) ~= nil, kind == Kind.JJ)
    ok(text:find("All checks passed.", 1, true) ~= nil, text)
    ok(text:find("Skipped .dev/worktrees/absent", 1, true) ~= nil, text)
    ok(text:find("Skipped /elsewhere/x", 1, true) ~= nil, text)
    assert_every_line_is_a_sentence(text)
end)

case("verify messages are full sentences when the commit is missing", function(kind: jjenv.Kind)
    local code, text = verify_on_release_fixture(kind, { "nope" })
    eq(code, 1)
    ok(text:find("No commit nope exists.", 1, true) ~= nil, text)
    assert_every_line_is_a_sentence(text)
end)

local function add_worktrees(work: string)
    git(work, "worktree", "add", "-q", "-b", "merged-branch", ".dev/worktrees/merged", "HEAD")
    git(work, "worktree", "add", "-q", "-b", "kept-branch", ".dev/worktrees/kept", "HEAD")
    git(work, "worktree", "add", "-q", "-b", "forced-branch", ".dev/worktrees/forced", "HEAD")
    git(`{work}/.dev/worktrees/kept`, "commit", "-q", "--allow-empty", "-m", "kept")
    git(`{work}/.dev/worktrees/forced`, "commit", "-q", "--allow-empty", "-m", "forced")
end

case(
    "verify messages are full sentences when a real worktree is cleaned up",
    function(kind: jjenv.Kind)
        local code, text = verify_on_release_fixture(kind, {
            "HEAD",
            "--cleanup",
            ".dev/worktrees/merged",
            ".dev/worktrees/kept",
            ".dev/worktrees/forced",
            "--delete-branch",
            "forced-branch",
        }, passing_ssh_body, add_worktrees)
        eq(code, 0)
        local expected = {
            "Removed .dev/worktrees/merged.",
            "Deleted branch merged-branch, which was merged.",
            "Removed .dev/worktrees/kept.",
            "Kept branch kept-branch, which is not merged, so pass --delete-branch kept-branch to delete it.",
            "Removed .dev/worktrees/forced.",
            "Deleted branch forced-branch by force.",
        }
        for _, line in ipairs(expected) do
            ok(text:find(line, 1, true) ~= nil, text)
        end
        assert_every_line_is_a_sentence(text)
    end
)

type WsOptions = {
    ---dev ws rm refuses every removal
    refuse: boolean?,
    ---dev ws ls exits 1
    ls_fails: boolean?,
    ---the branch of the workspace holds a commit that is not on main
    unmerged: boolean?,
}

type WsState = {
    ---the workspace folder exists
    folder: boolean,
    ---the git branch of the same name exists
    branch: boolean,
    ---the jj bookmark of the same name is listed
    bookmark: boolean,
}

local WS_REFUSAL = "The folder holds changes that are in no commit."

local function ws_setup(options: WsOptions): (work: string) -> ()
    return function(work: string)
        local dir = fs.dirname(work)
        assert(fs.mkdir(`{dir}/bin`, { parents = true }))
        local rows: { string } = {}
        for _, name in ipairs({ "card1234", "other" }) do
            local ws = `{dir}/ws/{name}`
            assert(fs.mkdir(ws, { parents = true }))
            git(work, "branch", name, "HEAD")
            if fs.exists(`{work}/.jj`) then
                jjenv.add_bookmark(work, name)
            end
            table.insert(rows, `{name}\t{ws}`)
        end
        table.insert(rows, "")
        assert(fs.write(`{dir}/ws-list`, table.concat(rows, "\n")))
        if options.unmerged then
            git(work, "checkout", "-q", "card1234")
            git(work, "commit", "-q", "--allow-empty", "-m", "unmerged")
            git(work, "checkout", "-q", "main")
        end
        local marks = { refuse = options.refuse, ["ls-fails"] = options.ls_fails }
        for mark, wanted in pairs(marks) do
            if wanted then
                assert(fs.write(`{dir}/{mark}`, ""))
            end
        end
        local stub = table.concat({
            "#!/bin/sh",
            ('[ "$1" = ws ] || exec \'%s\' "$@"'):format(runtime.exe),
            `echo "$*" >>'{dir}/wscalls'`,
            `if [ "$2" = ls ]; then [ ! -e '{dir}/ls-fails' ] || exit 1; cat '{dir}/ws-list'; exit 0; fi`,
            `if [ -e '{dir}/refuse' ]; then echo '{WS_REFUSAL}'; exit 1; fi`,
            ([[rm -rf "$(awk -F'\t' -v n="$3" '$1 == n { print $2 }' '%s/ws-list')"]]):format(dir),
            "",
        }, "\n")
        assert(fs.write(`{dir}/bin/dev`, stub))
        assert(os.run({ "chmod", "755", `{dir}/bin/dev` }) == 0)
    end
end

local function ws_state(kind: jjenv.Kind, work: string, name: string): WsState
    local _, code =
        os.capture({ "git", "-C", work, "show-ref", "--verify", "-q", `refs/heads/{name}` })
    local bookmark = false
    for _, listed in ipairs(if kind == Kind.JJ then jjenv.bookmarks(work) else {}) do
        bookmark = bookmark or listed == name
    end
    return {
        folder = fs.exists(`{fs.dirname(work)}/ws/{name}`),
        branch = code == 0,
        bookmark = bookmark,
    }
end

local function ws_calls(work: string): { string }
    local calls: { string } = {}
    for line in (fs.read(`{fs.dirname(work)}/wscalls`) or ""):gmatch("[^\n]+") do
        table.insert(calls, line)
    end
    return calls
end

local function has_call(calls: { string }, wanted: string): boolean
    return table.find(calls, wanted) ~= nil
end

---The state of a workspace that was removed with its branch and bookmark.
local REMOVED: WsState = { folder = false, branch = false, bookmark = false }

local function kept_state(kind: jjenv.Kind): WsState
    return { folder = true, branch = true, bookmark = kind == Kind.JJ }
end

local function verify_ws(
    kind: jjenv.Kind,
    words: { string },
    options: WsOptions,
    inspect: (work: string) -> ()
): (number, string)
    local args = { "HEAD", "--cleanup" }
    for _, word in ipairs(words) do
        table.insert(args, word)
    end
    local code, text =
        verify_on_release_fixture(kind, args, passing_ssh_body, ws_setup(options), inspect)
    eq(code, 0, text)
    assert_every_line_is_a_sentence(text)
    return code, text
end

local function bookmark_deletes(kind: jjenv.Kind, work: string): { string }
    local found: { string } = {}
    for _, call in ipairs(if kind == Kind.JJ then jjenv.calls(work, "jj") else {}) do
        if call:find("bookmark delete", 1, true) then
            table.insert(found, call)
        end
    end
    return found
end

case(
    "verify removes a dev ws workspace by name with its folder, merged branch and bookmark",
    function(kind: jjenv.Kind)
        local _, text = verify_ws(kind, { "card1234" }, {}, function(work: string)
            eq(ws_state(kind, work, "card1234"), REMOVED)
            eq(ws_state(kind, work, "other"), kept_state(kind))
            local calls = ws_calls(work)
            ok(has_call(calls, "ws rm card1234"), table.concat(calls, "\n"))
            ok(not has_call(calls, "ws rm other"), table.concat(calls, "\n"))
            local deletes = bookmark_deletes(kind, work)
            eq(deletes, if kind == Kind.JJ then { "--no-pager bookmark delete card1234" } else {})
        end)
        ok(text:find("/ws/card1234.", 1, true) ~= nil, text)
        ok(text:find("Deleted branch card1234, which was merged.", 1, true) ~= nil, text)
    end
)

case(
    "verify keeps the folder, branch and bookmark of a dev ws workspace that dev ws rm refuses",
    function(kind: jjenv.Kind)
        local _, text = verify_ws(kind, { "card1234" }, { refuse = true }, function(work: string)
            eq(ws_state(kind, work, "card1234"), kept_state(kind))
            eq(ws_state(kind, work, "other"), kept_state(kind))
            local calls = ws_calls(work)
            ok(has_call(calls, "ws rm card1234"), table.concat(calls, "\n"))
            ok(not has_call(calls, "ws rm other"), table.concat(calls, "\n"))
            eq(bookmark_deletes(kind, work), {})
        end)
        local why = `which could not be removed, and dev ws rm said: {WS_REFUSAL}`
        ok(text:find(why, 1, true) ~= nil, text)
        ok(text:find("Deleted branch", 1, true) == nil, text)
    end
)

case("verify removes a dev ws workspace named by its path", function(kind: jjenv.Kind)
    local _, text = verify_ws(kind, { "@dir@/ws/card1234" }, {}, function(work: string)
        eq(ws_state(kind, work, "card1234"), REMOVED)
        eq(ws_state(kind, work, "other"), kept_state(kind))
        local calls = ws_calls(work)
        ok(has_call(calls, "ws rm card1234"), table.concat(calls, "\n"))
        ok(not has_call(calls, "ws rm other"), table.concat(calls, "\n"))
    end)
    ok(text:find("Deleted branch card1234, which was merged.", 1, true) ~= nil, text)
end)

case(
    "verify keeps the unmerged branch and bookmark of a removed dev ws workspace",
    function(kind: jjenv.Kind)
        local _, text = verify_ws(kind, { "card1234" }, { unmerged = true }, function(work: string)
            eq(
                ws_state(kind, work, "card1234"),
                { folder = false, branch = true, bookmark = kind == Kind.JJ }
            )
            eq(ws_state(kind, work, "other"), kept_state(kind))
            eq(bookmark_deletes(kind, work), {})
        end)
        local advice =
            "Kept branch card1234, which is not merged, so pass --delete-branch card1234 to delete it."
        ok(text:find(advice, 1, true) ~= nil, text)
    end
)

case(
    "verify deletes the unmerged branch and bookmark of a dev ws workspace that --delete-branch names",
    function(kind: jjenv.Kind)
        local words = { "card1234", "--delete-branch", "card1234" }
        local _, text = verify_ws(kind, words, { unmerged = true }, function(work: string)
            eq(ws_state(kind, work, "card1234"), REMOVED)
            eq(ws_state(kind, work, "other"), kept_state(kind))
            local deletes = bookmark_deletes(kind, work)
            eq(deletes, if kind == Kind.JJ then { "--no-pager bookmark delete card1234" } else {})
        end)
        ok(text:find("Deleted branch card1234 by force.", 1, true) ~= nil, text)
    end
)

case("verify skips a word that dev ws ls cannot list and says so", function(kind: jjenv.Kind)
    local _, text = verify_ws(kind, { "card1234" }, { ls_fails = true }, function(work: string)
        eq(ws_state(kind, work, "card1234"), kept_state(kind))
        eq(ws_state(kind, work, "other"), kept_state(kind))
        local calls = ws_calls(work)
        ok(has_call(calls, "ws ls"), table.concat(calls, "\n"))
        ok(not has_call(calls, "ws rm card1234"), table.concat(calls, "\n"))
        eq(bookmark_deletes(kind, work), {})
    end)
    local why =
        "Skipped card1234, which is not under .dev/worktrees, and dev ws ls failed, so it may be a dev ws workspace."
    ok(text:find(why, 1, true) ~= nil, text)
end)

case("verify messages are full sentences when the backup is refused", function(kind: jjenv.Kind)
    local code, text = verify_on_release_fixture(kind, { "HEAD", "--backup", "/etc/passwd" })
    eq(code, 1)
    ok(text:find("The --backup argument must be a file name", 1, true) ~= nil, text)
    assert_every_line_is_a_sentence(text)
end)

case("verify messages are full sentences when it cannot run", function(kind: jjenv.Kind)
    local code, text = verify_on_release_fixture(kind, { "HEAD" }, nil, function(work: string)
        git(work, "config", "forge.remote", "nosuch")
    end)
    eq(code, 1)
    ok(text:find("Dev verify cannot run, because", 1, true) ~= nil, text)
    assert_every_line_is_a_sentence(text)
end)

case("verify messages are full sentences for every login answer", function(kind: jjenv.Kind)
    local replies: { Reply } = {
        {
            body = "HTTP/2 303\\r\\nlocation: /\\r\\n\\r\\n",
            code = 0,
            text = "redirected to /, with no sign-in",
        },
        {
            body = "HTTP/2 303\\r\\nlocation: /setup\\r\\n\\r\\n",
            code = 0,
            text = "redirected to /setup",
        },
        {
            body = "HTTP/2 500\\r\\n\\r\\n",
            code = 1,
            text = "answered with status 500 and location none",
        },
    }
    for _, reply in ipairs(replies) do
        login_reply = reply.body
        local code, text = verify_on_release_fixture(kind, { "HEAD" }, passing_ssh_body)
        eq(code, reply.code)
        ok(text:find(reply.text, 1, true) ~= nil, text)
        assert_every_line_is_a_sentence(text)
    end
    login_reply = "HTTP/2 200\\r\\n\\r\\n"
end)

local START_LINE = "pomb: AI calls go to 127.0.0.1 with model review"
local JOB_LINE = "pomb: ai review card=abc prompt_version=4 prompt_tokens=729 completion_tokens=12"

local function golden(name: string): string
    return (assert(fs.read(`{ROOT}/tests/golden/{name}`)):gsub("\n+$", ""))
end

local function verify_journal(
    kind: jjenv.Kind,
    environment: string,
    journal: string
): (number, string)
    local code, text = verify_on_release_fixture(kind, { "HEAD" }, function(sha: string): string
        return journal_ssh_body(sha, environment, journal)
    end)
    assert_every_line_is_a_sentence(text)
    return code, text
end

local function count_marker_lines(text: string): number
    local count = 0
    for line in text:gmatch("[^\n]+") do
        if
            line:find("^<instructions>")
            or line:find("^<card prompt_version=")
            or line:find("^<part kind=")
            or line:find('^{"%a+": ')
        then
            count += 1
        end
    end
    return count
end

case(
    "verify passes the AI start check when the unit sets the URL and the line is there",
    function(kind: jjenv.Kind)
        local journal = `{BASE_JOURNAL}\n{START_LINE}\n{JOB_LINE}`
        local code, text =
            verify_journal(kind, "A=b POMB_AI_URL=http://127.0.0.1:8081/v1 C=d", journal)
        eq(code, 0, text)
        ok(text:find(`      {START_LINE}\n`, 1, true) ~= nil, text)
        ok(
            text:find(
                "PASS The unit sets POMB_AI_URL, and the journal shows the AI start line",
                1,
                true
            ) ~= nil,
            text
        )
        ok(text:find("PASS The journal holds no prompt or reply text", 1, true) ~= nil, text)
    end
)

case(
    "verify fails the AI start check when the unit sets the URL and the line is not there",
    function(kind: jjenv.Kind)
        local wrong: { string } = {
            BASE_JOURNAL,
            `{BASE_JOURNAL}\npomb: AI calls go to 127.0.0.1`,
            `{BASE_JOURNAL}\npomb: with model review, AI calls go to 127.0.0.1`,
        }
        for _, journal in ipairs(wrong) do
            local code, text = verify_journal(kind, 'A=b "POMB_AI_URL=http://x y"', journal)
            eq(code, 1, text)
            ok(
                text:find(
                    "FAIL The unit sets POMB_AI_URL, and the journal lacks the AI start line",
                    1,
                    true
                ) ~= nil,
                text
            )
        end
    end
)

case("verify treats a missing or blank URL as no AI client", function(kind: jjenv.Kind)
    local unset: { string } =
        { "", "A=b C=d", "POMB_AI_URL=", 'A=b "POMB_AI_URL=" C=d', "XPOMB_AI_URL=http://x" }
    for _, environment in ipairs(unset) do
        local code, text = verify_journal(kind, environment, BASE_JOURNAL)
        eq(code, 0, text)
        ok(
            text:find(
                "PASS The unit sets no POMB_AI_URL, and the journal shows no AI start line",
                1,
                true
            ) ~= nil,
            text
        )
        code, text = verify_journal(kind, environment, `{BASE_JOURNAL}\n{START_LINE}`)
        eq(code, 1, text)
        ok(text:find(`      {START_LINE}\n`, 1, true) ~= nil, text)
        ok(
            text:find(
                "FAIL The unit sets no POMB_AI_URL, and the journal shows an AI start line",
                1,
                true
            ) ~= nil,
            text
        )
    end
end)

case(
    "verify fails the leak check on a golden prompt and counts its lines",
    function(kind: jjenv.Kind)
        local prompts = { "ai_review/prompt.txt", "ai_chat/prompt.txt" }
        for _, name in ipairs(prompts) do
            local prompt = golden(name)
            local expected = count_marker_lines(prompt)
            ok(expected > 1, name)
            for _, environment in ipairs({ "", "POMB_AI_URL=http://x" }) do
                local start = if environment == "" then "" else `{START_LINE}\n`
                local journal = `{BASE_JOURNAL}\n{start}{prompt}`
                local code, text = verify_journal(kind, environment, journal)
                eq(code, 1, text)
                ok(
                    text:find(
                        `FAIL The journal holds {expected} line(s) with prompt or reply text`,
                        1,
                        true
                    ) ~= nil,
                    text
                )
                ok(text:find("<instructions>", 1, true) == nil, text)
                ok(text:find("<part kind=", 1, true) == nil, text)
                ok(text:find("<card prompt_version=", 1, true) == nil, text)
            end
        end
    end
)

case(
    "verify fails the leak check on a golden reply raw and with escaped quotes",
    function(kind: jjenv.Kind)
        local escaped = golden("ai_chat/actions_01.json")
        local raw = escaped:gsub('\\"', '"')
        ok(escaped:find('\\"reply\\":', 1, true) ~= nil, escaped)
        ok(raw:find('"reply":', 1, true) ~= nil and raw:find('\\"', 1, true) == nil, raw)
        for _, reply in ipairs({ escaped, raw, '{"brief" : "x"}', '{"actions":[]}' }) do
            local code, text = verify_journal(kind, "", `{BASE_JOURNAL}\n{reply}`)
            eq(code, 1, text)
            ok(
                text:find("FAIL The journal holds 1 line(s) with prompt or reply text", 1, true)
                    ~= nil,
                text
            )
            ok(text:find("Docs describe", 1, true) == nil, text)
            ok(text:find("brief", 1, true) == nil, text)
            ok(text:find("actions", 1, true) == nil, text)
        end
    end
)

case("verify prints no leak line even when it holds the schema word", function(kind: jjenv.Kind)
    local journal = `<instructions> schema listening\n{BASE_JOURNAL}`
    local code, text = verify_journal(kind, "", journal)
    eq(code, 1, text)
    ok(text:find("holds 1 line(s)", 1, true) ~= nil, text)
    ok(text:find("<instructions>", 1, true) == nil, text)
    ok(text:find("PASS The journal shows schema and listening lines", 1, true) ~= nil, text)
end)

case("verify prints only the last two schema and listening lines", function(kind: jjenv.Kind)
    local journal = `pomb: schema v0\npomb: listening on 2000\n{BASE_JOURNAL}`
    local code, text = verify_journal(kind, "", journal)
    eq(code, 0, text)
    ok(text:find("schema v0", 1, true) == nil, text)
    ok(text:find("listening on 2000", 1, true) == nil, text)
    ok(text:find("      pomb: schema v1\n      pomb: listening on 3000\n", 1, true) ~= nil, text)
end)

case(
    "verify passes every journal check on the start line and a per-job line",
    function(kind: jjenv.Kind)
        local journal =
            `{BASE_JOURNAL}\n{START_LINE}\n{JOB_LINE}\nprompt tokens, a reply and brief actions`
        local code, text = verify_journal(kind, "POMB_AI_URL=http://x", journal)
        eq(code, 0, text)
        ok(text:find("PASS The journal shows schema and listening lines", 1, true) ~= nil, text)
        ok(
            text:find(
                "PASS The unit sets POMB_AI_URL, and the journal shows the AI start line",
                1,
                true
            ) ~= nil,
            text
        )
        ok(text:find("PASS The journal holds no prompt or reply text", 1, true) ~= nil, text)
        ok(text:find("All checks passed.", 1, true) ~= nil, text)
    end
)

case("verify messages are full sentences when the backup is missing", function(kind: jjenv.Kind)
    local missing = function(sha: string): string
        return (passing_ssh_body(sha):gsub("exit 0", "exit 1"))
    end
    local code, text =
        verify_on_release_fixture(kind, { "HEAD", "--backup", "pomb-1.redb" }, missing)
    eq(code, 1)
    ok(text:find("is missing from the host.", 1, true) ~= nil, text)
    assert_every_line_is_a_sentence(text)
end)
