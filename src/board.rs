// ============================================================================
// Module:       board
// Description:  The view model: which agents are in view, and what the map,
//               the lanes and the file list show at a given moment.
//
// Dependencies: std only; crate::{activity, clock, feed}
// ============================================================================

//! What the window shows, worked out without drawing any of it.
//!
//! A [`Board`] is a snapshot seen through a [`Scope`]. Everything it answers
//! is as of a moment, so live view and replay are the same question asked
//! with a different time.
//!
//! ## Agents are letters
//!
//! Colour already says what was done to a file, and there may be more agents
//! than colours that can be told apart. So each agent in view has a letter,
//! given in the order they started, and keeps it while the scope lasts.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::activity::{Agent, Kind, Target, Touch};
use crate::clock::Clock;
use crate::feed::Snapshot;

/// Which agents are in view.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    /// Every session running now, and their subagents.
    #[default]
    Live,
    /// One session and its subagents.
    Session(Arc<str>),
}

/// What has happened to one place.
#[derive(Clone, Debug)]
pub struct Mark {
    /// The latest touch of each [`Kind`], in [`Kind::ALL`] order; 0 for
    /// never.
    pub at: [i64; 3],
    /// How many touches of each kind.
    pub count: [u32; 3],
    /// Lines added in all.
    pub added: u32,
    /// Lines removed in all.
    pub removed: u32,
    /// Agents that touched it, in the order they first did.
    pub agents: Vec<Arc<str>>,
}

impl Mark {
    /// Nothing yet.
    fn empty() -> Self {
        Self {
            at: [0; 3],
            count: [0; 3],
            added: 0,
            removed: 0,
            agents: Vec::new(),
        }
    }

    /// Folds a touch in. Touches arrive oldest first.
    fn add(&mut self, touch: &Touch) {
        if let Some(at) = self.at.get_mut(slot(touch.kind)) {
            *at = touch.at;
        }
        if let Some(count) = self.count.get_mut(slot(touch.kind)) {
            *count += 1;
        }
        self.added = self.added.saturating_add(touch.added);
        self.removed = self.removed.saturating_add(touch.removed);
        if !self.agents.contains(&touch.agent) {
            self.agents.push(Arc::clone(&touch.agent));
        }
    }

    /// The kind worth colouring it by: a change outranks a check, which
    /// outranks a look, however old.
    #[must_use]
    pub fn kind(&self) -> Kind {
        if self.of(Kind::Edit).1 > 0 {
            Kind::Edit
        } else if self.of(Kind::Check).1 > 0 {
            Kind::Check
        } else {
            Kind::Read
        }
    }

    /// When `kind` last happened, and how often.
    #[must_use]
    pub fn of(&self, kind: Kind) -> (i64, u32) {
        (
            self.at.get(slot(kind)).copied().unwrap_or_default(),
            self.count.get(slot(kind)).copied().unwrap_or_default(),
        )
    }

    /// The latest touch of any kind.
    #[must_use]
    pub fn latest(&self) -> i64 {
        self.at.iter().copied().max().unwrap_or_default()
    }
}

/// A kind's place in [`Kind::ALL`].
fn slot(kind: Kind) -> usize {
    match kind {
        Kind::Read => 0,
        Kind::Check => 1,
        Kind::Edit => 2,
    }
}

/// The whole map at one moment.
#[derive(Clone, Debug, Default)]
pub struct Heat {
    /// Files, by path. Holds paths no longer in the tree too.
    pub files: HashMap<Arc<str>, Mark>,
    /// Areas, by index: everything in them, and checks of the area itself.
    pub areas: HashMap<usize, Mark>,
    /// Where each agent is: its latest touch.
    pub places: HashMap<Arc<str>, Touch>,
}

