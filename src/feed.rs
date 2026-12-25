// ============================================================================
// Module:       feed
// Description:  Follows Claude Code's files for one repository and publishes
//               a snapshot whenever something changed.
//
// Dependencies: anyhow, serde, std::{fs, sync::mpsc, thread};
//               crate::{activity, repo, transcript}
// ============================================================================

//! Where the data comes from.
//!
//! Claude Code keeps, under its own folder:
//!
//! - `projects/<folder name>/<session>.jsonl`, one transcript per session,
//!   the folder named after the directory it ran in;
//! - `projects/<folder name>/<session>/subagents/**/agent-*.jsonl`, one per
//!   subagent, with an `agent-*.meta.json` beside it;
//! - `sessions/<pid>.json`, there only while a session's process runs.
//!
//! [`Feed::poll`] reads what was appended since last time. It polls rather
//! than watches: the files are few, the check is a `stat` each, and Windows
//! reports a growing file late. [`spawn`] runs it on a thread.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime};

use serde::Deserialize;

use crate::activity::{Agent, State, Talk, Touch};
use crate::repo::Repo;
use crate::transcript::Transcript;

/// How often the files are checked.
const POLL: Duration = Duration::from_millis(700);

/// How often the repository's file list is read again.
const REPO_REFRESH: Duration = Duration::from_secs(20);

/// A subagent with no finish mark and no entry for this long is taken to
/// have died with its process.
const SUBAGENT_SILENCE_MS: i64 = 10 * 60 * 1000;

/// Which repository to watch, and where Claude Code's files are.
#[derive(Clone, Debug)]
pub struct Source {
    /// Any folder in the repository.
    pub repo: PathBuf,
    /// Claude Code's folder, usually `~/.claude`.
    pub claude_dir: PathBuf,
}

/// Everything known at one moment.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// The repository.
    pub repo: Arc<Repo>,
    /// Sessions, latest first, each followed by its subagents.
    pub agents: Vec<Agent>,
    /// Every touch by every agent, oldest first.
    pub touches: Vec<Touch>,
    /// Other repositories agents have worked in, latest first.
    pub elsewhere: Vec<Elsewhere>,
}

/// Another repository agents have worked in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Elsewhere {
    /// Its root.
    pub root: PathBuf,
    /// When an agent last did something there, Unix milliseconds.
    pub last: i64,
    /// How many sessions are open there now.
    pub live: usize,
    /// How many of those wait for you.
    pub waiting: usize,
}

/// A running session's own account of itself.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sidecar {
    session_id: Option<String>,
    name: Option<String>,
    status: Option<String>,
    cwd: Option<String>,
}

/// What Claude Code notes about a subagent.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubagentMeta {
    agent_type: Option<String>,
    description: Option<String>,
    finished: Option<bool>,
}

/// One transcript being followed.
struct Tail {
    /// Bytes read so far.
    offset: u64,
    /// The session it belongs to.
    session: Arc<str>,
    /// The subagent's notes, for a subagent.
    meta: Option<SubagentMeta>,
    /// What it said.
    transcript: Transcript,
}

/// Follows one repository's transcripts.
pub struct Feed {
    source: Source,
    repo: Arc<Repo>,
    repo_read: Instant,
    tails: BTreeMap<PathBuf, Tail>,
    sidecars: HashMap<String, Sidecar>,
    /// Other repositories, and when each was last worked in.
    others: Vec<(PathBuf, i64)>,
    /// The repository each of Claude Code's project folders belongs to, once
    /// looked up; `None` for one that is gone.
    known: HashMap<PathBuf, Option<PathBuf>>,
}

/// The most other repositories listed.
const OTHERS: usize = 12;

