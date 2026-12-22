// ============================================================================
// Module:       visual-orchestrator (binary crate root)
// Description:  Entry point: parses the command line and hands off.
//
// Dependencies: clap; visual_orchestrator (the library)
// ============================================================================

//! Entry point. A thin shell over the library, so tests and examples reach
//! the logic without spawning a process.
//!
//! The binary keeps its console: `--once` prints to it, and a start-up
//! failure has somewhere to be read.

use clap::Parser as _;

fn main() -> std::process::ExitCode {
    let cli = visual_orchestrator::cli::Cli::parse();
    match visual_orchestrator::run(&cli) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}
