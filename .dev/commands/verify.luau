--!strict
local backup = require("@lib/pomb/backup")
local command = require("@dev/command")
local forge = require("@lib/pomb/forge")
local json = require("@dev/json")
local os = require("@dev/os")
local vcs = require("@lib/pomb/vcs")

local HOST = "green-box"
local PUBLIC_URL = "https://pomb.chip.network"
local WORKTREES = ".dev/worktrees/"
local SHORT = 12
local QUIET: os.RunOpts = { stderr = "null" }

type Flags = {
    ---a backup file name or a path under the backups folder
    backup: string?,
    ---worktrees and workspaces to remove
    cleanup: { string }?,
    ---branches to delete even when not merged
    delete_branch: { string }?,
}

type Args = {
    ---the release sha
    sha: string,
    ---more worktrees to clean up, after the cleanup flag
    worktree: { string }?,
}

type CleanupOpts = {
    ---the project's repository root
    repo: string,
    ---the remote of record
    remote_name: string,
    ---the branches to delete even when not merged, by name
    forced: { [string]: boolean },
}

type Scan = {
    ---the schema and listening lines, in journal order
    schema: { string },
    ---the last AI start line
    start: string?,
    ---how many lines hold prompt or reply text
    leaks: number,
}

local function trim(text: string): string
    return (text:gsub("^%s+", ""):gsub("%s+$", ""))
end

