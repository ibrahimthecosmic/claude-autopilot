---
name: milestone
description: Open, work through, or close a milestone (M1…Mn) from plans/roadmap.md — open accepts its specs, branches and writes its task file in plans/milestones/; close runs the release lane, records the outcome, merges and harvests lessons. Use when the user says "start M3", "next milestone", "close the milestone", "finish M2", or when a task list for a multi-commit piece of work is needed.
---

# Milestone

Roadmap: `plans/roadmap.md`. One task file per milestone:
`plans/milestones/M<n>-<slug>.md`; only the open one is read.

## Open

1. Orient if not done this session (`session-start` skill).
2. Read the milestone's roadmap row: goal, specs, exit gate. If the goal is
   ambiguous, `interview` skill.
3. **Specs to Accepted.** Each listed spec still Draft: resolve its open
   questions in the spec (ask the user where the decision is theirs), run
   the `spec` skill's review, set Accepted. No code starts on a Draft spec.
4. `git switch -c m<n>-<slug>` from an up-to-date main. Milestones may be
   built in a **gate group** of two on one branch (the release lane then
   runs once for both): the second opens on the same branch, with no merge
   between; each keeps its own task file and exit gate.
5. Write the task file:

```markdown
# M<n> — <title>

Status: In progress · Branch: `m<n>-<slug>` · Opened YYYY-MM-DD

## Goal
<from the roadmap>

## Exit gate
<verbatim from the roadmap: commands and observable results>

## Tasks
- [ ] T1 <what> — done when <observable>; touches <crate/module>
- [ ] T2 …

## Notes
<only what the next task needs; decisions go to plans/decisions.md>
```

   Tasks are ordered, each ends green and is one commit, and each names
   the crates it touches (that is its check scope).
6. Before the first task, check the task list against the specs: every
   Acceptance item is covered by a task, and no task is outside the specs.
7. `plans/state.md` "Now": the milestone, its branch and its file. Roadmap
   status: In progress.

## During

- One task at a time: implement, `scripts/check` (its crates only), commit,
  tick the box. No workspace-wide or expensive run per task.
- A spec found wrong or silent stops the task: fix the spec first.
- A finding outside the milestone goes to the backlog, not into scope.
- Past the handoff threshold (`HANDOFF_AT`) with tasks left: `handoff` skill.

## Close

1. Every task ticked, or moved to the backlog with the user's agreement.
   The first milestone of a gate group: run only its own exit gate, record
   it (step 4), and open the second; steps 2 and 6 happen once, at the
   group's close.
2. `scripts/check --all`, plus any exit-gate step it does not cover. Every
   exit-gate item green, each with its log path.
3. Specs the milestone implemented: Implemented in the specs index, with
   *Built:* notes in the spec where the build settled a detail differently.
4. Task file: `Status: Done YYYY-MM-DD`, and an `## Outcome` section (what
   landed, the gate's logs, follow-up backlog numbers). Roadmap: Done.
   `plans/state.md`: what is true now, and the next milestone.
5. **Lessons.** List what cost time this milestone: a correction from the
   user, a repeated mistake, a slow loop. For each, propose a rule and its
   home (hook or check, skill step, `pitfalls`, `AGENTS.md`), and apply
   the ones the user accepts.
6. Commit, `git switch main && git merge --no-ff m<n>-<slug>`, delete the
   branch. Push only with the user's go-ahead.
7. Archive `.tmp/handoff.md` if present; `scripts/clean`. Report what landed,
   the gate summary with log paths, and the next milestone.
