#!/bin/bash
# Check the full set before signing, after signing and before making a draft.
set -euo pipefail
export LC_ALL=C
shopt -s nullglob dotglob
packages=(shanty-windows-x64.zip shanty_setup-x64.exe shanty-linux-x64.tar.gz
          shanty-macos-arm64.dmg)
expected=("${packages[@]}")
case "$1" in
    packages) ;;
    signed)
        public=$(grep -v -e '^#' -e '^untrusted comment:' -e '^[[:space:]]*$' update/minisign.pub | tr -d '\r')
        expected+=("${packages[@]/%/.minisig}")
        ;;
    *) exit 2 ;;
esac
cd dist
actual=(*)
[[ ${#expected[@]} == ${#actual[@]} ]] || { echo 'Unexpected release file count.' >&2; exit 1; }
for file in "${expected[@]}"; do
    [[ -f $file && -s $file && ! -L $file ]] || { echo "Missing or invalid $file." >&2; exit 1; }
done
[[ $DEVELOPER_ID_SHA256 =~ ^[a-f0-9]{64}$ ]] || { echo 'Expected a lowercase SHA-256 digest.' >&2; exit 1; }
printf '%s  shanty-macos-arm64.dmg\n' "$DEVELOPER_ID_SHA256" | sha256sum -c -
if [[ $1 == signed ]]; then
    for file in "${packages[@]}"; do
        minisign -V -P "$public" -m "$file"
    done
fi
