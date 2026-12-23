# AGENTS.md

Working guide for Claude Code and Codex: rules and pointers only. Procedures
live in skills (`.claude/skills/`, the same files Codex sees at
`.agents/skills/`) and load when needed. Budget: 200 lines (checked).

## What this is

**claude-autopilot** — a wrapper, aliased as `claude`, that runs an interactive
Claude Code session unattended (overnight). It owns the terminal through a
pty, so it can do what only a person at the keyboard can: type `/compact`
(the instructions come from Claude, through a `PreCompact` hook), switch
accounts with `cswap` before a usage limit, wait for a limit reset or a long
process, and power off. Quota figures come from the status line, never from
polling an API. Linux only. Contract: `specs/autopilot.md`.

## Where things are

| Need | Look at |
| ---- | ------- |
| What to do now | `plans/state.md` (printed at session start by `scripts/orient`) |
| The open milestone's tasks | the `plans/milestones/` file that `plans/state.md` names |
| The contract of an area | `specs/README.md` (index, invariants, glossary), then one spec |
| Where the code for X is | "Finding code" below |
| Why something is the way it is | `plans/decisions.md`, `git log --grep`, `plans/archive/` (grep them, never read whole) |
| Known traps and failure signatures | the `pitfalls` skill |
| Open problems and ideas | `plans/backlog.md` |

## Non-negotiables

Invariants of this project, numbered so specs and commits can cite them
(full text in `specs/README.md` "Invariants"). A choice that would violate
one is a bug in the choice.

- **I1 —** Transparent: plain `claude` behaviour when no action is due.
- **I2 —** Never types while Claude works or within `IDLE_GUARD` of a keystroke.
- **I3 —** Each request acts once; every typed input and external action is logged first.
- **I4 —** No quota polling: status line figures; `cswap list` only to choose an account.
- **I5 —** Fail safe: when unsure, do nothing and log; poweroff only on request.
- **I6 —** Light: event-driven, no idle CPU, RSS under 5 MB.

## Ground rules

- **Spec before code.** A new area gets a spec before code; a change in
  observable behaviour changes its spec in the same commit. When the code
  shows a spec is wrong or silent: stop, fix the spec (`spec` skill), log
  the decision, continue.
- **Tests are evidence, not obstacles.** Never weaken, delete or skip a test
  or an assertion to get green. `#[ignore]` only with a backlog number in
  the reason. A failing run is reported from its log, never summarized as
  passing.
- **Verify, don't assume.** A claim about a library, a protocol or the OS
  gets a probe or a test, not a recollection.
- **Dependencies are decisions.** A new crate needs a reason in the commit
  and must pass `cargo deny`. Prefer std and what is already used.
- **Comments say why**, never history: no milestone or backlog numbers or
  task narration in code (they go in the commit message). A comment about
  the past must stop a plausible future edit.
- **One home per fact.** Write a fact once, where it belongs (table below),
  and point to it elsewhere. A copy drifts.
- **Stop and ask the user before:** changing an invariant or a public
  contract; dropping or deferring agreed scope; adding a heavy dependency;
  pushing, tagging, releasing, or any other outward-facing action.
- **No secrets or machine facts in tracked files.** Hosts, ports, accounts
  and paths of this machine go in `CLAUDE.local.md` or `.tmp/` (untracked).

## Finding code

Cheapest first; stop as soon as you know.

1. `scripts/map -g <term>`: modules whose header or path matches, one line
   each. `scripts/map` lists the crates; `scripts/map <crate>` its modules.
2. The glossary in `specs/README.md` gives the name the code uses.
3. LSP (rust-analyzer): definition, references, workspace symbols. Trace
   calls with it, not by reading files.
4. `grep -rn '<precise identifier>'` over the source tree.
5. Why it is so: `git log -S '<identifier>' --oneline`,
   `git log --grep 'B<n>'`, `grep -n '<term>' plans/decisions.md`.

Read the module and the one spec section its header cites, not whole specs
or directories. If you had to search for something the map did not show,
fix that module's header so the next search takes one step.

## Commands

Run long or noisy commands through `scripts/logged <name> <cmd…>`: the
full output goes to `.tmp/logs/<name>-latest.log` and you get one summary
line. Never pipe a build or test through `head`/`tail` (the hook refuses);
grep the log instead. Long runs: Claude Code uses `run_in_background` and
waits for the notification; never poll.

