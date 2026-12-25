// ============================================================================
// Module:       repo
// Description:  The repository being watched: its files, the areas they fall
//               into, and turning any path an agent used into one of them.
//
// Dependencies: anyhow, std::process (the git command line)
// ============================================================================

//! The repository, as the map sees it.
//!
//! ## Areas
//!
//! The map's top level is the unit people talk about: a crate, or failing
//! that a top-level folder. A folder below the root holding a `Cargo.toml`
//! or a `package.json` is an area; every other file belongs to its
//! top-level folder, and loose files at the root share [`ROOT_AREA`].
//!
//! ## Worktrees
//!
//! Agents often work in a git worktree, a second checkout of the same
//! files elsewhere on disk. Each one's folder is a root here, so an edit in
//! a worktree lights the same tile as an edit in the main checkout.

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context as _, bail};

use crate::activity::Target;

/// The area of files that sit loose in the repository's root.
pub const ROOT_AREA: &str = "(root)";

/// Where Claude Code puts the worktrees it makes. Recognised by path as well
/// as asked of git, because a finished worktree is gone from git's list
/// while the transcripts still name it.
const CLAUDE_WORKTREES: &str = ".claude/worktrees/";

/// One file.
#[derive(Clone, Debug, PartialEq)]
pub struct File {
    /// Repository-relative path, `/` separated.
    pub path: String,
    /// Index into [`Repo::areas`].
    pub area: usize,
    /// Bytes on disk.
    pub size: u64,
}

/// The repository being watched.
#[derive(Clone, Debug, Default)]
pub struct Repo {
    /// The main checkout's root.
    pub root: PathBuf,
    /// The root folder's name.
    pub name: String,
    /// The branch checked out there.
    pub branch: String,
    /// Every file git would not ignore, in path order.
    pub files: Vec<File>,
    /// Area names: a folder's path, or [`ROOT_AREA`].
    pub areas: Vec<String>,
    /// Every checkout's root, normalised, longest first.
    roots: Vec<String>,
    /// File index by path.
    by_path: HashMap<String, usize>,
    /// Every folder that holds a file, at any depth.
    folders: HashSet<String>,
}

/// A command that opens no console of its own: on Windows a windowed parent
/// would otherwise flash one per call.
pub(crate) fn windowless(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[cfg_attr(not(windows), expect(unused_mut, reason = "only Windows sets a flag"))]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        /// The flag's value in the Windows API.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// The program called `name` on the search path. On Windows that is looked
/// for as a script too: npm and VS Code install one, which is not found by
/// its bare name.
pub(crate) fn find_program(name: &str) -> Option<PathBuf> {
    let endings: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd"]
    } else {
        &[""]
    };
    let search = std::env::var_os("PATH")?;
    let folders: Vec<PathBuf> = std::env::split_paths(&search).collect();
    endings
        .iter()
        .flat_map(|ending| {
            folders
                .iter()
                .map(move |f| f.join(format!("{name}{ending}")))
        })
        // Not `is_file`: Windows Terminal is an alias, which cannot be read.
        .find(|path| path.symlink_metadata().is_ok_and(|about| !about.is_dir()))
}

/// Runs git in `dir` and returns what it printed.
pub(crate) fn git(dir: &Path, args: &[&str]) -> anyhow::Result<String> {
    git_with(dir, args, "")
}

