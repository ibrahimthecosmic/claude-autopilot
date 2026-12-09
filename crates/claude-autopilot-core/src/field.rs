//! A figure read from Claude Code's JSON: known, `null`, or bad (missing or ill-typed), so a decision needing it can refuse an unknown.
//!
//! Spec: specs/autopilot.md "Hooks and status line".

use serde_json::Value;

/// One value read from Claude Code's JSON.
///
/// `Null` and `Bad` are both unknown; they differ only in whether the
/// wrapper logs it: `null` is a documented state (no usage before the first
/// request, none right after a compaction), a missing or ill-typed field is
/// a format the wrapper does not recognise.
#[derive(Debug, Clone, PartialEq)]
pub enum Field<T> {
    /// Present with the expected type.
    Known(T),
    /// Present as `null` (or under a parent that is `null`).
    Null,
    /// Missing, or of another type.
    Bad,
}

impl<T> Field<T> {
    /// The value, when known.
    #[must_use]
    pub fn known(&self) -> Option<&T> {
        match self {
            Field::Known(v) => Some(v),
            Field::Null | Field::Bad => None,
        }
    }

    /// Whether the field was missing or ill-typed (worth a log line).
    #[must_use]
    pub fn is_bad(&self) -> bool {
        matches!(self, Field::Bad)
    }
}

/// Walks `path` from `v`: `Ok(value)`, or `Err(field)` for a missing (`Bad`)
/// or `null` (`Null`) step on the way.
fn walk<'a, T>(v: &'a Value, path: &[&str]) -> Result<&'a Value, Field<T>> {
    let mut cur = v;
    for key in path {
        if cur.is_null() {
            return Err(Field::Null);
        }
        cur = cur.get(*key).ok_or(Field::Bad)?;
    }
    if cur.is_null() {
        return Err(Field::Null);
    }
    Ok(cur)
}

/// A string at `path`.
pub(crate) fn string(v: &Value, path: &[&str]) -> Field<String> {
    match walk(v, path) {
        Ok(Value::String(s)) => Field::Known(s.clone()),
        Ok(_) => Field::Bad,
        Err(f) => f,
    }
}

/// A non-negative integer at `path`.
pub(crate) fn uint(v: &Value, path: &[&str]) -> Field<u64> {
    match walk(v, path) {
        Ok(n) => n.as_u64().map_or(Field::Bad, Field::Known),
        Err(f) => f,
    }
}

/// A finite number at `path`.
pub(crate) fn number(v: &Value, path: &[&str]) -> Field<f64> {
    match walk(v, path) {
        Ok(n) => n
            .as_f64()
            .filter(|x| x.is_finite())
            .map_or(Field::Bad, Field::Known),
        Err(f) => f,
    }
}

/// Unix epoch seconds at `path`: an integer, or a number whose fraction is
/// dropped.
pub(crate) fn epoch_seconds(v: &Value, path: &[&str]) -> Field<i64> {
    match walk(v, path) {
        Ok(n) => {
            if let Some(i) = n.as_i64() {
                return Field::Known(i);
            }
            match n.as_f64() {
                // The range check makes the cast exact up to the dropped fraction.
                #[allow(clippy::cast_possible_truncation)]
                Some(x) if x.is_finite() && x.abs() < 1e15 => Field::Known(x.trunc() as i64),
                _ => Field::Bad,
            }
        }
        Err(f) => f,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn missing_is_bad_null_is_null_wrong_type_is_bad() {
        let v = json!({"a": {"b": "x", "n": null, "i": 3}, "z": null});
        assert_eq!(string(&v, &["a", "b"]), Field::Known("x".into()));
        assert_eq!(string(&v, &["a", "missing"]), Field::Bad);
        assert_eq!(string(&v, &["a", "n"]), Field::Null);
        assert_eq!(string(&v, &["a", "i"]), Field::Bad);
        // A null parent makes its children null, not bad.
        assert_eq!(string(&v, &["z", "b"]), Field::<String>::Null);
    }

    #[test]
    fn numbers() {
        let v = json!({"u": 5, "neg": -1, "f": 23.5, "t": 1_738_425_600.7, "s": "1"});
        assert_eq!(uint(&v, &["u"]), Field::Known(5));
        assert_eq!(uint(&v, &["neg"]), Field::Bad);
        assert_eq!(number(&v, &["f"]), Field::Known(23.5));
        assert_eq!(number(&v, &["s"]), Field::Bad);
        assert_eq!(epoch_seconds(&v, &["t"]), Field::Known(1_738_425_600));
        assert_eq!(epoch_seconds(&v, &["u"]), Field::Known(5));
        assert_eq!(epoch_seconds(&v, &["s"]), Field::Bad);
    }
}
