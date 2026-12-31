-- Run the dev commands on an Arch Linux container, one job per command
--
--   ci run --tree local --job lint -f
--   ci run --tree local --job test -f
--   ci run --tree local --job build -f
--   ci run --tree local --job load -f
--
-- The load job builds the release binary, starts it on loopback with a seeded corpus and prints
-- p50, p99 and max seconds per route under 40 parallel clients.
--
-- The regress-baseline job builds a baseline tree, serves it under a frozen clock, replays every
-- manifest entry on it with the screenshot harness and keeps regress-baseline.tgz (the shots, the
-- entry ids, the Chromium version and the seeder logs). It sets reuse, so a later run on the same
-- tree, image and dev reuses the shots at no machine time, and it fails when an entry fails to
-- replay, so a bad baseline is never reused.
--
-- The regress job builds the shipped tree, serves it under a frozen clock, replays every entry
-- and fails when the screenshot harness's regress.mjs finds any pixel difference with the baseline
-- shots in .ci-baseline-shots/. The words after `--` on `ci run`, as in `--only id,id`, reach
-- either job as ci.args and go to the harness's regress step.
--
-- The `--expect id,id` words list the entries that must differ, and dev regress hands them to the
-- regress job only, so the baseline job keeps its reuse.
--
-- A staged baseline tree runs the baseline job, its shots are pulled into .ci-baseline-shots/ of a
-- staged copy of the working copy, and the regress job runs on that copy. A copy with no
-- uncommitted change is named for its commit's tree, so the run's tree is the one a board check
-- expects.
--
-- The regress job prints the copy's .ci-shipped first and fails when it is missing. Each job
-- prints a `phase NAME: N s` line after each of its phases, so its log holds the seconds each
-- took.
--
-- The regress job keeps regress-report.tgz (report.json plus candidate, baseline and
-- diff screenshots). `ci ps RUN` lists the files and `ci cp RUN:PATH DST`
-- fetches one.

local TOOLCHAIN = "1.99.1"

local RUNNER = { target = "archlinux-rust" }

-- The nix check build and the test build need more memory than the 8 GiB medium guest has
local LARGE_RUNNER = { target = "archlinux-rust", shape = "large" }

-- Prefix cargo's directory on every command, since each ci.sh gets a fresh shell
local function run(title, command)
    return ci.sh("export PATH=$HOME/.cargo/bin:$PATH; " .. command, { title = title })
end

local function shell_quote(word)
    return "'" .. (word:gsub("'", "'\\''")) .. "'"
end

local function check_rust()
    ci.group("Check Rust toolchain", function()
        run(
            "Check toolchain",
            "rustup toolchain list | grep -q '^"
                .. TOOLCHAIN
                .. "-' || { echo 'image has no toolchain "
                .. TOOLCHAIN
                .. "' >&2; exit 1; }"
        )
        run(
            "Check cargo tools",
            "rustc --version | grep -q '^rustc "
                .. TOOLCHAIN
                .. " ' && cargo nextest --version >/dev/null"
        )
    end)
end

local BROWSER_RUNNER = { target = "archlinux-browser" }

local SHIPPED_SCRIPT = [=[
[ -f .ci-shipped ] || { echo "The shipped tree has no .ci-shipped file." >&2; exit 1; }
cat .ci-shipped
]=]

local REGRESS_PRELUDE = [=[
set -euo pipefail
export PATH=$HOME/.cargo/bin:$PATH
export PW_NODE_MODULES=/opt/playwright/node_modules
export PLAYWRIGHT_BROWSERS_PATH=/opt/playwright/browsers
export FAKETIME_LIB=/usr/lib/faketime/libfaketime.so.1
root=$PWD
SECONDS=0
mark=0
phase() { echo "phase $1: $((SECONDS - mark)) s"; mark=$SECONDS; }
]=]

