#!/bin/bash
# Check the actual image the updater will mount, without running the app.
set -euo pipefail
export PATH=/usr/bin:/bin:/usr/sbin:/sbin LC_ALL=C

fail() {
    printf 'Shanty release check failed. %s\n' "$*" >&2
    exit 1
}

version=$(awk -F'"' '/^version = / {print $2; exit}' Cargo.toml)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail 'Expected a release version in Cargo.toml.'
identifier=org.shanty.player
image=dist/shanty-macos-arm64.dmg
shopt -s nullglob dotglob
files=(dist/*)
[[ ${#files[@]} == 1 && -f $image && ! -L $image ]] || fail 'Expected one Developer ID image.'
[[ $DEVELOPER_ID_SHA256 =~ ^[a-f0-9]{64}$ ]] || fail 'Expected a lowercase SHA-256 digest.'
printf '%s  %s\n' "$DEVELOPER_ID_SHA256" "$image" | shasum -a 256 -c -
requirement='anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists'
requirement+=' and certificate leaf[field.1.2.840.113635.100.6.1.13] exists'
requirement+=' and certificate leaf[subject.OU] = "2C88QC6Q3G"'
codesign --verify --strict -R="$requirement and identifier \"$identifier.dmg\"" "$image"
xcrun stapler validate "$image"
spctl --assess --type open --context context:primary-signature --verbose=4 "$image"

mount=$(mktemp -d "$RUNNER_TEMP/shanty.XXXXXXXX")
hdiutil attach -readonly -nobrowse -mountpoint "$mount" "$image"
trap 'hdiutil detach "$mount"' EXIT
app="$mount/Shanty.app"
[[ -d $app && ! -L $app ]] || fail 'Expected Shanty.app.'
links=$(find "$app" -type l -print)
[[ -z $links ]] || fail 'Unexpected symlink inside Shanty.app.'
codesign --verify --strict --deep --all-architectures -R="$requirement and identifier \"$identifier\"" "$app"
check_field() {
    [[ $(/usr/libexec/PlistBuddy -c "Print :$1" "$app/Contents/Info.plist") == "$2" ]] || fail "Wrong $1."
}
check_field CFBundleIdentifier "$identifier"
check_field CFBundleExecutable Shanty
check_field CFBundleShortVersionString "$version"
check_field CFBundleVersion "$version"
[[ $(lipo -archs "$app/Contents/MacOS/Shanty") == arm64 ]] || fail 'Expected an arm64 executable.'

details=$(codesign --display --verbose=4 "$app" 2>&1)
grep -q '^Timestamp=.' <<< "$details" || fail 'Missing secure timestamp.'
grep -Eq '^CodeDirectory .*flags=.*runtime' <<< "$details" || fail 'Missing hardened runtime.'
spctl --assess --type execute --verbose=4 "$app"
