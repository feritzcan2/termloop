# Store module rules

## Ownership

- Owns versioned current-state persistence, migrations, transactions,
  revision checks, the bounded operation journal, and change events.
- Only `core` writes (CI: `STORE_WRITE_OWNER`). No product policy.

## Invariants

- Persist current state only: no event sourcing, Task history, Runs, Attempts,
  past-session lists, or rename/edit history. Journals and receipts are bounded
  to the current operation.
- Multi-field authority changes (cleanup, archive, stale resolution) commit in
  one transaction; never store partial authority.
- Mutations use named intents and the expected revision where the contract
  exposes concurrency.
- Never persist secrets, terminal bytes, or unfiltered process environments.
- Cache tables are disposable: wiping and re-deriving must not lose product
  truth.

## Verification

- `cargo test -p termloop-store`. Add forward-migration, crash-journal, and
  revision-conflict tests for affected behavior.
