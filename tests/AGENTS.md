# Test rules

- This directory holds end-to-end acceptance tests and fixtures.
- Headless terminal fixtures use bounded waits and answer `ESC[6n` with
  `ESC[1;1R`.
- Generated paste bytes go through the platform encoder; never add a fixed
  paste-to-Enter delay.
- Report skipped and unmeasured cases. Never claim cross-platform, latency, or
  recovery behavior from a type-check.
- While iterating, run only the affected `pnpm acceptance:*` script.
