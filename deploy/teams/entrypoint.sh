#!/bin/sh
# Prepares the data volume, configures the dashboard once, and becomes the
# daemon. tini is PID 1: it passes signals on and reaps orphans.
set -eu
umask 077

# Any other command runs as given: `docker run --rm <image> gh --version`.
if [ "${1:-}" != termloop-server ]; then
  exec "$@"
fi

if [ "$(id -u)" = 0 ]; then
  echo "termloop: refusing to run as root; leave the image's user as it is" >&2
  exit 1
fi

marker_directory=/data/.container
marker=$marker_directory/dashboard-configured
if ! mkdir -p "$HOME" "$TERMLOOP_STATE_DIR" "$TERMLOOP_RUNTIME_DIR" "$marker_directory" /data/projects \
  || ! [ -w "$TERMLOOP_STATE_DIR" ] || ! [ -w "$TERMLOOP_RUNTIME_DIR" ]; then
  echo "termloop: /data must be writable by uid $(id -u); for a bind mount run: chown -R $(id -u):$(id -g) <directory>" >&2
  exit 1
fi

# Only the running daemon can change its access plane, so this waits for it.
# It runs once per volume; what an administrator changes later is kept.
configure_dashboard() {
  attempt=0
  until termloopctl ping >/dev/null 2>&1; do
    attempt=$((attempt + 1))
    if [ "$attempt" -ge 120 ]; then
      echo "termloop: the daemon did not answer; the dashboard is not configured. Restart the container to try again." >&2
      return 1
    fi
    sleep 1
  done
  if termloopctl access browser --web-root "$TERMLOOP_WEB_ROOT" >/dev/null \
    && termloopctl access enable --port "$TERMLOOP_ACCESS_PORT" >/dev/null; then
    : >"$marker"
    echo "termloop: dashboard configured" >&2
  else
    echo "termloop: the dashboard could not be configured. Restart the container to try again." >&2
    return 1
  fi
}

if [ ! -f "$marker" ]; then
  # Forked twice so that tini, not the daemon, is left to reap it.
  (configure_dashboard &)
fi

exec "$@"
