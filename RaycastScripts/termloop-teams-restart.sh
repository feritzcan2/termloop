#!/bin/bash

# Required parameters:
# @raycast.schemaVersion 1
# @raycast.title TermLoop Teams Restart
# @raycast.mode fullOutput

# Optional parameters:
# @raycast.argument1 { "type": "dropdown", "placeholder": "Version", "optional": true, "data": [{ "title": "Latest changes", "value": "latest" }, { "title": "Same version, no build", "value": "same" }] }
# @raycast.argument2 { "type": "dropdown", "placeholder": "While agents work", "optional": true, "data": [{ "title": "Do not restart", "value": "wait" }, { "title": "Restart, stops their work", "value": "stop" }] }
# @raycast.icon 🟢
# @raycast.packageName TermLoop
# @raycast.needsConfirmation false

# Documentation:
# @raycast.description Build the latest changes and restart this Mac's TermLoop Teams server. The first run installs it as a login service.
# @raycast.author feritzcan

set -euo pipefail

SCRIPT_DIR="$(CDPATH= cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
TERMLOOP_DIR="$(cd "$SCRIPT_DIR/.." && pwd -P)"

export PATH="$HOME/.local/bin:$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
export LANG="en_US.UTF-8"

version="${1:-latest}"
working="${2:-wait}"

readonly LABEL="dev.termloop.teams.server"
readonly SERVICE="gui/$(id -u)/$LABEL"
readonly PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
readonly HOME_DIR="$HOME/Library/Application Support/termloop-teams-pilot"
readonly PROGRAM="$HOME_DIR/program/termloop-server"
readonly WEB="$HOME_DIR/web"
readonly LOG="$HOME_DIR/daemon.log"
readonly BUILD_DIR="$HOME/Library/Caches/termloop-agent-targets.noindex/pilot-build"
readonly NEW_PROGRAM="$BUILD_DIR/release/termloop-server"

[ -d "$HOME_DIR/state" ] || { echo "No TermLoop Teams server on this Mac: $HOME_DIR"; exit 1; }

ctl() {
  TERMLOOP_RUNTIME_FILE="$HOME_DIR/runtime/runtime.json" node "$TERMLOOP_DIR/clients/cli/dist/index.js" "$@"
}

server_pid() {
  { pgrep -f '/termloop-server$' || true; } | while read -r pid; do
    # Another daemon of this Mac has other directories.
    if ps -Eww -o command= -p "$pid" | grep -qF "TERMLOOP_STATE_DIR=$HOME_DIR/state"; then echo "$pid"; fi
  done | head -1
}

stop_if_agents_work() {
  [ "$working" = "stop" ] && return 0
  [ -n "$(server_pid)" ] || return 0
  local server_id running
  server_id="$(cat "$HOME_DIR/state/run-container-server-id" 2>/dev/null || true)"
  running=0
  if [ -n "$server_id" ] && command -v docker >/dev/null; then
    running="$(docker ps --quiet --filter "label=dev.termloop.server=$server_id" 2>/dev/null | wc -l | tr -d ' ')"
  fi
  # A server that does not answer is no reason to leave it as it is.
  if [ "$running" != 0 ] || ctl session-list 2>/dev/null | node -e '
    let text = ""; process.stdin.on("data", (part) => text += part).on("end", () => {
      try { process.exit(JSON.parse(text).length ? 0 : 1); } catch { process.exit(1); }
    });'; then
    echo "Agents are working, so nothing was restarted. Run it again later, or choose \"Restart, stops their work\"."
    exit 3
  fi
}

build() {
  cd "$TERMLOOP_DIR"
  if [ "$(git branch --show-current)" = "develop" ]; then
    git fetch --quiet origin develop || echo "GitHub was not reached; building what is here."
    git merge --quiet --ff-only origin/develop 2>/dev/null || echo "The newest develop does not fit onto this checkout; building what is here."
  fi
  echo "Building $(git log -1 --format='%h %s')"
  [ -z "$(git status --porcelain)" ] || echo "with changes that are not committed"
  pnpm install --frozen-lockfile --prefer-offline --silent
  pnpm --silent --filter ./clients/cli build
  (cd clients/web && node build.mjs)
  CARGO_TARGET_DIR="$BUILD_DIR" nice cargo build --release --quiet -j 6 -p termloop-server
}

