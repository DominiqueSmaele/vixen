#!/bin/sh
# Makes the certificate Vixen.app is signed with, once per Mac: a self-signed code signing
# certificate in the login keychain, named "Vixen Self-Signed".
#
# Why: an app signed ad hoc is a new app to macOS after every update, so it asks again for
# every permission the user gave it (files, screen recording, automation). Signed with the
# same certificate each time, macOS recognises it across updates. It isn't an Apple
# Developer ID: Gatekeeper still treats Vixen as unnotarized, as before.
#
# npm run release and npm run dmg sign with it when it is there. Back it up with the
# updater key (Keychain Access, File > Export Items): another Mac, or a new certificate,
# signs Vixen as a different app again.
#
# Usage: sh scripts/signing-certificate.sh [keychain]   (default: the login keychain)
set -eu

name=${VIXEN_SIGNING_IDENTITY:-Vixen Self-Signed}
keychain=${1:-$HOME/Library/Keychains/login.keychain-db}

if security find-certificate -c "$name" "$keychain" >/dev/null 2>&1; then
    echo "The certificate \"$name\" is already in $keychain. Nothing to do."
    exit 0
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cat > "$work/certificate.conf" <<EOF
[req]
distinguished_name = name
x509_extensions = signing
prompt = no
[name]
CN = $name
[signing]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
EOF
# macOS's own openssl: the keychain reads its PKCS#12 files, not newer OpenSSL's.
# Ten years: an expired certificate signs nothing, and a new one is a new app to macOS.
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -config "$work/certificate.conf" -keyout "$work/key.pem" -out "$work/certificate.pem" 2>/dev/null
# A password only for the hand-over to the keychain; the file is gone after.
/usr/bin/openssl pkcs12 -export -inkey "$work/key.pem" -in "$work/certificate.pem" -name "$name" -out "$work/identity.p12" -passout pass:vixen
security import "$work/identity.p12" -k "$keychain" -P vixen -T /usr/bin/codesign >/dev/null
# Trusted for code signing only, so codesign takes it. macOS asks for your password here.
security add-trusted-cert -r trustRoot -p codeSign -k "$keychain" "$work/certificate.pem"
echo "Made \"$name\" in $keychain. npm run release and npm run dmg now sign Vixen with it."