local function git(repo: string, argv: { string }): { string }
    local words = { "git", "-C", repo }
    for _, word in ipairs(argv) do
        words[#words + 1] = word
    end
    return words
end

local function remote(script: string): string
    local out = os.capture({ "ssh", HOST, script })
    return out
end

local function sha256(data: string): string
    local out = os.capture_input({ "shasum", "-a", "256" }, data, QUIET)
    return out:match("^(%x+)") or ""
end

local function decode(text: string): { [string]: unknown }
    local ok, doc = pcall(json.decode, text)
    if ok and type(doc) == "table" then
        return doc
    end
    return {}
end

local function members(value: unknown): { [unknown]: unknown }
    if type(value) == "table" then
        -- A decoded JSON object or array is a plain table
        return value :: { [unknown]: unknown }
    end
    return {}
end

local function text_of(value: unknown): string
    if type(value) == "string" then
        return value
    end
    return ""
end

local function or_none(value: string): string
    return if value ~= "" then value else "none"
end

local function ai_url_set(environment: string): boolean
    local value = (` {environment}`):match('[%s"]POMB_AI_URL=([^%s"]*)')
    return value ~= nil and value ~= ""
end

local function is_start_line(line: string): boolean
    local START_HEAD = "pomb: AI calls go to "
    local START_TAIL = " with model "
    local head, last = line:find(START_HEAD, 1, true)
    if head == nil or last == nil then
        return false
    end
    return line:find(START_TAIL, last + 1, true) ~= nil
end

local function is_leak_line(line: string): boolean
    ---Prompt tags that must never reach the journal.
    local LEAK_TAGS = { "<instructions>", "<card prompt_version=", "<part kind=" }
    ---Reply keys that must never reach the journal.
    local LEAK_KEYS = { "brief", "reply", "actions" }
    for _, tag in ipairs(LEAK_TAGS) do
        if line:find(tag, 1, true) then
            return true
        end
    end
    for _, key in ipairs(LEAK_KEYS) do
        if line:find(`"{key}\\?"%s*:`) then
            return true
        end
    end
    return false
end

local function scan_journal(journal: string): Scan
    local scan: Scan = { schema = {}, start = nil, leaks = 0 }
    for line in (`{journal}\n`):gmatch("([^\n]*)\n") do
        if is_leak_line(line) then
            scan.leaks += 1
            continue
        end
        local lowered = line:lower()
        if lowered:find("schema", 1, true) or lowered:find("listening", 1, true) then
            scan.schema[#scan.schema + 1] = line
        end
        if is_start_line(line) then
            scan.start = line
        end
    end
    return scan
end

local function login_case(public: string, location: string): (boolean, string)
    if public == "200" then
        return true, "The public /login page answered 200, the passkey sign-in page."
    elseif public == "303" and location == "/" then
        return true, "The /login page redirected to /, with no sign-in, as --auth none allows."
    elseif public == "303" and location == "/setup" then
        return true, "The /login page redirected to /setup, as expected before the first passkey."
    end
    return false,
        ("The public /login page answered with status %s and location %s."):format(
            or_none(public),
            or_none(location)
        )
end

local function login_probe(): (boolean, string)
    local headers =
        os.capture({ "curl", "-s", "-o", "/dev/null", "-D", "-", `{PUBLIC_URL}/login` }, QUIET)
    local public, location = "", ""
    local first = true
    for line in headers:gsub("\r", ""):gmatch("[^\n]+") do
        if first then
            public = line:match("^%S+%s+(%S+)") or ""
            first = false
        elseif location == "" then
            location = line:match("^[Ll][Oo][Cc][Aa][Tt][Ii][Oo][Nn]:%s*(%S+)") or ""
        end
    end
    return login_case(public, location)
end

local function retire_branch(branch: string, opts: CleanupOpts): boolean
    local repo, remote_name, forced = opts.repo, opts.remote_name, opts.forced
    local ancestor = git(repo, { "merge-base", "--is-ancestor", branch, `{remote_name}/main` })
    local deleted = false
    if os.run(ancestor) == 0 then
        if os.run(git(repo, { "branch", "-q", "-d", branch })) == 0 then
            command.say(("Deleted branch %s, which was merged."):format(branch))
            deleted = true
        end
    elseif forced[branch] then
        if os.run(git(repo, { "branch", "-q", "-D", branch })) == 0 then
            command.say(("Deleted branch %s by force."):format(branch))
            deleted = true
        end
    else
        command.say(
            ("Kept branch %s, which is not merged, so pass --delete-branch %s to delete it."):format(
                branch,
                branch
            )
        )
    end
    return deleted
end

local function cleanup_workspace(name: string, path: string, opts: CleanupOpts)
    local removed, why = vcs.remove_workspace(opts.repo, name)
    if not removed then
        command.say(
            ("Skipped %s, which could not be removed, and dev ws rm said: %s."):format(
                path,
                why or ""
            )
        )
        return
    end
    command.say(("Removed %s."):format(path))
    local ref = os.run(git(opts.repo, { "show-ref", "--verify", "-q", `refs/heads/{name}` }), QUIET)
    if ref == 0 and retire_branch(name, opts) then
        local problem = vcs.delete_bookmark(opts.repo, name)
        if problem then
            command.note(problem)
        end
    end
end

local function cleanup_worktree(worktree: string, opts: CleanupOpts)
    local repo = opts.repo
    worktree = worktree:gsub("/+$", "")
    local workspace, listed = vcs.named_workspace(repo, worktree)
    if workspace then
        cleanup_workspace(workspace.name, workspace.path, opts)
        return
    end
    local under = worktree:sub(1, #WORKTREES) == WORKTREES
        or worktree:sub(1, #repo + 1 + #WORKTREES) == `{repo}/{WORKTREES}`
    if not under and not listed then
        command.say(
            `Skipped {worktree}, which is not under .dev/worktrees, and dev ws ls failed, so it may be a dev ws workspace.`
        )
        return
    end
    if not under then
        command.say(
            ("Skipped %s, which is not under .dev/worktrees or a dev ws workspace."):format(
                worktree
            )
        )
        return
    end
    local path = if worktree:sub(1, 1) == "/" then worktree else `{repo}/{worktree}`
    local head = os.capture(git(path, { "symbolic-ref", "--short", "-q", "HEAD" }), QUIET)
    local branch = trim(head)
    local removal = git(repo, { "worktree", "remove", "--force", worktree })
    local reason, removed = os.capture(removal, { stderr = "stdout" })
    if removed ~= 0 then
        local why = trim(reason):gsub("%s*\n%s*", " "):gsub("%.$", "")
        command.say(
            ("Skipped %s, which could not be removed, and git said: %s."):format(worktree, why)
        )
        return
    end
    command.say(("Removed %s."):format(worktree))
    if branch ~= "" then
        retire_branch(branch, opts)
    end
end

return command({
    summary = "Check a release on green-box, and clean up its worktrees",
    remote = false,
    positional = true,
    flags = {
        {
            name = "backup",
            kind = "string",
            help = "a backup file name or a path under /var/lib/pomb-backups/",
        },
        {
            name = "cleanup",
            kind = "string",
            repeatable = true,
            help = "a .dev/worktrees/* worktree or a dev ws workspace to remove, and more after the sha",
        },
        {
            name = "delete-branch",
            kind = "string",
            repeatable = true,
            help = "a branch to delete even when not merged",
        },
    },
    args = {
        { name = "sha", required = true, help = "the release sha" },
        { name = "worktree", list = true, help = "more worktrees to clean up, after --cleanup" },
    },
    long = [[
Read-only checks against the live service over ssh, each printed as PASS or FAIL: build_sha equals the release sha, prod app.js equals the release tree's, a cross-site POST gets 403, the journal shows the schema and listening lines, the AI start check holds (with a non-blank POMB_AI_URL in the pomb.service Environment the journal since the last start must hold the line pomb: AI calls go to HOST with model MODEL, which is printed, and with none it must hold no such line), the leak check holds (no journal line since the last start holds a prompt tag or a reply key, and a failure prints how many lines matched, never a line), public /login answers as an install should, OpenAPI servers[0].url is the public URL, and a bad Bearer token gets code token_invalid. --backup takes a file name or a path under /var/lib/pomb-backups/, and also checks that the named database copy exists on the host. Any FAIL exits non-zero and nothing else happens.
The --cleanup flag removes the named .dev/worktrees/* worktrees and the named dev ws workspaces (a name or a path that dev ws ls lists, removed with dev ws rm, which keeps one holding unsaved changes and says why), and deletes their branches when fully merged into main on the remote of record, and --delete-branch forces named branches too. A word that is not under .dev/worktrees is skipped with a sentence saying dev ws ls failed when that command fails, since it cannot tell whether the word is a dev ws workspace. Words after the sha that follow --cleanup name more worktrees or workspaces.
]],
    run = function(opts: Flags, args: Args, ctx: command.Ctx): number
        -- Collect the arguments and the cleanup lists
        local sha_arg = args.sha
        local cleanup: { string } = {}
        for _, worktree in ipairs(opts.cleanup or {}) do
            cleanup[#cleanup + 1] = worktree
        end
        local more = args.worktree or {}
        if #more > 0 and #cleanup == 0 then
            return command.usage_error(ctx, `Unexpected argument {more[1]}.`)
        end
        for _, worktree in ipairs(more) do
            cleanup[#cleanup + 1] = worktree
        end
        local forced: { [string]: boolean } = {}
        for _, branch in ipairs(opts.delete_branch or {}) do
            forced[branch] = true
        end

        -- Resolve the backup and the release commit
        local backup_path: string? = nil
        local backup_arg = opts.backup
        if backup_arg then
            if backup_arg == "" or backup_arg:sub(1, 1) == "-" then
                return command.usage_error(ctx, "The --backup option needs a file name or path.")
            end
            local why
            backup_path, why = backup.resolve(backup_arg)
            if not backup_path then
                return command.die(why or "")
            end
        end
        local repo = vcs.repo_root(ctx.root) or ctx.root
        local remote_name, why = forge.remote(repo)
        if not remote_name then
            command.note(("Dev verify cannot run, because %s."):format(why or ""))
            return 1
        end
        if vcs.fetch(repo, remote_name) ~= 0 then
            return 1
        end
        local sha = vcs.resolve(repo, sha_arg)
        if not sha then
            return command.die(("No commit %s exists."):format(sha_arg))
        end

        -- Count the failed checks
        local failures = 0
        local function check(ok: boolean, sentence: string)
            command.say(("%s %s"):format(if ok then "PASS" else "FAIL", sentence))
            if not ok then
                failures += 1
            end
        end

        -- Check the live build sha
        local live = text_of(decode(remote("curl -s localhost:3000/api/v1/version")).build_sha)
        check(
            live == sha,
            ("The live build sha is %s, and the release sha is %s."):format(or_none(live), sha)
        )

        -- Check the prod app.js against the release tree
        local prod_js = remote("curl -s localhost:3000/static/app.js | shasum -a 256"):match(
            "^(%S+)"
        ) or ""
        local app = vcs.show(repo, sha, "static/app.js")
        if not app then
            command.note(("Dev verify cannot read static/app.js at %s."):format(sha))
            return 1
        end
        local tree_js = sha256(app)
        check(
            prod_js ~= "" and prod_js == tree_js,
            ("The prod app.js hash starts with %s, and the release app.js hash starts with %s."):format(
                or_none(prod_js:sub(1, SHORT)),
                or_none(tree_js:sub(1, SHORT))
            )
        )

        -- Check that a cross-site POST gets 403
        local xsite = trim(
            remote(
                'curl -s -o /dev/null -w "%{http_code}" -X POST -H "Origin: https://evil.example"'
                    .. ' -H "Sec-Fetch-Site: cross-site" localhost:3000/api/boards'
            )
        )
        check(
            xsite == "403",
            ("A cross-site POST got status %s, and 403 is expected."):format(or_none(xsite))
        )

        -- Read the journal since the last start once for the journal checks
        local ai_url = ai_url_set(remote("systemctl show pomb -p Environment --value"))
        local journal = remote(
            'journalctl -u pomb --since "$(systemctl show pomb -p ActiveEnterTimestamp --value)"'
                .. " --no-pager"
        ):gsub("\n+$", "")
        local scan = scan_journal(journal)

        -- Check the journal for the schema and listening lines
        local shown = table.concat(scan.schema, "\n", math.max(1, #scan.schema - 1))
        if shown ~= "" then
            for line in (`{shown}\n`):gmatch("([^\n]*)\n") do
                command.say(`      {line}`)
            end
        end
        local lowered = shown:lower()
        local journal_ok = lowered:find("schema", 1, true) ~= nil
            and lowered:find("listening", 1, true) ~= nil
        check(
            journal_ok,
            if journal_ok
                then "The journal shows schema and listening lines since the last start."
                else "The journal lacks a schema or listening line since the last start."
        )

        -- Check the AI start line against the unit environment
        local start = scan.start
        if start then
            command.say(`      {start}`)
        end
        if ai_url then
            check(
                start ~= nil,
                if start
                    then "The unit sets POMB_AI_URL, and the journal shows the AI start line since the last start."
                    else "The unit sets POMB_AI_URL, and the journal lacks the AI start line since the last start."
            )
        else
            check(
                start == nil,
                if start
                    then "The unit sets no POMB_AI_URL, and the journal shows an AI start line, so the client was set some way verify does not read."
                    else "The unit sets no POMB_AI_URL, and the journal shows no AI start line since the last start."
            )
        end

        -- Check that no prompt or reply text reached the journal
        check(
            scan.leaks == 0,
            if scan.leaks == 0
                then "The journal holds no prompt or reply text since the last start."
                else ("The journal holds %d line(s) with prompt or reply text since the last start, and none is printed."):format(
                    scan.leaks
                )
        )

        -- Check the public login page
        local login_ok, login_detail = login_probe()
        check(login_ok, login_detail)

        -- Check the OpenAPI server URL
        local spec = decode(remote("curl -s localhost:3000/api/v1/openapi.json"))
        local servers = text_of(members(members(spec.servers)[1]).url)
        check(
            servers == PUBLIC_URL,
            ("The OpenAPI servers[0].url is %s, and the public URL is %s."):format(
                or_none(servers),
                PUBLIC_URL
            )
        )

        -- Check that a bad Bearer token is refused
        local token_code = text_of(
            decode(remote('curl -s -H "Authorization: Bearer pomb_nope" localhost:3000/api/boards')).code
        )
        check(
            token_code == "token_invalid",
            ("A bad Bearer token got code %s, and token_invalid is expected."):format(
                or_none(token_code)
            )
        )

        -- Check the named backup exists on the host
        if backup_path then
            local test = { "ssh", HOST, `sudo test -s {os.quote(backup_path)}` }
            local present = os.run(test, { stdout = "null", stderr = "null" }) == 0
            local found = if present then "is present on" else "is missing from"
            check(present, ("The backup %s %s the host."):format(backup_path, found))
        end

        -- Stop on a failed check
        if failures > 0 then
            os.stdout:flush()
            command.note(("\n%d check(s) failed, so the worktrees are untouched."):format(failures))
            return 1
        end
        command.say("\nAll checks passed.")

        -- Remove the named worktrees
        for _, worktree in ipairs(cleanup) do
            cleanup_worktree(worktree, { repo = repo, remote_name = remote_name, forced = forced })
        end
        return 0
    end,
})
