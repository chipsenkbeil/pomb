--!strict
local os = require("@dev/os")
local fs = require("@dev/fs")

local M = {}

export type Holder = {
    ---the release batch that took the lock
    batch: string,
    ---process id of the release, nil when the lock text is unparsable
    pid: number?,
}

---Name the lock file in the main checkout at `repo`.
---@param repo absolute path of the main checkout
function M.path(repo: string): string
    return repo .. "/.dev/release.lock"
end

---Read who holds the lock.
---@param repo absolute path of the main checkout
---@return holder nil when no lock is held
function M.holder(repo: string): Holder?
    local text = fs.read(M.path(repo))
    if not text then
        return nil
    end
    local batch, pid = text:match("^batch=(%S*) pid=(%d+)")
    return { batch = batch or "?", pid = tonumber(pid) }
end

---Report whether the process of `holder` is still running.
---@param holder the holder read from the lock
function M.alive(holder: { pid: number? }): boolean
    if holder.pid == nil then
        return false
    end
    return os.run({ "kill", "-0", tostring(holder.pid) }, { stderr = "null" }) == 0
end

---Write the lock for this process through a rename, so a reader never sees a partial file.
---@param repo absolute path of the main checkout
---@param batch the release batch
function M.take(repo: string, batch: string)
    local path = M.path(repo)
    local staged = ("%s.%d"):format(path, os.getpid())
    assert(fs.write(staged, ("batch=%s pid=%d\n"):format(batch, os.getpid())))
    assert(os.run({ "mv", "-f", staged, path }) == 0)
end

---Remove the lock when this process holds it.
---@param repo absolute path of the main checkout
function M.drop(repo: string)
    local holder = M.holder(repo)
    if holder and holder.pid == os.getpid() then
        fs.remove(M.path(repo))
    end
end

---Remove the lock whoever holds it.
---@param repo absolute path of the main checkout
function M.clear(repo: string)
    fs.remove(M.path(repo))
end

export type LandHolder = {
    ---the card whose land took the lock
    card: string,
    ---process id of the land, nil when the lock text is unparsable
    pid: number?,
    ---the gate the land is running, nil when the lock text names none
    gate: string?,
}

---Hold one land at a time.
M.land = {}

---Name the land lock file in the main checkout at `repo`.
---@param repo absolute path of the main checkout
function M.land.path(repo: string): string
    return repo .. "/.dev/land.lock"
end

---Read who holds the land lock.
---@param repo absolute path of the main checkout
---@return holder nil when no lock is held
function M.land.holder(repo: string): LandHolder?
    local text = fs.read(M.land.path(repo))
    if not text then
        return nil
    end
    local card, pid, rest = text:match("^card=(%S*) pid=(%d+)(.*)")
    return { card = card or "?", pid = tonumber(pid), gate = rest and rest:match("^ gate=(%S+)") }
end

---Report whether the process of `holder` is still running.
---@param holder the holder read from the land lock
function M.land.alive(holder: LandHolder): boolean
    return M.alive(holder)
end

---Take the land lock for this process when no other land holds it.
---@param repo absolute path of the main checkout
---@param card the card being landed
---@return taken false when another lock file already exists
function M.land.take(repo: string, card: string): boolean
    local path = M.land.path(repo)
    local staged = ("%s.%d"):format(path, os.getpid())
    assert(fs.write(staged, ("card=%s pid=%d\n"):format(card, os.getpid())))
    local linked = os.run({ "ln", staged, path }, { stderr = "null" }) == 0
    fs.remove(staged)
    return linked
end

---Record the gate this process is running in the land lock it holds, through a rename.
---@param repo absolute path of the main checkout
---@param gate the gate about to run
function M.land.note_gate(repo: string, gate: string)
    local holder = M.land.holder(repo)
    if not holder or holder.pid ~= os.getpid() then
        return
    end
    local path = M.land.path(repo)
    local staged = ("%s.%d"):format(path, os.getpid())
    assert(fs.write(staged, ("card=%s pid=%d gate=%s\n"):format(holder.card, os.getpid(), gate)))
    assert(os.run({ "mv", "-f", staged, path }) == 0)
end

---Remove the land lock when this process holds it.
---@param repo absolute path of the main checkout
function M.land.drop(repo: string)
    local holder = M.land.holder(repo)
    if holder and holder.pid == os.getpid() then
        fs.remove(M.land.path(repo))
    end
end

---Remove the land lock when it still names the process of `stale`.
---@param repo absolute path of the main checkout
---@param stale the holder read earlier
function M.land.clear(repo: string, stale: LandHolder)
    local holder = M.land.holder(repo)
    if holder and holder.pid == stale.pid and holder.card == stale.card then
        fs.remove(M.land.path(repo))
    end
end

return M
