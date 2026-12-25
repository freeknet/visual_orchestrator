# Visual Orchestrator: working notes for agents

A desktop app in Rust (eframe, with Material 3 widgets from the maintainer's
`egui-material3` fork) that keeps track of Claude Code agents: what each
needs, what came of it, where in the repository it is working. It also runs
them. [`README.md`](README.md) says what it does and what it cannot
know.

## Commands

```bash
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features
cargo deny check                                # licences, advisories, sources
cargo run -- ../strobe                          # the app, debug
cargo run --example screenshot -- ../strobe     # every page, as PNGs
```

CI runs the first four. A warning is a build failure. After changing how
anything looks, run the screenshot example and look at the pictures: the
tests cannot tell you that something is ugly. Its third argument picks a
session by name.

## Commit only what you changed

Assume the working tree holds someone else's half-finished work. Commit with
`git commit -- path/to/file`. Never `git add -A`, `git add .` or
`git commit -a`. Subjects use `feat:`, `fix:`, `perf:`, `refactor:`,
`docs:`, `test:`, `build:`, `ci:`. Files are LF; `.gitattributes` sees to it.

## Rules the build enforces

- **No `unwrap`, `expect`, `panic!`, `todo!`, `unreachable!`**, not even in
  tests. Tests return `anyhow::Result<()>` when they can fail, and every
  `assert!` carries a message.
- **No wildcard arm on an enum**, no undocumented item, no `#[allow]`: use
  `#[expect(lint, reason = "...")]`. `unsafe` is denied.
- **Every source file opens with the header banner.** `src/header_check.rs`
  checks it, and that `Module:` matches the path. Copy one and fix all three
  fields.
- **A discarded result says why**, in a comment above it.
  `src/discarded_check.rs` looks for `let _ =` and `.ok();`.
- **The toolchain is pinned once.** `rust-toolchain.toml` and every workflow
  name the same version; `tests/toolchain_pin.rs` compares them.

By convention: constants live with what they govern (there is no
`constants.rs`), and `CHANGELOG.md` moves in the same commit as the code.

## How it fits together

```text
transcript, shell   one line of a transcript  -> touches
repo                git's file list           -> files, areas, path resolution
feed                polls both                -> Snapshot, sent to the window
board, clock        Snapshot + scope + moment -> what is lit, and how brightly
treemap             repo + rectangle          -> tiles
digest, desk        what was said -> turns, and which shelf each session is on
gui                 draws a View of the board; parts report clicks upwards
crew, wire          the other way: orders -> `claude` processes, and their requests
worktree            a checkout per agent; merge it or throw it away
review, forge       a checkout's changes -> comments, a commit, a pull request
editor              opens files and terminals in the programs people use
```

Everything but `gui` is free of egui contexts and is tested as plain data.
`tests/crew.rs` runs the crew, and the window, against a stand-in for Claude
Code: itself, started again. That is why it has its own `main`.

## Things that are deliberate, not oversights

- **Watching writes nothing.** Only a button that says so changes the
  repository, and nothing here writes to Claude Code's folder.
- **The conversation comes from the transcript, for our own agents too.**
  `wire` reads only what a transcript cannot say. One account, not two.
- **An agent's process ends when its work does.** Following up resumes the
  session, so new and old conversations are continued the same way.
- **No session is written by two processes.** One open elsewhere can only be
  copied.
- **Only branches under `agent/` are merged or removed.** Other worktrees
  belong to somebody else.
- **A review says what it does not know.** In a shared checkout only files a
  transcript shows the session editing are ticked; the rest are listed apart,
  because committing somebody else's work is worse than an extra click.
- **Nothing outside is written unseen.** Text for a pull request, an issue
  taken as a task, and "Ask it to fix that" are put in a box, not sent.
- **GitHub is asked through `gh`.** The app holds no token.
- **Queued work is held after a restart.** Opening a window must not set
  agents going.
- **"Allow for this session" is not saved.** Permission rules go to the
  session, never to a settings file. It takes the narrowest of what Claude
  Code suggests, which for a `mkdir` includes accepting every edit.
- **It polls instead of watching.** The files are few, and Windows reports a
  growing file late.
- **Colour means what happened, never who did it.** Agents are letters. Three
  hues stay distinct for colour-blind readers; three hues times many agents
  would not.
- **Replay runs on working time.** `clock` folds long idle gaps, so an
  overnight break is not most of the strip.
- **An unknown transcript line is skipped quietly.** The format is internal
  to Claude Code and changes.
- **`egui-material3` is pinned to a full commit.** Fix a widget in the fork,
  then move the pin; do not work around it here.
