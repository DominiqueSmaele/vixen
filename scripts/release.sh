#!/bin/sh
# Build what people download, and what Vixen downloads to update itself:
#
# - The DMG of a release build that sends error reports.
# - Vixen.app.tar.gz, the app signed with the updater key, and updates/latest.json, the
#   list that tells installed copies about it.
#
# The updater key is ~/.tauri/vixen-updater.key (made with `cargo tauri signer generate`),
# or the file TAURI_SIGNING_PRIVATE_KEY_PATH names, or the key itself in
# TAURI_SIGNING_PRIVATE_KEY. TAURI_SIGNING_PRIVATE_KEY_PASSWORD is its password, if it has
# one. The public half is plugins.updater.pubkey in src-tauri/tauri.conf.json.
#
# Release notes for the update notice come from VIXEN_RELEASE_NOTES, or the file
# VIXEN_RELEASE_NOTES_FILE names. You can also edit "notes" in updates/latest.json before
# committing it: the signature covers the app, not the list.
#
# Release builds send reports to the Sentry project in src-tauri/src/reports.rs, or to
# VIXEN_SENTRY_DSN when it's set. With SENTRY_AUTH_TOKEN set and sentry-cli installed (brew install getsentry/tools/sentry-cli),
# vixen.dSYM is uploaded too, so reports of panics show file names and line numbers. Its
# organization comes from the token or SENTRY_ORG, its project from SENTRY_PROJECT (default vixen).
#
# The app is signed with the "Vixen Self-Signed" certificate (or VIXEN_SIGNING_IDENTITY's) in
# the login keychain: see scripts/signing-certificate.sh.
#
# Usage: npm run release
set -eu

cd "$(dirname "$0")/.."
root=$(pwd)

version=$(sed -n 's/^  "version": "\(.*\)",$/\1/p' src-tauri/tauri.conf.json)
# Error reports name the release after Cargo.toml's version, and updates after this one.
crate_version=$(sed -n 's/^version = "\(.*\)"$/\1/p' src-tauri/Cargo.toml | head -n 1)
if [ "$crate_version" != "$version" ]; then
    echo "src-tauri/tauri.conf.json says $version but src-tauri/Cargo.toml says $crate_version. Give both the new version."
    exit 1
fi

if [ -z "${TAURI_SIGNING_PRIVATE_KEY:-}" ]; then
    key_file=${TAURI_SIGNING_PRIVATE_KEY_PATH:-$HOME/.tauri/vixen-updater.key}
    if [ ! -f "$key_file" ]; then
        echo "There's no updater key at $key_file, so installed copies of Vixen couldn't trust this release."
        echo "Put the key there (restore it from your backup), or set TAURI_SIGNING_PRIVATE_KEY_PATH to where it is."
        echo "Only make a new one (cargo tauri signer generate -w $key_file) if the old one is lost: then put its"
        echo "public key in src-tauri/tauri.conf.json, and know that copies with the old key can't update to this release."
        exit 1
    fi
    # `tauri build` takes the key's path in place of the key itself.
    TAURI_SIGNING_PRIVATE_KEY=$key_file
fi
export TAURI_SIGNING_PRIVATE_KEY
export TAURI_SIGNING_PRIVATE_KEY_PASSWORD="${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}"

# Signed with the same certificate each time, macOS keeps the permissions people gave Vixen
# across updates; signed ad hoc, it asks for each again. scripts/signing-certificate.sh makes it.
identity=$(sh scripts/signing-identity.sh)
if [ -z "$identity" ]; then
    echo "There's no \"${VIXEN_SIGNING_IDENTITY:-Vixen Self-Signed}\" certificate to sign Vixen with, so every update would ask people for their permissions again."
    echo "Make it once with: sh scripts/signing-certificate.sh (restore it from your backup instead if you made it before)."
    exit 1
fi
export APPLE_SIGNING_IDENTITY="$identity"

echo "Building Vixen ${version}…"
# tauri.release.conf.json adds the signed updater archive. Only releases make it, so
# `npm run dmg` and `npm run test:app` keep working without the key.
(cd src-tauri && cargo tauri build --bundles app,dmg --config tauri.release.conf.json)

binary="$root/src-tauri/target/release/vixen"
dsn=${VIXEN_SENTRY_DSN:-$(sed -n 's/^const SENTRY_DSN: &str = "\(.*\)";$/\1/p' src-tauri/src/reports.rs)}
if [ -z "$dsn" ] || ! grep -q "$dsn" "$binary"; then
    echo "The DSN isn't in the app, so it would send no reports. Run cargo clean in src-tauri and try again."
    exit 1
fi

sh scripts/check-microphone.sh "$root/src-tauri/target/release/bundle/macos/Vixen.app"

archive="$root/src-tauri/target/release/bundle/macos/Vixen.app.tar.gz"
if [ ! -f "$archive" ] || [ ! -f "$archive.sig" ]; then
    echo "The build made no signed update at $archive. Check the updater key and try again."
    exit 1
fi
mkdir -p updates
node --experimental-strip-types --no-warnings scripts/update-manifest.ts "$version" "$archive.sig" updates/latest.json

dsym="$root/src-tauri/target/release/vixen.dSYM"
if [ -n "${SENTRY_AUTH_TOKEN:-}" ] && command -v sentry-cli > /dev/null; then
    sentry-cli debug-files upload --project "${SENTRY_PROJECT:-vixen}" "$dsym"
else
    echo "Didn't upload vixen.dSYM: set SENTRY_AUTH_TOKEN and install sentry-cli to see line numbers in panic reports."
fi

dmg=$(ls "$root"/src-tauri/target/release/bundle/dmg/Vixen_"$version"_*.dmg)
cat << EOF

Vixen $version is ready. To release it:

1. Make the GitHub release v$version (a pre-release is fine) and upload both files:
     $dmg
     $archive
2. Only once they're up, commit and push updates/latest.json to main. Installed copies
   look at it every few hours and download Vixen.app.tar.gz from the release right away.
EOF
