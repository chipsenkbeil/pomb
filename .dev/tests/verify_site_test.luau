--!strict
local fs = require("@dev/fs")
local os = require("@dev/os")
local testenv = require("@dev/testenv")
local testing = require("@dev/testing")
local testkit = require("@lib/pomb/testkit")
local test, eq, ok = testing.test, testing.eq, testing.ok

local SHA = "0123456789abcdef0123456789abcdef01234567"
local OTHER = "fedcba9876543210fedcba9876543210fedcba98"
local STRICT_CSP = "default-src 'self'; script-src 'self'; frame-ancestors 'none'"
local MAX_AGE = "max-age=31536000; includeSubDomains"

local CURL_BODY = table.concat({
    [[echo "$*" >>"${0%/*}/../curl.log"]],
    "for url; do :; done",
    "case $url in",
    "*/api/v1/version)",
    [[n=$(cat "${0%/*}/../version.count" 2>/dev/null || echo 0)]],
    "n=$((n + 1))",
    [[echo "$n" >"${0%/*}/../version.count"]],
    [[if [ "$n" -gt "$SITE_MISSES" ]; then sha=$SITE_SHA; else sha=none; fi]],
    [[printf '{"build_sha":"%s"%s}' "$sha" "$SITE_UPDATE" ;;]],
    "*/login)",
    [[printf 'HTTP/2 %s\r\nlocation: %s\r\ncontent-security-policy: %s\r\nstrict-transport-security: %s\r\n\r\nstatus=%s\n' "$SITE_LOGIN" "$SITE_LOGIN_TO" "$SITE_CSP" "$SITE_HSTS" "$SITE_LOGIN" ;;]],
    "*/setup)",
    [[printf 'HTTP/2 %s\r\nlocation: %s\r\n\r\nstatus=%s\n' "$SITE_SETUP" "$SITE_SETUP_TO" "$SITE_SETUP" ;;]],
    "esac",
}, "\n")

type Site = {
    --- the build_sha the stub site reports once it has taken the build
    sha: string,
    --- how many version requests answer with another sha before the build lands
    misses: number,
    --- the status of /login
    login: string,
    --- the location header of /login
    login_to: string,
    --- the status of /setup
    setup: string,
    --- the location header of /setup
    setup_to: string,
    --- the content-security-policy header of /login
    csp: string,
    --- the strict-transport-security header of /login
    hsts: string,
    --- the last_update member of the version answer, with its leading comma, or empty for none
    update: string,
    --- the sha that main holds on the remote
    main: string,
    --- the poll limit
    limit_secs: number,
}

local function good(): Site
    return {
        sha = SHA,
        misses = 0,
        login = "200",
        login_to = "",
        setup = "303",
        setup_to = "/",
        csp = STRICT_CSP,
        hsts = MAX_AGE,
        update = `,"last_update":\{"status":"ok","id":"v1.2.3"\}`,
        main = SHA,
        limit_secs = 0,
    }
end

local function verify(channel: string, site: Site): (string, number, string)
    local root = assert(fs.realpath(testenv.tempdir()))
    assert(fs.mkdir(`{root}/bin`))
    testkit.stub(`{root}/bin/curl`, CURL_BODY)
    testkit.stub(`{root}/bin/git`, `printf '%s\trefs/heads/main\n' {site.main}`)
    local script = `{testkit.root}/.dev/standalone/__verify_site.sh`
    local out, code = os.capture({ "bash", script, channel, SHA }, {
        env = {
            PATH = `{root}/bin:{os.getenv("PATH") or ""}`,
            SITE_SHA = site.sha,
            SITE_MISSES = tostring(site.misses),
            SITE_LOGIN = site.login,
            SITE_LOGIN_TO = site.login_to,
            SITE_SETUP = site.setup,
            SITE_SETUP_TO = site.setup_to,
            SITE_CSP = site.csp,
            SITE_HSTS = site.hsts,
            SITE_UPDATE = site.update,
            VERIFY_SITE_LIMIT_SECS = tostring(site.limit_secs),
            VERIFY_SITE_STEP_SECS = "0",
        },
        stderr = "null",
    })
    return out, code, root
end

local SSH_BODY = table.concat({
    "cat >/dev/null",
    [[printf 'last-update %s\n' "$BOX_LAST"]],
    "echo setupcode absent",
    "echo journal-lines 0",
    "echo backup present",
    "echo archives present",
    "echo releases 2",
}, "\n")

local function verify_command(site: Site, record: string): (string, number)
    local root = testkit.project()
    assert(fs.mkdir(`{root}/bin`))
    testkit.stub(`{root}/bin/curl`, CURL_BODY)
    testkit.stub(`{root}/bin/ssh`, SSH_BODY)
    local out, code = testenv.command(root, { "site", "verify", "nightly", SHA }, {
        env = {
            POMB_HOST = "deploy@box.test",
            BOX_LAST = record,
            SITE_SHA = site.sha,
            SITE_MISSES = "0",
            SITE_LOGIN = site.login,
            SITE_LOGIN_TO = site.login_to,
            SITE_SETUP = site.setup,
            SITE_SETUP_TO = site.setup_to,
            SITE_CSP = site.csp,
            SITE_HSTS = site.hsts,
            SITE_UPDATE = site.update,
        },
    })
    return out, code
