// ============================================================================
// Module:       review
// Description:  What an agent changed, to be read, remarked on and committed.
//
// Dependencies: anyhow, std::fs; crate::repo (running git)
// ============================================================================

//! Reviewing work.
//!
//! What agents make has to be read by somebody, and that is the slow part of
//! running several. A review is the difference between a checkout and where
//! it started, whether the agent has committed it or not. [`Remark`]s on its
//! lines go back to the agent as one message.
//!
//! In your own checkout there may be work of others. A session's transcript
//! says which files it edited, but not always all of them: a script it ran
//! may have changed more. So there the rest is shown too, marked as not
//! [`known`](Change::known) to be its work.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::Context as _;

use crate::repo::{git, git_with};

/// Lines of one file that are kept: past this it is a job for an editor.
const LINES: usize = 1_500;

/// The largest new file that is read, in bytes.
const LARGEST: u64 = 512 * 1024;

/// Which side of a change a line is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Side {
    /// Only before it.
    Old,
    /// Only after it.
    New,
    /// Both: it is there to say where the change is.
    Both,
}

/// One line of a change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// Lines were left out before what follows, which is in this function
    /// or section if git could tell.
    Gap(String),
    /// A line of the file.
    Line {
        /// Which side it is on.
        side: Side,
        /// Its number: in the old file for [`Side::Old`], else in the new.
        number: u32,
        /// What it says.
        text: String,
    },
}

/// What happened to one file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Change {
    /// The file, relative to the checkout.
    pub path: String,
    /// Lines added.
    pub added: u32,
    /// Lines removed.
    pub removed: u32,
    /// The change, line by line; empty for one that is not text.
    pub rows: Vec<Row>,
    /// Whether [`Change::rows`] leaves off the end.
    pub cut: bool,
    /// Whether some of it is not in a commit yet.
    pub loose: bool,
    /// Whether it is known to be the agent's work, and not perhaps somebody
    /// else's.
    pub known: bool,
}

/// A checkout under review.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Review {
    /// Its folder.
    pub folder: PathBuf,
    /// The files changed, in path order; those not known to be the agent's
    /// work last.
    pub changes: Vec<Change>,
}

/// Where a remark is: the file, the line's number, and its side.
pub type Spot = (String, u32, Side);

/// Something to say about a line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Remark {
    /// The line as it was when it was remarked on.
    pub line: String,
    /// What there is to say.
    pub text: String,
}

/// The lines of a unified diff, by file.
fn parse(diff: &str) -> Vec<Change> {
    let mut changes: Vec<Change> = Vec::new();
    // Lines still to come in this hunk, on each side. Inside one, a line
    // that looks like a heading is not.
    let (mut old_left, mut new_left) = (0_u32, 0_u32);
    let (mut old, mut new) = (0_u32, 0_u32);
    for line in diff.lines() {
        if old_left == 0
            && new_left == 0
            && let Some(paths) = line.strip_prefix("diff --git ")
        {
            // `a/x b/x`: without renames both halves name the same file.
            let half = paths.len().saturating_sub(1) / 2;
            let path = paths.get(2..half).unwrap_or(paths);
            changes.push(Change {
                path: path.to_owned(),
                ..Change::default()
            });
            continue;
        }
        let Some(change) = changes.last_mut() else {
            continue;
        };
        if old_left == 0 && new_left == 0 {
            if let Some((ranges, section)) = line
                .strip_prefix("@@ -")
                .and_then(|rest| rest.split_once(" @@"))
            {
                let range = |range: &str| {
                    let (from, count) = range.split_once(',').unwrap_or((range, "1"));
                    (from.parse().unwrap_or(0), count.parse().unwrap_or(0))
                };
                let (before, after) = ranges.split_once(" +").unwrap_or((ranges, "0,0"));
                (old, old_left) = range(before);
                (new, new_left) = range(after);
                change.push(Row::Gap(section.trim().to_owned()));
            }
            continue;
        }
        let (mark, text) = line.split_at_checked(1).unwrap_or((" ", ""));
        let (side, number) = match mark {
            "+" => {
                change.added += 1;
                (Side::New, new)
            }
            "-" => {
                change.removed += 1;
                (Side::Old, old)
            }
            // "No newline at end of file", about the line before.
            "\\" => continue,
            _ => (Side::Both, new),
        };
        if side != Side::New {
            old += 1;
            old_left = old_left.saturating_sub(1);
        }
        if side != Side::Old {
            new += 1;
            new_left = new_left.saturating_sub(1);
        }
        change.push(Row::Line {
            side,
            number,
            text: text.trim_end_matches('\r').to_owned(),
        });
    }
    changes
}

