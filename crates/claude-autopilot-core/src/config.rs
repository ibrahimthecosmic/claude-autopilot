//! The configuration: the values the planner works with, their defaults, and reading them from their sources in order.
//!
//! Spec: specs/autopilot.md "Configuration".

use std::time::Duration;

/// When the context notice is raised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffAt {
    /// `HANDOFF_AT=0`: never.
    Off,
    /// A number of context tokens.
    Tokens(u64),
    /// A percent of `CONTEXT_WINDOW`.
    Percent(u64),
}

/// The values the planner works with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// `IDLE_GUARD`: no typing within this long after a user key.
    pub idle_guard: Duration,
    /// `HANDOFF_AT`.
    pub handoff_at: HandoffAt,
    /// `CONTEXT_WINDOW`: the window `HANDOFF_AT` percentages refer to.
    pub context_window: u64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            idle_guard: Duration::from_secs(30),
            handoff_at: HandoffAt::Tokens(350_000),
            context_window: 1_000_000,
        }
    }
}
