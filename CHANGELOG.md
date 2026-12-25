# Changelog

All notable changes to Visual Orchestrator, newest first.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the project follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- The desk: every conversation of a repository sorted by whether it needs
  you, is working, has new results or is settled. A conversation that ended
  on a question you never answered counts as needing you.
- Conversations as turns: what you asked and what came of it, with the work
  between folded away and a way to the map at that moment. What you sent
  while it was working has a turn too. They can be searched, and copied as a
  summary.
- Agents can be started, steered, stopped, resumed and queued from the
  window, and their permissions, plans and questions answered there. A
  permission given for the session says what it covers.
- An agent can have a git worktree of its own, to merge or throw away.
- A warning when two live sessions change the same file.
- Other repositories agents work in, with who needs you there, to switch to.
- A review of what a session changed, with comments on its lines that go to
  the agent as one message, and a commit of the files you choose.
- Pushing, opening a pull request, and how it stands: checks, reviews and
  conflicts, with a message to the agent about what is wrong. New work can be
  taken from a GitHub issue. These use the GitHub CLI.
- Files open in your editor (`--editor`), and a terminal where an agent works.
- Work cut short by a usage limit or an error needs you, and can be carried on
  at once or when the limit lifts.
- The commonest replies as buttons.
- The taskbar and the title say when any session wants you.
- `.worktreeinclude` is honoured for the checkouts made here.
- `--claude`, for a Claude Code that is not on the search path.
- A map of a repository that lights up as Claude Code agents read, check and
  edit it, live or replayed from any earlier session.
- A timeline with a row per agent, a list of touched files, and the diff of
  every edit.
- `--once`, a plain-text summary of the same.
