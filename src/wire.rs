// ============================================================================
// Module:       wire
// Description:  What is said to a running Claude Code process, and what it
//               says back.
//
// Dependencies: serde_json
// ============================================================================

//! Claude Code's streaming protocol, as data.
//!
//! `claude -p --input-format stream-json --output-format stream-json` reads
//! and writes one JSON object a line. This is what the Claude Agent SDK
//! speaks; the shapes here follow its published source. Only what the app
//! acts on is read: the conversation itself comes from the transcript, as it
//! does for every other session, so there is one account of it and not two.

use serde_json::{Value, json};

/// The tool with which an agent asks you to choose.
const ASK: &str = "AskUserQuestion";

/// The tool with which an agent asks you to approve its plan.
const PLAN: &str = "ExitPlanMode";

/// Longest title of a request, in characters.
const TITLE: usize = 120;

/// One thing a process said.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// It wants a permission or an answer.
    Ask(Ask),
    /// It no longer wants the one with this id.
    Withdrawn(String),
    /// A turn ended.
    Result {
        /// What went wrong, if something did.
        error: Option<String>,
        /// What the session has cost so far, in US dollars.
        cost: f64,
    },
    /// Nothing is left running, in the background either.
    Idle,
}

/// A permission or an answer an agent is waiting for.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    /// What the reply has to name.
    pub id: String,
    /// The tool it wants to use.
    pub tool: String,
    /// What it wants to use it on.
    input: Value,
    /// Rules that would stop it asking again.
    suggestions: Vec<Value>,
}

/// One question of an [`Ask`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    /// The question.
    pub text: String,
    /// What can be chosen: a label, and what it means.
    pub options: Vec<(String, String)>,
    /// Whether more than one can be.
    pub several: bool,
}

/// The string at `key` in `value`.
fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

