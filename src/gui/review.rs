// ============================================================================
// Module:       gui::review
// Description:  The review of a session's changes: the diff, remarks on its lines, and committing.
//
// Dependencies: egui, egui_material3; super::{desk, marks, theme}, crate::{activity, forge, review}
// ============================================================================

//! Reading what an agent changed.
//!
//! Click a line to remark on it. The remarks are sent together, as one
//! message, because an agent that is told one thing at a time starts on the
//! first before it has heard the second. With nothing to remark on, the same
//! place commits the work, and then pushes and proposes it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use egui::{Frame, Margin, Panel, ScrollArea, Sense, Ui, WidgetInfo, vec2};
use egui_material3::iconbutton::MaterialIconButton;
use egui_material3::tokens::{ColorRole, TypeRole};
use egui_material3::{MaterialButton, MaterialCheckbox, MaterialInput, MaterialSwitch};

use super::desk::{Act, Data, is_someone_elses};
use super::{marks, theme};
use crate::activity::{Agent, State};
use crate::forge::{Proposal, PullRequest, Standing};
use crate::review::{self, Change, Remark, Review, Row, Side, Spot};

/// Height of a line of code.
const ROW: f32 = 17.0;

/// Room for the line numbers.
const GUTTER: f32 = 52.0;

/// A file with more lines than this starts out folded.
const LONG: usize = 400;

/// What is known of a session's checkout, and what you are doing about it.
#[derive(Default)]
pub(crate) struct Work {
    /// Whether the review is open.
    pub(crate) open: bool,
    /// What it changed, or why that is not known; `None` until it is read.
    pub(crate) found: Option<Result<Review, String>>,
    /// How its checkout stands against the remote.
    pub(crate) standing: Option<Standing>,
    /// Its pull request.
    pub(crate) pull: Option<PullRequest>,
    /// The agent's last moment, and where it stood, when all this was found
    /// out; `None` to find it out again.
    pub(crate) as_of: Option<(i64, State)>,
    /// When it was found out, Unix milliseconds.
    pub(crate) at: i64,
    /// Whether something asked for is still being done.
    pub(crate) busy: bool,
    /// What there is to say about its lines.
    remarks: BTreeMap<Spot, Remark>,
    /// The line being remarked on.
    writing: Option<Spot>,
    /// What there is to say about all of it.
    overall: String,
    /// Files folded or unfolded by hand.
    folded: BTreeMap<String, bool>,
    /// Files put in the commit, or left out of it, by hand.
    chosen: BTreeMap<String, bool>,
    /// The commit's message.
    message: Option<String>,
    /// The pull request being written.
    pub(crate) proposal: Option<Proposal>,
}

impl Work {
    /// Whether there is anything to review.
    pub(crate) fn has_changes(&self) -> bool {
        matches!(&self.found, Some(Ok(review)) if !review.changes.is_empty())
    }

    /// Whether `change` goes in the commit. One that may be somebody else's
    /// does only when you say so.
    fn takes(&self, change: &Change) -> bool {
        let chosen = self.chosen.get(&change.path).copied();
        change.loose && chosen.unwrap_or(change.known)
    }

    /// Notes that what was asked for worked out.
    pub(crate) fn settled(&mut self) {
        self.message = None;
        self.chosen.clear();
        self.proposal = None;
    }
}

/// Draws the review of `agent`'s work; what was asked for.
pub(crate) fn show(ui: &mut Ui, data: &Data<'_>, work: &mut Work, agent: &Agent) -> Option<Act> {
    let foot = Panel::bottom("review foot")
        .frame(Frame::new())
        .resizable(false)
        .show_separator_line(false)
        .show(ui, |ui| foot(ui, data, work, agent));
    let body = ScrollArea::vertical()
        .id_salt(("review", &agent.key))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            files(ui, data, work)
        });
    foot.inner.or(body.inner)
}

/// The files, one after another.
fn files(ui: &mut Ui, data: &Data<'_>, work: &mut Work) -> Option<Act> {
    let muted = ColorRole::OnSurfaceVariant;
    // Out on loan while they are drawn, because the rest of `work` changes.
    let found = work.found.take();
    let mut act = None;
    match &found {
        None => theme::label(ui, "Reading the changes", TypeRole::BodyMedium, muted),
        Some(Err(why)) => {
            theme::paragraph(ui, why, TypeRole::BodyMedium, ColorRole::Error, 6);
        }
        Some(Ok(review)) => {
            if review.changes.is_empty() {
                let text = "Nothing to review: whatever it changed is committed or undone.";
                theme::paragraph(ui, text, TypeRole::BodyMedium, muted, 3);
            }
            moved(ui, review, work);
            let mut unknown = false;
            for change in &review.changes {
                if !change.known && !std::mem::replace(&mut unknown, true) {
                    ui.add_space(12.0);
                    let title = "Also changed here, by it or by somebody else";
                    theme::label(ui, title, TypeRole::TitleSmall, muted);
                }
                if let Some(line) = file(ui, data, change, work) {
                    act = Some(Act::Edit(review.folder.join(&change.path), line));
                }
            }
        }
    }
    work.found = found;
    act
}

