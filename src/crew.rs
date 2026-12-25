// ============================================================================
// Module:       crew
// Description:  The agents this window runs: starts, queues, steers and stops
//               them.
//
// Dependencies: anyhow, serde, serde_json, uuid, std::{process, sync::mpsc, thread};
//               crate::{activity, desk, repo, wire, worktree}
// ============================================================================

//! Running agents.
//!
//! Each agent is a `claude` process of its own, spoken to over [`wire`]. A
//! process lives for as long as there is work: once a turn has ended and
//! nothing is left running in the background, its input is closed and it
//! exits. Writing to a session that has exited resumes it. So "follow up on
//! an agent I started" and "pick up last week's conversation" are one thing,
//! and an idle agent costs nothing.
//!
//! The rest of the app learns what an agent does from its transcript, as for
//! any other session. The crew adds only what a transcript cannot say: what
//! is queued, what is being asked, and why something failed.
//!
//! Git and process start-up can take seconds, so both happen on threads,
//! which report back on a channel that [`Crew::tick`] empties.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::activity::Agent;
use crate::repo::{find_program, windowless};
use crate::wire::{self, Ask, Event};
use crate::worktree::{self, Tree};

/// How long an interrupted agent has to stop by itself.
const GRACE: Duration = Duration::from_secs(5);

/// The most of a failed process's last words that are kept, in bytes.
const LAST_WORDS: usize = 2_000;

/// How many agents work at once, until it is changed.
const AT_ONCE: usize = 4;

/// What an agent may do without asking.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    /// Look around. It asks before anything else.
    #[default]
    Ask,
    /// Edit files in its folder too.
    Edit,
    /// Whatever Claude Code's own safety check lets through.
    Auto,
    /// Look around, then propose a plan.
    Plan,
}

impl Mode {
    /// Every mode, most careful first.
    pub const ALL: [Self; 4] = [Self::Ask, Self::Edit, Self::Auto, Self::Plan];

    /// The words shown for it.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Ask => "Ask first",
            Self::Edit => "Edit freely",
            Self::Auto => "Auto",
            Self::Plan => "Plan first",
        }
    }

    /// Claude Code's name for it.
    fn flag(self) -> &'static str {
        match self {
            Self::Ask => "manual",
            Self::Edit => "acceptEdits",
            Self::Auto => "auto",
            Self::Plan => "plan",
        }
    }
}

/// Where an agent works.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Place {
    /// In your checkout.
    Here,
    /// In a worktree by this name, made when it starts.
    Worktree(String),
    /// Where the conversation it continues took place.
    Folder(PathBuf),
}

/// How its conversation begins.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Begin {
    /// From nothing.
    Fresh,
    /// Where it left off.
    Resume,
    /// From a copy of another session, which is left alone.
    Copy(String),
}

/// A piece of work for an agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Order {
    /// The session's id, chosen before it starts.
    pub session: String,
    /// What to call it.
    pub name: String,
    /// What it is asked.
    pub prompt: String,
    /// The repository.
    pub root: PathBuf,
    /// Where it works.
    pub place: Place,
    /// How it begins.
    pub begin: Begin,
    /// Which model, if not the usual one.
    pub model: Option<String>,
    /// What it may do without asking.
    pub mode: Mode,
    /// The session that has to finish first.
    pub after: Option<String>,
    /// Not before this moment, Unix milliseconds.
    #[serde(default)]
    pub from: Option<i64>,
}

/// How an agent's work came to an end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// It finished.
    Done,
    /// You stopped it.
    Stopped,
    /// It could not go on, and why.
    Failed(String),
}

/// Where a piece of work stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Waiting for its turn.
    Queued,
    /// Waiting for you to start it, and why.
    Held(String),
    /// At work.
    Running,
    /// Not at work.
    Over(End),
}

