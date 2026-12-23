//! The control channel inside the wrapper's loop: the control socket and its connections, the planner, its timers and the log.
//!
//! Everything here is non-blocking and driven by the relay's `poll`: the
//! listener, a timerfd on `CLOCK_BOOTTIME`, the policy file's watch, the
//! wait's watches, the peer files' watch, a running cswap command and each open connection are
//! polled with the terminal and the pty.
//! Spec: specs/autopilot.md "Processes and channels", "Clocks";
//! specs/accounts.md "Reading it in the wrapper"; specs/switching.md "Peer files".

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use claude_autopilot_core::config;
use claude_autopilot_core::keys;
use claude_autopilot_core::planner::{Action, Input, Key, Planner, Timer, Watch};
use claude_autopilot_core::policy::PolicyRead;
use claude_autopilot_core::protocol::{Event, MAX_LINE, Message, Reply, Request};
use claude_autopilot_core::screen::Screen;
use rustix::time::{
    ClockId, Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec,
};

use crate::config_file;
use crate::conn::{Conn, ReadOutcome, bind, read_conn};
use crate::cswap::{Done, Job, Running, SwitchLock};
use crate::log::Log;
use crate::peers::Peers;
use crate::policy_file::{self, PolicyWatch};
use crate::runtime;
use crate::settings;
use crate::watch::{Fired, Watches};

/// Environment variable naming the control socket in the session.
pub const SOCK_VAR: &str = "CLAUDE_AUTOPILOT_SOCK";
/// Connections open at once; more wait in the listen backlog (I6).
const MAX_CONNS: usize = 16;
/// How long a client has to send its message line.
const READ_DEADLINE: Duration = Duration::from_secs(1);

/// The wall clock, Unix seconds: what wait timeouts are measured on.
fn wall_now() -> i64 {
    rustix::time::clock_gettime(ClockId::Realtime).tv_sec
}

/// The current `CLOCK_BOOTTIME` reading: the planner's `now`.
fn boot_now() -> Duration {
    let t = rustix::time::clock_gettime(ClockId::Boottime);
    Duration::new(
        u64::try_from(t.tv_sec).unwrap_or(0),
        u32::try_from(t.tv_nsec).unwrap_or(0),
    )
}

/// The wrapper's control channel.
pub struct Control {
    listener: UnixListener,
    sock: PathBuf,
    conns: Vec<Conn>,
    planner: Planner,
    log: Log,
    timer: OwnedFd,
    deadlines: BTreeMap<Timer, Duration>,
    /// Bytes the planner typed, for the relay to write to the pty.
    typed: Vec<u8>,
    /// The pidfd of the pending compact request's `--wait-pid`.
    request_pidfd: Option<OwnedFd>,
    /// The armed wait's watches.
    watches: Watches,
    /// The cswap binary.
    cswap: String,
    /// The cswap command running, at most one (the planner waits for each).
    running: Option<Running>,
    /// The `busctl` or `systemctl` child running for poweroff, at most one.
    system: Option<Running>,
    /// A request whose reply waits ([`Action::Hold`]), for [`Action::Answer`].
    held: Option<UnixStream>,
    /// The planner held the message being handled.
    hold: bool,
    lock: SwitchLock,
    /// The session's terminal cells, for the account-move dialog.
    screen: Screen,
    cwd: String,
    settings_file: Option<PathBuf>,
    /// The policy file's path (`None`: no home to find it in).
    policy_path: Option<PathBuf>,
    policy_watch: Option<PolicyWatch>,
    /// What the policy file read last, so the planner hears only of changes.
    policy_last: Option<PolicyRead>,
    /// The user's other wrappers (`None`: this one switches alone).
    peers: Option<Peers>,
}