end

test("dev site verify fails a version answer with last_update null beside an ok record", function()
    local site = good()
    site.update = ',"last_update":null'
    local out, code = verify_command(site, "2026-12-21T10:00:00Z ok: 0123456789ab")
    eq(code, 1, out)
    ok(out:find("PASS  The last-update-nightly record says ok for 0123456789ab.", 1, true), out)
    ok(
        out:find(
            "FAIL  The version answer at https://nightly.pomb.app reports no last update",
            1,
            true
        ),
        out
    )
    ok(out:find("POMB_UPDATE_RECORD", 1, true), out)
end)

test(
    "dev site verify fails a version answer with no last_update member beside an ok record",
    function()
        local site = good()
        site.update = ""
        local out, code = verify_command(site, "2026-12-21T10:00:00Z ok: 0123456789ab")
        eq(code, 1, out)
        ok(
            out:find(
                "FAIL  The version answer at https://nightly.pomb.app reports no last update",
                1,
                true
            ),
            out
        )
        ok(out:find("POMB_UPDATE_RECORD", 1, true), out)
    end
)

test("dev site verify fails a version answer that names another result than the record", function()
    local site = good()
    site.update = `,"last_update":\{"status":"failed","id":"0123456789ab"\}`
    local out, code = verify_command(site, "2026-12-21T10:00:00Z ok: 0123456789ab")
    eq(code, 1, out)
    ok(
        out:find(
            "FAIL  The version answer at https://nightly.pomb.app says failed: 0123456789ab",
            1,
            true
        ),
        out
    )
end)

test("dev site verify fails a version answer that names another id than the record", function()
    local site = good()
    site.update = `,"last_update":\{"status":"ok","id":"aaaaaaaaaaaa"\}`
    local out, code = verify_command(site, "2026-12-21T10:00:00Z ok: 0123456789ab")
    eq(code, 1, out)
    ok(
        out:find(
            "FAIL  The version answer at https://nightly.pomb.app says ok: aaaaaaaaaaaa",
            1,
            true
        ),
        out
    )
end)

test("dev site verify passes a version answer that matches the record", function()
    local site = good()
    site.update = `,"last_update":\{"status":"ok","id":"0123456789ab"\}`
    local out, code = verify_command(site, "2026-12-21T10:00:00Z ok: 0123456789ab")
    eq(code, 0, out)
    ok(
        out:find(
            "PASS  The version answer at https://nightly.pomb.app carries the last update.",
            1,
            true
        ),
        out
    )
    ok(not out:find("FAIL", 1, true), out)
end)

test("verify_site passes a stable site with the wanted sha and good headers", function()
    local out, code, root = verify("stable", good())
    eq(code, 0, out)
    ok(out:find("PASS  The build_sha at https://pomb.app is 0123456789ab.", 1, true), out)
    ok(out:find("PASS  The /login page answers 200 and /setup redirects to /", 1, true), out)
    ok(out:find("PASS  The content-security-policy header is strict.", 1, true), out)
    ok(out:find("PASS  The strict-transport-security header is set", 1, true), out)
    ok(not out:find("FAIL", 1, true), out)
    local log = assert(fs.read(`{root}/curl.log`))
    ok(log:find("-D - ", 1, true), log)
    ok(log:find("https://pomb.app/login", 1, true), log)
end)

test("verify_site passes a nightly site whose main has not moved", function()
    local out, code = verify("nightly", good())
    eq(code, 0, out)
    ok(out:find("https://nightly.pomb.app is 0123456789ab", 1, true), out)
end)

test("verify_site passes a fresh instance that sends /login to /setup", function()
    local site = good()
    site.login = "303"
    site.login_to = "/setup"
    site.setup = "200"
    local out, code = verify("stable", site)
    eq(code, 0, out)
    ok(out:find("PASS  The /login page redirects to /setup and /setup answers 200", 1, true), out)
end)

test("verify_site polls until the site takes the build", function()
    local site = good()
    site.misses = 2
    site.limit_secs = 30
    local out, code = verify("stable", site)
    eq(code, 0, out)
    ok(out:find("The stable channel runs none, waiting for 0123456789ab.", 1, true), out)
    ok(out:find("PASS  The build_sha at https://pomb.app is 0123456789ab.", 1, true), out)
end)

test("verify_site fails a wrong sha once the limit passes", function()
    local site = good()
    site.sha = OTHER
    local out, code = verify("stable", site)
    eq(code, 1, out)
    ok(out:find("Gave up waiting after 0 seconds.", 1, true), out)
    ok(out:find("FAIL  The build_sha at https://pomb.app is fedcba987654", 1, true), out)
end)

