// ============================================================================
// Module:       gui::launch
// Description:  The form that starts a new agent, now or after another.
//
// Dependencies: egui, egui_material3; super::{desk, theme}, crate::crew
// ============================================================================

//! The form for a new piece of work.

use egui::{ScrollArea, Ui};
use egui_material3::tokens::{ColorRole, TypeRole};
use egui_material3::{
    MaterialButton, MaterialInput, MaterialSelect, MaterialSwitch, SegmentedButton,
};

use super::desk::{Act, Data};
use super::theme;
use crate::crew::{Begin, Member, Mode, Order, Place, new_session};
use crate::forge::Issue;
use crate::worktree;

/// The models offered, by the names Claude Code gives the latest of each.
const MODELS: [(&str, Option<&str>); 5] = [
    ("Your default model", None),
    ("Fable", Some("fable")),
    ("Opus", Some("opus")),
    ("Sonnet", Some("sonnet")),
    ("Haiku", Some("haiku")),
];

/// How many may work at once.
const AT_ONCE: [usize; 5] = [1, 2, 4, 8, 16];

/// Longest name made from a prompt, in characters.
const NAME: usize = 48;

/// What has been filled in.
#[derive(Clone, Debug)]
pub(crate) struct Form {
    /// What to do.
    prompt: String,
    /// What to call it; empty takes it from the prompt.
    name: String,
    /// Index into [`MODELS`].
    model: Option<usize>,
    /// Index into [`Mode::ALL`].
    mode: usize,
    /// Whether it gets a worktree.
    apart: bool,
    /// The session it waits for.
    after: Option<String>,
    /// The repository's issues, once asked for.
    pub(crate) issues: Issues,
}

/// The issues to choose from.
#[derive(Clone, Debug, Default)]
pub(crate) enum Issues {
    /// Not asked for.
    #[default]
    Unasked,
    /// On their way.
    Coming,
    /// Here, or why they are not.
    Here(Result<Vec<Issue>, String>),
}

impl Default for Form {
    fn default() -> Self {
        Self {
            prompt: String::new(),
            name: String::new(),
            model: Some(0),
            mode: 0,
            apart: true,
            after: None,
            issues: Issues::default(),
        }
    }
}

impl Form {
    /// The work it describes, in the repository of `data`.
    fn order(&self, data: &Data<'_>, first: Option<&Member>) -> Order {
        let session = new_session();
        let named = if self.name.trim().is_empty() {
            &self.prompt
        } else {
            &self.name
        };
        let line = named.trim().lines().next().unwrap_or_default();
        let name: String = line.chars().take(NAME).collect();
        let place = match first {
            // It is to see what the one before it did.
            Some(first) => first.order.place.clone(),
            None if self.apart => Place::Worktree(worktree::name(&name, &session)),
            None => Place::Here,
        };
        Order {
            session,
            name,
            prompt: self.prompt.trim().to_owned(),
            root: data.root().to_path_buf(),
            place,
            begin: Begin::Fresh,
            model: self
                .model
                .and_then(|index| MODELS.get(index))
                .and_then(|(_, model)| model.map(str::to_owned)),
            mode: Mode::ALL.get(self.mode).copied().unwrap_or_default(),
            after: first.map(|first| first.order.session.clone()),
            from: None,
        }
    }
}

/// What `mode` means, in a sentence.
fn meaning(mode: Mode) -> &'static str {
    match mode {
        Mode::Ask => "It looks around freely and asks you before it changes or runs anything.",
        Mode::Edit => "It edits files in its folder freely and asks before it runs commands.",
        Mode::Auto => "Claude Code's safety check decides what needs asking.",
        Mode::Plan => "It looks around, then shows you a plan to approve.",
    }
}

