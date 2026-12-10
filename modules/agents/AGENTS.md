# Agents module rules

## Ownership

- Owns the agent catalog, provider capability discovery, hook/App-Server event
  ingestion, status reduction, and the current resume pointer per Session.
- No prompt composition, persistence, core policy, or spawning/owning agent
  processes. The only process execution is capability discovery through
  `platform`.

## Invariants

- Status comes from hooks and provider facts, never from terminal/PTY text (CI:
  `AGENT_TERMINAL_INPUT`). When a provider lacks a signal, status degrades to
  `unknown`; it never blocks a launch.
- Capabilities such as native fork are discovered exactly, never inferred from
  provider name, files, or terminal output.
- Hook payloads are validated and bounded before use.
- Resume metadata is one current pointer, not a history.
- Bridges forward provider frames; they never own or persist the provider
  process, credentials, prompts, or transcript.

## Verification

- `cargo test -p termloop-agents`.
