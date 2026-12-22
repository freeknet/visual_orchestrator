// ============================================================================
// Module:       transcript
// Description:  Turns the lines of one Claude Code transcript into touches
//               and what is known about the agent.
//
// Dependencies: serde_json, jiff (timestamps), memchr (skipping lines);
//               crate::{activity, repo, shell}
// ============================================================================

//! Reading a transcript.
//!
//! Claude Code appends one JSON object per line. The format is its own and
//! documented as internal, so everything here is optional: a line that no
//! longer looks as expected is passed over, never an error.
//!
//! Reads are taken from the tool *call*, so they show the moment they
//! start. Edits are taken from the tool *result*, which carries the diff:
//! an edit that was refused or failed never happened, and must not light
//! the map. Shell commands report their edits the same way, as
//! `bashEditDiff`.
//!
//! Most of a transcript is output nothing here needs, so lines are chosen
//! by substring before any JSON is parsed.

use std::collections::HashSet;
use std::sync::Arc;

use memchr::memmem;
use serde_json::Value;

use crate::activity::{Kind, Target, Touch, Via};
use crate::repo::Repo;
use crate::shell;

/// Diff lines kept per edit. Enough to see what a change was about; the
/// editor is the place to read a long one.
const DIFF_LIMIT: usize = 80;

/// Longest description of an action, in characters.
const DOING_LIMIT: usize = 90;

/// Everything read from one transcript so far.
#[derive(Clone, Debug)]
pub struct Transcript {
    /// The agent's key, stamped on each touch.
    key: Arc<str>,
    /// What it touched, in file order.
    pub touches: Vec<Touch>,
    /// The session's title.
    pub title: Option<String>,
    /// The latest prompt.
    pub prompt: Option<String>,
    /// The latest git branch.
    pub branch: Option<String>,
    /// The folder the latest entry ran in.
    pub cwd: Option<String>,
    /// The latest action, in a few words.
    pub doing: Option<String>,
    /// First timestamp, Unix milliseconds; 0 before any.
    pub first: i64,
    /// Latest timestamp, Unix milliseconds.
    pub last: i64,
    /// Tool calls made.
    pub calls: u32,
    /// Tool-use ids counted: a streamed response can repeat a block.
    seen: HashSet<String>,
}

