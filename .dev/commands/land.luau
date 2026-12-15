--!nonstrict
-- Strict fails on untyped parameters and string? results of fs and env reads: add Luau types to the signatures and narrow the optionals, then switch to --!strict
local dev_board = require("@dev/board")
local board_land = require("@dev/board/land")
local check = require("@dev/board/check")
local config = require("@dev/config")
local devos = require("@dev/os")
local fs = require("@dev/fs")
local scm = require("@dev/scm")
local text = require("@dev/text")
local cargo = require("@lib/pomb/cargo")
local drain = require("@lib/pomb/drain")
local forge = require("@lib/pomb/forge")
local lock = require("@lib/pomb/lock")
local syncgate = require("@lib/pomb/syncgate")
local vcs = require("@lib/pomb/vcs")
local standalone = require("@dev/standalone")
local dev_command = require("@dev/command")

local ATTEMPTS = 3
local MAIN_MOVED_STATUS = 3
local QUIET = { stderr = "null" }
local STANDALONE_LABEL = "standalone-ok"
local WAIT_INTERVAL_SECS = 30
local WAIT_BOUND_SECS = 21600
local RETRY_TRIES = 5
local RETRY_INTERVAL_SECS = 15
local RELEASE_COLUMN_UNREAD = "release"

local function say(message)
    dev_command.say((message:gsub("\n$", "")))
end

local function warn(message)
    dev_command.note((message:gsub("\n$", "")))
end

local land_lock_repo

local function drop_land_lock()
    if land_lock_repo then
        lock.land.drop(land_lock_repo)
        land_lock_repo = nil
    end
end

local function die(message)
    drop_land_lock()
    dev_command.die(message)
end

local function helper(root, name)
    return root .. "/.dev/helpers/" .. name .. ".luau"
end

local function trim(raw)
    return (raw:gsub("%s+$", ""))
end

