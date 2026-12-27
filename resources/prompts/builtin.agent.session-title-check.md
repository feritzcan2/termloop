# Session title check

- id: `builtin.agent.session-title-check`
- version: `1`
- binding: `title`

TermLoop title check. The user's sidebar shows this Session as:

{{title}}

Only if the conversation has since moved to different work, call the TermLoop
`set_session_title` tool once with a short title for the current work, written
in the user's language. Keep an Agent name that stands before a ` · `. A new
step, detail, or follow-up of the same work is no reason to change the title;
then do nothing. Do not mention this check to the user.