/// Remarks on lines that are no longer part of the change: the agent may
/// have dealt with them, which only you can say.
fn moved(ui: &mut Ui, review: &Review, work: &mut Work) {
    let there: BTreeSet<Spot> = review
        .changes
        .iter()
        .flat_map(|change| {
            change.rows.iter().filter_map(|row| match row {
                Row::Line { side, number, .. } => Some((change.path.clone(), *number, *side)),
                Row::Gap(_) => None,
            })
        })
        .collect();
    let gone: Vec<Spot> = work
        .remarks
        .keys()
        .filter(|spot| !there.contains(*spot))
        .cloned()
        .collect();
    if gone.is_empty() {
        return;
    }
    let muted = ColorRole::OnSurfaceVariant;
    let title = "On lines that have changed since";
    theme::label(ui, title, TypeRole::TitleSmall, muted);
    for spot in gone {
        remark(ui, work, &spot, "");
    }
}

/// One file; the line to open it at in the editor, if that was asked for.
fn file(ui: &mut Ui, data: &Data<'_>, change: &Change, work: &mut Work) -> Option<Option<u32>> {
    let mut edit = None;
    let folded = work
        .folded
        .get(&change.path)
        .copied()
        .unwrap_or(!change.known || change.rows.len() > LONG);
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (icon, does) = if folded {
            ("expand_more", "Unfold")
        } else {
            ("expand_less", "Fold")
        };
        let fold = MaterialIconButton::standard(icon).label(format!("{does} {}", change.path));
        if ui.add(fold).clicked() {
            work.folded.insert(change.path.clone(), !folded);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(editor) = data.editor {
                let label = format!("Open {} in {}", change.path, editor.name());
                let open = MaterialIconButton::standard("open_in_new").label(label);
                if ui.add(open).clicked() {
                    edit = Some(change.rows.iter().find_map(|row| match row {
                        Row::Line { side, number, .. } if *side == Side::New => Some(*number),
                        Row::Line { .. } | Row::Gap(_) => None,
                    }));
                }
            }
            let count = format!("+{} −{}", change.added, change.removed);
            let muted = ColorRole::OnSurfaceVariant;
            theme::label(ui, &count, TypeRole::LabelMedium, muted);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if change.loose {
                    let mut taken = work.takes(change);
                    let path = change.path.as_str();
                    if ui.add(MaterialCheckbox::new(&mut taken, path)).changed() {
                        work.chosen.insert(change.path.clone(), taken);
                    }
                } else {
                    let ink = ColorRole::OnSurface;
                    theme::label(ui, &change.path, TypeRole::BodyMedium, ink);
                }
            });
        });
    });
    if folded {
        return edit;
    }
    if change.rows.is_empty() {
        let text = "Not text, or too large to show here.";
        theme::label(ui, text, TypeRole::BodySmall, ColorRole::OnSurfaceVariant);
        return edit;
    }
    Frame::new()
        .fill(theme::role(ui.ctx(), ColorRole::SurfaceContainerLowest))
        .corner_radius(8.0)
        .inner_margin(Margin::symmetric(0, 6))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for row in &change.rows {
                match row {
                    Row::Gap(section) => {
                        let size = vec2(ui.available_width(), ROW);
                        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                        theme::code(ui, rect, GUTTER, ' ', &format!("⋯ {section}"));
                    }
                    Row::Line { side, number, text } => {
                        let spot = (change.path.clone(), *number, *side);
                        line(ui, work, &spot, text);
                    }
                }
            }
            if change.cut {
                let text = "The rest is left out here. Open it in your editor to read it all.";
                let muted = ColorRole::OnSurfaceVariant;
                theme::label(ui, text, TypeRole::BodySmall, muted);
            }
        });
    edit
}

