// ============================================================================
// Module:       editor
// Description:  Opens files and folders in the programs you already use.
//
// Dependencies: anyhow; crate::repo (starting programs)
// ============================================================================

//! Your editor and your terminal.
//!
//! Reading a diff here ends, sooner or later, with wanting the file open at
//! that line, or a shell in that checkout. Editors differ in how they are
//! told a line, so [`Editor`] knows the ones that can be.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::Context as _;

use crate::repo::{find_program, windowless};

/// Editors looked for when none was named, by command.
const KNOWN: [&str; 6] = ["code", "cursor", "zed", "windsurf", "codium", "subl"];

/// An editor that can be opened at a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Editor {
    /// Its program.
    program: PathBuf,
    /// Its command, such as `code`.
    command: String,
}

impl Editor {
    /// The one called `named`, or else the first known one installed.
    #[must_use]
    pub fn find(named: Option<&Path>) -> Option<Self> {
        let of = |path: &Path| {
            Some(Self {
                program: path.to_path_buf(),
                command: path.file_stem()?.to_str()?.to_lowercase(),
            })
        };
        match named {
            Some(named) if named.components().count() > 1 => of(named),
            Some(named) => of(&find_program(named.to_str()?)?),
            None => KNOWN.iter().find_map(|name| of(&find_program(name)?)),
        }
    }

    /// Its name, for a button.
    #[must_use]
    pub fn name(&self) -> &str {
        match self.command.as_str() {
            "code" => "VS Code",
            "cursor" => "Cursor",
            "zed" => "Zed",
            "windsurf" => "Windsurf",
            "codium" => "VSCodium",
            "subl" => "Sublime Text",
            other => other,
        }
    }

    /// How it is told to open `path` at `line`.
    fn args(&self, path: &Path, line: Option<u32>) -> Vec<String> {
        let path = path.to_string_lossy().into_owned();
        let Some(line) = line else {
            return vec![path];
        };
        match self.command.as_str() {
            "code" | "cursor" | "windsurf" | "codium" => {
                vec!["--goto".to_owned(), format!("{path}:{line}")]
            }
            "zed" | "subl" => vec![format!("{path}:{line}")],
            // The file at least: a guess could be taken for a second file.
            _ => vec![path],
        }
    }

    /// Opens `path`, at `line` if it can.
    ///
    /// # Errors
    ///
    /// When it cannot be started.
    pub fn open(&self, path: &Path, line: Option<u32>) -> anyhow::Result<()> {
        let mut command = windowless(&self.program);
        command.args(self.args(path, line));
        let_go(command).with_context(|| format!("{} could not be started", self.name()))
    }
}

/// Starts `command` and leaves it to itself.
fn let_go(mut command: Command) -> anyhow::Result<()> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // Somebody has to wait for it, or it stays in the process table.
    std::thread::spawn(move || {
        if let Err(error) = child.wait() {
            log::warn!("{error}");
        }
    });
    Ok(())
}

/// Opens a terminal in `folder`.
///
/// # Errors
///
/// When none could be started.
pub fn terminal(folder: &Path) -> anyhow::Result<()> {
    let mut command;
    if cfg!(windows) {
        if let Some(terminal) = find_program("wt") {
            command = windowless(terminal);
            command.arg("-d").arg(folder);
        } else {
            // `start` gives it a console of its own.
            command = windowless("cmd");
            command.args(["/c", "start", "", "powershell", "-NoExit"]);
            command.current_dir(folder);
        }
    } else if cfg!(target_os = "macos") {
        command = windowless("open");
        command.args(["-a", "Terminal"]).arg(folder);
    } else {
        command = windowless("x-terminal-emulator");
        command.current_dir(folder);
    }
    let_go(command).context("no terminal could be started")
}

#[cfg(test)]
mod tests {
    use super::Editor;
    use std::path::Path;

    #[test]
    fn each_editor_is_told_the_line_its_own_way() {
        let args = |program: &str| {
            Editor::find(Some(Path::new(program)))
                .map(|editor| editor.args(Path::new("a.rs"), Some(7)))
        };
        let said = |words: &[&str]| Some(words.iter().map(|w| (*w).to_owned()).collect());
        assert_eq!(args("/x/code.cmd"), said(&["--goto", "a.rs:7"]), "VS Code");
        assert_eq!(args("/x/zed"), said(&["a.rs:7"]), "Zed");
        assert_eq!(args("/x/notepad"), said(&["a.rs"]), "one nobody knows");
        assert_eq!(args("no-such-editor"), None, "one that is not there");
    }
}
