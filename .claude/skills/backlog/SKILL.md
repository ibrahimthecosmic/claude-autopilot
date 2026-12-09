---
name: backlog
description: Add, update, close or archive backlog items (B<n>) and decision entries (D<n>) with correct numbering — keeps the Max counters in plans/backlog.md and plans/decisions.md and moves closed items to plans/archive/. Use when a task produces a finding, question, friction point, bug or idea outside its scope, when an item lands, is answered or rejected, or when a decision needs recording.
---

# Backlog and decisions

## Add an item

1. Read the `**Max item: B<n>**` line in `plans/backlog.md`; the new item
   is `B<n+1>`, and the Max line changes in the same edit. Numbers are
   never reused.
2. Append under `## Open`:

```markdown
### B<n+1> — <title>

Type: bug|gap|friction|question|idea · Area: <spec or crate> · Added YYYY-MM-DD

<the problem with its evidence: file:line, log path, spec section; the
symptom is evidence, a stated cause is a hypothesis>. Candidate: <proposed
resolution>.
```

An item states a candidate resolution; "investigate" alone is not one.
A test marked ignored references an open item by number.

## Close an item

1. Create `plans/archive/B<nnn>-<slug>.md` (number zero-padded to three
   digits, slug from the title):

```markdown
# B<n> — <title>

Type: … · Added <date> · Closed YYYY-MM-DD (landed|answered|rejected|moved to M<n>)

**Item.** <the item text as it was>

**Resolution.** <what was done or decided, where it is specified, the tests that pin it>. Commit: <sha or "this commit">.
```

2. Delete it from `plans/backlog.md` (the Max line does not change).
3. If the resolution is a decision, add a decision entry.

Reopening an archived topic creates a new item that links the archive file.

## Decisions

`plans/decisions.md`, newest first, `**Max: D<n>**` counter as above:

```markdown
## D<n> · YYYY-MM-DD · <title>

**Decision.** <what>. **Why.** <the reason that would still convince
someone in a year>. **Rejected.** <alternatives, why not>. **Source.**
<the user's words with the date, a backlog item, a spec section>.
```

Record a decision when it was a real choice: the user decided, an
alternative was rejected for a reason, or a later reader would otherwise
"fix" it back. Keep the user's words when the decision is theirs.