/// A stretch an agent spent in one area.
#[derive(Clone, Debug, PartialEq)]
pub struct Stint {
    /// Index into the repository's areas.
    pub area: usize,
    /// First touch, Unix milliseconds.
    pub from: i64,
    /// Last touch, Unix milliseconds.
    pub to: i64,
    /// The weightiest thing done there.
    pub kind: Kind,
    /// Touches made.
    pub count: u32,
}

/// A snapshot seen through a scope.
#[derive(Clone, Debug, Default)]
pub struct Board {
    /// The data.
    pub snapshot: Snapshot,
    /// The scope.
    scope: Scope,
    /// Indices into `snapshot.agents`, in letter order.
    in_view: Vec<usize>,
    /// Indices into `snapshot.touches`, oldest first.
    touches: Vec<usize>,
    /// Working time across the scope.
    pub clock: Clock,
}

impl Board {
    /// Shows `snapshot` through `scope`.
    #[must_use]
    pub fn new(snapshot: Snapshot, scope: Scope) -> Self {
        let live: HashSet<Arc<str>> = snapshot
            .agents
            .iter()
            .filter(|agent| agent.is_session() && agent.state.is_live())
            .map(|agent| Arc::clone(&agent.session))
            .collect();
        let shown = |agent: &Agent| match &scope {
            Scope::Live => live.contains(&agent.session),
            Scope::Session(session) => agent.session == *session,
        };
        let mut in_view: Vec<usize> = (0..snapshot.agents.len())
            .filter(|index| snapshot.agents.get(*index).is_some_and(shown))
            .collect();
        in_view.sort_by_key(|index| snapshot.agents.get(*index).map(|agent| agent.first));
        let keys: HashSet<&str> = in_view
            .iter()
            .filter_map(|index| snapshot.agents.get(*index))
            .map(|agent| agent.key.as_ref())
            .collect();
        let touches: Vec<usize> = snapshot
            .touches
            .iter()
            .enumerate()
            .filter(|(_, touch)| keys.contains(touch.agent.as_ref()))
            .map(|(index, _)| index)
            .collect();
        let clock = Clock::new(
            touches
                .iter()
                .filter_map(|index| snapshot.touches.get(*index))
                .map(|touch| touch.at),
        );
        Self {
            snapshot,
            scope,
            in_view,
            touches,
            clock,
        }
    }

    /// The scope worth opening on: what is running, or else the latest
    /// session that touched something.
    #[must_use]
    pub fn opening_scope(snapshot: &Snapshot) -> Scope {
        let busy = |agent: &&Agent| {
            snapshot
                .touches
                .iter()
                .any(|touch| touch.agent == agent.key)
        };
        if snapshot
            .agents
            .iter()
            .any(|agent| agent.is_session() && agent.state.is_live())
        {
            return Scope::Live;
        }
        snapshot
            .agents
            .iter()
            .find(busy)
            .map_or(Scope::Live, |agent| {
                Scope::Session(Arc::clone(&agent.session))
            })
    }

    /// The scope in force.
    #[must_use]
    pub fn scope(&self) -> &Scope {
        &self.scope
    }

    /// The agents in view with their letters.
    pub fn agents(&self) -> impl Iterator<Item = (String, &Agent)> {
        self.in_view
            .iter()
            .enumerate()
            .filter_map(|(place, index)| Some((letter(place), self.snapshot.agents.get(*index)?)))
    }

    /// The letter of the agent called `key`, if it is in view.
    #[must_use]
    pub fn letter_of(&self, key: &str) -> Option<String> {
        self.agents()
            .find(|(_, agent)| agent.key.as_ref() == key)
            .map(|(letter, _)| letter)
    }

    /// The touches in view, oldest first.
    pub fn touches(&self) -> impl DoubleEndedIterator<Item = &Touch> {
        self.touches
            .iter()
            .filter_map(|index| self.snapshot.touches.get(*index))
    }

    /// Whether any agent in view is still running.
    #[must_use]
    pub fn is_live(&self) -> bool {
        self.agents().any(|(_, agent)| agent.state.is_live())
    }