/// The same, with `input` for it to read.
pub(crate) fn git_with(dir: &Path, args: &[&str], input: &str) -> anyhow::Result<String> {
    let mut command = windowless("git");
    command.arg("-C").arg(dir).args(args);
    // There is no terminal to type a password in: better to fail than wait.
    command.env("GIT_TERMINAL_PROMPT", "0");
    command.stdin(if input.is_empty() {
        Stdio::null()
    } else {
        Stdio::piped()
    });
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().context("git could not be started")?;
    if let Some(mut pipe) = child.stdin.take() {
        // Dropped at the end of this block, which tells git there is no more.
        pipe.write_all(input.as_bytes())?;
    }
    let output = child.wait_with_output()?;
    if !output.status.success() {
        bail!(
            "git {}: {}",
            args.first().copied().unwrap_or_default(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

impl Repo {
    /// Reads the repository that holds `path`.
    ///
    /// # Errors
    ///
    /// When `path` is not inside a git repository, or git is not installed.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let top = git(path, &["rev-parse", "--show-toplevel"])
            .with_context(|| format!("{} is not in a git repository", path.display()))?;
        let root = PathBuf::from(top.trim());
        // Untracked files too: a file an agent just created is the one most
        // worth seeing.
        let listing = git(
            &root,
            &[
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ],
        )?;
        let mut paths: Vec<(String, u64)> = listing
            .split('\0')
            .filter(|path| !path.is_empty())
            // A tracked file deleted from disk has no size and no tile.
            .filter_map(|path| {
                let size = root.join(path).metadata().ok()?.len();
                Some((path.to_owned(), size))
            })
            .collect();
        paths.sort();
        paths.dedup();
        let mut repo = Self::from_files(&root, paths);
        // Unborn branches and detached heads answer with nothing useful.
        repo.branch = git(&root, &["branch", "--show-current"])
            .unwrap_or_default()
            .trim()
            .to_owned();
        for line in git(&root, &["worktree", "list", "--porcelain"])?.lines() {
            if let Some(path) = line.strip_prefix("worktree ") {
                repo.add_root(path);
            }
        }
        Ok(repo)
    }

    /// A repository at `root` holding `files` (path and size, in path order).
    #[must_use]
    pub fn from_files(root: &Path, files: Vec<(String, u64)>) -> Self {
        let mut packages: Vec<&str> = files
            .iter()
            .filter_map(|(path, _)| {
                let (folder, name) = path.rsplit_once('/')?;
                matches!(name, "Cargo.toml" | "package.json").then_some(folder)
            })
            .collect();
        // The outermost package wins: a fixture crate inside a crate's tests
        // is part of that crate.
        packages.sort_by_key(|folder| folder.len());
        let mut outer: Vec<String> = Vec::new();
        for folder in packages {
            if !outer.iter().any(|kept| is_within(folder, kept)) {
                outer.push(folder.to_owned());
            }
        }
        let mut repo = Self {
            root: root.to_path_buf(),
            name: root
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            ..Self::default()
        };
        let mut area_index: HashMap<String, usize> = HashMap::new();
        for (path, size) in files {
            let name = outer
                .iter()
                .find(|folder| is_within(&path, folder))
                .cloned()
                .or_else(|| path.split_once('/').map(|(top, _)| top.to_owned()))
                .unwrap_or_else(|| ROOT_AREA.to_owned());
            let area = *area_index.entry(name.clone()).or_insert_with(|| {
                repo.areas.push(name);
                repo.areas.len() - 1
            });
            let mut folder = path.as_str();
            while let Some((parent, _)) = folder.rsplit_once('/') {
                if !repo.folders.insert(parent.to_owned()) {
                    break;
                }
                folder = parent;
            }
            repo.by_path.insert(path.clone(), repo.files.len());
            repo.files.push(File { path, area, size });
        }
        repo.add_root(&root.to_string_lossy());
        repo
    }

    /// Adds another checkout of the same files.
    fn add_root(&mut self, path: &str) {
        let root = normalise(path, "");
        if !self.roots.contains(&root) {
            self.roots.push(root);
            // A worktree may sit inside the main checkout: try it first.
            self.roots.sort_by_key(|root| std::cmp::Reverse(root.len()));
        }
    }

    /// The index of the file at `path`.
    #[must_use]
    pub fn file(&self, path: &str) -> Option<usize> {
        self.by_path.get(path).copied()
    }

    /// The area whose folder is called `package`: a crate named to cargo.
    #[must_use]
    pub fn package(&self, package: &str) -> Option<&str> {
        self.areas
            .iter()
            .find(|area| area.rsplit('/').next() == Some(package))
            .map(String::as_str)
    }

    /// The area a repository-relative path falls in, whether or not the path
    /// still exists.
    #[must_use]
    pub fn area_of(&self, path: &str) -> Option<usize> {
        if let Some(index) = self.file(path) {
            return self.files.get(index).map(|file| file.area);
        }
        self.areas
            .iter()
            .enumerate()
            .filter(|(_, area)| is_within(path, area))
            .max_by_key(|(_, area)| area.len())
            .map(|(index, _)| index)
    }

    /// `path` relative to whichever checkout holds it, or `None` for a path
    /// outside them all. `cwd` is where a relative path starts.
    #[must_use]
    pub fn relative(&self, path: &str, cwd: &str) -> Option<String> {
        let full = normalise(path, cwd);
        let inside = self.roots.iter().find_map(|root| {
            let head = full.get(..root.len())?;
            let same = if cfg!(windows) {
                head.eq_ignore_ascii_case(root)
            } else {
                head == root
            };
            let rest = full.get(root.len()..)?;
            (same && (rest.is_empty() || rest.starts_with('/')))
                .then(|| rest.trim_start_matches('/'))
        })?;
        let inside = match inside.strip_prefix(CLAUDE_WORKTREES) {
            Some(rest) => rest.split_once('/').map_or("", |(_, path)| path),
            None => inside,
        };
        Some(inside.to_owned())
    }

    /// What `path` names in the tree, if it names something in it.
    #[must_use]
    pub fn resolve(&self, path: &str, cwd: &str) -> Option<(String, Target)> {
        let relative = self.relative(path, cwd)?;
        if self.by_path.contains_key(&relative) {
            Some((relative, Target::File))
        } else if self.folders.contains(&relative) {
            Some((relative, Target::Folder))
        } else {
            None
        }
    }
}

/// Whether `path` is `folder` or inside it.
#[must_use]
pub fn is_within(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// `path` as an absolute, `/` separated path with no `.` or `..` in it.
///
/// Agents on Windows mix three spellings of one place: `C:\dev\x` from the
/// file tools, `/c/dev/x` and `~/dev/x` from Git Bash.
#[must_use]
pub fn normalise(path: &str, cwd: &str) -> String {
    let mut path = path.replace('\\', "/");
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        path = format!("{}/{rest}", home.to_string_lossy().replace('\\', "/"));
    }
    if cfg!(windows) {
        let mut chars = path.chars();
        if let (Some('/'), Some(drive), Some('/') | None) =
            (chars.next(), chars.next(), chars.next())
            && drive.is_ascii_alphabetic()
        {
            path = format!("{drive}:{}", path.get(2..).unwrap_or_default());
        }
    }
    let drive = path
        .split_once(':')
        .is_some_and(|(drive, _)| drive.len() == 1);
    if !drive && !path.starts_with('/') && !cwd.is_empty() {
        path = format!("{}/{path}", normalise(cwd, ""));
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let joined = parts.join("/");
    if path.starts_with('/') {
        format!("/{joined}")
    } else {
        joined
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{ROOT_AREA, Repo};
    use crate::activity::Target;
    use std::path::Path;

    /// The root the test repository sits at.
    pub(crate) const ROOT: &str = if cfg!(windows) {
        "C:/dev/demo"
    } else {
        "/dev/demo"
    };

    /// A small workspace, for this module's tests and its callers'.
    pub(crate) fn demo() -> Repo {
        let files = [
            "Cargo.toml",
            "README.md",
            "crates/core/Cargo.toml",
            "crates/core/src/lib.rs",
            "crates/core/tests/fixture/Cargo.toml",
            "crates/ui/Cargo.toml",
            "crates/ui/src/app.rs",
            "docs/PLAN.md",
        ];
        Repo::from_files(
            Path::new(ROOT),
            files.iter().map(|path| ((*path).to_owned(), 100)).collect(),
        )
    }

    #[test]
    fn crates_are_areas_and_a_nested_fixture_is_not() {
        let repo = demo();
        assert_eq!(
            repo.areas,
            [ROOT_AREA, "crates/core", "crates/ui", "docs"],
            "one area per outermost package, folder, and the root"
        );
        assert_eq!(repo.package("ui"), Some("crates/ui"), "found by crate name");
    }

    #[test]
    fn every_spelling_of_a_path_is_the_same_file() {
        let repo = demo();
        let expected = Some(("crates/ui/src/app.rs".to_owned(), Target::File));
        let mut spellings = vec![
            format!("{ROOT}/crates/ui/src/app.rs"),
            "crates/ui/src/app.rs".to_owned(),
            "./crates/core/../ui/src/app.rs".to_owned(),
            format!("{ROOT}/.claude/worktrees/fix-1/crates/ui/src/app.rs"),
        ];
        if cfg!(windows) {
            spellings.push(r"c:\dev\demo\crates\ui\src\app.rs".to_owned());
            spellings.push("/c/dev/demo/crates/ui/src/app.rs".to_owned());
        }
        for spelling in spellings {
            assert_eq!(repo.resolve(&spelling, ROOT), expected, "{spelling}");
        }
    }

    #[test]
    fn a_neighbouring_folder_is_outside() {
        let repo = demo();
        assert_eq!(
            repo.relative(&format!("{ROOT}-old/README.md"), ROOT),
            None,
            "a shared prefix is not containment"
        );
    }

    #[test]
    fn a_deleted_file_still_has_an_area() {
        let repo = demo();
        let area = repo.area_of("crates/core/src/gone.rs");
        assert_eq!(
            area.and_then(|index| repo.areas.get(index))
                .map(String::as_str),
            Some("crates/core"),
            "placed by its folder"
        );
    }
}
