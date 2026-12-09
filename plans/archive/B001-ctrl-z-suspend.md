# B1 — Ctrl-Z does not suspend a wrapped session

Type: gap (I1) · Added 2026-12-09 · Closed 2026-12-10 (landed)

**Item.** Under the wrapper the session leads its own session; its parent (the
wrapper) is in another, so Linux treats its process group as orphaned and
ignores SIGTSTP (only SIGSTOP stops it), the same as under tmux. Plain
`claude` suspends on Ctrl-Z, so this is a gap in I1.
**Candidate fix:** a session-leader helper: the wrapper starts
`claude-autopilot __leader` on the pty (setsid, TIOCSCTTY, the existing
`pre_exec`); the helper spawns claude with `process_group(0)` and gives it
the foreground (`tcsetpgrp`), so claude's group has a parent in its session.
On claude stopping, the helper stops itself with SIGSTOP; the wrapper sees
it stopped, restores the terminal and stops itself; on SIGCONT the chain
reverses. Cost: one extra small process per session. Test:
`passthrough::ctrl_z_leaves_the_session_running` becomes a suspend/resume test.

**Resolution.** The candidate fix, as designed: the wrapper runs this binary as `claude-autopilot-leader` (`argv[0]`, so no argument of claude's can collide) on the pty; it spawns claude in its own foreground process group and relays stops and continues (`crates/claude-autopilot/src/leader.rs`; spec `specs/autopilot.md` "Real binary and pass-through"). A scratch prototype showed Claude Code 2.1.340 stops under a leader and not under the old layout. The test found that raw mode entered with `TCSAFLUSH` dropped keys typed just after `fg`: entry now drains (`TCSADRAIN`). Test: `passthrough::ctrl_z_suspends_the_session_and_fg_resumes_it`; the idle live check now measures the leader too (fake claude: 2.5 MB RSS, 144 kB private, no idle CPU). Decision D24. Commit: this commit.