impl Change {
    /// Adds a row while there is room.
    fn push(&mut self, row: Row) {
        if self.rows.len() < LINES {
            self.rows.push(row);
        } else {
            self.cut = true;
        }
    }

    /// The change that made the new file at `path` in `folder`.
    fn of_new(folder: &Path, path: &str) -> Self {
        let mut change = Self {
            path: path.to_owned(),
            loose: true,
            ..Self::default()
        };
        let file = folder.join(path);
        let small = file
            .symlink_metadata()
            .is_ok_and(|about| about.is_file() && about.len() <= LARGEST);
        if !small {
            change.cut = true;
            return change;
        }
        // Not text, or gone since it was listed: then there is nothing to show.
        let Ok(text) = std::fs::read_to_string(&file) else {
            return change;
        };
        for (line, number) in text.lines().zip(1..) {
            change.added += 1;
            change.push(Row::Line {
                side: Side::New,
                number,
                text: line.to_owned(),
            });
        }
        change
    }
}

/// The top folder of the checkout that holds `folder`.
fn top(folder: &Path) -> anyhow::Result<PathBuf> {
    let top = git(folder, &["rev-parse", "--show-toplevel"])?;
    Ok(PathBuf::from(top.trim()))
}

/// What was changed in the checkout that holds `folder`. For your own, at
/// `root`, that is what is not committed, of which the files in `edited` are known to
/// be the agent's; for a worktree it is everything since it left your branch.
///
/// # Errors
///
/// When git cannot tell, as in a repository with no commit yet.
pub fn read(root: &Path, folder: &Path, edited: &BTreeSet<String>) -> anyhow::Result<Review> {
    let folder = top(folder)?;
    let own = folder.canonicalize()? == top(root)?.canonicalize()?;
    let base = if own {
        "HEAD".to_owned()
    } else {
        let yours = git(root, &["rev-parse", "HEAD"])?;
        let base = git(&folder, &["merge-base", yours.trim(), "HEAD"])?;
        base.trim().to_owned()
    };
    // Spelled out, since a person's settings can change every one of these.
    let diff = git(
        &folder,
        &[
            "-c",
            "core.quotePath=false",
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-renames",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--unified=3",
            &base,
        ],
    )?;
    let names = |text: String| -> BTreeSet<String> {
        let names = text.split('\0').filter(|name| !name.is_empty());
        names.map(str::to_owned).collect()
    };
    let loose = names(git(
        &folder,
        &["diff", "--name-only", "--no-renames", "-z", "HEAD"],
    )?);
    let new = names(git(
        &folder,
        &["ls-files", "--others", "--exclude-standard", "-z"],
    )?);
    let known = |path: &str| !own || edited.contains(path);
    let mut changes: Vec<Change> = parse(&diff)
        .into_iter()
        .map(|change| Change {
            loose: loose.contains(&change.path),
            known: known(&change.path),
            ..change
        })
        .collect();
    // A name that ends so is another repository inside this one.
    let new = new.iter().filter(|path| !path.ends_with('/'));
    changes.extend(new.map(|path| Change {
        known: known(path),
        ..Change::of_new(&folder, path)
    }));
    changes.sort_by(|a, b| (!a.known, &a.path).cmp(&(!b.known, &b.path)));
    Ok(Review { folder, changes })
}

/// Commits `paths`, and nothing else, in the checkout at `folder`. Other
/// work there stays as it is, staged or not.
///
/// # Errors
///
/// When git or one of its hooks refuses.
pub fn commit(folder: &Path, paths: &[String], message: &str) -> anyhow::Result<String> {
    anyhow::ensure!(!paths.is_empty(), "there is nothing to commit");
    let list = paths.join("\0");
    let from = ["--pathspec-from-file=-", "--pathspec-file-nul"];
    // A file git does not know has to be added before it can be committed.
    // By name, not as a pattern: `[id].tsx` is a file.
    let add = [&["--literal-pathspecs", "add"][..], &from].concat();
    git_with(folder, &add, &list).context("the files could not be added")?;
    let commit = [
        &["--literal-pathspecs", "commit", "-q", "-m", message][..],
        &from,
    ]
    .concat();
    git_with(folder, &commit, &list).context("not committed")?;
    let id = git(folder, &["rev-parse", "--short", "HEAD"])?;
    Ok(id.trim().to_owned())
}

