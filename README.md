# Visual Orchestrator

**Keep track of your Claude Code agents, and run them, from one window**

Run a few agents at once and the conversations stop fitting in your head:
which one asked you something, which one finished, what it was even for. This
sorts them by what they need from you, tells each one in short, and shows on
a map of the codebase where the work is happening.

It reads the transcripts Claude Code already writes, so it knows about every
session on this machine, wherever you started it. Its account of them comes
from their own words: no model summarises anything. The only thing it asks
of a network is GitHub, through your own `gh`, about pull requests and issues.

## Quick start

```bash
cargo run --release -- ../strobe          # the window, on that repository
cargo run --release -- ../strobe --once   # a plain-text summary instead
```

Point it at any folder inside a git repository. Starting agents needs
[Claude Code](https://claude.com/claude-code) installed and signed in;
everything else works without. Pull requests and issues need the
[GitHub CLI](https://cli.github.com), also signed in.

## The desk

- **Needs you.** Permissions, plans and questions to answer, and the ones
  most easily lost: conversations that ended by asking you something nobody
  answered, or that a usage limit or an error cut short.
- **Working.** What each agent is doing, and how far through its own plan.
- **Up next.** Work waiting for room, or for another agent to finish.
- **New results.** What ended since you last looked. Settle one and the next
  opens; it comes back by itself if anything more happens in it.
- **Search** finds a conversation by anything either of you said.
- **Other repositories** shows where else agents are, and who needs you.

When something new wants you while you are in another window, the taskbar
says so, for sessions in a terminal as much as for the ones started here.

A conversation is shown as turns: what you asked, and what came of it. The
work between is one line, which unfolds, and leads to the map as it was at
that moment.

## Running agents

- **Start** one with what it may do unasked, and optionally a model. Each
  can have its own checkout (a git worktree), so agents do not trip over
  each other; merge it when you are happy, or throw it away. A merge that
  conflicts is undone, and a message asking the agent to sort it out is
  written for you to send.
- **Queue** work behind another agent. It runs in the same folder, so a
  reviewer sees what the implementer did.
- **Steer** one while it works, or follow up on any that has ended, however
  long ago. A session still open in a terminal or another app can be carried
  on in a copy, since two programs must not write one conversation.
- **Carry on** work that a limit cut short, now or by itself once the limit
  lifts, as long as the window is open then.
- Files git ignores that a checkout needs, such as `.env`, are copied into it
  if they are named in `.worktreeinclude`, as Claude Code itself does.
- Closing the window stops the agents it started, after asking. They can be
  resumed. Queued work is kept, and waits for you to start it.

## Review, git and GitHub

- **Review changes** shows what a session changed. Click a line to comment
  on it; the comments go to the agent together, as one message. For a session
  open elsewhere they are copied, to paste there.
- **Commit** the files you leave ticked. In your own checkout, files the
  session is not known to have edited are listed apart and left unticked, for
  they may be somebody else's.
- **Push**, and **open a pull request**, whose text you see before it goes.
  A conversation then shows how its pull request stands: checks, reviews,
  conflicts. If something is wrong, **Ask it to fix that** writes the message
  for you to send.
- **Take it from a GitHub issue** fills in a new agent's task.
- **Open** any file in your editor, or a terminal where the agent works.

## The map

- **Map.** Each block is a package or top-level folder, each tile a file,
  larger for a larger file. Blue was read, orange was edited. A tile is
  brightest just after it is touched, then settles to a tint. A green
  terminal mark on a package means it was built, linted or tested.
- **Agents.** Each session and subagent has a letter, which marks the file it
  is at. Click its card to see only its work.
- **Timeline.** One row per agent: which area it was in, and when.
- **Files.** Everything touched, most changed first.
- **Details.** Click a file for every touch and the diff of each edit.
- **Replay.** Drag along the strip at the bottom to go back, or play the
  session at 10, 60 or 240 times its speed. Long breaks are folded away.

Double-click a block's title to fill the map with it.

## What it cannot know

- **Transcripts are an internal format.** Claude Code does not document them
  as stable, so an update can change them. Lines that are not understood are
  skipped, not guessed at.
- **Reads made in the shell are inferred.** For `cat src/lib.rs` there is
  only the command's text to go on, so such a read can be missed or, rarely,
  wrong. The details panel says which touches came from the shell. Edits are
  exact: Claude Code records a diff for them, shell or not.
- **Only sessions on this machine are seen.**
- **What a script changed has no author.** A file an agent changed by running
  a script may be listed in a review as perhaps somebody else's.
- **A question is recognised by its question mark.** An agent that ends with
  "Let me know" is under New results, not Needs you.

## Options

| Option | Meaning |
|---|---|
| `[REPO]` | The repository to watch; the current folder by default. |
| `--claude-dir`, `CLAUDE_CONFIG_DIR` | Claude Code's folder, if not `~/.claude`. |
| `--claude` | The Claude Code program, if not `claude` on the search path. |
| `--editor` | The editor to open files in. By default VS Code, Cursor or another it knows, whichever it finds first. |
| `--once` | Print a summary and exit. |

What you have read and settled is kept in `visual-orchestrator` under your
local application data folder.

## Licence

MIT. See [LICENSE](LICENSE).
