// ============================================================================
// Module:       visual-orchestrator (library crate root)
// Description:  A live map of what Claude Code agents are reading and changing
//               in a codebase.
//
// Dependencies: anyhow, clap (command line), log; the modules below
// ============================================================================

//! A visual companion for Claude Code.
//!
//! The conversation says what an agent is thinking; this shows where in the
//! codebase it is working. Data flows one way:
//!
//! 1. [`repo`] lists the repository's files and groups them into areas
//!    (crates, or top-level folders).
//! 2. [`feed`] follows Claude Code's transcripts for that repository, with
//!    [`transcript`] turning each line into [`activity`] and [`shell`]
//!    recovering the files a shell command names.
//! 3. [`board`] answers the questions the window asks: what is hot at this
//!    moment, who touched it, how the time was spent.
//! 4. [`gui`] draws it.
//!
//! Everything is read-only. Nothing here writes to the repository, to
//! Claude Code's files, or to the network.

pub mod activity;
pub mod board;
pub mod cli;
pub mod clock;
mod discarded_check;
pub mod feed;
pub mod gui;
mod header_check;
pub mod logging;
pub mod repo;
pub mod report;
pub mod shell;
pub mod transcript;
pub mod treemap;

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
    gui::run::run(source)
}
