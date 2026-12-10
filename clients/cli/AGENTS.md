# CLI client rules

- A scriptable client over the generated control protocol and binary terminal
  protocol. Depends only on the generated `contract` client; no database, Git,
  process spawning, or daemon internals.
- Node filesystem/network/process APIs and OS branching live only in
  `src/platform/` (CI: `CLIENT_PRIVILEGE`, `OS_CONDITIONAL_OWNER`).
- Discover the daemon through its private runtime file. Never take secrets in
  argv, print tokens, or put them in URLs.
- Commands map one-to-one to control methods; surface typed errors as-is
  without inventing meaning.
- Script output is stable and separate from human diagnostics.
- Verify with `pnpm --filter @termloop/cli check` and
  `pnpm --filter @termloop/cli test`.