local function lines(raw)
    local found = {}
    for line in raw:gmatch("[^\n]+") do
        found[#found + 1] = line
    end
    return found
end

local function git(dir, ...)
    return { "git", "-C", dir, ... }
end

local function run_git(dir, ...)
    return devos.run(git(dir, ...))
end

local function capture(argv, opts, failure)
    local out, code = devos.capture(argv, opts)
    if failure and code ~= 0 then
        die(failure)
    end
    return out, code
end

local function read_git(dir, ...)
    local out, code = capture(git(dir, ...), QUIET)
    return trim(out), code
end

local function versions(dir, rev)
    local manifest = capture(git(dir, "show", rev .. ":Cargo.toml"), QUIET)
    local lockfile = capture(git(dir, "show", rev .. ":Cargo.lock"), QUIET)
    return (cargo.manifest_version(manifest) or "") .. "\n" .. (cargo.lock_version(lockfile) or "")
end

local function listed_files(repo, rev, filter)
    local out = capture(
        git(repo, "diff-tree", "-z", "--no-commit-id", "--name-only", "-r", filter, rev),
        QUIET,
        ("Could not list the files commit %s changes, so nothing landed."):format(rev)
    )
    local found = {}
    for path in out:gmatch("([^\0]+)") do
        found[#found + 1] = path
    end
    return found
end

local function added_files(repo, rev)
    return listed_files(repo, rev, "--diff-filter=A")
end

local function needs_nixcheck(repo, rev)
    for _, path in ipairs(listed_files(repo, rev, "--diff-filter=ACDMRTUXB")) do
        if
            path:find("^tests/")
            or path:find("^%.dev/")
            or path:find("^Cargo%.%a+$")
            or path:find("/Cargo%.%a+$")
        then
            return true
        end
    end
    return false
end

local function card_labels(repo, card)
    local failure = ("Could not read the labels of card %s, so nothing landed."):format(card)
    local argv = { "dev", "board", "ls", "--label", STANDALONE_LABEL }
    local out = capture(argv, { cwd = repo, stderr = "null" }, failure)
    for _, row in ipairs(lines(out)) do
        local id = row:match("^(%S+)")
        if id and (card:sub(1, #id) == id or id:sub(1, #card) == card) then
            return { STANDALONE_LABEL }
        end
    end
    return {}
end

local function main_repo_of(root)
    local out, code = read_git(root, "rev-parse", "--path-format=absolute", "--git-common-dir")
    if code ~= 0 then
        devos.exit(1)
    end
    return (out:gsub("/%.git$", ""))
end

local function forget_jj_workspace(repo, path)
    local listing, code = devos.capture(
        { "jj", "--no-pager", "workspace", "list", "-T", 'name ++ " " ++ root ++ "\\n"' },
        { cwd = repo }
    )
    if code ~= 0 then
        warn(("Could not list jj workspaces, so the workspace at %s is left in jj.\n"):format(path))
        return
    end
    for _, line in ipairs(lines(listing)) do
        local name, ws_root = line:match("^(%S+) (.*)$")
        if ws_root == path then
            local forget = { "jj", "--no-pager", "workspace", "forget", name }
            if devos.run(forget, { cwd = repo }) ~= 0 then
                warn(("Could not forget jj workspace %s.\n"):format(name))
            end
        end
    end
end

local function delete_jj_bookmark(repo, branch)
    local problem = vcs.delete_bookmark(repo, branch)
    if problem then
        warn(problem)
    end
end

local function retire_if_landed(
    repo: string,
    cand: string,
    entry: { path: string?, head: string?, branch: string? }
)
    local path, head, branch = entry.path, entry.head, entry.branch
    if not path or not path:find("/.dev/worktrees/", 1, true) then
        return
    end
    if head ~= cand or not branch then
        return
    end
    local dirty = read_git(path, "status", "--porcelain")
    if dirty ~= "" then
        say(("Kept %s and branch %s because it has uncommitted changes.\n"):format(path, branch))
        return
    end
    if run_git(repo, "worktree", "remove", path) ~= 0 then
        say(
            ("Kept %s and branch %s because git worktree remove refused it.\n"):format(path, branch)
        )
        return
    end
    if fs.is_dir(repo .. "/.jj") then
        forget_jj_workspace(repo, path)
        delete_jj_bookmark(repo, branch)
    end
    if run_git(repo, "show-ref", "--verify", "-q", "refs/heads/" .. branch) == 0 then
        run_git(repo, "branch", "-q", "-D", branch)
    end
    say(("Removed %s and deleted branch %s.\n"):format(path, branch))
end

local function retire_landed_worktrees(repo, cand)
    local listing = devos.capture(git(repo, "worktree", "list", "--porcelain"))
    local entry = {}
    for line in (listing:gsub("\n$", "") .. "\n\n"):gmatch("([^\n]*)\n") do
        if line:sub(1, 9) == "worktree " then
            entry.path = line:sub(10)
        elseif line:sub(1, 5) == "HEAD " then
            entry.head = line:sub(6)
        elseif line:sub(1, 18) == "branch refs/heads/" then
            entry.branch = line:sub(19)
        elseif line == "" then
            retire_if_landed(repo, cand, entry)
            entry = {}
        end
    end
end

local function retire_card_workspace(repo, card)
    local name, path = vcs.card_workspace(repo, card)
    if not name then
        return
    end
    local removed, why = vcs.remove_workspace(repo, name)
    if not removed then
        say(("Kept %s because dev ws rm refused it: %s.\n"):format(path, why))
        return
    end
    if fs.is_dir(repo .. "/.jj") then
        delete_jj_bookmark(repo, name)
    end
    if run_git(repo, "show-ref", "--verify", "-q", "refs/heads/" .. name) == 0 then
        run_git(repo, "branch", "-q", "-D", name)
    end
    say(("Removed %s and deleted its bookmark.\n"):format(path))
end

local function card_in(dir, card)
    local found, message = dev_board.find(scm.workspace(dir))
    if not found then
        return nil, message
    end
    return found:find_card(card)
end

local function workspace_card(root)
    local name = scm.workspace(root):name()
    local found, message = card_in(root, name)
    if not found then
        die(("Cannot land the workspace %s as a card. %s"):format(name, message))
    end
    return found.card.id:sub(1, dev_board.MIN_PREFIX)
end

local function apply(land)
    local repo, wt, remote, cand, base = land.repo, land.wt, land.remote, land.cand, land.base
    local added = run_git(repo, "worktree", "add", "-q", "--detach", wt, base)
    if added ~= 0 then
        drop_land_lock()
        devos.exit(added or 1)
    end
    if land.fork == base then
        if run_git(wt, "reset", "-q", "--hard", cand) ~= 0 then
            die(
                ("Commit %s does not reset onto %s/main, and the worktree is left at %s."):format(
                    land.commit,
                    remote,
                    wt
                )
            )
        end
    elseif devos.run(git(wt, "cherry-pick", cand), { stdout = "null" }) ~= 0 then
        run_git(wt, "cherry-pick", "--abort")
        die(
            ("Commit %s does not apply onto %s/main, and the worktree is left at %s."):format(
                land.commit,
                remote,
                wt
            )
        )
    end
    if remote == "gerrit" then
        local body = devos.capture(git(wt, "log", "-1", "--format=%B", "HEAD"), QUIET)
        local trailers = devos.capture_input(git(wt, "interpret-trailers", "--parse"), body, QUIET)
        if not trailers:find("Change-Id:", 1, true) then
            if not forge.add_change_id(wt, forge.jj_change_id(repo, cand)) then
                die(("Could not add a Change-Id, and the worktree is left at %s."):format(wt))
            end
        end
    end
    return (read_git(wt, "rev-parse", "HEAD"))
end

local function positive_env(name, default)
    local value = tonumber(devos.getenv(name))
    if value and value > 0 then
        return value
    end
    return default
end

local function retried(what, attempt)
    local interval = positive_env("POMB_LAND_RETRY_INTERVAL", RETRY_INTERVAL_SECS)
    local reason
    for tried = 1, RETRY_TRIES do
        local done, why = attempt()
        if done then
            return true, nil
        end
        reason = why
        if tried < RETRY_TRIES then
            local why_failed = reason or "no reason given"
            say(`The {what} failed ({why_failed}), so it is tried again in {interval} seconds.\n`)
            devos.run({ "sleep", tostring(interval) })
        end
    end
    return nil, reason
end

local function note_landed(repo, card, body)
    return retried("landing note", function()
        return devos.run({ "dev", "board", "note", card, body }, { cwd = repo, stderr = "null" })
            == 0
    end)
end

local function move_to_release(repo, card, state)
    local column = RELEASE_COLUMN_UNREAD
    local moved, reason = retried("move to release", function()
        local found, message = card_in(repo, card)
        if not found then
            return nil, message
        end
        column = found.board:release_column()
        return found:move_to_release(state)
    end)
    return moved, reason, column
end

local function finish_landing(repo, card, state, body)
    local noted = note_landed(repo, card, body)
    local moved, reason, column = move_to_release(repo, card, state)
    if not noted then
        warn(
            `Landed, but the landing note on card {card} failed after {RETRY_TRIES} tries, so write it yourself:\n`
        )
        warn(`dev board note {card} "{body}"\n`)
    end
    if not moved then
        local why_failed = reason or "no reason given"
        warn(
            `Landed, but the move of card {card} to release failed after {RETRY_TRIES} tries ({why_failed}), so move the card yourself:\n`
        )
        warn(`dev board move {card} {column}\n`)
    end
end

local function release_running(repo)
    local holder = lock.holder(repo)
    return holder ~= nil and lock.alive(holder)
end

local function wait_for_release(repo)
    local interval = positive_env("POMB_LAND_WAIT_INTERVAL", WAIT_INTERVAL_SECS)
    local bound = positive_env("POMB_LAND_WAIT_BOUND", WAIT_BOUND_SECS)
    local waited = 0
    while true do
        local holder = lock.holder(repo)
        if not holder then
            return
        end
        if not lock.alive(holder) then
            say(
                ("The release lock of batch %s names a process that is gone, so it is taken over.\n"):format(
                    holder.batch
                )
            )
            lock.clear(repo)
            return
        end
        if waited >= bound then
            die(
                ("The release of batch %s still held the release lock after %s seconds, so nothing landed."):format(
                    holder.batch,
                    bound
                )
            )
        end
        say(
            ("Waiting for the release of batch %s (pid %s) to finish before landing.\n"):format(
                holder.batch,
                holder.pid
            )
        )
        devos.nap(interval)
        waited = waited + interval
    end
end

local function take_land_lock(repo, card)
    local interval = positive_env("POMB_LAND_WAIT_INTERVAL", WAIT_INTERVAL_SECS)
    local bound = positive_env("POMB_LAND_WAIT_BOUND", WAIT_BOUND_SECS)
    local waited = 0
    local stalled = 0
    local said_card: string?
    local said_pid: number?
    local said_gate: string?
    land_lock_repo = repo
    while not lock.land.take(repo, card) do
        local holder = lock.land.holder(repo)
        if holder and not lock.land.alive(holder) then
            say(
                ("The land lock of card %s names a process that is gone, so it is taken over.\n"):format(
                    holder.card
                )
            )
            lock.land.clear(repo, holder)
        else
            local moved = holder
                and (holder.card ~= said_card or holder.pid ~= said_pid or holder.gate ~= said_gate)
            if holder and moved then
                said_card, said_pid, said_gate = holder.card, holder.pid, holder.gate
                stalled = 0
            end
            if stalled >= bound then
                die(
                    ("The land of card %s still held the land lock after %s seconds, so nothing landed."):format(
                        holder and holder.card or "?",
                        bound
                    )
                )
            end
            if holder and moved then
                local now = holder.gate and (", now in the %s gate,"):format(holder.gate) or ""
                say(
                    ("Waiting for the land of card %s (pid %s)%s to finish before landing.\n"):format(
                        holder.card,
                        holder.pid,
                        now
                    )
                )
            end
            devos.nap(interval)
            waited = waited + interval
            stalled += interval
        end
    end
    return waited
end

local function check_attribution(root, wt)
    local argv = { "dev", "-l", helper(root, "push_main"), wt, "--check" }
    if devos.run(argv, { cwd = wt }) ~= 0 then
        die(("The attribution check failed, and the worktree is left at %s."):format(wt))
    end
end

local function check_template_sync(wt)
    local drift = syncgate.check(syncgate.runner(wt), wt)
    if drift then
        die(`{drift} So nothing was pushed, and the worktree is left at {wt}.`)
    end
end

local function patch_id(repo, rev)
    local diff, code = devos.capture(git(repo, "diff-tree", "-p", "--root", rev), QUIET)
    if code ~= 0 then
        return nil
    end
    local out = devos.capture_input(git(repo, "patch-id", "--stable"), diff, QUIET)
    return out:match("^(%x+)")
end

local function card_checks(raw)
    local found, inside = {}, false
    for _, line in ipairs(lines(raw)) do
        if line == "checks:" then
            inside = true
        elseif inside then
            local command = line:match("^%- (.+)$")
            if not command then
                break
            end
            found[#found + 1] = command
        end
    end
    return found
end

local function latest_check(raw)
    local latest, latest_run, open
    for _, line in ipairs(lines(raw)) do
        local commit, mode, sum =
            line:match("dev%-check: commit=(%x+) change=%S+ mode=(%S+) rows=%d+ sum=(%x+)")
        if commit then
            latest = { commit = commit, mode = mode, sum = sum, rows = {} }
            if mode == "run" then
                latest_run = latest
            end
            open = latest
        elseif open then
            local index, result = line:match("^%s+(%d+) (%a+) %S+")
            if index then
                open.rows[tonumber(index)] = result
            elseif not line:match("^%s") then
                open = nil
            end
        end
    end
    return latest_run or latest
end

local function review_problem(repo, wt, card, sha)
    local reviewer_token_setting = "board.pomb.reviewer_token"
    local out, code = devos.capture(
        { "dev", "board", "show", card },
        { cwd = repo, stderr = "null" }
    )
    if code ~= 0 then
        die(("Could not read card %s to check its reviews, so nothing was pushed."):format(card))
    end
    local comments = {}
    for _, line in ipairs(lines(out)) do
        local who, body =
            line:match("^%x+%s%s+(.-)%s%s+%S+%s%s+%S+%s%s+%d%d%d%d%-%d%d%-%d%d %d%d:%d%d%s%s+(.*)$")
        if who and (body:find("dev%-review:") or body:find("dev%-claim:")) then
            comments[#comments + 1] = { who = who, body = trim(body) }
        end
    end
    local state = board_land.resolved(comments, { commit = sha, change = "-" }, wt)
    local found = board_land.missing_reviews(comments, state, wt)
    for _, refused in ipairs(board_land.refused_reviews(comments, state, wt)) do
        found[#found + 1] = refused
    end
    if config.user(reviewer_token_setting) ~= nil then
        for _, shared in ipairs(board_land.shared_credentials(comments, state)) do
            found[#found + 1] = ("The %s review by %s was recorded on the credential of %s, which claimed the card. Record a new %s review from a reviewer credential, which a reviewer holds only when its agent name has the form PROJECT/%s-reviewer/CARD."):format(
                shared.kind,
                shared.by,
                shared.claimant,
                shared.kind,
                shared.kind
            )
        end
    end
    if #found == 0 then
        return nil
    end
    return table.concat(found, " ")
end

local function carry_problem(wt, card)
    local found, why = card_in(wt, card)
    if not found then
        return why or "The card could not be read."
    end
    local state, state_why = board_land.state(wt)
    if not state then
        return dev_command.vcs_sentence(state_why or "", wt)
    end
    local comments, message = found.board.backend:comments(found.card.id)
    if not comments then
        return text.sentence(message or "")
    end
    state = board_land.resolved(comments, state, wt)
    local rows = found.card.checks or {}
    local waiver = board_land.review_waiver(wt, rows)
    local carried, carry_why, check_only = board_land.carry({
        root = wt,
        comments = comments,
        state = state,
        rows = rows,
        waiver = waiver,
    })
    if not carried then
        if carry_why then
            return carry_why
        end
        local unproven = board_land.checks_problem(comments, state, rows)
        return unproven or board_land.missing_reviews(comments, state, wt, waiver)[1]
    end
    if check_only then
        return board_land.missing_reviews(comments, state, wt, waiver)[1]
    end
    return nil
end

local function carry_refusal(land, reason)
    local refetched = run_git(land.repo, "fetch", "-q", land.remote)
    local current = read_git(land.repo, "rev-parse", land.remote .. "/main")
    if refetched ~= 0 or current == land.base then
        die(
            ("The check and reviews of card %s could not be carried onto commit %s: %s So nothing was pushed, and the worktree is left at %s."):format(
                land.card,
                land.sha,
                reason or "no reason given",
                land.wt
            )
        )
    end
end

local function judged(record)
    return ("judged dev-check commit %s, mode %s"):format(record.commit, record.mode)
end

local function skip_reason(repo, card, cand)
    local out, code = devos.capture(
        { "dev", "board", "show", card },
        { cwd = repo, stderr = "null" }
    )
    if code ~= 0 then
        return nil, "the card could not be read"
    end
    local record = latest_check(out)
    if not record then
        return nil, "the card has no dev-check note"
    end
    if record.mode ~= "run" then
        return nil, ("its latest dev-check has mode %s (%s)"):format(record.mode, judged(record))
    end
    local checks = card_checks(out)
    if record.sum ~= check.fingerprint(checks) then
        return nil,
            ("the card's checks rows changed since its latest dev-check (%s)"):format(
                judged(record)
            )
    end
    for index, command in ipairs(checks) do
        if not record.rows[index] then
            return nil,
                ("its latest dev-check has no result for row %d, %s (%s)"):format(
                    index,
                    command,
                    judged(record)
                )
        end
    end
    for _, row in ipairs({ "dev --remote lint", "dev --remote test" }) do
        local position
        for index, command in ipairs(checks) do
            if command == row then
                position = index
            end
        end
        if not position then
            return nil, ("its card has no checks row for %s (%s)"):format(row, judged(record))
        end
        if record.rows[position] ~= "pass" then
            return nil,
                ("its latest dev-check has no pass for %s (row %d, %s)"):format(
                    row,
                    position,
                    judged(record)
                )
        end
    end
    if record.commit == cand then
        return ("its latest dev-check passed lint and test on commit %s, mode %s"):format(
            cand,
            record.mode
        )
    end
    local want = patch_id(repo, cand)
    if want and want == patch_id(repo, record.commit) then
        return ("its latest dev-check passed lint and test on commit %s, mode %s, which has the same patch-id"):format(
            record.commit,
            record.mode
        )
    end
    return nil,
        ("its latest dev-check commit %s is not this patch (mode %s)"):format(
            record.commit,
            record.mode
        )
end

local function gates(opts)
    local root, wt, card, attempt, names = opts.root, opts.wt, opts.card, opts.attempt, opts.names
    local logs = assert(fs.mktemp({ prefix = "land-" .. card, dir = true }))
    say(("Attempt %s of %s, with logs in %s.\n"):format(attempt, ATTEMPTS, logs))
    for _, gate in ipairs(names) do
        lock.land.note_gate(land_lock_repo, gate)
        say(("Running dev --remote %s.\n"):format(gate))
        local log = logs .. "/" .. gate .. ".log"
        local ran, code = drain.run({
            gate = gate,
            log = log,
            say = say,
            run = function()
                return devos.capture({ "dev", "-l", helper(root, "gate"), wt, gate, log }, {
                    cwd = wt,
                    env = { DEV_AGENT = "pomb/land/" .. card, DEV_CI_PRIORITY = "1" },
                    stderr = logs .. "/" .. gate .. ".err",
                })
            end,
        })
        if not ran then
            die(
                ("The ci hub was still draining after %s seconds, so dev --remote %s did not run, nothing was pushed, and the worktree is left at %s."):format(
                    code,
                    gate,
                    wt
                )
            )
        end
        if code ~= 0 then
            local err = trim(fs.read(logs .. "/" .. gate .. ".err") or "")
            die(
                ("The dev --remote %s gate did not pass on this worktree: %s, so see %s/%s.log, and the worktree is left at %s."):format(
                    gate,
                    err,
                    logs,
                    gate,
                    wt
                )
            )
        end
        say(("The %s gate ran as ci run %s.\n"):format(gate, trim(ran)))
    end
end

return dev_command({
    summary = "Apply a verified commit onto the remote's main and push it once lint and test pass on ci, and nixcheck too for a change under tests/ or .dev/ or to a Cargo file.",
    positional = true,
    flags = {
        {
            name = "card",
            kind = "string",
            help = "the card the commit lands for, by default the card named like the workspace",
        },
    },
    args = {
        { name = "commit", help = "the verified commit, by default the head of the workspace" },
    },
    long = [[
Two calls land a card. A bare dev land, run from a card's workspace, lands that workspace's head for the card named like the workspace. dev land COMMIT --card ID lands the given commit for the given card from any checkout. Giving only one of the two takes the missing half from the workspace.
Steps, any failure aborts before the push:
1. Fetch the remote of record. Refuse a commit that is not exactly one commit past its merge-base with <remote>/main, or that changes the package version in Cargo.toml or the pomb entry of Cargo.lock: only dev release bumps the version. Refuse a commit that adds a file under .dev/standalone unless the card has the standalone-ok label.
2. Take the land lock .dev/land.lock, which names the card and the pid, to allow one land at a time to apply, test and push. Wait for it while a live land holds it, polling every POMB_LAND_WAIT_INTERVAL seconds (default 30) and saying who holds it and which gate it runs, until POMB_LAND_WAIT_BOUND seconds (default 21600) pass without a change in the holder's gate, and take over a lock whose pid is gone. Drop it after the push, after a push refused because main moved, after a refusal and on every other exit, so a TERM or INT during a wait or later drops it and ends the land. Then wait for the release lock .dev/release.lock to clear, up to POMB_LAND_WAIT_BOUND seconds (default 21600), polling every POMB_LAND_WAIT_INTERVAL seconds (default 30) and saying who holds it. A lock whose pid is gone is removed. Apply the commit onto <remote>/main in .dev/worktrees/land-<ID>, first removing a clean land worktree left by an earlier attempt, and refusing when that worktree holds uncommitted changes. On gerrit the commit gets a Change-Id trailer when it has none: the one jj derives for the change in a jj repo, otherwise one hashed from the commit.
3. Refuse attribution trailers through the push_main helper's --check, before any gate. Then refuse, before any gate, when dev sync --check --strict exits non-zero and reports, run in the land worktree with the commit applied, that the dev commands are behind or ahead of the lint templates, naming the found .dev/sync-rev, so nothing is pushed. A dev with no sync command or no template clone refuses nothing. Then, on the first attempt only, read the card's dev-review notes from dev board show and refuse, before any gate, a commit whose code or style review is missing, is of an earlier patch without a recheck at this commit, or says needs-work, so nothing is pushed. When board.pomb.reviewer_token is set in the user config, also refuse a commit whose newest code or style review was recorded on the credential that claimed the card, read from the comment's author column and the dev-claim note.
4. Before any gate, check read-only with dev's carry rules that the card's check and reviews can carry onto the landed commit, and refuse with nothing run and nothing pushed when they cannot, unless main moved on, which applies the commit again. Read the card's latest mode=run dev-check note from dev board show, and match each of its rows `N result RUNID` to the card's checks list by position. When its sum matches the card's current checks list, it has a result for every checks row, passes the rows dev --remote lint and dev --remote test, and names the landed commit or one with the same git patch-id, skip the gates whether or not main moved since, and say so. Otherwise say why and run dev --remote lint, then dev --remote test, through the gate helper, one at a time on ci, logging to a temp dir. A gate refused because the ci hub is draining is run again after POMB_DRAIN_INTERVAL seconds (default 60) until POMB_DRAIN_BOUND seconds (default 3600) have passed. Any other failing gate aborts. When the commit changes a path under tests/ or .dev/ or a Cargo file, also run dev --remote nixcheck through the gate helper after test with the same drain retry, even when the card's dev-check let lint and test skip, since that note records only lint and test. Any other change runs no nixcheck gate. Before the push, write the carry of the card's check and reviews onto the landed commit with dev's carry_proof, and refuse when it cannot, so nothing is pushed. Then hold the push while ci fleet drain --json says the hub is draining, checking again every POMB_DRAIN_INTERVAL seconds and refusing with no push after POMB_DRAIN_BOUND seconds; an answer that cannot be read warns once and lets the push go.
5. Push to main through the push_main helper, remove the land worktree, print the landed sha, note it on the card with dev board note and move the card to Release from the main checkout with dev's move_to_release, which proves the landed commit. Each of the note and the move is tried up to 5 times, waiting POMB_LAND_RETRY_INTERVAL seconds (default 15) between tries, so about a minute in all, whatever way it failed (a 502 or a refused connection reads as a failure with no status). A note or move that still fails prints the exact dev board note command with the note text, and the exact dev board move command, and the land still exits 0 after a successful push. Then remove the card's worktree under .dev/worktrees, whose HEAD is the verified commit, and its branch, and the card's dev ws workspace, the one dev ws ls lists under the card's id, with dev ws rm. In a jj repo (.jj exists) it also forgets the jj workspace at that path and deletes the bookmark of the same name. A worktree or workspace with uncommitted changes is kept, and the command says why.
6. A push refused because main moved on (exit 3), or a carry refused because main moved on while the gates ran, removes the worktree, drops the land lock, fetches, and repeats steps 2 to 5 on the new main, 3 attempts in all. It never forces the push.
The remote of record is forge.remote, else gerrit when that remote exists, else origin. A failed land leaves its worktree behind; the next land removes it when it is clean, and a worktree with uncommitted changes is removed by hand. A push refused a third time exits 1 with the worktree left behind, and so does any other push failure, which is not retried.
]],
    run = function(opts, args, ctx)
        -- Check the arguments and read the candidate commit
        local commit, card = args.commit, opts.card
        if commit == "" or card == "" then
            dev_command.usage_error(
                ctx,
                "Pass a verified commit and --card ID, as in dev land COMMIT --card ID, or neither from a card's workspace."
            )
        end
        local root = ctx.root
        if not commit then
            local head, head_code = read_git(root, "rev-parse", "--verify", "HEAD^{commit}")
            if head_code ~= 0 then
                die("The workspace has no head commit to land.")
            end
            commit = head
        end
        card = card or workspace_card(root)
        if card:find("[^A-Za-z0-9]") then
            die(("The --card value must be letters and digits, got '%s'."):format(card))
        end
        local repo = main_repo_of(root)
        local remote, rerr = forge.remote(repo)
        if not remote then
            warn(rerr)
            return 1
        end
        local fetched = run_git(repo, "fetch", "-q", remote)
        if fetched ~= 0 then
            return fetched or 1
        end
        local cand, code = read_git(repo, "rev-parse", "--verify", commit .. "^{commit}")
        if code ~= 0 then
            die(("No such commit: %s."):format(commit))
        end
        local base
        base, code = read_git(repo, "rev-parse", remote .. "/main")
        if code ~= 0 then
            return code or 1
        end
        local fork
        fork, code = read_git(repo, "merge-base", base, cand)
        if code ~= 0 then
            die(("Commit %s shares no history with %s/main."):format(commit, remote))
        end
        local count = read_git(repo, "rev-list", "--count", fork .. ".." .. cand)
        if count ~= "1" then
            die(
                ("Commit %s is %s commits past %s/main, expected exactly one."):format(
                    commit,
                    count,
                    remote
                )
            )
        end
        if versions(repo, cand .. "^") ~= versions(repo, cand) then
            die(
                ("Commit %s changes the package version in Cargo.toml or Cargo.lock, and only dev release bumps it."):format(
                    commit
                )
            )
        end
        local standalone_problem =
            standalone.land_problem(added_files(repo, cand), card_labels(repo, card))
        if standalone_problem then
            die(("Commit %s %s, so nothing landed."):format(commit, standalone_problem))
        end

        -- Decide whether the nixcheck gate runs
        local nixcheck = needs_nixcheck(repo, cand)

        -- Clear a stale land worktree
        local wt = repo .. "/.dev/worktrees/land-" .. card
        if fs.exists(wt) then
            if read_git(wt, "status", "--porcelain") ~= "" then
                die(
                    ("Worktree .dev/worktrees/land-%s has uncommitted changes, so it is kept and nothing landed."):format(
                        card
                    )
                )
            end
            if run_git(repo, "worktree", "remove", wt) ~= 0 then
                die(
                    ("Worktree .dev/worktrees/land-%s could not be removed, so remove it by hand and land the card again."):format(
                        card
                    )
                )
            end
        end
        local sha
        local state
        local verdict
        local attempt = 1
        local lock_wait = 0
        local function reapply()
            if attempt >= ATTEMPTS then
                die(
                    ("The branch %s/main moved on %s times, so nothing was pushed, the worktree is left at %s, and you should land the card again."):format(
                        remote,
                        ATTEMPTS,
                        wt
                    )
                )
            end
            say(("The branch %s/main moved on, so the commit is applied again.\n"):format(remote))
            run_git(repo, "worktree", "remove", "--force", wt)
            drop_land_lock()
            attempt = attempt + 1
        end
        devos.on_exit(drop_land_lock)
        while true do
            lock_wait = lock_wait + take_land_lock(repo, card)
            wait_for_release(repo)
            fetched = run_git(repo, "fetch", "-q", remote)
            if fetched ~= 0 then
                drop_land_lock()
                return fetched or 1
            end
            base, code = read_git(repo, "rev-parse", remote .. "/main")
            if code ~= 0 then
                drop_land_lock()
                return code or 1
            end
            sha = apply({
                repo = repo,
                wt = wt,
                remote = remote,
                commit = commit,
                cand = cand,
                fork = fork,
                base = base,
            })
            local state_why
            state, state_why = scm.workspace(wt):state()
            if not state then
                die(
                    ("Could not read the landed commit in %s: %s So nothing was pushed."):format(
                        wt,
                        dev_command.vcs_sentence(state_why, wt)
                    )
                )
            end
            check_attribution(root, wt)
            check_template_sync(wt)
            if attempt == 1 then
                local problem = review_problem(repo, wt, card, sha)
                if problem then
                    die(
                        ("The reviews of card %s do not cover commit %s: %s So nothing was pushed, and the worktree is left at %s."):format(
                            card,
                            sha,
                            problem,
                            wt
                        )
                    )
                end
            end
            local unproven = carry_problem(wt, card)
            if unproven then
                carry_refusal(
                    { repo = repo, remote = remote, base = base, card = card, sha = sha, wt = wt },
                    unproven
                )
                reapply()
                continue
            end
            if not verdict then
                verdict = { skip_reason(repo, card, cand) }
            end
            if verdict[1] then
                say(("The gates are skipped because %s.\n"):format(verdict[1]))
                if nixcheck then
                    say(
                        "The nixcheck gate runs because the commit changes tests, .dev or a Cargo file.\n"
                    )
                    gates({
                        root = root,
                        wt = wt,
                        card = card,
                        attempt = attempt,
                        names = { "nixcheck" },
                    })
                end
            else
                say(("The gates run because %s.\n"):format(verdict[2]))
                local names = nixcheck and { "lint", "test", "nixcheck" } or { "lint", "test" }
                gates({ root = root, wt = wt, card = card, attempt = attempt, names = names })
            end
            if release_running(repo) then
                say(
                    "A release took the land lock while the gates ran, so the commit is applied again once it is done.\n"
                )
                run_git(repo, "worktree", "remove", "--force", wt)
                drop_land_lock()
            else
                local carry, carry_why = card_in(wt, card)
                local carried, reason
                if carry then
                    carried, reason = carry:carry_proof()
                else
                    reason = carry_why
                end
                local status
                if carried then
                    local held, bound = drain.hold({
                        say = say,
                        warn = warn,
                        run = function()
                            return devos.capture({ "ci", "fleet", "drain", "--json" }, { cwd = wt })
                        end,
                    })
                    if not held then
                        die(
                            ("The ci hub was still draining after %s seconds, so the push was held, nothing was pushed, and the worktree is left at %s."):format(
                                bound,
                                wt
                            )
                        )
                    end
                    local push = { "dev", "-l", helper(root, "push_main"), wt }
                    status = devos.run(push, { cwd = wt })
                else
                    carry_refusal({
                        repo = repo,
                        remote = remote,
                        base = base,
                        card = card,
                        sha = sha,
                        wt = wt,
                    }, reason)
                    status = MAIN_MOVED_STATUS
                end
                if status == 0 then
                    drop_land_lock()
                    break
                end
                if status ~= MAIN_MOVED_STATUS then
                    die(
                        ("The push failed with status %s, and the worktree is left at %s."):format(
                            status,
                            wt
                        )
                    )
                end
                reapply()
            end
        end

        -- Clean up and note the sha on the card
        run_git(repo, "worktree", "remove", "--force", wt)
        say(("Landed %s.\n"):format(sha))
        local body = `landed {sha} on {remote}/main, waited {lock_wait} s for the land lock`
        finish_landing(repo, card, state, body)
        retire_landed_worktrees(repo, cand)
        retire_card_workspace(repo, card)
        return 0
    end,
})
