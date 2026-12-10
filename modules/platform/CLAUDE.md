# Platform module rules

## Ownership

- Owns all daemon-side OS adapters: PTY and process primitives, process-tree
  control, filesystem watch and atomic replace, paths, credentials,
  state/runtime directories, clock, randomness, notifications.
- Returns typed facts and handles; callers own product policy.
- OS conditionals in production daemon code live only here (CI:
  `OS_CONDITIONAL_OWNER`).

## Invariants

- Windows directory links use `shared_entries::create_junction`, never
  `symlink_dir` (symlinks need Developer Mode or elevation and fail on CI).
- On Windows, store drive-form canonical paths and never compare verbatim
  `\\?\` paths with Git output.
- Generated paste goes through the platform encoder: ConPTY gets unframed
  content plus settlement-aware Enter, Unix gets bracketed paste. No fixed
  paste-to-Enter delay.
- Process termination kills and reaps the whole child tree.
- New process primitives use argument vectors with explicit timeout, output
  bounds, stdin, and environment. Legacy `probe_command` is not a template.
- Child processes get an explicit allowlisted environment; no ambient
  `std::env::vars*` outside the environment adapter (CI: `AMBIENT_ENV_OWNER`).
- Signal a process only when its OS start identity matches the record; treat
  PID reuse as stale.
- `unsafe` only in the smallest FFI block, with a `// SAFETY:` comment and a
  test (CI: `UNSAFE_OWNER`).
- Secrets are opaque values, never logged strings.

## Verification

- `cargo test -p termloop-platform` and
  `cargo clippy -p termloop-platform --all-targets -- -D warnings`.
- A cross-compile is not runtime evidence; run affected fixtures on each target
  OS (CI matrix).
