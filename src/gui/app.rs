// ============================================================================
// Module:       gui::app
// Description:  The window's state, and how its parts are laid out.
//
// Dependencies: egui, egui_material3, std::sync::mpsc; the sibling modules,
//               crate::{board, crew, desk, digest, editor, feed, forge, review}
// ============================================================================

//! The app.
//!
//! [`App::show`] draws one frame: it takes in what the feed has sent, works
//! out the moment being looked at, and hands a [`View`] of it to each part.
//! The parts report clicks, which are applied here once the frame is laid
//! out, so nothing changes under a part that is still drawing.
//!
//! The crew is looked after by [`App::tick`], which draws nothing: agents
//! have to be answered and started while the window is minimised too.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;

use egui::{Frame, Margin, Panel, Rect, Ui};
use egui_material3::tokens::ColorRole;
use egui_material3::{
    MaterialButton, MaterialChip, MaterialDialog, MaterialTopAppBar, NavigationBadge,
    NavigationItem, NavigationRail, SnackbarDuration, SnackbarHost, SnackbarVisuals,
};

use super::desk::{Act, Data};
use super::errands::{Errands, News};
use super::launch::Issues;
use super::{agents, desk, inspector, lanes, map, marks, table, theme, transport};
use crate::activity::{Agent, Kind, Line, Speaker, State, Talk};
use crate::board::{Board, Heat, Scope};
use crate::crew::{self, Begin, Crew, End, Member, Mode, Order, Program, Stage};
use crate::desk::{Entry, Memory, Shelf};
use crate::digest;
use crate::editor::{self, Editor};
use crate::feed::{self, Feed, Snapshot, Source};
use crate::forge::{self, Proposal, PullRequest};
use crate::repo::Repo;
use crate::review;
use crate::treemap::{Layout, Tree};

/// Width of the agents panel.
const SIDE: f32 = 340.0;

/// How long after its last entry an agent is still shown on the map while
/// replaying.
const LINGER_MS: i64 = 60_000;

/// How often a pull request whose checks are running is looked at again.
const MOVING_MS: i64 = 60_000;

/// Something that can be selected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// A file, by path.
    File(Arc<str>),
    /// An area, by index.
    Area(usize),
}

/// The page in the middle of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// Conversations, by what they need.
    Desk,
    /// The codebase as a map.
    Map,
    /// Agents along time.
    Lanes,
    /// Files as a list.
    Files,
}

impl Page {
    /// Every page, in the rail's order.
    const ALL: [Self; 4] = [Self::Desk, Self::Map, Self::Lanes, Self::Files];

    /// Its icon and name in the rail.
    fn item(self) -> NavigationItem {
        match self {
            Self::Desk => NavigationItem::new("inbox", "Desk"),
            Self::Map => NavigationItem::new("dashboard", "Map"),
            Self::Lanes => NavigationItem::new("view_timeline", "Timeline"),
            Self::Files => NavigationItem::new("description", "Files"),
        }
    }
}

/// What the parts of the window draw from.
pub(crate) struct View<'a> {
    /// The data, through the scope in force.
    pub(crate) board: &'a Board,
    /// The map at [`View::moment`].
    pub(crate) heat: &'a Heat,
    /// The moment being looked at, Unix milliseconds.
    pub(crate) moment: i64,
    /// Whether that is the latest moment rather than one gone back to.
    pub(crate) following: bool,
    /// The one agent whose work is shown.
    pub(crate) only: Option<&'a Arc<str>>,
    /// What is selected.
    pub(crate) selected: Option<&'a Place>,
    /// The area filling the map.
    pub(crate) zoom: Option<usize>,
}

impl View<'_> {
    /// How long before the moment `at` was. Live, that is real time, so a
    /// tile cools while an agent thinks; in a replay it is working time, so
    /// a break does not wipe the map.
    pub(crate) fn age(&self, at: i64) -> i64 {
        if self.following && self.board.is_live() {
            self.moment - at
        } else {
            self.board.clock.working(self.moment) - self.board.clock.working(at)
        }
    }

    /// Whether `agent` was there at the moment.
    pub(crate) fn is_present(&self, agent: &Agent) -> bool {
        if self.following && self.board.is_live() {
            agent.state.is_live()
        } else {
            agent.is_session() || self.moment <= agent.last + LINGER_MS
        }
    }
}

/// Shows `text` at the foot of the window for a while.
fn say(ctx: &egui::Context, text: &str) {
    let visuals = SnackbarVisuals::new(text)
        .duration(SnackbarDuration::Long)
        .with_dismiss_action(true);
    SnackbarHost::new().enqueue(ctx, visuals);
}

/// `member` as an agent, while Claude Code has written nothing about it.
fn stand_in(member: &Member, session: &Arc<str>, state: State) -> Agent {
    let prompt = Line {
        at: member.since,
        who: Speaker::You,
        text: member.order.prompt.as_str().into(),
    };
    Agent {
        key: Arc::clone(session),
        session: Arc::clone(session),
        name: member.order.name.clone(),
        role: None,
        state,
        branch: None,
        prompt: Some(member.order.prompt.clone()),
        doing: Some("Starting".to_owned()),
        first: member.since,
        last: member.since,
        calls: 0,
        talk: Talk {
            lines: Arc::new(vec![prompt]),
            ..Talk::default()
        },
    }
}

