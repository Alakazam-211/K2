//! The html5ever tokenizer, shared by every reader of untrusted HTML that
//! only needs tokens (no tree): ticket briefs (`feedback_brief`) and link
//! preview page heads (`link_meta`).
//!
//! It switches into the raw-text states for script, style and the other
//! raw-text elements the way the tree builder would, so nothing inside
//! them reads as a tag. Nothing is ever run.

use std::cell::RefCell;

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    BufferQueue, StartTag, Tag, TagToken, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};

/// Run the html5ever tokenizer over `html`, handing each token to `on`.
/// Switches to the raw-text states for script/style/etc. the way the
/// tree builder would, so their contents never read as tags.
pub fn tokenize(html: &str, on: impl FnMut(Token)) {
    struct Sink<F: FnMut(Token)> {
        on: RefCell<F>,
    }
    impl<F: FnMut(Token)> TokenSink for Sink<F> {
        type Handle = ();
        fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
            let raw = match &token {
                TagToken(Tag { kind: StartTag, name, self_closing: false, .. }) => {
                    match &**name {
                        "script" => Some(TokenSinkResult::RawData(RawKind::ScriptData)),
                        "style" | "xmp" | "iframe" | "noembed" | "noframes" | "noscript" => {
                            Some(TokenSinkResult::RawData(RawKind::Rawtext))
                        }
                        "title" | "textarea" => Some(TokenSinkResult::RawData(RawKind::Rcdata)),
                        "plaintext" => Some(TokenSinkResult::Plaintext),
                        _ => None,
                    }
                }
                _ => None,
            };
            (self.on.borrow_mut())(token);
            raw.unwrap_or(TokenSinkResult::Continue)
        }
    }
    let input = BufferQueue::default();
    input.push_back(StrTendril::from(html));
    let tok = Tokenizer::new(Sink { on: RefCell::new(on) }, TokenizerOpts::default());
    let _ = tok.feed(&input);
    tok.end();
}
