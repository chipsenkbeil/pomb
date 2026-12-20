#!/usr/bin/env bash
# standalone: runs on GitHub Actions, where dev is absent
# Package the musl and arm64 macOS release binaries and publish them to GitHub Releases.
# Usage: __publish_release.sh <branch|tag> <ref-name> <sha>
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."

ref_type="${1:?ref type}"
ref_name="${2:?ref name}"
sha="${3:?sha}"

declare -A expected=(
    ["x86_64-unknown-linux-musl"]='statically linked|static-pie linked'
    ["aarch64-apple-darwin"]='Mach-O 64-bit arm64 executable'
)

mkdir -p dist
assets=()
for target in "${!expected[@]}"; do
    name="pomb-$target"
    cp "artifacts/bin-$target/pomb" "dist/$name"
    description="$(file "dist/$name")"
    echo "$description"
    grep -Eq "${expected[$target]}" <<<"$description" || {
        echo "The file dist/$name does not match ${expected[$target]}." >&2
        exit 1
    }
    (cd dist && sha256sum "$name" >"$name.sha256")
    assets+=("dist/$name" "dist/$name.sha256")
done

if [[ $ref_type == tag ]]; then
    if gh release view "$ref_name" >/dev/null 2>&1; then
        gh release upload "$ref_name" "${assets[@]}" --clobber
    else
        gh release create "$ref_name" "${assets[@]}" --title "$ref_name" --verify-tag --notes "commit: $sha"
    fi
    exit 0
fi

if [[ $(git ls-remote origin refs/heads/main | cut -f1) != "$sha" ]]; then
    echo "Main moved past $sha, so the nightly is not published."
    exit 0
fi

git tag -f nightly "$sha"
git push -f origin refs/tags/nightly
if gh release view nightly >/dev/null 2>&1; then
    gh release edit nightly --prerelease --target "$sha" --notes "commit: $sha"
    gh release upload nightly "${assets[@]}" --clobber
else
    gh release create nightly "${assets[@]}" --prerelease --title nightly --target "$sha" --notes "commit: $sha"
fi