/// Draws the form; the work to take on, once it is sent.
pub(crate) fn show(ui: &mut Ui, data: &Data<'_>, form: &mut Form) -> Option<Act> {
    /// The form's widest: a line of text longer than this is hard to read.
    const WIDE: f32 = 720.0;
    let mut act = None;
    ScrollArea::vertical()
        .id_salt("form")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(WIDE));
            ui.spacing_mut().item_spacing.y = 12.0;
            let muted = ColorRole::OnSurfaceVariant;
            theme::label(
                ui,
                "New agent",
                TypeRole::HeadlineSmall,
                ColorRole::OnSurface,
            );
            let prompt = MaterialInput::outlined(&mut form.prompt)
                .id_salt("prompt")
                .label("What should it do?")
                .multiline(true)
                .min_lines(6)
                .width(ui.available_width());
            let typing = ui.add(prompt).has_focus();
            if issues(ui, form) {
                act = Some(Act::Issues);
            }
            ui.horizontal(|ui| {
                let half = (ui.available_width() - 12.0) / 2.0;
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.add(
                    MaterialInput::outlined(&mut form.name)
                        .id_salt("name")
                        .label("Name (optional)")
                        .width(half),
                );
                let mut model = MaterialSelect::new(&mut form.model)
                    .id_salt("model")
                    .label("Model")
                    .width(half);
                for (index, (name, _)) in MODELS.iter().enumerate() {
                    model = model.option(index, *name);
                }
                ui.add(model);
            });
            ui.add(
                SegmentedButton::single(&mut form.mode)
                    .id_salt("mode")
                    .label("What it may do without asking")
                    .segments(Mode::ALL.map(Mode::label)),
            );
            let mode = Mode::ALL.get(form.mode).copied().unwrap_or_default();
            theme::paragraph(ui, meaning(mode), TypeRole::BodySmall, muted, 2);

            let team: Vec<&Member> = data
                .crew
                .members()
                .iter()
                .filter(|member| member.order.root == data.root())
                .filter(|member| member.is_running() || member.is_waiting())
                .collect();
            let first = after(ui, form, &team);
            if first.is_none() {
                ui.add(
                    MaterialSwitch::new(&mut form.apart)
                        .text("Give it a checkout of its own, to merge when you are happy"),
                );
            } else {
                let text = "It works in the same folder as the one it waits for, so it sees \
                            what that one did.";
                theme::paragraph(ui, text, TypeRole::BodySmall, muted, 2);
            }

            let ready = !form.prompt.trim().is_empty();
            let command = egui::Modifiers::COMMAND;
            let keyed = typing && ui.input_mut(|i| i.consume_key(command, egui::Key::Enter));
            let start = MaterialButton::filled(if first.is_some() {
                "Add to the queue"
            } else {
                "Start"
            })
            .leading_icon("play_arrow")
            .enabled(ready);
            if (ui.add(start).clicked() || keyed) && ready {
                act = Some(Act::Launch(form.order(data, first)));
                form.prompt.clear();
                form.name.clear();
            }
            ui.add_space(12.0);
            if let Some(count) = at_once(ui, data) {
                act = Some(Act::AtOnce(count));
            }
        });
    act
}

/// The issues, one of which can be the work; whether to fetch them.
fn issues(ui: &mut Ui, form: &mut Form) -> bool {
    let mut fetch = false;
    let mut taken = None;
    let muted = ColorRole::OnSurfaceVariant;
    match &form.issues {
        Issues::Unasked => {
            let ask =
                MaterialButton::text("Take it from a GitHub issue").leading_icon("bug_report");
            fetch = ui.add(ask).clicked();
        }
        Issues::Coming => {
            theme::label(ui, "Asking GitHub", TypeRole::BodySmall, muted);
        }
        Issues::Here(Err(why)) => {
            theme::paragraph(ui, why, TypeRole::BodySmall, ColorRole::Error, 3);
            fetch = ui.add(MaterialButton::text("Try again")).clicked();
        }
        Issues::Here(Ok(list)) if list.is_empty() => {
            theme::label(ui, "No open issues", TypeRole::BodySmall, muted);
        }
        Issues::Here(Ok(list)) => {
            let mut index: Option<usize> = None;
            let mut select = MaterialSelect::new(&mut index)
                .id_salt("issue")
                .label("Take it from a GitHub issue")
                .width(ui.available_width());
            for (index, issue) in list.iter().enumerate() {
                select = select.option(index, format!("#{} {}", issue.number, issue.title));
            }
            ui.add(select);
            taken = index.and_then(|index| list.get(index)).cloned();
        }
    }
    if let Some(issue) = taken {
        // In the box and not sent: an issue is written by anybody, so it is
        // read by you before an agent acts on it.
        form.prompt = format!(
            "Resolve this issue: {}\n\n{}\n\n{}",
            issue.url,
            issue.title,
            issue.body.replace('\r', "").trim()
        );
        form.name = format!("#{} {}", issue.number, issue.title);
    }
    if fetch {
        form.issues = Issues::Coming;
    }
    fetch
}

/// The choice of what it waits for.
fn after<'a>(ui: &mut Ui, form: &mut Form, team: &[&'a Member]) -> Option<&'a Member> {
    let position = |session: &String| {
        team.iter()
            .position(|member| member.order.session == *session)
    };
    // The one chosen may have finished since.
    let chosen = form.after.as_ref().and_then(position);
    if team.is_empty() {
        form.after = None;
        return None;
    }
    let mut index = Some(chosen.map_or(0, |index| index + 1));
    let mut select = MaterialSelect::new(&mut index)
        .id_salt("after")
        .label("Start")
        .width(ui.available_width())
        .option(0, "As soon as there is room");
    for (index, member) in team.iter().enumerate() {
        select = select.option(index + 1, format!("After {}", member.order.name));
    }
    ui.add(select);
    let first = index
        .and_then(|index| index.checked_sub(1))
        .and_then(|index| team.get(index))
        .copied();
    form.after = first.map(|first| first.order.session.clone());
    first
}

/// The choice of how many work at once, if it was changed.
fn at_once(ui: &mut Ui, data: &Data<'_>) -> Option<usize> {
    let now = AT_ONCE
        .iter()
        .position(|count| *count == data.crew.at_once)
        .unwrap_or_default();
    let mut index = now;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        ui.add(
            SegmentedButton::single(&mut index)
                .id_salt("at once")
                .label("How many agents work at once")
                .segments(AT_ONCE.map(|count| count.to_string()))
                .show_check(false)
                .density(-2),
        );
        let text = "agents at once; the rest wait their turn";
        theme::label(ui, text, TypeRole::BodySmall, ColorRole::OnSurfaceVariant);
    });
    (index != now)
        .then(|| AT_ONCE.get(index).copied())
        .flatten()
}
