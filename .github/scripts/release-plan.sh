#!/usr/bin/env bash
# Says whether this commit changes the version in Cargo.toml, and when it
# does, checks everything a release of that version needs before anything is
# built. CI runs it on every pull request, so a release that cannot be
# published fails before the merge and not after it.
#
# A release is published by merging a change to `version`, and that merge
# happens once. So what is checked here has to be right in the pull request:
# a mistake found after the merge is fixed by releasing the next version.
#
# Usage: release-plan.sh NOTES_FILE
#   NOTES_FILE  where to write the release notes, which are the section of
#               CHANGELOG.md for the new version
# Environment:
#   CHECK_TAG=true   also fail when the tag for the new version exists
#   GITHUB_OUTPUT    receives `version` and `changed` (GitHub Actions sets it)
#
# The checkout must hold the commit before this one (fetch-depth: 2).

set -euo pipefail

notes=${1:?usage: release-plan.sh NOTES_FILE}

fail() {
    echo "::error::$1"
    exit 1
}

# The version in the [package] table of a Cargo.toml read from standard input.
# `tr` is for a checkout on Windows, where lines end with a carriage return.
package_version() {
    tr -d '\r' | sed -n '/^\[package\]/,/^\[/s/^version *= *"\(.*\)"$/\1/p'
}

version=$(package_version < Cargo.toml)
previous=$(git show HEAD^:Cargo.toml | package_version)

# Checked before the version is used anywhere: it becomes a tag and a file name.
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[0-9]+)?$ ]] ||
    fail "The version in Cargo.toml is '$version'. A release is numbered 1.2.3 or 1.2.3-rc.1."

changed=false
if [[ $version != "$previous" ]]; then
    changed=true
    echo "The version changes from $previous to $version."

    tr -d '\r' < Cargo.lock | grep -A1 '^name = "ampline"$' | grep -qxF "version = \"$version\"" ||
        fail "Cargo.lock does not have ampline at $version. Run 'cargo build' and commit Cargo.lock."

    # Everything under the heading "## 1.2.3" or "## 1.2.3 - 2027-01-31", up to the next
    # heading of that level.
    tr -d '\r' < CHANGELOG.md | awk -v v="$version" '
        /^## /                                        { on = 0 }
        $0 == "## " v || index($0, "## " v " ") == 1  { on = 1; next }
        on
    ' > "$notes"
    grep -q '[^[:space:]]' "$notes" ||
        fail "CHANGELOG.md has no section '## $version' with text in it. That section becomes the release notes."

    if [[ ${CHECK_TAG:-false} == true ]]; then
        # 0: the tag exists. 2: it does not. Anything else: the question was not answered,
        # and a release must not go ahead on a guess.
        found=0
        git ls-remote --exit-code --tags origin "refs/tags/v$version" > /dev/null || found=$?
        case $found in
            0) fail "The tag v$version exists already. A version is released once; use the next number." ;;
            2) ;;
            *) fail "Could not find out whether the tag v$version exists (git ls-remote ended with $found)." ;;
        esac
    fi
else
    echo "The version is $version, as before. Nothing to release."
    : > "$notes"
fi

if [[ -n ${GITHUB_OUTPUT:-} ]]; then
    {
        echo "version=$version"
        echo "changed=$changed"
    } >> "$GITHUB_OUTPUT"
fi