/// The window's state.
pub struct App {
    /// Where new snapshots arrive.
    snapshots: Option<Receiver<Snapshot>>,
    /// The latest one, through the scope.
    board: Board,
    /// The repository as a tree, rebuilt when its files change.
    tree: Tree,
    /// The repository `tree` was built from.
    tree_of: Arc<Repo>,
    /// The map's geometry, and the space and zoom it was worked out for.
    layout: Option<(Rect, Option<usize>, Layout)>,
    /// The page showing: an index into [`Page::ALL`].
    page: usize,
    /// Which kinds are shown.
    kinds: [bool; 3],
    /// Dark or light.
    dark: bool,
    /// The moment gone back to; `None` follows the latest.
    playhead: Option<i64>,
    /// Whether the replay is running.
    playing: bool,
    /// Index into [`transport::SPEEDS`].
    speed: usize,
    /// The one agent whose work is shown.
    only: Option<Arc<str>>,
    /// What is selected.
    selected: Option<Place>,
    /// The area filling the map.
    zoom: Option<usize>,
    /// Whether a scope was picked by hand, or a first one has been.
    scoped: bool,
    /// The agents this window runs.
    crew: Crew,
    /// Those of them shown before their transcript exists.
    stood_in: HashSet<Arc<str>>,
    /// What has been read and settled.
    memory: Memory,
    /// Every conversation on its shelf.
    entries: Vec<Entry>,
    /// The desk page.
    desk: desk::Page,
    /// What wanted you when that was last looked at; `None` before the first
    /// time, since what was there already is not news.
    wanting: Option<BTreeSet<String>>,
    /// The window's title.
    title: String,
    /// What git and GitHub have been asked.
    errands: Errands,
    /// The editor files are opened in.
    editor: Option<Editor>,
    /// Where the data comes from, for a window that can change it.
    source: Option<Source>,
    /// The folder the app keeps its own files in.
    folder: Option<PathBuf>,
    /// Whether closing is being asked about.
    leaving: bool,
    /// Whether closing was agreed to.
    left: bool,
}

impl App {
    /// An app fed by `snapshots`.
    #[must_use]
    pub fn new(ctx: &egui::Context, snapshots: Receiver<Snapshot>) -> Self {
        let dark = ctx.system_theme() != Some(egui::Theme::Light);
        theme::install(ctx, dark);
        Self {
            snapshots: Some(snapshots),
            board: Board::default(),
            tree: Tree::default(),
            tree_of: Arc::default(),
            layout: None,
            page: 0,
            kinds: [true; 3],
            dark,
            playhead: None,
            playing: false,
            speed: 1,
            only: None,
            selected: None,
            zoom: None,
            scoped: false,
            crew: Crew::new(Program::installed(None), || {}),
            stood_in: HashSet::new(),
            memory: Memory::default(),
            entries: Vec::new(),
            desk: desk::Page::default(),
            wanting: None,
            title: crate::NAME.to_owned(),
            errands: Errands::default(),
            editor: None,
            source: None,
            folder: None,
            leaving: false,
            left: false,
        }
    }

    /// An app that follows `feed`, which reads `source`, and can run agents
    /// with `program`. What it has to remember goes in `folder`.
    ///
    /// # Errors
    ///
    /// When the thread that follows the feed cannot be started.
    pub fn watching(
        ctx: &egui::Context,
        source: Source,
        feed: Feed,
        program: Program,
        folder: Option<PathBuf>,
    ) -> anyhow::Result<Self> {
        let (_, silent) = std::sync::mpsc::channel();
        let mut app = Self::new(ctx, silent);
        let waker = ctx.clone();
        app.crew = Crew::new(program, move || waker.request_repaint());
        if let Some(folder) = &folder {
            app.crew.restore(crew::unpark(folder));
        }
        app.folder = folder;
        app.follow(ctx, source, feed)?;
        Ok(app)
    }

    /// Turns to the repository `feed` reads.
    fn follow(&mut self, ctx: &egui::Context, source: Source, feed: Feed) -> anyhow::Result<()> {
        let root = feed.root().to_path_buf();
        let waker = ctx.clone();
        self.snapshots = Some(feed::spawn(feed, move || waker.request_repaint())?);
        self.source = Some(source);
        self.memory = match &self.folder {
            Some(folder) => Memory::open(folder, &root, feed::now_ms()),
            None => Memory::new(feed::now_ms()),
        };
        self.crew.measure(&root);
        self.look_at(Scope::Live);
        self.scoped = false;
        self.take(Snapshot::default());
        self.scoped = false;
        self.desk.open(None);
        self.desk.form.issues = Issues::Unasked;
        self.wanting = None;
        Ok(())
    }

    /// The same app with `editor` to open files in.
    #[must_use]
    pub fn with_editor(mut self, editor: Option<Editor>) -> Self {
        self.editor = editor;
        self
    }

    /// The same app with `crew` to run agents.
    #[must_use]
    pub fn with_crew(mut self, crew: Crew) -> Self {
        self.crew = crew;
        self
    }

    /// An app showing one snapshot that never changes, for pictures and
    /// tests.
    #[must_use]
    pub fn with_snapshot(ctx: &egui::Context, snapshot: Snapshot, dark: bool) -> Self {
        let (_, silent) = std::sync::mpsc::channel();
        let mut app = Self::new(ctx, silent);
        app.snapshots = None;
        app.dark = dark;
        theme::apply(ctx, dark);
        app.take(snapshot);
        app
    }