impl Ask {
    /// The questions it asks, if it is that kind of request.
    #[must_use]
    pub fn questions(&self) -> Vec<Question> {
        if self.tool != ASK {
            return Vec::new();
        }
        let list = |value: &Value, key: &str| {
            value
                .get(key)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        list(&self.input, "questions")
            .iter()
            .filter_map(|question| {
                Some(Question {
                    text: text(question, "question")?.to_owned(),
                    options: list(question, "options")
                        .iter()
                        .filter_map(|option| {
                            let meaning = text(option, "description").unwrap_or_default();
                            Some((text(option, "label")?.to_owned(), meaning.to_owned()))
                        })
                        .collect(),
                    several: question.get("multiSelect").and_then(Value::as_bool) == Some(true),
                })
            })
            .collect()
    }

    /// Whether it asks for its plan to be approved.
    #[must_use]
    pub fn is_plan(&self) -> bool {
        self.tool == PLAN
    }

    /// What it wants, in a line.
    #[must_use]
    pub fn title(&self) -> String {
        if let Some(question) = self.questions().first() {
            return question.text.clone();
        }
        if self.is_plan() {
            return "Approve its plan".to_owned();
        }
        let what = text(&self.input, "description")
            .or_else(|| {
                // The whole path would lose its end, which says the most.
                let path = text(&self.input, "file_path")?;
                path.rsplit(['/', '\\']).next()
            })
            .or_else(|| text(&self.input, "command"))
            .or_else(|| text(&self.input, "url"))
            .unwrap_or_default();
        let tool = self.tool.rsplit("__").next().unwrap_or(&self.tool);
        let line: String = format!("{tool}: {what}").chars().take(TITLE).collect();
        line.trim_end_matches([' ', ':']).to_owned()
    }

    /// Everything it would do, word for word: what is approved has to be
    /// what was read.
    #[must_use]
    pub fn detail(&self) -> String {
        if self.is_plan()
            && let Some(plan) = text(&self.input, "plan")
        {
            return plan.to_owned();
        }
        let Some(fields) = self.input.as_object() else {
            return self.input.to_string();
        };
        let mut lines = Vec::new();
        for (name, value) in fields {
            let value = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            if value.contains('\n') {
                lines.push(format!("{name}:\n{value}"));
            } else {
                lines.push(format!("{name}: {value}"));
            }
        }
        lines.join("\n")
    }

    /// Which of the suggestions are taken up when it is not to ask again.
    ///
    /// Claude Code sends all that would help, and for a plain `mkdir` that
    /// includes letting it make every edit. So a rule about this very thing
    /// is all that is taken where there is one, and the wider permission
    /// only where nothing narrower is offered.
    fn lasting(&self) -> Vec<&Value> {
        let of = |kind: &str, key: &str, value: &str| -> Vec<&Value> {
            self.suggestions
                .iter()
                .filter(|it| text(it, "type") == Some(kind) && text(it, key) == Some(value))
                .collect()
        };
        let rules = of("addRules", "behavior", "allow");
        if rules.is_empty() {
            of("setMode", "mode", "acceptEdits")
        } else {
            rules
        }
    }

    /// What it would no longer ask about in this session if it were told
    /// so; `None` when that is not on offer.
    #[must_use]
    pub fn covers(&self) -> Option<String> {
        let lasting = self.lasting();
        let rules: Vec<String> = lasting
            .iter()
            .filter_map(|it| it.get("rules").and_then(Value::as_array))
            .flatten()
            .map(|rule| {
                let tool = text(rule, "toolName").unwrap_or("?");
                text(rule, "ruleContent")
                    .map_or_else(|| format!("any {tool}"), |what| format!("{tool}: {what}"))
            })
            .collect();
        if lasting.is_empty() {
            None
        } else if rules.is_empty() {
            Some("every edit in its folder".to_owned())
        } else {
            Some(rules.join(", "))
        }
    }

    /// The reply that lets it go ahead. With `remember`, it does not ask
    /// again for what it [covers](Self::covers) in this session; nothing is written to its
    /// settings.
    #[must_use]
    pub fn allow(&self, remember: bool) -> Value {
        let mut answer = json!({"behavior": "allow", "updatedInput": self.input});
        if remember && let Some(answer) = answer.as_object_mut() {
            let rules: Vec<Value> = self
                .lasting()
                .into_iter()
                .cloned()
                .map(|mut rule| {
                    if let Some(rule) = rule.as_object_mut() {
                        rule.insert("destination".to_owned(), json!("session"));
                    }
                    rule
                })
                .collect();
            answer.insert("updatedPermissions".to_owned(), Value::Array(rules));
        }
        self.reply(&answer)
    }

    /// The reply that refuses it, and says why.
    #[must_use]
    pub fn deny(&self, why: &str) -> Value {
        let why = if why.trim().is_empty() {
            "The user said no."
        } else {
            why
        };
        self.reply(&json!({"behavior": "deny", "message": why}))
    }

    /// The reply that answers its questions, in their order.
    #[must_use]
    pub fn answer(&self, answers: &[String]) -> Value {
        let answers: serde_json::Map<String, Value> = self
            .questions()
            .into_iter()
            .zip(answers)
            .map(|(question, answer)| (question.text, json!(answer)))
            .collect();
        let mut input = self.input.clone();
        if let Some(input) = input.as_object_mut() {
            input.insert("answers".to_owned(), Value::Object(answers));
        }
        self.reply(&json!({"behavior": "allow", "updatedInput": input}))
    }

    /// Wraps an answer to this request.
    fn reply(&self, answer: &Value) -> Value {
        json!({
            "type": "control_response",
            "response": {"subtype": "success", "request_id": self.id, "response": answer}
        })
    }
}

/// A prompt.
#[must_use]
pub fn prompt(text: &str) -> Value {
    json!({"type": "user", "message": {"role": "user", "content": text}})
}

/// The request to stop what it is doing.
#[must_use]
pub fn interrupt() -> Value {
    json!({
        "type": "control_request", "request_id": "interrupt",
        "request": {"subtype": "interrupt"}
    })
}

/// What `line` says, if it is something the app acts on.
#[must_use]
pub fn read(line: &str) -> Option<Event> {
    let said: Value = serde_json::from_str(line).ok()?;
    match text(&said, "type")? {
        "control_request" => {
            let request = said.get("request")?;
            if text(request, "subtype") != Some("can_use_tool") {
                return None;
            }
            Some(Event::Ask(Ask {
                id: text(&said, "request_id")?.to_owned(),
                tool: text(request, "tool_name")?.to_owned(),
                input: request.get("input")?.clone(),
                suggestions: request
                    .get("permission_suggestions")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
            }))
        }
        "control_cancel_request" => Some(Event::Withdrawn(text(&said, "request_id")?.to_owned())),
        "result" => {
            let failed = said.get("is_error").and_then(Value::as_bool) == Some(true);
            let why = || {
                text(&said, "result")
                    .or_else(|| text(&said, "subtype"))
                    .unwrap_or("It failed without saying why")
                    .to_owned()
            };
            Some(Event::Result {
                error: failed.then(why),
                cost: said
                    .get("total_cost_usd")
                    .and_then(Value::as_f64)
                    .unwrap_or_default(),
            })
        }
        "system" => (text(&said, "subtype") == Some("session_state_changed")
            && text(&said, "state") == Some("idle"))
        .then_some(Event::Idle),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Ask, Event, read};
    use serde_json::{Value, json};

    /// A request to use `tool` on `input`.
    fn ask(tool: &str, input: &Value) -> anyhow::Result<Ask> {
        let line = json!({
            "type": "control_request", "request_id": "r1",
            "request": {
                "subtype": "can_use_tool", "tool_name": tool, "input": input,
                "permission_suggestions": [{
                    "type": "addRules", "behavior": "allow", "destination": "localSettings",
                    "rules": [{"toolName": tool}]
                }]
            }
        });
        match read(&line.to_string()) {
            Some(Event::Ask(ask)) => Ok(ask),
            other => anyhow::bail!("not a request: {other:?}"),
        }
    }

    #[test]
    fn allowing_sends_back_what_was_asked_and_touches_no_settings() -> anyhow::Result<()> {
        let input = json!({"command": "cargo test", "description": "Run the tests"});
        let ask = ask("Bash", &input)?;
        assert_eq!(ask.title(), "Bash: Run the tests", "in words");
        assert!(ask.detail().contains("cargo test"), "and in full");
        let path = r"C:\a\long\way\down\greeting.txt";
        let write = self::ask("Write", &json!({"file_path": path, "content": "hi"}))?;
        assert_eq!(write.title(), "Write: greeting.txt", "the file by name");
        assert!(write.detail().contains(path), "and where it is");
        let once = ask.allow(false);
        assert_eq!(
            once.pointer("/response/request_id"),
            Some(&json!("r1")),
            "named"
        );
        assert_eq!(
            once.pointer("/response/response/updatedInput"),
            Some(&input),
            "unchanged"
        );
        assert!(
            once.pointer("/response/response/updatedPermissions")
                .is_none(),
            "once is once"
        );
        assert_eq!(
            ask.allow(true)
                .pointer("/response/response/updatedPermissions/0/destination"),
            Some(&json!("session")),
            "not written to the repository's settings"
        );
        Ok(())
    }

    #[test]
    fn not_asking_again_covers_no_more_than_it_says() -> anyhow::Result<()> {
        // As Claude Code 2.1.319 sends them for `mkdir one`.
        let rule = json!({
            "type": "addRules", "behavior": "allow", "destination": "localSettings",
            "rules": [{"toolName": "Bash", "ruleContent": "mkdir one *"}]
        });
        let edits = json!({"type": "setMode", "mode": "acceptEdits", "destination": "session"});
        let folder = json!({
            "type": "addDirectories", "directories": ["/work"], "destination": "session"
        });
        let mut ask = ask("Bash", &json!({"command": "mkdir one"}))?;
        let taken = |ask: &Ask| {
            let path = "/response/response/updatedPermissions";
            let all = ask
                .allow(true)
                .pointer(path)
                .and_then(Value::as_array)
                .cloned();
            all.unwrap_or_default()
        };
        ask.suggestions = vec![rule, folder.clone(), edits.clone()];
        assert_eq!(ask.covers().as_deref(), Some("Bash: mkdir one *"), "said");
        assert_eq!(taken(&ask).len(), 1, "a command does not open up editing");
        ask.suggestions = vec![folder.clone(), edits.clone()];
        assert_eq!(
            ask.covers().as_deref(),
            Some("every edit in its folder"),
            "the wider one is named for what it is"
        );
        assert_eq!(taken(&ask), [edits], "and is all that is taken");
        ask.suggestions = vec![folder];
        assert_eq!(ask.covers(), None, "nothing to offer");
        Ok(())
    }

    #[test]
    fn answers_go_back_under_their_questions() -> anyhow::Result<()> {
        let ask = ask(
            "AskUserQuestion",
            &json!({"questions": [
                {"question": "Which?", "multiSelect": false,
                 "options": [{"label": "Red", "description": "warm"}, {"label": "Blue"}]}
            ]}),
        )?;
        let questions = ask.questions();
        assert_eq!(
            questions.first().map(|q| (q.options.len(), q.several)),
            Some((2, false)),
            "read"
        );
        let reply = ask.answer(&["Blue".to_owned()]);
        assert_eq!(
            reply.pointer("/response/response/updatedInput/answers/Which?"),
            Some(&json!("Blue")),
            "answered"
        );
        assert!(
            reply
                .pointer("/response/response/updatedInput/questions")
                .is_some(),
            "with the questions, which Claude Code requires"
        );
        Ok(())
    }

    #[test]
    fn a_failed_turn_says_why_and_the_rest_is_ignored() {
        let failed =
            r#"{"type":"result","is_error":true,"result":"Not signed in","total_cost_usd":0}"#;
        assert_eq!(
            read(failed),
            Some(Event::Result {
                error: Some("Not signed in".to_owned()),
                cost: 0.0
            }),
            "why"
        );
        let idle = r#"{"type":"system","subtype":"session_state_changed","state":"idle"}"#;
        assert_eq!(read(idle), Some(Event::Idle), "idle");
        for other in ["", "{", r#"{"type":"assistant"}"#, r#"{"type":"system"}"#] {
            assert_eq!(read(other), None, "{other}");
        }
    }
}
