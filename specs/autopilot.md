# Autopilot

Milestone: M1–M5 · Code: `crates/claude-autopilot` (wrapper, I/O),
`crates/claude-autopilot-core` (the planner)

## Overview

`claude-autopilot` runs an interactive Claude Code session unattended, for
example overnight. It is aliased as `claude`: it starts the real `claude`
under a pseudo-terminal with every argument, and passes keys, output,
resizes, signals and the exit code through, so the session behaves as
plain `claude` does. Around that it does the things a person at the
keyboard would otherwise have to do:

1. **Compaction with instructions.** When the context passes the handoff
   threshold, or when Claude asks for it, Claude writes its handoff and
   hands the wrapper its compaction instructions; the wrapper types
   `/compact`, a hook supplies the instructions, and after compaction the
   wrapper types a continue message.
2. **Usage limits.** Before the 5-hour or weekly limit of the current
   account runs out, the wrapper tells Claude; Claude writes its handoff
   and asks for compaction; the wrapper compacts, switches to an account
   with quota left (`cswap switch`) and continues. With no account left it
   switches to the one that resets soonest and waits for the reset.
3. **Long processes.** Before waiting hours on a process (pglive's quality
   lane), Claude asks for compaction *without* continue: the session waits
   with a small context, so waking up does not re-read a large context
   whose prompt cache has expired.
4. **Power off.** When the session was started with poweroff allowed and
   the user asked for it, Claude asks the wrapper to power the machine off
   once its last turn has ended.

Claude cannot run `/compact` itself (built-in commands other than a few are
not reachable through the Skill tool), and no other process can send a
command into a running session (cross-session messages arrive as plain
text). Typing into the terminal is the only unattended route, so the
wrapper owns the terminal.

## Goals and non-goals

- Goal: an overnight session needs nobody at the keyboard for compaction,
  account switching, limit waits, long-process waits or poweroff.
- Goal: indistinguishable from plain `claude` when no autopilot action is
  due (I1).
- Goal: light: event-driven, no CPU while idle, a few MB of memory (I6).
- Goal: works in any project; projects from agentic-workflow get extra
  integration (handoff skill, context-watch).