/// A running process.
struct Link {
    /// The process, shared with the threads that wait for and stop it.
    child: Arc<Mutex<Child>>,
    /// Its input; gone once it has nothing left to do.
    input: Option<ChildStdin>,
}

/// One agent of the crew.
pub struct Member {
    /// What it was asked to do.
    pub order: Order,
    /// Where that stands.
    pub stage: Stage,
    /// What it is waiting for, oldest first.
    pub asks: Vec<Ask>,
    /// What this session has cost here, in US dollars.
    pub cost: f64,
    /// When it was taken on, Unix milliseconds.
    pub since: i64,
    /// Its process.
    link: Option<Link>,
    /// Messages it has not been given yet.
    unsent: Vec<String>,
    /// Whether a prompt was sent that no result has answered.
    owes: bool,
    /// Whether its conversation exists, so that it can be resumed.
    begun: bool,
    /// Whether it was told to stop.
    stopping: bool,
    /// What went wrong in the latest turn.
    error: Option<String>,
}

/// What a thread reports.
enum Report {
    /// The process of this session started.
    Started(String, Link),
    /// It said something.
    Said(String, Event),
    /// It exited; why, if it failed.
    Exited(String, Option<String>),
    /// The repository's worktrees, measured.
    Trees(PathBuf, Vec<Tree>),
    /// A worktree was merged or removed, or was not.
    Settled {
        /// The repository.
        root: PathBuf,
        /// The worktree.
        name: String,
        /// What to say about it.
        outcome: Result<String, String>,
    },
}

/// Something to tell the person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    /// What.
    pub text: String,
    /// The worktree that could not be merged, if that is what it is about.
    pub unmerged: Option<String>,
}

/// How Claude Code is started.
#[derive(Clone, Debug)]
pub struct Program {
    /// The executable.
    pub path: PathBuf,
    /// Its folder, when it is not the usual one.
    pub claude_dir: Option<PathBuf>,
}

impl Program {
    /// Claude Code as installed: `claude` on the search path.
    #[must_use]
    pub fn installed(claude_dir: Option<PathBuf>) -> Self {
        let path = find_program("claude").unwrap_or_else(|| PathBuf::from("claude"));
        Self { path, claude_dir }
    }
}

/// The agents this window runs.
pub struct Crew {
    /// How to start one.
    program: Program,
    /// Everyone, in the order they were taken on.
    members: Vec<Member>,
    /// The most that work at once.
    pub at_once: usize,
    /// Each repository's worktrees, as last measured.
    trees: HashMap<PathBuf, Vec<Tree>>,
    /// Worktrees being merged or removed.
    settling: HashSet<String>,
    /// What there is to tell.
    notices: Vec<Notice>,
    /// Where threads report.
    send: mpsc::Sender<Report>,
    /// What they reported.
    receive: mpsc::Receiver<Report>,
    /// Wakes the window.
    wake: Arc<dyn Fn() + Send + Sync>,
}

/// A new session's id.
#[must_use]
pub fn new_session() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Where work that had not started is kept while no window is open.
fn parked(folder: &Path) -> PathBuf {
    folder.join("queue.json")
}

/// Keeps `orders` in `folder` for the next window.
///
/// # Errors
///
/// When they cannot be written.
pub fn park(folder: &Path, orders: &[Order]) -> anyhow::Result<()> {
    if orders.is_empty() {
        return Ok(());
    }
    crate::desk::save(&parked(folder), &orders)
}

/// The orders kept in `folder`, which are then this window's alone: a second
/// one must not start them too.
#[must_use]
pub fn unpark(folder: &Path) -> Vec<Order> {
    let path = parked(folder);
    // Usually there is none.
    let Ok(bytes) = std::fs::read(&path) else {
        return Vec::new();
    };
    match serde_json::from_slice(&bytes) {
        Ok(orders) => {
            if let Err(error) = std::fs::remove_file(&path) {
                log::warn!("{}: {error}", path.display());
            }
            orders
        }
        Err(error) => {
            log::warn!("{}: {error}", path.display());
            Vec::new()
        }
    }
}

