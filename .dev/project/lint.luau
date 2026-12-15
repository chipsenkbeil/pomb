--!strict
local dev_os = require("@dev/os")
local fs = require("@dev/fs")
local json = require("@dev/json")
local lintset = require("@dev/lintset")
local trackerids = require("@lib/pomb/trackerids")

type Ctx = {
    ---absolute path of the project root
    root: string,
    ---verbosity from 0 to 4
    verbose: number,
}

local SCRIPTS = {
    "static/pure.js",
    "static/app.js",
    "static/passkey.js",
    "static/pages.js",
    "static/docs.js",
}
local PRIVACY_OCTET = "(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])"
local PRIVACY_IP = "(?<![0-9A-Za-z.§])"
    .. PRIVACY_OCTET
    .. "(?:\\."
    .. PRIVACY_OCTET
    .. "){3}(?![0-9A-Za-z]|\\.[0-9])"
local PRIVACY_PATTERN = PRIVACY_IP .. "|\\.ts\\.net\\b|/(?:home|Users)/[a-z][a-z0-9_-]+/"
local PRIVACY_SAFE =
    ":[0-9]+:(127\\.|0\\.0\\.0\\.0$|10\\.|172\\.(1[6-9]|2[0-9]|3[01])\\.|192\\.168\\.|192\\.0\\.2\\.|198\\.51\\.100\\.|203\\.0\\.113\\.)"
local PRIVACY_ALLOW = ".dev/privacy-allow.txt"
local PRIVACY_CHUNK = 500
local SYNTAX_NAMES: { [string]: string } = {
    ["static/pure.js"] = "pure js syntax",
    ["static/app.js"] = "js syntax",
    ["static/passkey.js"] = "passkey js syntax",
    ["static/pages.js"] = "pages js syntax",
    ["static/docs.js"] = "docs js syntax",
}

