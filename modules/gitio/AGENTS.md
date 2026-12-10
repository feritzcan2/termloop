# Git I/O module rules

## Ownership

- The only place that runs Git (CI: `GIT_SUBPROCESS_OWNER`). Provides typed
  repository, ref, worktree, status, and remote primitives.
- Returns facts and typed failures; core decides policy (binding, cleanup
  safety, launch eligibility). No durable state, singletons, or Git mutex.

## Invariants

- Run Git only through `GitRunner` with argument vectors, never a shell. Every
  call has an explicit cwd, bounded output, and a timeout.
- Read-only calls never write the index, create `index.lock`, run hooks,
  prompt, or touch the network.
- No secrets in argv, logs, or errors. Public errors never carry raw stderr,
  URLs, or user paths.
- Preserve path and ref bytes (NUL-delimited, no lossy UTF-8). Accept exact ref
  names only, never revision expressions.
- Report unknown or truncated state as such; never collapse it into `clean` or
  `safe`.
- Delete primitives are exact and non-force; never pick a branch or path for
  the caller.

## Verification

- `cargo test -p termloop-gitio` and `pnpm ci:git-owner`. Tests use hermetic
  repos (no global config, fixed identity, isolated HOME).
