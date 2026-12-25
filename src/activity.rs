// ============================================================================
// Module:       activity
// Description:  What agents did, as data: agents, and their touches on files.
//
// Dependencies: std only; crate::plan
// ============================================================================

//! The vocabulary the rest of the crate shares.
//!
//! A [`Touch`] is one agent acting on one place at one moment. Three kinds
//! are told apart because they mean different things to somebody watching:
//! a file that was *edited* changed, a file that was *read* may be about to,
//! and an area that was *checked* had its build or tests run.

use std::sync::Arc;

use crate::plan::Plan;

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

    /// Whether the agent is doing something right now.
    #[must_use]
    pub fn is_working(self) -> bool {
        self == Self::Working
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

/// Whose line in a conversation it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speaker {
    /// The person: a prompt.
    You,
    /// The agent, in words.
    Agent,
    /// The agent, asking the person to choose.
    Question,
    /// The person's choice.
    Answer,
    /// A tool call.
    Step,
    /// Something neither said: a background task that ended, an interruption.
    Note,
}

/// One line of a conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// When, Unix milliseconds.
    pub at: i64,
    /// Whose it is.
    pub who: Speaker,
    /// What was said or done.
    pub text: Arc<str>,
}

/// An agent's conversation, and what it says about the work.
#[derive(Clone, Debug, Default)]
pub struct Talk {
    /// Every line, oldest first. Shared, so a snapshot costs nothing to copy.
    pub lines: Arc<Vec<Line>>,
    /// The agent's own list of steps.
    pub plan: Plan,
    /// The folder Claude Code files the session under, which is where it has
    /// to be resumed from.
    pub home: Option<String>,
    /// The folder it last worked in.
    pub cwd: Option<String>,
    /// The pull request it opened.
    pub pull_request: Option<String>,
    /// What cut its latest turn short, if something did.
    pub halt: Option<Halt>,
}

/// Something that ended a turn before the agent was done with it: a usage
/// limit, an overloaded server, a login that ran out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Halt {
    /// What Claude Code said about it.
    pub why: Arc<str>,
    /// When a usage limit lifts, Unix milliseconds, if that is what it was.
    pub lifts: Option<i64>,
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
    /// What was said.
    pub talk: Talk,
}

impl Agent {
    /// Whether this is a session rather than a subagent.
    #[must_use]
    pub fn is_session(&self) -> bool {
        self.key == self.session
    }
}
