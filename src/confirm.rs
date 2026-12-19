//! One-time tokens that confirm a send when the client cannot ask the user directly.

use core::{hash::BuildHasher as _, time::Duration};
use std::{
    collections::HashMap,
    hash::RandomState,
    sync::{Mutex, PoisonError},
    time::Instant,
};

/// How long a token stays valid.
const LIFETIME: Duration = Duration::from_secs(600);

/// What a token approves: one draft, sent from one identity of one account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approval {
    /// Account ID.
    pub account_id: String,
    /// Connection name.
    pub connection: String,
    /// Message ID of the draft. JMAP messages are immutable, so the ID fixes the content.
    pub email_id: String,
    /// Identity ID to send as.
    pub identity_id: String,
    /// When the server is to release the message, as a Unix timestamp. `None` means now.
    pub send_at: Option<i64>,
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

    /// Uses up a token and returns whether it approves exactly this send.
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

    fn approval(email_id: &str) -> Approval {
        Approval {
            account_id: "a".to_owned(),
            connection: "c".to_owned(),
            email_id: email_id.to_owned(),
            identity_id: "i".to_owned(),
            send_at: None,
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
