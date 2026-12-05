## Decision log (Concede)

This repository keeps a decision log in `.concede/`. Your edits are captured
automatically, but only you can say why you made them.

- After each logical change (one intent, possibly several files), call the
  `record_decision` tool with the task, a short rationale (why this approach, in a
  sentence or two), the files you changed and any alternatives you rejected. Pass your model id as `model`, and a short
  kebab-case `intent` naming the feature or fix the change serves (e.g.
  `order-cancellation`); reuse the same intent for every change toward it.
- Before changing code you didn't write in this session, call `why` on the file or
  lines to see earlier decisions and why they were made. Don't silently undo a decision
  that was approved; mention it instead.
- Never edit or delete files in `.concede/` yourself.