    /// Turns to `page`.
    pub fn open(&mut self, page: Page) {
        self.page = Page::ALL
            .iter()
            .position(|candidate| *candidate == page)
            .unwrap_or_default();
    }

    /// Opens the conversation of `session` on the desk.
    pub fn read(&mut self, session: Arc<str>) {
        self.desk.open(Some(session));
        self.refresh();
    }

    /// Selects `place`, or nothing.
    pub fn select(&mut self, place: Option<Place>) {
        self.selected = place;
    }

    /// Goes back to a share of the way through the working time in view.
    pub fn seek_share(&mut self, share: f32) {
        let clock = &self.board.clock;
        self.playhead = Some(clock.real((clock.length() as f32 * share) as i64));
    }

    /// Looks at other sessions.
    pub fn look_at(&mut self, scope: Scope) {
        self.scoped = true;
        self.only = None;
        self.playhead = None;
        self.playing = false;
        self.board = Board::new(std::mem::take(&mut self.board.snapshot), scope);
    }

    /// Takes in a new snapshot.
    fn take(&mut self, mut snapshot: Snapshot) {
        self.stood_in.clear();
        self.staff(&mut snapshot, false);
        let scope = if self.scoped {
            self.board.scope().clone()
        } else {
            self.scoped = !snapshot.agents.is_empty();
            Board::opening_scope(&snapshot)
        };
        if !Arc::ptr_eq(&self.tree_of, &snapshot.repo) {
            // Indices belong to the old list: keep what still means the same.
            let name = |area: usize| self.tree_of.areas.get(area).cloned();
            let find = |name: String| snapshot.repo.areas.iter().position(|a| *a == name);
            self.zoom = self.zoom.and_then(name).and_then(find);
            if let Some(Place::Area(area)) = self.selected {
                self.selected = name(area).and_then(find).map(Place::Area);
            }
            self.tree = Tree::new(&snapshot.repo);
            self.tree_of = Arc::clone(&snapshot.repo);
            self.layout = None;
        }
        self.board = Board::new(snapshot, scope);
        self.refresh();
    }

    /// Puts what only the crew knows into `snapshot`: who waits for an
    /// answer here, and who has no transcript yet. With `ended`, those that
    /// are over are marked so without waiting for the feed to notice.
    fn staff(&mut self, snapshot: &mut Snapshot, ended: bool) {
        let stood_in = std::mem::take(&mut self.stood_in);
        snapshot
            .agents
            .retain(|agent| !stood_in.contains(&agent.key));
        for member in self.crew.members() {
            let state = match &member.stage {
                Stage::Running if member.asks.is_empty() => State::Working,
                Stage::Running => State::Waiting,
                Stage::Over(_) => State::Ended,
                Stage::Queued | Stage::Held(_) => continue,
            };
            let session: Arc<str> = member.order.session.as_str().into();
            if let Some(agent) = snapshot.agents.iter_mut().find(|a| a.key == session) {
                if state != State::Ended || ended {
                    agent.state = state;
                }
            } else if member.order.root == snapshot.repo.root {
                snapshot.agents.insert(0, stand_in(member, &session, state));
                self.stood_in.insert(session);
            }
        }
    }

    /// Works out the desk again from the board, the crew and the memory.
    fn refresh(&mut self) {
        let snapshot = &self.board.snapshot;
        let mut asking: HashMap<Arc<str>, String> = HashMap::new();
        for agent in &snapshot.agents {
            let Some(member) = self.crew.member(&agent.key) else {
                continue;
            };
            let what = match &member.stage {
                // Its transcript says so, and until when.
                Stage::Over(_) if agent.talk.halt.is_some() => None,
                Stage::Running => member.asks.first().map(crate::wire::Ask::title),
                Stage::Over(End::Failed(why)) if !self.memory.is_done(agent) => {
                    Some(format!("It failed: {}", digest::gist(why)))
                }
                Stage::Over(_) | Stage::Queued | Stage::Held(_) => None,
            };
            if let Some(what) = what {
                asking.insert(Arc::clone(&agent.key), what);
            }
        }
        self.entries = crate::desk::sort(snapshot, &self.memory, &asking);
        // What is to be carried on later is up next, and wants nothing now.
        self.entries.retain(|entry| {
            let member = self.crew.member(&entry.session);
            !member.is_some_and(Member::is_waiting)
        });
        self.desk.refresh(snapshot);
    }

    /// Takes in what the crew has done since the board was last worked out.
    fn restaff(&mut self) {
        let mut snapshot = std::mem::take(&mut self.board.snapshot);
        self.staff(&mut snapshot, true);
        self.board = Board::new(snapshot, self.board.scope().clone());
        self.refresh();
    }

    /// Looks after the crew. Call it before each frame, and while the
    /// window is hidden.
    pub fn tick(&mut self, ctx: &egui::Context) {
        if self.crew.tick() {
            self.restaff();
        }
        for notice in self.crew.notices() {
            say(ctx, &notice.text);
            if let Some(name) = notice.unmerged {
                self.offer_to_catch_up(&name);
            }
        }
        if let Some(due) = self.crew.next_due() {
            let left = u64::try_from(due - feed::now_ms()).unwrap_or(0);
            ctx.request_repaint_after(std::time::Duration::from_millis(left));
        }
        for news in self.errands.news() {
            self.hear(ctx, news);
        }
        self.keep_current(ctx);
        self.call_for_attention(ctx);
    }

