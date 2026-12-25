// ============================================================================
// Module:       cli
// Description:  The command line: which repository, and where Claude Code
//               keeps its files.
//
// Dependencies: clap, dirs, anyhow; crate::{crew::Program, feed::Source}
// ============================================================================

//! The command line.

use std::path::PathBuf;

use anyhow::Context as _;
use clap::Parser;

use crate::crew::Program;
use crate::editor::Editor;
use crate::feed::Source;

/// Keep track of Claude Code agents, and run them, from one window.
#[derive(Debug, Parser)]
#[command(version, about)]
pub struct Cli {
    /// The repository to watch. Any folder inside it will do.
    #[arg(default_value = ".")]
    pub repo: PathBuf,

    /// Claude Code's folder, when it is not `~/.claude`.
    #[arg(long, env = "CLAUDE_CONFIG_DIR")]
    pub claude_dir: Option<PathBuf>,

    /// The Claude Code program to run agents with, when it is not `claude`
    /// on the search path.
    #[arg(long)]
    pub claude: Option<PathBuf>,

    /// The editor to open files in, by command or path. By default the first
    /// known one that is installed.
    #[arg(long)]
    pub editor: Option<PathBuf>,

    /// Print one plain-text summary and exit, without opening a window.
    #[arg(long)]
    pub once: bool,
}

impl Cli {
    /// How agents are to be started.
    #[must_use]
    pub fn program(&self) -> Program {
        let mut program = Program::installed(self.claude_dir.clone());
        if let Some(path) = &self.claude {
            program.path.clone_from(path);
        }
        program
    }

    /// The editor to open files in, if there is one.
    #[must_use]
    pub fn editor(&self) -> Option<Editor> {
        Editor::find(self.editor.as_deref())
    }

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