/// Writes one line to a process.
fn write(input: &mut ChildStdin, value: &Value) -> std::io::Result<()> {
    input.write_all(format!("{value}\n").as_bytes())?;
    input.flush()
}

/// Ends the process and everything it started, unless it has exited.
fn kill(child: &Mutex<Child>) {
    let mut child = child.lock().unwrap_or_else(PoisonError::into_inner);
    // Asked first: the id of a process that is gone may be another's by now.
    if !matches!(child.try_wait(), Ok(None)) {
        return;
    }
    if cfg!(windows) {
        let id = child.id().to_string();
        let ended = windowless("taskkill")
            .args(["/T", "/F", "/PID", &id])
            .output();
        if ended.is_ok_and(|output| output.status.success()) {
            return;
        }
    }
    if let Err(error) = child.kill() {
        log::warn!("an agent could not be stopped: {error}");
    }
}

/// Starts the process `order` asks for.
fn start(program: &Program, order: &Order) -> anyhow::Result<Child> {
    let folder = match &order.place {
        Place::Here => order.root.clone(),
        Place::Worktree(name) => worktree::open(&order.root, name)?,
        Place::Folder(folder) => folder.clone(),
    };
    anyhow::ensure!(
        folder.is_dir(),
        "the folder it worked in is gone: {}",
        folder.display()
    );
    let mut command = windowless(&program.path);
    command
        .current_dir(&folder)
        .args(["-p", "--verbose"])
        .args(["--input-format", "stream-json"])
        .args(["--output-format", "stream-json"])
        .args(["--permission-prompt-tool", "stdio"])
        .args(["--permission-mode", order.mode.flag()]);
    match &order.begin {
        Begin::Fresh => {
            command.args(["--session-id", &order.session]);
            command.args(["--name", &order.name]);
        }
        Begin::Resume => {
            command.args(["--resume", &order.session]);
        }
        Begin::Copy(from) => {
            command.args(["--resume", from, "--fork-session"]);
            command.args(["--session-id", &order.session]);
            command.args(["--name", &order.name]);
        }
    }
    if let Some(model) = &order.model {
        command.args(["--model", model]);
    }
    if let Some(folder) = &program.claude_dir {
        command.env("CLAUDE_CONFIG_DIR", folder);
    }
    command
        // Set when this window was itself started by Claude Code, which
        // would otherwise take the agent for a part of that session.
        .env_remove("CLAUDECODE")
        // Without it nothing says when background work has ended.
        .env("CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("{} could not be started", program.path.display()))
}

/// Runs `order` to its end, reporting as it goes.
fn run(program: &Program, order: &Order, report: &impl Fn(Report)) -> anyhow::Result<()> {
    let mut child = start(program, order)?;
    let session = &order.session;
    let output = child.stdout.take().context("it has no output")?;
    let mut errors = child.stderr.take().context("it has no error output")?;
    let input = child.stdin.take();
    let child = Arc::new(Mutex::new(child));
    report(Report::Started(
        session.clone(),
        Link {
            child: Arc::clone(&child),
            input,
        },
    ));
    // Read beside the output: a process blocks when nobody reads either.
    let errors = std::thread::spawn(move || {
        let mut last = Vec::new();
        let mut piece = [0_u8; 1024];
        while let Ok(length @ 1..) = errors.read(&mut piece) {
            last.extend_from_slice(piece.get(..length).unwrap_or_default());
            let over = last.len().saturating_sub(LAST_WORDS);
            last.drain(..over);
        }
        String::from_utf8_lossy(&last).trim().to_owned()
    });
    for line in BufReader::new(output).lines() {
        if let Some(event) = wire::read(&line?) {
            report(Report::Said(session.clone(), event));
        }
    }
    let status = child
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .wait()?;
    let words = errors.join().unwrap_or_default();
    let failure = (!status.success()).then(|| {
        if words.is_empty() {
            format!("Claude Code ended with {status}")
        } else {
            words
        }
    });
    report(Report::Exited(session.clone(), failure));
    Ok(())
}

impl Member {
    /// Taken on, not started.
    fn new(order: Order, stage: Stage) -> Self {
        Self {
            unsent: vec![order.prompt.clone()],
            order,
            stage,
            asks: Vec::new(),
            cost: 0.0,
            since: crate::feed::now_ms(),
            link: None,
            owes: false,
            begun: false,
            stopping: false,
            error: None,
        }
    }

    /// Whether it is at work.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.stage == Stage::Running
    }

    /// Whether it was told to stop and has not yet.
    #[must_use]
    pub fn is_stopping(&self) -> bool {
        self.is_running() && self.stopping
    }

    /// Whether it has yet to start.
    #[must_use]
    pub fn is_waiting(&self) -> bool {
        match self.stage {
            Stage::Queued | Stage::Held(_) => true,
            Stage::Running | Stage::Over(_) => false,
        }
    }

    /// Gives the process what it has not been given, if it can take it.
    fn deliver(&mut self) {
        let Some(input) = self.link.as_mut().and_then(|link| link.input.as_mut()) else {
            return;
        };
        while let Some(text) = self.unsent.first() {
            if let Err(error) = write(input, &wire::prompt(text)) {
                // It is on its way out; the message stays for the next one.
                log::warn!("{}: {error}", self.order.name);
                return;
            }
            self.unsent.remove(0);
            self.owes = true;
        }
    }

    /// Makes its next start pick up where it left off. One that never got
    /// going has nothing to pick up, and starts as it was first meant to.
    fn resume(&mut self) {
        if self.begun {
            self.order.begin = Begin::Resume;
        }
    }

    /// Answers the request called `id`.
    fn reply(&mut self, id: &str, reply: &Value) {
        self.asks.retain(|ask| ask.id != id);
        let input = self.link.as_mut().and_then(|link| link.input.as_mut());
        if let Some(input) = input
            && let Err(error) = write(input, reply)
        {
            log::warn!("{}: {error}", self.order.name);
        }
    }

    /// Asks the process to stop, and makes it if it does not.
    fn stop(&mut self) {
        self.stopping = true;
        let Some(link) = &mut self.link else {
            return;
        };
        self.unsent.clear();
        self.begun = true;
        if let Some(mut input) = link.input.take()
            && let Err(error) = write(&mut input, &wire::interrupt())
        {
            log::warn!("{}: {error}", self.order.name);
        }
        let child = Arc::clone(&link.child);
        std::thread::spawn(move || {
            std::thread::sleep(GRACE);
            kill(&child);
        });
    }

    /// Takes in something the process said.
    fn hear(&mut self, event: Event) {
        self.begun = true;
        match event {
            Event::Ask(ask) => self.asks.push(ask),
            Event::Withdrawn(id) => self.asks.retain(|ask| ask.id != id),
            Event::Result { error, cost } => {
                self.owes = false;
                self.error = error;
                self.cost = cost;
            }
            Event::Idle => {
                // Said of the turn before, if another was asked for since.
                if !self.owes
                    && let Some(link) = &mut self.link
                {
                    link.input = None;
                }
            }
        }
    }
}

