#!/bin/sh
# Makes a self-signed code signing certificate in your login keychain, once. Run it in Terminal
# on the Mac itself. It gives every build the same identity, so the keychain recognises an
# updated app. It is not an Apple certificate: Gatekeeper still warns other people.
set -eu

name="Shanty Local Code Signing"
keychain="$HOME/Library/Keychains/login.keychain-db"

if security find-identity -p codesigning "$keychain" | grep -qF "\"$name\""; then
	echo "$name is already in your keychain."
	exit 0
fi

# The private key is on disk only until it is in the keychain.
umask 077
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cat >"$work/openssl.cnf" <<END
[req]
distinguished_name = subject
x509_extensions = extensions
prompt = no
[subject]
CN = $name
[extensions]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
END

# The system's openssl writes files that `security` can read.
openssl=/usr/bin/openssl
"$openssl" req -x509 -newkey rsa:3072 -nodes -days 3650 -config "$work/openssl.cnf" \
	-keyout "$work/key.pem" -out "$work/certificate.pem" 2>/dev/null
# Protects only the temporary file that carries the key into the keychain.
passphrase=$("$openssl" rand -hex 24)
"$openssl" pkcs12 -export -inkey "$work/key.pem" -in "$work/certificate.pem" -name "$name" \
	-out "$work/identity.p12" -passout "pass:$passphrase"
security import "$work/identity.p12" -k "$keychain" -P "$passphrase" -T /usr/bin/codesign

echo "Made $name."
echo "The first time it signs, macOS may ask whether codesign can use the key: choose Always Allow."
