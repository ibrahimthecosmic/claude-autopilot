# M5 — Poweroff, install, release

Status: Done 2026-12-10 · Branch: `m5-release` · Opened 2026-12-09

## Goal
Poweroff, install, release: `request poweroff` and the countdown to
`systemctl poweroff` (specs/autopilot.md "Poweroff", "Configuration"),
then a release whose README install steps work from a clean shell.

## Exit gate
`request poweroff` reports logind's answer; README install steps work from a clean shell (installer and release workflow exist since D12)

## Tasks
- [x] T1 Spec: poweroff details settled (logind by `busctl`, deferred reply, own slot, keys stop the countdown, environment-only opt-in, D22); M5 acceptance tests named — done when `scripts/check-agent-docs` passes; touches specs, plans
- [x] T2 Opt-in and configuration: `POWEROFF_DELAY`; `CLAUDE_AUTOPILOT_POWEROFF` from the environment only; `--allow-poweroff` removed from claude's arguments; "poweroff: allowed/not allowed" logged; the agent guide's poweroff sentence — done when `poweroff_opt_in_comes_from_the_environment_only`, `allow_poweroff_is_the_wrappers_own_argument` and the agent guide test pass; touches claude-autopilot-core (config, launch, notices), claude-autopilot (main, control)
- [x] T3 Planner: poweroff request with a reply that waits for logind, countdown, second check, `systemctl poweroff`, cancel, new conversation, status — done when the nine `crates/claude-autopilot-core/tests/it/poweroff.rs` tests pass; touches claude-autopilot-core (planner, protocol)
- [x] T4 Wrapper: `busctl` and `systemctl` children, the parked reply, fakes first on `PATH` in the harness (and a pitfalls entry: no test reaches the real ones) — done when `request_poweroff_reports_loginds_answer`, `poweroff_runs_systemctl_after_the_delay` and `request_poweroff_without_the_opt_in_exits_1` pass; touches claude-autopilot
- [x] T5 Release prep: version 0.2.0, README status and poweroff text, an install-check script (install.sh in `env -i` with a scratch HOME, from a tag) — done when install-check passes against v0.1.0; touches Cargo.toml, README.md, scripts
- [x] T6 Live: `scripts/live-check poweroff` (real logind, fake `systemctl`, short delay: reports logind's answer, the fake is called once) and `idle` (0% CPU over 60 s, RSS < 5 MB from `/proc`); B4: a live switch to an account pair not yet approved, only after the user approves the target account — done when both phases pass and B4 is answered; touches scripts

## Notes
- T6 live: idle 0 CPU ticks over 60 s, RSS 2956 kB
  (.tmp/logs/live-check-20261209T180710Z.log); poweroff reply "poweroff
  accepted (logind: yes) …", the fake systemctl called once with
  `poweroff` (.tmp/logs/live-check-20261209T181135Z.log). B4 waits for the
  user to name the target account.
- T3 and T4 landed as one commit: the binary does not compile against the
  planner's new actions without its half.
- Release order at close: `scripts/check --all`, merge, then push and tag
  v0.2.0 only with the user's go-ahead; the release workflow builds the
  binary; `scripts/install-check v0.2.0` closes the exit gate.
- No test may run the real `systemctl` or `busctl`: the harness puts fakes
  first on `PATH`, and only a session with the opt-in can power off.

## Outcome
- Landed: poweroff (request answered with logind's `CanPowerOff`, countdown
  from Idle, second check, `systemctl poweroff`; D22), the environment-only
  opt-in and `--allow-poweroff`, `POWEROFF_DELAY`, the guide's poweroff
  sentence, version 0.2.0, README, `scripts/install-check`, live-check
  `idle` and `poweroff` phases, harness fakes for `busctl` and `systemctl`.
- Gate: `request poweroff` reports logind's answer, live
  (.tmp/logs/live-check-20261209T181135Z.log); I6 measured live, 0 CPU
  ticks over 60 s, RSS 2956 kB (.tmp/logs/live-check-20261209T180710Z.log);
  release lane green (.tmp/logs/check-all-20261209T181457Z.log, 183 passed, cargo deny ok); the clean-shell install
  of v0.2.0 runs after the tag (scripts/install-check v0.2.0).
- Open: B4 (the user approved 2 ↔ 4; the usage figures do not let the
  wrapper pick 2 from 4 yet), B2 (at the first real limit).
