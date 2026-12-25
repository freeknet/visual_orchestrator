// ============================================================================
// Module:       desk
// Description:  Which conversations need you, which are at work, which have
//               news, and which are finished with.
//
// Dependencies: anyhow, serde, serde_json, dirs; crate::{activity, digest, feed}
// ============================================================================

//! The desk: every conversation of a repository on one of four shelves.
//!
//! A list of sessions by time says which was latest, which is rarely the
//! question. The desk sorts by what each one wants from you. That takes two
//! things a transcript cannot know, how far you have read and what you are
//! finished with, so [`Memory`] keeps them, in the app's own folder.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use crate::activity::{Agent, Kind, State};
use crate::digest;
use crate::feed::Snapshot;

/// How far back a desk that has never been used looks for news: older
/// conversations start out as read, or the first sight would be hundreds.
const FIRST_LOOK_MS: i64 = 3 * 24 * 60 * 60 * 1000;

/// What a conversation wants from you.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Shelf {
    /// An answer, or a permission.
    NeedsYou,
    /// Nothing: it is at work.
    Working,
    /// Reading: it ended with something you have not seen.
    News,
    /// Nothing: you have read it, or said you were done.
    Settled,
}

impl Shelf {
    /// Every shelf, most pressing first.
    pub const ALL: [Self; 4] = [Self::NeedsYou, Self::Working, Self::News, Self::Settled];

    /// Its heading.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::NeedsYou => "Needs you",
            Self::Working => "Working",
            Self::News => "New results",
            Self::Settled => "Settled",
        }
    }
}

/// One conversation on the desk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The session.
    pub session: Arc<str>,
    /// Where it stands.
    pub shelf: Shelf,
    /// The one line worth reading about it.
    pub line: String,
    /// Files another live session has changed too, and who.
    pub clashes: Vec<Clash>,
}

/// A file two live sessions have both changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clash {
    /// The file.
    pub path: Arc<str>,
    /// The other session's name.
    pub with: String,
}

/// How far you have read, and what you are finished with.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Memory {
    /// Where it is kept; nowhere, for a desk that is only shown.
    #[serde(skip)]
    path: Option<PathBuf>,
    /// What happened before this is not news.
    since: i64,
    /// The latest moment seen of each session.
    seen: BTreeMap<String, i64>,
    /// The latest moment of each session when you called it done.
    done: BTreeMap<String, i64>,
}

/// The folder the app keeps its own files in.
#[must_use]
pub fn folder() -> Option<PathBuf> {
    Some(dirs::data_local_dir()?.join(crate::APP_ID))
}

/// Writes `value` to `path` so that a crash leaves the old file or the new
/// one, never half of one.
pub(crate) fn save(path: &Path, value: &impl Serialize) -> anyhow::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let draft = path.with_extension("new");
    fs::write(&draft, serde_json::to_vec_pretty(value)?)?;
    fs::rename(&draft, path).with_context(|| format!("{} could not be written", path.display()))
}

impl Memory {
    /// A desk nobody has used, as of `now`.
    #[must_use]
    pub fn new(now: i64) -> Self {
        Self {
            since: now - FIRST_LOOK_MS,
            ..Self::default()
        }
    }

    /// The memory kept in `folder` for the repository at `root`.
    #[must_use]
    pub fn open(folder: &Path, root: &Path, now: i64) -> Self {
        let name = crate::feed::slug(&root.to_string_lossy());
        let path = folder.join("desks").join(format!("{name}.json"));
        let mut memory = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                log::warn!("{}: {error}; starting afresh", path.display());
                Self::new(now)
            }),
            // Not there yet: this repository's first time.
            Err(_) => Self::new(now),
        };
        memory.path = Some(path);
        memory
    }

    /// Keeps what changed.
    fn keep(&self) {
        if let Some(path) = &self.path
            && let Err(error) = save(path, self)
        {
            log::warn!("what you have read could not be kept: {error:#}");
        }
    }

    /// Notes that you have seen `agent` as it is now.
    pub fn see(&mut self, agent: &Agent) {
        let before = self.seen.insert(agent.session.to_string(), agent.last);
        if before != Some(agent.last) {
            self.keep();
        }
    }

    /// Settles `agent` until something more happens in it, or takes that
    /// back.
    pub fn settle(&mut self, agent: &Agent, done: bool) {
        if done {
            self.done.insert(agent.session.to_string(), agent.last);
            self.seen.insert(agent.session.to_string(), agent.last);
        } else {
            self.done.remove(agent.session.as_ref());
            self.seen.remove(agent.session.as_ref());
        }
        self.keep();
    }

    /// The moment noted for `agent` in `map`, or the start of the desk.
    fn noted(&self, map: &BTreeMap<String, i64>, agent: &Agent) -> i64 {
        map.get(agent.session.as_ref())
            .copied()
            .unwrap_or(self.since)
    }

    /// Whether `agent` is settled, or older than the desk.
    #[must_use]
    pub fn is_done(&self, agent: &Agent) -> bool {
        self.noted(&self.done, agent) >= agent.last
    }

    /// Whether everything `agent` did has been seen.
    #[must_use]
    pub fn is_seen(&self, agent: &Agent) -> bool {
        self.noted(&self.seen, agent) >= agent.last
    }
}