    /// Says in the title how many conversations want you, and asks for
    /// attention when one more does while you are elsewhere. It is for every
    /// session, not only this window's: the one in a terminal behind three
    /// others is the one that gets forgotten.
    fn call_for_attention(&mut self, ctx: &egui::Context) {
        let snapshot = &self.board.snapshot;
        if snapshot.agents.is_empty() && snapshot.elsewhere.is_empty() {
            // Nothing has been read yet.
            return;
        }
        let on = |shelf: Shelf| self.entries.iter().filter(move |e| e.shelf == shelf);
        let needing = on(Shelf::NeedsYou).count();
        let mut wanting: BTreeSet<String> = on(Shelf::NeedsYou)
            .chain(on(Shelf::News))
            // By shelf too: one that finished may need you a moment later.
            .map(|entry| format!("{} {}", entry.shelf.label(), entry.session))
            .collect();
        let elsewhere = snapshot.elsewhere.iter().filter(|other| other.waiting > 0);
        wanting.extend(elsewhere.map(|other| other.root.to_string_lossy().into_owned()));
        let more = |before: &BTreeSet<String>| wanting.difference(before).next().is_some();
        if self.wanting.as_ref().is_some_and(more) && ctx.input(|input| !input.focused) {
            let attention = egui::UserAttentionType::Informational;
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(attention));
        }
        self.wanting = Some(wanting);
        let title = match needing {
            0 => crate::NAME.to_owned(),
            1 => format!("(1) needs you · {}", crate::NAME),
            count => format!("({count}) need you · {}", crate::NAME),
        };
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    /// Where `agent` works: its checkout, if that is still there.
    fn folder_of(&self, agent: &Agent) -> PathBuf {
        let repo = &self.board.snapshot.repo;
        let own = self.crew.folder_of(&agent.session);
        let tree = || {
            let tree = self.crew.tree_of(&repo.root, agent);
            tree.map(|tree| tree.path.clone())
        };
        if let Some(folder) = own.or_else(tree) {
            return folder;
        }
        let cwd = agent.talk.cwd.as_deref();
        cwd.filter(|cwd| repo.relative(cwd, "").is_some() && Path::new(cwd).is_dir())
            .map_or_else(|| repo.root.clone(), PathBuf::from)
    }

    /// Finds out again about the checkout of the conversation being read,
    /// when it has done something since, or its checks are still running.
    fn keep_current(&mut self, ctx: &egui::Context) {
        if self.source.is_none() {
            return;
        }
        let Some(open) = self.desk.open.clone() else {
            return;
        };
        let mut agents = self.board.snapshot.agents.iter();
        let Some(agent) = agents.find(|agent| agent.key == open).cloned() else {
            return;
        };
        let now = feed::now_ms();
        let work = self.desk.works.entry(Arc::clone(&open)).or_default();
        let moving = work.pull.as_ref().is_some_and(PullRequest::is_moving);
        // One at work changes all the time: once it stops is soon enough.
        let is = Some((agent.last, agent.state));
        let changed = work.as_of.is_none() || (work.as_of != is && !agent.state.is_working());
        if changed || (moving && now - work.at > MOVING_MS) {
            work.as_of = is;
            work.at = now;
            self.look_into(ctx, &agent);
        } else if moving {
            let next = std::time::Duration::from_millis(MOVING_MS.unsigned_abs());
            ctx.request_repaint_after(next);
        }
    }

    /// Asks git, and GitHub if it knows the branch, about `agent`'s work.
    fn look_into(&self, ctx: &egui::Context, agent: &Agent) {
        let root = self.board.snapshot.repo.root.clone();
        let folder = self.folder_of(agent);
        let edited: BTreeSet<String> = desk::touches_of(&self.board.snapshot, agent)
            .filter(|touch| touch.kind == Kind::Edit)
            .map(|touch| touch.path.to_string())
            .collect();
        let session = Arc::clone(&agent.session);
        let page = agent.talk.pull_request.clone();
        let branch = agent.branch.clone();
        self.errands.run(ctx, move |tell| {
            let found = review::read(&root, &folder, &edited);
            let found = found.map_err(|error| format!("{error:#}"));
            let standing = forge::standing(&folder)
                .inspect_err(|error| log::warn!("{error:#}"))
                .ok()
                // Its folder may have moved on to work that is not its own.
                .filter(|standing| branch.is_none_or(|branch| branch == standing.branch));
            tell(News::Checkout(
                Arc::clone(&session),
                found,
                standing.clone(),
            ));
            // A pull request from the main branch would be somebody else's.
            let pushed = standing.filter(|standing| {
                let own = !matches!(standing.branch.as_str(), "" | "main" | "master");
                own && standing.remote.is_some() && standing.ahead.is_some()
            });
            let which = page.or_else(|| pushed.map(|standing| standing.branch));
            if let Some(which) = which {
                match forge::pull_request(&folder, &which) {
                    Ok(pull) => tell(News::Pull(session, pull)),
                    // Not every remote is GitHub, nor is `gh` everywhere.
                    Err(error) => log::info!("{which}: {error:#}"),
                }
            }
        });
    }