return function(lint: lintset.Lint, ctx: Ctx)
    -- Start from the project root
    local root = ctx.root

    -- Check the syntax of each static script
    for _, script in ipairs(SCRIPTS) do
        lint:check(SYNTAX_NAMES[script], { "node", "--check", script })
    end
    if lint:have("ast-grep", "brew install ast-grep", "ast-grep scan") then
        lint:check("js trailing commas", {
            "ast-grep",
            "scan",
            "--config",
            "sgconfig.yml",
            "--filter",
            "js-trailing-comma",
            "static",
            "tests/js",
        })
    end
    if lint:have("ast-grep", "brew install ast-grep", "ast-grep scan") then
        lint:check("js tracker ids", {
            "ast-grep",
            "scan",
            "--config",
            "sgconfig.yml",
            "--filter",
            "js-tracker-id",
            "static",
            "tests/js",
        })
        lint:check("css tracker ids", {
            "ast-grep",
            "scan",
            "--config",
            "sgconfig.yml",
            "--filter",
            "css-tracker-id",
            "static",
        })
        lint:check("js own check helper", {
            "ast-grep",
            "scan",
            "--config",
            "sgconfig.yml",
            "--filter",
            "js-own-check-helper",
            "tests/js",
        })
    end

    -- Fail a step when a search finds a match
    local function script_hits(name, message, argv)
        local code = dev_os.run(argv, { cwd = root })
        if code == 0 then
            lint:fail(name, message)
        elseif code ~= 1 then
            lint:fail(name, "rg failed with exit " .. tostring(code))
        end
    end

    -- Refuse tracker ids in template comments
    lint:step("template tracker ids")
    script_hits(
        "template tracker ids",
        "Remove the GM or KF tracker id from this template comment and keep what the comment says.",
        trackerids.argv({ "templates" })
    )

    -- Search templates and scripts for inline script patterns
    local function check_inline_scripts()
        local name = "no inline scripts"
        lint:step(name)
        local rules = {
            {
                message = "A template holds an inline <script>. Move it into static/.",
                paths = { "templates" },
                pattern = [[<script(?![^>]*\ssrc=)(?![^>]*\stype="application/json")]],
            },
            {
                message = "A template holds an inline event handler or javascript: URL. "
                    .. "Use data-call.",
                paths = { "templates" },
                pattern = [[\s(on[a-z]+|hx-on[a-z:-]*)=|javascript:|hx-vals=.js:]],
            },
            {
                message = "A static script builds an inline handler or <script> string.",
                paths = SCRIPTS,
                pattern = [[\son[a-z]+=\\?["']|<script]],
            },
        }
        for _, rule in ipairs(rules) do
            local argv = lintset.with_files({ "rg", "-n", "-i", "-P", rule.pattern }, rule.paths)
            script_hits(name, rule.message, argv)
        end
    end

    -- Walk the dependency tree of each target for C build tools
    local function check_c_build_tools()
        local name = "no c build tools"
        lint:step(name)
        local targets = {
            "x86_64-unknown-linux-gnu",
            "x86_64-unknown-linux-musl",
            "aarch64-unknown-linux-gnu",
            "aarch64-apple-darwin",
            "x86_64-apple-darwin",
        }
        local tools = { "cc", "cmake", "pkg%-config", "bindgen" }
        for _, target in ipairs(targets) do
            local tree, code = dev_os.capture({
                "cargo",
                "tree",
                "--locked",
                "-e",
                "normal,build",
                "--target",
                target,
                "--prefix",
                "none",
            }, { cwd = root })
            if code ~= 0 then
                lint:fail(name, "cargo tree failed for " .. target)
            else
                local found = false
                for line in tree:gmatch("[^\n]+") do
                    for _, tool in ipairs(tools) do
                        found = found or line:find("^" .. tool .. " v") ~= nil
                    end
                end
                if found then
                    lint:fail(name, "a C build tool is in the dependency tree for " .. target)
                end
            end
        end
    end

    -- List the files the privacy scan reads
    local function tracked_files()
        local out, code = dev_os.capture(
            { "git", "ls-files", "-z" },
            { cwd = root, stderr = "null" }
        )
        if code ~= 0 then
            out = dev_os.capture(
                { "rg", "--files", "-0", "--hidden", "-g", "!.git", "-g", "!target" },
                { cwd = root }
            )
        end
        local files = {}
        for file in out:gmatch("([^\0]+)") do
            local skip = file:find("^scratchpad/")
                or file:find("Cargo%.lock$")
                or file:find("^target/")
                or file:find("/target/")
            if not skip then
                files[#files + 1] = file
            end
        end
        return files
    end

    -- Read the allow list into a search filter
    local function allowed_patterns()
        local argv = { "rg", "-v" }
        local text: string = fs.read(fs.join(root, PRIVACY_ALLOW)) or ""
        local any = false
        for line in text:gmatch("[^\n]+") do
            if not line:find("^%s*#") and line:find("%S") then
                argv[#argv + 1] = "-e"
                argv[#argv + 1] = line
                any = true
            end
        end
        return any and argv or nil
    end

    -- Refuse addresses and home paths outside the allow list
    local function check_private_details()
        local name = "private details"
        lint:step(name)
        local files = tracked_files()
        local hits = ""
        for first = 1, #files, PRIVACY_CHUNK do
            local argv = {
                "rg",
                "-P",
                "-o",
                "-n",
                "--no-heading",
                "--with-filename",
                PRIVACY_PATTERN,
                "--",
            }
            for index = first, math.min(first + PRIVACY_CHUNK - 1, #files) do
                argv[#argv + 1] = files[index]
            end
            hits = hits .. dev_os.capture(argv, { cwd = root, stderr = "null" })
        end
        hits = dev_os.capture_input({ "rg", "-v", PRIVACY_SAFE }, hits, { cwd = root })
        local allow = allowed_patterns()
        if allow then
            hits = dev_os.capture_input(allow, hits, { cwd = root })
        end
        if hits ~= "" then
            lint:fail(name, (hits:gsub("\n+$", "")))
        end
    end

    -- Require the history parity entries in the manifest
    local function check_parity_history()
        local name = "parity history entries"
        lint:step(name)
        local wanted = {
            "modal-29-history-tab",
            "modal-30-time-in-column",
            "report-01-time-in-column",
        }
        local manifest = json.decode(fs.read(fs.join(root, ".dev/parity/manifest.json")) or "")
        local ids = {}
        for _, file in ipairs(manifest and manifest.include or {}) do
            local doc = json.decode(fs.read(fs.join(root, ".dev/parity", file :: string)) or "")
            for _, entry in ipairs(doc and doc.entries or {}) do
                ids[(entry :: { id: string }).id] = true
            end
        end
        for _, want in ipairs(wanted) do
            if not ids[want] then
                lint:fail(name, "no parity entry " .. want)
            end
        end
    end

    -- Require a card id on every parity entry that has a golden
    local function check_parity_cards()
        local name = "parity entry cards"
        lint:step(name)
        local manifest = json.decode(fs.read(fs.join(root, ".dev/parity/manifest.json")) or "")
        if not manifest then
            lint:fail(name, "Parity manifest.json is missing or does not decode.")
            return
        end
        local golden_entries = 0
        for _, file in ipairs(manifest.include or {}) do
            local doc = json.decode(fs.read(fs.join(root, ".dev/parity", file :: string)) or "")
            if not doc then
                lint:fail(name, `Parity entries file {file} is missing or does not decode.`)
                continue
            end
            for _, entry in ipairs(doc.entries or {}) do
                local item = entry :: { id: string, golden: string?, card: string? }
                local card = item.card
                if item.golden == nil then
                    continue
                end
                golden_entries += 1
                if not (type(card) == "string" and card:find("^[0-9a-f]+$") and #card == 8) then
                    lint:fail(
                        name,
                        `Parity entry {item.id} has a golden and no card of 8 hex characters.`
                    )
                end
            end
        end
        if golden_entries == 0 then
            lint:fail(name, "No parity entry with a golden was found.")
        end
    end

    -- Refuse inline scripts and C build tools
    check_inline_scripts()
    check_c_build_tools()

    -- Pick the site shell scripts out of the tracked shell files
    local site_names = {
        [".dev/standalone/setup.sh"] = true,
        [".dev/standalone/pomb-update"] = true,
        [".dev/standalone/__publish_release.sh"] = true,
        [".dev/helpers/site_decoys.sh"] = true,
        [".dev/helpers/site_firewall.sh"] = true,
        [".dev/helpers/site_restage.sh"] = true,
        [".dev/helpers/site_setupcode.sh"] = true,
        [".dev/helpers/site_status.sh"] = true,
        [".dev/commands/site/status.sh"] = true,
    }
    local site_scripts = {}
    for _, file in ipairs(lint:files({ "*.sh", "pomb-update" })) do
        if site_names[file] then
            site_scripts[#site_scripts + 1] = file
        end
    end
    if lint:have("shellcheck", "brew install shellcheck", "shellcheck") then
        lint:check(
            "shellcheck",
            lintset.with_files({ "shellcheck", "-x", "-s", "bash" }, site_scripts)
        )
    end
    if lint:have("shfmt", "brew install shfmt", "shfmt") then
        lint:check("shfmt", lintset.with_files({ "shfmt", "-d", "-i", "4", "-ci" }, site_scripts))
    end

    -- Run the checks that read the whole tree
    check_private_details()
    check_parity_history()
    check_parity_cards()
end
