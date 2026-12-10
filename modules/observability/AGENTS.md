# Observability module rules

- Owns bounded operational telemetry, file/HEAD/index-lock signals, retention,
  and Safety Snapshot storage.
- Telemetry is bounded, disposable, and never treated as domain truth.
- Signals may warn or help recover; they never block a writer or serialize
  agent Git operations.
- Safety Snapshots live outside the user's repository object database, never
  touch the user's index or worktree, exclude ignored and secret files, and
  have fixed retention limits.
- Verify with `cargo test -p termloop-observability`.
