// The account-move dialog after a switch the wrapper made.

use std::time::Duration;

use claude_autopilot_core::planner::{
    Action, Cswap, DIALOG_CAP, Input, Key, MESSAGE_REACTION, QUIET, Timer,
};
use claude_autopilot_core::request::Then;
use serde_json::{Value, json};

use crate::limits::{Run, acct};
use crate::support::{compact, ev, idle, timer, written};

fn email(n: u64) -> String {
    format!("user{n}@example.com")
}

fn with_email(mut a: Value, e: &str) -> Value {
    a["email"] = json!(e);
    a
}

/// A run on account 4 whose compaction switched to account 1; the
/// continue message is typed and its Enter pressed, its submit not seen.
fn switched() -> Run {
    let mut r = Run::new();
    r.compact(compact(Then::Continue));
    r.feed(Input::Locked(true));
    r.status(4);
    r.list(&[
        with_email(acct(4, "ok", (95.0, None), (10.0, None)), &email(4)),
        with_email(acct(1, "ok", (10.0, None), (10.0, None)), &email(1)),
    ]);
    r.cswap(Cswap::Switch(1), Ok(String::new()));
    assert!(r.p.reads_screen());
    assert!(r.idle().ends_with('\r'), "the continue message is typed");
    r
}

/// Dialog 1 with option `sel` selected, naming `old` → `new`.
fn first(sel: usize, old: &str, new: &str) -> Vec<String> {
    let options = [
        "Exit Claude Code".to_owned(),
        "Change login".to_owned(),
        format!("Copy to {new} (Org) and continue"),
        format!("Continue, and don't ask again for {old} \u{2192} {new} (Org)"),
    ];
    let mut rows = vec![
        "\u{276f} Autopilot: compaction done. Continue the task.".to_owned(),
        "\u{2594}".repeat(40),
        "  This session belongs to another account".to_owned(),
        String::new(),
        format!("  Started as    {old}"),
        format!("  Logged in as  {new} (Org)"),
        String::new(),
    ];
    for (i, o) in options.iter().enumerate() {
        let mark = if i == sel { '\u{276f}' } else { ' ' };
        rows.push(format!("  {mark} {o}"));
    }
    rows.extend([
        String::new(),
        "  Enter to confirm \u{b7} Esc to exit".to_owned(),
    ]);
    rows
}

/// Dialog 2 with option `sel` selected, naming `new`.
fn second(sel: usize, new: &str) -> Vec<String> {
    let mut rows = vec![
        "\u{2594}".repeat(40),
        format!("  Continue this session as {new} (Org)?"),
        "  Continuing this conversation in a new account shares its history.".to_owned(),
        String::new(),
    ];
    for (i, o) in ["Continue", "Go Back"].iter().enumerate() {
        let mark = if i == sel { '\u{276f}' } else { ' ' };
        rows.push(format!("  {mark} {o}"));
    }
    rows.extend([
        String::new(),
        "  Enter to confirm \u{b7} Esc to cancel".to_owned(),
    ]);
    rows
}

/// Output arrives, goes quiet, and the screen shows `rows`: what the
/// planner wrote in answer.
fn show(r: &mut Run, rows: Vec<String>) -> Vec<u8> {
    let a = r.after(Duration::from_millis(100)).feed(Input::Output);
    assert_eq!(timer(&a, Timer::Screen), Some(r.now + QUIET));
    let a = r.after(QUIET).feed(Input::Timer(Timer::Screen));
    assert!(a.contains(&Action::ReadScreen), "{a:?}");
    written(&r.feed(Input::Screen(rows)))
}

#[test]
fn both_dialogs_are_answered_after_the_wrappers_switch() {
    let mut r = switched();
    let (old, new) = (email(4), email(1));
    for sel in 0..3 {
        assert_eq!(
            show(&mut r, first(sel, &old, &new)),
            b"\x1b[B",
            "Down from {sel}"
        );
        // Output before the key's redraw shows the same selection: no
        // second key.
        assert_eq!(show(&mut r, first(sel, &old, &new)), b"");
    }
    r.actions.clear();
    assert_eq!(show(&mut r, first(3, &old, &new)), b"\r");
    assert_eq!(
        timer(&r.actions, Timer::Reaction),
        Some(r.now + MESSAGE_REACTION),
        "each key restarts the typed message's reaction deadline"
    );
    // The first dialog until its redraw: nothing.
    assert_eq!(show(&mut r, first(3, &old, &new)), b"");
    assert_eq!(show(&mut r, second(1, &new)), b"\x1b[A");
    assert_eq!(show(&mut r, second(0, &new)), b"\r");
    // Done: the screen is no longer answered.
    assert_eq!(show(&mut r, second(0, &new)), b"");
    // Claude Code submits the held message.
    r.feed(ev(
        "UserPromptSubmit",
        &json!({"prompt": claude_autopilot_core::planner::continue_message(None)}),
    ));
    assert!(!r.p.reads_screen());
    assert!(r.failures().is_empty(), "{:?}", r.failures());
    let wrote = String::from_utf8(written(&r.actions)).expect("text");
    assert!(
        wrote.split('\x1b').skip(1).all(|k| k.starts_with('[')),
        "never a bare Esc: {wrote:?}"
    );
}

