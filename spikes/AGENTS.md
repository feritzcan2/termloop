# Spike rules

- A spike is a disposable experiment that answers one risk question with
  reproducible evidence and a report.
- Production code never depends on spike code.
- Record environment, versions, and skipped scenarios. Status is computed from
  the evidence; never hardcode `PASS` or `GO`.
- R0: `pnpm r0:full` for the local report, `pnpm r0:smoke` for CI.
