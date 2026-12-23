# claude-autopilot

Run an interactive Claude Code session unattended — overnight, say — without
anyone at the keyboard to run `/compact`, switch accounts or wait out a usage
limit.

> **Status: in development.** `claude-autopilot` runs Claude Code under a
> pty and passes everything through (keys, output, resize, Ctrl-C, exit
> code). Hooks and your own status line report to it, and
> `claude-autopilot status` shows the session's state, context and usage
> windows. It compacts on request: Claude asks with
> `claude-autopilot request compact`, the wrapper types `/compact` when
> Claude is idle, hands the compaction Claude's instructions and types
> "continue" afterwards, or with `--then wait` waits for a process to exit,
> a file to appear or a timeout. Past the handoff threshold it tells Claude
> to hand off. Near a usage limit it compacts, then switches to an
> account with quota left (`cswap switch`), answering Claude Code's
> "session belongs to another account" prompt after a switch it or another wrapped session made, or
> waits for the reset. Started with poweroff allowed, it powers the machine
> off when Claude asks, once Claude's last turn has ended and nothing is
> left running. Ctrl-Z and `fg` suspend and resume the session as with
> plain `claude`. The design is in [specs/autopilot.md](specs/autopilot.md) and the
> build order in [plans/roadmap.md](plans/roadmap.md).

## What it does

`claude-autopilot` is aliased as `claude`. It starts the real `claude` with
all your arguments under a pseudo-terminal and passes everything through:
keys, output, window size, signals, exit code. Plain `claude` and
`claude-autopilot` look and behave the same. On top of that it does what you
would otherwise do by hand:

| Situation | What happens |
| --------- | ------------ |
| The context passes the handoff threshold (default 350k tokens) | Claude is told; it writes its handoff and gives the wrapper its compaction instructions; the wrapper types `/compact`, the instructions reach the compaction through a hook, and the wrapper types "continue" afterwards. |
| A task ended and the context is large | Claude asks for a compaction itself; same as above. |
| The 5-hour or weekly limit is close (default 90%) | Claude is told, hands off and asks for compaction; after it the wrapper switches to an account with quota left (`cswap switch`) and continues. No account left: it switches to the one that resets first and waits for the reset. |
| The limit is hit before Claude could hand off | The wrapper switches account (or waits), then compacts, then continues. |
| A process will run for hours (a quality lane, a benchmark) | Claude asks for compaction *without* continue: the session waits with a small context instead of re-reading a large one whose cache expired. Claude's own watcher wakes it, or the wrapper does when the process exits. |
| The work is done | Nothing: the session stays as it is. |
| You started the session with poweroff allowed and asked for it | The wrapper powers the machine off a minute after Claude's last turn ends, if nothing is still running. |

The wrapper never types while Claude is working or within 30 seconds of a
key you pressed, and logs every action before taking it.

## Requirements

- Linux.
- Claude Code with a Pro, Max or Ultra login (the usage figures come from
  the status line data those plans get).
