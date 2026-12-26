--!strict
local fs = require("@dev/fs")
local json = require("@dev/json")
local lintset = require("@dev/lintset")
local os = require("@dev/os")
local trackerids = require("@lib/pomb/trackerids")
local wasmstamp = require("@lib/pomb/wasmstamp")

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
local C_BUILD_TOOLS = { "cc", "cmake", "pkg%-config", "bindgen" }
local PRIVACY_OCTET = "(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])"
local PRIVACY_IP =
    `(?<![0-9A-Za-z.§]){PRIVACY_OCTET}(?:\\.{PRIVACY_OCTET})\{3}(?![0-9A-Za-z]|\\.[0-9])`
local PRIVACY_PATTERN = `{PRIVACY_IP}|\\.ts\\.net\\b|/(?:home|Users)/[a-z][a-z0-9_-]+/`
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
            "--globs",
            "!static/wasm/**",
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
            "--globs",
            "!static/wasm/**",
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
        local code = os.run(argv, { cwd = root })
        if code == 0 then
            lint:fail(name, message)
        elseif code ~= 1 then
            lint:fail(name, `rg failed with exit {code}`)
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
    local function walk_c_build_tools(name: string, manifest: string?, targets: { string })
        lint:step(name)
        for _, target in ipairs(targets) do
            local argv = { "cargo", "tree", "--locked", "-e", "normal,build" }
            if manifest then
                table.insert(argv, "--manifest-path")
                table.insert(argv, manifest)
            end
            for _, word in ipairs({ "--target", target, "--prefix", "none" }) do
                table.insert(argv, word)
            end
            local tree, code = os.capture(argv, { cwd = root })
            if code ~= 0 then
                lint:fail(name, `cargo tree failed for {target}`)
            else
                local found = false
                for line in tree:gmatch("[^\n]+") do
                    for _, tool in ipairs(C_BUILD_TOOLS) do
                        found = found or line:find(`^{tool} v`) ~= nil
                    end
                end
                if found then
                    lint:fail(name, `a C build tool is in the dependency tree for {target}`)
                end
            end
        end
    end

    -- Walk the dependency tree of the host crate on each target it builds for
    local function check_c_build_tools()
        walk_c_build_tools("no c build tools", nil, {
            "x86_64-unknown-linux-gnu",
            "x86_64-unknown-linux-musl",
            "aarch64-unknown-linux-gnu",
            "aarch64-apple-darwin",
            "x86_64-apple-darwin",
        })
    end

    -- Lint the card menu crate with the host toolchain, and walk its tree for the wasm target
    local function check_card_menu()
        -- Check the crate's formatting with nightly rustfmt, or note that it is missing
        local manifest = `{wasmstamp.CRATE}/Cargo.toml`
        local pin = (fs.read(fs.join(root, ".dev/rust-nightly")) or ""):match("^%s*(%S+)")
        if not pin then
            lint:fail(
                "card-menu fmt",
                "The `.dev/rust-nightly` file is missing or empty. Run `dev sync` to write it."
            )
        else
            local nightly = os.run(
                { "cargo", `+{pin}`, "fmt", "--version" },
                { cwd = root, stdout = "null", stderr = "null" }
            )
            if nightly == 0 then
                lint:check(
                    "card-menu fmt",
                    { "cargo", `+{pin}`, "fmt", "--manifest-path", manifest, "--check" }
                )
            else
                lint:missing(
                    "nightly rustfmt",
                    `Install {pin} with its rustfmt component.`,
                    "card-menu fmt"
                )
            end
        end

        -- Run clippy on the crate with warnings denied
        lint:check("card-menu clippy", {
            "cargo",
            "clippy",
            "--manifest-path",
            manifest,
            "--all-targets",
            "--all-features",
            "--locked",
            "--",
            "-D",
            "warnings",
        })

        -- Fetch the crate's dependencies, then check them with cargo deny against the root config
        if lint:have("cargo-deny", "Install cargo-deny and put it on PATH.", "card-menu deny") then
            lint:step("card-menu deny")
            local fetched = os.run(
                { "cargo", "fetch", "--locked", "--manifest-path", manifest },
                { cwd = root }
            )
            if fetched ~= 0 then
                lint:fail("card-menu deny", "The cargo fetch for the card menu crate failed.")
            else
                local deny = {
                    "cargo",
                    "deny",
                    "--manifest-path",
                    manifest,
                    "--config",
                    "deny.toml",
                    "--offline",
                    "check",
                    "-W",
                    "unmaintained",
                }
                if os.run(deny, { cwd = root }) ~= 0 then
                    lint:fail(
                        "card-menu deny",
                        "The cargo deny check for the card menu crate failed."
                    )
                end
            end
        end

        -- Walk the crate's tree for C build tools on the wasm target
        walk_c_build_tools("card-menu c build tools", manifest, { "wasm32-unknown-unknown" })
    end

    -- Fail when the lock's wasm-bindgen and the recipe's CLI differ, or the stamp is stale
    local function check_wasm_files()
        lint:step("wasm pin")
        for _, problem in ipairs(wasmstamp.pin_problems_at(root)) do
            lint:fail("wasm pin", problem)
        end
        lint:step("wasm stamp")
        for _, problem in ipairs(wasmstamp.drift_at(root)) do
            lint:fail(
                "wasm stamp",
                `{problem} Run dev wasm to rebuild the stamp and the built files.`
            )
        end
    end

    -- List the files the privacy scan reads
    local function tracked_files()
        local out, code = os.capture({ "git", "ls-files", "-z" }, { cwd = root, stderr = "null" })
        if code ~= 0 then
            out = os.capture(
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
            hits ..= os.capture(argv, { cwd = root, stderr = "null" })
        end
        hits = os.capture_input({ "rg", "-v", PRIVACY_SAFE }, hits, { cwd = root })
        local allow = allowed_patterns()
        if allow then
            hits = os.capture_input(allow, hits, { cwd = root })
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
                lint:fail(name, `no parity entry {want}`)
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

    -- Refuse a dev require bound to anything but the last segment of its module path
    local function check_dev_require_names()
        local name = "dev require names"
        lint:step(name)
        local pattern =
            [[^\s*local\s+[A-Za-z_][A-Za-z0-9_]*\s*(:[^=]*)?=\s*require\("@dev/[^"]+"\)]]
        for _, hit in ipairs(lint:grep(pattern, lint:dev_lua())) do
            local bound = hit.text:match("^%s*local%s+([%w_]+)")
            local module = hit.text:match('require%("@dev/([^"]+)"%)')
            local want = module and module:match("([^/]+)$")
            if bound and want and bound ~= want and not (module == "os" and bound == "dev_os") then
                local fix = module == "os" and "os or dev_os" or want
                lint:fail(
                    name,
                    `{hit.file}:{hit.line}: @dev/{module} is bound as {bound}. `
                        .. `Bind it as {fix}, the last segment of its path (S-L44).`
                )
            end
        end
    end

    -- Refuse dev require names, inline scripts and C build tools
    check_dev_require_names()
    check_inline_scripts()
    check_c_build_tools()

    -- Lint the card menu crate and its built wasm
    check_card_menu()
    check_wasm_files()

    -- Pick the site shell scripts out of the tracked shell files
    local site_names = {
        [".dev/standalone/setup.sh"] = true,
        [".dev/standalone/pomb-update"] = true,
        [".dev/standalone/__publish_release.sh"] = true,
        [".dev/standalone/__verify_site.sh"] = true,
        [".dev/helpers/site_decoys.sh"] = true,
        [".dev/helpers/site_firewall.sh"] = true,
        [".dev/helpers/site_restage.sh"] = true,
        [".dev/helpers/site_setupcode.sh"] = true,
        [".dev/helpers/site_status.sh"] = true,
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
