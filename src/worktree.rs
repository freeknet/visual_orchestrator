// ============================================================================
// Module:       worktree
// Description:  Gives an agent a checkout of its own, and brings its work
//               back or throws it away.
//
// Dependencies: anyhow, std::fs; crate::repo (running git)
// ============================================================================

//! Worktrees for agents.
//!
//! Two agents in one checkout trip over each other's half-finished edits. A
//! git worktree is a second checkout of the same repository, so each can
//! have its own, on its own branch, and nothing reaches yours until you
//! merge it.
//!
//! They go where Claude Code puts the ones it makes, `.claude/worktrees`,
//! on branches under [`PREFIX`]. Only those branches are ever listed, merged
//! or removed here: a worktree somebody else made is not the app's to touch.

use std::collections::HashSet;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};

use crate::repo::git;

/// The list of ignored files a new checkout should have anyway, in the
/// syntax of `.gitignore`. The name and its meaning are Claude Code's.
const INCLUDE: &str = ".worktreeinclude";

/// What the app's branches start with.
const PREFIX: &str = "agent/";

/// Where the worktrees go, under the repository's root.
const FOLDER: &str = ".claude/worktrees";

/// An agent's checkout, and how far it is from yours.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tree {
    /// Its name: the folder's, and the branch's after the prefix.
    pub name: String,
    /// Its folder.
    pub path: PathBuf,
    /// Files changed since it left your branch, saved in a commit or not.
    pub files: usize,
}

impl Tree {
    /// Its branch.
    #[must_use]
    pub fn branch(&self) -> String {
        format!("{PREFIX}{}", self.name)
    }

    /// Whether `folder` is in it.
    #[must_use]
    pub fn holds(&self, folder: &str) -> bool {
        let clean = |path: &str| {
            let path = path.replace('\\', "/");
            if cfg!(windows) {
                path.to_lowercase()
            } else {
                path
            }
        };
        crate::repo::is_within(&clean(folder), &clean(&self.path.to_string_lossy()))
    }
}