impl Control {
    /// Opens the log, the runtime directory and the control socket. `None`
    /// means plain pass-through: the reason is logged, or printed on stderr
    /// when there is no log to write it to (no log, no action: I3).
    pub fn start(real: &Path, arg_count: usize, allow_poweroff: bool) -> Option<Self> {
        let mut log = match Log::open() {
            Ok(l) => l,
            Err(e) => {
                eprintln!("claude-autopilot: no log ({e}); running as plain claude");
                return None;
            }
        };
        let pid = std::process::id();
        let cwd = std::env::current_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        log.line(&format!(
            "claude-autopilot {} pid {pid}",
            env!("CARGO_PKG_VERSION")
        ));
        log.line(&format!(
            "real claude {} with {arg_count} arguments",
            real.display()
        ));
        log.line(&format!("cwd {cwd}"));
        let mut config = config_file::load(Path::new(&cwd), &mut log);
        let cswap = config.cswap.clone();
        if allow_poweroff {
            config.poweroff = true;
            log.line("poweroff: allowed (--allow-poweroff)");
        } else if config.poweroff {
            log.line(&format!("poweroff: allowed ({}=1)", config::POWEROFF_KEY));
        } else {
            log.line("poweroff: not allowed");
        }
        let dir = runtime::dir();
        if let Err(reason) = runtime::ensure(&dir) {
            log.line(&format!(
                "runtime directory refused: {reason}; plain pass-through"
            ));
            return None;
        }
        let sock = dir.join(format!("{pid}.sock"));
        match bind(&sock) {
            Ok(listener) => {
                let timer = match rustix::time::timerfd_create(
                    TimerfdClockId::Boottime,
                    TimerfdFlags::NONBLOCK | TimerfdFlags::CLOEXEC,
                ) {
                    Ok(t) => t,
                    Err(e) => {
                        log.line(&format!("no timer ({e}); plain pass-through"));
                        let _ = std::fs::remove_file(&sock);
                        return None;
                    }
                };
                log.line(&format!("control socket {}", sock.display()));
                if !log.ok() {
                    eprintln!("claude-autopilot: log not writable; running as plain claude");
                    let _ = std::fs::remove_file(&sock);
                    return None;
                }
                let mut c = Control {
                    listener,
                    sock,
                    conns: Vec::new(),
                    planner: Planner::with_config(config),
                    log,
                    timer,
                    deadlines: BTreeMap::new(),
                    typed: Vec::new(),
                    request_pidfd: None,
                    watches: Watches::default(),
                    cswap,
                    running: None,
                    system: None,
                    held: None,
                    hold: false,
                    lock: SwitchLock::new(&dir),
                    screen: Screen::new(24, 80),
                    cwd,
                    settings_file: None,
                    policy_path: policy_file::path(),
                    policy_watch: None,
                    policy_last: None,
                    peers: None,
                };
                c.join_peers(&dir);
                c.watch_policy();
                c.reload_policy();
                let actions = c.planner.start();
                c.perform(actions);
                Some(c)
            }
            Err(e) => {
                log.line(&format!(
                    "cannot listen on {}: {e}; plain pass-through",
                    sock.display()
                ));
                None
            }
        }
    }

    /// The control socket's path, for the session's environment.
    pub fn sock(&self) -> &Path {
        &self.sock
    }

    /// Writes the session's settings file beside the socket; the file is
    /// removed with the socket. `None`: run with the user's arguments.
    pub fn install_settings(&mut self, args: &[OsString]) -> Option<settings::Prepared> {
        let dir = self.sock.parent()?.to_path_buf();
        let p = settings::prepare(args, &dir, &mut self.log)?;
        self.settings_file = Some(p.file.clone());
        Some(p)
    }

    /// Starts the policy file's watch; a failure is logged and the policy
    /// read now stays until the wrapper exits.
    fn watch_policy(&mut self) {
        let Some(path) = self.policy_path.clone() else {
            self.log
                .line("account policy: no HOME or XDG_CONFIG_HOME, no policy file");
            return;
        };
        match PolicyWatch::new(&path) {
            Ok(w) => {
                self.log.line(&format!(
                    "account policy file {}: {}",
                    path.display(),
                    w.describe()
                ));
                self.policy_watch = Some(w);
            }
            Err(e) => self.log.line(&format!(
                "account policy file {}: {e}; changes need a restart",
                path.display()
            )),
        }
    }

    /// Reads the policy file; the planner hears of it when it differs from
    /// the last read.
    fn reload_policy(&mut self) {
        let Some(path) = &self.policy_path else {
            return;
        };
        let read = policy_file::read(path);
        if self.policy_last.as_ref() == Some(&read) {
            return;
        }
        self.policy_last = Some(read.clone());
        self.apply(Input::Policy(read));
    }