/// Every remark as one message to the agent, with `overall` before them.
#[must_use]
pub fn message(remarks: &BTreeMap<Spot, Remark>, overall: &str) -> String {
    let mut out = String::from("I have reviewed your changes. ");
    let overall = overall.trim();
    if !overall.is_empty() {
        out.push_str(overall);
        out.push(' ');
    }
    out.push_str("Please address each of these comments:\n");
    for ((path, number, side), remark) in remarks {
        let gone = match side {
            Side::Old => " (a line you removed)",
            Side::New | Side::Both => "",
        };
        let (line, text) = (remark.line.trim(), remark.text.trim());
        out.push_str(&format!("\n{path}:{number}{gone}\n> {line}\n{text}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Remark, Row, Side, commit, message, parse, read};
    use crate::repo::git;
    use crate::worktree::{self, tests::repository};
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs;

    #[test]
    fn a_diff_is_read_with_its_line_numbers() {
        let diff = "diff --git a/src/a b.rs b/src/a b.rs\nindex 1..2 100644\n\
                    --- a/src/a b.rs\n+++ b/src/a b.rs\n\
                    @@ -4,3 +4,3 @@ fn main() {\n same\n--- old\n+++ new\n same\n\
                    \\ No newline at end of file\n\
                    diff --git a/x.png b/x.png\nBinary files a/x.png and b/x.png differ\n";
        let changes = parse(diff);
        let paths: Vec<_> = changes.iter().map(|c| (c.path.as_str(), c.added)).collect();
        assert_eq!(paths, [("src/a b.rs", 1), ("x.png", 0)], "both files");
        let line = |side, number, text: &str| Row::Line {
            side,
            number,
            text: text.to_owned(),
        };
        assert_eq!(
            changes.first().map(|change| change.rows.as_slice()),
            Some(
                &[
                    Row::Gap("fn main() {".to_owned()),
                    line(Side::Both, 4, "same"),
                    line(Side::Old, 5, "-- old"),
                    line(Side::New, 5, "++ new"),
                    line(Side::Both, 6, "same"),
                ][..]
            ),
            "a removed line that starts with dashes is not a heading"
        );
    }

    #[test]
    fn only_what_is_reviewed_is_committed() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = repository(temp.path())?;
        fs::write(root.join("a.txt"), "one\ntwo\n")?;
        fs::write(root.join("[id].txt"), "new\n")?;
        fs::write(root.join("i.txt"), "somebody else's\n")?;
        git(&root, &["add", "i.txt"])?;
        let only = BTreeSet::from(["a.txt".to_owned(), "[id].txt".to_owned()]);
        let review = read(&root, &root, &only)?;
        let known = review.changes.iter().filter(|change| change.known);
        let paths: Vec<String> = known.map(|change| change.path.clone()).collect();
        assert_eq!(paths, ["[id].txt", "a.txt"], "its own files");
        assert_eq!(
            review.changes.last().map(|c| (c.path.as_str(), c.known)),
            Some(("i.txt", false)),
            "the other one is shown for what it is"
        );
        commit(&root, &paths, "Add two")?;
        assert_eq!(
            git(&root, &["status", "--porcelain"])?.trim(),
            "A  i.txt",
            "the other's is still staged, and not committed"
        );
        let left = read(&root, &root, &only)?;
        assert_eq!(left.changes.len(), 1, "and all that is left");
        Ok(())
    }

    #[test]
    fn a_worktree_is_reviewed_from_where_it_began() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = repository(temp.path())?;
        let tree = worktree::open(&root, "task")?;
        fs::write(tree.join("a.txt"), "two\n")?;
        git(&tree, &["commit", "-q", "-am", "its own commit"])?;
        fs::write(tree.join("b.txt"), "new\n")?;
        // Yours has moved on, which is not the agent's doing.
        fs::write(root.join("c.txt"), "yours\n")?;
        git(&root, &["add", "c.txt"])?;
        git(&root, &["commit", "-q", "-m", "yours"])?;
        let review = read(&root, &tree, &BTreeSet::new())?;
        let found: Vec<_> = review
            .changes
            .iter()
            .map(|c| (c.path.as_str(), c.added, c.removed, c.loose))
            .collect();
        assert_eq!(
            found,
            [("a.txt", 1, 1, false), ("b.txt", 1, 0, true)],
            "committed or not"
        );
        Ok(())
    }

    #[test]
    fn remarks_say_where_they_are() {
        let remark = Remark {
            line: "    let x = 1;".to_owned(),
            text: "Name it".to_owned(),
        };
        let remarks = BTreeMap::from([(("a.rs".to_owned(), 7, Side::New), remark)]);
        let said = message(&remarks, "Nearly there.");
        assert!(
            said.contains("Nearly there.") && said.contains("a.rs:7\n> let x = 1;\nName it"),
            "place, line and words: {said}"
        );
    }
}