/// The name Claude Code gives a directory's transcript folder.
pub(crate) fn slug(path: &str) -> String {
    path.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// The folder the session at `path` has to be resumed from: the one its
/// transcript is filed under, since an agent can move while it works.
fn home(path: &Path, folders: &[String]) -> Option<String> {
    let filed = path.parent()?.file_name()?.to_string_lossy();
    folders
        .iter()
        .find(|folder| slug(folder).eq_ignore_ascii_case(&filed))
        .or(folders.first())
        .cloned()
}

/// The folder the transcript at `path` ran in, from the first entry that
/// names one.
fn ran_in(path: &Path) -> Option<String> {
    /// The working directory is on every entry; the first few suffice.
    const HEAD: u64 = 256 * 1024;
    let mut bytes = Vec::new();
    let file = fs::File::open(path).ok()?;
    file.take(HEAD).read_to_end(&mut bytes).ok()?;
    bytes
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<serde_json::Value>(line).ok())
        .find_map(|entry| Some(entry.get("cwd")?.as_str()?.to_owned()))
}

/// The root of the main checkout that `folder` belongs to.
fn main_checkout(folder: &Path) -> Option<PathBuf> {
    for folder in folder.ancestors() {
        let git = folder.join(".git");
        if git.is_dir() {
            return Some(folder.to_path_buf());
        }
        // A worktree has a file there that points into the main one.
        if let Ok(text) = fs::read_to_string(&git) {
            let inside = text.strip_prefix("gitdir:")?.trim().replace('\\', "/");
            return Some(PathBuf::from(inside.split_once("/.git/")?.0));
        }
    }
    None
}

/// Every `.jsonl` file under `folder`, at any depth.
fn transcripts_under(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(folder) = pending.pop() {
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "jsonl") {
                found.push(path);
            }
        }
    }
    found
}

/// A file parsed as `T`, or `None` while it is missing or half-written: it
/// is read again on the next poll.
fn read_json<T: for<'a> Deserialize<'a>>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// Now, in Unix milliseconds.
#[must_use]
pub fn now_ms() -> i64 {
    unix_ms(SystemTime::now())
}

/// `time` in Unix milliseconds.
fn unix_ms(time: SystemTime) -> i64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
        .unwrap_or_default()
}

impl Tail {
    /// Reads the lines appended since last time; whether there were any.
    fn read(&mut self, path: &Path, repo: &Repo) -> std::io::Result<bool> {
        let length = fs::metadata(path)?.len();
        if length < self.offset {
            // Rewritten from the start: what was read is no longer there.
            self.offset = 0;
            self.transcript = Transcript::new(self.key(path));
        }
        if length == self.offset {
            return Ok(false);
        }
        let mut file = fs::File::open(path)?;
        file.seek(SeekFrom::Start(self.offset))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        // The last line may still be being written: leave it for next time.
        let Some(end) = memchr::memrchr(b'\n', &bytes) else {
            return Ok(false);
        };
        let whole = bytes.get(..=end).unwrap_or_default();
        for line in whole.split(|byte| *byte == b'\n') {
            self.transcript.read_line(line, repo);
        }
        self.offset += u64::try_from(whole.len()).unwrap_or_default();
        Ok(true)
    }

    /// The agent key for the transcript at `path`: its file name.
    fn key(&self, path: &Path) -> Arc<str> {
        path.file_stem().map_or_else(
            || Arc::clone(&self.session),
            |stem| stem.to_string_lossy().into(),
        )
    }
}

impl Feed {
    /// Opens the repository `source` names. Nothing is read from the
    /// transcripts until [`Feed::poll`].
    ///
    /// # Errors
    ///
    /// When the folder is not in a git repository.
    pub fn open(source: Source) -> anyhow::Result<Self> {
        let repo = Arc::new(Repo::load(&source.repo)?);
        Ok(Self {
            source,
            repo,
            repo_read: Instant::now(),
            tails: BTreeMap::new(),
            sidecars: HashMap::new(),
            others: Vec::new(),
            known: HashMap::new(),
        })
    }

