#!/bin/sh
# Checks that a built Vixen.app may use the microphone: that macOS finds the reasons to show
# (without them it ends the app when dictation starts), and that the app is signed with the
# entitlement the hardened runtime asks for (without it dictation only hears silence).
#
# Usage: sh scripts/check-microphone.sh path/to/Vixen.app
set -eu
app=$1
for key in NSMicrophoneUsageDescription NSSpeechRecognitionUsageDescription; do
    if ! plutil -extract "$key" raw "$app/Contents/Info.plist" > /dev/null 2>&1; then
        echo "$app has no $key, so dictation would crash it. Check src-tauri/Info.plist."
        exit 1
    fi
done
if ! codesign -d --entitlements - --xml "$app" 2> /dev/null | grep -q "com.apple.security.device.audio-input"; then
    echo "$app isn't entitled to the microphone, so dictation would hear nothing. Check src-tauri/Entitlements.plist."
    exit 1
fi