impl Crew {
    /// Nobody yet. `wake` is called when there is something for
    /// [`Crew::tick`] to take in.
    #[must_use]
    pub fn new(program: Program, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let (send, receive) = mpsc::channel();
        Self {
            program,
            members: Vec::new(),
            at_once: AT_ONCE,
            trees: HashMap::new(),
            settling: HashSet::new(),
            notices: Vec::new(),
            send,
            receive,
            wake: Arc::new(wake),
        }
    }

    /// Everyone, in the order they were taken on.
    #[must_use]
    pub fn members(&self) -> &[Member] {
        &self.members
    }

    /// The one running `session`, if it is this window's.
    #[must_use]
    pub fn member(&self, session: &str) -> Option<&Member> {
        self.members
            .iter()
            .find(|member| member.order.session == session)
    }

    /// The same, to change.
    fn find(&mut self, session: &str) -> Option<&mut Member> {
        self.members
            .iter_mut()
            .find(|member| member.order.session == session)
    }

    /// How many are at work.
    #[must_use]
    pub fn running(&self) -> usize {
        self.members.iter().filter(|m| m.is_running()).count()
    }

    /// What there is to tell, once.
    pub fn notices(&mut self) -> Vec<Notice> {
        std::mem::take(&mut self.notices)
    }

