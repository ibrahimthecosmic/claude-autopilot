---
name: interview
description: Interview the user before work starts, so no material decision is left implicit — for a task (ends in a restated plan and a go-ahead) or for a spec (ends in a written spec). Use when the user says "interview me", "ask me first", "let's spec this", "help me specify", or when a request has real ambiguity about scope, approach or acceptance that the repo cannot answer.
---

# Interview

Use the agent's question tool when there is one (Claude Code:
`AskUserQuestion`; Codex: `request_user_input`), else ask in chat and wait.

1. **Read first.** The relevant code, specs, decisions and backlog items.
   Never ask what the repo already answers.
2. **Ask in focused batches** of 1–4 questions, across several rounds. Cover
   what applies: scope (explicitly in and out), approach, edge cases and
   failure modes, trade-offs, constraints (compatibility, performance,
   dependencies), acceptance (how we will know it works), and every
   assumption you would otherwise make silently.
3. **Every question earns its place.** For a real choice, give 2–4 options
   with their trade-offs and say which you recommend and why; the user
   decides. No surface-level confirmations.
4. **Stop** when the remaining questions would be speculative, the user says
   to proceed, or no material decision is left implicit.
5. **Finish**:
   - *Task*: restate the plan in a few sentences (scope, approach, how it
     will be verified) and get a go-ahead. Then work.
   - *Spec*: write it with the `spec` skill. Record each decision in the
     spec's Decisions section, and the ones that cross specs in
     `plans/decisions.md`. Decisions you made yourself while writing are
     marked "(proposed)" for the user to review.