# One identity for every build, so macOS asks only once for a disk.
sign() {
  local identity
  identity="$(security find-identity -v -p codesigning | awk '/Developer ID Application|Apple Development/ { print $2; exit }')"
  [ -n "$identity" ] || echo "No signing certificate: macOS may ask for the disk again after each build."
  codesign --force --timestamp=none --identifier "$LABEL" --sign "${identity:--}" "$1" 2>/dev/null
}

write_plist() {
  mkdir -p "$(dirname "$PLIST")"
  cat > "$PLIST" <<PLIST_END
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$LABEL</string>
  <key>ProgramArguments</key><array><string>$PROGRAM</string></array>
  <key>WorkingDirectory</key><string>$HOME_DIR</string>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key><string>$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin</string>
    <key>LANG</key><string>en_US.UTF-8</string>
    <key>SHELL</key><string>/bin/zsh</string>
    <key>TERMLOOP_PRODUCT</key><string>teams</string>
    <key>TERMLOOP_STATE_DIR</key><string>$HOME_DIR/state</string>
    <key>TERMLOOP_RUNTIME_DIR</key><string>$HOME_DIR/runtime</string>
  </dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>ThrottleInterval</key><integer>10</integer>
  <key>ExitTimeOut</key><integer>45</integer>
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardOutPath</key><string>$LOG</string>
  <key>StandardErrorPath</key><string>$LOG</string>
</dict>
</plist>
PLIST_END
  plutil -lint -s "$PLIST"
}

stop_server() {
  local pid
  launchctl bootout "$SERVICE" 2>/dev/null || true
  pid="$(server_pid)"
  [ -z "$pid" ] || kill -TERM "$pid" 2>/dev/null || true
  for _ in $(seq 100); do
    [ -n "$(server_pid)" ] || return 0
    sleep 0.5
  done
  echo "The server did not stop."
  exit 1
}

stop_if_agents_work
if [ "$version" = "latest" ]; then
  build
elif [ ! -x "$PROGRAM" ]; then
  echo "There is no installed version yet. Choose \"Latest changes\"."
  exit 1
fi
stop_if_agents_work

mkdir -p "$(dirname "$PROGRAM")" "$WEB" "$HOME_DIR/backup"
if [ "$version" = "latest" ]; then
  cp "$NEW_PROGRAM" "$PROGRAM.new"
  sign "$PROGRAM.new"
fi
echo "Restarting"
stop_server
# What an older version would need, should the new one not work.
cp "$HOME_DIR/state/state.v1.json" "$HOME_DIR/backup/state.v1.json"
if [ "$version" = "latest" ]; then
  [ ! -f "$PROGRAM" ] || cp "$PROGRAM" "$HOME_DIR/backup/termloop-server"
  mv "$PROGRAM.new" "$PROGRAM"
  cp "$TERMLOOP_DIR"/clients/web/dist/{index.html,dashboard.js,dashboard.css} "$WEB/"
fi
write_plist
for _ in 1 2 3 4 5; do
  launchctl bootstrap "gui/$(id -u)" "$PLIST" 2>/dev/null && break
  sleep 1
done

for _ in $(seq 60); do
  if [ -n "$(server_pid)" ] && ctl ping >/dev/null 2>&1; then
    ctl access browser --web-root "$WEB" >/dev/null
    address="$(ctl access status | sed -n 's/^Allowed browser origins: *//p' | cut -d, -f1)"
    echo "TermLoop Teams runs: ${address:-ready}"
    exit 0
  fi
  sleep 0.5
done
echo "The server does not answer. The last lines of $LOG:"
tail -5 "$LOG"
echo "The version before is in $HOME_DIR/backup"
exit 1