    /// Takes in what an errand found out.
    fn hear(&mut self, ctx: &egui::Context, news: News) {
        let works = &mut self.desk.works;
        match news {
            News::Checkout(session, found, standing) => {
                let work = works.entry(session).or_default();
                work.found = Some(found);
                work.standing = standing;
            }
            News::Pull(session, pull) => works.entry(session).or_default().pull = pull,
            News::Done(session, outcome) => {
                let work = works.entry(session).or_default();
                work.busy = false;
                // Look again, whether it worked or got half way.
                work.as_of = None;
                match outcome {
                    Ok(text) => {
                        work.settled();
                        say(ctx, &text);
                    }
                    Err(text) => say(ctx, &text),
                }
                self.crew.measure(&self.board.snapshot.repo.root);
            }
            News::Issues(found) => self.desk.form.issues = Issues::Here(found),
        }
    }

    /// Does `what` in `session`'s checkout, away from the window.
    fn do_there(
        &mut self,
        ctx: &egui::Context,
        session: &Arc<str>,
        what: impl FnOnce(&Path) -> anyhow::Result<String> + Send + 'static,
    ) {
        let mut agents = self.board.snapshot.agents.iter();
        let Some(agent) = agents.find(|agent| agent.key == *session) else {
            return;
        };
        let folder = self.folder_of(agent);
        let session = Arc::clone(session);
        let work = self.desk.works.entry(Arc::clone(&session)).or_default();
        if std::mem::replace(&mut work.busy, true) {
            return;
        }
        self.errands.run(ctx, move |tell| {
            let outcome = what(&folder).map_err(|error| format!("{error:#}"));
            tell(News::Done(session, outcome));
        });
    }

    /// Says so if something could not be opened.
    fn opened(ctx: &egui::Context, outcome: anyhow::Result<()>) {
        if let Err(error) = outcome {
            say(ctx, &format!("{error:#}"));
        }
    }

    /// Opens the file at `path` in the editor.
    fn edit(&self, ctx: &egui::Context, path: &Path, line: Option<u32>) {
        if let Some(editor) = &self.editor {
            Self::opened(ctx, editor.open(path, line));
        }
    }

    /// Writes, but does not send, the message that would have the agent of
    /// the worktree called `name` sort out why it could not be merged.
    fn offer_to_catch_up(&mut self, name: &str) {
        let repo = &self.board.snapshot.repo;
        let works_there = |agent: &&Agent| {
            let tree = self.crew.tree_of(&repo.root, agent);
            agent.is_session() && tree.is_some_and(|tree| tree.name == name)
        };
        if let Some(agent) = self.board.snapshot.agents.iter().find(works_there) {
            let draft = self.desk.drafts.entry(Arc::clone(&agent.key)).or_default();
            if draft.is_empty() {
                *draft = format!(
                    "Your branch no longer merges into {0}. Merge {0} into it, resolve the \
                     conflicts keeping both sides' intent, and check that it still works.",
                    repo.branch
                );
            }
        }
    }

    /// Keeps what must outlast the window.
    pub fn leave(&mut self) {
        if let Some(folder) = &self.folder
            && let Err(error) = crew::park(folder, &self.crew.waiting())
        {
            log::warn!("the queue could not be kept: {error:#}");
        }
    }

    /// Carries out what the desk was asked for.
    fn act(&mut self, ctx: &egui::Context, act: Act) {
        let find = |app: &Self, session: &str| {
            let mut agents = app.board.snapshot.agents.iter();
            agents.find(|agent| agent.key.as_ref() == session).cloned()
        };
        match act {
            Act::Open(session) => self.turn_to(Some(session)),
            Act::Compose => self.turn_to(None),
            Act::Launch(order) => {
                let session: Arc<str> = order.session.as_str().into();
                let waits = order.after.is_some();
                self.crew.take_on(order);
                self.look_at(Scope::Live);
                if !waits && self.crew.member(&session).is_some_and(Member::is_running) {
                    self.turn_to(Some(session));
                }
            }
            Act::Say(session, text) => {
                if let Some(agent) = find(self, &session) {
                    let past = self.past(&agent);
                    self.crew.say(text, past);
                }
            }
            Act::Copy(session, text) => {
                if let Some(agent) = find(self, &session) {
                    let order = Order {
                        session: crew::new_session(),
                        name: format!("{} (copy)", agent.name),
                        prompt: text,
                        begin: Begin::Copy(session.to_string()),
                        ..self.past(&agent)
                    };
                    let copy: Arc<str> = order.session.as_str().into();
                    self.crew.take_on(order);
                    self.turn_to(Some(copy));
                }
            }
            Act::Reply(session, ask, reply) => {
                self.crew.reply(&session, &ask, &reply);
                self.desk.answers.remove(&ask.id);
            }
            Act::Stop(session) => self.crew.stop(&session),
            Act::Start(session) => self.crew.start_now(&session),
            Act::Forget(session) => self.crew.forget(&session),
            Act::AtOnce(count) => self.crew.at_once = count,
            Act::Settle(session, done) => {
                if let Some(agent) = find(self, &session) {
                    self.memory.settle(&agent, done);
                    if done {
                        self.next_after(&session);
                    }
                }
            }
            Act::Map(session, at) => {
                self.look_at(Scope::Session(session));
                self.playhead = at;
                self.open(Page::Map);
            }
            Act::Merge(name, task) => {
                let root = self.board.snapshot.repo.root.clone();
                self.crew.settle(&root, &name, Some(task));
            }
            Act::Discard(name) => {
                let root = self.board.snapshot.repo.root.clone();
                self.crew.settle(&root, &name, None);
            }
            Act::Brief(session) => {
                if let Some(agent) = find(self, &session) {
                    ctx.copy_text(digest::brief(&agent, &self.desk.turns));
                    say(ctx, "Summary copied");
                }
            }
            Act::Watch(root) => self.watch(ctx, root),
            Act::Later(session, text, from) => {
                if let Some(agent) = find(self, &session) {
                    let past = self.past(&agent);
                    self.crew.say_later(text, past, from);
                }
            }
            Act::Suggest(session, text) => {
                self.desk.drafts.insert(session, text);
            }
            Act::Review(session, open) => {
                let work = self.desk.works.entry(session).or_default();
                work.open = open;
                if open {
                    // It may have been changed by hand since.
                    work.as_of = None;
                }
            }
            Act::Commit(session, paths, message) => {
                self.do_there(ctx, &session, move |folder| {
                    let id = review::commit(folder, &paths, &message)?;
                    Ok(format!("Committed as {id}"))
                });
            }
            Act::Push(session) => self.do_there(ctx, &session, |folder| {
                let pushed = forge::push(folder)?;
                Ok(format!("Pushed {}", pushed.branch))
            }),
            Act::Draft(session) => {
                let last = self.desk.turns.last();
                let proposal = Proposal {
                    base: self.board.snapshot.repo.branch.clone(),
                    title: find(self, &session).map_or_else(String::new, |agent| agent.name),
                    body: last
                        .and_then(|turn| turn.outcome.as_deref())
                        .unwrap_or_default()
                        .to_owned(),
                    draft: false,
                };
                self.desk.works.entry(session).or_default().proposal = Some(proposal);
            }
            Act::Propose(session, proposal) => self.do_there(ctx, &session, move |folder| {
                let url = forge::propose(folder, &proposal)?;
                Ok(format!("Opened {url}"))
            }),
            Act::Clip(text) => {
                ctx.copy_text(text);
                say(ctx, "Copied: paste it where that session is open");
            }
            Act::Edit(path, line) => self.edit(ctx, &path, line),
            Act::Terminal(session) => {
                if let Some(agent) = find(self, &session) {
                    Self::opened(ctx, editor::terminal(&self.folder_of(&agent)));
                }
            }
            Act::Issues => {
                let root = self.board.snapshot.repo.root.clone();
                self.errands.run(ctx, move |tell| {
                    let found = forge::issues(&root);
                    tell(News::Issues(found.map_err(|error| format!("{error:#}"))));
                });
            }
        }
        self.restaff();
    }

