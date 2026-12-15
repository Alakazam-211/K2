//! Helpers for a multiplexer that hosts inner panes (spec §6.4).
//!
//! A multiplexer ends OSC 5377 at each inner pane: it is the host for the
//! pane's program (its own [`HostSession`](crate::HostSession) and
//! [`NoticeQueue`](crate::NoticeQueue) per pane) and never forwards a pane's
//! `subscribe` to the terminal outside. These helpers give each pane its own
//! counters and combine what the outer clients see.

/// What one outer client reports about its own viewers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ClientView {
    /// The client's attached viewers (its own `presence` `viewers`).
    pub viewers: u32,
    /// True when the client is active (one of its viewers holds focus or
    /// control) and this pane is the focused pane in that client. A client
    /// that shows the pane unfocused passes `false`.
    pub active: bool,
}

/// The `viewers` and `active` to report to an inner pane, from every outer
/// client currently showing that pane: the viewers added up (saturating),
/// and active if any client with a viewer is active. A client with no
/// viewers adds nothing, so it can never take the pane to `viewers=0` while
/// another client still shows it.
///
/// ```
/// use osc_5377::mux::{combine_views, ClientView};
///
/// let hidden = ClientView { viewers: 0, active: false };
/// let shown = ClientView { viewers: 1, active: true };
/// assert_eq!(combine_views([hidden, shown]), ClientView { viewers: 1, active: true });
/// assert_eq!(combine_views([]), ClientView::default());
/// ```
pub fn combine_views<I>(views: I) -> ClientView
where
    I: IntoIterator<Item = ClientView>,
{
    views
        .into_iter()
        .fold(ClientView::default(), |acc, view| ClientView {
            viewers: acc.viewers.saturating_add(view.viewers),
            active: acc.active || (view.active && view.viewers > 0),
        })
}

/// One inner pane's own `gen`, `pseq` and `rseq`, independent of the outer
/// terminal's and of every other pane's. Each `next_*` returns the next
/// value, starting at 1 and stopping at `u64::MAX` (where every later notice
/// reads as stale, rather than wrapping to look new).
///
/// All three must survive the multiplexer's own restarts, together: save
/// [`gen`](PaneCounters::gen), [`pseq`](PaneCounters::pseq) and
/// [`rseq`](PaneCounters::rseq) with the pane and restore them with
/// [`resume`](PaneCounters::resume). Programs never reset the values they
/// last saw, so counters that restarted at 1 would read as stale. Where they
/// are stored is the embedding host's choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PaneCounters {
    gen: u64,
    pseq: u64,
    rseq: u64,
}

impl PaneCounters {
    /// Fresh counters for a new pane.
    pub const fn new() -> Self {
        PaneCounters {
            gen: 0,
            pseq: 0,
            rseq: 0,
        }
    }

    /// Counters for a pane that already sent up to these values.
    pub const fn resume(gen: u64, pseq: u64, rseq: u64) -> Self {
        PaneCounters { gen, pseq, rseq }
    }

    /// The last `gen` issued (0 before the first).
    pub const fn gen(&self) -> u64 {
        self.gen
    }

    /// The last `pseq` issued (0 before the first).
    pub const fn pseq(&self) -> u64 {
        self.pseq
    }

    /// The last `rseq` issued (0 before the first).
    pub const fn rseq(&self) -> u64 {
        self.rseq
    }

    /// The `gen` for the pane's next `attached`.
    pub fn next_gen(&mut self) -> u64 {
        self.gen = self.gen.saturating_add(1);
        self.gen
    }

    /// The `pseq` for the pane's next `presence`.
    pub fn next_pseq(&mut self) -> u64 {
        self.pseq = self.pseq.saturating_add(1);
        self.pseq
    }

    /// The `rseq` for the pane's next `repaint`.
    pub fn next_rseq(&mut self) -> u64 {
        self.rseq = self.rseq.saturating_add(1);
        self.rseq
    }
}