/// One line of code, and the remark on it if it has one.
fn line(ui: &mut Ui, work: &mut Work, spot: &Spot, text: &str) {
    let size = vec2(ui.available_width(), ROW);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let (_, number, side) = spot;
    response.widget_info(|| {
        let label = format!("Comment on line {number}: {text}");
        WidgetInfo::labeled(egui::Role::Button, true, label)
    });
    if ui.is_rect_visible(rect) {
        let mark = match side {
            Side::Old => '-',
            Side::New => '+',
            Side::Both => ' ',
        };
        theme::code(ui, rect, GUTTER, mark, &format!("{mark} {text}"));
        let muted = theme::role(ui.ctx(), ColorRole::OnSurfaceVariant);
        ui.painter().text(
            rect.left_center() + vec2(GUTTER - 10.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            number,
            egui::FontId::monospace(10.0),
            muted,
        );
        if response.hovered() || response.has_focus() {
            let color = theme::role(ui.ctx(), ColorRole::Primary);
            ui.painter().rect_stroke(
                rect,
                2.0,
                egui::Stroke::new(1.0, color),
                egui::StrokeKind::Inside,
            );
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }
    if response.clicked() {
        work.finish();
        work.remarks.entry(spot.clone()).or_default().line = text.to_owned();
        work.writing = Some(spot.clone());
    }
    if work.remarks.contains_key(spot) {
        remark(ui, work, spot, text);
    }
}

impl Work {
    /// Ends the remark being written: an empty one says nothing.
    fn finish(&mut self) {
        self.writing = None;
        self.remarks
            .retain(|_, remark| !remark.text.trim().is_empty());
    }
}

/// The remark at `spot`, as it is written or once it has been.
fn remark(ui: &mut Ui, work: &mut Work, spot: &Spot, line: &str) {
    let writing = work.writing.as_ref() == Some(spot);
    let mut end = false;
    let mut remove = false;
    Frame::new()
        .fill(theme::role(ui.ctx(), ColorRole::SurfaceContainerHigh))
        .corner_radius(8.0)
        .outer_margin(Margin {
            left: GUTTER as i8,
            right: 12,
            top: 4,
            bottom: 4,
        })
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            let Some(remark) = work.remarks.get_mut(spot) else {
                return;
            };
            if writing {
                let id = egui::Id::unique(("remark", spot));
                let input = MaterialInput::outlined(&mut remark.text)
                    .edit_id(id)
                    .placeholder("What should change here?")
                    .multiline(true)
                    .min_lines(2)
                    .width(ui.available_width());
                let shown = ui.add(input);
                // Once: afterwards the focus is the person's to move.
                if remark.text.is_empty() && ui.memory(|memory| memory.focused().is_none()) {
                    ui.memory_mut(|memory| memory.request_focus(id));
                }
                let command = egui::Modifiers::COMMAND;
                end = shown.has_focus()
                    && ui.input_mut(|input| input.consume_key(command, egui::Key::Enter));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    end |= ui.add(MaterialButton::filled_tonal("Comment")).clicked();
                    remove = ui.add(MaterialButton::text("Remove")).clicked();
                });
                return;
            }
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let close = MaterialIconButton::standard("close").label("Remove this comment");
                    remove = ui.add(close).clicked();
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        if line.is_empty() {
                            let was = format!("{}: {}", spot.0, remark.line.trim());
                            let muted = ColorRole::OnSurfaceVariant;
                            theme::label(ui, &was, TypeRole::BodySmall, muted);
                        }
                        let ink = ColorRole::OnSurface;
                        theme::paragraph(ui, &remark.text, TypeRole::BodyMedium, ink, usize::MAX);
                    });
                });
            });
        });
    if remove {
        work.remarks.remove(spot);
        work.writing = None;
    } else if end {
        work.finish();
    }
}

