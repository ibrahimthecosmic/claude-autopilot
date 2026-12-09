---
name: handoff
description: Save everything needed to continue the current task after /compact or in a fresh session — writes .tmp/handoff.md (archiving the previous one), makes every decision of the session durable in a committed file, and gives a /compact keep/drop instruction. Use when the user says "save state", "handoff", "prepare for compact", or when the context passes the handoff threshold (HANDOFF_AT in .claude/aw/config; the context-watch hook announces it) with the task unfinished — offer it then, without waiting to be asked.
---

# Handoff

Goal: a future context with no memory of this session continues without
re-deriving anything or repeating a dead end.

1. Move an existing `.tmp/handoff.md` to `.tmp/handoff-archive/<UTC
   timestamp>.md`.
2. Gather facts, do not recall them: `git status --short`, the branch, the
   last commits, the latest relevant logs (grep them for failures).
3. **Decisions first.** Every decision of this session, the user's or yours,
   goes into its committed home now (`plans/decisions.md`, a spec, a backlog
   item, a skill, `AGENTS.md`). The handoff holds the state of work in
   flight, never the only copy of a decision.
4. Write `.tmp/handoff.md`:

```markdown
# Handoff — <milestone/item> — <UTC timestamp>

## Goal
<what "done" means, with the exit gate>

## Branch and commits
<branch, last commit, uncommitted files and whether they are meant to be committed>

## Done
- <bullet, with the files touched>

## In progress
- <file:function, what is half-done, what it should end up doing>

## Decisions this session
- <decision> — <why> — recorded in <file>

## Dead ends — do not retry
- <approach> — <why it failed, log path>

## Failing or pending checks
- <check> — <log path> — <cause if known>

## Next steps
1. <concrete action>

## Context to reload
<the spec sections and files to read first; the commands to re-run>
```

5. Reply with the path, a two-line status and, when the task continues, a
   `/compact` instruction:

```
/compact Keep: <task>, branch <b>; .tmp/handoff.md is authoritative; next step <x>; the user asked/decided: <each request and decision of the session, one line each, with where it is recorded>. Drop: tool output, file reads, finished investigations.
```

Never drop what the user said or decided, or a proposal of yours they
answered: drop only tool output and finished investigation. Name what is
uncommitted or stashed, every run in flight (task id, ETA) and the rules
that bind the next step (a freeze during a heavy run, a pending approval).
In Codex, give the same keep/drop text to its compaction flow; if
`/compact` takes no arguments there, the detail stays in `.tmp/handoff.md`
and the instruction is `/compact` alone.

Under claude-autopilot (`CLAUDE_AUTOPILOT_SOCK` is set) nobody is there to
type the line: write the same Keep/Drop text (without `/compact`) to
`.tmp/compact.md` and, from the repository root, run
`claude-autopilot request compact --file .tmp/compact.md`, then end the
turn. Exit 0: the wrapper types `/compact` once Claude is idle, hands it
these instructions, and afterwards types a message to read
`.tmp/handoff.md` and continue. Any other exit: report its message and
give the `/compact` line as usual.

When the task is complete instead: record the outcome (state file,
milestone file or archived backlog item), archive the handoff rather than
writing a new one, and give no `/compact` instruction.
