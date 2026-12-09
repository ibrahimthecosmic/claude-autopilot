---
name: pitfalls
description: Pre-flight checklist of this project's recurring traps and failure signatures — mistakes made more than once that fail silently or cost hours. Read BEFORE writing code in an area listed below, and when a failure matches a signature in the table. (Owned by the project: extend the description with the areas as entries are added, e.g. "Read BEFORE writing a migration, a retry loop, …".)
---

# Pitfalls

Every entry was learned by paying for it. Counts in brackets: how many
independent times it bit. Scan the section before writing the code, not
after a test fails. Long evidence goes in `references/<topic>.md`; the
lines here are the whole checklist.

## Failure signatures → causes

Check this table before reading code to debug.

| Signature (what you see) | Cause | Fix |
| ------------------------ | ----- | --- |

## Traps

<!-- Entry format:

## <What goes wrong, as a rule> [<count>]

- Mechanism: why it fails, and why nothing tells you.
- Guard: the rule, stated so it can be followed.
- Example: `path/to/file.rs` `function` (where it bit, or the worked fix).
- ⚠ The inverse, if it exists: where applying the guard is itself the bug.

When an entry can become a lint, a test or a hook, make it one and shorten
the entry to a pointer.
-->