test("verify_site fails when /login and /setup answer unexpected statuses", function()
    local site = good()
    site.login = "500"
    site.setup = "500"
    local out, code = verify("stable", site)
    eq(code, 1, out)
    ok(out:find("FAIL  The /login page answered 500 and /setup answered 500.", 1, true), out)
end)

test("verify_site fails a content security policy that allows unsafe-eval", function()
    local site = good()
    site.csp = "default-src 'self'; script-src 'self' 'unsafe-eval'; frame-ancestors 'none'"
    local out, code = verify("stable", site)
    eq(code, 1, out)
    ok(out:find("FAIL  The content-security-policy header is missing or loose.", 1, true), out)
end)

test("verify_site passes a content security policy that allows wasm-unsafe-eval", function()
    local site = good()
    site.csp = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; frame-ancestors 'none'"
    local out, code = verify("stable", site)
    eq(code, 0, out)
    ok(out:find("PASS  The content-security-policy header is strict.", 1, true), out)
end)

test("dev site verify passes a content security policy that allows wasm-unsafe-eval", function()
    local site = good()
    site.csp = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; frame-ancestors 'none'"
    site.update = `,"last_update":\{"status":"ok","id":"0123456789ab"\}`
    local out, code = verify_command(site, "2026-12-21T10:00:00Z ok: 0123456789ab")
    eq(code, 0, out)
    ok(out:find("PASS  The content-security-policy header is strict.", 1, true), out)
end)

test("dev site verify fails a content security policy that allows unsafe-eval", function()
    local site = good()
    site.csp = "default-src 'self'; script-src 'self' 'unsafe-eval'; frame-ancestors 'none'"
    site.update = `,"last_update":\{"status":"ok","id":"0123456789ab"\}`
    local out, code = verify_command(site, "2026-12-21T10:00:00Z ok: 0123456789ab")
    eq(code, 1, out)
    ok(out:find("FAIL  The content-security-policy header is missing or loose.", 1, true), out)
end)

test("verify_site fails a content security policy with no frame-ancestors", function()
    local site = good()
    site.csp = "default-src 'self'; script-src 'self'"
    local out, code = verify("stable", site)
    eq(code, 1, out)
    ok(out:find("FAIL  The content-security-policy header is missing or loose.", 1, true), out)
end)

test("verify_site fails a missing content security policy", function()
    local site = good()
    site.csp = ""
    local out, code = verify("stable", site)
    eq(code, 1, out)
    ok(out:find("FAIL  The content-security-policy header is missing or loose.", 1, true), out)
end)

test("verify_site fails a strict-transport-security header with no max-age", function()
    local site = good()
    site.hsts = "includeSubDomains"
    local out, code = verify("stable", site)
    eq(code, 1, out)
    ok(out:find("FAIL  The strict-transport-security header is missing.", 1, true), out)
end)

test("verify_site fails a strict-transport-security max-age of zero", function()
    local site = good()
    site.hsts = "max-age=0"
    local out, code = verify("stable", site)
    eq(code, 1, out)
    ok(out:find("FAIL  The strict-transport-security header is missing.", 1, true), out)
end)

test("verify_site fails a site whose last update failed", function()
    local site = good()
    site.update = `,"last_update":\{"status":"failed","id":"v1.2.3"\}`
    local out, code = verify("stable", site)
    eq(code, 1, out)
    ok(out:find("FAIL  The last update at https://pomb.app failed for v1.2.3.", 1, true), out)
end)

test("verify_site fails a site whose last update failed before it named a release", function()
    local site = good()
    site.update = `,"last_update":\{"status":"failed","id":"unknown"\}`
    local out, code = verify("nightly", site)
    eq(code, 1, out)
    ok(
        out:find("FAIL  The last update at https://nightly.pomb.app failed for unknown.", 1, true),
        out
    )
end)

test("verify_site passes a site whose last update is ok", function()
    local site = good()
    site.update = `,"last_update":\{"status":"ok","id":"v1.2.3"\}`
    local out, code = verify("stable", site)
    eq(code, 0, out)
    ok(out:find("PASS  The last update at https://pomb.app is ok for v1.2.3.", 1, true), out)
    ok(not out:find("FAIL", 1, true), out)
end)

test("verify_site fails a site whose last update is null", function()
    local site = good()
    site.update = ',"last_update":null'
    local out, code = verify("stable", site)
    eq(code, 1, out)
    ok(out:find("FAIL  The https://pomb.app reports no last update result.", 1, true), out)
end)

test("verify_site fails a nightly site that leaves out the last update", function()
    local site = good()
    site.update = ""
    local out, code = verify("nightly", site)
    eq(code, 1, out)
    ok(out:find("FAIL  The https://nightly.pomb.app reports no last update result.", 1, true), out)
end)

test("verify_site skips a nightly whose main has moved without polling", function()
    local site = good()
    site.main = OTHER
    local out, code, root = verify("nightly", site)
    eq(code, 0, out)
    ok(out:find("Main moved past", 1, true), out)
    eq(fs.exists(`{root}/curl.log`), false)
end)