    /// Takes on `order`. It starts when there is room and what it waits for
    /// has finished.
    pub fn take_on(&mut self, order: Order) {
        self.members.push(Member::new(order, Stage::Queued));
        self.fill();
    }

    /// Takes back work that was still waiting when the window last closed.
    /// It is held: opening a window must not set agents going.
    pub fn restore(&mut self, orders: Vec<Order>) {
        for order in orders {
            let why = "Left from last time".to_owned();
            self.members.push(Member::new(order, Stage::Held(why)));
        }
    }

    /// Everything that has yet to start.
    #[must_use]
    pub fn waiting(&self) -> Vec<Order> {
        self.members
            .iter()
            .filter(|member| member.is_waiting())
            .map(|member| member.order.clone())
            .collect()
    }

    /// Starts `session` now, whatever it was waiting for.
    pub fn start_now(&mut self, session: &str) {
        let (program, send) = (self.program.clone(), self.send.clone());
        let wake = Arc::clone(&self.wake);
        let Some(member) = self.find(session) else {
            return;
        };
        if member.is_running() {
            return;
        }
        member.stage = Stage::Running;
        member.stopping = false;
        member.owes = false;
        member.error = None;
        let order = member.order.clone();
        std::thread::spawn(move || {
            let report = |report| {
                // Nobody listens once the window is gone.
                let _ = send.send(report);
                wake();
            };
            if let Err(error) = run(&program, &order, &report) {
                report(Report::Exited(
                    order.session.clone(),
                    Some(format!("{error:#}")),
                ));
            }
        });
    }

    /// Forgets `session`, unless it is at work.
    pub fn forget(&mut self, session: &str) {
        self.members
            .retain(|member| member.order.session != session || member.is_running());
        self.fill();
    }

    /// Says `text` to `session`: at once if it is at work, by resuming it
    /// if it is not. `past` describes it, for one this window did not start.
    pub fn say(&mut self, text: String, past: Order) {
        let session = past.session.clone();
        let Some(member) = self.find(&session) else {
            self.members.push(Member::new(
                Order {
                    prompt: text,
                    ..past
                },
                Stage::Queued,
            ));
            self.start_now(&session);
            return;
        };
        member.unsent.push(text);
        if member.is_running() {
            member.deliver();
        } else if let Stage::Over(_) = member.stage {
            member.resume();
            self.start_now(&session);
        }
    }

    /// Says `text` to `session` at the moment `from`, by resuming it then.
    /// Until then it waits with the rest of the queue. Only for one that is
    /// not at work: there is no saying where that would be by then.
    pub fn say_later(&mut self, text: String, past: Order, from: i64) {
        let order = Order {
            prompt: text,
            from: Some(from),
            ..past
        };
        match self.find(&order.session) {
            Some(member) if member.is_running() => return,
            Some(member) => {
                let begin = order.begin.clone();
                member.order.prompt.clone_from(&order.prompt);
                member.order.from = order.from;
                member.order.after = None;
                member.order.begin = begin;
                member.unsent = vec![order.prompt];
                member.stage = Stage::Queued;
            }
            None => self.members.push(Member::new(order, Stage::Queued)),
        }
        self.fill();
    }

