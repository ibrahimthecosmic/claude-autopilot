//! The launch rule as the binary uses it.

use claude_autopilot_core::launch::{Invocation, Launch, SUBCOMMANDS, decide};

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
