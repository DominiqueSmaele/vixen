#!/bin/sh
# Prints the name of the certificate to sign Vixen with, if the keychain has it as a valid
# code signing identity, and nothing if it doesn't: see scripts/signing-certificate.sh.
name=${VIXEN_SIGNING_IDENTITY:-Vixen Self-Signed}
if security find-identity -v -p codesigning 2>/dev/null | grep -qF "\"$name\""; then
    echo "$name"
fi