    /// Joins the user's other wrappers; a failure is logged and this one
    /// switches alone.
    fn join_peers(&mut self, runtime: &Path) {
        let pid = std::process::id();
        self.planner.set_pid(pid);
        match Peers::join(runtime, pid) {
            Ok(mut p) => {
                let times = p.new_record(boot_now()).map(|r| r.times);
                self.peers = Some(p);
                if let Some(t) = times {
                    self.apply(Input::SwitchTimes(t));
                }
                self.read_peers();
            }
            Err(e) => self.log.line(&format!("no peers: {e}; switching alone")),
        }
    }

    /// Tells the planner of a new switch, then of the live peers: a want
    /// that is gone because of the switch comes after it.
    fn read_peers(&mut self) {
        let Some(p) = &mut self.peers else {
            return;
        };
        // Peers first off the disk, so a record written in between is seen.
        let live = p.read();
        if let Some(r) = p.new_record(boot_now()) {
            self.apply(Input::Switched(r));
        }
        self.apply(Input::Peers(live));
    }

    fn accepting(&self) -> bool {
        self.conns.len() < MAX_CONNS
    }

    /// The descriptors to poll for input, in the order [`Self::on_ready`]
    /// expects them: the timer, the policy file's watch, the peers' watch, the listener
    /// (while there is room), the wait's watches, then each connection.
    pub fn poll_fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = vec![self.timer.as_fd()];
        if let Some(w) = &self.policy_watch {
            v.push(w.poll_fd());
        }
        if let Some(p) = &self.peers {
            v.push(p.poll_fd());
        }
        if self.accepting() {
            v.push(self.listener.as_fd());
        }
        v.extend(self.watches.poll_fds());
        if let Some(r) = &self.running {
            v.extend(r.poll_fds());
        }
        if let Some(r) = &self.system {
            v.extend(r.poll_fds());
        }
        v.extend(self.conns.iter().map(|c| c.stream.as_fd()));
        v
    }

    /// How long `poll` may wait before a connection's or the cswap
    /// command's deadline passes.
    pub fn timeout(&self) -> Option<Duration> {
        let now = boot_now();
        self.conns
            .iter()
            .map(|c| c.deadline)
            .chain(self.running.as_ref().map(Running::deadline))
            .chain(self.system.as_ref().map(Running::deadline))
            .map(|d| d.saturating_sub(now))
            .min()
    }

    /// Handles what `poll` reported for [`Self::poll_fds`], then drops
    /// connections past their deadline.
    pub fn on_ready(&mut self, ready: &[bool]) {
        let accepting = self.accepting();
        let mut it = ready.iter().copied();
        let timer_ready = it.next().unwrap_or(false);
        let policy_ready = self.policy_watch.is_some() && it.next().unwrap_or(false);
        let peers_ready = self.peers.is_some() && it.next().unwrap_or(false);
        let listener_ready = accepting && it.next().unwrap_or(false);
        let watch_ready: Vec<bool> = it.by_ref().take(self.watches.poll_fds().len()).collect();
        let running_fds = self.running.as_ref().map_or(0, |r| r.poll_fds().len());
        let running_ready = it.by_ref().take(running_fds).any(|r| r);
        let system_fds = self.system.as_ref().map_or(0, |r| r.poll_fds().len());
        let system_ready = it.by_ref().take(system_fds).any(|r| r);
        let conn_ready: Vec<bool> = it.collect();

        if timer_ready {
            self.on_timer();
        }
        if policy_ready && let Some(w) = &mut self.policy_watch {
            let (changed, err) = w.on_ready();
            let now = w.describe();
            if let Some(e) = err {
                self.log.line(&format!("account policy file: {e}"));
            } else if changed {
                self.log
                    .line(&format!("account policy file changed: {now}"));
            }
            if changed {
                self.reload_policy();
            }
        }
        if peers_ready && self.peers.as_ref().is_some_and(Peers::on_ready) {
            self.read_peers();
        }
        for f in self.watches.on_ready(&watch_ready) {
            self.fired(f);
        }
        let now = boot_now();
        if let Some(r) = &mut self.running
            && (running_ready || now >= r.deadline())
            && let Some(done) = r.on_ready(now)
        {
            self.running = None;
            self.finished(done);
        }
        if let Some(r) = &mut self.system
            && (system_ready || now >= r.deadline())
            && let Some(done) = r.on_ready(now)
        {
            self.system = None;
            self.finished(done);
        }
        // Connections first, so a full table frees room before accepting.
        // From the last down: swap_remove moves an already handled one.
        for idx in (0..self.conns.len()).rev() {
            if conn_ready.get(idx).copied().unwrap_or(false) && self.serve(idx) {
                self.conns.swap_remove(idx);
            }
        }
        if listener_ready {
            self.accept();
        }
        let now = boot_now();
        let before = self.conns.len();
        self.conns.retain(|c| c.deadline > now);
        let dropped = before - self.conns.len();
        if dropped > 0 {
            self.log.line(&format!(
                "{dropped} client(s) sent no message within {} s: dropped",
                READ_DEADLINE.as_secs()
            ));
        }
    }

    /// The user typed `bytes`: tells the planner when they hold keys.
    pub fn on_input(&mut self, bytes: &[u8]) {
        let k = keys::classify(bytes);
        if k.interrupt {
            self.apply(Input::Key(Key::Interrupt));
        }
        if k.enter_last {
            self.apply(Input::Key(Key::Enter));
        } else if k.other {
            self.apply(Input::Key(Key::Other));
        }
    }

    /// The session wrote `bytes`: the screen takes every byte, the planner
    /// hears of it only while it reads the screen.
    pub fn on_output(&mut self, bytes: &[u8]) {
        self.screen.feed(bytes);
        if self.planner.reads_screen() {
            self.apply(Input::Output);
        }
    }

    /// The terminal's new size, for the screen.
    pub fn on_resize(&mut self, rows: u16, cols: u16) {
        self.screen.resize(rows, cols);
    }

    /// What the planner typed since the last call, already logged (I3).
    pub fn take_typed(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.typed)
    }

    /// The session exited with `code`.
    pub fn on_exit(&mut self, code: u8) {
        self.log.line(&format!("session exited with status {code}"));
    }

    fn accept(&mut self) {
        while self.accepting() {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if stream.set_nonblocking(true).is_err() {
                        continue;
                    }
                    self.conns.push(Conn {
                        stream,
                        buf: Vec::new(),
                        deadline: boot_now() + READ_DEADLINE,
                        fds: Vec::new(),
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    }

    /// Reads connection `i`; true when it is finished (and should be dropped).
    fn serve(&mut self, i: usize) -> bool {
        match read_conn(&mut self.conns[i]) {
            ReadOutcome::Pending => false,
            ReadOutcome::Closed => true,
            ReadOutcome::TooLong => {
                self.log
                    .line(&format!("message longer than {MAX_LINE} bytes: dropped"));
                true
            }
            ReadOutcome::Line(line) => {
                let fd = self.conns[i].fds.pop();
                let reply = self.handle(&line, fd);
                if std::mem::take(&mut self.hold) {
                    // The reply comes with a later input (Action::Answer).
                    match self.conns[i].stream.try_clone() {
                        Ok(s) => self.held = Some(s),
                        Err(e) => self.log.line(&format!("cannot hold the request: {e}")),
                    }
                    return true;
                }
                // A reply is far smaller than a socket buffer, so one
                // non-blocking write sends it; a client that is gone or
                // does not read loses it.
                let _ = (&self.conns[i].stream).write_all(reply.to_line().as_bytes());
                true
            }
        }
    }

    fn handle(&mut self, line: &[u8], fd: Option<OwnedFd>) -> Reply {
        match Message::parse(line) {
            Err(e) => {
                self.log.line(&format!("message refused: {e}"));
                Reply::Error(e.to_string())
            }
            Ok(Message::Event(Event::Hook(h))) => self.apply(Input::Hook(h)),
            Ok(Message::Event(Event::Snapshot(s))) => self.apply(Input::Snapshot(s)),
            Ok(Message::Request(Request::Status)) => Reply::Status(self.status()),
            Ok(Message::Request(r)) => self.request(r, fd),
        }
    }

    /// A request: what only the wrapper can check (the pidfd came, the
    /// wait file's directory exists), then the planner's answer; the pidfd
    /// stays with the request the planner keeps.
    fn request(&mut self, r: Request, fd: Option<OwnedFd>) -> Reply {
        if let Request::Compact(c) = &r {
            let refuse = if c.wait_pid.is_some() && fd.is_none() {
                Some("--wait-pid came without its pidfd".to_owned())
            } else if let Some(f) = &c.wait_file {
                crate::request::parent_exists(f).err()
            } else {
                None
            };
            if let Some(why) = refuse {
                self.log.line(&format!("compact request rejected: {why}"));
                return Reply::Error(why);
            }
        }
        let compact = matches!(r, Request::Compact(_));
        let cancel = matches!(r, Request::Cancel);
        let reply = self.apply(Input::Request(r));
        if matches!(reply, Reply::Accepted(_)) {
            if compact {
                self.request_pidfd = fd;
            } else if cancel {
                self.request_pidfd = None;
            }
        }
        reply
    }

    fn status(&self) -> serde_json::Value {
        let mut v = self.planner.status_json();
        v["pid"] = std::process::id().into();
        v["version"] = env!("CARGO_PKG_VERSION").into();
        v["cwd"] = self.cwd.clone().into();
        v["log"] = self.log.path().display().to_string().into();
        v["socket"] = self.sock.display().to_string().into();
        v["poweroff"] = self.planner.poweroff_status(boot_now());
        v
    }

    /// Feeds one input to the planner and performs its actions; returns the
    /// planner's reply, else `Ok`.
    fn apply(&mut self, input: Input) -> Reply {
        let actions = self.planner.on_event(input, boot_now());
        self.perform(actions)
    }

    /// Performs the planner's actions in order; returns its reply, else `Ok`.
    fn perform(&mut self, actions: Vec<Action>) -> Reply {
        let mut rearm = false;
        let mut reply = Reply::Ok;
        let mut later = Vec::new();
        let mut read_peers = false;
        for a in actions {
            match a {
                Action::Log(text) => self.log.line(&text),
                Action::SetTimer(kind, at) => {
                    self.deadlines.insert(kind, at);
                    rearm = true;
                }
                Action::Reply(r) => reply = r,
                Action::Write(bytes) => self.typed.extend_from_slice(&bytes),
                Action::Watch(Watch::Pid(pid)) => match self.request_pidfd.take() {
                    Some(fd) => self.watches.pid(pid, fd),
                    // The request is refused without its pidfd, so this
                    // cannot happen; the timeout still ends the wait.
                    None => self
                        .log
                        .line(&format!("no pidfd for pid {pid}: not watched")),
                },
                Action::Watch(Watch::File(f)) => match self.watches.file(&f) {
                    Ok(true) => later.push(Input::FileAppeared(f)),
                    Ok(false) => {}
                    Err(e) => self
                        .log
                        .line(&format!("{e}; the timeout still ends the wait")),
                },
                Action::Unwatch => self.watches.clear(),
                Action::Cswap(c) => {
                    if let Some(done) = self.spawn(Job::Cswap(c)) {
                        later.push(done);
                    }
                }
                Action::AskLogind => {
                    if let Some(done) = self.spawn(Job::Logind) {
                        later.push(done);
                    }
                }
                Action::PowerOff => {
                    if let Some(done) = self.spawn(Job::PowerOff) {
                        later.push(done);
                    }
                }
                Action::Hold => self.hold = true,
                Action::Answer(r) => match self.held.take() {
                    // As in `serve`: one non-blocking write.
                    Some(s) => {
                        let _ = (&s).write_all(r.to_line().as_bytes());
                    }
                    None => self.log.line("no held request to answer"),
                },
                Action::Lock => {
                    let taken = self.lock.try_take().unwrap_or_else(|e| {
                        self.log.line(&format!("cannot take the switch lock: {e}"));
                        false
                    });
                    self.log.line(if taken {
                        "switch lock taken"
                    } else {
                        "switch lock held elsewhere"
                    });
                    later.push(Input::Locked(taken));
                }
                Action::Unlock => {
                    self.lock.release();
                    self.log.line("switch lock released");
                }
                Action::Publish(state) => {
                    if let Some(Err(e)) = self.peers.as_ref().map(|p| p.publish(&state)) {
                        self.log.line(&format!("cannot write the peer file: {e}"));
                    }
                }
                Action::RecordSwitch(r) => {
                    if let Some(Err(e)) = self.peers.as_mut().map(|p| p.record(&r)) {
                        self.log
                            .line(&format!("cannot write the switch record: {e}"));
                    }
                }
                Action::ReadPeers => read_peers = true,
                Action::ReadScreen => later.push(Input::Screen(self.screen.text())),
            }
        }
        if rearm {
            self.arm();
        }
        // The planner is not re-entered while its actions run.
        for input in later {
            self.apply(input);
        }
        if read_peers {
            self.read_peers();
        }
        reply
    }

    /// Starts `job`'s child, already logged by the planner or here (I3);
    /// the input to feed back when it cannot start.
    fn spawn(&mut self, job: Job) -> Option<Input> {
        let (bin, args) = job.command(&self.cswap);
        self.log.line(&format!("running {bin} {}", args.join(" ")));
        let slot_busy = match job {
            Job::Cswap(_) => self.running.is_some(),
            Job::Logind | Job::PowerOff => self.system.is_some(),
        };
        let started = if slot_busy {
            Err(format!("another {bin} command is running"))
        } else {
            Running::start(job, &self.cswap, boot_now(), job.time_limit())
        };
        match started {
            Ok(r) => {
                match job {
                    Job::Cswap(_) => self.running = Some(r),
                    Job::Logind | Job::PowerOff => self.system = Some(r),
                }
                None
            }
            Err(why) => {
                self.log.line(&format!("{bin} failed: {why}"));
                Some(input_of((job, Err(why))))
            }
        }
    }

    /// A child finished: logs it and tells the planner.
    fn finished(&mut self, done: Done) {
        let (job, result) = &done;
        let name = job.name();
        match result {
            Ok(_) => self.log.line(&format!("{name} done")),
            Err(why) => self.log.line(&format!("{name} failed: {why}")),
        }
        self.apply(input_of(done));
    }

    /// A watch fired: tells the planner.
    fn fired(&mut self, f: Fired) {
        let input = match f {
            Fired::Pid(pid) => Input::PidExited(pid),
            Fired::File(path) => Input::FileAppeared(path),
        };
        self.apply(input);
    }

    fn on_timer(&mut self) {
        let mut sink = [0u8; 8];
        let _ = rustix::io::read(&self.timer, &mut sink);
        let now = boot_now();
        let due: Vec<Timer> = self
            .deadlines
            .iter()
            .filter(|(_, at)| **at <= now)
            .map(|(k, _)| *k)
            .collect();
        for kind in due {
            self.deadlines.remove(&kind);
            let input = if kind == Timer::Wall {
                Input::Wall(wall_now())
            } else {
                Input::Timer(kind)
            };
            self.apply(input);
        }
        self.arm();
    }

    /// Arms the timerfd for the earliest deadline, or disarms it.
    fn arm(&mut self) {
        let at = self.deadlines.values().min().copied();
        let value = at.map_or(
            Timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
            |d| Timespec {
                tv_sec: i64::try_from(d.as_secs()).unwrap_or(i64::MAX),
                // A deadline of exactly zero would disarm: never one, since
                // boot time is past zero when the planner runs.
                tv_nsec: i64::from(d.subsec_nanos()),
            },
        );
        let spec = Itimerspec {
            it_interval: Timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
            it_value: value,
        };
        if let Err(e) =
            rustix::time::timerfd_settime(&self.timer, TimerfdTimerFlags::ABSTIME, &spec)
        {
            self.log.line(&format!("cannot arm the timer: {e}"));
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.sock);
        if let Some(f) = &self.settings_file {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// The planner's input for a finished child.
fn input_of((job, result): Done) -> Input {
    match job {
        Job::Cswap(c) => Input::Cswap(c, result),
        Job::Logind => Input::Logind(result),
        Job::PowerOff => Input::PoweredOff(result.map(|_| ())),
    }
}
