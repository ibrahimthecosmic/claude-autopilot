//! The account policy in the planner: the policy in force (none, valid, last good, broken), the current account's mode and threshold, and when a switch-back is due.
//!
//! Spec: specs/accounts.md "Reading it in the wrapper", "The account
//! choice".

use serde_json::{Value, json};

use super::notices::Kind;
use super::{Action, Planner};
use crate::cswap::{self, Rules};
use crate::policy::{MAX_ACCOUNTS, Mode, Policy, PolicyRead, Threshold};

/// The policy in force.
#[derive(Debug, Clone, Default)]
pub(super) enum PolicyState {
    /// No policy file: every account alike.
    #[default]
    None,
    /// The file read is valid.
    Valid(Policy),
    /// The file was rejected (the reason); the last valid one stays.
    LastGood(Policy, String),
    /// The file was rejected and there was no valid one before: no
    /// switching until a valid file, or none, is read.
    Broken(String),
}

impl Planner {
    /// The rules the account choice applies; `None` while the policy is
    /// broken.
    pub(super) fn rules(&self) -> Option<Rules<'_>> {
        let base = self.config.threshold();
        match &self.policy {
            PolicyState::None => Some(Rules { policy: None, base }),
            PolicyState::Valid(p) | PolicyState::LastGood(p, _) => Some(Rules {
                policy: Some(p),
                base,
            }),
            PolicyState::Broken(_) => None,
        }
    }

    /// The current account's threshold (the configuration's while the
    /// policy is broken, or the account's email is unknown and there is
    /// no default).
    pub(super) fn current_threshold(&self) -> Threshold {
        self.rules().map_or(self.config.threshold(), |r| {
            r.threshold(self.limits.email.as_deref())
        })
    }

    /// The current account's mode (`quota` when unknown).
    pub(super) fn current_mode(&self) -> Mode {
        self.rules()
            .map_or(Mode::Quota, |r| r.mode(self.limits.email.as_deref()))
    }

    /// The wrapper read the policy file.
    pub(super) fn on_policy(&mut self, read: PolicyRead, out: &mut Vec<Action>) {
        let old = std::mem::take(&mut self.policy);
        self.policy = match read {
            PolicyRead::Missing => {
                out.push(Action::Log("account policy: no policy file".into()));
                self.policy_noticed = None;
                PolicyState::None
            }
            PolicyRead::Valid(p) => {
                out.push(Action::Log(format!("account policy: {p}")));
                self.policy_noticed = None;
                PolicyState::Valid(p)
            }
            PolicyRead::Rejected(why) => {
                let (next, what) = match old {
                    PolicyState::Valid(p) | PolicyState::LastGood(p, _) => (
                        PolicyState::LastGood(p, why.clone()),
                        format!(
                            "the account policy file was rejected ({why}); the last valid one stays in force"
                        ),
                    ),
                    PolicyState::None | PolicyState::Broken(_) => (
                        PolicyState::Broken(why.clone()),
                        format!(
                            "the account policy file was rejected ({why}); no account switches until it is fixed or removed"
                        ),
                    ),
                };
                if self.policy_noticed.as_deref() == Some(why.as_str()) {
                    out.push(Action::Log(format!("account policy: {what}")));
                } else {
                    self.fail(&what, out);
                    self.policy_noticed = Some(why);
                }
                next
            }
        };
        // A changed threshold applies to the latest counted figures now.
        if let Some(windows) = self.limits.counted {
            self.quota_notice(windows, true, out);
        }
    }

    /// Whether an account check that found nothing exhausted should look
    /// for a switch-back: a policy ranks accounts, the current email is
    /// known, and the current account is not rank 1 or `off`.
    pub(super) fn switch_back_possible(&self) -> bool {
        let Some(rules) = self.rules() else {
            return false;
        };
        let email = self.limits.email.as_deref();
        rules.policy.is_some_and(Policy::any_ranked)
            && email.is_some()
            && rules.mode(email) != Mode::Off
            && rules.rank(email) != Some(1)
    }

    /// Whether a switch-back is due at `wall` (Unix seconds).
    pub(super) fn switch_back_due(&self, wall: i64) -> bool {
        let Some(rules) = self.rules() else {
            return false;
        };
        let emails: Vec<&str> = self.limits.emails.values().map(String::as_str).collect();
        cswap::switch_back_due(
            &rules,
            self.limits.email.as_deref(),
            &emails,
            |e| self.limits.known.get(&e.to_ascii_lowercase()).copied(),
            wall,
        )
    }

    /// Records an account's known available-at (`None`: none known).
    pub(super) fn know(&mut self, email: &str, at: Option<i64>) {
        let key = email.to_ascii_lowercase();
        match at {
            Some(t)
                if self.limits.known.len() < MAX_ACCOUNTS
                    || self.limits.known.contains_key(&key) =>
            {
                self.limits.known.insert(key, t);
            }
            Some(_) => {}
            None => {
                self.limits.known.remove(&key);
            }
        }
    }

    /// The policy for `status`.
    pub(super) fn policy_json(&self) -> Value {
        let (state, reason) = match &self.policy {
            PolicyState::None => ("none", None),
            PolicyState::Valid(_) => ("valid", None),
            PolicyState::LastGood(_, r) => ("last good", Some(r.as_str())),
            PolicyState::Broken(r) => ("broken", Some(r.as_str())),
        };
        let email = self.limits.email.as_deref();
        json!({
            "state": state,
            "rejected": reason,
            "current": {
                "email": email,
                "mode": self.current_mode().word(),
                "rank": self.rules().and_then(|r| r.rank(email)),
                "threshold": self.current_threshold().five_hour,
                "weekly_threshold": self.current_threshold().seven_day,
            },
        })
    }

    /// Clears a pending quota notice whose condition no longer holds.
    pub(super) fn clear_quota(&mut self, out: &mut Vec<Action>) {
        self.clear_notice(Kind::Quota, "below the account's threshold", out);
    }
}
