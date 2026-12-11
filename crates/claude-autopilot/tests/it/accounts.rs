//! The account policy end to end: the policy file read and watched by a running wrapper, and `claude-autopilot accounts`.

use std::time::{Duration, Instant};

use crate::compaction::{compaction, request, turn, wait_state};
use crate::limits::{Cswap, account, now, session, snapshot, wait_call};
use crate::session::Session;

/// Waits until the wrapper's `status` shows the policy in `state`.
fn wait_policy(s: &Session, state: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while s.status()["policy"]["state"] != state {
        assert!(
            Instant::now() < deadline,
            "policy never {state}: {}\n{}",
            s.status(),
            s.w.log()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_saved_policy_is_applied_by_a_running_wrapper() {
    let reset = now() + 3600;
    let c = Cswap::new(
        "e2e-policy",
        4,
        &[
            account(1, 10.0, reset),
            account(2, 50.0, reset),
            account(4, 95.0, reset),
        ],
    );
    let mut s = session("e2e-policy", &c, &[]);
    assert_eq!(s.status()["policy"]["state"], "none");
    assert_eq!(s.status()["policy"]["current"]["email"], "a4@x");

    // Saved the way the accounts screen saves, into a directory that did
    // not exist when the wrapper started.
    let dir = s.w.dir.join("xdg-config/claude-autopilot");
    std::fs::create_dir_all(&dir).expect("test dir is writable");
    std::fs::write(dir.join(".accounts.tmp"), "a1@x off\n").expect("write");
    std::fs::rename(dir.join(".accounts.tmp"), dir.join("accounts")).expect("rename");
    wait_policy(&s, "valid");

    // Account 1 has the most quota left but is off: the switch goes to 2.
    snapshot(&mut s, "p1", 95.0, reset);
    turn(&mut s, "more work");
    wait_state(&s, "Idle");
    let instructions = "Keep: the POLICYMARK task";
    request(&s, &[], instructions);
    compaction(&mut s, instructions);
    wait_call(&c, &s, "switch 2");
    assert!(
        !c.calls().iter().any(|l| l == "switch 1"),
        "{:?}",
        c.calls()
    );
    let log = s.w.log();
    assert!(log.contains("account policy: off a1@x"), "{log}");

    // An invalid save is rejected; the valid policy stays.
    std::fs::write(dir.join("accounts"), "nonsense\n").expect("write");
    wait_policy(&s, "last good");
    s.exit();
}

/// A policy file `text` under a fresh test config directory; that directory.
fn policy_home(name: &str, text: &str) -> std::path::PathBuf {
    let home = crate::harness::test_dir(&format!("{name}-xdg"));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join("claude-autopilot")).expect("test dir is writable");
    std::fs::write(home.join("claude-autopilot/accounts"), text).expect("write");
    home
}

fn list(home: &std::path::Path, cswap: &str) -> (u8, String) {
    let home = home.display().to_string();
    let (out, _) = crate::harness::client(
        &["accounts", "--list"],
        &[("XDG_CONFIG_HOME", &home), ("CSWAP", cswap)],
        b"",
    );
    let code = u8::try_from(out.status.code().expect("exited")).expect("small");
    (code, String::from_utf8(out.stdout).expect("UTF-8"))
}

#[test]
fn list_prints_the_policy() {
    let reset = now() + 3600;
    let c = Cswap::new(
        "list-policy",
        2,
        &[
            account(1, 10.0, reset),
            account(2, 20.0, reset),
            account(3, 30.0, reset),
        ],
    );
    let home = policy_home("list-policy", "a2@x ranked\na1@x off warn=95\n");
    let (code, text) = list(&home, &c.bin());
    assert_eq!(code, 0, "{text}");
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].starts_with("rank"), "{text}");
    let row = |email: &str| -> Vec<&str> {
        lines
            .iter()
            .find(|l| l.contains(email))
            .unwrap_or_else(|| panic!("{email} in {text}"))
            .split_whitespace()
            .collect()
    };
    assert_eq!(row("a2@x")[..3], ["1", "2", "a2@x"], "{text}");
    assert!(row("a2@x").contains(&"active"), "{text}");
    assert_eq!(row("a3@x")[..3], ["quota", "3", "a3@x"], "{text}");
    assert_eq!(row("a1@x")[..3], ["off", "1", "a1@x"], "{text}");
    assert!(row("a1@x").contains(&"95"), "{text}");
    assert!(row("a3@x").contains(&"90*"), "{text}");
    assert!(text.contains(": valid"), "{text}");
    assert!(text.contains("default threshold 90% (built-in)"), "{text}");
    assert_eq!(c.calls(), ["list --json"], "one list, nothing else");
}

#[test]
fn list_exits_1_on_an_invalid_file() {
    let reset = now() + 3600;
    let c = Cswap::new("list-invalid", 2, &[account(2, 20.0, reset)]);
    let home = policy_home("list-invalid", "a2@x sometimes\n");
    let (code, text) = list(&home, &c.bin());
    assert_eq!(code, 1, "{text}");
    assert!(
        text.contains("rejected: line 1: unknown mode `sometimes`"),
        "{text}"
    );
    // cswap failing: the policy's own lines, and exit 1.
    let home = policy_home("list-nocswap", "a2@x ranked\n");
    let (code, text) = list(&home, "/nonexistent/cswap");
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("cswap list failed"), "{text}");
    assert!(text.contains("a2@x"), "{text}");
}

