#!/usr/bin/env bash
# Installs or upgrades TermLoop Teams on this Linux host, for the current user.
# Everything is built in Docker, so the host needs only Docker, Git and systemd.
#   ./install.sh [--port 8480] [--origin https://teams.example.com]
set -euo pipefail
umask 077

fail() { printf '\ntermloop: %s\n' "$1" >&2; exit 1; }
step() { printf '\n==> %s\n' "$1"; }

port=
origin=
while [ $# -gt 0 ]; do
  case "$1" in
    --port) port=${2:?--port needs a number}; shift 2 ;;
    --origin) origin=${2:?--origin needs an address}; shift 2 ;;
    *) fail "unknown option $1; use --port <number> or --origin <https address>" ;;
  esac
done
case "$port" in *[!0-9]*) fail "--port must be a number" ;; esac
case "$origin" in ''|https://*) ;; *) fail "--origin must start with https://" ;; esac

root=${XDG_DATA_HOME:-$HOME/.local/share}/termloop-teams
state=${XDG_STATE_HOME:-$HOME/.local/state}/termloop-teams
unit_directory=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user
unit=termloop-teams.service
command_file=$HOME/.local/bin/termloopctl
source=$(cd -- "$(dirname -- "$0")/../.." && pwd)

step "Checking this host"
[ "$(uname -s)" = Linux ] || fail "this installs on Linux only"
[ "$(id -u)" != 0 ] || fail "run this as the user who will own the server, not as root and without sudo"
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
runtime=$XDG_RUNTIME_DIR/termloop-teams
command -v git >/dev/null || fail "Git is missing; install it with your package manager"
command -v curl >/dev/null || fail "curl is missing; install it with your package manager"
systemctl --user show-environment >/dev/null 2>&1 \
  || fail "this user has no systemd session. Sign in over SSH as $(id -un) instead of using su, or run: sudo loginctl enable-linger $(id -un)"
command -v docker >/dev/null || fail "Docker is missing. Agents run your code in containers. See https://docs.docker.com/engine/install/"
docker info >/dev/null 2>&1 \
  || fail "Docker does not answer for this user. Start it, or run: sudo usermod -aG docker $(id -un), then sign in again"
docker buildx version >/dev/null 2>&1 || fail "Docker's buildx plugin is missing; install the package docker-buildx-plugin"
[ "$(loginctl show-user "$(id -un)" --property=Linger --value 2>/dev/null)" = yes ] \
  || loginctl enable-linger "$(id -un)" 2>/dev/null \
  || fail "the server would stop when you sign out. Run once: sudo loginctl enable-linger $(id -un)"
if [ -e "$command_file" ] && ! grep -q "TermLoop Teams server" "$command_file"; then
  fail "$command_file belongs to another TermLoop; install TermLoop Teams as a user of its own"
fi
mkdir -p "$root/releases" "$state" "$unit_directory" "$(dirname "$command_file")"
[ "$(df -Pk "$root" | awk 'NR==2 {print $4}')" -gt 15000000 ] || fail "at least 15 GB of free disk space is needed to build"

# The settings of the first installation are kept unless they are given again.
settings=$root/settings
saved() { [ ! -f "$settings" ] || sed -n "s/^$1=//p" "$settings"; }
port=${port:-$(saved port)}
port=${port:-8480}
origin=${origin:-$(saved origin)}
if ! systemctl --user is-active --quiet "$unit" && (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
  fail "port $port is in use on this host; choose another one with --port"
fi

step "Building TermLoop Teams (the first time takes a while)"
release=$root/releases/$(date -u +%Y%m%dT%H%M%SZ)
docker build --target native --file "$source/deploy/teams/Dockerfile" --output "type=local,dest=$release" "$source"
ln -s ../lib/node_modules/npm/bin/npm-cli.js "$release/bin/npm"
chmod -R u+rwX,go= "$release"

step "Starting the server"
# Agents find their own programs here too, wherever their installer puts them.
search_path=$root/current/bin:$HOME/.local/bin:$(dirname "$(command -v docker)"):/usr/local/bin:/usr/bin:/bin
docker_host=${DOCKER_HOST:-$(docker context inspect --format '{{.Endpoints.docker.Host}}' 2>/dev/null || true)}
cat > "$unit_directory/$unit" <<UNIT
[Unit]
Description=TermLoop Teams server
After=default.target docker.service

[Service]
ExecStart="$root/current/bin/termloop-server"
Environment="TERMLOOP_PRODUCT=teams"
Environment="TERMLOOP_STATE_DIR=$state"
Environment="TERMLOOP_RUNTIME_DIR=$runtime"
Environment="PATH=$search_path"
Environment="DOCKER_HOST=$docker_host"
Restart=on-failure
RestartSec=2
KillMode=mixed
TimeoutStopSec=180
UMask=0077

[Install]
WantedBy=default.target
UNIT
cat > "$command_file" <<COMMAND
#!/bin/sh
# Manages the TermLoop Teams server of this user.
export XDG_RUNTIME_DIR="\${XDG_RUNTIME_DIR:-/run/user/\$(id -u)}" TERMLOOP_RUNTIME_FILE="$runtime/runtime.json" PATH="$search_path"
exec "$root/current/bin/node" "$root/current/lib/termloopctl.mjs" "\$@"
COMMAND
chmod 700 "$command_file"
printf 'port=%s\norigin=%s\n' "$port" "$origin" > "$settings"

systemctl --user stop "$unit" 2>/dev/null || true
if [ -L "$root/current" ]; then
  # An older server cannot read what a newer one wrote, so going back needs this.
  rm -rf "$root/state-before-upgrade"
  cp -a "$state" "$root/state-before-upgrade"
  previous=$(readlink "$root/current")
fi
ln -sfn "$release" "$root/current"
systemctl --user daemon-reload
systemctl --user enable --quiet "$unit"
systemctl --user start "$unit"
attempt=0
until "$command_file" ping >/dev/null 2>&1; do
  attempt=$((attempt + 1))
  [ "$attempt" -lt 60 ] || fail "the server did not answer; see: journalctl --user -u $unit -n 50"
  sleep 1
done
"$command_file" access browser --web-root "$root/current/web" \
  --allow-origin "http://localhost:$port" --allow-origin "http://127.0.0.1:$port" ${origin:+--allow-origin "$origin"} >/dev/null
"$command_file" access enable --port "$port" >/dev/null
for old in "$root"/releases/*; do
  [ "$old" = "$release" ] || [ "$old" = "${previous:-}" ] || rm -rf "$old"
done

if ! PATH=$search_path command -v claude >/dev/null && ! PATH=$search_path command -v codex >/dev/null; then
  step "Installing Claude Code"
  "$command_file" agent install --agent claude || echo "Install it later with: $command_file agent install --agent claude"
fi

step "TermLoop Teams is running"
cat <<DONE
1. Open the dashboard: ${origin:-http://localhost:$port}
   From another machine, first run there: ssh -L $port:127.0.0.1:$port $(id -un)@<this server>
2. Get your one-time sign-in code:
     $command_file access pair --name "Your name"
3. Sign the agent in, with your own subscription:
     $command_file agent login --agent claude
4. In the dashboard: connect GitHub, then add a Project.
DONE