    /// The repository's root.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.repo.root
    }

    /// Reads what is new and returns the whole picture.
    ///
    /// # Errors
    ///
    /// When Claude Code's projects folder cannot be listed.
    pub fn poll(&mut self) -> anyhow::Result<Snapshot> {
        self.advance()?;
        Ok(self.snapshot(now_ms()))
    }

    /// Reads what is new; whether anything was.
    fn advance(&mut self) -> anyhow::Result<bool> {
        if self.others.is_empty() || self.repo_read.elapsed() >= REPO_REFRESH {
            self.look_elsewhere()?;
        }
        let mut changed = self.refresh_repo();
        self.discover()?;
        for (path, tail) in &mut self.tails {
            match tail.read(path, &self.repo) {
                Ok(grew) => changed |= grew,
                // Claude Code deletes old transcripts; the rest still count.
                Err(error) => log::warn!("{}: {error}", path.display()),
            }
            if tail
                .meta
                .as_ref()
                .is_some_and(|meta| meta.finished != Some(true))
                && let Some(meta) = read_json::<SubagentMeta>(&path.with_extension("meta.json"))
            {
                changed |= meta.finished == Some(true);
                tail.meta = Some(meta);
            }
        }
        changed |= self.read_sidecars();
        Ok(changed)
    }

    /// Lists the repository's files again once in a while; whether they
    /// changed.
    fn refresh_repo(&mut self) -> bool {
        if self.repo_read.elapsed() < REPO_REFRESH {
            return false;
        }
        self.repo_read = Instant::now();
        match Repo::load(&self.source.repo) {
            Ok(repo) => {
                let changed = repo.files != self.repo.files || repo.branch != self.repo.branch;
                self.repo = Arc::new(repo);
                changed
            }
            Err(error) => {
                log::warn!("the repository could not be listed: {error:#}");
                false
            }
        }
    }

    /// Finds transcripts not yet followed.
    fn discover(&mut self) -> anyhow::Result<()> {
        let projects = self.source.claude_dir.join("projects");
        let root = self.repo.root.to_string_lossy().replace('/', "\\");
        // `C:\dev\x` and `C:/dev/x` come out the same; only the length of
        // the name matters, since every separator becomes a dash.
        let own = slug(&root);
        let nested = format!("{own}-");
        for entry in fs::read_dir(&projects)? {
            let folder = entry?.path();
            let name = folder
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            // A worktree or a folder inside the repository shares the start
            // of its name; so can a neighbour (`strobe-old`), which is told
            // apart below by where it ran.
            let exact = name.eq_ignore_ascii_case(&own);
            let maybe = name
                .get(..nested.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(&nested));
            if !(exact || maybe) {
                continue;
            }
            for path in transcripts_under(&folder) {
                if !self.tails.contains_key(&path)
                    && let Some(tail) = self.follow(&folder, &path, exact)
                {
                    self.tails.insert(path, tail);
                }
            }
        }
        Ok(())
    }

    /// Starts following the transcript at `path`, unless it belongs to
    /// another repository.
    fn follow(&self, folder: &Path, path: &Path, exact: bool) -> Option<Tail> {
        if !exact && !self.ran_here(path) {
            return None;
        }
        let inside = path.strip_prefix(folder).ok()?;
        let first = Path::new(inside.components().next()?.as_os_str());
        let session: Arc<str> = first.with_extension("").to_string_lossy().into();
        let subagent = inside.components().count() > 1;
        // Only agents' own transcripts: Claude Code keeps other logs there.
        let stem = path.file_stem()?.to_string_lossy().into_owned();
        if subagent && !stem.starts_with("agent-") {
            return None;
        }
        Some(Tail {
            offset: 0,
            session,
            meta: subagent
                .then(|| read_json(&path.with_extension("meta.json")).unwrap_or_default()),
            transcript: Transcript::new(stem.as_str().into()),
        })
    }

    /// Whether the transcript at `path` ran inside one of this repository's
    /// checkouts, from the first folder it names.
    fn ran_here(&self, path: &Path) -> bool {
        ran_in(path).is_some_and(|cwd| self.repo.relative(&cwd, "").is_some())
    }

    /// Finds the other repositories agents worked in, latest first.
    fn look_elsewhere(&mut self) -> anyhow::Result<()> {
        let mut latest: HashMap<PathBuf, i64> = HashMap::new();
        for entry in fs::read_dir(self.source.claude_dir.join("projects"))? {
            let folder = entry?.path();
            let newest = fs::read_dir(&folder)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "jsonl"))
                .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
                .max();
            let Some((time, transcript)) = newest else {
                continue;
            };
            let root = self
                .known
                .entry(folder)
                .or_insert_with(|| main_checkout(Path::new(&ran_in(&transcript)?)));
            if let Some(root) = root
                && self.repo.relative(&root.to_string_lossy(), "").is_none()
            {
                let last = latest.entry(root.clone()).or_default();
                *last = (*last).max(unix_ms(time));
            }
        }
        self.others = latest.into_iter().collect();
        self.others
            .sort_by_key(|(root, last)| (std::cmp::Reverse(*last), root.clone()));
        self.others.truncate(OTHERS);
        Ok(())
    }

    /// The other repositories, with who is there now.
    fn elsewhere(&self) -> Vec<Elsewhere> {
        self.others
            .iter()
            .map(|(root, last)| {
                let place = crate::repo::normalise(&root.to_string_lossy(), "").to_lowercase();
                let there = || {
                    self.sidecars.values().filter(|sidecar| {
                        let cwd = sidecar.cwd.as_deref().unwrap_or_default();
                        let cwd = crate::repo::normalise(cwd, "").to_lowercase();
                        crate::repo::is_within(&cwd, &place)
                    })
                };
                let waits = |sidecar: &&Sidecar| sidecar.status.as_deref() == Some("waiting");
                Elsewhere {
                    root: root.clone(),
                    last: *last,
                    live: there().count(),
                    waiting: there().filter(waits).count(),
                }
            })
            .collect()
    }

    /// Reads which sessions are running; whether that changed.
    fn read_sidecars(&mut self) -> bool {
        let mut found = HashMap::new();
        // No folder means no session has ever run: nothing is live.
        let entries = fs::read_dir(self.source.claude_dir.join("sessions"));
        for entry in entries.into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            if let Some(sidecar) = read_json::<Sidecar>(&path)
                && let Some(id) = sidecar.session_id.clone()
            {
                found.insert(id, sidecar);
            }
        }
        let status = |all: &HashMap<String, Sidecar>| {
            let mut each: Vec<_> = all
                .iter()
                .map(|(id, sidecar)| (id.clone(), sidecar.status.clone(), sidecar.name.clone()))
                .collect();
            each.sort();
            each
        };
        let changed = status(&found) != status(&self.sidecars);
        self.sidecars = found;
        changed
    }

    /// Where the agent behind `tail` stands at `now`.
    fn state(&self, tail: &Tail, now: i64) -> State {
        let Some(sidecar) = self.sidecars.get(tail.session.as_ref()) else {
            return State::Ended;
        };
        match &tail.meta {
            Some(meta) => {
                let silent = now - tail.transcript.last > SUBAGENT_SILENCE_MS;
                if meta.finished == Some(true) || silent {
                    State::Ended
                } else {
                    State::Working
                }
            }
            None => match sidecar.status.as_deref() {
                Some("busy") => State::Working,
                Some("waiting") => State::Waiting,
                _ => State::Idle,
            },
        }
    }

    /// The whole picture as of `now`.
    fn snapshot(&self, now: i64) -> Snapshot {
        let mut agents: Vec<Agent> = self
            .tails
            .iter()
            // A transcript with nothing dated in it has nothing to show.
            .filter(|(_, tail)| tail.transcript.first > 0)
            .map(|(path, tail)| {
                let key = tail.key(path);
                let said = &tail.transcript;
                let sidecar = self.sidecars.get(tail.session.as_ref());
                let (name, role) = match &tail.meta {
                    Some(meta) => (
                        meta.description.clone(),
                        Some(
                            meta.agent_type
                                .clone()
                                .unwrap_or_else(|| "agent".to_owned()),
                        ),
                    ),
                    None => (
                        sidecar
                            .and_then(|sidecar| sidecar.name.clone())
                            .or_else(|| said.title.clone()),
                        None,
                    ),
                };
                Agent {
                    name: name
                        .or_else(|| said.prompt.clone())
                        .unwrap_or_else(|| key.chars().take(8).collect()),
                    key,
                    session: Arc::clone(&tail.session),
                    role,
                    state: self.state(tail, now),
                    branch: said.branch.clone(),
                    prompt: said.prompt.clone(),
                    doing: said.doing.clone(),
                    first: said.first,
                    last: said.last,
                    calls: said.calls,
                    talk: Talk {
                        lines: Arc::clone(&said.lines),
                        plan: said.plan.clone(),
                        home: home(path, &said.folders),
                        cwd: said.cwd.clone(),
                        pull_request: said.pull_request.clone(),
                        halt: said.halt.clone(),
                    },
                }
            })
            .collect();
        // Sessions latest first; a session's agents after it, in the order
        // they started.
        let latest: HashMap<Arc<str>, i64> =
            agents.iter().fold(HashMap::new(), |mut map, agent| {
                let entry = map.entry(Arc::clone(&agent.session)).or_default();
                *entry = (*entry).max(agent.last);
                map
            });
        agents.sort_by_key(|agent| {
            let last = latest.get(&agent.session).copied().unwrap_or_default();
            (
                std::cmp::Reverse(last),
                Arc::clone(&agent.session),
                !agent.is_session(),
                agent.first,
            )
        });
        let mut touches: Vec<Touch> = self
            .tails
            .values()
            .flat_map(|tail| tail.transcript.touches.iter().cloned())
            .collect();
        touches.sort_by_key(|touch| touch.at);
        Snapshot {
            repo: Arc::clone(&self.repo),
            agents,
            touches,
            elsewhere: self.elsewhere(),
        }
    }
}

