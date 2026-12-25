// ============================================================================
// Module:       forge
// Description:  The repository's place on GitHub: pull requests, their checks, and issues.
//
// Dependencies: anyhow, serde, serde_json; crate::repo (running git)
// ============================================================================

//! GitHub, through its own command line tool.
//!
//! `gh` holds the login, knows which host and repository a checkout belongs
//! to, and works for GitHub Enterprise too. So this keeps no token and
//! speaks no protocol. Without `gh` the rest of the app works as before.
//!
//! Asking is free of consequences. [`push`] and [`propose`] put work where
//! others see it, and are only called for a button that says so.

use std::path::Path;

use anyhow::{Context as _, bail};
use serde::Deserialize;

use crate::repo::{git, windowless};

/// Issues offered at once.
const ISSUES: &str = "40";

/// How a checkout stands against its remote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Standing {
    /// The branch checked out; empty when none is.
    pub branch: String,
    /// Commits not pushed; `None` for a branch the remote has never had.
    pub ahead: Option<u32>,
    /// Commits the remote has that it has not.
    pub behind: u32,
    /// The remote it would be pushed to.
    pub remote: Option<String>,
}

/// What a pull request is at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Not ready for others.
    Draft,
    /// Waiting to be merged.
    Open,
    /// Merged.
    Merged,
    /// Closed without being merged.
    Closed,
}

/// A pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequest {
    /// Its number.
    pub number: u64,
    /// Its page.
    pub url: String,
    /// What it is at.
    pub stage: Stage,
    /// Checks that failed: name and page.
    pub failed: Vec<(String, String)>,
    /// Checks still running.
    pub running: usize,
    /// Checks that passed, or did not have to.
    pub passed: usize,
    /// Whether a reviewer wants changes.
    pub disputed: bool,
    /// Whether it conflicts with the branch it is for.
    pub conflicts: bool,
}

/// An open issue.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Issue {
    /// Its number.
    pub number: u64,
    /// Its title.
    pub title: String,
    /// Its text.
    #[serde(default)]
    pub body: String,
    /// Its page.
    pub url: String,
}

/// A pull request to be opened.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Proposal {
    /// The branch it is for.
    pub base: String,
    /// Its title.
    pub title: String,
    /// Its text.
    pub body: String,
    /// Whether it is a draft.
    pub draft: bool,
}

/// One check, as `gh` reports it: a check run has a status and then a
/// conclusion, an older commit status only a state.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[derive(Default)]
struct Check {
    /// A check run's name.
    name: String,
    /// A commit status's name.
    context: String,
    /// Whether a check run has completed.
    status: String,
    /// How a check run ended.
    conclusion: String,
    /// How a commit status stands.
    state: String,
    /// A check run's page.
    details_url: String,
    /// A commit status's page.
    target_url: String,
}

/// A pull request, as `gh` reports it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    /// Its number.
    number: u64,
    /// Its page.
    url: String,
    /// `OPEN`, `MERGED` or `CLOSED`.
    state: String,
    /// Whether it is a draft.
    #[serde(default)]
    is_draft: bool,
    /// `CHANGES_REQUESTED`, among others.
    #[serde(default)]
    review_decision: Option<String>,
    /// `CONFLICTING`, among others.
    #[serde(default)]
    mergeable: Option<String>,
    /// Its checks.
    #[serde(default)]
    status_check_rollup: Option<Vec<Check>>,
}

/// Reads what `gh pr view` printed.
fn parse(json: &str) -> anyhow::Result<PullRequest> {
    let report: Report = serde_json::from_str(json).context("gh said something unexpected")?;
    let mut pull = PullRequest {
        number: report.number,
        url: report.url,
        stage: match report.state.as_str() {
            "MERGED" => Stage::Merged,
            "CLOSED" => Stage::Closed,
            _ if report.is_draft => Stage::Draft,
            _ => Stage::Open,
        },
        failed: Vec::new(),
        running: 0,
        passed: 0,
        disputed: report.review_decision.as_deref() == Some("CHANGES_REQUESTED"),
        conflicts: report.mergeable.as_deref() == Some("CONFLICTING"),
    };
    for check in report.status_check_rollup.into_iter().flatten() {
        let first = |a: String, b: String| if a.is_empty() { b } else { a };
        match first(check.conclusion, check.state).as_str() {
            "SUCCESS" | "NEUTRAL" | "SKIPPED" => pull.passed += 1,
            // Nothing yet, or an older status that says it is waiting.
            "" | "PENDING" | "EXPECTED" => pull.running += 1,
            _ if !check.status.is_empty() && check.status != "COMPLETED" => pull.running += 1,
            _ => pull.failed.push((
                first(check.name, check.context),
                first(check.details_url, check.target_url),
            )),
        }
    }
    Ok(pull)
}

