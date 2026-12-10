# Server (daemon) rules

## Ownership

- The daemon composition root: wires the generated protocol to `core`, the
  binary data plane to `terminal`, publishes local discovery, supervises the
  Companion child, and serves the HTTP MCP endpoint with per-role profiles
  (Interactive, Steward, Worker, helper).
- Owns no domain policy. Store, Git, provider, agent, and invocation access goes
  through `core`.

## Invariants

- Model-facing copy (role instructions, MCP text) is English.
- Bind loopback by default; discovery files have private permissions.
- Authenticate and capability-check before dispatch; denied calls return
  `capabilityDenied`. Each role sees only its schema-generated tools.
- Never await Git, provider, or process work while holding the core lock: plan
  under the lock, execute outside, re-lock and apply.
- Control JSON never carries PTY bytes.
- Every daemon start gets a fresh runtime epoch and fresh per-role credentials.
  Pre-restart bearers are never accepted, and resume registers the role core
  planned.
- Tokens never appear in argv, URLs, logs, or renderer globals.
- Randomness belongs to `platform`; don't copy the existing local random calls
  into new code.

## Verification

- `cargo test -p termloop-server` and `pnpm acceptance:s0`.