/// What can be done about it all: send the remarks, or commit, push and
/// propose.
fn foot(ui: &mut Ui, data: &Data<'_>, work: &mut Work, agent: &Agent) -> Option<Act> {
    let mut act = None;
    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
    ui.add_space(8.0);
    let session = || Arc::clone(&agent.session);
    let count = work
        .remarks
        .values()
        .filter(|remark| !remark.text.trim().is_empty())
        .count();
    if count > 0 {
        let away = is_someone_elses(data, agent);
        let comments = marks::count(count, "comment");
        let does = if away { "Copy" } else { "Send" };
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let icon = if away { "content_copy" } else { "send" };
                let send = MaterialButton::filled(format!("{does} {comments}")).leading_icon(icon);
                if ui.add(send).clicked() {
                    work.finish();
                    let text = review::message(&work.remarks, &work.overall);
                    if away {
                        // It can only be told in its own window.
                        act = Some(Act::Clip(text));
                    } else {
                        work.remarks.clear();
                        work.overall.clear();
                        work.open = false;
                        act = Some(Act::Say(session(), text));
                    }
                }
                let input = MaterialInput::outlined(&mut work.overall)
                    .id_salt("overall")
                    .placeholder("About all of it (optional)")
                    .density(-2)
                    .width(ui.available_width());
                ui.add(input);
            });
        });
        return act;
    }
    let still = !agent.state.is_working() && !work.busy;
    if let Some(Ok(review)) = &work.found {
        let paths: Vec<String> = review
            .changes
            .iter()
            .filter(|change| work.takes(change))
            .map(|change| change.path.clone())
            .collect();
        if review.changes.iter().any(|change| change.loose) {
            let message = work.message.get_or_insert_with(|| agent.name.clone());
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ready = still && !paths.is_empty() && !message.trim().is_empty();
                    let files = marks::count(paths.len(), "file");
                    let commit = MaterialButton::filled(format!("Commit {files}"))
                        .leading_icon("commit")
                        .enabled(ready);
                    let clicked = ui.add(commit).clicked();
                    let input = MaterialInput::outlined(message)
                        .id_salt("message")
                        .placeholder("Commit message")
                        .density(-2)
                        .width(ui.available_width());
                    ui.add(input);
                    if clicked {
                        let message = message.trim().to_owned();
                        act = Some(Act::Commit(session(), paths, message));
                    }
                });
            });
        }
    }
    act.or_else(|| publish(ui, data, work, agent, still))
}

/// Pushing, and the pull request.
fn publish(
    ui: &mut Ui,
    data: &Data<'_>,
    work: &mut Work,
    agent: &Agent,
    still: bool,
) -> Option<Act> {
    let standing = work.standing.as_ref()?;
    standing.remote.as_ref()?;
    let mut act = None;
    let session = || Arc::clone(&agent.session);
    let base = &data.snapshot.repo.branch;
    let own_branch = !standing.branch.is_empty() && standing.branch != *base;
    let can_propose = own_branch && !work.pull.as_ref().is_some_and(PullRequest::is_open);
    if let Some(proposal) = &mut work.proposal {
        let heading = format!("Pull request from {} into", standing.branch);
        ui.horizontal(|ui| {
            theme::label(ui, &heading, TypeRole::TitleSmall, ColorRole::OnSurface);
            ui.add(
                MaterialInput::outlined(&mut proposal.base)
                    .id_salt("base")
                    .density(-3)
                    .width(200.0),
            );
        });
        ui.add(
            MaterialInput::outlined(&mut proposal.title)
                .id_salt("title")
                .label("Title")
                .width(ui.available_width()),
        );
        ui.add(
            MaterialInput::outlined(&mut proposal.body)
                .id_salt("body")
                .label("What it does")
                .multiline(true)
                .min_lines(4)
                .height(150.0)
                .width(ui.available_width()),
        );
        let loose = matches!(&work.found, Some(Ok(found)) if found.changes.iter().any(|c| c.loose));
        if loose {
            let text = "What is not committed will not be in it.";
            theme::label(ui, text, TypeRole::BodySmall, ColorRole::Error);
        }
        let mut close = false;
        ui.horizontal(|ui| {
            let ready = still && !proposal.title.trim().is_empty() && !proposal.base.is_empty();
            let open = MaterialButton::filled("Push and open pull request")
                .leading_icon("call_merge")
                .enabled(ready);
            if ui.add(open).clicked() {
                act = Some(Act::Propose(session(), proposal.clone()));
            }
            close = ui.add(MaterialButton::text("Cancel")).clicked();
            ui.add(MaterialSwitch::new(&mut proposal.draft).text("As a draft"));
        });
        if close {
            work.proposal = None;
        }
        return act;
    }
    ui.horizontal(|ui| {
        let push = match standing.ahead {
            None if own_branch => Some("Push the branch".to_owned()),
            None | Some(0) => None,
            Some(count) => {
                let commits = marks::count(usize::try_from(count).unwrap_or(0), "commit");
                Some(format!("Push {commits}"))
            }
        };
        if let Some(text) = push {
            let push = MaterialButton::outlined(text)
                .leading_icon("upload")
                .enabled(still);
            if ui.add(push).clicked() {
                act = Some(Act::Push(session()));
            }
        }
        if can_propose {
            let propose = MaterialButton::outlined("Open a pull request")
                .leading_icon("call_merge")
                .enabled(still);
            if ui.add(propose).clicked() {
                act = Some(Act::Draft(session()));
            }
        }
    });
    act
}
