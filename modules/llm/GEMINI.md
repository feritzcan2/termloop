# LLM gateway rules

- Owns capability-scoped daemon transport to LLM providers: it carries prompts
  and returns normalized responses or typed failures. It doesn't author,
  persist, or authorize anything.
- Credentials come from `platform` and never cross the protocol boundary. Never
  accept arbitrary endpoints, headers, or credentials from clients.
- LLM output is untrusted. An LLM-suggested action takes effect only after the
  user confirms it through a normal core command.
- Verify with `cargo test -p termloop-llm` (capability denial, credential
  redaction, provider failure, cancellation).
