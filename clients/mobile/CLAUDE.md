# Mobile client rules

## Ownership

- Owns the Expo/React Native app: presentation, injected client ports,
  connection state, and the binary terminal adapter. It is a thin client, not a
  second domain model.
- Depends only on the generated `@termloop/contract/current` client. Platform
  adapters live in `src/platform/`.

## Invariants

- Routes and UI use injected ports; they never open sockets, read secrets, or
  pick auth policy.
- Terminal I/O is `Uint8Array`, never JSON or base64. Detach never terminates.
- Credentials live in the secure store, never in logs, URLs, fixtures, or plain
  storage.
- Fixtures stay explicit mocks.

## Verification

- `pnpm --filter @termloop/mobile check` and `pnpm --filter @termloop/mobile test`.
- Packaged-app changes: also `pnpm --filter @termloop/mobile export:ios`.

## TestFlight build numbers

- `buildNumber` in `app.json` is a 14-digit UTC timestamp `YYYYMMDDHHMMSS`.
  Never shorten it; 12 digits sort below existing builds.
- Each upload's build number must exceed the highest already in App Store
  Connect for that version. Check there, not just local config, and confirm the
  archive and all extensions carry it.
