---
name: codex
description: Delegate one bounded task to Codex (OpenAI's CLI agent) headless from Claude Code — a disjoint implementation task, a review of a diff, a probe or an investigation — and integrate its commits. Use when a task can run in parallel with your own work, or when the user says "give it to Codex", "ask Codex", "use Codex". Claude Code only; Codex never runs this skill.
---

# Codex as a delegated agent

Claude Code orchestrates. Codex runs headless through `run` (beside this
file) on one task at a time, in a worktree, and never orchestrates. Use it
when it helps (parallel disjoint work, an independent review), not by
default. Keep tokens down on both sides: paths instead of pasted content,
short reports.

## Setup (once per machine)

- `codex --version` works and the user is logged in.
- Worktree: `git worktree add ../<repo>-codex --detach main` (kept between
  tasks: its `target/` is the build cache).

## Picking the task

Good: a task with its own files (another crate, module or test suite), a
review of commits, a probe, a mechanical refactor, the cause of a failing
test from its log. Keep for yourself: files you are editing, stop-and-ask
decisions, `plans/`, anything outward-facing.

By default Codex reads and writes code only and runs nothing but git
(`AW_CODEX_RUN=0`): you run checks once at integration, which avoids its
check loops. `AW_CODEX_RUN=1` lets it build and test.

## Running

1. `git -C ../<repo>-codex switch -C codex/<slug> <base>` (your branch tip,
   after committing your own work).
2. Write `.tmp/codex/<slug>.prompt.md` from the template.
3. `.claude/skills/codex/run <slug>` with `run_in_background`; keep working.
4. On the notification read only `.tmp/codex/<slug>.out.md` and
   `git -C ../<repo>-codex log --stat <base>..`. Open the transcript log
   only if the report is missing or contradicts the commits, and grep it.
5. Verify: read the diff of the files that matter; run `scripts/check -p`
   on the touched crates yourself. Codex's claims are evidence to check.
6. Integrate (`git merge --ff-only codex/<slug>` or cherry-pick), delete the
   branch, record the outcome yourself naming Codex as the author.
7. Follow-up in the same session: `.tmp/codex/<slug>.followup.md`, then
   `run <slug> resume`. Done: delete `.tmp/codex/<slug>.*`.

## Prompt template

Quality comes from a precise task: everything Codex cannot learn by
running must be in the prompt. Point at files and functions by path, never
paste them.

```markdown
Delegated by Claude Code. You are Codex, a worker on one task; follow
AGENTS.md "Agents and identity"; do not start other agents; stay in scope.

Task: <what, why, the spec section, the observable done condition>
Branch: codex/<slug>, checked out here. Commit here; never merge or push.
Read first: <spec sections, files, functions; one file whose style to copy>
Requirements:
1. <one behaviour each: edge cases, failure modes, exact names, decisions
   already made, which choices are yours (report them)>
Tests: <names, location, what each asserts, helpers to use>
Pitfalls: <the lints and traps that apply (pitfalls skill)>
Scope: edit only <paths>; not plans/ (proposals go in the report).
Processes: <code only: no cargo or scripts | build and test allowed>
Report (final message, at most 15 lines): commits (hash, subject); what to
compile or run first; tests written; anything unfinished or doubtful;
proposed backlog or decision entries. No diff, no file contents.
```

For a review: "Read-only: do not edit or commit. Review `git diff a..b` for
<focus>. Report each finding as file:line, the failing scenario and its
severity, most severe first, at most 20; 'none' if none survive your own
check."

## Failure handling

Non-zero exit or empty report: grep the log for `error|panicked` and fix
the prompt, resume, or take the task back; never resend an unchanged
prompt. Out of scope: drop those commits and tighten the scope line.
Usage limit: take the task back and tell the user.
