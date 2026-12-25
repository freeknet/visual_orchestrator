// ============================================================================
// Module:       transcript
// Description:  Turns the lines of one Claude Code transcript into touches
//               and what is known about the agent.
//
// Dependencies: serde_json, jiff (timestamps), memchr (skipping lines);
//               crate::{activity, plan, repo, shell}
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
//! The conversation is kept too, as [`Line`]s: prompts, replies, questions
//! and their answers in full, tool calls in a few words. Text that Claude
//! Code put in the person's mouth (reminders, skill bodies, summaries) is
//! left out.
//!
//! Most of a transcript is output nothing here needs, so lines are chosen
//! by substring before any JSON is parsed.

use std::collections::HashSet;
use std::sync::Arc;

use memchr::memmem;
use serde_json::Value;

use crate::activity::{Halt, Kind, Line, Speaker, Target, Touch, Via};
use crate::plan::Plan;
use crate::repo::Repo;
use crate::shell;

/// Diff lines kept per edit. Enough to see what a change was about; the
/// editor is the place to read a long one.
const DIFF_LIMIT: usize = 80;

/// Longest description of an action, in characters.
const DOING_LIMIT: usize = 90;

/// Longest account of what cut a turn short, in characters.
const HALT_LIMIT: usize = 300;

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
    /// The conversation.
    pub lines: Arc<Vec<Line>>,
    /// The agent's own list of steps.
    pub plan: Plan,
    /// Every folder it worked in, in the order it first did.
    pub folders: Vec<String>,
    /// The pull request it opened.
    pub pull_request: Option<String>,
    /// What cut its latest turn short, if something did.
    pub halt: Option<Halt>,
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

/// `text` without the `<name>…</name>` blocks Claude Code adds to it.
fn without(text: &str, name: &str) -> String {
    let (open, close) = (format!("<{name}>"), format!("</{name}>"));
    let mut kept = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once(&open) {
        kept.push_str(before);
        rest = after.split_once(&close).map_or("", |(_, after)| after);
    }
    kept.push_str(rest);
    kept
}

/// What `<name>…</name>` holds in `text`.
fn inside<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let (_, after) = text.split_once(&format!("<{name}>"))?;
    Some(after.split_once(&format!("</{name}>"))?.0.trim())
}