/// The files each live session has changed that another has too.
fn clashes(snapshot: &Snapshot) -> HashMap<Arc<str>, Vec<Clash>> {
    let live: HashMap<&str, &Agent> = snapshot
        .agents
        .iter()
        .filter(|agent| agent.is_session() && agent.state.is_live())
        .map(|agent| (agent.key.as_ref(), agent))
        .collect();
    let mut found: HashMap<Arc<str>, Vec<Clash>> = HashMap::new();
    if live.len() < 2 {
        return found;
    }
    // A subagent's edits are its session's.
    let session: HashMap<&str, &Arc<str>> = snapshot
        .agents
        .iter()
        .filter(|agent| live.contains_key(agent.session.as_ref()))
        .map(|agent| (agent.key.as_ref(), &agent.session))
        .collect();
    let mut editors: BTreeMap<&Arc<str>, Vec<&Arc<str>>> = BTreeMap::new();
    for touch in &snapshot.touches {
        if touch.kind == Kind::Edit
            && let Some(session) = session.get(touch.agent.as_ref())
        {
            let who = editors.entry(&touch.path).or_default();
            if !who.contains(session) {
                who.push(session);
            }
        }
    }
    for (path, who) in editors {
        for one in &who {
            for other in who.iter().filter(|other| *other != one) {
                if let Some(agent) = live.get(other.as_ref()) {
                    found.entry(Arc::clone(one)).or_default().push(Clash {
                        path: Arc::clone(path),
                        with: agent.name.clone(),
                    });
                }
            }
        }
    }
    found
}

/// Every session of `snapshot` on its shelf: shelves in order, and on each
/// the latest first. `asking` are the sessions waiting for a permission or
/// an answer from this window, with what they ask.
#[must_use]
pub fn sort(
    snapshot: &Snapshot,
    memory: &Memory,
    asking: &HashMap<Arc<str>, String>,
) -> Vec<Entry> {
    let mut clashes = clashes(snapshot);
    let mut seen = HashSet::new();
    let mut entries: Vec<Entry> = snapshot
        .agents
        .iter()
        // One entry a session, should a transcript ever be listed twice.
        .filter(|agent| agent.is_session() && seen.insert(Arc::clone(&agent.session)))
        .map(|agent| {
            let (shelf, line) = place(agent, memory, asking.get(&agent.session));
            Entry {
                session: Arc::clone(&agent.session),
                shelf,
                line,
                clashes: clashes.remove(&agent.session).unwrap_or_default(),
            }
        })
        .collect();
    // Stable, and the snapshot is latest first already.
    entries.sort_by_key(|entry| entry.shelf);
    entries
}