/// The accounts screen on a test pty, with the fake cswap `c`.
fn screen(name: &str, c: &Cswap) -> crate::harness::Wrapped {
    let fake = crate::harness::fake_claude(name);
    let bin = c.bin();
    let mut w = crate::harness::start_with(&fake, &["accounts"], 24, 100, &[("CSWAP", &bin)]);
    w.expect("claude-autopilot accounts");
    w.expect("a3@x");
    w
}

fn cooked(w: &crate::harness::Wrapped) -> bool {
    let t = rustix::termios::tcgetattr(&w.master).expect("termios");
    t.local_modes
        .contains(rustix::termios::LocalModes::ICANON | rustix::termios::LocalModes::ECHO)
}

#[test]
fn screen_edits_and_saves() {
    let reset = now() + 3600;
    let c = Cswap::new(
        "screen-edit",
        2,
        &[
            account(1, 10.0, reset),
            account(2, 20.0, reset),
            account(3, 30.0, reset),
        ],
    );
    let mut w = screen("screen-edit", &c);
    // a1 ranked; a3 off; a2's threshold 95; save; quit.
    w.send(b"p");
    w.send(b"jjx");
    w.send(b"kt95\r");
    w.send(b"s");
    w.expect("saved; running sessions apply it");
    w.send(b"q");
    assert_eq!(w.exit_code().expect("exits"), 0, "{}", w.output);
    assert!(w.output.contains("\x1b[?1049l"));
    let file = w.dir.join("xdg-config/claude-autopilot/accounts");
    let text = std::fs::read_to_string(&file).expect("saved");
    let lines: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
    assert_eq!(
        lines,
        ["a1@x ranked", "a2@x quota warn=95", "a3@x off"],
        "{text}"
    );
    let mode = std::os::unix::fs::PermissionsExt::mode(
        &std::fs::metadata(&file).expect("file").permissions(),
    );
    assert_eq!(mode & 0o777, 0o600);
    assert!(
        std::fs::read_dir(file.parent().expect("dir"))
            .expect("dir")
            .all(|e| !e
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")),
        "no temporary file left"
    );
    assert!(cooked(&w));
}

#[test]
fn screen_sets_a_weekly_threshold() {
    let reset = now() + 3600;
    let c = Cswap::new(
        "screen-weekly",
        2,
        &[
            account(1, 10.0, reset),
            account(2, 20.0, reset),
            account(3, 30.0, reset),
        ],
    );
    let mut w = screen("screen-weekly", &c);
    // a1's weekly 97; the default weekly 95; save; quit.
    w.send(b"w97\r");
    w.send(b"W95\r");
    w.expect("weekly 95%");
    w.send(b"s");
    w.expect("saved; running sessions apply it");
    w.send(b"q");
    assert_eq!(w.exit_code().expect("exits"), 0, "{}", w.output);
    let file = w.dir.join("xdg-config/claude-autopilot/accounts");
    let text = std::fs::read_to_string(&file).expect("saved");
    let lines: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
    assert_eq!(
        lines,
        ["default weekly=95", "a1@x quota weekly=97"],
        "{text}"
    );
    assert!(cooked(&w));
}

#[test]
fn list_shows_weekly_thresholds() {
    let reset = now() + 3600;
    let c = Cswap::new(
        "list-weekly",
        2,
        &[account(1, 10.0, reset), account(2, 20.0, reset)],
    );
    let home = policy_home("list-weekly", "default weekly=95\na1@x quota warn=80\n");
    let (code, text) = list(&home, &c.bin());
    assert_eq!(code, 0, "{text}");
    let row = |email: &str| -> Vec<&str> {
        text.lines()
            .find(|l| l.contains(email))
            .unwrap_or_else(|| panic!("{email} in {text}"))
            .split_whitespace()
            .collect()
    };
    assert!(row("a1@x").contains(&"80"), "warn covers both: {text}");
    assert!(row("a2@x").contains(&"90/95*"), "{text}");
    assert!(
        text.contains("default threshold 90%, weekly 95% (policy file)"),
        "{text}"
    );
}

#[test]
fn screen_restores_the_terminal() {
    let reset = now() + 3600;
    let c = Cswap::new(
        "screen-restore",
        2,
        &[account(2, 20.0, reset), account(3, 30.0, reset)],
    );
    // Ctrl-C, with a change unsaved: no file written.
    let mut w = screen("screen-restore", &c);
    assert!(w.output.contains("\x1b[?1049h"), "alternate screen entered");
    w.send(b"p\x03");
    assert_eq!(w.exit_code().expect("exits"), 0);
    assert!(w.output.contains("\x1b[?1049l"), "{:?}", w.output);
    assert!(w.output.contains("\x1b[?25h"));
    assert!(cooked(&w));
    assert!(!w.dir.join("xdg-config/claude-autopilot/accounts").exists());
    // SIGTERM: restored too, exit 128 + 15.
    let mut w = screen("screen-restore-term", &c);
    w.signal(rustix::process::Signal::TERM);
    assert_eq!(w.exit_code().expect("exits"), 143);
    assert!(w.output.contains("\x1b[?1049l"), "{:?}", w.output);
    assert!(cooked(&w));
}
