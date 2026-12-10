# Desktop client rules

## Ownership

- Owns the Electron shell, sandboxed renderer, terminal rendering, views, and
  client-local layout.
- It is a thin projection, not a second domain model. Facts come from generated
  reads and mutations go through generated commands. Never infer relationships
  (Session ownership, Ask-To nesting) from cwd, names, order, or terminal
  output.
- Depends on the generated `contract` client and `@termloop/terminal-surface`.
  No Rust modules, database, Git, or process access.

## Invariants

- Keep `contextIsolation`, sandbox, disabled Node integration, and a strict CSP.
  Preload exposes named, allowlisted operations; the renderer never gets tokens
  (CI: `RENDERER_TOKEN`).
- Node filesystem/network/process APIs and OS branching live only in
  `src/platform/` (CI: `CLIENT_PRIVILEGE`, `OS_CONDITIONAL_OWNER`).
- `renderer/ui/` renders props and raises intents; it never imports `transport/`
  or `terminal/`. `renderer/composition/` is the wiring seam (CI:
  `UI_TRANSPORT_SKIP`).
- Zustand only in `renderer/state/presentation-store.ts`, only for presentation
  state, no persist middleware.
- PTY bytes use the binary data plane. Closing a pane detaches; restoring a
  layout never launches a process.

## Verification

- `pnpm --filter @termloop/desktop check` and
  `pnpm --filter @termloop/desktop test`.
