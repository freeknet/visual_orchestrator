// ============================================================================
// Module:       visual-orchestrator (library crate root)
// Description:  A desk for Claude Code agents: what each one needs, what came of
//               it, and where in the codebase it is working.
//
// Dependencies: anyhow, clap (command line), log; the modules below
// ============================================================================

//! An orchestrator for Claude Code.
//!
//! Several agents at once are hard to keep in your head. This sorts their
//! conversations by what they need from you, tells each in short, shows
//! where in the codebase it is working, and starts, steers and stops them.
//! What is known flows one way:
//!
//! 1. [`repo`] lists the repository's files and groups them into areas
//!    (crates, or top-level folders).
//! 2. [`feed`] follows Claude Code's transcripts for that repository, with
//!    [`transcript`] turning each line into [`activity`] and [`shell`]
//!    recovering the files a shell command names.
//! 3. [`board`] answers the questions the window asks: what is hot at this
//!    moment, who touched it, how the time was spent.
//! 4. [`digest`] tells a conversation as turns, and [`desk`] puts each on
//!    the shelf it belongs on.
//! 5. [`gui`] draws it.
//!
//! What is asked for flows the other way: [`crew`] runs agents as `claude`
//! processes over [`wire`], each in a checkout from [`worktree`] if it is to
//! have its own. [`review`] is where their work is read and committed,
//! [`forge`] where it is pushed and proposed on GitHub, and [`editor`] opens
//! it in the programs you already use.
//!
//! Watching is read-only. The repository, or GitHub, changes only when
//! somebody presses a button that says so, and nothing here writes Claude
//! Code's own files.

pub mod activity;
pub mod board;
pub mod cli;
pub mod clock;
pub mod crew;
pub mod desk;
pub mod digest;
mod discarded_check;
pub mod editor;
pub mod feed;
pub mod forge;
pub mod gui;
mod header_check;
pub mod logging;
pub mod plan;
pub mod repo;
pub mod report;
pub mod review;
pub mod shell;
pub mod transcript;
pub mod treemap;
pub mod wire;
pub mod worktree;

/// The product's name, as shown in the window's title bar.
pub const NAME: &str = "Visual Orchestrator";

/// The application id the desktop groups windows by.
pub const APP_ID: &str = "visual-orchestrator";

/// Runs what the command line asked for.
///
/// # Errors
///
/// When the folder is not a git repository, or the window cannot open.
pub fn run(cli: &cli::Cli) -> anyhow::Result<()> {
    logging::init();
    let source = cli.source()?;
    if cli.once {
        let mut feed = feed::Feed::open(source)?;
        let snapshot = feed.poll()?;
        return report::write(&mut std::io::stdout().lock(), &snapshot);
    }
    gui::run::run(source, cli.program(), cli.editor())
}