| Command | Use |
| ------- | --- |
| `scripts/check` | Task lane: docs, fmt, clippy and tests of the crates changed since `main`. After every task. |
| `scripts/check -p <crate>` | The same for named crates. |
| `scripts/check --all` | Release lane: the whole workspace, docs, `cargo deny`. Before a merge to `main` or a tag. |
| `scripts/live-check` | A real Claude Code session under the wrapper (your login, a few small turns): compaction and wait end to end; `cancel` a cancelled compaction; `--warn-at N switch` a real account switch, `switch-back` a return up the ranks, `--warn-at N two` a switch with a second session (all three move every session: ask). Milestone live checks. |
| `scripts/install-check [TAG]` | The README's install steps from a clean shell (`env -i`, scratch HOME), against a release: before announcing one. |
| `scripts/orient` | Branch, state, handoff, open milestone, backlog: session orientation. |
| `scripts/map` | Where code lives (above). |
| `scripts/clean` | Old logs and handoffs; `--target` also runs `cargo clean`. |

## How work lands

- **Small items** (one commit): on `main` directly, after `scripts/check`.
- **Milestones**: a branch `m<n>-<slug>`, a commit at each green task,
  `scripts/check --all` once at the end, `git merge --no-ff`, delete the
  branch. Procedure: `milestone` skill.
- **Two lanes, no check loops.** Each task runs only its own crates'
  checks. The release lane runs once, after every fix is in. Expensive
  runs (coverage, mutants, fuzz, benches), if the project has them, run
  after a merge and file findings as backlog items. Never start an
  expensive run while edits are still coming. Before any run, say what you
  expect it to find and roughly how long it takes; if a cheaper check
  answers the question, run that instead.
- **CI minutes are scarce** (GitHub Free: private repositories have a
  monthly Actions quota). The local lanes are the gate; CI is a backstop.
  Keep one minimal workflow: push to `main` only (no `pull_request`),
  `paths-ignore` for docs and plans, `concurrency` with
  `cancel-in-progress`, `timeout-minutes`, one Linux job, no matrix, no
  schedule; release builds only on a tag. Never push to see whether CI
  passes: run the lane locally first. Adding a job, a trigger or an OS is a
  decision for the user.
- **Commits**: subject `<area>: <what>`; the body says why, and ends with
  `Verified: <the command run, or the log>`. Reference `B<n>`/`M<n>` here,
  not in code.

## Sessions and memory

- Claude Code gets `scripts/orient --brief` at session start (hook); Codex
  runs `scripts/orient` first. With work in flight, use the `session-start` skill.
- Do as many tasks per session as fit under the handoff threshold
  (`HANDOFF_AT` in `.claude/aw/config`; Claude Code's context-watch hook
  says when it is passed). Past it with work left, the `handoff` skill
  writes `.tmp/handoff.md` and gives the user a `/compact` line.
- **Lessons.** When the user corrects something that will recur, propose a
  rule and its home, most enforceable first: a hook or check; a skill step;
  the `pitfalls` skill; this file only if it governs every task. The reason
  goes in `plans/decisions.md`. Claude's auto-memory holds the user's
  personal preferences only, never facts about this project.

| Kind of fact | Its home |
| ------------ | -------- |
| Behaviour, contracts | `specs/` |
| Why a choice was made | `plans/decisions.md` and the commit message |
| What is true now | `plans/state.md` |
| Where code is | module headers (`//!`), read by `scripts/map` |
| A procedure | a skill |
| A trap, a failure signature | the `pitfalls` skill |
| A rule a machine can check | a hook, `scripts/check-agent-docs`, a lint, a test |

## Agents and identity

Claude Code orchestrates and may delegate one bounded task at a time to
Codex (`codex` skill). Each agent's commits end with its own
`Co-Authored-By` trailer. Codex marks entries it writes in `plans/` with
`(Codex)`, does not start other agents, and when the prompt starts with
`Delegated by Claude Code` follows that prompt's scope and process rules.

## Rust conventions

- Every `.rs` file under `crates/*/src` starts with a `//!` header (unit
  test modules excepted). Its first sentence says what the module owns, in
  glossary terms: `scripts/map` prints that sentence. Add `//! Spec: specs/<file>.md "<Section>"` where one
  applies. Checked by `scripts/check-agent-docs`.
- Keep the core pure: `claude-autopilot-core` (and any crate added beside it) does
  no I/O and depends on no async runtime; the binary crate wires I/O to
  it. Pure code is cheap to test and to reason about.
- No `unsafe` (workspace lint, deny), except the pty spawn's `pre_exec`
  (D7); a new exception is a decision for the user. No `unwrap` outside tests: `expect` with
  the invariant that makes it safe, or return the error.
- Errors: an error enum per library crate, `Display` and `Error` written
  by hand (no `thiserror`: D14); `anyhow` only in binaries.
- Tests: unit tests next to the code (`#[cfg(test)] mod tests`). Each crate
  has one integration-test binary, `crates/<crate>/tests/it/main.rs`, with
  one module per area. A behaviour in a spec's Acceptance section names its test.
- Files over ~800 lines get split along the module's seams: smaller files
  are cheaper to read.
