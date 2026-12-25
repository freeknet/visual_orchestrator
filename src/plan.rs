// ============================================================================
// Module:       plan
// Description:  The list of steps an agent keeps for itself, from the tool
//               calls that change it.
//
// Dependencies: serde_json
// ============================================================================

//! An agent's own plan.
//!
//! Claude Code agents keep a task list with a tool, and which tool depends
//! on where they run: one that sends the whole list each time (`TodoWrite`,
//! `update_plan`), or a pair that adds and updates one task (`TaskCreate`,
//! `TaskUpdate`). All come down to steps that are waiting, under way or done,
//! which is the shortest true answer to "how far along is it?".

use serde_json::Value;

/// Where a step stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// Not begun.
    Pending,
    /// Under way.
    Active,
    /// Finished.
    Done,
}

/// One step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// What it is.
    pub text: String,
    /// Where it stands.
    pub progress: Progress,
}

/// The steps, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Each step; `None` where one was deleted, so later ones keep their
    /// numbers.
    steps: Vec<Option<Step>>,
}

/// The word a tool uses for a step's progress.
fn progress(value: &Value) -> Progress {
    match value.get("status").and_then(Value::as_str) {
        Some("completed") => Progress::Done,
        Some("in_progress") => Progress::Active,
        _ => Progress::Pending,
    }
}

impl Plan {
    /// Takes in one tool call, if it changes the plan.
    pub fn apply(&mut self, tool: &str, input: &Value) {
        match tool.rsplit("__").next().unwrap_or(tool) {
            "TodoWrite" => self.replace(input.get("todos")),
            "update_plan" => {
                if input.get("items").is_some() {
                    self.replace(input.get("items"));
                } else if input.get("advance").and_then(Value::as_bool) == Some(true) {
                    self.advance();
                } else {
                    let done = input.get("done").and_then(Value::as_array);
                    for number in done.into_iter().flatten() {
                        self.set(number.as_u64(), Progress::Done);
                    }
                    self.set(input.get("start").and_then(Value::as_u64), Progress::Active);
                }
            }
            "TaskCreate" => self.steps.push(Some(Step {
                text: input
                    .get("subject")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                progress: Progress::Pending,
            })),
            "TaskUpdate" => {
                let number = input
                    .get("taskId")
                    .and_then(Value::as_str)
                    .and_then(|id| id.parse().ok());
                if input.get("status").and_then(Value::as_str) == Some("deleted") {
                    if let Some(step) = self.slot(number) {
                        *step = None;
                    }
                } else if input.get("status").is_some() {
                    self.set(number, progress(input));
                }
            }
            _ => {}
        }
    }

    /// Takes a whole new list.
    fn replace(&mut self, items: Option<&Value>) {
        self.steps = items
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| {
                Some(Some(Step {
                    text: item.get("content")?.as_str()?.to_owned(),
                    progress: progress(item),
                }))
            })
            .collect();
    }

    /// Finishes the step under way and starts the next.
    fn advance(&mut self) {
        for step in self.steps.iter_mut().flatten() {
            if step.progress == Progress::Active {
                step.progress = Progress::Done;
            }
        }
        if let Some(step) = self
            .steps
            .iter_mut()
            .flatten()
            .find(|step| step.progress == Progress::Pending)
        {
            step.progress = Progress::Active;
        }
    }

    /// The place of step `number`, counted from 1.
    fn slot(&mut self, number: Option<u64>) -> Option<&mut Option<Step>> {
        let index = usize::try_from(number?.checked_sub(1)?).ok()?;
        self.steps.get_mut(index)
    }

    /// Moves step `number` on.
    fn set(&mut self, number: Option<u64>, progress: Progress) {
        if let Some(Some(step)) = self.slot(number) {
            step.progress = progress;
        }
    }

    /// The steps, in order.
    pub fn steps(&self) -> impl Iterator<Item = &Step> {
        self.steps.iter().flatten()
    }

    /// How many are done, and how many there are.
    #[must_use]
    pub fn count(&self) -> (usize, usize) {
        let done = self.steps().filter(|step| step.progress == Progress::Done);
        (done.count(), self.steps().count())
    }

    /// The step under way.
    #[must_use]
    pub fn now(&self) -> Option<&str> {
        self.steps()
            .find(|step| step.progress == Progress::Active)
            .map(|step| step.text.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::Plan;
    use serde_json::json;

    #[test]
    fn a_whole_list_is_replaced_and_advanced() {
        let mut plan = Plan::default();
        plan.apply(
            "mcp__app__update_plan",
            &json!({"items": [
                {"content": "Read", "status": "in_progress"},
                {"content": "Write", "status": "pending"},
                {"content": "Test", "status": "pending"}
            ]}),
        );
        plan.apply("mcp__app__update_plan", &json!({"advance": true}));
        assert_eq!(plan.count(), (1, 3), "the first is done");
        assert_eq!(plan.now(), Some("Write"), "the second is under way");
        plan.apply("mcp__app__update_plan", &json!({"done": [2], "start": 3}));
        assert_eq!(
            (plan.count(), plan.now()),
            ((2, 3), Some("Test")),
            "by number"
        );
        plan.apply("TodoWrite", &json!({"todos": []}));
        assert_eq!(plan.count(), (0, 0), "an empty list is no plan");
    }

    #[test]
    fn single_tasks_keep_their_numbers_when_one_goes() {
        let mut plan = Plan::default();
        for subject in ["One", "Two", "Three"] {
            plan.apply("TaskCreate", &json!({"subject": subject}));
        }
        plan.apply("TaskUpdate", &json!({"taskId": "1", "status": "deleted"}));
        plan.apply(
            "TaskUpdate",
            &json!({"taskId": "3", "status": "in_progress"}),
        );
        plan.apply("TaskUpdate", &json!({"taskId": "9", "status": "completed"}));
        assert_eq!(
            (plan.count(), plan.now()),
            ((0, 2), Some("Three")),
            "numbered"
        );
    }
}