/// Follows `feed` on a thread. Each change arrives on the returned channel,
/// and `wake` is called so a sleeping window draws it. The thread ends when
/// the receiver is dropped.
///
/// # Errors
///
/// When the thread cannot be started.
pub fn spawn(
    mut feed: Feed,
    wake: impl Fn() + Send + 'static,
) -> anyhow::Result<mpsc::Receiver<Snapshot>> {
    let (send, receive) = mpsc::channel();
    std::thread::Builder::new()
        .name("feed".to_owned())
        .spawn(move || {
            let mut first = true;
            loop {
                match feed.advance() {
                    Ok(changed) if changed || first => {
                        first = false;
                        if send.send(feed.snapshot(now_ms())).is_err() {
                            return;
                        }
                        wake();
                    }
                    Ok(_) => {}
                    Err(error) => log::warn!("Claude Code's files could not be read: {error:#}"),
                }
                std::thread::sleep(POLL);
            }
        })?;
    Ok(receive)
}

#[cfg(test)]
mod tests {
    use super::{Feed, Source, slug};
    use crate::activity::State;
    use serde_json::json;
    use std::fs;
    use std::io::Write as _;
    use std::path::Path;
    use std::process::Command;

    /// A repository with one crate, in `dir`.
    fn repository(dir: &Path) -> anyhow::Result<()> {
        fs::create_dir_all(dir.join("crates/core/src"))?;
        fs::write(dir.join("crates/core/Cargo.toml"), "[package]\n")?;
        fs::write(dir.join("crates/core/src/lib.rs"), "//! Core.\n")?;
        let done = Command::new("git")
            .arg("init")
            .arg("-q")
            .arg(dir)
            .status()?;
        anyhow::ensure!(done.success(), "git init");
        Ok(())
    }