- [cswap](https://github.com/ibrahimthecosmic/cswap) with your accounts added,
  for account switching. Without it everything else still works, and a usage
  limit means waiting for the reset.

## Install

Linux (x86_64):

```sh
curl -fsSL https://raw.githubusercontent.com/ibrahimthecosmic/claude-autopilot/main/install.sh | sh
```

It drops a single binary at `~/.local/bin/claude-autopilot`, and takes
`CLAUDE_AUTOPILOT_INSTALL_DIR` and `CLAUDE_AUTOPILOT_VERSION` (a tag such as
`v0.1.0`) to override either. The build is statically linked against musl,
so it has no glibc floor. Run the same line again to update.

From source (Rust 1.96 or newer):

```sh
cargo install --git https://github.com/ibrahimthecosmic/claude-autopilot --locked claude-autopilot
```

Then make `claude` mean the wrapper, in `~/.bashrc` or `~/.zshrc`:

```sh
alias claude=claude-autopilot
```

The wrapper finds the real `claude` on your `PATH` (skipping itself), or
uses `CLAUDE_AUTOPILOT_CLAUDE=/path/to/claude`. `CLAUDE_AUTOPILOT=off claude`
runs plain Claude Code for one session; `\claude` bypasses the alias.

## Use

Start Claude Code as usual and give it the work:

```sh
claude
```

> Finish M3 tonight. Compact when you need to; power off when done.

Nothing else is needed (poweroff also needs the opt-in below). The session tells Claude, at start, that it runs
under autopilot and how to ask for things. Non-interactive runs
(`claude -p …`, `claude --version`, `claude mcp …`) go straight to the real
binary.

**What Claude runs** (you can run them too, from the session's shell):

```sh
claude-autopilot request compact --file .tmp/compact.txt            # compact, then continue
claude-autopilot request compact --then wait --wait-pid 12345 < f   # compact, wake when 12345 exits
claude-autopilot request poweroff                                  # power off after the last turn
claude-autopilot request cancel                                    # drop pending requests
claude-autopilot status                                            # state, usage figures, log path
```

**Watching it.** Each wrapper writes a log to
`~/.local/state/claude-autopilot/`: one line per event and action, with the
account used. `claude-autopilot status` prints its path.

**Poweroff** must be allowed when you start the session, so that nothing
Claude reads overnight can talk it into one:

```sh
CLAUDE_AUTOPILOT_POWEROFF=1 claude      # or: claude-autopilot --allow-poweroff
```

`CLAUDE_AUTOPILOT_POWEROFF` counts only in the environment, never in the
configuration file: the opt-in is for one launch. It also needs logind to
allow a poweroff without a password (normal for a local login; often not
over SSH). `request poweroff` asks logind and says so up front if either
is missing. After it, the countdown (`POWEROFF_DELAY`) starts each time
the session goes idle with nothing pending; any turn or key stops it
until the next idle. `claude-autopilot request cancel` drops it.

**Several sessions.** An account switch moves every session you have open.
Wrapped sessions therefore get ready first: one that is working or idle with
a large context is asked to write its handoff and compact, for at most 10
minutes, then one of them switches and all go on. A session you typed in
during the last 10 minutes is left alone, and so is one idle for over an
hour. `claude-autopilot request cancel` takes a session out of it. Claude
Code sessions started without the wrapper are moved as they are.

**Accounts.** By default every cswap account is alike: at the limit the
wrapper moves to the one with the most quota left. To keep an account off
limits, set an order, or give an account its own threshold (one for
both windows, or the weekly one apart), run

```sh
claude-autopilot accounts          # or: claude accounts
```

a full-screen list of your cswap accounts with their usage: ↑/↓ select,
`K`/`J` (or Shift-↑/↓) reorder, `p` rank or unrank, `x` exclude or
include, `t` this account's threshold, `w` its weekly threshold, `T` /
`W` the defaults, `s` save, `q` quit. Ranked accounts are used first, in order; after a
compaction the wrapper moves back up to a higher-ranked account once it
has reset. An excluded account is never switched to. Running sessions
pick up a save at their next account check, without a restart.
`claude-autopilot accounts --list` prints the same as text. The file it
writes, `~/.config/claude-autopilot/accounts`, can be edited by hand
(format: [specs/accounts.md](specs/accounts.md#the-policy-file)); a file
with a mistake is rejected whole and running sessions keep the last valid
one.

## Configuration

Environment variables, or `KEY=value` lines in
`~/.config/claude-autopilot/config`:

| Key | Default | |
| --- | ------- | - |
| `HANDOFF_AT` | `350k` (or the project's `.claude/aw/config`) | context size that triggers the handoff notice; tokens or a percent of `CONTEXT_WINDOW` |
| `CONTEXT_WINDOW` | `1000000` | |
| `QUOTA_WARN_AT` | `90` | percent of a usage window that triggers the notice and the switch; `claude-autopilot accounts` can set one per account |
| `QUOTA_WEEKLY_WARN_AT` | `QUOTA_WARN_AT` | the same for the weekly (7-day) window only, e.g. `QUOTA_WARN_AT=80` with `QUOTA_WEEKLY_WARN_AT=95` |
| `RESET_MARGIN` | `5m` | wait this long past a reset |
| `IDLE_GUARD` | `30s` | never type within this long after your last key |
| `POWEROFF_DELAY` | `60s` | wait after the last turn |
| `CLAUDE_AUTOPILOT_POWEROFF` | unset | `1` allows poweroff requests for this session (environment only) |
| `CSWAP` | `cswap` | the cswap binary |

Full list and meaning: [specs/autopilot.md "Configuration"](specs/autopilot.md#configuration).

## How it works

Claude Code offers no way for Claude, or any other process, to run
`/compact` in a running session; only typing into its terminal does. So the
wrapper owns the terminal, and talks to the session through:

- **Hooks** (added for the session with `--settings`): they tell the wrapper
  when a turn starts and ends, when compaction starts (the hook's output
  becomes the compaction instructions) and ends, and when a turn failed on
  a usage limit. They also deliver the wrapper's notices to Claude.
- **The status line**: the wrapper's status line command forwards Claude
  Code's status data (usage percentages, reset times, context size) and then
  runs your own status line unchanged. That is how it knows the quota
  without calling any API.
- **A Unix socket** that the hooks, the status line and Claude's requests
  use.

Compaction happens on the old account before a switch, because the prompt
cache belongs to the account. Design and reasons: [specs/autopilot.md](specs/autopilot.md),
[plans/decisions.md](plans/decisions.md).

## Development

This repository uses the agentic-workflow
layout: `AGENTS.md` for agents, `specs/` for the contract, `plans/` for the
roadmap, state and decisions.

```sh
scripts/check          # fmt, clippy, tests of changed crates
scripts/check --all    # the whole workspace, docs, cargo deny
```

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE),
at your option.