    /// The map at `moment`, counting touches of the kinds in `kinds` made
    /// by `only`, or by anyone.
    #[must_use]
    pub fn heat(&self, moment: i64, kinds: [bool; 3], only: Option<&str>) -> Heat {
        let mut heat = Heat::default();
        let repo = &self.snapshot.repo;
        for touch in self.touches() {
            if touch.at > moment {
                break;
            }
            let wanted = kinds.get(slot(touch.kind)).copied().unwrap_or(true)
                && only.is_none_or(|key| key == touch.agent.as_ref());
            if !wanted {
                continue;
            }
            if let Some(area) = repo.area_of(&touch.path) {
                heat.areas
                    .entry(area)
                    .or_insert_with(Mark::empty)
                    .add(touch);
            }
            if touch.target == Target::File {
                heat.files
                    .entry(Arc::clone(&touch.path))
                    .or_insert_with(Mark::empty)
                    .add(touch);
            }
            heat.places.insert(Arc::clone(&touch.agent), touch.clone());
        }
        heat
    }

    /// The stretches `agent` spent in each area, oldest first. A stretch
    /// ends when the agent turns to another area or stops for `pause`
    /// milliseconds.
    #[must_use]
    pub fn stints(&self, agent: &str, pause: i64) -> Vec<Stint> {
        let mut stints: Vec<Stint> = Vec::new();
        for touch in self.touches().filter(|touch| touch.agent.as_ref() == agent) {
            let Some(area) = self.snapshot.repo.area_of(&touch.path) else {
                continue;
            };
            match stints.last_mut() {
                Some(stint) if stint.area == area && touch.at - stint.to < pause => {
                    stint.to = touch.at;
                    stint.kind = stint.kind.max(touch.kind);
                    stint.count += 1;
                }
                _ => stints.push(Stint {
                    area,
                    from: touch.at,
                    to: touch.at,
                    kind: touch.kind,
                    count: 1,
                }),
            }
        }
        stints
    }

    /// How many touches of each kind fall in each of `buckets` equal
    /// stretches of working time.
    #[must_use]
    pub fn histogram(&self, buckets: usize) -> Vec<[u32; 3]> {
        let mut counts = vec![[0; 3]; buckets];
        let length = self.clock.length().max(1);
        let Ok(wide) = i64::try_from(buckets) else {
            return counts;
        };
        for touch in self.touches() {
            let index = self.clock.working(touch.at) * wide / length;
            let index = usize::try_from(index.min(wide - 1)).unwrap_or_default();
            if let Some(count) = counts
                .get_mut(index)
                .and_then(|bucket| bucket.get_mut(slot(touch.kind)))
            {
                *count += 1;
            }
        }
        counts
    }
}

