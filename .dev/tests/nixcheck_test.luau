--!strict
local fs = require("@dev/fs")
local os = require("@dev/os")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local gitenv = require("@lib/pomb/gitenv")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

os.defaults.env = gitenv.env

local SANDBOX_FAILS = table.concat({
    [[if [ "$(eval echo \${$#})" = true ]; then exit 0; fi]],
    "exit 5",
}, "\n")

local LOGS_ARGUMENTS = table.concat({
    [[echo "$*" >>"${0%/*}/../unshare.log"]],
    "exit 0",
}, "\n")

local SANDBOX = `{testkit.root}/.dev/standalone/__nixcheck_sandbox.sh`

local function mktemp_dir(template: string): string
    local out, code = os.capture({ "mktemp", "-d", template })
    assert(code == 0, `mktemp {template} failed`)
    return (out:gsub("\n$", ""))
end

local function var_tmp_dir(): string
    return mktemp_dir("/var/tmp/pomb-nixcheck.XXXXXX")
end

local function nixcheck(
    target: string,
    unshare_body: string,
    words: { string }?,
    dir: string?
): (string, number, string, string)
    local root = testkit.project(dir)
    gitenv.git(root, "init", "-q")
    gitenv.git(root, "commit", "-q", "--allow-empty", "-m", "base")
    assert(fs.mkdir(`{root}/bin`, { parents = true }))
    testkit.stub(`{root}/bin/unshare`, unshare_body)
    testkit.stub(`{root}/bin/cargo`, [[echo "$POMB_BUILD_SHA" >>"${0%/*}/../cargo.log"]])
    testkit.stub(`{root}/bin/cargo-nextest`, "exit 0")
    local out, code, err =
        testenv.command(root, words or { "nixcheck" }, { env = { CARGO_TARGET_DIR = target } })
    return out, code, err, root
end

test("dev nixcheck refuses a target directory under /var/tmp outside the checkout", function()
    local _, code, err = nixcheck("/var/tmp/pomb-nixcheck-target", "exit 0")
    eq(code, 1)
    ok(err:find("under /var/tmp outside the checkout", 1, true), err)
    ok(err:find("CARGO_TARGET_DIR", 1, true), err)
end)

test(
    "dev nixcheck runs the sandbox for a checkout and its default target under /var/tmp",
    function()
        local base = var_tmp_dir()
        local _, code, err = nixcheck("", SANDBOX_FAILS, nil, base)
        assert(fs.remove(base, { recursive = true }))
        eq(code, 5, err)
    end
)

test("dev nixcheck refuses a target beside a checkout under /var/tmp", function()
    local base = var_tmp_dir()
    assert(fs.mkdir(`{base}/checkout`))
    local _, code, err = nixcheck(`{base}/beside`, "exit 0", nil, `{base}/checkout`)
    assert(fs.remove(base, { recursive = true }))
    eq(code, 1)
    ok(err:find("under /var/tmp outside the checkout", 1, true), err)
end)

test("dev nixcheck refuses /var/tmp reached through dot dot", function()
    local _, code, err = nixcheck("/var/tmp/../tmp/pomb-nixcheck-target", "exit 0")
    eq(code, 1)
    ok(err:find("under /var/tmp", 1, true), err)
end)

test("dev nixcheck passes the sandbox exit code with the default target directory", function()
    local _, code, err = nixcheck("", SANDBOX_FAILS)
    eq(code, 5, err)
end)

test("dev nixcheck runs the sandbox for a target directory outside /var/tmp", function()
    local _, code, err = nixcheck("/tmp/pomb-nixcheck-target", SANDBOX_FAILS)
    eq(code, 5, err)
end)

test("dev nixcheck builds the archive with POMB_BUILD_SHA set to the commit under test", function()
    local _, code, err, root = nixcheck("/tmp/pomb-nixcheck-target", SANDBOX_FAILS)
    eq(code, 5, err)
    local log = assert(fs.read(`{root}/cargo.log`))
    eq(log, gitenv.git(root, "rev-parse", "HEAD") .. "\n")
end)

test("dev nixcheck sets POMB_BUILD_SHA to a placeholder when the tree has no history", function()
    local root = testkit.project()
    assert(fs.mkdir(`{root}/bin`, { parents = true }))
    testkit.stub(`{root}/bin/unshare`, SANDBOX_FAILS)
    testkit.stub(`{root}/bin/cargo`, [[echo "$POMB_BUILD_SHA" >>"${0%/*}/../cargo.log"]])
    testkit.stub(`{root}/bin/cargo-nextest`, "exit 0")
    local _, code, err = testenv.command(
        root,
        { "nixcheck" },
        { env = { CARGO_TARGET_DIR = "/tmp/pomb-nixcheck-target" } }
    )
    eq(code, 5, err)
    eq(assert(fs.read(`{root}/cargo.log`)), string.rep("0", 40) .. "\n")
end)

