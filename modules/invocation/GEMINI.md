# Invocation module rules

## Ownership

- Owns the prompt template catalog (`resources/prompts/`), bindings, preview,
  and composition of every agent launch and generated terminal input. It is the
  only constructor of `LaunchPayload`.
- No process spawning, persistence, or core policy.

## Invariants

- Every generated launch or terminal input is `templateRef + bindings` with a
  user-visible preview identical to what is delivered. No inline or fallback
  prompts in production code.
- Each launch resolves one `ResolvedLaunchManifest`; later layers never append
  to or rewrite its argv, environment, or input.
- Redaction is built into the manifest, never applied by serializing and
  redacting afterwards.
- Tokens never appear in argv, previews, logs, errors, or stored process
  descriptors. Environment additions are a narrow, non-secret allowlist.
- `--dangerously-bypass-hook-trust` never reaches a production launch (CI:
  `AGENT_TRUST_BYPASS`).
- Resume uses a pinned template version and reapplies the Session's saved
  model, permission, and reasoning selection instead of defaults.
- Prompt instructions are guidance only; authority checks live in core and the
  MCP tools.

## Verification

- `cargo test -p termloop-invocation`. Tests compare preview bytes with the
  delivered payload.
