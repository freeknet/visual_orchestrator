// ============================================================================
// Module:       digest
// Description:  A conversation in short: what was asked, what came of it, and
//               what was left open.
//
// Dependencies: std only; crate::{activity, feed}
// ============================================================================

//! Conversations, digested.
//!
//! A session's transcript is mostly the work between two things worth
//! reading: what you asked, and where the agent ended up. A [`Turn`] is that
//! pair, with the work between them as numbers. It is worked out from the
//! agent's own words, never written by another model, so it cannot say
//! something that did not happen.
//!
//! [`open_question`] finds the thing most easily lost: a session that ended
//! by asking you something nobody answered.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use crate::activity::{Agent, Kind, Line, Speaker, Touch};
use crate::feed::Snapshot;

/// Longest gist, in characters.
const GIST: usize = 160;

/// The most search results given.
const HITS: usize = 60;

/// One prompt and everything until the next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    /// When it was asked, Unix milliseconds.
    pub at: i64,
    /// When the last thing in it happened.
    pub until: i64,
    /// What was asked. `None` for work that no prompt began.
    pub asked: Option<Arc<str>>,
    /// The turn's lines: indices into the conversation.
    pub lines: Range<usize>,
    /// The last thing the agent said.
    pub outcome: Option<Arc<str>>,
    /// What you were asked and chose.
    pub choices: Vec<Arc<str>>,
    /// Tool calls made.
    pub steps: usize,
    /// Files changed, by the agent and its subagents.
    pub files: usize,
    /// Lines added.
    pub added: u32,
    /// Lines removed.
    pub removed: u32,
}

/// `agent`'s conversation as turns, oldest first. `touches` are those of its
/// session, oldest first.
pub fn turns<'a>(agent: &Agent, touches: impl Iterator<Item = &'a Touch>) -> Vec<Turn> {
    let lines = &agent.talk.lines;
    let mut turns: Vec<Turn> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let asked = line.who == Speaker::You;
        if asked || turns.is_empty() {
            turns.push(Turn {
                at: line.at,
                until: line.at,
                asked: asked.then(|| Arc::clone(&line.text)),
                lines: index..index,
                outcome: None,
                choices: Vec::new(),
                steps: 0,
                files: 0,
                added: 0,
                removed: 0,
            });
        }
        let Some(turn) = turns.last_mut() else {
            continue;
        };
        turn.until = turn.until.max(line.at);
        turn.lines.end = index + 1;
        match line.who {
            Speaker::Agent => turn.outcome = Some(Arc::clone(&line.text)),
            Speaker::Answer => turn.choices.push(Arc::clone(&line.text)),
            Speaker::Step => turn.steps += 1,
            Speaker::You | Speaker::Question | Speaker::Note => {}
        }
    }
    let mut changed: Vec<HashSet<&str>> = vec![HashSet::new(); turns.len()];
    for touch in touches.filter(|touch| touch.kind == Kind::Edit) {
        // The turn under way when it happened.
        let after = turns.partition_point(|turn| turn.at <= touch.at);
        let index = after.saturating_sub(1);
        if let (Some(turn), Some(files)) = (turns.get_mut(index), changed.get_mut(index)) {
            files.insert(&touch.path);
            turn.added = turn.added.saturating_add(touch.added);
            turn.removed = turn.removed.saturating_add(touch.removed);
        }
    }
    for (turn, files) in turns.iter_mut().zip(changed) {
        turn.files = files.len();
    }
    turns
}

/// `line` with each `[words](address)` as its words.
fn unlinked(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some((words, after)) = rest.split_once("](") {
        let (Some((before, words)), Some((_, after))) =
            (words.rsplit_once('['), after.split_once(')'))
        else {
            // Brackets that are not a link.
            break;
        };
        out.push_str(before);
        out.push_str(words);
        rest = after;
    }
    out.push_str(rest);
    out
}

/// `text` as plain words: Markdown's marks are noise where nothing renders
/// them.
#[must_use]
pub fn plain(text: &str) -> String {
    let mut lines = Vec::new();
    for line in text.lines() {
        let line = line.trim_end();
        if line.starts_with("```") {
            continue;
        }
        let headless = line.trim_start_matches('#');
        let line = if headless.len() < line.len() && headless.starts_with(' ') {
            headless.trim_start()
        } else {
            line
        };
        let line = match line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            Some(item) => format!("• {item}"),
            None => line.to_owned(),
        };
        let line = match line.strip_prefix('|') {
            // The rule under a table's head says nothing.
            Some(rule) if rule.chars().all(|c| "|-: ".contains(c)) => continue,
            Some(cells) => {
                let cells = cells.trim_end().trim_end_matches('|').split('|');
                cells.map(str::trim).collect::<Vec<_>>().join(" · ")
            }
            None => line,
        };
        lines.push(unlinked(&line.replace("**", "").replace('`', "")));
    }
    lines.join("\n").trim().to_owned()
}