/// The string at `key` in `value`.
fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// `text` on one line, cut to `limit` characters.
fn short(text: &str, limit: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= limit {
        return line;
    }
    let mut cut: String = line.chars().take(limit.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// A path's last component.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// A few words for a tool call.
fn describe(tool: &str, input: &Value) -> String {
    let path = text(input, "file_path").or_else(|| text(input, "notebook_path"));
    let said = match (tool, path) {
        (_, Some(path)) => format!("{tool} {}", file_name(path)),
        ("Bash" | "PowerShell", None) => text(input, "description")
            .or_else(|| text(input, "command"))
            .unwrap_or(tool)
            .to_owned(),
        ("Grep" | "Glob", None) => {
            format!("Search for {}", text(input, "pattern").unwrap_or_default())
        }
        ("Agent" | "Task", None) => format!(
            "Start agent: {}",
            text(input, "description").unwrap_or_default()
        ),
        _ => tool.rsplit("__").next().unwrap_or(tool).replace('_', " "),
    };
    short(&said, DOING_LIMIT)
}

/// The lines of an edit's hunks: how many were added and removed, and the
/// text, up to [`DIFF_LIMIT`].
fn hunks(patch: Option<&Value>) -> (u32, u32, Vec<String>) {
    let mut added = 0;
    let mut removed = 0;
    let mut lines = Vec::new();
    for hunk in patch.and_then(Value::as_array).into_iter().flatten() {
        let start = hunk.get("newStart").and_then(Value::as_u64).unwrap_or(0);
        if lines.len() < DIFF_LIMIT {
            lines.push(format!("@@ line {start}"));
        }
        let body = hunk.get("lines").and_then(Value::as_array);
        for line in body.into_iter().flatten().filter_map(Value::as_str) {
            if line.starts_with('+') {
                added += 1;
            } else if line.starts_with('-') {
                removed += 1;
            }
            if lines.len() < DIFF_LIMIT {
                lines.push(line.to_owned());
            }
        }
    }
    (added, removed, lines)
}

impl Transcript {
    /// Nothing read yet, for the agent called `key`.
    #[must_use]
    pub fn new(key: Arc<str>) -> Self {
        Self {
            key,
            touches: Vec::new(),
            title: None,
            prompt: None,
            branch: None,
            cwd: None,
            doing: None,
            first: 0,
            last: 0,
            calls: 0,
            seen: HashSet::new(),
        }
    }

    /// Folds one line in.
    pub fn read_line(&mut self, line: &[u8], repo: &Repo) {
        let has = |needle: &str| memmem::find(line, needle.as_bytes()).is_some();
        let calls = has("\"type\":\"tool_use\"");
        let edits = has("\"structuredPatch\":") || has("\"bashEditDiff\":");
        let about = has("\"type\":\"custom-title\"") || has("\"type\":\"last-prompt\"");
        if !(calls || edits || about) {
            return;
        }
        let Ok(entry) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        if about {
            if let Some(title) = text(&entry, "customTitle") {
                self.title = Some(title.to_owned());
            }
            if let Some(prompt) = text(&entry, "lastPrompt") {
                self.prompt = Some(short(prompt, 400));
            }
        }
        // An entry with no time cannot be placed on the timeline.
        let Some(at) = text(&entry, "timestamp")
            .and_then(|stamp| stamp.parse::<jiff::Timestamp>().ok())
            .map(jiff::Timestamp::as_millisecond)
        else {
            return;
        };
        if self.first == 0 {
            self.first = at;
        }
        self.last = self.last.max(at);
        if let Some(branch) = text(&entry, "gitBranch")
            && branch != "HEAD"
        {
            self.branch = Some(branch.to_owned());
        }
        if let Some(cwd) = text(&entry, "cwd") {
            self.cwd = Some(cwd.to_owned());
        }
        match text(&entry, "type") {
            Some("assistant") if calls => self.read_calls(&entry, at, repo),
            Some("user") if edits => self.read_result(&entry, at, repo),
            _ => {}
        }
    }

    /// Records what each tool call in an assistant entry looks at.
    fn read_calls(&mut self, entry: &Value, at: i64, repo: &Repo) {
        let cwd = self.cwd.clone().unwrap_or_default();
        let blocks = entry.pointer("/message/content").and_then(Value::as_array);
        for block in blocks.into_iter().flatten() {
            if text(block, "type") != Some("tool_use") {
                continue;
            }
            let (Some(id), Some(tool), Some(input)) =
                (text(block, "id"), text(block, "name"), block.get("input"))
            else {
                continue;
            };
            if !self.seen.insert(id.to_owned()) {
                continue;
            }
            self.calls += 1;
            self.doing = Some(describe(tool, input));
            match tool {
                "Read" | "NotebookRead" => {
                    if let Some(path) = text(input, "file_path")
                        && let Some(path) = repo.relative(path, &cwd)
                    {
                        self.look(at, path, Target::File, Via::Tool);
                    }
                }
                "Grep" | "Glob" | "LS" => {
                    if let Some((path, target)) =
                        text(input, "path").and_then(|path| repo.resolve(path, &cwd))
                    {
                        self.look(at, path, target, Via::Tool);
                    }
                }
                "Bash" | "PowerShell" => {
                    let command = text(input, "command").unwrap_or_default();
                    let named = shell::named(command, &cwd, repo);
                    for (path, target) in named.places {
                        self.look(at, path, target, Via::Shell);
                    }
                    for area in named.packages {
                        self.push(at, area, Target::Folder, Kind::Check, Via::Shell);
                    }
                }
                // Edits come from their results; other tools name no file.
                _ => {}
            }
        }
    }

    /// Records the edits a tool result reports.
    fn read_result(&mut self, entry: &Value, at: i64, repo: &Repo) {
        let Some(result) = entry.get("toolUseResult") else {
            return;
        };
        if let Some(files) = result
            .pointer("/bashEditDiff/files")
            .and_then(Value::as_array)
        {
            for file in files {
                if let Some(path) = text(file, "filePath") {
                    self.edit(at, path, file.get("hunks"), None, Via::Shell, repo);
                }
            }
        } else if let Some(path) = text(result, "filePath") {
            // A new file has no hunks: its whole content is the change.
            let content = (text(result, "type") == Some("create"))
                .then(|| text(result, "content"))
                .flatten();
            let patch = result.get("structuredPatch");
            self.edit(at, path, patch, content, Via::Tool, repo);
        }
    }

    /// Records a look at `path`.
    fn look(&mut self, at: i64, path: String, target: Target, via: Via) {
        if !path.is_empty() {
            self.push(at, path, target, Kind::Read, via);
        }
    }

    /// Records a touch that carries no diff.
    fn push(&mut self, at: i64, path: String, target: Target, kind: Kind, via: Via) {
        self.touches.push(Touch {
            at,
            agent: Arc::clone(&self.key),
            path: path.into(),
            target,
            kind,
            via,
            added: 0,
            removed: 0,
            diff: Arc::new([]),
        });
    }

    /// Records a change to `path`, if it is in the repository.
    fn edit(
        &mut self,
        at: i64,
        path: &str,
        patch: Option<&Value>,
        created: Option<&str>,
        via: Via,
        repo: &Repo,
    ) {
        let cwd = self.cwd.clone().unwrap_or_default();
        let Some(path) = repo.relative(path, &cwd).filter(|path| !path.is_empty()) else {
            return;
        };
        let (mut added, removed, mut diff) = hunks(patch);
        if let Some(content) = created
            && added == 0
        {
            added = u32::try_from(content.lines().count()).unwrap_or(u32::MAX);
            diff = std::iter::once("@@ new file".to_owned())
                .chain(content.lines().map(|line| format!("+{line}")))
                .take(DIFF_LIMIT)
                .collect();
        }
        self.touches.push(Touch {
            at,
            agent: Arc::clone(&self.key),
            path: path.into(),
            target: Target::File,
            kind: Kind::Edit,
            via,
            added,
            removed,
            diff: diff.into(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::Transcript;
    use crate::activity::{Kind, Via};
    use crate::repo::tests::{ROOT, demo};
    use serde_json::{Value, json};

    /// A transcript holding `entries`.
    fn read(entries: &[Value]) -> Transcript {
        let repo = demo();
        let mut transcript = Transcript::new("agent".into());
        for entry in entries {
            transcript.read_line(entry.to_string().as_bytes(), &repo);
        }
        transcript
    }

    /// An assistant entry calling `tool`.
    fn call(id: &str, tool: &str, input: &Value) -> Value {
        json!({
            "type": "assistant", "timestamp": "2026-12-01T10:00:00Z", "cwd": ROOT,
            "gitBranch": "main",
            "message": {"content": [{"type": "tool_use", "id": id, "name": tool, "input": input}]}
        })
    }

    /// A user entry carrying a tool's result.
    fn result(result: &Value) -> Value {
        json!({
            "type": "user", "timestamp": "2026-12-01T10:00:05Z", "cwd": ROOT,
            "toolUseResult": result
        })
    }

    #[test]
    fn a_read_shows_when_it_is_called_and_once() {
        let path = format!("{ROOT}/crates/ui/src/app.rs");
        let entry = call("t1", "Read", &json!({"file_path": path}));
        let read = read(&[entry.clone(), entry]);
        assert_eq!(read.touches.len(), 1, "a repeated block is one call");
        assert_eq!(read.calls, 1, "and is counted once");
        assert_eq!(read.doing.as_deref(), Some("Read app.rs"), "described");
        assert_eq!(read.branch.as_deref(), Some("main"), "branch is kept");
    }

    #[test]
    fn an_edit_counts_only_once_it_has_happened() {
        let path = format!("{ROOT}/README.md");
        let asked = call("t1", "Edit", &json!({"file_path": path}));
        assert!(
            read(std::slice::from_ref(&asked)).touches.is_empty(),
            "asked is not done"
        );
        let done = result(&json!({"filePath": path, "structuredPatch": [
            {"newStart": 3, "lines": [" a", "-b", "+c", "+d"]}
        ]}));
        let read = read(&[asked, done]);
        let touch = read.touches.first();
        assert_eq!(
            touch.map(|t| t.kind),
            Some(Kind::Edit),
            "the result is the edit"
        );
        assert_eq!(touch.map(|t| (t.added, t.removed)), Some((2, 1)), "counted");
    }

    #[test]
    fn a_new_file_is_all_additions() {
        let made = result(&json!({
            "type": "create", "filePath": format!("{ROOT}/docs/NEW.md"),
            "content": "one\ntwo\n", "structuredPatch": []
        }));
        let read = read(&[made]);
        assert_eq!(read.touches.first().map(|t| t.added), Some(2), "both lines");
    }

    #[test]
    fn edits_made_through_the_shell_are_edits() {
        let done = result(&json!({"stdout": "", "bashEditDiff": {"files": [
            {"filePath": format!("{ROOT}/crates/core/src/lib.rs"),
             "hunks": [{"newStart": 1, "lines": ["+x"]}]}
        ]}}));
        let read = read(&[done]);
        let touch = read.touches.first();
        assert_eq!(
            touch.map(|t| (t.kind, t.via)),
            Some((Kind::Edit, Via::Shell)),
            "edit"
        );
    }

    #[test]
    fn a_line_that_is_not_understood_is_passed_over() {
        let repo = demo();
        let mut transcript = Transcript::new("agent".into());
        for line in ["", "{", "{\"type\":\"tool_use\"}", "[\"structuredPatch\":"] {
            transcript.read_line(line.as_bytes(), &repo);
        }
        assert!(transcript.touches.is_empty(), "nothing invented");
    }
}
