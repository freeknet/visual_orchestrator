# Visual Orchestrator: working notes for agents

A desktop app in Rust (eframe, with Material 3 widgets from the maintainer's
`egui-material3` fork) that shows where in a repository Claude Code agents
are working. [`README.md`](README.md) says what it does and what it cannot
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
gui                 draws a View of the board; parts report clicks upwards
```

Everything above `gui` is free of egui contexts and is tested as plain data.

## Things that are deliberate, not oversights

- **It never writes to Claude Code's folder or the repository.** Watching
  must be safe to leave on.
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
