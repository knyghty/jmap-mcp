//! One-time tokens that confirm an outgoing message when the client cannot ask the user directly.

use core::{hash::BuildHasher as _, time::Duration};
use std::{
    collections::HashMap,
    hash::RandomState,
    sync::{Mutex, PoisonError},
    time::Instant,
};

/// How long a token stays valid.
const LIFETIME: Duration = Duration::from_secs(600);

/// What a token approves: one action on one account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approval {
    /// Account ID.
    pub account_id: String,
    /// The action with every argument that changes what is sent, such as
    /// `send <email id> as <identity id> at <time>`.
    pub action: String,
    /// Connection name.
    pub connection: String,
}

/// Tokens issued and not yet used.
#[derive(Debug, Default)]
pub struct Confirmations {
    /// Pending approvals by token, with their expiry times.
    pending: Mutex<HashMap<String, (Approval, Instant)>>,
}

impl Confirmations {
    /// Issues a single-use token for an approval.
    pub fn issue(&self, approval: Approval) -> String {
        let token = format!(
            "{:016x}{:016x}",
            RandomState::new().hash_one(0_u8),
            RandomState::new().hash_one(1_u8)
        );
        let now = Instant::now();
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending.retain(|_, (_, expires)| *expires > now);
        pending.insert(
            token.clone(),
            (approval, now.checked_add(LIFETIME).unwrap_or(now)),
        );
        token
    }

    /// Uses up a token and returns whether it approves exactly this action.
    pub fn redeem(&self, token: &str, approval: &Approval) -> bool {
        let found = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(token);
        found.is_some_and(|(issued, expires)| expires > Instant::now() && issued == *approval)
    }
}

#[cfg(test)]
mod tests {
    use super::{Approval, Confirmations};

    fn approval(action: &str) -> Approval {
        Approval {
            account_id: "a".to_owned(),
            action: action.to_owned(),
            connection: "c".to_owned(),
        }
    }

    #[test]
    fn token_works_once() {
        let confirmations = Confirmations::default();
        let token = confirmations.issue(approval("e"));
        assert!(confirmations.redeem(&token, &approval("e")));
        assert!(!confirmations.redeem(&token, &approval("e")));
    }

    #[test]
    fn token_is_bound_to_the_draft() {
        let confirmations = Confirmations::default();
        let token = confirmations.issue(approval("e"));
        assert!(!confirmations.redeem(&token, &approval("other")));
        assert!(!confirmations.redeem(&token, &approval("e")));
    }

    #[test]
    fn tokens_differ() {
        let confirmations = Confirmations::default();
        assert_ne!(
            confirmations.issue(approval("e")),
            confirmations.issue(approval("e"))
        );
    }
}