impl PullRequest {
    /// Whether its checks may still change by themselves.
    #[must_use]
    pub fn is_moving(&self) -> bool {
        self.running > 0 && self.is_open()
    }

    /// Whether it can still be merged.
    #[must_use]
    pub fn is_open(&self) -> bool {
        match self.stage {
            Stage::Draft | Stage::Open => true,
            Stage::Merged | Stage::Closed => false,
        }
    }

    /// Where it stands, in a few words.
    #[must_use]
    pub fn standing(&self) -> String {
        let mut said = vec![
            match self.stage {
                Stage::Draft => "draft",
                Stage::Open => "open",
                Stage::Merged => "merged",
                Stage::Closed => "closed",
            }
            .to_owned(),
        ];
        if self.is_open() {
            let checks = |count: usize, what: &str| match count {
                0 => None,
                1 => Some(format!("1 check {what}")),
                _ => Some(format!("{count} checks {what}")),
            };
            said.extend(checks(self.failed.len(), "failed"));
            said.extend(checks(self.running, "running"));
            if self.failed.is_empty() && self.running == 0 {
                said.extend(checks(self.passed, "passed"));
            }
            if self.conflicts {
                said.push("conflicts".to_owned());
            }
            if self.disputed {
                said.push("changes requested".to_owned());
            }
        }
        said.join(" · ")
    }

    /// What to ask the agent for, if the pull request needs something of it.
    #[must_use]
    pub fn trouble(&self) -> Option<String> {
        if !self.is_open() {
            return None;
        }
        let mut said = Vec::new();
        if !self.failed.is_empty() {
            let list: Vec<String> = self
                .failed
                .iter()
                .map(|(name, url)| format!("- {name}: {url}"))
                .collect();
            said.push(format!(
                "These checks failed. Find out why from their logs and fix the cause:\n{}",
                list.join("\n")
            ));
        }
        if self.conflicts {
            said.push("It conflicts with the branch it is for. Resolve that.".to_owned());
        }
        if self.disputed {
            said.push("A reviewer asked for changes. Read the review and address it.".to_owned());
        }
        (!said.is_empty())
            .then(|| format!("About pull request {}:\n\n{}", self.url, said.join("\n\n")))
    }
}

/// Runs `gh` in `folder` and returns what it printed.
fn gh(folder: &Path, args: &[&str]) -> anyhow::Result<String> {
    let output = windowless("gh")
        .current_dir(folder)
        .args(args)
        // A question would wait for an answer nobody can give.
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .context("GitHub's command line tool, gh, is not installed")?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// How the checkout at `folder` stands against its remote, as of the last
/// time anything was fetched.
///
/// # Errors
///
/// When git cannot tell.
pub fn standing(folder: &Path) -> anyhow::Result<Standing> {
    let status = git(
        folder,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "--untracked-files=no",
        ],
    )?;
    let mut standing = Standing::default();
    for line in status.lines() {
        if let Some(branch) = line.strip_prefix("# branch.head ") {
            if branch != "(detached)" {
                standing.branch = branch.to_owned();
            }
        } else if let Some(counts) = line.strip_prefix("# branch.ab +")
            && let Some((ahead, behind)) = counts.split_once(" -")
        {
            standing.ahead = ahead.parse().ok();
            standing.behind = behind.parse().unwrap_or(0);
        }
    }
    // The branch's own remote, if it has one; else the usual one, or the
    // only one.
    let key = format!("branch.{}.remote", standing.branch);
    let own = git(folder, &["config", "--get", &key]).unwrap_or_default();
    let remotes = git(folder, &["remote"])?;
    let known = |name: &str| remotes.lines().any(|remote| remote == name);
    standing.remote = if known(own.trim()) {
        Some(own.trim().to_owned())
    } else if known("origin") {
        Some("origin".to_owned())
    } else {
        remotes.lines().next().map(str::to_owned)
    };
    Ok(standing)
}

/// The pull request `which` names, by branch or by page, as seen from
/// `folder`; `None` when there is none.
///
/// # Errors
///
/// When `gh` is missing, not signed in, or cannot reach GitHub.
pub fn pull_request(folder: &Path, which: &str) -> anyhow::Result<Option<PullRequest>> {
    let fields = "number,url,state,isDraft,reviewDecision,mergeable,statusCheckRollup";
    // After `--`, a branch cannot be taken for an option.
    match gh(folder, &["pr", "view", "--json", fields, "--", which]) {
        Ok(json) => parse(&json).map(Some),
        Err(error) if error.to_string().contains("no pull requests found") => Ok(None),
        Err(error) => Err(error),
    }
}

