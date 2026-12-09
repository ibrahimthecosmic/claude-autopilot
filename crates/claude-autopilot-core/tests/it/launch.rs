//! The launch rule as the binary uses it.

use claude_autopilot_core::launch::{
    ALLOW_POWEROFF, Invocation, Launch, SUBCOMMANDS, decide, take_allow_poweroff,
};

#[test]
fn every_listed_subcommand_execs_directly() {
    for s in SUBCOMMANDS {
        let a = vec![(*s).to_owned()];
        let inv = Invocation {
            args: &a,
            stdin_tty: true,
            stdout_tty: true,
            switch: None,
            nested: false,
        };
        assert_eq!(decide(&inv), Launch::Direct, "{s}");
    }
}

#[test]
fn allow_poweroff_is_the_wrappers_own_argument() {
    let mut a: Vec<String> = ["--model", "opus", ALLOW_POWEROFF, "fix it", ALLOW_POWEROFF]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    // It does not change how the session is launched.
    let inv = Invocation {
        args: &a,
        stdin_tty: true,
        stdout_tty: true,
        switch: None,
        nested: false,
    };
    assert_eq!(decide(&inv), Launch::Wrapped);
    assert!(take_allow_poweroff(&mut a));
    assert_eq!(a, ["--model", "opus", "fix it"]);
    assert!(!take_allow_poweroff(&mut a));
    assert_eq!(a.len(), 3);
}
