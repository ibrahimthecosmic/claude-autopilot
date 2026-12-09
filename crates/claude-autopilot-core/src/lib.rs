//! claude-autopilot domain logic, pure: no I/O and no async runtime.
//!
//! The binary crate wires I/O to this crate through plain values and
//! traits, so everything here is testable without a network, a disk or a
//! clock. Spec: specs/README.md "Invariants".

/// A greeting for `name`; a placeholder to replace with the first real type.
#[must_use]
pub fn greeting(name: &str) -> String {
    format!("hello, {name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greets_by_name() {
        assert_eq!(greeting("world"), "hello, world");
    }
}