- Non-goal: Windows and macOS (Linux only: pidfd, inotify, systemd).
- Non-goal: calling Anthropic APIs, or managing accounts itself (that is
  cswap's job; the wrapper calls `cswap`).
- Non-goal: deciding *what* to keep in a compaction: Claude writes the
  instructions; the wrapper only carries them.
- Non-goal: driving several sessions at once from one wrapper.

## Design

### Processes and channels

```
terminal ⇄ wrapper (claude-autopilot) ⇄ pty ⇄ leader ─ claude (real binary)
                 ▲  control socket                 │ hooks, status line,
                 └──────────────────────────────────┘ Bash tool (requests)
```

- **Wrapper**: the long-lived process. Owns the pty master, the user's
  terminal (raw mode) and the **control socket**. Runs the planner.
- **Leader**: this binary again, run by the wrapper as
  `claude-autopilot-leader` (its `argv[0]`, never an argument: those are
  claude's). It leads a new session whose controlling terminal is the pty
  slave and runs the session as its only child; it does nothing else (no
  socket, no log, no settings). It exists so that Ctrl-Z works: see
  "Real binary and pass-through".
- **Session**: the real `claude` process, child of the leader, in a
  process group of its own that is the pty's foreground group.
- **Runtime directory**: `$XDG_RUNTIME_DIR/claude-autopilot/`, else
  `/tmp/claude-autopilot-<uid>/`; created 0700 and refused (wrapper runs as
  plain pass-through, logged) if it exists with another owner or mode.
- **Control socket**: `<runtime dir>/<wrapper pid>.sock`, mode 0600. A file
  of that name left by a dead process is unlinked at start, and the
  wrapper unlinks its own on exit. Its path is
  exported to the session as `CLAUDE_AUTOPILOT_SOCK`, so hooks, the status
  line and Claude's Bash tool inherit it.
- **Protocol**: one JSON line request, one JSON line reply, then close.
  Two message families, kept apart: `event` (hooks, status line) and
  `request` (Claude); the `request` CLI can only send requests. Each
  connection is read without blocking, with a 1 s deadline; the wrapper
  replies within 2 s. A client gives up after 3 s and degrades to a no-op
  (a hook never blocks Claude Code). A message line is at most 64 KiB:
  clients send only the fields the wrapper uses (a hook's `prompt` cut to
  4 KiB, with its full length; never a tool's input or output), and the
  wrapper closes a connection whose line is longer, logged. At most 16
  connections are open at once; more wait in the listen backlog. These
  bound the wrapper's memory (I6). Events carry `session_id`; events of
  another session (a nested `claude -p` inheriting the variable) are
  dropped.
- **Log**: `$XDG_STATE_HOME/claude-autopilot/<UTC start>-<pid>.log`
  (default `~/.local/state/…`): one line per event and action, written
  before an action is taken (I3). If the log cannot be written, no action
  is taken (pass-through continues). The first lines record the wrapper
  version, the Claude Code version (from the first snapshot), the
  settings in force and whether poweroff is allowed. `claude-autopilot
  status` prints the path.
- **Slow work off the loop**: `cswap`, `busctl` and `systemctl` run as child
  processes watched by the loop (pidfd), with a 30 s limit (2 s for `busctl`) after which they
  are killed and treated as failed. The loop never blocks on them.

### Real binary and pass-through

- The real binary is `CLAUDE_AUTOPILOT_CLAUDE` if set, else the first
  `claude` on `PATH` whose canonical path is not this executable. The
  session gets `CLAUDE_AUTOPILOT_CLAUDE` (the resolved path) and the nesting
  marker `CLAUDE_AUTOPILOT_ACTIVE=1`.
- **Client subcommands**: a first argument `hook`, `statusline`, `status`,
  `request` or `accounts` (`specs/accounts.md` "The accounts screen")
  runs that subcommand of this binary and never a session,
  whatever the terminal or the nesting marker (hooks run inside the
  session). The one exception is `CLAUDE_AUTOPILOT=off`, which always means
  plain claude. So with the alias, `claude status` is the wrapper's
  `status`, not a session with the one-word prompt "status"; `\claude
  status` or `CLAUDE_AUTOPILOT=off claude status` gives the session (D13).
  `hook` and `statusline` with a terminal on stdin print their usage and
  exit 2 instead of waiting for input.
- **Direct exec, no wrapper** (the rule: `claude-autopilot-core` `launch`),
  when any of: stdin or stdout is not a tty; an argument is `-p`, `--print`,
  `-v`, `--version`, `-h` or `--help`; the first argument is a Claude Code
  subcommand (the list lives in `launch::SUBCOMMANDS`); the nesting marker
  is set; `CLAUDE_AUTOPILOT=off`. On this path `CLAUDE_AUTOPILOT_SOCK` is
  removed from the environment.
- **Wrapped**: the wrapper puts one `--settings <file>` before the user's
  arguments; the file is `<runtime directory>/<pid>.settings.json`, mode
  0600, removed on exit (rule: `claude-autopilot-core` `settings`). It
  holds the wrapper's hooks (one group per event, no matcher, so every
  occurrence; `timeout` 10 s, a backstop behind the client's 3 s), its
  status line, `autoContinueAtUsageLimit: false` (the wrapper, not Claude
  Code, handles limits; see "Limits"; the docs scope this key to user and
  managed settings, so whether `--settings` sets it is the M2 probe) and
  the runtime directory in the sandbox's allowed Unix sockets
  (`sandbox.network.allowUnixSockets`; documented for macOS, and on Linux
  a sandboxed Bash reaches the socket with it, D15). If the user passed `--settings`
  (a path, relative to the cwd, or inline JSON starting with `{`; options
  end at `--`), the wrapper builds the file from a copy of theirs and
  drops their argument: their keys are kept, except that the wrapper's
  hook group is appended to each event's groups, `statusLine` is the
  wrapper's, `autoContinueAtUsageLimit` is `false`, and the runtime
  directory is appended to the socket list (a value of the wrong type
  under those keys is replaced). A user `--settings` that cannot be used
  (no value, given twice, unreadable, not a JSON object) leaves the
  arguments as given and installs nothing, logged: Claude Code reports a
  bad value itself, and the session runs as plain claude (I1, I5).
- **Terminal**: the user's terminal goes to raw mode for the session and
  is restored on every exit path (normal exit, signal, panic). The pty
  takes the terminal's size at start and on every `SIGWINCH`.
- **Signals**: `SIGHUP`, `SIGTERM` and `SIGINT` are forwarded to the
  session (through the leader). When the session exits, the wrapper restores the terminal and
  exits with the session's status (128 + signal for a killed session).
- **Ctrl-Z** suspends the session, as under plain claude. A process
  group whose parent is in another session is orphaned and Linux
  discards SIGTSTP for it, so claude must not be the wrapper's child: its
  parent is the leader, in the same session. The leader puts claude in a
  new process group, gives it the terminal (`tcsetpgrp`, while the
  leader's own group still holds it), and waits on it with `WUNTRACED`.
  When claude stops by SIGTSTP or SIGSTOP, the leader stops itself
  (SIGSTOP); the wrapper sees the leader stopped, restores the terminal
  and stops itself (SIGSTOP), and the shell has the terminal. On `fg`
  (SIGCONT) the wrapper re-enters raw mode, sends the pty the terminal's
  size and continues the leader, which continues claude's group. A stop
  by SIGTTIN or SIGTTOU (claude touched the terminal before it was
  foreground) is no suspend: the leader continues claude at once.
  Raw mode is entered without flushing input (`TCSADRAIN`), so keys
  typed just before the session starts or just after `fg` reach it; it
  is left with a flush (`TCSAFLUSH`), so unread raw input never reaches
  the shell.
- The leader forwards `SIGHUP`, `SIGTERM` and `SIGINT` to claude and
  exits with claude's status in the same form the wrapper reports
  (128 + signal for a killed claude), so the wrapper's status is
  claude's.

### Hooks and status line (installed through `--settings`)

All are client subcommands of the same binary: `claude-autopilot hook
<event>` and `claude-autopilot statusline`. In the `--settings` file each
command names the wrapper's canonical executable path, shell-quoted (hooks
run in a shell without the user's alias, and possibly another `PATH`).
Each reads Claude Code's JSON on stdin,
sends one event on the control socket and prints what the event needs.
Without `CLAUDE_AUTOPILOT_SOCK`, or when the socket fails, each prints
nothing and exits 0 (the status line still runs the user's command).
Events carrying `agent_id` (a subagent's tool calls) are forwarded with it
and never change the turn state or receive a notice.
What a hook prints comes back in the wrapper's reply to its event
(`{"ok":true,"print":<text>}`, built by the planner in the form the event
takes: plain text for `SessionStart` and `PreCompact`, the
`hookSpecificOutput.additionalContext` JSON for `UserPromptSubmit` and
`PostToolUse`, the decision JSON for `Stop`); the client writes it to
stdout unchanged. A reply without `print`, or none within 3 s, prints
nothing. A notice or instructions carried in a reply count as delivered
when the reply is written (the wrapper cannot see whether the client
printed them).

| Event | Tells the wrapper | Prints |
| ----- | ----------------- | ------ |
| `SessionStart` startup, resume, clear, compact, fork | session id, source | the **agent guide** (below); after `compact` also "Compacted by autopilot; read <handoff> first" when the request named one |
| `UserPromptSubmit` | turn started | a due message ("Compaction") and pending notices, as `additionalContext` |
| `PreToolUse`, `PostToolUse` | turn running | `PostToolUse`: a due message and pending notices, as `additionalContext` |
| `Stop` | turn may have ended; `stop_hook_active`, `background_tasks`, `session_crons` | when a notice is pending and `stop_hook_active` is false: `{"decision":"block","reason":<notice>}` |
| `StopFailure` | turn ended on an API error: `error`, `error_details` | nothing |
| `Notification` (`idle_prompt`) | the prompt has been idle about 60 s | nothing |
| `PreCompact` | compaction starting: `trigger`, `custom_instructions` | the instructions to use (see "Compaction") or nothing |
| `PostCompact` | compaction finished | nothing |

Built in stages: M2's hooks send their event and print nothing. M3 adds
the agent guide, the context and failure notices, `Stop` blocking, the
`PreCompact` instructions and the requests `compact` and `cancel`; the
quota notice comes with M4, `request poweroff` with M5 (until then it is
rejected: "poweroff is not available in this version", exit 1).

**Agent guide** (the poweroff sentence from M5):

> This session runs under claude-autopilot, which types for you when
> nobody is at the keyboard. To compact: write your handoff, then run
> `claude-autopilot request compact --file <instructions>` (or the
> instructions on stdin, at most 10,000 characters); the wrapper types
> /compact, hands Claude Code your instructions, then types a continue
> message. To wait for a long process with a small context, add
> `--then wait` and `--wait-pid <pid>` or `--wait-file <path>`.
> Poweroff is not allowed in this session. | Poweroff is allowed in this
> session: if the user asked for it, run `claude-autopilot request
> poweroff` once the work is done, and the machine powers off after your
> last turn. `claude-autopilot status` shows the wrapper's state.

**Status line**: `claude-autopilot statusline` reads its stdin to the end
(the JSON is the **snapshot**), hands it to a helper copy of itself
(`claude-autopilot statusline --send`, output discarded, so it never holds
Claude Code's pipe open) that sends it within the client's 3 s, then
replaces itself (`exec`) with the user's own status line command, whose
stdin holds the same bytes. So the wrapper never delays the status line,
and the command's stdout, stderr, exit status and signals are exactly its
own; nothing outlives it but the helper, for at most 3 s. A snapshot over
64 KiB is not sent (the command still runs). A shell that cannot start
prints nothing and exits 0. The command runs through the shell Claude Code
uses for a `statusLine` command (`sh -c`, D15), with the inherited cwd and
environment. Without a user command
the status line sends the snapshot itself and prints nothing.
The user's
`statusLine` (command and its other keys: `padding`, `refreshInterval`,
`hideVimModeIndicator`) is resolved at start from the settings Claude Code
would use, highest first: the user's own `--settings`, local project,
project, user (`settings.local.json` and `settings.json` under the launch
cwd's `.claude/`, then `settings.json` under `CLAUDE_CONFIG_DIR`, else
`~/.claude/`). The first source that sets `statusLine` decides; one that
is not `type: command` with a command runs nothing; a file that is
unreadable or not a JSON object is skipped; each logged.
A managed `statusLine` outranks the wrapper's: then no snapshot ever
arrives, which the wrapper logs once after the first turn;
its command goes to the session in `CLAUDE_AUTOPILOT_STATUSLINE`, the other
keys into the wrapper's `statusLine`. None → nothing printed.

Snapshot fields used, each validated (missing or ill-typed → that figure
is unknown, logged once, and decisions needing it are not taken):
`session_id`, `prompt_id`, `version`, `context_window.current_usage`
(input + cache read + cache creation tokens), `context_window_size`,
`rate_limits.five_hour|seven_day.{used_percentage, resets_at}`, `vim`.
`null` counts as unknown without a log line: right after a compaction
`context_window.current_usage` is `null` until the next request (D11).

### Turn state

The planner's view of the session, from events only:

- **Starting**: until the first `SessionStart`. Nothing is typed (a new
  folder's trust dialog comes first, its default is "No, exit": D11).
- **Busy**: on `UserPromptSubmit`, `PreToolUse`/`PostToolUse` without
  `agent_id`, or a snapshot whose `prompt_id` is known and differs from
  the last known one (a first `prompt_id` does not count: a resumed
  session can show its old one; nor does the first after a compaction
  ends, the `/compact`'s own, which the status line reports after
  `PostCompact` and `SessionStart(compact)`).
- **Settling**: on `Stop` the wrapper did not block, on `StopFailure`, on
  `Notification(idle_prompt)`, or on an Esc / Ctrl-C keystroke from the
  user while Busy. Any Busy event returns to Busy. After 3 s with no hook
  event: **Idle** (snapshots do not count: a `refreshInterval` would
  otherwise keep it Settling). A `Stop` the wrapper blocked keeps Busy.
- **Compacting**: from the moment the wrapper types `/compact` (or a
  `PreCompact` arrives) until `PostCompact` or `SessionStart(compact)`,
  whichever comes first (the other is ignored); at most 10 min, then a
  failed compaction (below). A `StopFailure` while Compacting also fails it.
  So does a `UserPromptSubmit` once `PreCompact` has arrived: Claude Code
  runs no prompt during a compaction and sends no event when the user
  cancels one (Esc, Ctrl-C), so the next prompt is the first sign of it.
  A typed compaction (the wrapper's or the user's) ends in Settling, so
  Idle follows 3 s later as after a turn; an automatic one returns to the
  state it interrupted.
- **Waiting**: Idle, with a wait condition, limit reset or poweroff delay
  pending.

A Busy state lasting more than 2 h is logged (no action).
`Stop.background_tasks` or `session_crons` non-empty is recorded: work is
still in flight even though the turn ended. A background task finishing
starts a turn of its own (`UserPromptSubmit` with a prompt beginning
`<task-notification>`, D11): Busy as any turn.

### Typing

The wrapper types only when all hold (I2): the state is Idle or Waiting;
no event arrived in the last 3 s; the user pressed no key for
`IDLE_GUARD`; the input line is clean; the session's Vim mode is off (the
snapshot has no `vim` key: D11; before the first snapshot it counts as
off, Claude Code's default). Otherwise it waits for the next change and
re-checks.

- **Keys** are the user's key and paste input: focus reports (`ESC [ I`,
  `ESC [ O`), mouse reports and terminal replies to queries (cursor
  position, device attributes) are passed through but do not count.
- **Input line**: dirty from the first user key after an Enter, a
  `UserPromptSubmit` or a clear; clean on those. Esc and Ctrl-C count:
  Claude Code puts a cancelled `/compact` back on the line. When it is dirty and
  everything else holds, the wrapper clears it with Ctrl-U (`0x15`, D11),
  then types; never Ctrl-C (a second press exits)
  or Esc Esc (opens rewind).
- **Typed text** is one line: control characters and newlines in it are
  replaced by spaces. The text is written, then after 500 ms `\r` (D11).
  A user key in those 500 ms: no `\r`; the text stays due and the line
  counts as dirty, so the next attempt clears it first.
  A typed message's `UserPromptSubmit` prompt must equal the text; a
  mismatch (a draft Ctrl-U did not fully clear) is logged with a failure
  notice. A typed `/compact` fires no `UserPromptSubmit`: its receipt is
  `PreCompact` (D11).
- **No blind retries** (I5): if a typed `/compact` gets no `PreCompact`
  within 60 s, or a typed message no `UserPromptSubmit` within 30 s, the
  wrapper logs it, queues a failure notice, drops the request, and
  returns to Idle. It never types it again; Claude or the user asks again
  (D16; a transcript check that could tell a lost keystroke from a slow
  one is B3).

### Requests (Claude → wrapper)

Claude runs these with its Bash tool. Each replies with one line saying
what will happen, or why not, and exits 0 when accepted, 1 when rejected,
3 when the wrapper cannot be reached (and 2 when not under autopilot at
all). There is **one pending request slot**: a new request replaces the
pending one, and the reply says so. Requests arriving while Compacting are
rejected. A request arriving while Idle starts its flow at once (after the
typing rules). Relative paths are relative to the CLI's own working
directory, as for any shell command; the CLI sends them absolute (D16).
Durations (`--timeout`, and the configuration's) are a number with `s`,
`m` or `h`, or a plain number of seconds.

- `request compact [--then continue|wait|stop] [--wait-pid N] [--wait-file
  PATH] [--timeout DUR] [--handoff PATH] (--file F | stdin)`: compact with
  the instructions in F (≤ 10,000 characters, Claude Code's cap for
  `PreCompact` output; longer → rejected). `--then continue` (default)
  types the continue message after compaction; `--then wait` does not; `--then stop`
  neither types nor waits (`specs/switching.md` "`--then stop`").
  `--wait-pid`/`--wait-file` require `--then wait`. `--wait-pid`: the CLI
  opens a pidfd for N at request time and passes it over the socket
  (`SCM_RIGHTS`), so pid reuse cannot fool the wait; N already gone →
  rejected. `--wait-file`: fires when PATH exists (immediately if it
  already does; created by rename counts; a missing parent directory →
  rejected). `--timeout` defaults to 12 h for any wait. `--handoff` names
  the file the continue message points to (default `.tmp/handoff.md` if it
  exists at request time, else none). Empty instructions → rejected;
  neither `--file` nor piped stdin (stdin a terminal) → usage, exit 2.
- `request poweroff`: power off once the work ends ("Poweroff"). Rejected
  at once unless the session was started with poweroff allowed
  (`CLAUDE_AUTOPILOT_POWEROFF=1` or `claude-autopilot --allow-poweroff`).
  Otherwise the wrapper asks logind (`CanPowerOff`) and replies with its
  answer: `yes` → accepted; anything else (`challenge`, `no`, `na`, an
  error, no answer within 2 s) → rejected, naming it. A poweroff is not
  the pending request: it neither takes nor replaces the request slot,
  and a compact request leaves it pending. A poweroff request while one
  is pending is accepted and says so (no new check); one while logind is
  being asked for another is rejected ("a poweroff check is running").
- `request cancel`: drop the pending request, any wait and any poweroff
  (a poweroff request still waiting for logind's answer is then rejected,
  "cancelled"); with nothing to drop it is still accepted and says so.
- `status [--json]`: the planner's state, the session id, the last
  snapshot's figures (context tokens and window, each window's percentage
  and reset, the Claude Code version), the current account, the pending
  request, waits (a limit wait with its end), and the log path (for people and Claude). It reads, never changes anything.
  Under a session (`CLAUDE_AUTOPILOT_SOCK` set) it asks that wrapper;
  unreachable → exit 3. Elsewhere it asks every socket in the runtime
  directory and prints one block per wrapper (pid, cwd, then the above),
  skipping sockets that refuse the connection (a crashed wrapper's file);
  one that accepts but does not reply within 3 s prints "pid N: no reply";
  none answering, or the runtime directory missing or refused → exit 2
  with the reason. `--json` prints each reply as one JSON line, and the
  lines about wrappers that did not answer on stderr.

### Notices (wrapper → Claude)

A notice is text for Claude, delivered through the next main-thread
`UserPromptSubmit`, `PostToolUse` or `Stop` hook. A notice stays pending
until the request it asks for arrives (or the condition clears), delivered
at most 3 times, at least 2 min apart. "Once" in I3 is about actions;
notices may repeat within that cap. Notices are held while a compact
request is pending or Compacting, and the context and quota notices clear
on compaction.

- **Context**: context tokens ≥ `HANDOFF_AT`, the threshold clamped to 85%
  of `context_window_size` (`HANDOFF_AT=0`: never). Raised again at every
  further 10% of the window. Text: `Autopilot: the context is at <N>k
  tokens (<P>% of the window), past the handoff threshold (<T>k). Stop
  starting new work; finish or park the current step, write the handoff,
  then run claude-autopilot request compact --file <instructions>.`
- **Quota**: `five_hour` or `seven_day` ≥ the current account's
  threshold for that window (`QUOTA_WARN_AT`, and `QUOTA_WEEKLY_WARN_AT`
  for `seven_day`, unless the account policy sets another:
  `specs/accounts.md` "The policy file") in a counted snapshot. Keyed by (account, window, `resets_at` rounded to the minute):
  a new key raises it again. A switch of account clears it. Text: `Autopilot: this account's <5-hour |
  7-day> usage is at <P>% (resets <YYYY-MM-DD HH:MM> UTC), past the
  warning threshold (<W>%, the account's threshold for that window). Stop starting new work; finish or park the
  current step, write the handoff, then run claude-autopilot request
  compact --file <instructions>; the wrapper switches accounts after the
  compaction.` (an unknown reset: `resets at an unknown time`).
- **Failure**: a typed command that got no reaction, a failed compaction,
  a cswap failure. Text: `Autopilot: <what happened>; the wrapper has
  stopped acting on it.` Asks for nothing, so it is delivered once.

### Compaction

1. A compact request is stored.
2. When the typing rules allow: type `/compact`; state Compacting.
3. `PreCompact`:
   - `trigger: manual` without `custom_instructions`, typed by the wrapper
     or by the user → print the request's instructions; the steps below
     follow. A request still pending, or one whose compaction was cancelled
     with no prompt since, is carried out by it. With no request: print
     nothing.
   - `trigger: manual` with `custom_instructions` → print nothing: the
     user's compaction. A pending request stays pending; one already typed
     (its compaction was cancelled) is dropped, logged.
   - `trigger: auto` (Claude Code compacting by itself, mid-turn or idle)
     → print the pending request's instructions, which consumes it (no
     continue message: the turn is still running), or, with none pending,
     the **fallback instructions**: `Keep: the task and its goal; every
     request and decision of the user, in their words; the handoff file's
     path if one exists, and that it is authoritative; the next step.
     Drop: tool output, file contents, finished investigations.` The state
     returns to what it was.
4. `PostCompact` / `SessionStart(compact)` → the **account check**
   ("Limits"; from M4), then, for `--then continue`, type the continue message:
   `Autopilot: compaction done. Read <handoff> and continue the task.`
   (without a handoff: `Autopilot: compaction done. Continue the task.`).
   **A due message** (this one, the wake message of step 5, the retry
   message of "Limits") that is not being typed yet never outlives a turn
   that can take it: typed after that turn it would be stale. So a turn
   that starts first (a background task that finished during the
   compaction, a prompt from the user) gets it as context from its
   `UserPromptSubmit`, with `If the user's message asks for something else,
   that comes first.`; a turn already running when it comes due gets it
   from its next `PostToolUse`, with `This came during your turn: finish
   what you are doing first.` Only when the turn ends without either is it
   typed. A new compact request and `request cancel` drop it (logged).
5. `--then wait`: type nothing; arm the wait condition. When it fires, type
   (typing rules apply) `Autopilot: <pid N exited | PATH appeared |
   the wait timed out>. Read <handoff> and continue.` (without a handoff:
   `… Continue the task.`); the first condition to fire disarms the
   others, and `status` shows the state as Waiting while one is armed. Turns that ran
   meanwhile (a background task or Claude's own watcher woke it) do not
   cancel the wake: a redundant wake costs little; a missed one costs the
   night. Only `request cancel` or a new request cancels it, fired or not.
6. **Failed compaction** (timeout, `StopFailure` while Compacting,
   cancelled): log, a failure notice, state Idle; the request is dropped,
   and a new one is accepted. A cancelled compaction without a request (the
   user's own, or an automatic one) is only logged.

### Limits

**cswap commands** run as child processes of the wrapper, never blocking
its loop (I6): `cswap status --json --offline` (10 s), `cswap list --json`
(60 s: it fetches each account's usage), `cswap switch <n>` (60 s). Each
is logged before it runs (I3). Over its time it is killed; a non-zero
exit, a kill, more than 1 MiB of output or output that does not read
(not JSON, `schemaVersion` not 1, a field missing or ill-typed) is a
**cswap failure**: logged, a failure notice, and the step that needed it
is not taken (I5). `CSWAP` names the binary.

**Current account**: read at start with `cswap status` (a failure there
is logged only: Claude asked for nothing yet) and again at every account
check, inside the lock. An account other than the one the wrapper last
saw means a switch the wrapper did not make (the user's, or another
wrapper's): logged, and snapshots count again only from the next new
`prompt_id`.

**Counted snapshots**: after start, every snapshot counts. After a switch
(the wrapper's or one it noticed), a snapshot counts for the new account
once its `prompt_id` is new and either its figures differ from the old
account's last snapshot or that turn has ended (`Stop`, `StopFailure`):
the status line can show the new turn before its first reply carries the
new account's figures.

**Account check** (after every compaction the wrapper typed, before the
continue message, and on a limit failure):

- The current account is **exhausted** when either window is ≥ its
  threshold for that window (`specs/accounts.md`) in its latest counted snapshot, or a `rate_limit` failure
  happened on it since the last reset (cleared by the end of a limit wait
  for it or a completed turn on it: a limit outside the two windows leaves
  the snapshot's figures low, so they cannot clear it).
- While an account check runs (cswap children, the lock awaited) nothing
  is typed; requests are answered as usual and their flow waits for it.
- Not exhausted → nothing, unless the account policy says to move: the
  current account is `off`, or a switch-back is due (`specs/accounts.md`
  "The account choice", which also decides while the policy is broken).
- Exhausted → take the lock, read the current account, `cswap list`.
  Switch to the first **eligible** account in the policy's order
  (`specs/accounts.md` "The account choice"; with no policy: not the
  current one, `usageStatus` `ok`, every window < its threshold (`QUOTA_WARN_AT`; `QUOTA_WEEKLY_WARN_AT` for the 7-day one), the
  lowest maximum window percentage first, ties: lowest slot); `cswap
  switch N`; release the lock; continue.
- None eligible → among the accounts that are not `off`, the account
  with the earliest **available-at** (the latest `resetsAt` among its
  windows ≥ their thresholds; the current
  account counts, with its snapshot's figures, and when only a
  `rate_limit` failure made it exhausted, its earliest reset: the cycle
  bound stops a wrong guess) is switched to if it is not
  current; a **limit wait** until available-at + `RESET_MARGIN` (state
  Waiting, the wall clock compared as for a wait timeout); then continue.
  At its end the latest counted figures are dropped: they predate the reset.
  No computable available-at (all resets null, cswap failing and no
  snapshot) → failure notice, no action (I5).
- **Continue** after an account check means what the compaction asked
  for: the continue message for `--then continue`, arming the wait for
  `--then wait` (its wake message is typed only once the limit wait has
  ended too), and for a limit failure the steps below. The texts do not
  change: Claude reads the account in `status` if it needs it.
- Bounds: at most 6 switches per hour (all wrappers together, `specs/switching.md`), and at most 3 consecutive limit
  cycles (account checks that found the account exhausted) without a
  completed turn (`Stop`) in between; beyond either, log, failure notice,
  stop acting on limits until a turn completes.
- With other wrapped sessions running, the check first **gathers** them:
  each compacts before the account moves (`specs/switching.md`).
- One wrapper switches at a time: a per-user lock (`<runtime dir>/switch.lock`,
  `flock`, non-blocking) is held from reading the current account to the
  end of the switch. Held by another wrapper → try again every 1 s; after
  2 min, a failure notice. cswap is per user, so another wrapper's
  sessions move too: the switch record tells them.
- `request cancel` also ends a limit wait (the continue is not typed).

**The account-move dialog** (D20). After a switch, Claude Code (2.1.340)
meets the next submitted message, unless the pair is approved in
`~/.claude.json`, with two dialogs; the message waits behind them and is
sent by Claude Code once they are answered (no retype):

1. "This session belongs to another account": "Started as <A>",
   "Logged in as <B> (<org>)", options *Exit Claude Code* (selected
   first), *Change login*, *Copy to <B> (<org>) and continue*,
   *Continue, and don't ask again for <A> → <B> (<org>)*; "Enter to
   confirm · Esc to exit".
2. "Continue this session as <B> (<org>)?", options *Continue*, *Go
   Back* (selected first); "Enter to confirm · Esc to cancel".

The selection is the option row that starts with `❯`; Down (`ESC [ B`)
and Up (`ESC [ A`) move it.

- **Screen.** Claude Code redraws only the cells that change, so the
  dialog's text exists only on a screen grid: the wrapper keeps one,
  fed every byte of the session's output for the whole session (cost
  follows output, none when idle: I6) and resized with the pty. It
  models what a full-screen renderer uses: printable characters (wide
  ones take two cells), CR, LF, BS, TAB, cursor moves (`CUP`, `HVP`,
  `CHA`, `VPA`, `CUU`, `CUD`, `CUF`, `CUB`, `CNL`, `CPL`), erases (`EL`,
  `ED`, `ECH`), scrolling within the scroll region (`DECSTBM`, `SU`,
  `SD`, `IL`, `DL`, and index and reverse index at its edges), save and
  restore cursor, the alternate screen (cleared on entry and exit); every
  other sequence is skipped.
- **Armed** from a switch made by this wrapper, or by another one
  (`specs/switching.md` "After another wrapper's switch"), until the next
  `UserPromptSubmit`, a user key, a failure, or 60 s after the dialog was
  first seen. Unarmed, the screen is never read (I1): a dialog after the
  user's own switch is the user's.
- While armed, each output burst moves a 300 ms quiet timer; when it
  fires, the screen is read. Text is matched with all whitespace removed
  (a narrow terminal wraps rows). **Accounts**: <B> must be the email of
  the account just switched to, and <A> the email of an account this
  wrapper has seen the session on (the email of each account comes from
  the check's `cswap list`).
- Dialog 1, its pair as above → the selection on *Continue, and don't
  ask again* → Enter; else Down. Dialog 2 naming <B> → the selection on
  *Continue* → Enter; else Up. Each key is logged before it is written
  (I3); a user key disarms, so none follows one (I2). The typed message's
  reaction deadline (30 s) restarts with each key.
- Bounds: 3 Downs on dialog 1, 1 Up on dialog 2; one Enter each.
- **Failure** (failure notice, nothing more typed, disarmed; I5): a
  dialog title whose accounts do not match, a bound passed, or no
  `UserPromptSubmit` 60 s after the dialog was first seen. Esc is never
  written (dialog 1 exits on it), and Enter only on the two options above.

**Limit hit without a handoff** (`StopFailure` with `error: rate_limit`):
compaction itself needs quota, so the order is: account check (switch, or
wait for the reset), then type `/compact` (the pending request's
instructions, or the fallback instructions), then the continue message
(with the pending request's handoff and `--then`; for the fallback,
`--then continue` and no handoff). A `rate_limit` failure while
Compacting fails that compaction (no failure notice) and starts this
flow with the same request. Claude Code's own wait-and-continue at the
limit is off in the wrapper's settings so the two cannot both act.

**Other failures** (`error` values as Claude Code documents them):
`server_error` and `unknown` are transient → type
`Autopilot: the last turn failed (<error>); continue the task.` after 1,
then 5, then 15 min; after the third, a failure notice and stop. A
completed turn (`Stop`) resets the count. `authentication_failed` before
the first completed turn after a switch the wrapper made → switch back,
log, failure notice; otherwise log only. Every other value
(`oauth_org_not_allowed`, `account_on_hold`, `billing_error`,
`invalid_request`, `model_not_found`, `max_output_tokens`,
`cloud_credential_error`, and any value not listed here) → log only.

### Poweroff

Allowed only when the session was started with it (`--allow-poweroff`, an
argument of the wrapper's own that claude never sees, or
`CLAUDE_AUTOPILOT_POWEROFF=1` in the environment, never from the
configuration file: D22); logged at start and stated in the agent guide.

logind is asked with `busctl call org.freedesktop.login1
/org/freedesktop/login1 org.freedesktop.login1.Manager CanPowerOff`, which
prints `s "yes"` (probed, systemd 255, local login). It runs as a child
with a 2 s limit, so the answer reaches the `request` CLI within its 3 s
deadline; the request's reply waits for it (one such reply at a time). `busctl` and `systemctl` are found on `PATH`.

After an accepted request, each time the state becomes Idle the countdown
`POWEROFF_DELAY` starts, unless a request, a wait or a limit wait is
pending, or the last `Stop` had non-empty `background_tasks` or
`session_crons` (a finishing task starts a turn of its own). A turn, a
compaction, anything the wrapper types or a user key stops the countdown;
it starts again at the next Idle. At its end the same conditions must
still hold; then logind is asked again, and when its answer arrives it
must be `yes` and the conditions must hold still. Then: log, `systemctl
poweroff` (a child, 30 s limit). A refusal or failure is logged and drops
the poweroff (no retry: I5). Otherwise only `request cancel`, a new
conversation (below) or the session exiting drops it (a crash must not
power off). `status` shows it: pending, or the countdown's end.

### Clocks

Delays (settle, guard, retries, poweroff delay) use `CLOCK_BOOTTIME`, which
counts suspend. Reset times and wait timeouts are wall-clock instants; while
one is pending the loop wakes at least every 60 s to compare the wall
clock (the only periodic wake, and only while waiting; I6).

### Planner (core, pure)

`claude-autopilot-core` holds the planner: `Planner::on_event(event, now)
→ Vec<Action>`. Events: snapshot, hook events, requests, user keystroke
(classified), timer, pid exit, file appeared, child command result,
session exit. Actions: type text, queue notice, run `cswap list|status`,
run `cswap switch N`, power off, set a timer, log, reply. The wrapper
performs actions and feeds results back as events. No I/O, no clock: `now`
is an argument.

### Configuration

Environment variables, or `~/.config/claude-autopilot/config` (`KEY=value`
lines, shell-style comments). Environment wins, then that file, then (for
`HANDOFF_AT` and `CONTEXT_WINDOW`) the project's `.claude/aw/config` under
the launch cwd, then the default. `.claude/aw/config` is shell, sourced by
the project's own hooks; the wrapper never runs it: it reads only lines of
the form `KEY=value`, `KEY="value"` or `KEY='value'` for those two keys
and ignores the rest. Values are read once at start and logged with their
source; a value that does not parse is logged and the next source is used.
`HANDOFF_AT` is tokens (`350000`, `350k`, `1m`) or a percent (`35%`).
M3 reads `HANDOFF_AT`, `CONTEXT_WINDOW` and `IDLE_GUARD`; M4 adds
`QUOTA_WARN_AT`, `RESET_MARGIN` and `CSWAP`; M5 adds `POWEROFF_DELAY` and
`CLAUDE_AUTOPILOT_POWEROFF` (environment only, like `CLAUDE_AUTOPILOT`
and `CLAUDE_AUTOPILOT_CLAUDE`); M7 adds `QUOTA_WEEKLY_WARN_AT` (unset, it
is logged as `QUOTA_WEEKLY_WARN_AT=QUOTA_WARN_AT (default)`).

| Key | Default | Meaning |
| --- | ------- | ------- |
| `HANDOFF_AT` | `.claude/aw/config` if present, else `350k` | context notice threshold: tokens or a percent of `CONTEXT_WINDOW`; clamped to 85% of the session's window |
| `CONTEXT_WINDOW` | aw config, else `1000000` | window size for percentages |
| `QUOTA_WARN_AT` | `90` | percent of a usage window that triggers the notice and makes an account exhausted; the base default, which the account policy file can override per account or for all (`specs/accounts.md` "The policy file") |
| `QUOTA_WEEKLY_WARN_AT` | `QUOTA_WARN_AT` | the same for the 7-day window only; the policy file's `weekly=` overrides it (D26) |
| `RESET_MARGIN` | `5m` | wait past a reset before continuing |
| `IDLE_GUARD` | `30s` | no typing within this long after a user key |
| `POWEROFF_DELAY` | `60s` | wait after the last turn before powering off |
| `CLAUDE_AUTOPILOT_POWEROFF` | unset | environment only; `1`: poweroff requests may be accepted (same as `--allow-poweroff`) |
| `CSWAP` | `cswap` | the cswap binary |
| `CLAUDE_AUTOPILOT_CLAUDE` | `PATH` lookup | the real claude binary |
| `CLAUDE_AUTOPILOT` | on | `off`: exec claude directly |

## Decisions

- Wrapper types into a pty — the only unattended route to `/compact` (D1)
- Instructions through `PreCompact` stdout; bare `/compact` typed (D2)
- Quota from the status line; cswap only to choose an account (D3)
- Compact, then switch; reversed only after a hit limit (D4)
- Rust, one binary, poll-based loop (D5)
- One audited `unsafe` for the pty spawn (D7)
- Poweroff needs an opt-in at launch (D9); environment-only opt-in, logind asked by `busctl`, own slot (D22)
- Review findings folded in: settle before Idle, subagent events ignored,
  no blind retries, one request slot, wake not cancelled by other turns,
  pidfd waits, bounded limit cycles (D10)

## Edge cases and failure modes

- Sandboxed Bash cannot reach the socket → `request` exits 3 with the
  reason; the allowlist entry in the wrapper's settings prevents it (D15).
- The session id is adopted from the first `SessionStart`, and again from
  any `SessionStart` with source `clear`, `resume` or `fork` (a new
  conversation in the same process): pending request, waits, poweroff and notices
  are dropped (logged). A later `SessionStart(startup)` with another id,
  and every other event or snapshot of another id, is dropped (logged once
  per id). Hook events before the first `SessionStart` are dropped.
- Session exits while anything is pending → nothing is typed; poweroff
  dropped; logged.
- No snapshot yet → no quota decisions; a limit failure still triggers the
  account check with `cswap list`.
- Two wrappers → independent sockets; they gather before a switch, and each
  hears of the other's (`specs/switching.md`).
- Claude Code updates itself mid-session → the running session is
  unaffected; the wrapper validates fields and fails safe on anything it
  does not recognise. The wrapper is installed by alias or an earlier
  `PATH` entry, never at the path Claude Code's updater rewrites.
- Forged events: any process of the user can connect and send a fake
  `Stop`. Known risk, accepted: the socket is 0600 in a 0700 directory, so
  only the user's own processes can, and the `request` CLI cannot send
  events.
- `request` while not under autopilot → exit 2, "not running under
  claude-autopilot".

## Interactions

- cswap: `cswap list --json` (schemaVersion 1: `accounts[].number`,
  `email`, `active`, `usageStatus`, `usage.fiveHour|sevenDay.{pct,resetsAt}`),
  `cswap status --json --offline` (`activeAccountNumber`, `email`: probed
  with cswap 0.3.2, 2026-12-10), `cswap switch <n>`, which takes effect on
  the next message without a restart, behind the account-move dialog for
  a pair not yet approved ("Limits"; probed live with Claude Code 2.1.340
  in M4).
- agentic-workflow projects: `context-watch.sh` stays silent under
  `CLAUDE_AUTOPILOT_SOCK` (the wrapper owns the context notice); the
  `handoff` skill runs `claude-autopilot request compact` instead of
  printing a `/compact` line when under autopilot.
- Claude Code on Ctrl-Z (raw mode, so no terminal SIGTSTP) leaves its
  terminal modes and raises SIGTSTP on itself: under the wrapper's direct
  child it kept running, under a leader it stopped (signal 20). Probed
  with Claude Code 2.1.340 (B1, a scratch prototype in Python).

## Acceptance

Tests are named when the milestone that builds them opens.

- Pass-through (M1): `crates/claude-autopilot/tests/it/passthrough.rs`:
  `session_gets_args_a_controlling_terminal_and_the_size`,
  `keys_reach_the_session_in_raw_mode`, `resize_reaches_the_session`,
  `sigterm_is_forwarded_and_reported_as_128_plus_signal`,
  `not_a_terminal_execs_the_real_claude_directly`,
  `ctrl_z_suspends_the_session_and_fg_resumes_it`; the launch rule:
  `crates/claude-autopilot-core/src/launch.rs` tests and
  `crates/claude-autopilot-core/tests/it/launch.rs`.
- Channels (M2): `crates/claude-autopilot/tests/it/channel.rs`:
  `runtime_dir_with_another_mode_runs_plain_pass_through`,
  `socket_path_is_exported_with_mode_0600`,
  `socket_is_removed_on_exit`, `silent_client_is_dropped_after_the_deadline`,
  `log_starts_with_the_header_lines`,
  `hook_without_a_socket_prints_nothing_and_exits_0`,
  `hook_with_a_dead_socket_gives_up_within_3s`,
  `client_subcommands_run_inside_a_session`,
  `status_outside_a_session_asks_every_wrapper`; a stale socket file:
  `crates/claude-autopilot/src/control.rs` `a_stale_socket_file_is_replaced`
  (the name is the wrapper's pid, which a test cannot know in advance).
- Status line (M2): `crates/claude-autopilot/tests/it/statusline.rs`:
  `user_status_line_output_passes_through_unchanged`,
  `no_user_status_line_prints_nothing`,
  `status_line_is_not_delayed_by_a_slow_wrapper`; settings merge and the
  user's `statusLine` resolution: `crates/claude-autopilot-core/tests/it/settings.rs`
  `wrapper_keys_win_and_user_keys_are_kept`,
  `user_status_line_resolved_local_then_project_then_user`; the settings
  file in a session: `crates/claude-autopilot/tests/it/settings.rs`
  `user_settings_are_merged_and_the_status_line_passed_on`,
  `status_line_comes_from_the_project_without_a_flag`,
  `unreadable_user_settings_leave_the_arguments_unchanged`.
- Turn state (M2): `crates/claude-autopilot-core/tests/it/planner.rs`:
  `starting_until_session_start`, `busy_on_prompt_tools_and_new_prompt_id`,
  `the_compacts_own_prompt_id_is_no_turn` (in `compaction.rs`),
  `settles_then_idle_after_3s_without_events`,
  `esc_or_ctrl_c_while_busy_settles`, `other_session_events_are_dropped`,
  `clear_adopts_the_new_session_id`, `subagent_events_change_no_state`,
  `ill_typed_snapshot_fields_are_unknown`; end to end with a fake claude:
  `crates/claude-autopilot/tests/it/session.rs`
  `hooks_drive_the_turn_state_to_idle`, `status_shows_the_last_snapshot`.
- Requests (M3): `crates/claude-autopilot-core/tests/it/request.rs`:
  `compact_arguments_parse_and_relative_paths_become_absolute`,
  `wait_options_need_then_wait`,
  `instructions_over_10000_characters_or_empty_are_rejected`,
  `a_new_request_replaces_the_pending_one_and_says_so`,
  `requests_while_compacting_are_rejected`,
  `cancel_drops_the_request_and_the_wait`,
  `status_shows_the_pending_request_and_wait`; the CLI:
  `crates/claude-autopilot/tests/it/request.rs`
  `request_outside_autopilot_exits_2`,
  `request_with_a_dead_socket_exits_3`,
  `rejected_request_exits_1_with_the_reason`,
  `a_dead_pid_is_rejected_at_request_time`,
  `request_poweroff_without_the_opt_in_exits_1`.
- Typing (M3): `crates/claude-autopilot-core/tests/it/typing.rs`:
  `never_types_while_starting_busy_settling_or_compacting`,
  `waits_out_idle_guard_after_a_key`,
  `waits_3s_after_the_last_event`, `vim_mode_blocks_typing`,
  `dirty_line_is_cleared_with_ctrl_u_first`,
  `an_interrupt_key_dirties_the_line`,
  `focus_and_mouse_reports_do_not_dirty_the_line`,
  `text_then_enter_after_500ms_control_characters_replaced`,
  `no_reaction_is_logged_noticed_and_never_retyped`.
- Compaction and waits (M3): `crates/claude-autopilot-core/tests/it/compaction.rs`:
  `requested_compaction_types_once_and_continues_once`,
  `continue_names_the_handoff_when_there_is_one`,
  `users_own_compact_keeps_its_instructions`,
  `auto_compaction_gets_pending_or_fallback_instructions_and_no_continue`,
  `failed_compaction_ends_idle_with_a_notice`,
  `a_turn_after_a_cancelled_compaction_frees_the_session`,
  `a_turn_before_the_precompact_is_no_cancel`,
  `a_bare_compact_retyped_after_a_cancel_gets_the_instructions`,
  `the_users_own_instructions_after_a_cancel_drop_the_request`,
  `a_bare_compact_by_the_user_carries_out_the_pending_request`,
  `a_turn_before_the_continue_message_receives_it_instead`,
  `a_turn_while_the_continue_message_is_typed_leaves_it`,
  `then_wait_types_nothing_and_wakes_once`,
  `wake_survives_unrelated_turns`,
  `a_new_request_drops_a_wake_that_already_fired`,
  `cancel_drops_a_wake_that_already_fired`,
  `a_wake_during_a_turn_is_given_to_it_not_typed_after`,
  `a_turn_before_the_wake_message_receives_it_instead`, `wait_times_out`,
  `wall_clock_wake_only_while_waiting`.
- Notices and hook output (M3): `crates/claude-autopilot-core/tests/it/notices.rs`:
  `context_notice_at_threshold_and_every_further_10_percent`,
  `threshold_is_clamped_to_85_percent_and_0_turns_it_off`,
  `delivered_at_most_3_times_2_min_apart`,
  `held_while_compacting_and_cleared_after`,
  `subagent_events_receive_no_notice`,
  `stop_is_blocked_with_the_notice_unless_stop_hook_active`,
  `session_start_prints_the_agent_guide_and_the_handoff_line`;
  configuration: `crates/claude-autopilot-core/tests/it/config.rs`
  `environment_then_file_then_aw_config_then_default`,
  `aw_config_lines_are_read_never_run`, `bad_values_fall_through`.
- End to end with a fake claude (M3): `crates/claude-autopilot/tests/it/compaction.rs`:
  `requested_compaction_end_to_end`, `then_wait_woken_by_a_pid_exit`,
  `context_notice_reaches_the_session`.
- Limits (M4): `crates/claude-autopilot-core/tests/it/limits.rs`:
  `cswap_output_is_read_and_bad_output_is_a_failure`,
  `the_available_account_with_the_lowest_window_is_chosen`,
  `no_account_available_waits_for_the_earliest_reset_plus_margin`,
  `no_computable_reset_is_a_failure_and_no_action`,
  `quota_notice_per_key_held_and_cleared_on_compaction`,
  `snapshots_after_a_switch_count_once_the_new_account_shows`,
  `a_rate_limit_failure_exhausts_until_a_turn_completes`,
  `a_switch_by_someone_else_is_noticed_at_the_account_check`,
  `account_check_after_a_typed_compaction_before_the_continue`,
  `no_account_available_waits_then_continues`,
  `no_computable_reset_ends_the_check_with_a_failure_notice`,
  `a_held_lock_is_retried_then_given_up`,
  `a_limit_wait_holds_the_wake_of_a_then_wait`,
  `at_most_6_switches_an_hour_and_3_cycles`,
  `rate_limit_failure_switches_then_compacts_then_continues`,
  `rate_limit_while_compacting_restarts_the_flow_with_the_request`,
  `authentication_failure_after_a_switch_switches_back`,
  `transient_failure_retries_after_1_5_15_min_then_stops`,
  `cancel_ends_a_limit_wait`; children and the lock:
  `crates/claude-autopilot/src/cswap.rs` `a_child_over_its_time_is_killed`,
  `a_held_switch_lock_is_not_taken`; end to end with a fake claude and a
  fake cswap: `crates/claude-autopilot/tests/it/limits.rs`
  `quota_notice_then_compact_switch_continue`,
  `no_account_left_waits_for_the_reset_then_continues`,
  `rate_limit_then_switch_compact_continue`,
  `cswap_failing_gives_a_failure_notice`. The account-move dialog: the
  screen grid, `crates/claude-autopilot-core/src/screen.rs`
  `a_diffed_redraw_keeps_unchanged_cells`, `wide_characters_take_two_cells`,
  `the_alternate_screen_is_cleared`, `a_scroll_region_scrolls_only_its_rows`; the planner,
  `crates/claude-autopilot-core/tests/it/dialog.rs`
  `both_dialogs_are_answered_after_the_wrappers_switch`,
  `a_dialog_naming_other_accounts_is_a_failure_and_no_key`,
  `the_screen_is_not_read_unless_armed`,
  `a_user_key_leaves_the_dialog_to_the_user`,
  `a_selection_that_does_not_reach_continue_is_a_failure`,
  `no_submit_60_s_after_the_dialog_is_a_failure`; end to end,
  `crates/claude-autopilot/tests/it/limits.rs`
  `a_switch_answers_the_account_move_dialog`.
- Poweroff (M5): `crates/claude-autopilot-core/tests/it/poweroff.rs`:
  `rejected_without_the_opt_in`,
  `the_reply_waits_for_logind_and_names_its_answer`,
  `a_request_while_checking_is_rejected_and_while_pending_accepted`,
  `a_compact_request_leaves_the_poweroff_pending`,
  `countdown_starts_at_idle_and_ends_in_a_second_check`,
  `turns_keys_and_typing_stop_the_countdown_until_the_next_idle`,
  `pending_request_wait_or_background_work_holds_the_countdown`,
  `logind_no_or_a_failed_systemctl_drops_the_poweroff`,
  `cancel_and_a_new_conversation_drop_the_poweroff`; the opt-in:
  `crates/claude-autopilot-core/tests/it/config.rs`
  `poweroff_opt_in_comes_from_the_environment_only`,
  `crates/claude-autopilot-core/tests/it/launch.rs`
  `allow_poweroff_is_the_wrappers_own_argument`; end to end with fake
  `busctl` and `systemctl` first on `PATH`:
  `crates/claude-autopilot/tests/it/poweroff.rs`
  `request_poweroff_reports_loginds_answer`,
  `poweroff_runs_systemctl_after_the_delay`; the agent guide's poweroff
  sentence: `session_start_prints_the_agent_guide_and_the_handoff_line`.
- Idle wrapper and leader (M5; the leader since B1): each 0% CPU over
  60 s and RSS < 5 MB, measured from `/proc` by `scripts/live-check idle`
  on a real session. With the fake claude (release build, B1): wrapper
  RSS 2.9 MB, leader 2.5 MB of which 144 kB private (the rest the shared
  binary and libc), 0 CPU ticks idle.
