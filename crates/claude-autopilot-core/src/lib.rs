//! claude-autopilot domain logic, pure: no I/O and no async runtime.
//!
//! The binary crate wires I/O to this crate through plain values, so
//! everything here is testable without a terminal, a socket or a clock.
//! Spec: specs/autopilot.md "Design".

pub mod accounts_editor;
pub mod accounts_view;
pub mod config;
pub mod cswap;
pub mod field;
pub mod hook;
pub mod keys;
pub mod launch;
pub mod planner;
pub mod policy;
pub mod protocol;
pub mod request;
pub mod screen;
pub mod settings;
pub mod snapshot;
pub mod status;
pub mod utc;
