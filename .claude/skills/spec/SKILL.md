---
name: spec
description: Write, change or review a spec in specs/ — template, invariants, glossary, single sources of truth, status transitions and an adversarial review before a spec is Accepted. Use for any edit to specs/*.md, when a design decision is made, when a new area needs specifying before code, or when implementation finds a spec wrong or silent.
---

# Spec

Index and rules: `specs/README.md` (invariants, glossary, single sources of
truth, statuses). Template: `specs/TEMPLATE.md`.

## Writing or changing

1. Read `specs/README.md` and the sections the change touches, including the
   target spec's Interactions. Unclear requirements: `interview` skill first.
2. Follow the template. Dense and precise: name types, states and limits;
   every bound is a number; every failure says what happens. No filler.
3. One spec per **area**, not per feature; split a spec past ~1,000 lines.
4. A fact that is another spec's single source of truth is referenced
   (`specs/x.md "Section"`), never restated.
5. New terms go in the glossary, and the code uses the same words.
6. Each Acceptance item names the test that proves it. A performance claim
   names its benchmark; a security control names its test.
7. The header's `Code:` line names the crates or modules that implement it,
   and those modules' headers cite the spec back.
8. A claim in Interactions about an external tool's behaviour (Claude
   Code, cswap, the OS) names the probe that showed it and the version
   probed, or says "unverified"; an unverified claim the design builds on
   gets a probe task at milestone open, before the code that relies on it.
9. A decision that crosses specs goes in `plans/decisions.md`, and in the
   README's single-sources table if it creates one.
10. `scripts/check-agent-docs` (paths, cited sections, index).

## Review before Accepted

An adversarial pass whose only job is to break the spec (a subagent is
appropriate for a large spec; give it the spec, not your conclusions):

- every invariant: a sequence of events that violates it;
- every "cannot", "never" and "always": the case that makes it false;
- every buffer, queue and retry: what bounds it;
- concurrency: every race between two steps the spec orders;
- contradictions with another spec's single source of truth;
- an Acceptance item with no test, a claim with no measure.

Each finding becomes a spec fix or a backlog item. Then set Accepted in the
README index (a spec's status has no other home).

## Statuses

Draft → Accepted (reviewed, questions resolved; code may start) →
Implemented (shipped; *Built:* notes record where the build settled a
detail differently) → Superseded (names its successor). An Implemented
spec's contract changes only in the same commit as the code.