#[test]
fn a_dialog_naming_other_accounts_is_a_failure_and_no_key() {
    let cases = [
        first(0, "stranger@example.com", &email(1)),
        first(0, &email(4), "stranger@example.com"),
        // A longer address that starts with the right one.
        first(0, &email(4), &format!("{}.evil", email(1))),
        first(0, &email(1), &email(4)),
    ];
    for rows in cases {
        let mut r = switched();
        assert_eq!(show(&mut r, rows), b"");
        assert!(!r.p.reads_screen());
        assert!(
            r.failures()
                .iter()
                .any(|f| f.contains("account-move dialog")),
            "{:?}",
            r.failures()
        );
    }
    // The second dialog naming another account.
    let mut r = switched();
    assert_eq!(show(&mut r, first(3, &email(4), &email(1))), b"\r");
    assert_eq!(show(&mut r, second(1, "stranger@example.com")), b"");
    assert_eq!(r.failures().len(), 1);
}

#[test]
fn the_screen_is_not_read_unless_armed() {
    // No switch: output is not even timed.
    let mut p = idle();
    let a = p.on_event(Input::Output, Duration::from_secs(10));
    assert_eq!(timer(&a, Timer::Screen), None);
    assert!(
        !p.on_event(Input::Timer(Timer::Screen), Duration::from_secs(11))
            .contains(&Action::ReadScreen)
    );
    let rows = first(3, &email(4), &email(1));
    assert!(written(&p.on_event(Input::Screen(rows), Duration::from_secs(12))).is_empty());
    assert!(!p.reads_screen());

    // A switch the wrapper did not make: the user's dialog.
    let mut r = Run::new();
    r.compact(compact(Then::Continue));
    r.feed(Input::Locked(true));
    r.status(1);
    assert!(!r.p.reads_screen());
}

#[test]
fn a_user_key_leaves_the_dialog_to_the_user() {
    let mut r = switched();
    assert_eq!(show(&mut r, first(0, &email(4), &email(1))), b"\x1b[B");
    r.feed(Input::Key(Key::Other));
    assert!(!r.p.reads_screen());
    let a = r.after(Duration::from_millis(100)).feed(Input::Output);
    assert_eq!(timer(&a, Timer::Screen), None);
    assert!(written(&r.feed(Input::Screen(first(1, &email(4), &email(1))))).is_empty());
    assert!(r.failures().is_empty());
}

#[test]
fn a_selection_that_does_not_reach_continue_is_a_failure() {
    let mut r = switched();
    let (old, new) = (email(4), email(1));
    for sel in 0..3 {
        assert_eq!(show(&mut r, first(sel, &old, &new)), b"\x1b[B");
    }
    // A fourth Down would pass the bound.
    assert_eq!(show(&mut r, first(0, &old, &new)), b"");
    assert!(!r.p.reads_screen());
    assert_eq!(r.failures().len(), 1);

    // A missing email: nothing to match the dialog against.
    let mut r = Run::new();
    r.compact(compact(Then::Continue));
    r.feed(Input::Locked(true));
    r.status(4);
    let mut a1 = acct(1, "ok", (10.0, None), (10.0, None));
    a1.as_object_mut().expect("object").remove("email");
    r.list(&[a1]);
    r.cswap(Cswap::Switch(1), Ok(String::new()));
    r.idle();
    assert_eq!(show(&mut r, first(0, &old, &new)), b"");
    assert_eq!(r.failures().len(), 1, "{:?}", r.failures());
}

#[test]
fn no_submit_60_s_after_the_dialog_is_a_failure() {
    let mut r = switched();
    r.actions.clear();
    assert_eq!(show(&mut r, first(0, &email(4), &email(1))), b"\x1b[B");
    let seen = r.now;
    assert_eq!(timer(&r.actions, Timer::Dialog), Some(seen + DIALOG_CAP));
    r.after(DIALOG_CAP.saturating_sub(Duration::from_secs(1)))
        .feed(Input::Timer(Timer::Dialog));
    assert!(r.p.reads_screen());
    r.after(Duration::from_secs(1))
        .feed(Input::Timer(Timer::Dialog));
    assert!(!r.p.reads_screen());
    assert!(
        r.failures().iter().any(|f| f.contains("60 s")),
        "{:?}",
        r.failures()
    );
}
