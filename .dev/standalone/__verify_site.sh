#!/usr/bin/env bash
# standalone: runs on GitHub Actions, where dev is absent
# Check that a public site took a build: its sha, its last update result, /login and /setup, and its security headers.
# Usage: __verify_site.sh <stable|nightly> <sha>
# Environment: VERIFY_SITE_LIMIT_SECS (default 1200) and VERIFY_SITE_STEP_SECS (default 15) set the poll.
set -euo pipefail

channel="${1:?channel}"
sha="${2:?sha}"
limit_secs="${VERIFY_SITE_LIMIT_SECS:-1200}"
step_secs="${VERIFY_SITE_STEP_SECS:-15}"

case $channel in
    stable) url=https://pomb.app ;;
    nightly) url=https://nightly.pomb.app ;;
    *)
        echo "The channel must be stable or nightly." >&2
        exit 2
        ;;
esac
for value in "$limit_secs" "$step_secs"; do
    [[ $value =~ ^[0-9]+$ ]] || {
        echo "The poll limit and step must be whole seconds." >&2
        exit 2
    }
done

failures=0

pass() {
    echo "PASS  $1"
}

fail() {
    echo "FAIL  $1"
    failures=$((failures + 1))
}

short() {
    echo "${1:0:12}"
}

public_sha() {
    local body re='"build_sha"[[:space:]]*:[[:space:]]*"([^"]*)"'
    body=$(curl -fsS --max-time 10 "$url/api/v1/version" 2>/dev/null) || body=""
    if [[ $body =~ $re ]]; then
        echo "${BASH_REMATCH[1]}"
    fi
}

last_update() {
    local body re='"last_update"[[:space:]]*:[[:space:]]*\{[[:space:]]*"status"[[:space:]]*:[[:space:]]*"([a-z]*)"[[:space:]]*,[[:space:]]*"id"[[:space:]]*:[[:space:]]*"([^"]*)"'
    body=$(curl -fsS --max-time 10 "$url/api/v1/version" 2>/dev/null) || body=""
    if [[ $body =~ $re ]]; then
        echo "${BASH_REMATCH[1]} ${BASH_REMATCH[2]}"
    fi
}

same_commit() {
    [[ -n $2 && ($1 == "$2"* || $2 == "$1"*) ]]
}

probe() {
    curl -sS --max-time 15 -o /dev/null -D - -w 'status=%{http_code}\n' "$url$1" 2>/dev/null | tr -d '\r' || true
}

first_field() {
    local line
    while IFS= read -r line; do
        if [[ $line == "$2"* ]]; then
            echo "${line#"$2"}"
            return
        fi
    done <<<"$1"
}

header() {
    local line
    while IFS= read -r line; do
        if [[ ${line,,} == "$2: "* ]]; then
            echo "${line:$((${#2} + 2))}"
            return
        fi
    done <<<"$1"
}

if [[ $channel == nightly ]]; then
    main_sha=$(git ls-remote origin refs/heads/main | cut -f1)
    if [[ $main_sha != "$sha" ]]; then
        echo "Main moved past $sha, so the nightly is not checked."
        exit 0
    fi
fi

# Wait for the box to run the expected commit
deadline=$((SECONDS + limit_secs))
while true; do
    got=$(public_sha)
    if same_commit "$sha" "$got"; then
        break
    fi
    if ((SECONDS >= deadline)); then
        echo "Gave up waiting after $limit_secs seconds."
        break
    fi
    echo "The $channel channel runs $(short "$got"), waiting for $(short "$sha")."
    sleep "$step_secs"
done

# Check the build sha
got=$(public_sha)
if same_commit "$sha" "$got"; then
    pass "The build_sha at $url is $(short "$got")."
else
    shown=${got:-unreachable}
    fail "The build_sha at $url is $shown, and the wanted one is $(short "$sha")."
fi

# Check the last update result
update=$(last_update)
case ${update%% *} in
    failed) fail "The last update at $url failed for ${update#* }." ;;
    ok) pass "The last update at $url is ok for ${update#* }." ;;
    *) fail "The $url reports no last update result." ;;
esac

# Check the login and setup pages
login=$(probe /login)
setup=$(probe /setup)
login_status=$(first_field "$login" status=)
setup_status=$(first_field "$setup" status=)
if [[ $login_status == 200 && $setup_status == 303 && $(header "$setup" location) == / ]]; then
    pass "The /login page answers 200 and /setup redirects to /, as an instance with a passkey does."
elif [[ $login_status == 303 && $(header "$login" location) == /setup && $setup_status == 200 ]]; then
    pass "The /login page redirects to /setup and /setup answers 200, as a fresh instance does."
else
    fail "The /login page answered ${login_status:-nothing} and /setup answered ${setup_status:-nothing}."
fi

# Check the security headers
csp=$(header "$login" content-security-policy)
if [[ $csp == *"default-src 'self'"* && $csp == *"script-src 'self'"* && $csp == *"frame-ancestors 'none'"* && $csp != *"'unsafe-eval'"* ]]; then
    pass "The content-security-policy header is strict."
else
    fail "The content-security-policy header is missing or loose."
fi
hsts=$(header "$login" strict-transport-security)
if [[ $hsts =~ max-age=[1-9][0-9]* ]]; then
    pass "The strict-transport-security header is set ($hsts)."
else
    fail "The strict-transport-security header is missing."
fi

if ((failures > 0)); then
    exit 1
fi
