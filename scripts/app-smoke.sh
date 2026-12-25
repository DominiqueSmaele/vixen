#!/bin/sh
# Build Vixen.app and open it the way Finder does: through Launch Services, with macOS's
# bare environment rather than your shell's. Then check that it comes up, finds Claude Code
# through your login shell, shows its window's page and loads what's saved, twice:
#
# 1. As on a new Mac, with an empty data folder.
# 2. With a copy of your own data folder: settings, projects, tasks and caught mail.
#
# The copy is made in a temporary folder and deleted at the end. In it, services don't
# start on their own and mail is caught on a spare port, so the Vixen you use keeps running
# undisturbed; tasks waiting in the queue are left out, because they would start working
# in your real worktrees.
#
# Usage: npm run test:app [-- --no-build]
set -eu

cd "$(dirname "$0")/.."
root=$(pwd)
app="$root/src-tauri/target/debug/bundle/macos/Vixen.app"
binary="$app/Contents/MacOS/vixen"
# A debug build keeps its data beside the installed app's, in a folder of its own.
yours="$HOME/Library/Application Support/be.vulpo.vixen.dev"

if [ "${1:-}" != "--no-build" ]; then
    echo "Building Vixen.app (debug)…"
    build_log=$(mktemp "${TMPDIR:-/tmp}/vixen-app-build.XXXXXX")
    if ! (cd src-tauri && cargo tauri build --debug --bundles app) > "$build_log" 2>&1; then
        cat "$build_log"
        rm -f "$build_log"
        echo "The build failed."
        exit 1
    fi
    rm -f "$build_log"
fi
[ -x "$binary" ] || { echo "There's no app at $app. Run this without --no-build."; exit 1; }
sh scripts/check-microphone.sh "$app"

work=$(mktemp -d "${TMPDIR:-/tmp}/vixen-app-check.XXXXXX")
pid=""
finish() {
    if [ -n "$pid" ]; then kill "$pid" 2> /dev/null || true; fi
    rm -rf "$work"
}
trap finish EXIT INT TERM

free_port() {
    python3 -I -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'
}

# What launchd gives an app opened from Finder or the Dock. `open` passes on the
# environment it's run in, so it runs in this one: otherwise the app would get this
# terminal's PATH and never need to read your login shell.
bare() {
    env -i HOME="$HOME" USER="${USER:-}" LOGNAME="${LOGNAME:-}" SHELL="${SHELL:-/bin/zsh}" TMPDIR="${TMPDIR:-/tmp}" PATH=/usr/bin:/bin:/usr/sbin:/sbin "$@"
}

# The PATH your login shell sets up from there, which agents should get too.
login_path=$(bare "${SHELL:-/bin/zsh}" -l -i -c 'printf "%s" "$PATH"' 2> /dev/null < /dev/null | tail -n 1)

# Make a data folder in $work/$1: empty, or with a copy of yours. Prints what Vixen should load.
prepare() {
    data="$work/$1"
    mkdir -p "$data"
    if [ "$1" = "copy" ]; then
        for item in config.json projects.json usage.json agents mails; do
            if [ -e "$yours/$item" ]; then cp -R "$yours/$item" "$data/"; fi
        done
    fi
    python3 -I - "$data" "$(free_port)" << 'EOF'
import json, os, sys
data, smtp = sys.argv[1], int(sys.argv[2])
config_path = os.path.join(data, "config.json")
config = json.load(open(config_path)) if os.path.exists(config_path) else {}
config["smtp_port"] = smtp
for service in config.get("services", {}).values():
    service["autostart"] = False
json.dump(config, open(config_path, "w"))

tasks = 0
agents = os.path.join(data, "agents")
for name in sorted(os.listdir(agents)) if os.path.isdir(agents) else []:
    path = os.path.join(agents, name)
    if not name.endswith(".json"):
        continue
    saved = json.load(open(path))
    if saved.get("agent", saved).get("status") == "queued":
        os.remove(path)
        for extra in os.listdir(agents):
            if extra.startswith(name[:-5] + "."):
                os.remove(os.path.join(agents, extra))
    else:
        tasks += 1
projects_path = os.path.join(data, "projects.json")
projects = len(json.load(open(projects_path))) if os.path.exists(projects_path) else 0
mails = os.path.join(data, "mails")
mail = len([name for name in os.listdir(mails) if name.endswith(".json")]) if os.path.isdir(mails) else 0
print(json.dumps({"projects": projects, "tasks": tasks, "mail": mail}))
EOF
}

# Open the app on the data folder $1, wait for it to be ready and compare with $2.
check() {
    data="$work/$1"
    port=$(free_port)
    log="$work/$1.log"
    # -n: a new instance next to the one you use. -g: in the background, without taking focus.
    bare open -n -g -a "$app" --env "VIXEN_DATA_DIR=$data" --env "VIXEN_HUB_PORT=$port" --stdout "$log" --stderr "$log"
    pid=""
    status=""
    for _ in $(seq 1 120); do
        [ -n "$pid" ] || pid=$(pgrep -n -f "^$binary" || true)
        status=$(curl -s --max-time 2 "http://127.0.0.1:$port/" || true)
        if [ -n "$status" ] && echo "$status" | python3 -I -c 'import json, sys; s = json.load(sys.stdin); sys.exit(0 if s["claude_code"] and s["ui"] else 1)'; then
            break
        fi
        sleep 0.5
    done
    python3 -I - "$1" "$2" "$status" "$log" "$login_path" << 'EOF'
import json, os, sys
name, expected, status, log, login_path = sys.argv[1], json.loads(sys.argv[2]), sys.argv[3], sys.argv[4], sys.argv[5]
problems = []
if not status:
    problems.append("The hub never answered.")
else:
    status = json.loads(status)
    if not status["claude_code"]:
        problems.append("Claude Code wasn't found through the login shell.")
    elif not os.access(status["claude_code"], os.X_OK):
        problems.append(f"Claude Code was found at {status['claude_code']}, which can't be run.")
    agent_path = (status["agent_path"] or "").split(":")
    missing = list(dict.fromkeys(folder for folder in login_path.split(":") if folder and folder not in agent_path))
    if missing:
        more = f" and {len(missing) - 3} more" if len(missing) > 3 else ""
        problems.append(f"Agents don't get your login shell's PATH, so it wasn't read: {', '.join(missing[:3])}{more} missing.")
    if not status["ui"]:
        problems.append("The window's page never asked for the tasks: it didn't load, or failed before.")
    for key, count in expected.items():
        if status[key] != count:
            problems.append(f"It loaded {status[key]} {key}, not {count}.")
output = open(log, errors="replace").read() if os.path.exists(log) else ""
if "panicked" in output:
    problems.append("It panicked:\n" + output)
if problems:
    print(f"✗ {name}: " + " ".join(problems))
    sys.exit(1)
print(f"✓ {name}: up, with Claude Code at {status['claude_code']} and your login shell's PATH, its page loaded, and {expected['projects']} projects, {expected['tasks']} tasks and {expected['mail']} mails.")
EOF
    # Still running a few seconds later: startup work that fails late would have ended it.
    sleep 3
    kill -0 "$pid" 2> /dev/null || { echo "✗ $1: it quit by itself. Its output:"; cat "$log"; exit 1; }
    kill "$pid"
    pid=""
}

fresh=$(prepare fresh)
check fresh "$fresh"
if [ -d "$yours" ]; then
    copy=$(prepare copy)
    check copy "$copy"
else
    echo "Skipping the run on your data: there's no data folder at $yours yet."
fi