/// A name for the worktree of a task called `task`: short, safe in a branch
/// name, and not used before thanks to `unique`.
#[must_use]
pub fn name(task: &str, unique: &str) -> String {
    /// Longest part taken from the task's name.
    const LENGTH: usize = 32;
    let mut name = String::new();
    for c in task.chars() {
        if name.len() >= LENGTH {
            break;
        }
        if c.is_ascii_alphanumeric() {
            name.push(c.to_ascii_lowercase());
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    let unique: String = unique.chars().take(6).collect();
    let name = name.trim_matches('-');
    if name.is_empty() {
        unique
    } else {
        format!("{name}-{unique}")
    }
}

/// Keeps the worktrees' folder out of the repository's own file list. The
/// note goes in `.git/info/exclude`, which is never committed.
fn hide(root: &Path) -> anyhow::Result<()> {
    if git(root, &["check-ignore", "-q", &format!("{FOLDER}/x")]).is_ok() {
        return Ok(());
    }
    let path = git(root, &["rev-parse", "--git-path", "info/exclude"])?;
    let path = root.join(path.trim());
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(file, "\n# Agents' checkouts\n/{FOLDER}/")?;
    Ok(())
}

/// Where the checkout called `name` of the repository at `root` goes.
#[must_use]
pub fn path(root: &Path, name: &str) -> PathBuf {
    root.join(FOLDER).join(name)
}

/// The checkout called `name`, made from what is checked out at `root`
/// unless it is there already.
///
/// # Errors
///
/// When git refuses, as it does in a repository with no commit yet.
pub fn open(root: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let path = self::path(root, name);
    if path.is_dir() {
        return Ok(path);
    }
    hide(root)?;
    let branch = format!("{PREFIX}{name}");
    let folder = path.to_string_lossy();
    git(root, &["worktree", "add", "-b", &branch, &folder, "HEAD"])
        .context("its worktree could not be made")?;
    if let Err(error) = furnish(root, &path) {
        // Still a good checkout, and the agent can say what it misses.
        log::warn!("{INCLUDE}: {error:#}");
    }
    Ok(path)
}

/// Copies to the checkout at `path` the files git ignores but [`INCLUDE`]
/// names: settings and keys that a checkout is no use without.
fn furnish(root: &Path, path: &Path) -> anyhow::Result<()> {
    if !root.join(INCLUDE).is_file() {
        return Ok(());
    }
    let from = format!("--exclude-from={INCLUDE}");
    let named = git(root, &["ls-files", "-z", "--others", "--ignored", &from])?;
    // Not ignored, only not added yet: that is somebody's work in progress.
    let new = git(root, &["ls-files", "-z", "--others", "--exclude-standard"])?;
    let new: HashSet<&str> = new.split('\0').collect();
    for file in named.split('\0') {
        // A folder is another repository, such as an agent's checkout.
        if file.is_empty() || file.ends_with('/') || new.contains(file) {
            continue;
        }
        let to = path.join(file);
        if to.exists() {
            continue;
        }
        if let Some(folder) = to.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::copy(root.join(file), &to).with_context(|| format!("{file} was not copied"))?;
    }
    Ok(())
}

/// Every checkout made here for the repository at `root`.
///
/// # Errors
///
/// When git cannot list them.
pub fn list(root: &Path) -> anyhow::Result<Vec<Tree>> {
    let listing = git(root, &["worktree", "list", "--porcelain"])?;
    let mut trees = Vec::new();
    let mut path = None;
    for line in listing.lines() {
        if let Some(folder) = line.strip_prefix("worktree ") {
            path = Some(PathBuf::from(folder));
        } else if let Some(name) = line
            .strip_prefix("branch refs/heads/")
            .and_then(|branch| branch.strip_prefix(PREFIX))
            && let Some(path) = path.take()
        {
            // One that is half gone must not hide the others.
            match measure(root, name, path) {
                Ok(tree) => trees.push(tree),
                Err(error) => log::warn!("worktree {name}: {error:#}"),
            }
        }
    }
    Ok(trees)
}

/// How far the checkout at `path` is from what `root` has.
fn measure(root: &Path, name: &str, path: PathBuf) -> anyhow::Result<Tree> {
    let branch = format!("{PREFIX}{name}");
    let base = git(root, &["merge-base", "HEAD", &branch])?;
    let mut tree = Tree {
        name: name.to_owned(),
        path,
        files: 0,
    };
    let changed = git(&tree.path, &["diff", "--name-only", base.trim()])?;
    let new = git(&tree.path, &["ls-files", "--others", "--exclude-standard"])?;
    tree.files = changed.lines().count() + new.lines().count();
    Ok(tree)
}

/// Whether a merge is under way in the checkout at `root`.
fn is_merging(root: &Path) -> bool {
    git(root, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).is_ok()
}

/// Commits what is left uncommitted in the checkout called `name`, merges
/// its branch into what is checked out at `root`, and removes it. Returns
/// what happened, in words.
///
/// # Errors
///
/// When the two changed the same lines, or git refuses for another reason.
/// Your checkout is then as it was, and the agent's work is still there.
pub fn land(root: &Path, name: &str, task: &str) -> anyhow::Result<String> {
    if is_merging(root) {
        bail!("a merge is already under way in your checkout; finish that one first");
    }
    let path = self::path(root, name);
    let branch = format!("{PREFIX}{name}");
    if !git(&path, &["status", "--porcelain"])?.trim().is_empty() {
        git(&path, &["add", "-A"])?;
        git(&path, &["commit", "-q", "-m", task]).context("its changes could not be committed")?;
    }
    let message = format!("Merge {branch}: {task}");
    if let Err(error) = git(root, &["merge", "--no-ff", "-m", &message, &branch]) {
        let unmerged = git(root, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default();
        if is_merging(root) {
            git(root, &["merge", "--abort"]).context("the merge could not be undone")?;
        }
        let files: Vec<&str> = unmerged.lines().collect();
        if files.is_empty() {
            return Err(error.context("not merged"));
        }
        bail!("not merged: you both changed {}", files.join(", "));
    }
    // Merged: what follows only tidies up, and says so if it cannot.
    let tidied = git(root, &["worktree", "remove", &path.to_string_lossy()])
        .and_then(|_| git(root, &["branch", "-d", &branch]));
    Ok(match tidied {
        Ok(_) => format!("Merged {task}"),
        Err(error) => format!("Merged {task}, but its worktree is still there: {error:#}"),
    })
}

/// Removes the checkout called `name` and its branch, with everything in
/// them.
///
/// # Errors
///
/// When git cannot, for instance because a program has a file open there.
pub fn discard(root: &Path, name: &str) -> anyhow::Result<()> {
    let path = self::path(root, name);
    git(
        root,
        &["worktree", "remove", "--force", &path.to_string_lossy()],
    )?;
    git(root, &["branch", "-D", &format!("{PREFIX}{name}")])?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{discard, land, list, name, open};
    use crate::repo::git;
    use std::fs;
    use std::path::{Path, PathBuf};

    /// A repository with one commit, holding `a.txt`.
    pub(crate) fn repository(dir: &Path) -> anyhow::Result<PathBuf> {
        let root = dir.join("demo");
        fs::create_dir_all(&root)?;
        git(&root, &["init", "-q"])?;
        for (key, value) in [
            ("user.name", "Test"),
            ("user.email", "test@example.com"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
        ] {
            git(&root, &["config", key, value])?;
        }
        fs::write(root.join("a.txt"), "one\n")?;
        git(&root, &["add", "a.txt"])?;
        git(&root, &["commit", "-q", "-m", "first"])?;
        Ok(root)
    }

    #[test]
    fn work_done_apart_comes_back_with_a_merge() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = repository(temp.path())?;
        let tree = open(&root, "task-1")?;
        fs::write(tree.join("a.txt"), "one\ntwo\n")?;
        fs::write(tree.join("b.txt"), "new\n")?;
        assert_eq!(
            fs::read_to_string(root.join("a.txt"))?,
            "one\n",
            "kept apart"
        );
        assert!(
            git(&root, &["status", "--porcelain"])?.is_empty(),
            "and out of the way"
        );
        let trees = list(&root)?;
        let found = trees.first().map(|t| (t.name.as_str(), t.files));
        assert_eq!(found, Some(("task-1", 2)), "both files, counted");
        assert!(
            trees
                .first()
                .is_some_and(|t| t.holds(&tree.join("src").to_string_lossy())),
            "a folder in it is in it"
        );
        land(&root, "task-1", "Add two")?;
        assert_eq!(
            fs::read_to_string(root.join("a.txt"))?,
            "one\ntwo\n",
            "merged"
        );
        assert!(root.join("b.txt").exists() && !tree.exists(), "and tidied");
        assert!(list(&root)?.is_empty(), "nothing left");
        Ok(())
    }

    #[test]
    fn a_new_checkout_gets_the_ignored_files_it_needs() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = repository(temp.path())?;
        fs::write(root.join(".gitignore"), "*.cfg\nbuilt/\n")?;
        fs::write(root.join(".worktreeinclude"), "local.cfg\nnotes.md\n")?;
        fs::create_dir_all(root.join("app"))?;
        fs::create_dir_all(root.join("built"))?;
        for file in ["app/local.cfg", "other.cfg", "notes.md", "built/x"] {
            fs::write(root.join(file), "mine\n")?;
        }
        let tree = open(&root, "task-3")?;
        assert!(tree.join("app/local.cfg").exists(), "named and ignored");
        assert!(!tree.join("other.cfg").exists(), "ignored, not named");
        assert!(!tree.join("notes.md").exists(), "named, but not ignored");
        assert!(!tree.join("built").exists(), "nor anything else");
        let again = open(&root, "task-4")?;
        assert!(!again.join(".claude").exists(), "nor another checkout");
        Ok(())
    }

    #[test]
    fn a_conflict_leaves_both_sides_as_they_were() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = repository(temp.path())?;
        let tree = open(&root, "task-2")?;
        fs::write(tree.join("a.txt"), "theirs\n")?;
        fs::write(root.join("a.txt"), "ours\n")?;
        git(&root, &["commit", "-q", "-am", "ours"])?;
        let error = land(&root, "task-2", "Change it")
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            error.as_deref(),
            Some("not merged: you both changed a.txt"),
            "it says which file"
        );
        assert_eq!(fs::read_to_string(root.join("a.txt"))?, "ours\n", "yours");
        assert_eq!(fs::read_to_string(tree.join("a.txt"))?, "theirs\n", "its");
        assert!(git(&root, &["status", "--porcelain"])?.is_empty(), "undone");
        discard(&root, "task-2")?;
        assert!(!tree.exists() && list(&root)?.is_empty(), "thrown away");
        Ok(())
    }

    #[test]
    fn a_merge_of_your_own_is_never_undone() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = repository(temp.path())?;
        let tree = open(&root, "task-3")?;
        fs::write(tree.join("b.txt"), "x\n")?;
        git(&root, &["switch", "-q", "-c", "other"])?;
        fs::write(root.join("a.txt"), "other\n")?;
        git(&root, &["commit", "-q", "-am", "other"])?;
        git(&root, &["switch", "-q", "-"])?;
        fs::write(root.join("a.txt"), "mine\n")?;
        git(&root, &["commit", "-q", "-am", "mine"])?;
        assert!(
            git(&root, &["merge", "other"]).is_err(),
            "a conflict of yours"
        );
        assert!(land(&root, "task-3", "x").is_err(), "refused");
        assert!(super::is_merging(&root), "and yours is still under way");
        Ok(())
    }

    #[test]
    fn names_are_safe_in_a_branch() {
        assert_eq!(
            name("Fix: the *login*!", "3fa2b1c9"),
            "fix-the-login-3fa2b1",
            "words"
        );
        assert_eq!(name("数据", "3fa2b1c9"), "3fa2b1", "nothing usable");
    }
}
