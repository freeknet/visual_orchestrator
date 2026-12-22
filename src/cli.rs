// ============================================================================
// Module:       cli
// Description:  The command line: which repository, and where Claude Code
//               keeps its files.
//
// Dependencies: clap, dirs, anyhow; crate::feed::Source
// ============================================================================

//! The command line.

use std::path::PathBuf;

use anyhow::Context as _;
use clap::Parser;

use crate::feed::Source;

/// See what Claude Code agents are reading and changing in a codebase.
#[derive(Debug, Parser)]
#[command(version, about)]
pub struct Cli {
    /// The repository to watch. Any folder inside it will do.
    #[arg(default_value = ".")]
    pub repo: PathBuf,

    /// Claude Code's folder, when it is not `~/.claude`.
    #[arg(long, env = "CLAUDE_CONFIG_DIR")]
    pub claude_dir: Option<PathBuf>,

    /// Print one plain-text summary and exit, without opening a window.
    #[arg(long)]
    pub once: bool,
}

impl Cli {
    /// The repository and transcripts these arguments name.
    ///
    /// # Errors
    ///
    /// When no Claude Code folder was given and there is no home folder to
    /// find the default in.
    pub fn source(&self) -> anyhow::Result<Source> {
        let claude_dir = match &self.claude_dir {
            Some(dir) => dir.clone(),
            None => dirs::home_dir()
                .context("no home folder to find .claude in; pass --claude-dir")?
                .join(".claude"),
        };
        Ok(Source {
            repo: self.repo.clone(),
            claude_dir,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Cli;
    use clap::Parser as _;

    #[test]
    fn the_current_folder_is_the_default() -> anyhow::Result<()> {
        let cli = Cli::try_parse_from(["visual-orchestrator", "--claude-dir", "x"])?;
        let source = cli.source()?;
        assert_eq!(source.repo, std::path::Path::new("."), "repo defaults");
        assert_eq!(source.claude_dir, std::path::Path::new("x"), "dir is taken");
        Ok(())
    }
}