/// Where `agent` stands, and the line that says why.
fn place(agent: &Agent, memory: &Memory, asks: Option<&String>) -> (Shelf, String) {
    if let Some(asks) = asks {
        return (Shelf::NeedsYou, asks.clone());
    }
    let last_word = || {
        agent
            .talk
            .lines
            .iter()
            .rev()
            .find(|line| line.who == crate::activity::Speaker::Agent)
            .map(|line| digest::gist(&line.text))
            .or_else(|| agent.prompt.clone())
            .unwrap_or_default()
    };
    match agent.state {
        State::Waiting => {
            let question = digest::open_question(agent);
            let line = question.unwrap_or_else(|| "Waiting for you in its own window".to_owned());
            (Shelf::NeedsYou, line)
        }
        State::Working => {
            let step = agent.talk.plan.now().map(str::to_owned);
            let line = step.or_else(|| agent.doing.clone());
            (Shelf::Working, line.unwrap_or_else(last_word))
        }
        State::Idle | State::Ended => {
            if memory.is_done(agent) {
                (Shelf::Settled, last_word())
            } else if let Some(halt) = &agent.talk.halt {
                (Shelf::NeedsYou, digest::gist(&halt.why))
            } else if let Some(question) = digest::open_question(agent) {
                (Shelf::NeedsYou, question)
            } else if memory.is_seen(agent) {
                (Shelf::Settled, last_word())
            } else {
                (Shelf::News, last_word())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Memory, Shelf, sort};
    use crate::activity::{Speaker, State};
    use crate::digest::tests::{edit, talker};
    use crate::feed::Snapshot;
    use std::collections::HashMap;

    /// The shelf each session is on.
    fn shelves(snapshot: &Snapshot, memory: &Memory) -> Vec<(String, Shelf)> {
        sort(snapshot, memory, &HashMap::new())
            .into_iter()
            .map(|entry| (entry.session.to_string(), entry.shelf))
            .collect()
    }

    /// Four sessions, one for each shelf.
    fn four() -> Snapshot {
        let mut working = talker("working", &[(Speaker::You, "go")]);
        working.state = State::Working;
        let mut old = talker("old", &[(Speaker::Agent, "Shall I?")]);
        old.last = 0;
        Snapshot {
            agents: vec![
                old,
                talker("news", &[(Speaker::Agent, "Done.")]),
                working,
                talker("asks", &[(Speaker::Agent, "Shall I?")]),
            ],
            ..Snapshot::default()
        }
    }

    #[test]
    fn each_conversation_lands_on_the_shelf_it_belongs_on() {
        let memory = Memory::default();
        let found = shelves(&four(), &memory);
        let want = [
            ("asks", Shelf::NeedsYou),
            ("working", Shelf::Working),
            ("news", Shelf::News),
            ("old", Shelf::Settled),
        ];
        assert_eq!(
            found,
            want.map(|(name, shelf)| (name.to_owned(), shelf)),
            "sorted"
        );
    }

    #[test]
    fn what_is_seen_or_settled_leaves_until_something_happens() {
        let mut snapshot = four();
        let mut memory = Memory::default();
        for agent in &snapshot.agents {
            memory.see(agent);
        }
        let find = |snapshot: &Snapshot, memory: &Memory, name: &str| {
            shelves(snapshot, memory)
                .into_iter()
                .find(|(session, _)| session == name)
                .map(|(_, shelf)| shelf)
        };
        assert_eq!(
            find(&snapshot, &memory, "news"),
            Some(Shelf::Settled),
            "read"
        );
        assert_eq!(
            find(&snapshot, &memory, "asks"),
            Some(Shelf::NeedsYou),
            "reading a question does not answer it"
        );
        for agent in &snapshot.agents {
            memory.settle(agent, true);
        }
        assert_eq!(
            find(&snapshot, &memory, "asks"),
            Some(Shelf::Settled),
            "let go"
        );
        for agent in &mut snapshot.agents {
            agent.last += 1;
        }
        assert_eq!(
            find(&snapshot, &memory, "asks"),
            Some(Shelf::NeedsYou),
            "back again"
        );
    }

    #[test]
    fn work_cut_short_is_not_a_result() {
        let mut agent = talker("cut", &[(Speaker::You, "go"), (Speaker::Agent, "Half.")]);
        agent.talk.halt = Some(crate::activity::Halt {
            why: "You've hit your session limit".into(),
            lifts: None,
        });
        let snapshot = Snapshot {
            agents: vec![agent],
            ..Snapshot::default()
        };
        let entries = sort(&snapshot, &Memory::default(), &HashMap::new());
        assert_eq!(
            entries.first().map(|e| (e.shelf, e.line.as_str())),
            Some((Shelf::NeedsYou, "You've hit your session limit")),
            "somebody has to set it going again"
        );
    }

    #[test]
    fn two_live_sessions_in_one_file_are_told_of_each_other() {
        let mut snapshot = Snapshot {
            agents: vec![
                talker("a", &[(Speaker::You, "x")]),
                talker("b", &[(Speaker::You, "y")]),
            ],
            touches: vec![
                edit("a", "lib.rs", 1),
                edit("b", "lib.rs", 2),
                edit("b", "z", 3),
            ],
            ..Snapshot::default()
        };
        let count = |snapshot: &Snapshot| {
            let entries = sort(snapshot, &Memory::default(), &HashMap::new());
            entries
                .iter()
                .map(|entry| entry.clashes.len())
                .sum::<usize>()
        };
        assert_eq!(count(&snapshot), 0, "ended sessions are no danger");
        for agent in &mut snapshot.agents {
            agent.state = State::Working;
        }
        assert_eq!(
            count(&snapshot),
            2,
            "each knows of the other, over one file"
        );
    }

    #[test]
    fn memory_survives_being_closed() -> anyhow::Result<()> {
        let folder = tempfile::tempdir()?;
        let root = std::path::Path::new("/demo");
        let agent = talker("s", &[(Speaker::Agent, "Done.")]);
        let mut memory = Memory::open(folder.path(), root, 0);
        memory.since = 0;
        memory.settle(&agent, true);
        assert!(Memory::open(folder.path(), root, 0).is_done(&agent), "kept");
        Ok(())
    }
}