/// `text` cut to `limit` characters.
fn cut(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut short: String = text.chars().take(limit.saturating_sub(1)).collect();
    short.push('…');
    short
}

/// How `text` begins, on one line.
#[must_use]
pub fn gist(text: &str) -> String {
    let plain = plain(text);
    let words: Vec<&str> = plain.split_whitespace().take(GIST).collect();
    cut(&words.join(" "), GIST)
}

/// The question `agent` left with you, if the last thing it did was ask one.
#[must_use]
pub fn open_question(agent: &Agent) -> Option<String> {
    let last = agent
        .talk
        .lines
        .iter()
        .rev()
        .find(|line| line.who != Speaker::Note)?;
    match last.who {
        Speaker::Question => Some(cut(&last.text, GIST)),
        Speaker::Agent => {
            let plain = plain(&last.text);
            let end = plain.lines().rev().find(|line| !line.trim().is_empty())?;
            let asks = end.trim().trim_end_matches(['*', '_', ')', '"']);
            if !asks.ends_with('?') {
                return None;
            }
            // Only the asking sentence: what leads up to it, and the options
            // after it, are in the thread.
            let ends = |(at, mark): &(usize, char)| {
                let rest = asks.get(at + 1..).unwrap_or_default();
                matches!(mark, '.' | '!' | '?') && (rest.is_empty() || rest.starts_with(' '))
            };
            let mut from = 0;
            for (at, mark) in asks.char_indices().filter(ends) {
                if mark == '?' {
                    return Some(cut(asks.get(from..=at)?.trim(), GIST));
                }
                from = at + 1;
            }
            None
        }
        Speaker::You | Speaker::Answer | Speaker::Step | Speaker::Note => None,
    }
}

/// The whole conversation as a note to paste into another one.
#[must_use]
pub fn brief(agent: &Agent, turns: &[Turn]) -> String {
    let mut out = format!("# {}\n", agent.name);
    for turn in turns {
        if let Some(asked) = &turn.asked {
            out.push_str(&format!("\n## Asked\n\n{asked}\n"));
        }
        for choice in &turn.choices {
            out.push_str(&format!("\n- Chosen: {choice}"));
        }
        if let Some(outcome) = &turn.outcome {
            out.push_str(&format!("\n### Outcome\n\n{outcome}\n"));
        }
        if turn.files > 0 {
            out.push_str(&format!(
                "\n{} files changed, +{} -{}\n",
                turn.files, turn.added, turn.removed
            ));
        }
    }
    out
}

/// Somewhere a search found its words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// The session.
    pub session: Arc<str>,
    /// When it was said, Unix milliseconds.
    pub at: i64,
    /// The words around it.
    pub excerpt: String,
}

/// Where `text` says `query` (lowercase), with some of what surrounds it.
fn excerpt(text: &str, query: &str) -> Option<String> {
    /// Characters kept before the match.
    const BEFORE: usize = 40;
    let line = text
        .lines()
        .find(|line| line.to_lowercase().contains(query))?;
    let lower = line.to_lowercase();
    let at = lower.get(..lower.find(query)?)?.chars().count();
    let from = at.saturating_sub(BEFORE);
    let tail: String = line.chars().skip(from).collect();
    let head = if from > 0 { "…" } else { "" };
    Some(cut(&plain(&format!("{head}{tail}")), GIST))
}

