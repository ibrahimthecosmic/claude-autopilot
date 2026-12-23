# Roadmap

Milestones in build order. Each is one meaningful increment with an exit
gate a command can check. Its tasks live in `plans/milestones/M<n>-<slug>.md`,
created when it opens (`milestone` skill); only the open one is read.
Contract: `specs/autopilot.md`; M6 also `specs/accounts.md`.

| M | Goal | Specs | Exit gate | Status |
| - | ---- | ----- | --------- | ------ |
| M1 | Pass-through wrapper, and the three probes the design rests on | autopilot "Real binary and pass-through" | pty tests with a fake claude green; live: `claude-autopilot` in a real terminal runs Claude Code normally (resize, Ctrl-C, exit code); probe results recorded as D-entries: how a typed `/compact` submits, whether `--settings` hooks merge with project hooks, whether a `--settings` status line overrides the user's | Done |
| M2 | Control socket, hooks, status line pass-through, planner skeleton, log | autopilot "Processes and channels", "Hooks and status line", "Planner" | e2e: a fake claude calling the hook and status line commands drives the planner's turn state; live: the user's status line looks unchanged; `claude-autopilot status` shows the snapshot; probe: a sandboxed Bash reaches the socket (D11) | Done |
| M3 | Compaction: requests, context notice, continue, wait conditions; agentic-workflow integration | autopilot "Requests", "Notices", "Compaction flow" | e2e with fake claude; live: one real early compaction ends with Claude continuing from its handoff, and one `--then wait` woken by a pid exit | Done |
| M4 | Usage limits: quota notices, account check, cswap switch, reset waits, rate-limit fallback | autopilot "Account check", "Limit hit without a handoff" | e2e with a fake cswap covering every branch; live: a real `cswap switch` mid-session takes effect on the next message; probe: `StopFailure(rate_limit)` fires with `autoContinueAtUsageLimit: false` (D11) | Done (rate-limit probe deferred, D19) |
| M5 | Poweroff, install, release | autopilot "Poweroff", "Configuration" | `request poweroff` reports logind's answer; README install steps work from a clean shell (installer and release workflow exist since D12) | Done (B4 answered live at M6) |
| M6 | Account policy: excluded and ranked accounts, thresholds per account, switch-back, the accounts screen | accounts (all); autopilot "Limits", "Notices", "Configuration" as `specs/accounts.md` lists | `scripts/check --all` green with every `specs/accounts.md` Acceptance test; probe: inotify events for a rename and an in-place write recorded in the spec; live (with the user's go-ahead): `scripts/live-check switch-back` returns to rank 1 after a compaction | Done |
| M7 | A weekly threshold apart from the 5-hour one: `QUOTA_WEEKLY_WARN_AT`, `weekly=N` in the policy file, on the accounts screen | accounts "The policy file", "The accounts screen"; autopilot "Notices", "Configuration" | `scripts/check --all` green with the new Acceptance tests | Done |
| M8 | Sessions compact before any of them switches the account; each learns of another's switch | switching (all); autopilot "Limits", "Requests" | `scripts/check --all` green with every `specs/switching.md` Acceptance test; live (with the user's go-ahead): two wrapped sessions, one switch | In progress |