    /// When the next piece of work that waits for a moment is due.
    #[must_use]
    pub fn next_due(&self) -> Option<i64> {
        let queued = self.members.iter().filter(|m| m.stage == Stage::Queued);
        queued.filter_map(|member| member.order.from).min()
    }

    /// Answers a request of `session`.
    pub fn reply(&mut self, session: &str, ask: &Ask, reply: &Value) {
        if let Some(member) = self.find(session) {
            if ask.is_plan()
                && reply.pointer("/response/response/behavior") == Some(&"allow".into())
            {
                // Its plan is made: resumed later, it is not to make another.
                member.order.mode = Mode::Ask;
            }
            member.reply(&ask.id, reply);
        }
    }

    /// Stops `session`. What it did stays, and it can be resumed.
    pub fn stop(&mut self, session: &str) {
        if let Some(member) = self.find(session)
            && member.is_running()
        {
            member.stop();
        }
    }

    /// Starts what can be started.
    fn fill(&mut self) {
        let ends: HashMap<String, Stage> = self
            .members
            .iter()
            .map(|member| (member.order.session.clone(), member.stage.clone()))
            .collect();
        let mut room = self.at_once.saturating_sub(self.running());
        let mut ready = Vec::new();
        let now = crate::feed::now_ms();
        for member in &mut self.members {
            let early = member.order.from.is_some_and(|from| from > now);
            if member.stage != Stage::Queued || early {
                continue;
            }
            let first = member.order.after.as_ref().map(|after| ends.get(after));
            match first {
                None | Some(Some(Stage::Over(End::Done))) => {
                    if room > 0 {
                        room -= 1;
                        ready.push(member.order.session.clone());
                    }
                }
                Some(Some(Stage::Queued | Stage::Held(_) | Stage::Running)) => {}
                Some(Some(Stage::Over(End::Stopped | End::Failed(_))) | None) => {
                    let why = "What it waited for did not finish".to_owned();
                    member.stage = Stage::Held(why);
                }
            }
        }
        for session in ready {
            self.start_now(&session);
        }
    }

    /// Takes in what has happened and starts what can be started; whether
    /// anything changed.
    pub fn tick(&mut self) -> bool {
        let reports: Vec<Report> = self.receive.try_iter().collect();
        let changed = !reports.is_empty();
        for report in reports {
            self.take_in(report);
        }
        self.fill();
        changed
    }

    /// Takes in one report.
    fn take_in(&mut self, report: Report) {
        match report {
            Report::Started(session, link) => {
                if let Some(member) = self.find(&session) {
                    member.link = Some(link);
                    if member.stopping {
                        member.stop();
                    } else {
                        member.deliver();
                    }
                }
            }
            Report::Said(session, event) => {
                if let Some(member) = self.find(&session) {
                    member.hear(event);
                }
            }
            Report::Exited(session, failure) => {
                let mut root = None;
                let mut again = false;
                if let Some(member) = self.find(&session) {
                    member.link = None;
                    member.asks.clear();
                    let end = if member.stopping {
                        End::Stopped
                    } else if let Some(why) = member.error.take().or(failure) {
                        End::Failed(why)
                    } else {
                        End::Done
                    };
                    // Said while it was leaving: it is to come back for it.
                    again = end == End::Done && !member.unsent.is_empty();
                    member.stage = Stage::Over(end);
                    if again {
                        member.resume();
                    }
                    if let Place::Worktree(_) = member.order.place {
                        root = Some(member.order.root.clone());
                    }
                }
                if again {
                    self.start_now(&session);
                }
                if let Some(root) = root {
                    self.measure(&root);
                }
            }
            Report::Trees(root, trees) => {
                self.trees.insert(root, trees);
            }
            Report::Settled {
                root,
                name,
                outcome,
            } => {
                self.settling.remove(&name);
                self.notices.push(match outcome {
                    Ok(text) => Notice {
                        text,
                        unmerged: None,
                    },
                    Err(text) => Notice {
                        text,
                        unmerged: Some(name),
                    },
                });
                self.measure(&root);
            }
        }
    }

