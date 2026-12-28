--!strict
local command = require("@dev/command")
local os = require("@dev/os")
local fs = require("@dev/fs")
local lintset = require("@dev/lintset")
local config = require("@dev/config")
local project = require("@dev/project")

type Lint = lintset.Lint

type State = {
    ---the dev lint module that reports findings
    lint: Lint,
    ---absolute path of the checked repo
    root: string,
    ---repo-relative paths of the Rust files the lint set sees
    rs_files: { string },
    ---mapping of skip word -> true when that check is left out
    skip: { [string]: boolean },
}

local LONG = [[
Cargo fmt, stylua, luau-analyze, clippy, ast-grep, cargo-sort and cargo-deny run first, then the
manifest and source checks. Every failed check is named at the end, and the exit code is non-zero
when any failed.

Each `--skip` word leaves one tool check out of this run, and a skipped check needs no tool.
`clippy` covers the debug and the release pass, `ast-grep` the scan and the rule tests, and `deny`
the data fetch and the check.

A project lists more words under `[lint]` `skip` in `.dev/config.toml`, and the project lint hook
reads the words given in `ctx.skip`.]]

---The tool words that --skip accepts.
local SKIP_WORDS = { "fmt", "stylua", "luau-analyze", "clippy", "ast-grep", "sort", "deny" }

local PROJECT_SKIP_MESSAGE = "The lint.skip setting in .dev/config.toml must be a list of "
    .. "words of lowercase letters, digits and hyphens, none of them a tool word."

