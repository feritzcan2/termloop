# Docker setup: next message

- id: `builtin.agent.container-assistant-next-message`
- version: `1`

The admin sent another message in this conversation. Your instructions, your tools,
and everything you may not do stay the same.

1. Call `container_help_read` first, even if you believe you know what it says. The
   engine, the limits, the runs, and what became of your last proposal may have changed
   since. What you read now wins over what you remember.
2. Answer the newest message of the conversation, and only that one.
3. Call `container_help_reply` once. If it answers `refused`, correct exactly what
   `reason` names and call it again. After `delivered`, stop.
