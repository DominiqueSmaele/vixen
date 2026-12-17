#!/bin/sh
# Runs `npm run test:claude` once for each new version of Claude Code. Vixen reads what Claude
# Code prints, which can change between releases; this shows such a change here first, rather
# than in the app.
#
#   npm run watch:claude                 test now, if Claude Code changed since the last test
#   npm run watch:claude -- --again      test now, even if this version was tested already
#   npm run watch:claude -- install      check every hour from now on, with a LaunchAgent
#   npm run watch:claude -- remove       stop checking
#
# The tests run in this checkout, on whatever is checked out, and cost a few cents. The last
# version tested and how it went are kept in ~/Library/Caches/Vixen/claude-watch, each run's
# output in ~/Library/Logs/Vixen/claude-<version>.log. A notification says how it went.
set -eu

repo=$(cd "$(dirname "$0")/.." && pwd)
state="$HOME/Library/Caches/Vixen/claude-watch"
logs="$HOME/Library/Logs/Vixen"
label=be.vulpo.vixen.claude-watch
plist="$HOME/Library/LaunchAgents/$label.plist"

notify() {
    osascript -e "display notification \"$2\" with title \"$1\"" >/dev/null 2>&1 || true
}

install_agent() {
    mkdir -p "$HOME/Library/LaunchAgents" "$logs"
    # A login shell, so npm, cargo and claude are on the PATH as in a terminal.
    cat >"$plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>$label</string>
    <key>ProgramArguments</key>
    <array>
        <string>${SHELL:-/bin/zsh}</string>
        <string>-lc</string>
        <string>exec sh '$repo/scripts/claude-watch.sh'</string>
    </array>
    <key>StartInterval</key><integer>3600</integer>
    <key>RunAtLoad</key><true/>
    <key>ProcessType</key><string>Background</string>
    <key>StandardOutPath</key><string>$logs/claude-watch.log</string>
    <key>StandardErrorPath</key><string>$logs/claude-watch.log</string>
</dict>
</plist>
EOF
    launchctl bootout "gui/$(id -u)/$label" 2>/dev/null || true
    launchctl bootstrap "gui/$(id -u)" "$plist"
    echo "Checking for a new Claude Code every hour. Stop with: npm run watch:claude -- remove"
}

remove_agent() {
    launchctl bootout "gui/$(id -u)/$label" 2>/dev/null || true
    rm -f "$plist"
    echo "No longer checking for a new Claude Code."
}

check() {
    claude=$(command -v claude || echo "$HOME/.local/bin/claude")
    if [ ! -x "$claude" ]; then
        echo "Claude Code isn't installed, so there's nothing to test."
        exit 1
    fi
    version=$("$claude" --version 2>/dev/null | awk '{ print $1 }')
    if [ -z "$version" ]; then
        echo "Claude Code didn't say its version."
        exit 1
    fi
    mkdir -p "$state" "$logs"
    if [ "$version" = "$(cat "$state/version" 2>/dev/null || true)" ] && [ "${1:-}" != "--again" ]; then
        echo "Claude Code $version was tested already: the tests $(cat "$state/result" 2>/dev/null || echo ran)."
        return
    fi

    # One run at a time: the next hourly check may come while this one still runs.
    if [ -f "$state/running" ] && kill -0 "$(cat "$state/running")" 2>/dev/null; then
        echo "The tests are already running."
        return
    fi
    echo $$ >"$state/running"
    trap 'rm -f "$state/running"' EXIT

    log="$logs/claude-$version.log"
    echo "Testing Claude Code $version: running npm run test:claude, with its output in $log"
    if (cd "$repo" && npm run test:claude) >"$log" 2>&1; then
        result=passed
        notify "Claude Code $version" "Vixen's real Claude Code tests pass on it."
    else
        result=failed
        notify "Claude Code $version" "Vixen's real Claude Code tests failed on it. See $log"
    fi
    # A failure isn't tried again every hour: run npm run test:claude once it's fixed.
    echo "$version" >"$state/version"
    echo "$result" >"$state/result"
    grep -E '^ +Summary' "$log" | tail -n 1 | sed 's/^ *//' || true
    echo "The tests $result."
}

case "${1:-}" in
    install) install_agent ;;
    remove) remove_agent ;;
    "" | --again) check "${1:-}" ;;
    *)
        echo "Use: npm run watch:claude [-- --again | install | remove]"
        exit 1
        ;;
esac
