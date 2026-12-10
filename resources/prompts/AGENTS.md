# Prompt asset rules

- Every TermLoop-authored prompt delivered to an agent lives here (built-ins,
  Quick Actions, Task launch, resume, Companion templates). The `invocation`
  module owns them.
- Prompt prose is English. User content stays an explicit binding.
- No inline or fallback prompt in production code; add or change an asset here.
- Every delivered prompt has a stable template reference, explicit bindings,
  and a user-visible preview.
- Verify with `cargo test -p termloop-invocation`.