    /// Work that continues `agent` where it left off.
    fn past(&self, agent: &Agent) -> Order {
        let root = self.board.snapshot.repo.root.clone();
        let folder = agent.talk.home.as_ref().map_or(root.clone(), PathBuf::from);
        Order {
            session: agent.key.to_string(),
            name: agent.name.clone(),
            prompt: String::new(),
            root,
            place: crew::Place::Folder(folder),
            begin: Begin::Resume,
            model: None,
            mode: Mode::Ask,
            after: None,
            from: None,
        }
    }

    /// Reads `session`, or shows the form. What was being read counts as
    /// read once you leave it, not before: it would jump away under you.
    fn turn_to(&mut self, session: Option<Arc<str>>) {
        if self.desk.open != session
            && let Some(open) = &self.desk.open
            && let Some(agent) = self.board.snapshot.agents.iter().find(|a| a.key == *open)
        {
            self.memory.see(agent);
        }
        self.desk.open(session);
        self.crew.measure(&self.board.snapshot.repo.root);
    }

    /// Turns to the conversation that wants something next, now that
    /// `session` does not.
    fn next_after(&mut self, session: &str) {
        let wants = |entry: &&Entry| match entry.shelf {
            Shelf::NeedsYou | Shelf::News => entry.session.as_ref() != session,
            Shelf::Working | Shelf::Settled => false,
        };
        let next = self.entries.iter().find(wants);
        let next = next.map(|entry| Arc::clone(&entry.session));
        self.desk.open(next);
    }

    /// Turns to the repository at `root`. The crew carries on in the old
    /// one.
    fn watch(&mut self, ctx: &egui::Context, root: PathBuf) {
        let Some(source) = self.source.clone() else {
            return;
        };
        let source = Source {
            repo: root,
            ..source
        };
        let turned = Feed::open(source.clone()).and_then(|feed| self.follow(ctx, source, feed));
        if let Err(error) = turned {
            say(ctx, &format!("{error:#}"));
        }
    }

