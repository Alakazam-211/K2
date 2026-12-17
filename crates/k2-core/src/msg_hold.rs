//! A message K2 holds for an agent: the one time limit, and the words its
//! sender and its recipient read. Neutral on purpose: a message held
//! because a prompt is open on the agent's screen (the daemon's
//! `held_messages`) and one held in an agent's pane end the same way and
//! say the same things.
//!
//! A sender who is told "held" is told success. From then on the message
//! must reach the agent or the recipient's inbox, and if it reaches
//! neither, the sender must hear of it ([`Landed::tells_sender`]).

use crate::{cli_name, product_name};

/// The one limit: a message is held at most this long, counted from its
/// send. Then it goes to the recipient's inbox.
pub const HELD_MAX_AGE_MS: i64 = 24 * 60 * 60 * 1000;

/// How long, after a held message gave up on the agent, its inbox item is
/// tried again when it can't be written (a full disk, say).
pub const INBOX_TRIES_MAX_AGE_MS: i64 = HELD_MAX_AGE_MS;

/// How long between two tries of that inbox item.
pub const INBOX_RETRY_EVERY_MS: i64 = 5 * 60 * 1000;

/// Why a message held over [`HELD_MAX_AGE_MS`] was given up.
pub const HELD_TOO_LONG: &str = "held over 24 hours and never taken by the agent";

/// The delivery row's reason between giving up on the agent and the inbox
/// item: the row still reads held, its outcome isn't known yet.
pub const MOVING_REASON: &str = "it didn't reach the agent; being moved to the recipient's inbox";

/// Why a message is held when a prompt is open in the agent's terminal.
pub const HELD_AT_PROMPT: &str = "waiting for a permission prompt to be answered";

/// A Postal message typed at a prompt, its Enter held, that a restart
/// settled to the inbox: its agent's session may have lived through the
/// restart with the text still typed at its prompt. The inbox item says
/// this above the message.
pub const MAY_ALREADY_BE_TYPED: &str = concat!(
    "This message may already be typed into the agent's terminal: ",
    crate::product_name!(),
    " restarted while it waited there for a prompt to be answered, so it was put in the inbox too. Check the terminal before acting on it."
);

/// What its sender is told, after [`HELD_AT_PROMPT`].
pub const HELD_AT_PROMPT_HINT: &str = concat!(
    "the agent has a question open on its screen (a permission prompt or a menu), so nothing was typed; ",
    product_name!(),
    " delivers the message when that's answered, or puts it in the recipient's inbox after 24 hours. Don't send it again. `",
    cli_name!(),
    " msg show <id>` says where it is."
);

/// `msg_deliveries.landed` of a message that ended in the recipient's inbox.
pub const LANDED_IN_INBOX: &str = r#"{"inbox":true}"#;

/// Where a message that didn't reach the agent ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Landed {
    /// In the recipient's inbox.
    Inbox,
    /// It reached neither the agent nor its inbox.
    Nowhere,
}

impl Landed {
    /// Does the sender get a line pushed to it? Only when the message
    /// reached nowhere; one in the inbox is told by its delivery row alone.
    pub fn tells_sender(self) -> bool {
        matches!(self, Landed::Nowhere)
    }

    /// The outcome's reason on the delivery row: `why` it didn't reach the
    /// agent, and where it is now.
    pub fn reason(self, why: &str) -> String {
        match self {
            Landed::Inbox => format!("{why}; the message is in the recipient's inbox, so it needn't be sent again"),
            Landed::Nowhere => format!(
                concat!(
                    "{why}; the message reached neither the agent nor its inbox, and ",
                    product_name!(),
                    " won't try again: send it again if it still matters"
                ),
                why = why
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_say_where_the_message_is() {
        assert_eq!(
            Landed::Inbox.reason(HELD_TOO_LONG),
            "held over 24 hours and never taken by the agent; the message is in the recipient's inbox, so it needn't be sent again"
        );
        let nowhere = Landed::Nowhere.reason("the workspace is gone");
        assert!(nowhere.starts_with("the workspace is gone; the message reached neither the agent nor its inbox, and "), "{nowhere}");
        assert!(nowhere.ends_with(" won't try again: send it again if it still matters"), "{nowhere}");
        assert!(Landed::Nowhere.tells_sender() && !Landed::Inbox.tells_sender());
    }
}
