#!/bin/sh
# Run by .github/workflows/auto-release.yml on each push to main. When a
# commit since the last release is a feature or a fix (anything but chore,
# ci, docs, style, test, refactor or build), bump the patch version in
# Cargo.toml, Cargo.lock, app.toml and manifest.json, give it a section in
# CHANGELOG.md (what is under [Unreleased], or else the commits' subjects),
# commit "Release X", tag vX and print X. Print nothing when there is
# nothing to release, or when the version is not tagged yet: someone is
# releasing that one by hand.
set -eu
cd "$(dirname "$0")/.."
ver=$(tools/version.sh)
if ! git rev-parse -q --verify "refs/tags/v$ver" >/dev/null; then
    echo "v$ver is not tagged yet: left to a release by hand" >&2
    exit 0
fi
changes=$(git log --no-merges --reverse --format=%s "v$ver..HEAD" |
    grep -Ev '^(chore|ci|docs|style|test|refactor|build)(\([^)]*\))?!?:|^Release ' || true)
if [ -z "$changes" ]; then
    echo "No feature or fix since v$ver" >&2
    exit 0
fi
next=$(echo "$ver" | awk -F. '{ printf "%d.%d.%d", $1, $2, $3 + 1 }')
sed -i "0,/^version = \"$ver\"/s//version = \"$next\"/" Cargo.toml app.toml
sed -i "s/^\(  \"version\": \"\)$ver\"/\1$next\"/" manifest.json
sed -i "/^name = \"tvos-encore\"$/{n;s/^version = \"$ver\"/version = \"$next\"/}" Cargo.lock
test "$(tools/version.sh)" = "$next"
grep -A1 '^name = "tvos-encore"$' Cargo.lock | grep -qx "version = \"$next\""
# Unreleased notes become the release's; without any, the commits say it.
notes=$(awk '/^## \[Unreleased\]/ { on = 1; next } /^## \[/ { exit } on' CHANGELOG.md | grep -v '^[[:space:]]*$' || true)
echo "$changes" | sed -E 's/^[a-z]+(\([^)]*\))?!?: *//; s/^(.)/\u\1/; s/([^.!?])$/\1./; s/^/- /' > notes.tmp
python3 - "$next" "$(date -u +%F)" "$notes" <<'PYTHON'
import sys
version, date, unreleased = sys.argv[1:]
text = open("CHANGELOG.md").read()
head = "## [Unreleased]\n"
assert head in text, "CHANGELOG.md has no [Unreleased] section"
section = f"{head}\n## [{version}] - {date}\n"
if not unreleased:
    section += "\n" + open("notes.tmp").read()
text = text.replace(head, section, 1)
open("CHANGELOG.md", "w").write(text)
PYTHON
rm notes.tmp
git commit -q -m "Release $next" Cargo.toml Cargo.lock app.toml manifest.json CHANGELOG.md
git -c tag.gpgSign=false tag -a -m "Encore $next" "v$next"
echo "$next"