    #[test]
    fn a_live_session_and_its_subagent_are_followed_as_they_write() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        // git reports the long form of a path Windows may hand out short.
        let base = dunce(temp.path())?;
        let root = base.join("demo");
        repository(&root)?;
        let claude = base.join("claude");
        let folder = claude.join("projects").join(slug(&root.to_string_lossy()));
        let agents = folder.join("s1/subagents");
        fs::create_dir_all(&agents)?;
        fs::create_dir_all(claude.join("sessions"))?;
        fs::write(
            claude.join("sessions/7.json"),
            r#"{"sessionId":"s1","name":"Tidy core","status":"busy"}"#,
        )?;
        let read = |id: &str| {
            json!({
                "type": "assistant", "timestamp": jiff::Timestamp::now().to_string(), "cwd": root,
                "message": {"content": [{"type": "tool_use", "id": id, "name": "Read",
                    "input": {"file_path": root.join("crates/core/src/lib.rs")}}]}
            })
        };
        let main = folder.join("s1.jsonl");
        fs::write(&main, format!("{}\n", read("a")))?;
        fs::write(agents.join("agent-x.jsonl"), format!("{}\n", read("b")))?;
        fs::write(
            agents.join("agent-x.meta.json"),
            r#"{"agentType":"Explore","description":"Look around"}"#,
        )?;

