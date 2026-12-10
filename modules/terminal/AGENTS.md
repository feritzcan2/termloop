# Terminal module rules

## Ownership

- Owns daemon PTY Sessions: spawn, attach/detach, input, resize, termination,
  liveness, and bounded binary fan-out to clients.
- No knowledge of Tasks, Git, prompts, resume policy, or durable state.

## Invariants

- PTY bytes are binary frames, never control-plane JSON or base64.
- Spawn uses exactly the caller's resolved argv and environment; terminal never
  adds environment policy or rewrites agent launches.
- Atomic input, settlement, and guarded submit are transport primitives for
  core's generated-input path. No prompt sequencing, fixed delays, or Enter
  retries here.
- Detach never terminates. Termination kills and reaps the process tree.
- Each attachment has a bounded queue; overflow is visible as a gap and stays
  local to that Session. Never hold a global lock across blocking PTY I/O.
- Agent output keeps a bounded in-memory replay ring (`MAX_RECENT_REPLAY_BYTES`);
  it is not a durable log or screen checkpoint.
- Runtime epoch is unique per daemon start and rejects stale attachments.

## Verification

- `cargo test -p termloop-terminal`.
