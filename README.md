# Visual Orchestrator

**See which parts of a codebase your Claude Code agents are working on**

A desktop companion for Claude Code. It draws a repository as a map, and
lights up each file as an agent reads or changes it. A session of several
hundred tool calls, hard to follow as a conversation, becomes a picture: this
crate is being rewritten, that one only consulted, the rest never touched.

It only watches. It reads the transcripts Claude Code already writes and
sends nothing anywhere, changes no setting and installs no hook.

## Quick start

```bash
cargo run --release -- ../strobe          # the window, on that repository
cargo run --release -- ../strobe --once   # a plain-text summary instead
```

Point it at any folder inside a git repository. If sessions are running
there it follows them live; if not, it opens the last one.

## What it shows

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

## Options

| Option | Meaning |
|---|---|
| `[REPO]` | The repository to watch; the current folder by default. |
| `--claude-dir`, `CLAUDE_CONFIG_DIR` | Claude Code's folder, if not `~/.claude`. |
| `--once` | Print a summary and exit. |

## Licence

MIT. See [LICENSE](LICENSE).