/// The `index`th agent's letter: A to Z, then A2 and on.
#[must_use]
pub fn letter(index: usize) -> String {
    /// The letters given.
    const LETTERS: usize = 26;
    let offset = u8::try_from(index % LETTERS).unwrap_or_default();
    let letter = char::from(b'A' + offset);
    match index / LETTERS {
        0 => letter.to_string(),
        round => format!("{letter}{}", round + 1),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{Board, Scope, letter};
    use crate::activity::{Agent, Kind, State, Target, Touch, Via};
    use crate::feed::Snapshot;
    use crate::repo::tests::demo;
    use std::sync::Arc;

    /// An agent called `key` in `session`.
    fn agent(key: &str, session: &str, state: State, first: i64) -> Agent {
        Agent {
            key: key.into(),
            session: session.into(),
            name: key.to_owned(),
            role: (key != session).then(|| "Explore".to_owned()),
            state,
            branch: None,
            prompt: None,
            doing: None,
            first,
            last: first + 10_000,
            calls: 1,
            talk: crate::activity::Talk::default(),
        }
    }

    /// A touch by `agent`.
    fn touch(at: i64, agent: &str, path: &str, kind: Kind) -> Touch {
        Touch {
            at,
            agent: agent.into(),
            path: path.into(),
            target: Target::File,
            kind,
            via: Via::Tool,
            added: u32::from(kind == Kind::Edit) * 5,
            removed: 0,
            diff: Arc::new([]),
        }
    }

    /// Two sessions, one running, with a subagent.
    pub(crate) fn snapshot() -> Snapshot {
        Snapshot {
            repo: Arc::new(demo()),
            agents: vec![
                agent("s1", "s1", State::Working, 1_000),
                agent("a1", "s1", State::Ended, 2_000),
                agent("s0", "s0", State::Ended, 100),
            ],
            touches: vec![
                touch(100, "s0", "README.md", Kind::Edit),
                touch(1_000, "s1", "crates/ui/src/app.rs", Kind::Read),
                touch(2_000, "a1", "crates/core/src/lib.rs", Kind::Read),
                touch(3_000, "s1", "crates/ui/src/app.rs", Kind::Edit),
                touch(4_000, "s1", "crates/ui/src/app.rs", Kind::Read),
            ],
            ..Snapshot::default()
        }
    }

    #[test]
    fn live_scope_is_running_sessions_and_their_agents() {
        let board = Board::new(snapshot(), Board::opening_scope(&snapshot()));
        let letters: Vec<_> = board.agents().map(|(l, a)| (l, a.name.clone())).collect();
        assert_eq!(
            letters,
            [
                ("A".to_owned(), "s1".to_owned()),
                ("B".to_owned(), "a1".to_owned())
            ],
            "in the order they started"
        );
        assert_eq!(
            board.touches().count(),
            4,
            "the ended session is out of view"
        );
    }

    #[test]
    fn with_nothing_running_the_latest_session_opens() {
        let mut quiet = snapshot();
        for agent in &mut quiet.agents {
            agent.state = State::Ended;
        }
        assert_eq!(
            Board::opening_scope(&quiet),
            Scope::Session("s1".into()),
            "first in the list is the latest"
        );
    }

    #[test]
    fn heat_is_as_of_the_moment_and_an_edit_outranks_a_later_read() {
        let board = Board::new(snapshot(), Scope::Live);
        let path = "crates/ui/src/app.rs";
        let before = board.heat(2_500, [true; 3], None);
        assert_eq!(
            before.files.get(path).map(|m| m.kind()),
            Some(Kind::Read),
            "then"
        );
        let after = board.heat(9_000, [true; 3], None);
        let mark = after.files.get(path);
        assert_eq!(mark.map(|m| m.kind()), Some(Kind::Edit), "now");
        assert_eq!(
            mark.map(|m| (m.added, m.latest())),
            Some((5, 4_000)),
            "totals"
        );
        let reads = board.heat(9_000, [true, true, false], None);
        assert_eq!(
            reads.files.get(path).map(|m| m.kind()),
            Some(Kind::Read),
            "filtered"
        );
        let sub = board.heat(9_000, [true; 3], Some("a1"));
        assert_eq!(sub.files.len(), 1, "one agent's files");
    }

    #[test]
    fn stints_and_histogram_cover_every_touch() {
        let board = Board::new(snapshot(), Scope::Live);
        let stints = board.stints("s1", 60_000);
        assert_eq!(stints.len(), 1, "one stretch in one crate");
        assert_eq!(
            stints.first().map(|s| (s.count, s.kind)),
            Some((3, Kind::Edit)),
            "it"
        );
        let counted: u32 = board.histogram(7).iter().flatten().sum();
        assert_eq!(counted, 4, "none dropped at the edges");
    }

    #[test]
    fn letters_go_on_past_z() {
        assert_eq!(
            (letter(0), letter(25), letter(26)),
            ("A".into(), "Z".into(), "A2".into()),
            "letters"
        );
    }
}
