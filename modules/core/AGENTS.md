# Core module rules

## Ownership

- Owns command handlers, cross-resource orchestration, the only durable write
  path, and read projections (Projects, Tasks, Sessions, Steward, Workers, ...).
- Sub-boundaries: `project`, `task_worktree`, `session_launch`,
  `companion_integrations`, `runtime` (`src/<name>.rs` and `src/<name>/`).
  Feature handlers don't import each other; shared behavior goes through
  `runtime`.

## Invariants

- Only named commands mutate durable state; no generic save or setter.
- Never run blocking Git, provider, or process work under the core lock. Plan
  under the lock, execute outside, re-lock, revalidate, apply.
- Destructive filesystem work (worktree cleanup, stale disposal) is explicit,
  journaled, and fails closed when safety can't be proven. Closing a Task never
  touches the filesystem.
- Launch, resume, and generated content come from `invocation`; core never
  builds argv, environment, or prompts.
- All generated terminal input goes through
  `runtime/generated_input_delivery.rs`. No fixed paste-to-Enter delays or Enter
  retries.
- MCP roles (Interactive, Steward, Worker, helper) are bound to Session and
  runtime epoch by core, never chosen from prompt text or caller input.

## Verification

- `cargo test -p termloop-core`. Cover failure, revision conflict, and
  idempotency for changed commands.