/// Who said a user entry, and what: most are not the person's own words. A
/// message sent while the agent worked is an attachment instead, which holds
/// the same things under other names.
fn said(entry: &Value) -> Option<(Speaker, String)> {
    let queued = entry.get("attachment");
    let entry = queued.unwrap_or(entry);
    let flag = |key: &str| entry.get(key).and_then(Value::as_bool) == Some(true);
    let origin = entry.pointer("/origin/kind").and_then(Value::as_str);
    if origin == Some("peer") {
        let body = entry.pointer("/origin/body").and_then(Value::as_str);
        let body = short(body.unwrap_or_default(), DOING_LIMIT);
        return Some((
            Speaker::Note,
            format!("Message from another session: {body}"),
        ));
    }
    if flag("isMeta") || flag("isCompactSummary") {
        return None;
    }
    let content = match queued {
        Some(queued) => queued.get("prompt"),
        None => entry.pointer("/message/content"),
    }?;
    let (words, picture) = match content.as_str() {
        Some(words) => (words.to_owned(), false),
        None => {
            let blocks = content.as_array()?;
            let words: Vec<&str> = blocks.iter().filter_map(|b| text(b, "text")).collect();
            let picture = blocks.iter().any(|b| text(b, "type") == Some("image"));
            (words.join("\n"), picture)
        }
    };
    if words.starts_with("[Request interrupted") {
        return Some((Speaker::Note, "You interrupted it".to_owned()));
    }
    if words.contains("<task-notification>") {
        let what = inside(&words, "summary").unwrap_or("A background task ended");
        return Some((Speaker::Note, short(what, DOING_LIMIT)));
    }
    if let Some(command) = inside(&words, "command-name") {
        let with = inside(&words, "command-args").unwrap_or_default();
        return Some((Speaker::You, format!("{command} {with}").trim().to_owned()));
    }
    if words.starts_with("<local-command") {
        return None;
    }
    let words = without(&words, "system-reminder").trim().to_owned();
    match (words.is_empty(), picture) {
        (true, true) => Some((Speaker::You, "(a picture)".to_owned())),
        (true, false) => None,
        (false, _) => Some((Speaker::You, words)),
    }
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
            lines: Arc::default(),
            plan: Plan::default(),
            folders: Vec::new(),
            pull_request: None,
            halt: None,
            seen: HashSet::new(),
        }
    }

    /// Folds one line in.
    pub fn read_line(&mut self, line: &[u8], repo: &Repo) {
        let has = |needle: &str| memmem::find(line, needle.as_bytes()).is_some();
        let calls = has("\"type\":\"tool_use\"");
        let edits = has("\"structuredPatch\":") || has("\"bashEditDiff\":");
        let about = has("\"type\":\"custom-title\"") || has("\"type\":\"last-prompt\"");
        let opened = has("\"type\":\"pr-link\"");
        let answers = has("\"answers\":{");
        let speaks = if has("\"type\":\"assistant\"") {
            has("\"type\":\"text\"")
        } else {
            has("\"type\":\"queued_command\"")
                || has("\"type\":\"user\"") && !has("\"tool_use_id\"")
        };
        if !(calls || edits || about || opened || answers || speaks) {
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
        if opened && let Some(url) = text(&entry, "prUrl") {
            self.pull_request = Some(url.to_owned());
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
            if !self.folders.iter().any(|folder| folder == cwd) {
                self.folders.push(cwd.to_owned());
            }
        }
        match text(&entry, "type") {
            Some("assistant")
                if entry.get("isApiErrorMessage").and_then(Value::as_bool) == Some(true) =>
            {
                self.read_halt(&entry, at);
            }
            Some("assistant") => {
                self.read_words(&entry, at);
                self.read_calls(&entry, at, repo);
            }
            Some("user") => {
                if speaks && let Some((who, words)) = said(&entry) {
                    self.say(at, who, &words);
                }
                if answers {
                    self.read_answers(&entry, at);
                }
                self.read_result(&entry, at, repo);
            }
            Some("attachment") => {
                if entry.pointer("/attachment/type").and_then(Value::as_str)
                    == Some("queued_command")
                    && let Some((who, words)) = said(&entry)
                {
                    self.say(at, who, &words);
                }
            }
            _ => {}
        }
    }

    /// Adds a line to the conversation. A queued message carries the time it
    /// was sent, but belongs where the agent got to read it, so no line is
    /// earlier than the one before.
    fn say(&mut self, at: i64, who: Speaker, words: &str) {
        let at = self.lines.last().map_or(at, |line| at.max(line.at));
        let repeated = self
            .lines
            .last()
            .is_some_and(|line| line.who == who && who == Speaker::Agent && *line.text == *words);
        // Whatever is said or done next, it got going again. A note can be
        // about something else.
        if who != Speaker::Note {
            self.halt = None;
        }
        if !words.is_empty() && !repeated {
            Arc::make_mut(&mut self.lines).push(Line {
                at,
                who,
                text: words.into(),
            });
        }
    }

    /// Records what the agent said in words.
    fn read_words(&mut self, entry: &Value, at: i64) {
        let blocks = entry.pointer("/message/content").and_then(Value::as_array);
        for block in blocks.into_iter().flatten() {
            if text(block, "type") == Some("text")
                && let Some(words) = text(block, "text")
            {
                self.say(at, Speaker::Agent, words.trim());
            }
        }
    }

    /// Records what cut a turn short. Claude Code writes it down as if the
    /// agent had said it, which would make it look like the outcome.
    fn read_halt(&mut self, entry: &Value, at: i64) {
        let why = entry.pointer("/message/content/0/text");
        let why = short(why.and_then(Value::as_str).unwrap_or_default(), HALT_LIMIT);
        self.say(at, Speaker::Note, &why);
        let lifts = entry.pointer("/quotaLimits/resetsAt");
        self.halt = Some(Halt {
            why: why.into(),
            lifts: lifts.and_then(Value::as_i64).map(|seconds| seconds * 1000),
        });
    }

    /// Records what the person chose when asked.
    fn read_answers(&mut self, entry: &Value, at: i64) {
        let answers = entry
            .pointer("/toolUseResult/answers")
            .and_then(Value::as_object);
        for (question, answer) in answers.into_iter().flatten() {
            if let Some(answer) = answer.as_str() {
                self.say(at, Speaker::Answer, &format!("{question} {answer}"));
            }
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
            let step = describe(tool, input);
            let questions = input.get("questions").and_then(Value::as_array);
            if tool == "AskUserQuestion" {
                for question in questions.into_iter().flatten() {
                    let words = text(question, "question").unwrap_or_default();
                    self.say(at, Speaker::Question, words);
                }
            } else {
                self.say(at, Speaker::Step, &step);
            }
            self.plan.apply(tool, input);
            self.doing = Some(step);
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
    use crate::activity::{Kind, Speaker, Via};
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
    fn the_conversation_is_the_persons_words_and_the_agents() {
        let user = |content: Value, extra: Value| {
            let mut entry = json!({
                "type": "user", "timestamp": "2026-12-01T10:00:00Z", "cwd": ROOT,
                "message": {"role": "user", "content": content}
            });
            if let (Some(entry), Some(extra)) = (entry.as_object_mut(), extra.as_object()) {
                entry.extend(extra.clone());
            }
            entry
        };
        let reply = json!({
            "type": "assistant", "timestamp": "2026-12-01T10:00:01Z", "cwd": ROOT,
            "message": {"content": [{"type": "text", "text": "Done."}]}
        });
        let read = read(&[
            user(
                json!("Fix it <system-reminder>secret</system-reminder>"),
                json!({}),
            ),
            user(json!("skill body"), json!({"isMeta": true})),
            user(json!("the story so far"), json!({"isCompactSummary": true})),
            call(
                "q",
                "AskUserQuestion",
                &json!({"questions": [{"question": "Which one?"}]}),
            ),
            result(&json!({"answers": {"Which one?": "The first"}})),
            reply.clone(),
            reply,
            user(
                json!("<task-notification><summary>Build ended</summary></task-notification>"),
                json!({"origin": {"kind": "task-notification"}}),
            ),
            user(
                json!("<command-name>/review</command-name><command-args>now</command-args>"),
                json!({}),
            ),
        ]);
        let lines: Vec<_> = read
            .lines
            .iter()
            .map(|line| (line.who, line.text.as_ref()))
            .collect();
        assert_eq!(
            lines,
            [
                (Speaker::You, "Fix it"),
                (Speaker::Question, "Which one?"),
                (Speaker::Answer, "Which one? The first"),
                (Speaker::Agent, "Done."),
                (Speaker::Note, "Build ended"),
                (Speaker::You, "/review now"),
            ],
            "nothing put in the person's mouth, and no repeats"
        );
    }

    #[test]
    fn a_turn_cut_short_is_told_from_one_that_ended() {
        let assistant = |text: &str, extra: Value| {
            let mut entry = json!({
                "type": "assistant", "timestamp": "2026-12-01T10:00:00Z", "cwd": ROOT,
                "message": {"content": [{"type": "text", "text": text}]}
            });
            if let (Some(entry), Some(extra)) = (entry.as_object_mut(), extra.as_object()) {
                entry.extend(extra.clone());
            }
            entry
        };
        let limit = assistant(
            "You've hit your session limit",
            json!({
                "isApiErrorMessage": true, "error": "rate_limit",
                "quotaLimits": {"resetsAt": 1_790_751_000}
            }),
        );
        let halted = read(&[assistant("Half way.", json!({})), limit.clone()]);
        let halt = halted.halt.as_ref();
        assert_eq!(
            halt.map(|halt| (halt.why.as_ref(), halt.lifts)),
            Some(("You've hit your session limit", Some(1_790_751_000_000))),
            "why, and until when"
        );
        assert_eq!(
            halted.lines.last().map(|line| line.who),
            Some(Speaker::Note),
            "not the agent's own words"
        );
        let carried_on = read(&[limit, assistant("Done.", json!({}))]);
        assert_eq!(carried_on.halt, None, "over once it gets going again");
    }

    #[test]
    fn a_message_sent_while_it_works_is_heard_where_it_was_read() {
        let queued = |prompt: Value, extra: Value| {
            let mut attachment = json!({"type": "queued_command", "prompt": prompt});
            if let (Some(all), Some(extra)) = (attachment.as_object_mut(), extra.as_object()) {
                all.extend(extra.clone());
            }
            json!({
                "type": "attachment", "timestamp": "2026-12-01T09:59:00Z", "cwd": ROOT,
                "attachment": attachment
            })
        };
        let read = read(&[
            json!({
                "type": "assistant", "timestamp": "2026-12-01T10:00:00Z", "cwd": ROOT,
                "message": {"content": [{"type": "text", "text": "Looking."}]}
            }),
            queued(json!("Also this"), json!({"origin": {"kind": "human"}})),
            queued(json!([{"type": "text", "text": "And that"}]), json!({})),
            queued(json!("not a person"), json!({"isMeta": true})),
            queued(
                json!("wrapped"),
                json!({"isMeta": true, "origin": {"kind": "peer", "body": "hello"}}),
            ),
            queued(
                json!("<task-notification><summary>Build ended</summary></task-notification>"),
                json!({"commandMode": "task-notification"}),
            ),
        ]);
        let lines: Vec<_> = read
            .lines
            .iter()
            .map(|line| (line.who, line.text.as_ref()))
            .collect();
        assert_eq!(
            lines,
            [
                (Speaker::Agent, "Looking."),
                (Speaker::You, "Also this"),
                (Speaker::You, "And that"),
                (Speaker::Note, "Message from another session: hello"),
                (Speaker::Note, "Build ended"),
            ],
            "queued messages are part of the conversation"
        );
        assert!(
            read.lines.is_sorted_by_key(|line| line.at),
            "lines keep to the order they were read in"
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
