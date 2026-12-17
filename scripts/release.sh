#!/bin/sh
# Build the installer people download: the DMG of a release build that sends error reports.
#
# VIXEN_SENTRY_DSN must be set: it is built into the app, and without it the app sends no
# reports. With SENTRY_AUTH_TOKEN set and sentry-cli installed (brew install getsentry/tools/sentry-cli),
# vixen.dSYM is uploaded too, so reports of panics show file names and line numbers. Its
# organization comes from the token or SENTRY_ORG, its project from SENTRY_PROJECT (default vixen).
#
# Usage: VIXEN_SENTRY_DSN=https://…@….ingest.sentry.io/… npm run release
set -eu

cd "$(dirname "$0")/.."
root=$(pwd)

if [ -z "${VIXEN_SENTRY_DSN:-}" ]; then
    echo "Set VIXEN_SENTRY_DSN to the DSN of the vixen project in Sentry, so the app can send error reports."
    exit 1
fi

version=$(sed -n 's/^  "version": "\(.*\)",$/\1/p' src-tauri/tauri.conf.json)
echo "Building Vixen ${version}…"
npm run dmg

binary="$root/src-tauri/target/release/vixen"
if ! grep -q "$VIXEN_SENTRY_DSN" "$binary"; then
    echo "The DSN isn't in the app, so it would send no reports. Run cargo clean in src-tauri and try again."
    exit 1
fi

dsym="$root/src-tauri/target/release/vixen.dSYM"
if [ -n "${SENTRY_AUTH_TOKEN:-}" ] && command -v sentry-cli > /dev/null; then
    sentry-cli debug-files upload --project "${SENTRY_PROJECT:-vixen}" "$dsym"
else
    echo "Didn't upload vixen.dSYM: set SENTRY_AUTH_TOKEN and install sentry-cli to see line numbers in panic reports."
fi

dmg=$(ls "$root"/src-tauri/target/release/bundle/dmg/Vixen_"$version"_*.dmg)
echo "The installer is ready: $dmg"
