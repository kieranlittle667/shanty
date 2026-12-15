#!/bin/bash
# Sign a copy of the app built by cargo xtask release. Use a fresh output path.
# Set APPLE_TEAM_ID and MACOS_SIGN_IDENTITY (exact name or SHA-1 fingerprint).
# bash scripts/sign-macos-release.sh target/release/Shanty.app dist/shanty-macos-arm64.dmg
# Both signatures request secure timestamps from Apple. Notarise and staple the
# finished image separately before signing it with Minisign.
set -euo pipefail
export PATH=/usr/bin:/bin:/usr/sbin:/sbin LC_ALL=C
umask 077

fail() {
	printf 'Shanty signing failed. %s\n' "$*" >&2
	exit 1
}

[[ $# == 2 ]] || fail 'Specify Shanty.app and a new .dmg file.'
team=${APPLE_TEAM_ID:-}
identity=${MACOS_SIGN_IDENTITY:-}
[[ $team =~ ^[A-Z0-9]{10}$ ]] || fail 'Set APPLE_TEAM_ID to the ten-character Apple Team ID.'
[[ $identity == "Developer ID Application: "?*" ($team)" || $identity =~ ^[A-F0-9]{40}$ ]] ||
	fail 'Set MACOS_SIGN_IDENTITY to a Developer ID Application name for this team or its uppercase SHA-1 fingerprint.'
[[ $(/usr/bin/uname -s) == Darwin ]] || fail 'Run this script on a Mac.'

source_app=${1%/}
[[ ${source_app##*/} == Shanty.app && -d $source_app && ! -L $source_app ]] || fail 'Expected a Shanty.app directory.'
source_app=$(cd -P -- "$source_app" && pwd -P)
[[ ${2##*/} == ?*.dmg && ! -e $2 && ! -L $2 ]] || fail 'Specify a new .dmg path. Existing files are never replaced.'
output=$2
[[ $output == */* ]] || output=./$output
dir=$(cd -P -- "${output%/*}/" && pwd -P)
output="$dir/${output##*/}"
[[ $dir != "$source_app" && $dir != "$source_app/"* ]] || fail 'Choose an output directory outside the app.'

# Resolve the full name once. The Mac and runner can have different certificates
# with the same name, so require a fingerprint when there's more than one match.
available=$(/usr/bin/security find-identity -v -p codesigning)
fingerprint=
while read -r _ hash name; do
	[[ $hash =~ ^[A-F0-9]{40}$ ]] || continue
	name=${name#\"}
	name=${name%\"}
	[[ $name == "Developer ID Application: "?*" ($team)" ]] || continue
	[[ $identity == "$hash" || $identity == "$name" ]] || continue
	[[ -z $fingerprint || $fingerprint == "$hash" ]] || fail 'Multiple matching identities. Use a fingerprint.'
	fingerprint=$hash
done <<< "$available"
[[ -n $fingerprint ]] || fail 'No matching valid Developer ID Application identity in the keychain.'

work=$(/usr/bin/mktemp -d "$dir/.sign-shanty.XXXXXXXX")
trap '/bin/rm -rf "$work"' EXIT
# The temporary directory is private. Installed apps need to be readable by other accounts.
umask 022
app="$work/volume/Shanty.app"
image="$work/shanty-macos-arm64.dmg"

# Shanty has one executable and no nested code. Refuse unexpected bundle contents
# until the signing order is updated to account for them.
contents="$source_app/Contents"
/usr/bin/find "$source_app" -mindepth 1 -print0 >"$work/files"
while IFS= read -r -d '' item; do
	[[ ! -L $item ]] || fail 'Unexpected symbolic link in Shanty.app.'
	case "${item#"$source_app"/}" in
		Contents|Contents/MacOS|Contents/Resources|Contents/_CodeSignature)
			[[ -d $item ]] || fail 'Expected an app directory.' ;;
		Contents/Info.plist|Contents/MacOS/Shanty|Contents/_CodeSignature/CodeResources|\
		Contents/Resources/guide.html|Contents/Resources/credits.html|\
		Contents/Resources/LICENSE.txt|Contents/Resources/THIRD-PARTY-LICENSES.txt)
			[[ -f $item ]] || fail 'Expected a regular file.' ;;
		*) fail 'Unexpected file or nested code in Shanty.app.' ;;
	esac
done <"$work/files"

# Copy only release files. Leave the input app and its old signature untouched.
/bin/mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
/bin/cp -X "$contents/Info.plist" "$app/Contents/"
/bin/cp -X "$contents/MacOS/Shanty" "$app/Contents/MacOS/"
for document in guide.html credits.html LICENSE.txt THIRD-PARTY-LICENSES.txt; do
	/bin/cp -X "$contents/Resources/$document" "$app/Contents/Resources/"
	kind=$(/usr/bin/file -b "$app/Contents/Resources/$document")
	[[ $kind != *Mach-O* ]] || fail 'Unexpected executable in Resources.'
done
plist="$app/Contents/Info.plist"
[[ $(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$plist") == org.shanty.player ]] ||
	fail 'Expected the org.shanty.player bundle identifier.'
[[ $(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$plist") == Shanty ]] ||
	fail 'Expected Shanty as the main executable.'
kind=$(/usr/bin/file -b "$app/Contents/MacOS/Shanty")
[[ $kind == *Mach-O*executable*arm64* ]] || fail 'Expected a Mach-O executable for Apple silicon.'
/bin/chmod 755 "$app/Contents/MacOS/Shanty"
/bin/chmod 644 "$plist" "$app/Contents/Resources/"*

# Verify the Apple chain, Developer ID intermediate, application certificate and
# team independently of the name reported by the keychain.
requirement='anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists'
requirement+=' and certificate leaf[field.1.2.840.113635.100.6.1.13] exists'
requirement+=" and certificate leaf[subject.OU] = \"$team\""
verify_signature() {
	local details
	/usr/bin/codesign --verify --deep --strict --verbose=2 --all-architectures \
		-R="$requirement and identifier \"$2\"" "$1"
	details=$(/usr/bin/codesign --display --verbose=4 "$1" 2>&1)
	/usr/bin/grep -q '^Timestamp=.' <<< "$details" || fail 'Missing secure timestamp.'
	if [[ $1 == "$app" ]]; then
		/usr/bin/grep -Eq '^CodeDirectory .*flags=.*runtime' <<< "$details" || fail 'Missing hardened runtime.'
	fi
}

/usr/bin/codesign --force --timestamp --options runtime --sign "$fingerprint" "$app"
verify_signature "$app" org.shanty.player
/bin/ln -s /Applications "$work/volume/Applications"
/usr/bin/hdiutil create -format UDZO -volname Shanty -srcfolder "$work/volume" "$image"
/usr/bin/codesign --timestamp --identifier org.shanty.player.dmg --sign "$fingerprint" "$image"
verify_signature "$image" org.shanty.player.dmg
/bin/mv -n "$image" "$output"
[[ ! -e $image && -f $output ]] || fail 'Could not save the new disk image.'
printf 'Signed and verified %s. Notarisation is still required.\n' "$output"
/usr/bin/shasum -a 256 "$output"
