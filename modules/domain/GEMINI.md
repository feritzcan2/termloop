# Domain module rules

## Ownership

- Owns pure domain types, invariants, transitions, and projections. Everything
  is deterministic: no filesystem, network, clock, randomness, process, Git,
  persistence, or OS API.

## Invariants

- Project is the top-level scope. Sessions are Project-scoped; Task presence
  and Active Agents are derived, not stored.
- Task status is only `open | closed`. Archive is a separate nullable marker. A
  worktree is optional, and a worktree implies a branch.
- Model current state only: no Workspace, Run, Attempt, Task history, rename
  history, or stored blocked state.
- Issue links (e.g. Jira) are provider-neutral sidecars; never add provider
  fields to `TaskRecord`.
- Domain never normalizes paths; core supplies opaque comparison keys.
- Never infer meaning from message text; use validated kinds and refs.

## Verification

- `cargo test -p termloop-domain`.
