---
name: session-start
description: Orient at the start of a session (fresh, resumed, after /clear or /compact) when work may be in flight — runs scripts/orient, reads the handoff, verifies it against git, then reports where things stand and the next step before doing any work. Use when the user says "start", "continue", "resume", "where are we", "what's next", or when the session-start output shows a HANDOFF.
---

# Orient

Do these in order, then report. Do not start work until the report is out.

1. `scripts/orient` (the full form; the session-start hook printed only the
   brief one).
2. If it shows a handoff, read `.tmp/handoff.md` in full. It is the most
   specific source for work in flight: trust it over memory, but check that
   the files and functions it names still exist and that its branch is the
   current one.
3. If it names failing checks, grep their logs under `.tmp/logs/`; do not
   re-run anything yet.
4. Read the open milestone file only if the next step is one of its tasks,
   and specs only at the section that task needs.
5. With no handoff and nothing in flight, propose the next step:
   `plans/state.md` "Next", else the open milestone's next task, else the
   next milestone in `plans/roadmap.md`, else the most valuable backlog item.

## Report (short)

- **Where**: milestone or item, branch, clean or dirty.
- **Done**: one or two lines.
- **In progress**: exact file and function, last known state (green/red,
  log path).
- **Next**: the next 3–5 concrete actions; mark any long run.
- **Questions** for the user, only ones that block.
