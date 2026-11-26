//! Live fence state and the self-reported rule (pack §3.6, F-1, F1-r).
//!
//! "Fenced" comes from live sessions only, never from
//! `projects.isolation_mode`. K2's per-session `FenceState` record is a
//! 0.46.19 item; the daemon supplies sessions through [`FenceSource`]. Until
//! it exists, every live session reads "unfenced (no record)". A source that
//! can't be read reads unknown, never fenced.

use std::path::{Path, PathBuf};

use super::framework::{CollectError, Platform};
use super::redact::longest_component_prefix;

/// What the fence did for one session at spawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FenceState {
    /// Fenced (or jailed); `mode` is the socket-block mode.
    Fenced { mode: String },
    /// Unfenced, with the daemon's reason.
    Unfenced { reason: String },
    /// No record (a build without the field, or a record that failed the
    /// adoption check). Counts as unfenced.
    NoRecord,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionKind {
    /// An agent's own session (keyed by workspace).
    Agent,
    /// A Cmd+T tab (keyed by terminal id; mapped by folder).
    Tab,
    /// A worktree chat (keyed by terminal id; mapped by folder).
    Worktree,
}

/// One live session as the daemon reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveSession {
    pub kind: SessionKind,
    /// Set for agent sessions; tabs and worktree chats are mapped by folder.
    pub workspace_id: Option<String>,
    /// The folder the session started in.
    pub start_dir: Option<PathBuf>,
    pub fence: FenceState,
}

/// The daemon's live sessions with their fence records.
pub trait FenceSource: Send + Sync {
    fn live_sessions(&self) -> Result<Vec<LiveSession>, CollectError>;
}

/// No fence source wired: the fence state is unknown (never fenced).
pub struct NoFenceSource;

impl FenceSource for NoFenceSource {
    fn live_sessions(&self) -> Result<Vec<LiveSession>, CollectError> {
        Err(CollectError::unavailable("live session fence state isn't available"))
    }
}

/// Reason for a session with no fence record.
pub const NO_RECORD: &str = "unfenced (no record)";
/// Reason for a macOS session (the fence is Linux only).
pub const MAC_UNFENCED: &str = "The fence isn't available on macOS, so this agent runs unfenced.";
/// Reason for an agent with no live session.
pub const NOT_RUNNING: &str = "Not running; fence state is set at session start.";

/// An agent's fence state, from its live sessions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentFence {
    /// Every live session runs fenced.
    Fenced,
    /// A live session runs unfenced, or has no record.
    Unfenced { reason: String },
    /// No live session.
    NotRunning,
    /// The session list couldn't be read.
    Unknown,
}

impl AgentFence {
    /// For the self-reported rule only `Fenced` counts as fenced: an agent
    /// that isn't running could have written its records in an earlier,
    /// unfenced session, and an unreadable state never reads fenced.
    pub fn counts_as_unfenced(&self) -> bool {
        !matches!(self, AgentFence::Fenced)
    }
}

/// The live sessions, read once per run.
#[derive(Clone, Debug)]
pub struct FenceSnapshot {
    pub platform: Platform,
    /// None when the source couldn't be read.
    sessions: Option<Vec<LiveSession>>,
}

impl FenceSnapshot {
    pub fn read(source: &dyn FenceSource, platform: Platform) -> Self {
        Self { platform, sessions: source.live_sessions().ok() }
    }

    pub fn from_sessions(platform: Platform, sessions: Vec<LiveSession>) -> Self {
        Self { platform, sessions: Some(sessions) }
    }

    pub fn unreadable(platform: Platform) -> Self {
        Self { platform, sessions: None }
    }

    pub fn is_readable(&self) -> bool {
        self.sessions.is_some()
    }

    /// The workspace a session belongs to: its own id, else the workspace
    /// whose root is the longest whole-component prefix of its start folder.
    pub fn workspace_of<'a>(&self, s: &'a LiveSession, roots: &'a [(String, PathBuf)]) -> Option<&'a str> {
        if let Some(ws) = s.workspace_id.as_deref() {
            return Some(ws);
        }
        let dir = s.start_dir.as_deref()?;
        longest_component_prefix(dir, roots.iter().map(|(id, p)| (id.as_str(), p.as_path())))
    }

    /// `ws_id`'s fence state. `roots` maps tabs and worktree chats to a
    /// workspace by folder.
    pub fn agent(&self, ws_id: &str, roots: &[(String, PathBuf)]) -> AgentFence {
        let Some(sessions) = &self.sessions else { return AgentFence::Unknown };
        let mine: Vec<&LiveSession> =
            sessions.iter().filter(|s| self.workspace_of(s, roots) == Some(ws_id)).collect();
        if mine.is_empty() {
            return AgentFence::NotRunning;
        }
        if self.platform == Platform::MacOs {
            return AgentFence::Unfenced { reason: MAC_UNFENCED.to_string() };
        }
        for s in &mine {
            match &s.fence {
                FenceState::Fenced { .. } => {}
                FenceState::Unfenced { reason } => return AgentFence::Unfenced { reason: reason.clone() },
                FenceState::NoRecord => return AgentFence::Unfenced { reason: NO_RECORD.to_string() },
            }
        }
        AgentFence::Fenced
    }

    /// True when any of `agents` counts as unfenced (the B-6 / B-7 rule:
    /// "while any agent on the server is unfenced").
    pub fn any_unfenced<'a>(&self, agents: impl IntoIterator<Item = &'a str>, roots: &[(String, PathBuf)]) -> bool {
        agents.into_iter().any(|ws| self.agent(ws, roots).counts_as_unfenced())
    }

    /// Sessions tied to no workspace (the `agents.isolation` server item).
    pub fn unmapped<'a>(&'a self, roots: &'a [(String, PathBuf)]) -> Vec<&'a LiveSession> {
        match &self.sessions {
            Some(s) => s.iter().filter(|s| self.workspace_of(s, roots).is_none()).collect(),
            None => Vec::new(),
        }
    }
}

/// Convenience for collectors: a session's start folder for display, as
/// `~/…` (R-4).
pub fn display_dir(dir: &Path, home: &Path) -> String {
    super::redact::home_to_tilde(dir, home)
}