        let mut feed = Feed::open(Source {
            repo: root.clone(),
            claude_dir: claude,
        })?;
        let seen = feed.poll()?;
        assert_eq!(seen.touches.len(), 2, "both agents' reads");
        let names: Vec<_> = seen
            .agents
            .iter()
            .map(|a| (a.name.as_str(), a.state))
            .collect();
        assert_eq!(
            names,
            [
                ("Tidy core", State::Working),
                ("Look around", State::Working)
            ],
            "the session, then its subagent"
        );

        // Half a line is not a line yet.
        let line = read("c").to_string();
        let (head, tail) = line.split_at(40);
        let mut file = fs::OpenOptions::new().append(true).open(&main)?;
        write!(file, "{head}")?;
        assert_eq!(feed.poll()?.touches.len(), 2, "waits for the rest");
        writeln!(file, "{tail}")?;
        assert_eq!(feed.poll()?.touches.len(), 3, "then reads it");
        Ok(())
    }

    #[test]
    fn other_repositories_are_listed_with_who_is_there() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let base = dunce(temp.path())?;
        let (here, there) = (base.join("here"), base.join("there"));
        repository(&here)?;
        repository(&there)?;
        let claude = base.join("claude");
        fs::create_dir_all(claude.join("sessions"))?;
        for (root, cwd) in [(&here, &here), (&there, &there.join("crates"))] {
            let folder = claude.join("projects").join(slug(&root.to_string_lossy()));
            fs::create_dir_all(&folder)?;
            let line = json!({"type": "user", "cwd": cwd});
            fs::write(folder.join("s.jsonl"), format!("{line}\n"))?;
        }
        let sidecar = json!({"sessionId": "s", "status": "waiting", "cwd": there});
        fs::write(claude.join("sessions/1.json"), sidecar.to_string())?;
        let mut feed = Feed::open(Source {
            repo: here,
            claude_dir: claude,
        })?;
        let found: Vec<_> = feed
            .poll()?
            .elsewhere
            .into_iter()
            .map(|other| (other.root, other.live, other.waiting))
            .collect();
        assert_eq!(found, [(there, 1, 1)], "the other one, by its root");
        Ok(())
    }

    /// `path` in full, without the `\\?\` Windows puts in front.
    fn dunce(path: &Path) -> anyhow::Result<std::path::PathBuf> {
        let full = path.canonicalize()?.to_string_lossy().into_owned();
        Ok(full.strip_prefix(r"\\?\").unwrap_or(&full).into())
    }

    #[test]
    fn folder_names_match_claude_codes() {
        assert_eq!(
            slug(r"C:\Users\A\dev\visual_orchestrator"),
            "C--Users-A-dev-visual-orchestrator",
            "every other character is a dash"
        );
    }
}