    /// The worktrees of the repository at `root`.
    #[must_use]
    pub fn trees(&self, root: &Path) -> &[Tree] {
        self.trees.get(root).map_or(&[], Vec::as_slice)
    }

    /// The worktree `agent` works in, if it is one made here: by what the
    /// crew was told, or by the folders its transcript names.
    #[must_use]
    pub fn tree_of(&self, root: &Path, agent: &Agent) -> Option<&Tree> {
        let member = self.member(&agent.session);
        let folders = [&agent.talk.cwd, &agent.talk.home];
        self.trees(root).iter().find(|tree| {
            member.is_some_and(|member| member.works_in(tree))
                || folders
                    .into_iter()
                    .flatten()
                    .any(|folder| tree.holds(folder))
        })
    }

    /// The folder the one running `session` works in, if it is this
    /// window's and the folder is there.
    #[must_use]
    pub fn folder_of(&self, session: &str) -> Option<PathBuf> {
        let order = &self.member(session)?.order;
        let folder = match &order.place {
            Place::Here => order.root.clone(),
            Place::Worktree(name) => worktree::path(&order.root, name),
            Place::Folder(folder) => folder.clone(),
        };
        folder.is_dir().then_some(folder)
    }

    /// Whether the worktree called `name` is being merged or removed.
    #[must_use]
    pub fn is_settling(&self, name: &str) -> bool {
        self.settling.contains(name)
    }

    /// Measures the worktrees of the repository at `root` again.
    pub fn measure(&self, root: &Path) {
        let (send, wake) = (self.send.clone(), Arc::clone(&self.wake));
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            match worktree::list(&root) {
                // Nobody listens once the window is gone.
                Ok(trees) => drop(send.send(Report::Trees(root, trees))),
                Err(error) => log::warn!("worktrees could not be listed: {error:#}"),
            }
            wake();
        });
    }

    /// Merges the worktree called `name` into the checkout at `root`, or
    /// with `task` as `None` throws it away. Refused while an agent of this
    /// crew works in it.
    pub fn settle(&mut self, root: &Path, name: &str, task: Option<String>) {
        let in_use = self.members.iter().any(|member| {
            let here = self
                .trees(root)
                .iter()
                .any(|tree| tree.name == name && member.works_in(tree));
            member.is_running() && here
        });
        if in_use || !self.settling.insert(name.to_owned()) {
            return;
        }
        let (send, wake) = (self.send.clone(), Arc::clone(&self.wake));
        let (root, name) = (root.to_path_buf(), name.to_owned());
        std::thread::spawn(move || {
            let outcome = match task {
                Some(task) => worktree::land(&root, &name, &task),
                None => worktree::discard(&root, &name).map(|()| "Thrown away".to_owned()),
            };
            let report = Report::Settled {
                root,
                name,
                outcome: outcome.map_err(|error| format!("{error:#}")),
            };
            // Nobody listens once the window is gone.
            let _ = send.send(report);
            wake();
        });
    }
}

impl Member {
    /// Whether it works in `tree`.
    fn works_in(&self, tree: &Tree) -> bool {
        match &self.order.place {
            Place::Here => false,
            Place::Worktree(name) => *name == tree.name,
            Place::Folder(folder) => tree.holds(&folder.to_string_lossy()),
        }
    }
}

impl Drop for Crew {
    /// Interrupts everyone still at work. Their input closes with the
    /// window, so they exit by themselves.
    fn drop(&mut self) {
        for member in &mut self.members {
            let input = member.link.as_mut().and_then(|link| link.input.take());
            if let Some(mut input) = input
                && let Err(error) = write(&mut input, &wire::interrupt())
            {
                log::warn!("{}: {error}", member.order.name);
            }
        }
    }
}