    /// Asks before agents at work are stopped by closing the window.
    fn ask_to_leave(&mut self, ctx: &egui::Context) {
        let closing = ctx.input(|input| input.viewport().close_requested());
        if closing && !self.left && self.crew.running() > 0 {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.leaving = true;
        }
        if !self.leaving {
            return;
        }
        let count = self.crew.running();
        let left = AtomicBool::new(false);
        MaterialDialog::new(
            egui::Id::unique("leaving"),
            "Stop the agents?",
            &mut self.leaving,
        )
        .supporting_text(format!(
            "{} still at work, started from this window. Closing it stops them. \
                 What they have done stays, and you can resume them later.",
            marks::count(count, "agent")
        ))
        .text_action("Keep them running", || {})
        .filled_action("Stop and close", || left.store(true, Ordering::Relaxed))
        .show(ctx);
        if left.load(Ordering::Relaxed) {
            self.left = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Asks before a worktree is thrown away; the act, once agreed to.
    fn ask_to_discard(&mut self, ctx: &egui::Context) -> Option<Act> {
        let name = self.desk.discarding.clone()?;
        let root = &self.board.snapshot.repo.root;
        let tree = self.crew.trees(root).iter().find(|tree| tree.name == name);
        let what = tree.map_or_else(String::new, |tree| {
            format!(
                "{} changed on {} will be deleted. This cannot be undone.",
                marks::count(tree.files, "file"),
                tree.branch()
            )
        });
        let agreed = AtomicBool::new(false);
        let mut open = true;
        MaterialDialog::new(
            egui::Id::unique("discard"),
            "Throw this work away?",
            &mut open,
        )
        .supporting_text(what)
        .text_action("Keep it", || {})
        .destructive_action("Throw away", || agreed.store(true, Ordering::Relaxed))
        .show(ctx);
        if !open {
            self.desk.discarding = None;
        }
        agreed.load(Ordering::Relaxed).then_some(Act::Discard(name))
    }

    /// Moves the replay on by the time since the last frame.
    fn advance(&mut self, ctx: &egui::Context) {
        if !self.playing {
            return;
        }
        let clock = &self.board.clock;
        let speed = transport::SPEEDS
            .get(self.speed)
            .map_or(1.0, |(_, speed)| *speed);
        let step = ctx.input(|input| input.stable_dt.min(0.1)) * speed * 1000.0;
        let from = clock.working(self.playhead.unwrap_or(i64::MAX));
        let to = from + step as i64;
        if to >= clock.length() {
            self.playing = false;
            self.playhead = None;
        } else {
            self.playhead = Some(clock.real(to));
        }
        ctx.request_repaint();
    }

    /// Draws one frame.
    pub fn show(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        // Only the newest matters: each holds everything.
        if let Some(snapshot) = self
            .snapshots
            .as_ref()
            .and_then(|snapshots| snapshots.try_iter().last())
        {
            self.take(snapshot);
        }
        self.advance(&ctx);
        let board = std::mem::take(&mut self.board);
        let moment = self.moment(&board);
        let heat = board.heat(moment, self.kinds, self.only.as_deref());
        let only = self.only.clone();
        let selected = self.selected.clone();
        let view = View {
            board: &board,
            heat: &heat,
            moment,
            following: self.playhead.is_none(),
            only: only.as_ref(),
            selected: selected.as_ref(),
            zoom: self.zoom,
        };
        let (scope, act) = self.lay_out(ui, &view);
        if view.following && board.is_live() {
            // Tiles cool with time even when nothing new arrives.
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
        self.board = board;
        if let Some(scope) = scope {
            self.look_at(scope);
        }
        let act = act.or_else(|| self.ask_to_discard(&ctx));
        if let Some(act) = act {
            self.act(&ctx, act);
        }
        self.ask_to_leave(&ctx);
        SnackbarHost::new().show(&ctx);
    }

    /// The moment being looked at. The board is passed in because it is out
    /// on loan while a frame is drawn.
    fn moment(&self, board: &Board) -> i64 {
        self.playhead.unwrap_or_else(|| {
            if board.is_live() {
                feed::now_ms()
            } else {
                // Nothing is running: the end is the last thing that
                // happened, not now.
                board.touches().next_back().map_or(0, |touch| touch.at)
            }
        })
    }

    /// Places every part of the window; the scope and the act asked for, if
    /// they were.
    fn lay_out(&mut self, ui: &mut Ui, view: &View<'_>) -> (Option<Scope>, Option<Act>) {
        let ctx = ui.ctx().clone();
        let surface = theme::role(&ctx, ColorRole::Surface);
        let plain = Frame::new().fill(surface);
        let mut scope = None;
        Panel::left("rail")
            .frame(plain)
            .exact_size(96.0)
            .resizable(false)
            .show_separator_line(false)
            .show(ui, |ui| {
                let mut rail = NavigationRail::new(&mut self.page).id_salt("pages");
                for page in Page::ALL {
                    let wanting = self
                        .entries
                        .iter()
                        .filter(|entry| entry.shelf == Shelf::NeedsYou)
                        .count();
                    let mut item = page.item();
                    if page == Page::Desk && wanting > 0 {
                        item = item.badge(NavigationBadge::Large(wanting.to_string()));
                    }
                    rail = rail.item(item);
                }
                ui.add(rail);
            });
        Panel::top("bar")
            .frame(plain)
            .show_separator_line(false)
            .show(ui, |ui| self.bar(ui, view));
        if self.shown() == Page::Desk {
            let data = Data {
                snapshot: &view.board.snapshot,
                entries: &self.entries,
                crew: &self.crew,
                editor: self.editor.as_ref(),
                now: feed::now_ms(),
            };
            return (None, desk::show(ui, &data, &mut self.desk));
        }
        let mut act = None;
        Panel::bottom("transport")
            .frame(plain.inner_margin(Margin::symmetric(16, 8)))
            .exact_size(68.0)
            .resizable(false)
            .show_separator_line(false)
            .show(ui, |ui| {
                match transport::show(ui, view, self.playing, &mut self.speed) {
                    Some(transport::Click::Play(on)) => {
                        self.playing = on;
                        if on && self.playhead.is_none() {
                            // At the end there is nothing left to play.
                            self.playhead = Some(view.board.clock.real(0));
                        }
                    }
                    Some(transport::Click::Seek(moment)) => self.playhead = Some(moment),
                    Some(transport::Click::Follow) => {
                        self.playhead = None;
                        self.playing = false;
                    }
                    None => {}
                }
            });
        Panel::right("side")
            .frame(plain.inner_margin(Margin {
                left: 8,
                right: 16,
                top: 4,
                bottom: 0,
            }))
            .exact_size(SIDE)
            .resizable(false)
            .show_separator_line(false)
            .show(ui, |ui| {
                if let Some(place) = view.selected {
                    match inspector::show(ui, view, place, self.editor.as_ref()) {
                        Some(inspector::Click::Back) => self.selected = None,
                        Some(inspector::Click::Edit(path)) => {
                            let path = view.board.snapshot.repo.root.join(path);
                            self.edit(&ctx, &path, None);
                        }
                        None => {}
                    }
                    return;
                }
                match agents::show(ui, view) {
                    Some(agents::Click::Only(only)) => self.only = only,
                    Some(agents::Click::Scope(wanted)) => scope = Some(wanted),
                    None => {}
                }
            });
        egui::CentralPanel::default()
            .frame(plain.inner_margin(Margin {
                left: 0,
                right: 8,
                top: 0,
                bottom: 4,
            }))
            .show(ui, |ui| {
                act = self.filters(ui, view);
                ui.add_space(4.0);
                self.page(ui, view);
            });
        (scope, act)
    }

    /// The page showing.
    fn shown(&self) -> Page {
        Page::ALL.get(self.page).copied().unwrap_or(Page::Desk)
    }

    /// The app bar: which repository this is.
    fn bar(&mut self, ui: &mut Ui, view: &View<'_>) {
        let repo = &view.board.snapshot.repo;
        let toggled = AtomicBool::new(false);
        let (icon, name) = if self.dark {
            ("light_mode", "Use the light theme")
        } else {
            ("dark_mode", "Use the dark theme")
        };
        let title = if repo.name.is_empty() {
            crate::NAME
        } else {
            repo.name.as_str()
        };
        let mut bar = MaterialTopAppBar::regular(title)
            .id_salt("bar")
            .action(icon, name, || toggled.store(true, Ordering::Relaxed));
        if !repo.files.is_empty() {
            bar = bar.subtitle(format!(
                "{} · {} touched of {}",
                repo.branch,
                marks::count(view.heat.files.len(), "file"),
                repo.files.len()
            ));
        }
        ui.add(bar);
        if toggled.load(Ordering::Relaxed) {
            self.dark = !self.dark;
            theme::apply(ui.ctx(), self.dark);
        }
    }

    /// The filter row, which is also the legend; the conversation to read,
    /// if one was asked for.
    fn filters(&mut self, ui: &mut Ui, view: &View<'_>) -> Option<Act> {
        let mut act = None;
        ui.horizontal(|ui| {
            for (kind, on) in Kind::ALL.iter().zip(&mut self.kinds) {
                marks::legend(ui, *kind);
                ui.add(MaterialChip::filter(kind.label(), on));
                ui.add_space(8.0);
            }
            if let Some(only) = view.only
                && let Some(letter) = view.board.letter_of(only)
            {
                let chip = MaterialChip::input(format!("Only agent {letter}")).removable(true);
                let shown = chip.show(ui);
                if shown.removed() || shown.clicked() {
                    self.only = None;
                }
            }
            // The one agent shown, or the one session in view.
            let session = match (view.only, view.board.scope()) {
                (Some(only), _) => {
                    let mut agents = view.board.agents();
                    let agent = agents.find(|(_, agent)| agent.key == *only);
                    agent.map(|(_, agent)| Arc::clone(&agent.session))
                }
                (None, Scope::Session(session)) => Some(Arc::clone(session)),
                (None, Scope::Live) => None,
            };
            if let Some(session) = session {
                let read = MaterialButton::text("Read the conversation").leading_icon("chat");
                if ui.add(read).clicked() {
                    self.open(Page::Desk);
                    act = Some(Act::Open(session));
                }
            }
            if let Some(area) = view.zoom {
                let areas = &view.board.snapshot.repo.areas;
                let name = areas.get(area).map_or("", String::as_str);
                let back = MaterialButton::text(format!("Whole map, from {name}"));
                if ui.add(back).clicked() {
                    self.zoom = None;
                }
            }
        });
        act
    }

    /// The page showing.
    fn page(&mut self, ui: &mut Ui, view: &View<'_>) {
        let picked = match self.shown() {
            // It fills the window and is drawn before this.
            Page::Desk => None,
            Page::Map => {
                let space = ui.available_rect_before_wrap();
                let fresh = self
                    .layout
                    .as_ref()
                    .is_some_and(|(at, zoom, _)| *at == space && *zoom == self.zoom);
                if !fresh {
                    let layout = self.tree.layout(space, self.zoom);
                    self.layout = Some((space, self.zoom, layout));
                }
                let click = self
                    .layout
                    .as_ref()
                    .and_then(|(_, _, layout)| map::show(ui, view, layout));
                match click {
                    Some(map::Click::Select(place)) => Some(place),
                    Some(map::Click::Zoom(zoom)) => {
                        self.zoom = zoom;
                        self.selected = None;
                        None
                    }
                    None => None,
                }
            }
            Page::Lanes => lanes::show(ui, view),
            Page::Files => table::show(ui, view),
        };
        if let Some(place) = picked {
            // A second click on the same thing puts it back.
            self.selected = (view.selected != Some(&place)).then_some(place);
        }
    }
}