test("dev nixcheck passes a flag after the archive to the sandbox", function()
    local _, code, err, root =
        nixcheck("/tmp/pomb-nixcheck-target", LOGS_ARGUMENTS, { "nixcheck", "-j", "1" })
    eq(code, 0, err)
    local log = assert(fs.read(`{root}/unshare.log`))
    ok(log:find(" -j 1\n$"), log)
end)

local function trimmed_id(flag: string): string
    local out = os.capture({ "id", flag })
    return (out:gsub("\n$", ""))
end

local function unshared(argv: { string }): (number, string)
    local errfile = assert(fs.mktemp({ prefix = "nixcheck-err" }))
    local prefix = { "unshare", "--user", "--map-root-user", "--mount", "--net" }
    for _, word in ipairs(argv) do
        prefix[#prefix + 1] = word
    end
    local _, code = os.capture(prefix, { stderr = errfile })
    local err = fs.read(errfile) or ""
    fs.remove(errfile)
    return code, err
end

local function run_sandbox(
    checkout: string,
    base: string,
    parent: string
): ({ string }, number, string)
    assert(fs.write(`{base}/host-only-base`, "x"))
    assert(fs.write(`{checkout}/marker`, "here"))
    testkit.stub(
        `{checkout}/nextest-stub`,
        table.concat({
            [[list() { ls -A "$2" 2>/dev/null | while read -r e; do echo "$1:$e"; done; }]],
            "{",
            [[echo "tmpdir=$TMPDIR"]],
            [[echo "args=$*"]],
            "list tmp /var/tmp",
            `list base {base}`,
            `list parent {parent}`,
            `echo "marker=$(cat {checkout}/marker)"`,
            "} >" .. checkout .. "/report",
        }, "\n")
    )
    local uid = trimmed_id("-u")
    local gid = trimmed_id("-g")
    local code, err = unshared({
        SANDBOX,
        `{checkout}/archive`,
        checkout,
        uid,
        gid,
        `{checkout}/nextest-stub`,
    })
    local lines = {}
    for line in (fs.read(`{checkout}/report`) or ""):gmatch("[^\n]+") do
        lines[#lines + 1] = line
    end
    return lines, code, err
end

local function with_prefix(lines: { string }, prefix: string): { string }
    local found = {}
    for _, line in ipairs(lines) do
        if line:sub(1, #prefix) == prefix then
            found[#found + 1] = line
        end
    end
    return found
end

local function without_tools(lines: { string }): { string }
    local found = {}
    for _, line in ipairs(with_prefix(lines, "tmp:")) do
        if line:sub(1, 10) ~= "tmp:tools." then
            found[#found + 1] = line
        end
    end
    return found
end

test("the nixcheck sandbox keeps only the checkout of /var/tmp, at its own path", function()
    local base = var_tmp_dir()
    local checkout = `{base}/ci-run/repo`
    assert(fs.mkdir(checkout, { parents = true }))
    assert(fs.write(`{base}/ci-run/host-only-run`, "x"))
    local lines, code, err = run_sandbox(checkout, base, `{base}/ci-run`)
    assert(fs.remove(base, { recursive = true }))
    eq(code, 0, err)
    eq(with_prefix(lines, "tmpdir="), { "tmpdir=/var/tmp" })
    eq(
        with_prefix(lines, "args="),
        { `args=nextest run --archive-file {checkout}/archive --workspace-remap {checkout}` }
    )
    eq(without_tools(lines), { `tmp:{base:match("[^/]+$")}` })
    eq(with_prefix(lines, "base:"), { "base:ci-run" })
    eq(with_prefix(lines, "parent:"), { "parent:repo" })
    eq(with_prefix(lines, "marker="), { "marker=here" })
end)

test("the nixcheck sandbox gives a checkout outside /var/tmp an empty private /var/tmp", function()
    local base = var_tmp_dir()
    local checkout = mktemp_dir("/tmp/pomb-nixcheck.XXXXXX")
    local lines, code, err = run_sandbox(checkout, base, checkout)
    assert(fs.remove(base, { recursive = true }))
    assert(fs.remove(checkout, { recursive = true }))
    eq(code, 0, err)
    eq(with_prefix(lines, "tmpdir="), { "tmpdir=/var/tmp" })
    eq(without_tools(lines), {})
    eq(with_prefix(lines, "base:"), {})
    eq(with_prefix(lines, "marker="), { "marker=here" })
end)

test("the nixcheck sandbox refuses /var/tmp itself as the checkout", function()
    local code, err = unshared({ SANDBOX, "/var/tmp/archive", "/var/tmp", "0", "0", "true" })
    eq(code, 1, err)
    ok(err:find("The checkout is /var/tmp itself", 1, true), err)
end)
