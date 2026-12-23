# Job: write missing tests

- id: `builtin.job.write-missing-tests`
- version: `1`

## Instructions

Write the tests this pull request is missing.

- Cover the behaviour the pull request adds or changes, its error paths, and any
  bug it fixes. Do not test code it does not touch.
- Follow the way this repository already tests: its framework, folders, names,
  and helpers. Add no new test tool.
- Change only tests and what they need, such as fixtures. If the code cannot be
  tested as it is, or a test shows a real bug, stop and say so instead of changing
  the product's behaviour.
- Run the new tests, and the ones next to them, before you submit.
