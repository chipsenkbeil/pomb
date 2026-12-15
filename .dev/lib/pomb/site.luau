--!strict
local os = require("@dev/os")
local fs = require("@dev/fs")
local command = require("@dev/command")

local M = {}

---Pass entry whose user part names the ssh user.
M.HOST_ENTRY = "Agents/Linode/pomb.app-host"
---Name the box answers on through the Cloudflare tunnel.
M.TUNNEL_HOST = "ssh.pomb.app"
---Pass entry holding the admin address.
M.ADMIN_IP_ENTRY = "Agents/Linode/pomb.app-admin-ip"
---Release channel words by name.
M.CHANNEL = { STABLE = "stable", NIGHTLY = "nightly" }
---Exit code of a usage error.
M.USAGE = 2

local cached_host: string?

---Append `words` to `list`.
---@param list list to extend
---@param words words to add
---@return list the same list
function M.append(list: { string }, words: { string }): { string }
    for _, word in ipairs(words) do
        list[#list + 1] = word
    end
    return list
end

---Tell whether `name` is a release channel.
---@param name word to test
---@return channel true for stable and nightly
function M.is_channel(name: string): boolean
    return name == M.CHANNEL.STABLE or name == M.CHANNEL.NIGHTLY
end

---Build the ssh options that select the key and stop prompts.
---@return opts the option words, with `POMB_KEY` or `~/.ssh/pomb_app` as the key
function M.ssh_opts(): { string }
    local set = os.getenv("POMB_KEY")
    local key = if set ~= nil and set ~= ""
        then set
        else `{assert(os.getenv("HOME"))}/.ssh/pomb_app`
    return {
        "-i",
        key,
        "-o",
        "IdentitiesOnly=yes",
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=15",
        "-o",
        "LogLevel=ERROR",
    }
end

---Read the first line of a password store entry, and exit 1 when it is missing or empty.
---@param entry pass entry name
---@return line the first line of the entry
function M.pass_line(entry: string): string
    local out, code = os.capture({ "pass", "show", entry }, { stderr = "null" })
    local value = out:gsub("\n+$", "")
    if code ~= 0 or value == "" then
        command.die(`The password store entry {entry} is missing or empty.`)
    end
    return assert(value:match("^[^\n]*"))
end

---Name the box as `POMB_HOST`, or as the password store entry's user at the tunnel name.
---
---Exits 1 when the entry is missing, empty or malformed.
---@return host the ssh destination
function M.host(): string
    local host = os.getenv("POMB_HOST")
    if host ~= nil and host ~= "" then
        return host
    end
    if cached_host then
        return cached_host
    end
    local user = M.pass_line(M.HOST_ENTRY):match("^([%w_.-]+)@[^@%s]+$")
    if not user then
        return command.die(`The password store entry {M.HOST_ENTRY} is not user@host.`)
    end
    local resolved = `{user}@{M.TUNNEL_HOST}`
    cached_host = resolved
    return resolved
end

---Build an ssh command line with the shared options.
---@param host ssh destination
---@param words remote command words
---@return argv the command line
function M.ssh_argv(host: string, words: { string }): { string }
    local argv = M.append({ "ssh" }, M.ssh_opts())
    argv[#argv + 1] = host
    return M.append(argv, words)
end

---Run a command on the box.
---@param words remote command words
---@return code ssh exit status, 1 when it had none
function M.ssh(words: { string }): number
    return os.run(M.ssh_argv(M.host(), words)) or 1
end

---Run a shell script on the box through its standard input.
---@param script the script text
---@param words remote command words that read it
---@return code ssh exit status, 1 when it had none
function M.ssh_script(script: string, words: { string }): number
    local argv = M.ssh_argv(M.host(), words)
    local file, why = fs.mktemp({ prefix = "pomb-script" })
    if not file then
        return command.die(assert(why))
    end
    local ok, code, message = pcall(function(): (number?, string?)
        local written, why_not = fs.write(file, script)
        if not written then
            return nil, why_not
        end
        local launch =
            M.append({ "sh", "-c", 'file=$1; shift; exec "$@" <"$file"', "sh", file }, argv)
        return os.run(launch) or 1, nil
    end)
    fs.remove(file)
    if not ok then
        error(code, 0)
    end
    if not code then
        return command.die(assert(message))
    end
    return code
end

---Name the folder of the site commands' box files.
---@param ctx the command's context
---@return dir the absolute path of `.dev/site`
function M.dir(ctx: command.Ctx): string
    return `{ctx.root}/.dev/site`
end

---Read a remote script from its `.dev/helpers/site_<name>.sh` file, and exit 1 when it fails.
---@param ctx the command's context
---@param name script name without its `site_` prefix and `.sh` suffix
---@return script the script text, sent to the box unchanged
function M.read_script(ctx: command.Ctx, name: string): string
    local text, why = fs.read(`{ctx.root}/.dev/helpers/site_{name}.sh`)
    if not text then
        return command.die(assert(why))
    end
    return text
end

return M
