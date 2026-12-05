#!/bin/sh
# Signs release files for the updater with minisign, which asks for your password, then checks
# each signature against the key the app is built with.
#
#     sh scripts/sign-release.sh target/release/shanty-macos-arm64.dmg ...
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
key=${SHANTY_SECRET_KEY_FILE:-$HOME/.minisign/shanty.key}
public=$(grep -v -e '^#' -e '^untrusted comment:' -e '^[[:space:]]*$' "$root/update/minisign.pub" | tr -d '\r' || true)

[ "$#" -gt 0 ] || { echo "Name the files to sign." >&2; exit 2; }
[ -n "$public" ] || { echo "update/minisign.pub has no key in it yet. See docs/releasing.md." >&2; exit 1; }
[ -f "$key" ] || { echo "No secret key at $key. See docs/releasing.md." >&2; exit 1; }

minisign -S -s "$key" -m "$@"
for file in "$@"; do
	# Fails if the key used isn't the partner of the one in the app.
	minisign -V -P "$public" -m "$file"
done
