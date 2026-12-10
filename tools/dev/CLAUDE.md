# Dev launcher rules

## Using it

- Start a feature profile:
  `tools/dev/termloop-dev start --checkout <absolute-checkout> --tag <feature>`.
  After source changes run the same command with `restart`. Never start the
  daemon, supervisor, or Electron separately.
- A successful start leaves an independent `status` reporting
  `Supervisor: ready` and `Build: current`. Window activation is best effort.
- `--main` is human-only. Never start, restart, or stop it, even when asked to
  validate for `main`.
- Stop only with the same checkout and tag. Never use `pkill`, name matching, or
  unverified PIDs.
- For a checkout that no longer exists, find its profile with `list` and run
  `stop-profile --profile <exact-profile>`.
- Clean old profiles with `prune` (preview) and `prune --apply`; it is the only
  sanctioned way to delete profile directories.

## Changing it

- Persistent runs are supervised: macOS profile LaunchAgent, Linux systemd user
  unit. Anything else fails closed; no `nohup` fallback, no automatic restart.
- The calling shell never owns the daemon/desktop process tree. Signals require
  PID plus OS start identity.
- Profiles keep isolated state/runtime/logs outside the repo and share
  `<checkout>/target/dev-profiles` as the Cargo target dir, separate from
  `target/debug`.
- The calling shell's PATH and UTF-8 locale are snapshotted into the profile;
  don't replace them with launchd defaults.
- Verify with `pnpm check:dev-launcher` and `pnpm test:dev-launcher`. On macOS
  also run a disposable tag through `start`, `status`, and `stop-profile`.
