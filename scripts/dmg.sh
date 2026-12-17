#!/bin/sh
# The installer, signed with Vixen's own certificate when this Mac has it (see
# scripts/signing-certificate.sh), so macOS keeps the permissions it was given; ad hoc otherwise.
set -eu
cd "$(dirname "$0")/.."
identity=$(sh scripts/signing-identity.sh)
if [ -n "$identity" ]; then
    export APPLE_SIGNING_IDENTITY="$identity"
else
    echo "Signing ad hoc: there's no \"${VIXEN_SIGNING_IDENTITY:-Vixen Self-Signed}\" certificate (sh scripts/signing-certificate.sh makes it)."
fi
cd src-tauri && cargo tauri build --bundles dmg