local COPY_SEEDERS = [=[
for pair in $pairs; do
  src=${pair%%:*}
  dst=$seeders/${pair##*:}
  mkdir -p "$dst"
  for f in "$out/$src"/seed-*.err; do
    [ -f "$f" ] && cp "$f" "$dst/" || true
  done
done
]=]

local function quoted_words(words)
    local quoted = {}
    for _, word in ipairs(words) do
        quoted[#quoted + 1] = shell_quote(word)
    end
    return table.concat(quoted, " ")
end

local function regress_baseline_script(words)
    return REGRESS_PRELUDE
        .. [=[
out=$root/regress-baseline-out
rm -rf "$out" && mkdir -p "$out"

CARGO_TARGET_DIR=$root/target dev build
phase "baseline build"

trap 'for s in "$out"/base/state.json; do
  [ -f "$s" ] && kill "$(jq -r .pid "$s")" 2>/dev/null || true; done' EXIT
dev shots startserver "$root/target/release/pomb" 3420 "$out/base" >/dev/null
phase "server start"

dev shots regress --baseline "$out/base/state.json" --out "$out/kept" ]=]
        .. quoted_words(words)
        .. [=[

phase "case replay"
seeders=$out/kept
pairs=base:seeders
]=]
        .. COPY_SEEDERS
        .. [=[
tar czf "$root/regress-baseline.tgz" -C "$out/kept" shots baseline.json seeders
]=]
end

local function regress_script(words)
    return REGRESS_PRELUDE
        .. [=[
out=$root/regress-out
rm -rf "$out" && mkdir -p "$out"

[ -d .ci-baseline-shots ] || { echo "The shipped tree has no .ci-baseline-shots/ folder." >&2; exit 1; }

CARGO_TARGET_DIR=$root/target dev build
phase "candidate build"

trap 'for s in "$out"/cand/state.json; do
  [ -f "$s" ] && kill "$(jq -r .pid "$s")" 2>/dev/null || true; done' EXIT
dev shots startserver "$root/target/release/pomb" 3421 "$out/cand" >/dev/null
phase "server start"

rc=0
dev shots regress --candidate "$out/cand/state.json" \
  --baseline-dir "$root/.ci-baseline-shots" --out "$out/report" ]=]
        .. quoted_words(words)
        .. [=[
 || rc=$?
phase "case replay"
dev shots overflow "$out/cand/state.json" 390 || rc=$?
phase "overflow"
dev shots finder --candidate "$out/cand/state.json" || rc=$?
phase "finder"
dev shots cardmenu --candidate "$out/cand/state.json" || rc=$?
phase "cardmenu"
dev shots chartexport --candidate "$out/cand/state.json" || rc=$?
phase "chartexport"
echo "$rc" >"$out/rc"
seeders=$out/seeders
pairs=cand:candidate
]=]
        .. COPY_SEEDERS
        .. [=[
mkdir -p "$seeders/baseline"
cp -a "$root/.ci-baseline-shots/seeders/." "$seeders/baseline/"
tar czf "$root/regress-report.tgz" -C "$out" report -C "$seeders" candidate baseline
]=]
end

return {
    name = "jobs",
    on = { change = true },
    jobs = {
        -- Set reuse on pass or fail jobs and on the baseline job, whose artifact is its result
        lint = {
            title = "Lint Rust",
            fail_fast = true,
            reuse = true,
            matrix = { RUNNER },
            run = function()
                check_rust()
                run("Run lint", "dev lint")
            end,
        },
        test = {
            title = "Test Rust",
            reuse = true,
            matrix = { LARGE_RUNNER },
            run = function()
                check_rust()
                local command = "dev test"
                local args = {}
                for _, word in ipairs(ci.args) do
                    args[#args + 1] = shell_quote(word)
                end
                if #args > 0 then
                    command = command .. " -- " .. table.concat(args, " ")
                end
                run("Run tests", command)
            end,
        },
        nixcheck = {
            title = "Nix check",
            reuse = true,
            matrix = { LARGE_RUNNER },
            run = function()
                check_rust()
                run("Run nix check", "dev nixcheck")
            end,
        },
        build = {
            title = "Build Rust",
            matrix = { RUNNER },
            run = function()
                check_rust()
                run("Build release", "dev build")
            end,
        },
        lock = {
            title = "Resolve Cargo.lock",
            matrix = { RUNNER },
            run = function()
                local update = "cargo update -p " .. shell_quote(ci.args[1] or "")
                if ci.args[2] then
                    update = update .. " --precise " .. shell_quote(ci.args[2])
                end
                run("Update Cargo.lock", update)
                ci.artifact("Cargo.lock")
            end,
        },
        load = {
            title = "Load Pomb",
            matrix = { RUNNER },
            run = function()
                check_rust()
                run("Build release", "dev build")
                local command = "dev load"
                local args = {}
                for _, word in ipairs(ci.args) do
                    args[#args + 1] = shell_quote(word)
                end
                if #args > 0 then
                    command = command .. " " .. table.concat(args, " ")
                end
                run("Run load", command)
            end,
        },
        ["regress-baseline"] = {
            title = "Regress baseline browser",
            reuse = true,
            matrix = { BROWSER_RUNNER },
            run = function()
                check_rust()
                ci.sh(regress_baseline_script(ci.args), { title = "Run regress baseline" })
                ci.artifact("regress-baseline.tgz")
            end,
        },
        regress = {
            title = "Regress browser",
            matrix = { BROWSER_RUNNER },
            run = function()
                ci.sh(SHIPPED_SCRIPT, { title = "Print shipped tree" })
                check_rust()
                ci.sh(regress_script(ci.args), { title = "Run regress" })
                ci.artifact("regress-report.tgz")
                ci.sh("exit $(cat regress-out/rc)", { title = "Check regress result" })
            end,
        },
    },
}