/// Every session that says `query`, latest first: one hit each, the last
/// time it was said. Tool calls are not searched, since they are not what
/// anybody remembers a conversation by.
#[must_use]
pub fn find(snapshot: &Snapshot, query: &str) -> Vec<Hit> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let said = |line: &&Line| line.who != Speaker::Step && line.who != Speaker::Note;
    snapshot
        .agents
        .iter()
        .filter(|agent| agent.is_session())
        .filter_map(|agent| {
            let named = || {
                excerpt(&agent.name, &query).map(|_| Hit {
                    session: Arc::clone(&agent.session),
                    at: agent.last,
                    excerpt: "In its name".to_owned(),
                })
            };
            agent
                .talk
                .lines
                .iter()
                .rev()
                .filter(said)
                .find_map(|line| {
                    Some(Hit {
                        session: Arc::clone(&agent.session),
                        at: line.at,
                        excerpt: excerpt(&line.text, &query)?,
                    })
                })
                .or_else(named)
        })
        .take(HITS)
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{brief, find, gist, open_question, plain, turns};
    use crate::activity::{Agent, Kind, Line, Speaker, State, Talk, Target, Touch, Via};
    use crate::feed::Snapshot;
    use std::sync::Arc;

    /// A session that said `lines`, one a second from 1000.
    pub(crate) fn talker(key: &str, lines: &[(Speaker, &str)]) -> Agent {
        let lines: Vec<Line> = lines
            .iter()
            .zip(1..)
            .map(|((who, text), at)| Line {
                at: at * 1000,
                who: *who,
                text: (*text).into(),
            })
            .collect();
        Agent {
            key: key.into(),
            session: key.into(),
            name: key.to_owned(),
            role: None,
            state: State::Ended,
            branch: None,
            prompt: None,
            doing: None,
            first: 1000,
            last: lines.last().map_or(1000, |line| line.at),
            calls: 0,
            talk: Talk {
                lines: Arc::new(lines),
                ..Talk::default()
            },
        }
    }

    /// An edit by `agent` to `path` at `at`.
    pub(crate) fn edit(agent: &str, path: &str, at: i64) -> Touch {
        Touch {
            at,
            agent: agent.into(),
            path: path.into(),
            target: Target::File,
            kind: Kind::Edit,
            via: Via::Tool,
            added: 3,
            removed: 1,
            diff: Arc::new([]),
        }
    }

    #[test]
    fn a_turn_is_a_prompt_its_outcome_and_the_work_between() {
        let agent = talker(
            "s",
            &[
                (Speaker::You, "Fix the login"),
                (Speaker::Agent, "Looking."),
                (Speaker::Step, "Read login.rs"),
                (Speaker::Note, "A build ended"),
                (Speaker::Agent, "Fixed."),
                (Speaker::You, "And the logout"),
                (Speaker::Step, "Edit logout.rs"),
            ],
        );
        let touches = [
            edit("s", "a", 3500),
            edit("s", "a", 3600),
            edit("s", "b", 9000),
        ];
        let turns = turns(&agent, touches.iter());
        let said: Vec<_> = turns
            .iter()
            .map(|t| {
                (
                    t.asked.as_deref(),
                    t.outcome.as_deref(),
                    t.steps,
                    t.files,
                    t.added,
                )
            })
            .collect();
        assert_eq!(
            said,
            [
                (Some("Fix the login"), Some("Fixed."), 1, 1, 6),
                (Some("And the logout"), None, 1, 1, 3),
            ],
            "a note begins no turn, and each edit belongs to the turn it fell in"
        );
        let brief = brief(&agent, &turns);
        assert!(
            brief.contains("Fix the login") && brief.contains("Fixed."),
            "{brief}"
        );
    }

    #[test]
    fn a_question_left_hanging_is_found() {
        let ends = |who, text| open_question(&talker("s", &[(Speaker::You, "go"), (who, text)]));
        assert_eq!(
            ends(
                Speaker::Agent,
                "All done.\n\nI changed v1.2 only. **Want me to push it?**"
            ),
            Some("Want me to push it?".to_owned()),
            "just the question"
        );
        assert_eq!(
            ends(
                Speaker::Agent,
                "Two broke. Shall I fix them? That is one line: yes, or no?"
            ),
            Some("Shall I fix them?".to_owned()),
            "the question, not the options after it"
        );
        assert_eq!(
            ends(Speaker::Question, "Red or blue?"),
            Some("Red or blue?".to_owned()),
            "asked with the tool"
        );
        assert_eq!(
            ends(Speaker::Agent, "Why? Because. Done."),
            None,
            "answered itself"
        );
        assert_eq!(ends(Speaker::Step, "Read a?"), None, "still at work");
    }

    #[test]
    fn markdown_marks_are_dropped() {
        assert_eq!(
            plain("## Result\n- **one**\n```rust\nlet `x`;\n```"),
            "Result\n• one\nlet x;",
            "words stay"
        );
        assert_eq!(gist("\n\n# Title\nmore"), "Title more", "on one line");
        assert_eq!(
            plain("See [the PR](https://x.y/1) (new).\n| a | b |\n|---|---|\n| 1 | 2 |"),
            "See the PR (new).\na · b\n1 · 2",
            "links and tables"
        );
        assert_eq!(plain("#[test]"), "#[test]", "an attribute is not a heading");
    }

    #[test]
    fn a_search_finds_words_and_names_but_not_tool_calls() {
        let snapshot = Snapshot {
            agents: vec![
                talker("one", &[(Speaker::You, "Use the Retry budget here")]),
                talker("two", &[(Speaker::Step, "Read retry.rs")]),
                talker("retry", &[(Speaker::You, "hello")]),
            ],
            ..Snapshot::default()
        };
        let found: Vec<_> = find(&snapshot, "retry")
            .into_iter()
            .map(|hit| (hit.session.to_string(), hit.excerpt))
            .collect();
        assert_eq!(
            found,
            [
                ("one".to_owned(), "Use the Retry budget here".to_owned()),
                ("retry".to_owned(), "In its name".to_owned()),
            ],
            "whatever the case"
        );
        assert!(
            find(&snapshot, "  ").is_empty(),
            "nothing asked, nothing found"
        );
    }
}
