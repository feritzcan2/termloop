# Contract rules

## Ownership

- Owns the control schema, MCP tool schemas, binary data-plane framing,
  capability and error vocabulary, code generators, and generated clients.
- `generated/*/src/` is generated. Edit the schema or generator and run
  `pnpm codegen`; never patch output by hand.
- Depends on nothing internal. Keep domain policy out of transport DTOs.
- Changes to wire strategy, identity, framing, capabilities, or other security
  boundaries need explicit user scope. Additive changes stay schema-first and
  update generated peers and tests in the same change.

## Compatibility

- Within one `x-contract-major`, every desktop, mobile, CLI, and server build
  must interoperate both ways. Prefer additive changes; new fields are optional.
- Removing or renaming anything, or changing types, nullability, or
  requiredness, is breaking and needs a major bump. `pnpm contract:compat`
  enforces this against the newest release tag; don't bump just to silence it.
- TypeScript validators ignore unknown fields and enum values, so clients must
  handle unknown enums. The Rust server stays strict and answers unknown methods
  with `methodNotFound`.

## Invariants

- Model-facing copy in schemas (MCP descriptions etc.) is English.
- PTY bytes are binary frames, never JSON or base64.
- MCP-only tools never enter the control method enum.
- Provider conversation IDs are never returned on the wire.
- Unknown or unauthorized methods fail with typed errors.

## Verification

- `pnpm contract:drift`, `pnpm contract:compat`,
  `cargo test -p termloop-contract`, `pnpm --filter @termloop/contract test`.