/// The open issues of the repository at `root`, latest first.
///
/// # Errors
///
/// When `gh` is missing, not signed in, or cannot reach GitHub.
pub fn issues(root: &Path) -> anyhow::Result<Vec<Issue>> {
    let fields = "number,title,body,url";
    let json = gh(
        root,
        &["issue", "list", "--limit", ISSUES, "--json", fields],
    )?;
    serde_json::from_str(&json).context("gh said something unexpected")
}

/// Pushes the branch checked out at `folder`, and nothing else. Never by
/// force: if the remote has moved on, that is for a person to look at.
///
/// # Errors
///
/// When there is no branch or remote, or the remote refuses.
pub fn push(folder: &Path) -> anyhow::Result<Standing> {
    let now = standing(folder)?;
    anyhow::ensure!(!now.branch.is_empty(), "no branch is checked out");
    let remote = now.remote.context("this repository has no remote")?;
    let what = format!("refs/heads/{0}:refs/heads/{0}", now.branch);
    git(folder, &["push", "--set-upstream", &remote, &what])?;
    standing(folder)
}

/// Pushes the branch checked out at `folder` and opens a pull request for
/// it; its page.
///
/// # Errors
///
/// When the push or GitHub refuses.
pub fn propose(folder: &Path, proposal: &Proposal) -> anyhow::Result<String> {
    let pushed = push(folder)?;
    let mut args = vec![
        "pr",
        "create",
        "--head",
        &pushed.branch,
        "--base",
        &proposal.base,
        "--title",
        &proposal.title,
        "--body",
        &proposal.body,
    ];
    if proposal.draft {
        args.push("--draft");
    }
    let said = gh(folder, &args).context("it was pushed, but not proposed")?;
    let url = said.lines().rev().find(|line| line.starts_with("https://"));
    Ok(url.unwrap_or_default().trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::{Stage, parse, push, standing};
    use crate::repo::git;
    use crate::worktree::{self, tests::repository};

    #[test]
    fn checks_of_both_kinds_are_counted() -> anyhow::Result<()> {
        let pull = parse(
            r#"{"number": 7, "url": "https://github.com/o/r/pull/7", "state": "OPEN",
                "isDraft": false, "reviewDecision": "", "mergeable": "CONFLICTING",
                "statusCheckRollup": [
                  {"name": "lint", "status": "COMPLETED", "conclusion": "SUCCESS"},
                  {"name": "test", "status": "COMPLETED", "conclusion": "FAILURE",
                   "detailsUrl": "https://ci/1"},
                  {"name": "build", "status": "IN_PROGRESS", "conclusion": ""},
                  {"context": "old", "state": "PENDING"}
                ]}"#,
        )?;
        assert_eq!(
            (pull.passed, pull.running, pull.failed.len()),
            (1, 2, 1),
            "each once"
        );
        assert_eq!(
            pull.standing(),
            "open · 1 check failed · 2 checks running · conflicts",
            "in words"
        );
        let trouble = pull.trouble().unwrap_or_default();
        assert!(
            trouble.contains("- test: https://ci/1") && trouble.contains("conflicts"),
            "what the agent is told: {trouble}"
        );
        Ok(())
    }

    #[test]
    fn a_merged_one_needs_nothing() -> anyhow::Result<()> {
        let pull = parse(
            r#"{"number": 1, "url": "u", "state": "MERGED",
                "statusCheckRollup": [{"name": "x", "status": "COMPLETED",
                                       "conclusion": "FAILURE"}]}"#,
        )?;
        assert_eq!(pull.stage, Stage::Merged, "done");
        assert_eq!(pull.trouble(), None, "whatever its checks said");
        Ok(())
    }

    #[test]
    fn a_branch_is_pushed_alone() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = repository(temp.path())?;
        assert_eq!(standing(&root)?.remote, None, "nowhere to push to");
        assert!(push(&root).is_err(), "and it says so");
        let far = temp.path().join("far.git");
        let far = far.to_string_lossy().into_owned();
        git(&root, &["init", "-q", "--bare", &far])?;
        git(&root, &["remote", "add", "origin", &far])?;
        let tree = worktree::open(&root, "task")?;
        assert_eq!(standing(&tree)?.ahead, None, "never pushed");
        let pushed = push(&tree)?;
        assert_eq!(pushed.ahead, Some(0), "all of it");
        let there = git(&root, &["ls-remote", "--heads", "origin"])?;
        assert!(
            there.trim().ends_with("refs/heads/agent/task") && there.lines().count() == 1,
            "and only that branch: {there}"
        );
        Ok(())
    }
}
