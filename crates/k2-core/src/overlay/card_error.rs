//! Why a card call did not go through: the card's rules refused it, or the
//! store did not take it. The two are different answers to the person or
//! agent who made the call (a refusal is final, a store failure can be
//! tried again), so they are different variants and no caller has to read
//! the words to tell them apart.

/// The error of the card calls a route answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardError {
    /// A rule: not pending, not an option, an empty prompt, no such card…
    Refused(String),
    /// The store or the catalog failed: open, read, write, a full disk.
    Store(String),
}

impl CardError {
    pub fn refused(why: impl Into<String>) -> CardError {
        CardError::Refused(why.into())
    }
}

impl std::ops::Deref for CardError {
    type Target = str;
    fn deref(&self) -> &str {
        match self {
            CardError::Refused(e) | CardError::Store(e) => e,
        }
    }
}

impl std::fmt::Display for CardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self)
    }
}

/// Equal to a rule's words only when a rule refused, never when the store
/// failed with the same words.
impl PartialEq<&str> for CardError {
    fn eq(&self, other: &&str) -> bool {
        matches!(self, CardError::Refused(e) if e == other)
    }
}

/// For callers that only log the error or pass it on.
impl From<CardError> for String {
    fn from(e: CardError) -> String {
        match e {
            CardError::Refused(e) | CardError::Store(e) => e,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_store_failure_never_equals_a_rule() {
        assert_eq!(CardError::refused("card is not pending"), "card is not pending");
        assert_ne!(CardError::Store("card is not pending".into()), "card is not pending");
    }
}
