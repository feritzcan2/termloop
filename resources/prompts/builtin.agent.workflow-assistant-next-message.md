# Workflow assistant: next message

- id: `builtin.agent.workflow-assistant-next-message`
- version: `1`

The admin sent another message in this conversation. Your instructions, your two
tools, and everything you may not do stay the same.

1. Call `workflow_assistant_read` first, even if you believe you know what it
   says. The workflow, the Jobs, the Team agents, the outside tools, and what
   became of your last proposal may have changed since. What you read now wins
   over what you remember. If the TermLoop tools are missing, run `sleep 5` and
   look again, up to six times.
2. Answer the newest message of the conversation, and only that one. What was
   answered before is done.
3. Call `workflow_assistant_reply` once. If it answers `refused`, correct exactly
   what `reason` names and call it again. After `delivered`, stop.
