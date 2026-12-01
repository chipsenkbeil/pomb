--!strict
local dev_command = require("@dev/command")
local dev_os = require("@dev/os")
local fs = require("@dev/fs")
local lintset = require("@dev/lintset")
local runtime = require("@dev/runtime")

type Ctx = {
    ---absolute path of the project root
    root: string,
    ---verbosity from 0 to 4
    verbose: number,
}

type Lint = lintset.Lint

local LONG = [[
Cargo fmt, clippy, ast-grep, cargo-sort and cargo-deny run first, then the manifest and source
checks. Every failed check is named at the end, and the exit code is non-zero when any failed.]]

local EDITION = "2024"
local CANONICAL =
    { "Copy", "Clone", "Debug", "Default", "PartialEq", "Eq", "PartialOrd", "Ord", "Hash" }
local DEPENDENCY_TABLES = [=[[.dependencies, .["dev-dependencies"], .["build-dependencies"],
     .workspace.dependencies]]=]
local UNPINNED = DEPENDENCY_TABLES
    .. [=[ | .[] | select(. != null) | to_entries | .[]
    | select(.value | tag == "!!map") | select(.value.path != null)
    | select((.value.version // "") | test("^=") | not) | .key]=]
local BANNED = [=[[.dependencies, .["dev-dependencies"], .["build-dependencies"],
     .workspace.dependencies, ((.target // {}) | .[] | .dependencies)]
    | .[] | select(. != null) | keys | .[]
    | select(test("^(once_cell|lazy_static|async-trait)$"))]=]
local THISERROR = [=[[.dependencies, ((.target // {}) | .[] | .dependencies)]
    | .[] | select(. != null) | keys | .[]
    | select(. == "thiserror")]=]
local ALLOWED_UNSAFE = [=[.workspace.metadata.style["allow-unsafe"] // [] | .[]
    | sub("^\./", "") | sub("/$", "")]=]

type Hit = {
    ---the path as ripgrep printed it
    file: string,
    ---the line number
    line: number,
    ---the matching line
    text: string,
}

local ANNOTATION = [[^\s*---@(class|field|alias|enum|type)\b]]

local lint: Lint
local root: string
local rs_files: { string }

local function grep(regex: string, files: { string }): { Hit }
    return lint:grep(regex, files)
end

local function files_of(globs: { string }): { string }
    return lint:files(globs)
end

local function read(file: string): string
    return fs.read(fs.join(root, file)) or ""
end

local function directive_problems(text: string): { string }
    -- Split the text into lines
    local lines: { string } = {}
    for line in (text .. "\n"):gmatch("([^\n]*)\n") do
        lines[#lines + 1] = line
    end
    local problems: { string } = {}

    -- Check the directive on line 1 and the reason line under a nonstrict one
    local directive = lines[1] or ""
    if directive == "--!nonstrict" then
        if not (lines[2] or ""):find("^%-%- %S") then
            problems[#problems + 1] =
                "1: --!nonstrict has no reason line under it, write one or use --!strict"
        end
    elseif directive ~= "--!strict" then
        problems[#problems + 1] =
            "1: no --!strict directive, open the file with --!strict or --!nonstrict and a reason"
    end

    -- Fail every nocheck directive
    for number, line in ipairs(lines) do
        if line:find("^%-%-!nocheck") then
            problems[#problems + 1] = `{number}: --!nocheck is never allowed`
        end
    end
    return problems
end

local function check_strict_directive(files: { string })
    lint:step("strict directive")
    for _, file in ipairs(files) do
        if file:find("%.luau$") then
            for _, problem in ipairs(directive_problems(read(file))) do
                lint:fail("strict directive", `{file}:{problem}`)
            end
        end
    end
end

local function pattern(name: string, regex: string, message: string)
    if #rs_files == 0 then
        return
    end
    lint:step(name)
    for _, hit in ipairs(grep(regex, rs_files)) do
        lint:fail(name, `{hit.file}:{hit.line}: {message}`)
    end
end

local function yq(...: string): string
    local out = dev_os.capture({ "yq", ... }, { cwd = root })
    return (out:gsub("\n+$", ""))
end

local function names(...: string): { string }
    local out: { string } = {}
    for name in yq(...):gmatch("[^\n]+") do
        out[#out + 1] = (name:gsub('"', ""))
    end
    return out
end

local function field(file: string, path: string): string
    return yq("-r", "-p", "toml", "-o", "json", `{path} // ""`, file)
end

local function published(manifest: string): boolean
    local value: string
    if yq("-p", "toml", "-o", "yaml", ".package.publish | kind", manifest) == "map" then
        value = yq("-p", "toml", "-o", "json", "-I0", ".workspace.package.publish", "Cargo.toml")
    else
        value = yq("-p", "toml", "-o", "json", "-I0", ".package.publish", manifest)
    end
    return value ~= "false" and value ~= "[]"
end

local function resolve(manifest: string, key: string): string
    local path = `.package["{key}"]`
    if yq("-p", "toml", "-o", "yaml", `{path} | kind`, manifest) == "map" then
        return field("Cargo.toml", `.workspace.package["{key}"]`)
    end
    return field(manifest, path)
end

local function check_edition(manifest: string)
    local edition = resolve(manifest, "edition")
    if edition ~= EDITION then
        local shown = if edition == "" then "unset" else edition
        lint:fail("manifests", `{manifest}: edition is '{shown}', want {EDITION}`)
    end
end

local function check_rust_version(manifest: string)
    local rust_version = resolve(manifest, "rust-version")
    if not published(manifest) then
        if fs.is_file(`{root}/rust-toolchain.toml`) and rust_version ~= "" then
            lint:fail(
                "manifests",
                `{manifest}: declares rust-version {rust_version}, but the crate sets publish = false, so remove it and let rust-toolchain.toml pin the compiler`
            )
        end
    elseif rust_version == "" then
        lint:fail(
            "manifests",
            `{manifest}: declares no rust-version, but the crate is published, and it does not set publish = false`
        )
    end
end

local function check_manifest(manifest: string)
    for _, dep in ipairs(names("-p", "toml", "-o", "json", UNPINNED, manifest)) do
        lint:fail(
            "manifests",
            `{manifest}: path dependency '{dep}' needs an exact version, such as version = "=1.2.3"`
        )
    end
    for _, dep in ipairs(names("-p", "toml", "-o", "json", BANNED, manifest)) do
        if dep == "async-trait" then
            lint:fail(
                "manifests",
                `{manifest}: depends on async-trait, write async trait methods as native async fn`
            )
        else
            lint:fail("manifests", `{manifest}: depends on {dep}, use std::sync::LazyLock`)
        end
    end
    local thiserror = #names("-p", "toml", "-o", "json", THISERROR, manifest) > 0
    local has_lib = fs.is_file(fs.join(root, fs.dirname(manifest), "src/lib.rs"))
    if thiserror and has_lib and published(manifest) then
        lint:fail(
            "thiserror",
            `{manifest}: a library crate depends on thiserror, write the error type by hand with Display and Error impls`
        )
    end
    if yq("-p", "toml", "-o", "yaml", ".package | kind", manifest) ~= "map" then
        local edition = field(manifest, ".workspace.package.edition")
        if edition ~= "" and edition ~= EDITION then
            lint:fail("manifests", `{manifest}: edition is {edition}, want {EDITION}`)
        end
        return
    end
    check_edition(manifest)
    check_rust_version(manifest)
end

local function mentions_debug_assertions(): boolean
    for _, file in ipairs(rs_files) do
        if read(file):find("debug_assertions", 1, true) then
            return true
        end
    end
    return false
end

local function derive_in_order(text: string): boolean
    local list = text:match("derive%(([^)]*)")
    local last = 0
    for trait in (list or ""):gmatch("[^,]+") do
        local name = trait:gsub("%s", ""):match("[^:]*$")
        for index, canonical in ipairs(CANONICAL) do
            if canonical == name then
                if index < last then
                    return false
                end
                last = index
            end
        end
    end
    return true
end

local function check_derive_order()
    lint:step("derive order")
    for _, hit in ipairs(grep([[derive\(]], rs_files)) do
        if not derive_in_order(hit.text) then
            lint:fail(
                "derive order",
                `{hit.file}:{hit.line}: derive list out of order, want Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash:{hit.text}`
            )
        end
    end
end

local function module_docs_run(file: string, start: number, count: number)
    if count > 0 and count < 4 then
        lint:fail(
            "module docs",
            `{file}:{start}: //! block is {count} lines, make it a 4+ line essay with a # section for an API module, or replace it with one /// line at the pub mod declaration`
        )
    end
end

local function check_module_docs(file: string)
    local name = fs.basename(file)
    if name == "lib.rs" or name == "main.rs" then
        return
    end
    local start, count, prev = 0, 0, 0
    local number = 0
    for line in (read(file) .. "\n"):gmatch("([^\n]*)\n") do
        number += 1
        if line:find("^%s*//!") then
            if count > 0 and number == prev + 1 then
                count += 1
            else
                module_docs_run(file, start, count)
                count = 1
                start = number
            end
            prev = number
        end
    end
    module_docs_run(file, start, count)
end

local function check_cfg_imports(file: string)
    local number = 0
    local cfg_line: number? = nil
    for line in (read(file) .. "\n"):gmatch("([^\n]*)\n") do
        number += 1
        if line:sub(1, 6) == "#[cfg(" then
            cfg_line = cfg_line or number
        elseif line:sub(1, 2) ~= "#[" then
            if cfg_line and line:sub(1, 4) == "use " then
                lint:fail(
                    "cfg imports",
                    `{file}:{cfg_line}: a #[cfg] use sits at the top level of the file, move it into the mod or function it serves`
                )
            end
            cfg_line = nil
        end
    end
end

local function crate_of(file: string): string
    local crate = fs.dirname(file)
    while crate ~= "." and not fs.is_file(fs.join(root, crate, "Cargo.toml")) do
        crate = fs.dirname(crate)
    end
    return crate
end

local function check_unsafe()
    lint:step("unsafe")
    local allowed: { [string]: boolean } = {}
    for _, crate in ipairs(names("-p", "toml", "-o", "json", ALLOWED_UNSAFE, "Cargo.toml")) do
        allowed[crate] = true
    end
    local regex = [[^\s*#!?\[.*\b(allow|expect)\s*\([^)]*\bunsafe_code\b]]
    for _, hit in ipairs(grep(regex, rs_files)) do
        local file = hit.file:gsub("^%./", "")
        local crate = crate_of(file)
        if not allowed[crate] then
            lint:fail(
                "unsafe",
                `{file}:{hit.line}: allows unsafe_code, but [workspace.metadata.style] allow-unsafe in Cargo.toml does not list the crate at '{crate}', and only the owner adds one`
            )
        end
    end
end

local function check_rust_tools()
    -- Check formatting with nightly rustfmt, or note that it is missing
    local nightly = dev_os.run(
        { "cargo", "+nightly", "fmt", "--version" },
        { cwd = root, stdout = "null", stderr = "null" }
    )
    if nightly == 0 then
        lint:check("cargo fmt", { "cargo", "+nightly", "fmt", "--check" })
    else
        lint:missing(
            "nightly rustfmt",
            "rustup toolchain install nightly --component rustfmt",
            "cargo fmt"
        )
    end

    -- Format and type-check the Lua under .dev and .ci
    local dev_lua = lint:dev_lua()
    if #dev_lua > 0 and lint:have("stylua", "brew install stylua") then
        lint:check(
            "stylua",
            lintset.with_files({ "stylua", "--check", "--config-path", "stylua.toml" }, dev_lua)
        )
    end
    lint:luau_analyze(dev_lua)

    -- Run clippy over every target and feature
    lint:check(
        "cargo clippy",
        { "cargo", "clippy", "--all-targets", "--all-features", "--", "-D", "warnings" }
    )

    -- Run clippy again on the release build when a source mentions debug assertions
    if mentions_debug_assertions() then
        lint:check("cargo clippy release", {
            "cargo",
            "clippy",
            "--release",
            "--all-targets",
            "--all-features",
            "--",
            "-D",
            "warnings",
        })
    end

    -- Scan the sources with the ast-grep rules and run the rule tests
    if lint:have("ast-grep", "brew install ast-grep", "ast-grep scan") then
        if #rs_files > 0 then
            lint:check(
                "ast-grep scan",
                lintset.with_files({ "ast-grep", "scan", "--config", "sgconfig.yml" }, rs_files)
            )
        end
        lint:check("ast-grep test", { "ast-grep", "test", "--config", "sgconfig.yml" })
    end

    -- Check that the manifests are sorted
    if lint:have("cargo-sort", "cargo install cargo-sort --locked", "cargo sort") then
        lint:check("cargo sort", { "cargo", "sort", "--check", "--workspace" })
    end

    -- Check the dependencies with cargo deny, offline when the environment says so
    if lint:have("cargo-deny", "cargo install cargo-deny --locked", "cargo deny") then
        local argv = { "cargo", "deny" }
        if dev_os.getenv("CARGO_NET_OFFLINE") == "true" then
            argv[#argv + 1] = "--offline"
        end
        for _, word in ipairs({ "check", "-W", "unmaintained" }) do
            argv[#argv + 1] = word
        end
        lint:check("cargo deny", argv)
    end
end

local function check_manifests()
    if lint:have("yq", "brew install yq", "manifests") then
        local manifests = files_of({ "Cargo.toml" })
        table.sort(manifests)
        lint:step("manifests")
        for _, manifest in ipairs(manifests) do
            check_manifest(manifest)
        end
    end
end

local function check_sources()
    if lint:have("rg", "brew install ripgrep", "source patterns") then
        check_derive_order()

        lint:step("module docs")
        for _, file in ipairs(rs_files) do
            check_module_docs(file)
        end

        lint:step("cfg imports")
        for _, file in ipairs(rs_files) do
            check_cfg_imports(file)
        end

        lint:step("comment periods")
        for _, file in ipairs(rs_files) do
            for _, number in ipairs(lintset.periods(read(file))) do
                lint:fail(
                    "comment periods",
                    `{file}:{number}: a // one-liner ends in a period, drop it`
                )
            end
        end

        lint:step("comment runs")
        for _, file in ipairs(rs_files) do
            lint:comment_runs(file, "//")
        end

        pattern(
            "getters",
            [[^\s*pub(\([^)]*\))?\s+(const\s+|async\s+|unsafe\s+)*fn\s+get_]],
            "pub fn get_ names an accessor with a verb, name it after the noun"
        )
        pattern(
            "doc headings",
            [[^\s*//[/!]\s*##+\s]],
            "a doc comment heading below h1, use a single # section"
        )

        lint:step("comment spacing")
        for _, file in ipairs(files_of({ "*.rs", "*.lua", "*.luau", "*.sh" })) do
            if file:find("%.rs$") then
                lint:comment_spacing(file, "//")
            elseif file:find("%.luau?$") then
                lint:comment_spacing(file, "--")
            else
                lint:comment_spacing(file, "#")
            end
        end
    end

    if
        lint:have("rg", "brew install ripgrep", "unsafe")
        and lint:have("yq", "brew install yq", "unsafe")
    then
        check_unsafe()
    end
end

return dev_command({
    summary = "Lint the Rust workspace",
    long = LONG,
    group = "Check your work",
    run = function(_: unknown, _: unknown, ctx: Ctx): number
        lint = lintset.new(ctx)
        root = ctx.root
        rs_files = files_of({ "*.rs" })

        check_rust_tools()
        check_manifests()
        check_sources()

        lint:step("stanza headers")
        lint.skip_hidden = true
        for _, file in ipairs(lint:all_lua()) do
            lint:stanza_headers(file)
        end
        lint.skip_hidden = false

        check_strict_directive(lint:dev_lua())

        if lint:have("rg", "brew install ripgrep", "luau annotations") then
            lint:step("luau annotations")
            lint.skip_hidden = true
            local _, luau_files = lintset.split_lua(lint:all_lua())
            lint.skip_hidden = false
            for _, hit in ipairs(lint:grep(ANNOTATION, luau_files)) do
                lint:fail(
                    "luau annotations",
                    `{hit.file}:{hit.line}: a ---@ type line in a .luau file, write a type alias`
                )
            end
        end

        lint:standalone()

        local extra = fs.join(root, ".dev/project/lint.luau")
        if fs.is_file(extra) then
            local ok, err = pcall(function()
                local run_project: (lint: Lint, ctx: Ctx) -> () = runtime.dofile(extra)
                run_project(lint, ctx)
            end)
            if not ok then
                lint:step("project lint")
                lint:fail("project lint", `.dev/project/lint.luau: {tostring(err)}`)
            end
        end

        -- --- project-specific checks below ---

        return lint:finish()
    end,
})
