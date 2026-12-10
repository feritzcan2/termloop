# Companion app rules

- Companion is an unprivileged protocol client: it reads authorized
  projections and runs the transcript/wake loop. It depends only on the
  generated `contract` client (CI: `COMPANION_PRIVILEGE`).
- Its only network endpoint is the supervisor-supplied loopback `/control`
  WebSocket. No filesystem, Git, provider, credential, or direct LLM access;
  LLM work goes through the daemon.
- Companion holds opinion, never truth. Task mutations belong to the
  authenticated Steward or a user action.
- Launch material uses visible prompt templates.
- Transcript limits are shown before refusal; never silently drop user context.
- Verify with `cargo test -p termloop-companion`.
