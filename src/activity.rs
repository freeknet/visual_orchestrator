// ============================================================================
// Module:       activity
// Description:  What agents did, as data: agents, and their touches on files.
//
// Dependencies: std only
// ============================================================================

//! The vocabulary the rest of the crate shares.
//!
//! A [`Touch`] is one agent acting on one place at one moment. Three kinds
//! are told apart because they mean different things to somebody watching:
//! a file that was *edited* changed, a file that was *read* may be about to,
//! and an area that was *checked* had its build or tests run.

use std::sync::Arc;

/// What an agent did to a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// Opened, searched, or named in a shell command.
    Read,
    /// Built, linted or tested.
    Check,
    /// Changed on disk, as Claude Code recorded it.
    Edit,
}

impl Kind {
    /// Every kind, in the order legends list them.
    pub const ALL: [Self; 3] = [Self::Read, Self::Check, Self::Edit];

    /// The word shown for it.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Read => "Read",
            Self::Check => "Checked",
            Self::Edit => "Edited",
        }
    }

    /// The Material Symbols icon shown for it.
    #[must_use]
    pub fn icon(self) -> &'static str {
        match self {
            Self::Read => "visibility",
            Self::Check => "terminal",
            Self::Edit => "edit",
        }
    }
}

/// How a touch is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    /// A file tool named the path outright.
    Tool,
    /// A shell command did: exact for edits, which Claude Code records as a
    /// diff, and an inference from the command's text for reads.
    Shell,
}

/// What a touch landed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// One file.
    File,
    /// A folder: a search, a listing, or a package that was checked.
    Folder,
}

/// One agent acting on one place at one moment.
#[derive(Clone, Debug)]
pub struct Touch {
    /// When, Unix milliseconds.
    pub at: i64,
    /// Which agent: [`Agent::key`].
    pub agent: Arc<str>,
    /// Repository-relative path, `/` separated.
    pub path: Arc<str>,
    /// File or folder.
    pub target: Target,
    /// What was done.
    pub kind: Kind,
    /// How it is known.
    pub via: Via,
    /// Lines added, for an edit.
    pub added: u32,
    /// Lines removed, for an edit.
    pub removed: u32,
    /// The change itself, for an edit: diff lines, cut at a limit.
    pub diff: Arc<[String]>,
}

/// Where an agent stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Doing something now.
    Working,
    /// Stopped for an answer or an approval.
    Waiting,
    /// Open, with nothing to do.
    Idle,
    /// Over.
    Ended,
}

impl State {
    /// The word shown for it.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Working => "Working",
            Self::Waiting => "Needs you",
            Self::Idle => "Idle",
            Self::Ended => "Ended",
        }
    }

    /// Whether the agent's process is still there.
    #[must_use]
    pub fn is_live(self) -> bool {
        match self {
            Self::Working | Self::Waiting | Self::Idle => true,
            Self::Ended => false,
        }
    }
}

/// A session, or a subagent of one.
#[derive(Clone, Debug)]
pub struct Agent {
    /// Unique: the session id, or the subagent's transcript name.
    pub key: Arc<str>,
    /// The session it belongs to: its own key for a session.
    pub session: Arc<str>,
    /// What to call it.
    pub name: String,
    /// A subagent's type, such as `Explore`; `None` for a session.
    pub role: Option<String>,
    /// Where it stands.
    pub state: State,
    /// The git branch it last worked on.
    pub branch: Option<String>,
    /// What it was last asked.
    pub prompt: Option<String>,
    /// What it did last, in a few words.
    pub doing: Option<String>,
    /// First entry in its transcript, Unix milliseconds.
    pub first: i64,
    /// Latest entry in its transcript, Unix milliseconds.
    pub last: i64,
    /// Tool calls made.
    pub calls: u32,
}

impl Agent {
    /// Whether this is a session rather than a subagent.
    #[must_use]
    pub fn is_session(&self) -> bool {
        self.key == self.session
    }
}