local function project_skip_words(root: string): { string }
    -- Accept a missing key as no project words
    local value = config.get(root, "lint.skip")
    if value == nil then
        return {}
    end
    if typeof(value) ~= "table" then
        error(PROJECT_SKIP_MESSAGE, 0)
    end

    -- Collect the tool words, to refuse a repeat of one
    local tool_words: { [string]: boolean } = {}
    for _, word in ipairs(SKIP_WORDS) do
        tool_words[word] = true
    end

    -- Validate each entry and drop a repeated project word
    local words: { string } = {}
    local seen: { [string]: boolean } = {}
    for key, word in pairs(value :: { [unknown]: unknown }) do
        if
            typeof(key) ~= "number"
            or typeof(word) ~= "string"
            or not string.match(word, "^[%l%d][%l%d%-]*$")
            or string.find(word, "--", 1, true) ~= nil
            or string.sub(word, -1) == "-"
            or tool_words[word]
        then
            error(PROJECT_SKIP_MESSAGE, 0)
        end
        if not seen[word] then
            seen[word] = true
            words[#words + 1] = word
        end
    end

    -- Sort for a stable help and completion order
    table.sort(words)
    return words
end

---Every word that --skip accepts, the tool words then the project words.
local ALL_SKIP_WORDS = table.clone(SKIP_WORDS)
for _, word in ipairs(project_skip_words(project.root())) do
    ALL_SKIP_WORDS[#ALL_SKIP_WORDS + 1] = word
end

local EDITION = "2024"

local ANNOTATION = [[^\s*---\s*@(class|field|alias|enum|type)\b]]

local function read(state: State, file: string): string
    return fs.read(fs.join(state.root, file)) or ""
end

local function language_mode(state: State, file: string): string?
    -- Walk from the file's directory up to the root, nearest .luaurc first
    local root = state.root
    local dir = file:match("^(.*)/[^/]*$") or ""
    while true do
        local path = if dir == "" then fs.join(root, ".luaurc") else fs.join(root, dir, ".luaurc")
        local text = (fs.read(path) or ""):gsub("\n%s*//[^\n]*", "\n")
        local mode = text:match('"languageMode"%s*:%s*"([^"]*)"')
        if mode then
            return mode
        end
        if dir == "" then
            return nil
        end
        dir = dir:match("^(.*)/[^/]*$") or ""
    end
end

local function directive_problems(text: string, mode: string?): { string }
    -- Split the text into lines
    local lines: { string } = {}
    for line in (`{text}\n`):gmatch("([^\n]*)\n") do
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
    elseif directive ~= "--!strict" and mode ~= "strict" then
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

local function check_strict_directive(state: State, files: { string })
    state.lint:step("strict directive")
    for _, file in ipairs(files) do
        if file:find("%.luau$") then
            local problems = directive_problems(read(state, file), language_mode(state, file))
            for _, problem in ipairs(problems) do
                state.lint:fail("strict directive", `{file}:{problem}`)
            end
        end
    end
end

local function split_lines(text: string): { string }
    local lines: { string } = {}
    for line in (text .. "\n"):gmatch("([^\n]*)\n") do
        lines[#lines + 1] = line
    end
    return lines
end

local function typed_description(description: string): boolean
    ---Builtin type words a description must not open with
    local TYPE_WORDS = {
        "string",
        "number",
        "integer",
        "boolean",
        "table",
        "function",
        "thread",
        "buffer",
        "userdata",
    }
    ---Type words that are a violation only when they are the whole description
    local LONE_WORDS = { "nil", "any", "never", "unknown" }

    -- Flag a description that opens on a builtin type word
    for _, word in ipairs(TYPE_WORDS) do
        if description == word or description:sub(1, #word + 1) == word .. " " then
            return true
        end
    end

    -- Flag a description that is one type word
    for _, word in ipairs(LONE_WORDS) do
        if description == word then
            return true
        end
    end

    -- Flag a typed form
    return description:find("^[%w_.]+%?") ~= nil
        or description:find("^[%w_.]+|[%w_.]+") ~= nil
        or description:find("^[%w_.]+%[%]") ~= nil
        or description:find("^[%w_.]+<") ~= nil
        or description:find("^fun%(") ~= nil
        or description:find("^[%w_.]*%.%u") ~= nil
        or description:find("^{") ~= nil
        or description:find("^%([^)]*%)%s*%->") ~= nil
end

local function param_doc_problems(lines: { string }): { string }
    local problems: { string } = {}
    for number, line in ipairs(lines) do
        local description = line:match("^%s*%-%-%-%s*@param%s+%S+%s+(%S.*)$")
            or line:match("^%s*%-%-%-%s*@return%s+(%S.*)$")
        if description and description:find("^%u[%l%s]") then
            problems[#problems + 1] =
                `{number}: a ---@param or ---@return description must start in lowercase`
        elseif description and description:find("%.%s*$") then
            problems[#problems + 1] =
                `{number}: a ---@param or ---@return description must not end in a period`
        elseif description and typed_description(description) then
            problems[#problems + 1] =
                `{number}: a ---@param or ---@return description must not carry a type (S-L61)`
        end
    end
    return problems
end

local function field_doc_problems(lines: { string }): { string }
    local problems: { string } = {}
    local depth = 0
    for number, line in ipairs(lines) do
        local code = (line:gsub("%s%-%-.*$", ""))
        local from: number? = if depth > 0 then 1 else nil
        if depth == 0 and (code:find("^%s*type%s") or code:find("^%s*export%s+type%s")) then
            from = code:find("=%s*{")
        end
        if from and not code:find("^%s*%-%-") then
            local first = code:find("%S") or 1
            local expect_field = depth == 1
            for index = from, #code do
                local char = code:sub(index, index)
                if char:find("%s") then
                    continue
                end
                if char == "{" or char == "(" then
                    depth += 1
                    expect_field = char == "{" and depth == 1
                elseif char == "}" or char == ")" then
                    depth = math.max(depth - 1, 0)
                    expect_field = false
                elseif char == "," and depth == 1 then
                    expect_field = true
                elseif expect_field and code:find("^[%a_][%w_]*%s*:", index) then
                    local above = lines[number - 1] or ""
                    if index ~= first or not above:find("^%s*%-%-%-") then
                        problems[#problems + 1] =
                            `{number}: a field of a type has no --- description line above it`
                    end
                    expect_field = false
                else
                    expect_field = false
                end
            end
        end
    end
    return problems
end

local function split_params(inner: string): { string }
    local params: { string } = {}
    local depth = 0
    local start = 1
    for index = 1, #inner do
        local char = inner:sub(index, index)
        if char == "(" or char == "{" or char == "[" or char == "<" then
            depth += 1
        elseif
            char == ")"
            or char == "}"
            or char == "]"
            or (char == ">" and inner:sub(index - 1, index - 1) ~= "-")
        then
            depth -= 1
        elseif char == "," and depth == 0 then
            params[#params + 1] = inner:sub(start, index - 1)
            start = index + 1
        end
    end
    params[#params + 1] = inner:sub(start)
    return params
end

local function opts_name_problems(lines: { string }): { string }
    local SIGNATURE_LOOKAHEAD_LINES = 30
    local problems: { string } = {}
    for number, line in ipairs(lines) do
        if not line:find("^%s*%-%-") and line:find("%f[%w_]function[%w_.:%s<>,]*%(") then
            local joined = line
            local next_number = number + 1
            local last = math.min(#lines, number + SIGNATURE_LOOKAHEAD_LINES)
            while not joined:find("%f[%w_]function[%w_.:%s<>,]*%b()") and next_number <= last do
                joined ..= " " .. lines[next_number]
                next_number += 1
            end
            local init = 1
            while true do
                local start, finish, signature =
                    joined:find("%f[%w_]function[%w_.:%s<>,]*(%b())", init)
                if not start or not finish or not signature or start > #line then
                    break
                end
                for _, param in ipairs(split_params(signature:sub(2, -2))) do
                    if param:find("^%s*o%s*$") or param:find("^%s*o%s*:") then
                        problems[#problems + 1] =
                            `{number}: a parameter named o, name an options table opts`
                    end
                end
                init = finish + 1
            end
        end
    end
    return problems
end

local function long_bracket_finish(text: string, index: number): number?
    local level = text:match("^%[(=*)%[", index)
    if not level then
        return nil
    end
    local _, close = text:find(`]{level}]`, index, true)
    return close or #text
end

local function quoted_finish(text: string, index: number): number
    local quote = text:sub(index, index)
    local cursor = index + 1
    while cursor <= #text do
        local char = text:sub(cursor, cursor)
        if char == "\\" then
            cursor += 2
        elseif char == quote then
            return cursor
        elseif char == "\n" and quote ~= "`" then
            return cursor - 1
        else
            cursor += 1
        end
    end
    return #text
end

local function blank_text(text: string): string
    local parts: { string } = {}
    local index = 1
    while index <= #text do
        local char = text:sub(index, index)
        local finish: number? = nil
        if text:find("^%-%-", index) then
            finish = long_bracket_finish(text, index + 2)
                or (text:find("\n", index, true) or #text + 1) - 1
        elseif char == "[" then
            finish = long_bracket_finish(text, index)
        elseif char == '"' or char == "'" or char == "`" then
            finish = quoted_finish(text, index)
        end
        if finish then
            parts[#parts + 1] = (text:sub(index, finish):gsub("[^\n]", " "))
            index = finish + 1
        else
            parts[#parts + 1] = char
            index += 1
        end
    end
    return table.concat(parts)
end

local function callback_type_problems(text: string): { string }
    local problems: { string } = {}
    local blanked = blank_text(text)
    local line = 1
    local counted = 1
    local init = 1
    while true do
        local start, finish = blanked:find("%f[%w_]function%f[^%w_]", init)
        if not start or not finish then
            break
        end
        init = finish + 1
        local _, breaks = blanked:sub(counted, start - 1):gsub("\n", "")
        line += breaks
        counted = start
        local signature = blanked:match("^%s*(%b())", init)
            or blanked:match("^%s*%b<>%s*(%b())", init)
        if signature then
            local names: { string } = {}
            for _, param in ipairs(split_params(signature:sub(2, -2))) do
                local trimmed = param:match("^%s*(.-)%s*$") or ""
                if
                    trimmed ~= ""
                    and not trimmed:find("^[%a_][%w_]*%s*:")
                    and not trimmed:find("^%.%.%.%s*:")
                then
                    names[#names + 1] = trimmed:match("^[%a_][%w_]*") or "..."
                end
            end
            if #names > 0 then
                problems[#problems + 1] =
                    `{line}: an anonymous function has untyped parameters: {table.concat(
                        names,
                        ", "
                    )} (C-L19)`
            end
        end
    end
    return problems
end

local function summary_period_problems(lines: { string }): { string }
    local problems: { string } = {}
    local is_spec = false
    for _, line in ipairs(lines) do
        if line:find("^return.*command%(%{%s*$") then
            is_spec = true
            break
        end
    end
    if not is_spec then
        return problems
    end
    for number, line in ipairs(lines) do
        local text = line:match('^    summary = "(.*)",?%s*$')
            or line:match("^    summary = '(.*)',?%s*$")
        if text and text:find("%.$") then
            problems[#problems + 1] =
                `{number}: a command spec summary must not end in a period (S-L5)`
        end
    end
    return problems
end

local function check_luau_docs(state: State, files: { string })
    local lint = state.lint
    lint:step("luau param docs")
    lint:step("luau field docs")
    lint:step("luau opts")
    lint:step("luau callback types")
    lint:step("luau summary")
    for _, file in ipairs(files) do
        local text = read(state, file)
        local lines = split_lines(text)
        for _, problem in ipairs(param_doc_problems(lines)) do
            lint:fail("luau param docs", `{file}:{problem}`)
        end
        for _, problem in ipairs(field_doc_problems(lines)) do
            lint:fail("luau field docs", `{file}:{problem}`)
        end
        for _, problem in ipairs(opts_name_problems(lines)) do
            lint:fail("luau opts", `{file}:{problem}`)
        end
        for _, problem in ipairs(callback_type_problems(text)) do
            lint:fail("luau callback types", `{file}:{problem}`)
        end
        for _, problem in ipairs(summary_period_problems(lines)) do
            lint:fail("luau summary", `{file}:{problem}`)
        end
    end
end

---The built-in os functions whose bare call makes the name os taken.
local BUILTIN_OS_CALLS = { "time", "date", "clock", "difftime" }

---The testing functions a test file picks out on one line.
local TESTING_CALLS = { "test", "eq", "ok", "raises" }

type Binding = {
    ---the line of the require
    line: number,
    ---the local the module is bound to
    name: string,
    ---the module path with its alias, such as @dev/os
    module: string,
}

local function require_bindings(lines: { string }): { Binding }
    local found: { Binding } = {}
    for number, line in ipairs(lines) do
        local name, module, alias =
            line:match('^%s*local ([%w_]+) = require%("(@(%a+)/[%w_/]+)"%)%s*$')
        if name and module and (alias == "dev" or alias == "lib") then
            found[#found + 1] = { line = number, name = name, module = module }
        end
    end
    return found
end

local function name_candidates(module: string): { string }
    local segments: { string } = {}
    for segment in module:sub(2):gmatch("[^/]+") do
        segments[#segments + 1] = segment
    end
    local found: { string } = {}
    for start = #segments, 1, -1 do
        found[#found + 1] = table.concat(segments, "_", start)
    end
    return found
end

local function calls_builtin_os(lines: { string }): boolean
    for _, line in ipairs(lines) do
        for _, call in ipairs(BUILTIN_OS_CALLS) do
            if (" " .. line):find(`[^%w_."'@/]os%.{call}%(`) then
                return true
            end
        end
    end
    return false
end

local function expected_name(binding: Binding, all: { Binding }, builtin_os: boolean): string
    local options = name_candidates(binding.module)
    for _, option in ipairs(options) do
        local taken = option == "os" and builtin_os
        for _, other in ipairs(all) do
            if other.module ~= binding.module and other.name == option then
                taken = true
            end
        end
        if not taken then
            return option
        end
    end
    return options[#options]
end

local function require_name_problems(lines: { string }): { string }
    -- Read the requires, and the names a local must not take
    local all = require_bindings(lines)
    local builtin_os = calls_builtin_os(lines)
    local by_line: { [number]: Binding } = {}
    local bound: { [string]: boolean } = {}
    for _, binding in ipairs(all) do
        by_line[binding.line] = binding
        if not binding.name:find("^%u") then
            bound[binding.name] = true
        end
    end

    -- Report a require whose local is not the first free name, and a local that hides one
    local problems: { string } = {}
    for number, line in ipairs(lines) do
        local binding = by_line[number]
        if binding then
            local expected = expected_name(binding, all, builtin_os)
            if bound[binding.name] and expected ~= binding.name then
                problems[#problems + 1] =
                    `{number}: {binding.name} binds {binding.module}, bind {expected}`
            end
        else
            local name = line:match("^local function ([%w_]+)")
                or line:match("^local ([%w_]+)[ ,=:]")
            if name and bound[name] then
                problems[#problems + 1] = `{number}: {name} hides the require bound to it`
            end
        end
    end
    return problems
end

local function testing_line_problems(lines: { string }): { string }
    local problems: { string } = {}
    for number, line in ipairs(lines) do
        for _, call in ipairs(TESTING_CALLS) do
            if line:find(`^%s*testing%.{call}%f[%W]`) then
                problems[#problems + 1] = `{number}: pick {call} from testing on one line`
            end
        end
    end
    return problems
end

local function check_require_names(state: State, files: { string })
    local lint = state.lint
    lint:step("require names")
    for _, file in ipairs(files) do
        local lines = split_lines(read(state, file))
        for _, problem in ipairs(require_name_problems(lines)) do
            lint:fail("require names", `{file}:{problem}`)
        end
        if file:find("_test%.luau$") and not ("/" .. file):find("/fixtures/", 1, true) then
            for _, problem in ipairs(testing_line_problems(lines)) do
                lint:fail("require names", `{file}:{problem}`)
            end
        end
    end
end

type RuleId = {
    ---the repo-relative path of the YAML file
    file: string,
    ---the rule id the file names
    id: string,
}

local function rule_ids(state: State, dir: string): { RuleId }
    local found: { RuleId } = {}
    local names: { string } = fs.list(fs.join(state.root, dir)) or {}
    table.sort(names)
    for _, name in ipairs(names) do
        local text = if name:find("%.yml$") then fs.read(fs.join(state.root, dir, name)) else nil
        local id = if text then ("\n" .. text):match("\nid:[ \t]*([%w_%-]+)") else nil
        if id then
            table.insert(found, { file = `{dir}/{name}`, id = id })
        end
    end
    return found
end

local function check_rule_test_ids(state: State)
    local RULES_DIR = ".dev/ast-grep/rules"
    local RULE_TEST_DIR = ".dev/ast-grep/rule-test"
    local lint = state.lint
    lint:step("ast-grep rule ids")
    local defined: { [string]: boolean } = {}
    for _, rule in ipairs(rule_ids(state, RULES_DIR)) do
        defined[rule.id] = true
    end
    for _, test in ipairs(rule_ids(state, RULE_TEST_DIR)) do
        if not defined[test.id] then
            lint:fail(
                "ast-grep rule ids",
                `{test.file}: rule test names id {test.id}, which no file under rules/ defines`
            )
        end
    end
end

local function pattern(state: State, name: string, regex: string, message: string)
    if #state.rs_files == 0 then
        return
    end
    state.lint:step(name)
    for _, hit in ipairs(state.lint:grep(regex, state.rs_files)) do
        state.lint:fail(name, `{hit.file}:{hit.line}: {message}`)
    end
end

local function yq(state: State, ...: string): string
    local out = os.capture({ "yq", ... }, { cwd = state.root })
    return (out:gsub("\n+$", ""))
end

local function names(state: State, ...: string): { string }
    local out: { string } = {}
    for name in yq(state, ...):gmatch("[^\n]+") do
        out[#out + 1] = (name:gsub('"', ""))
    end
    return out
end

local function field(state: State, file: string, path: string): string
    return yq(state, "-r", "-p", "toml", "-o", "json", `{path} // ""`, file)
end

local function published(state: State, manifest: string): boolean
    local value: string
    if yq(state, "-p", "toml", "-o", "yaml", ".package.publish | kind", manifest) == "map" then
        value =
            yq(state, "-p", "toml", "-o", "json", "-I0", ".workspace.package.publish", "Cargo.toml")
    else
        value = yq(state, "-p", "toml", "-o", "json", "-I0", ".package.publish", manifest)
    end
    return value ~= "false" and value ~= "[]"
end

local function resolve(state: State, manifest: string, key: string): string
    local path = `.package["{key}"]`
    if yq(state, "-p", "toml", "-o", "yaml", `{path} | kind`, manifest) == "map" then
        return field(state, "Cargo.toml", `.workspace.package["{key}"]`)
    end
    return field(state, manifest, path)
end

local function check_edition(state: State, manifest: string)
    local edition = resolve(state, manifest, "edition")
    if edition ~= EDITION then
        local shown = if edition == "" then "unset" else edition
        state.lint:fail("manifests", `{manifest}: edition is '{shown}', want {EDITION}`)
    end
end

local function check_rust_version(state: State, manifest: string)
    local rust_version = resolve(state, manifest, "rust-version")
    if not published(state, manifest) then
        if fs.is_file(`{state.root}/rust-toolchain.toml`) and rust_version ~= "" then
            state.lint:fail(
                "manifests",
                `{manifest}: declares rust-version {rust_version}, \z
                but the crate sets publish = false, \z
                so remove it and let rust-toolchain.toml pin the compiler`
            )
        end
    elseif rust_version == "" then
        state.lint:fail(
            "manifests",
            `{manifest}: declares no rust-version, but the crate is published, \z
            and it does not set publish = false`
        )
    end
end

local function check_manifest(state: State, manifest: string)
    -- Hold the yq queries the manifest checks run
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

    -- Reject a path dependency with no exact version
    for _, dep in ipairs(names(state, "-p", "toml", "-o", "json", UNPINNED, manifest)) do
        state.lint:fail(
            "manifests",
            `{manifest}: path dependency '{dep}' needs an exact version, \z
            such as version = "=1.2.3"`
        )
    end

    -- Reject a banned dependency
    for _, dep in ipairs(names(state, "-p", "toml", "-o", "json", BANNED, manifest)) do
        if dep == "async-trait" then
            state.lint:fail(
                "manifests",
                `{manifest}: depends on async-trait, write async trait methods as native async fn`
            )
        else
            state.lint:fail("manifests", `{manifest}: depends on {dep}, use std::sync::LazyLock`)
        end
    end

    -- Reject thiserror in a published library crate
    local thiserror = #names(state, "-p", "toml", "-o", "json", THISERROR, manifest) > 0
    local has_lib = fs.is_file(fs.join(state.root, fs.dirname(manifest), "src/lib.rs"))
    if thiserror and has_lib and published(state, manifest) then
        state.lint:fail(
            "thiserror",
            `{manifest}: a library crate depends on thiserror, \z
            write the error type by hand with Display and Error impls`
        )
    end

    -- Check the edition and rust-version
    if yq(state, "-p", "toml", "-o", "yaml", ".package | kind", manifest) ~= "map" then
        local edition = field(state, manifest, ".workspace.package.edition")
        if edition ~= "" and edition ~= EDITION then
            state.lint:fail("manifests", `{manifest}: edition is {edition}, want {EDITION}`)
        end
        return
    end
    check_edition(state, manifest)
    check_rust_version(state, manifest)
end

local function mentions_debug_assertions(state: State): boolean
    for _, file in ipairs(state.rs_files) do
        if read(state, file):find("debug_assertions", 1, true) then
            return true
        end
    end
    return false
end

local function derive_in_order(text: string): boolean
    ---Derive traits in their required order
    local CANONICAL =
        { "Copy", "Clone", "Debug", "Default", "PartialEq", "Eq", "PartialOrd", "Ord", "Hash" }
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

local function check_derive_order(state: State)
    state.lint:step("derive order")
    for _, hit in ipairs(state.lint:grep([[derive\(]], state.rs_files)) do
        if not derive_in_order(hit.text) then
            state.lint:fail(
                "derive order",
                `{hit.file}:{hit.line}: derive list out of order, \z
                want Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash:{hit.text}`
            )
        end
    end
end

local function module_docs_run(state: State, file: string, start: number, count: number)
    if count > 0 and count < 4 then
        state.lint:fail(
            "module docs",
            `{file}:{start}: //! block is {count} lines, \z
            make it a 4+ line essay with a # section for an API module, \z
            or replace it with one /// line at the pub mod declaration`
        )
    end
end

local function check_module_docs(state: State, file: string)
    local name = fs.basename(file)
    if name == "lib.rs" or name == "main.rs" then
        return
    end
    local start, count, prev = 0, 0, 0
    local number = 0
    for line in (`{read(state, file)}\n`):gmatch("([^\n]*)\n") do
        number += 1
        if line:find("^%s*//!") then
            if count > 0 and number == prev + 1 then
                count += 1
            else
                module_docs_run(state, file, start, count)
                count = 1
                start = number
            end
            prev = number
        end
    end
    module_docs_run(state, file, start, count)
end

local function check_cfg_imports(state: State, file: string)
    local number = 0
    local cfg_line: number? = nil
    for line in (`{read(state, file)}\n`):gmatch("([^\n]*)\n") do
        number += 1
        if line:sub(1, 6) == "#[cfg(" then
            cfg_line = cfg_line or number
        elseif line:sub(1, 2) ~= "#[" then
            if cfg_line and line:sub(1, 4) == "use " then
                state.lint:fail(
                    "cfg imports",
                    `{file}:{cfg_line}: a #[cfg] use sits at the top level of the file, \z
                    move it into the mod or function it serves`
                )
            end
            cfg_line = nil
        end
    end
end

local function crate_of(state: State, file: string): string
    local crate = fs.dirname(file)
    while crate ~= "." and not fs.is_file(fs.join(state.root, crate, "Cargo.toml")) do
        crate = fs.dirname(crate)
    end
    return crate
end

local function check_unsafe(state: State)
    local ALLOWED_UNSAFE = [=[.workspace.metadata.style["allow-unsafe"] // [] | .[]
    | sub("^\./", "") | sub("/$", "")]=]
    state.lint:step("unsafe")
    local allowed: { [string]: boolean } = {}
    local listed = names(state, "-p", "toml", "-o", "json", ALLOWED_UNSAFE, "Cargo.toml")
    for _, crate in ipairs(listed) do
        allowed[crate] = true
    end
    local regex = [[^\s*#!?\[.*\b(allow|expect)\s*\([^)]*\bunsafe_code\b]]
    for _, hit in ipairs(state.lint:grep(regex, state.rs_files)) do
        local file = hit.file:gsub("^%./", "")
        local crate = crate_of(state, file)
        if not allowed[crate] then
            state.lint:fail(
                "unsafe",
                `{file}:{hit.line}: allows unsafe_code, but \z
                [workspace.metadata.style] allow-unsafe in Cargo.toml \z
                does not list the crate at '{crate}', and only the owner adds one`
            )
        end
    end
end

local function fetch_deny_data(state: State): boolean
    local FETCH_ATTEMPTS = 4
    local FETCH_WAIT_SECS = 5
    local lint = state.lint
    lint:step("cargo deny fetch")
    for attempt = 1, FETCH_ATTEMPTS do
        if os.run({ "cargo", "deny", "fetch", "all" }, { cwd = state.root }) == 0 then
            return true
        end
        if attempt < FETCH_ATTEMPTS then
            os.nap(FETCH_WAIT_SECS)
        end
    end
    lint:fail(
        "cargo deny fetch",
        `The cargo-deny data could not be fetched after {FETCH_ATTEMPTS} attempts.`
    )
    return false
end

local function has_nightly(state: State, pin: string): boolean
    local probe = os.run(
        { "cargo", `+{pin}`, "fmt", "--version" },
        { cwd = state.root, stdout = "null", stderr = "null" }
    )
    return probe == 0
end

local function install_nightly(state: State, pin: string): boolean
    state.lint:step("rustup install")
    local install = os.run(
        { "rustup", "toolchain", "install", pin, "--profile", "minimal", "--component", "rustfmt" },
        { cwd = state.root }
    )
    return install == 0 and has_nightly(state, pin)
end

local function check_rust_tools(state: State)
    -- Check formatting with nightly rustfmt, installing it under CI, or note that it is missing
    local lint = state.lint
    local skip = state.skip
    if not skip.fmt then
        local pin = read(state, ".dev/rust-nightly"):match("^%s*(%S+)")
        local ci = os.getenv("CI")
        local in_ci = ci ~= nil and ci ~= ""
        if not pin then
            lint:fail(
                "cargo fmt",
                "The `.dev/rust-nightly` file is missing or empty. Run `dev sync` to write it."
            )
        else
            local ready = has_nightly(state, pin)
            if not ready and in_ci then
                ready = install_nightly(state, pin)
                if not ready then
                    lint:fail(
                        "cargo fmt",
                        `The {pin} nightly rustfmt could not be installed with rustup.`
                    )
                end
            end
            if ready then
                lint:check("cargo fmt", { "cargo", `+{pin}`, "fmt", "--check" })
            elseif not in_ci then
                lint:missing(
                    "nightly rustfmt",
                    `Install {pin} with its rustfmt component.`,
                    "cargo fmt"
                )
            end
        end
    end

    -- Format and type-check the Lua under .dev and .ci
    local dev_lua = lint:dev_lua()
    if
        not skip.stylua
        and #dev_lua > 0
        and lint:have("stylua", "Install stylua and put it on PATH.")
    then
        lint:check(
            "stylua",
            lintset.with_files({ "stylua", "--check", "--config-path", "stylua.toml" }, dev_lua)
        )
    end
    if not skip["luau-analyze"] then
        lint:luau_analyze(dev_lua)
    end

    -- Run clippy over every target and feature
    if not skip.clippy then
        lint:check(
            "cargo clippy",
            { "cargo", "clippy", "--all-targets", "--all-features", "--", "-D", "warnings" }
        )
    end

    -- Run clippy again on the release build when a source mentions debug assertions
    if not skip.clippy and mentions_debug_assertions(state) then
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
    if
        not skip["ast-grep"]
        and lint:have("ast-grep", "Install ast-grep and put it on PATH.", "ast-grep scan")
    then
        if #state.rs_files > 0 then
            local scan = { "ast-grep", "scan", "--config", "sgconfig.yml" }
            lint:check("ast-grep scan", lintset.with_files(scan, state.rs_files))
        end
        lint:check("ast-grep test", { "ast-grep", "test", "--config", "sgconfig.yml" })
        check_rule_test_ids(state)
    end

    -- Check that the manifests are sorted
    if
        not skip.sort
        and lint:have("cargo-sort", "Install cargo-sort and put it on PATH.", "cargo sort")
    then
        lint:check("cargo sort", { "cargo", "sort", "--check", "--workspace" })
    end

    -- Check the dependencies with cargo deny, fetching its data first with retries
    if
        not skip.deny
        and lint:have("cargo-deny", "Install cargo-deny and put it on PATH.", "cargo deny")
    then
        local fetched = true
        if os.getenv("CARGO_NET_OFFLINE") ~= "true" then
            fetched = fetch_deny_data(state)
        end
        if fetched then
            local check = { "cargo", "deny", "--offline", "check", "-W", "unmaintained" }
            lint:check("cargo deny", check)
        end
    end
end

local function check_manifests(state: State)
    local lint = state.lint
    if lint:have("yq", "Install yq and put it on PATH.", "manifests") then
        local manifests = lint:files({ "Cargo.toml" })
        table.sort(manifests)
        lint:step("manifests")
        for _, manifest in ipairs(manifests) do
            check_manifest(state, manifest)
        end
    end
end

local function check_sources(state: State)
    local lint = state.lint
    if lint:have("rg", "Install rg and put it on PATH.", "source patterns") then
        check_derive_order(state)

        lint:step("module docs")
        for _, file in ipairs(state.rs_files) do
            check_module_docs(state, file)
        end

        lint:step("cfg imports")
        for _, file in ipairs(state.rs_files) do
            check_cfg_imports(state, file)
        end

        lint:step("comment periods")
        for _, file in ipairs(state.rs_files) do
            for _, number in ipairs(lintset.periods(read(state, file))) do
                lint:fail(
                    "comment periods",
                    `{file}:{number}: a // one-liner ends in a period, drop it`
                )
            end
        end

        lint:step("comment runs")
        for _, file in ipairs(state.rs_files) do
            lint:comment_runs(file, "//")
        end

        pattern(
            state,
            "getters",
            [[^\s*pub(\([^)]*\))?\s+(const\s+|async\s+|unsafe\s+)*fn\s+get_]],
            "pub fn get_ names an accessor with a verb, name it after the noun"
        )
        pattern(
            state,
            "doc headings",
            [[^\s*//[/!]\s*##+\s]],
            "a doc comment heading below h1, use a single # section"
        )

        lint:step("comment spacing")
        for _, file in ipairs(lint:files({ "*.rs", "*.lua", "*.luau", "*.sh" })) do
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
        lint:have("rg", "Install rg and put it on PATH.", "unsafe")
        and lint:have("yq", "Install yq and put it on PATH.", "unsafe")
    then
        check_unsafe(state)
    end
end

return command({
    summary = "Lint the Rust workspace",
    long = LONG,
    group = "Check your work",
    flags = {
        {
            name = "skip",
            kind = "string",
            repeatable = true,
            choices = ALL_SKIP_WORDS,
            help = "leave one check out of this run (repeat the flag for more, "
                .. "and a project adds words under [lint] skip)",
        },
    },
    run = function(opts: { skip: { string }? }, _: unknown, ctx: lintset.LintCtx): number
        -- Sort the skip words given into tool words and project words
        local lint = lintset.new(ctx)
        local skip: { [string]: boolean } = {}
        local skipped: { string } = {}
        local project_words: { string } = {}
        local tool_words: { [string]: boolean } = {}
        for _, word in ipairs(SKIP_WORDS) do
            tool_words[word] = true
        end
        for _, word in ipairs(opts.skip or {}) do
            if not skip[word] then
                skip[word] = true
                if tool_words[word] then
                    skipped[#skipped + 1] = word
                else
                    project_words[#project_words + 1] = word
                end
            end
        end
        if #skipped > 0 then
            command.note(`Lint skips these checks on request: {table.concat(skipped, ", ")}.`)
        end
        if #project_words > 0 then
            command.note(
                `Project skip words given: {table.concat(project_words, ", ")}. `
                    .. "The project lint hook decides what they skip."
            )
        end

        -- Gather the Rust files and check the tools, the manifests and the sources
        local state: State = {
            lint = lint,
            root = ctx.root,
            rs_files = lint:files({ "*.rs" }),
            skip = skip,
        }

        check_rust_tools(state)
        check_manifests(state)
        check_sources(state)

        -- Check the stanza headers of the Lua files
        lint:step("stanza headers")
        lint.skip_hidden = true
        for _, file in ipairs(lint:all_lua()) do
            lint:stanza_headers(file)
        end
        lint.skip_hidden = false

        -- Check the strict directive of the dev Lua files
        check_strict_directive(state, lint:dev_lua())

        -- Check the descriptions, the type fields and the parameter names of the Luau files
        lint.skip_hidden = true
        local _, luau_files = lintset.split_lua(lint:all_lua())
        lint.skip_hidden = false
        check_luau_docs(state, luau_files)

        -- Check the names of the require locals and the testing picks of the Luau files
        check_require_names(state, luau_files)

        -- Refuse a ---@ type line in a Luau file
        if lint:have("rg", "Install rg and put it on PATH.", "luau annotations") then
            lint:step("luau annotations")
            for _, hit in ipairs(lint:grep(ANNOTATION, luau_files)) do
                lint:fail(
                    "luau annotations",
                    `{hit.file}:{hit.line}: a ---@ type line in a .luau file, write a type alias`
                )
            end
        end

        -- Check the standalone files
        lint:standalone()

        -- Run the project lint module and report a raise as one failure
        local ok, err = pcall(function()
            local run_project: lintset.LintProject? = lintset.project_module(ctx.root, "lint")
            if run_project then
                local hook_ctx: lintset.LintProjectCtx = {
                    root = ctx.root,
                    verbose = ctx.verbose,
                    skip = skip,
                }
                run_project(lint, hook_ctx)
            end
        end)
        if not ok then
            lint:step("project lint")
            lint:fail("project lint", `.dev/project/lint.luau: {tostring(err)}`)
        end

        -- --- project-specific checks below ---

        return lint:finish()
    end,
})
