// ============================================================================
// Module:       gui::asks
// Description:  What an agent is waiting for: a permission, a plan to approve,
//               or questions to answer.
//
// Dependencies: egui, egui_material3; super::{desk, theme}, crate::wire
// ============================================================================

//! Requests.
//!
//! A permission shows exactly what would be done, in full, before the
//! buttons that allow it. Text beside a refusal is sent to the agent, which
//! is often the quickest way to put it right.

use std::sync::Arc;

use egui::{ScrollArea, Ui};
use egui_material3::tokens::{ColorRole, TypeRole};
use egui_material3::{MaterialButton, MaterialCard2, MaterialChip, MaterialInput};

use super::desk::Act;
use super::theme;
use crate::digest;
use crate::wire::{Ask, Question};

/// An answer being put together.
#[derive(Clone, Debug, Default)]
pub(crate) struct Draft {
    /// For each question, which options are chosen.
    chosen: Vec<Vec<bool>>,
    /// For each question, an answer in your own words.
    own: Vec<String>,
    /// Why not, for a refusal.
    why: String,
}

impl Draft {
    /// The answer to question `index`, once there is one.
    fn answer(&self, index: usize, question: &Question) -> Option<String> {
        let own = self.own.get(index).map(|own| own.trim());
        if let Some(own) = own
            && !own.is_empty()
        {
            return Some(own.to_owned());
        }
        let chosen: Vec<&str> = question
            .options
            .iter()
            .zip(self.chosen.get(index)?)
            .filter(|(_, on)| **on)
            .map(|((label, _), _)| label.as_str())
            .collect();
        (!chosen.is_empty()).then(|| chosen.join(", "))
    }
}

/// Draws the request of `session`; the answer, once given.
pub(crate) fn show(ui: &mut Ui, session: &Arc<str>, ask: &Ask, draft: &mut Draft) -> Option<Act> {
    let mut reply = None;
    let width = ui.available_width();
    let questions = ask.questions();
    let card = MaterialCard2::outlined()
        .id_salt(&ask.id)
        .margin(0.0)
        .width(width)
        .content(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            reply = if questions.is_empty() {
                permission(ui, ask, draft)
            } else {
                choices(ui, ask, &questions, draft)
            };
        });
    ui.add(card);
    reply.map(|reply| Act::Reply(Arc::clone(session), ask.clone(), reply))
}

/// A permission, or a plan to approve.
fn permission(ui: &mut Ui, ask: &Ask, draft: &mut Draft) -> Option<serde_json::Value> {
    /// The tallest the details grow before they scroll.
    const TALL: f32 = 220.0;
    let mut reply = None;
    theme::paragraph(
        ui,
        &ask.title(),
        TypeRole::TitleSmall,
        ColorRole::OnSurface,
        2,
    );
    ScrollArea::vertical()
        .id_salt(("detail", &ask.id))
        .max_height(TALL)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if ask.is_plan() {
                let plan = digest::plain(&ask.detail());
                let ink = ColorRole::OnSurface;
                theme::paragraph(ui, &plan, TypeRole::BodyMedium, ink, usize::MAX);
            } else {
                let text = egui::RichText::new(ask.detail())
                    .monospace()
                    .size(12.0)
                    .color(theme::role(ui.ctx(), ColorRole::OnSurface));
                ui.add(egui::Label::new(text).wrap());
            }
        });
    let covers = ask.covers().filter(|_| !ask.is_plan());
    if let Some(covers) = &covers {
        let text = format!("\u{201c}Allow for this session\u{201d} covers {covers}");
        let muted = ColorRole::OnSurfaceVariant;
        theme::paragraph(ui, &text, TypeRole::BodySmall, muted, usize::MAX);
    }
    ui.horizontal(|ui| {
        let yes = if ask.is_plan() {
            "Approve"
        } else {
            "Allow once"
        };
        if ui.add(MaterialButton::filled(yes)).clicked() {
            reply = Some(ask.allow(false));
        }
        if covers.is_some() {
            let always = MaterialButton::filled_tonal("Allow for this session");
            if ui.add(always).clicked() {
                reply = Some(ask.allow(true));
            }
        }
        if ui.add(MaterialButton::outlined("Deny")).clicked() {
            reply = Some(ask.deny(&draft.why));
        }
        ui.add(
            MaterialInput::outlined(&mut draft.why)
                .id_salt(("why", &ask.id))
                .placeholder("If not, what instead?")
                .density(-3)
                .width(ui.available_width()),
        );
    });
    reply
}

/// Questions with options.
fn choices(
    ui: &mut Ui,
    ask: &Ask,
    questions: &[Question],
    draft: &mut Draft,
) -> Option<serde_json::Value> {
    draft.own.resize(questions.len(), String::new());
    draft.chosen.resize(questions.len(), Vec::new());
    for (index, question) in questions.iter().enumerate() {
        let (Some(chosen), Some(own)) = (draft.chosen.get_mut(index), draft.own.get_mut(index))
        else {
            continue;
        };
        chosen.resize(question.options.len(), false);
        theme::paragraph(
            ui,
            &question.text,
            TypeRole::TitleSmall,
            ColorRole::OnSurface,
            6,
        );
        let mut picked = None;
        for (option, (label, meaning)) in question.options.iter().enumerate() {
            let Some(on) = chosen.get_mut(option) else {
                continue;
            };
            ui.horizontal(|ui| {
                if ui.add(MaterialChip::filter(label, on)).clicked() {
                    picked = Some(option);
                }
                let muted = ColorRole::OnSurfaceVariant;
                theme::paragraph(ui, meaning, TypeRole::BodySmall, muted, 3);
            });
        }
        if let Some(picked) = picked
            && !question.several
        {
            for (option, on) in chosen.iter_mut().enumerate() {
                *on &= option == picked;
            }
        }
        ui.add(
            MaterialInput::outlined(own)
                .id_salt(("own", &ask.id, index))
                .placeholder("Or in your own words")
                .density(-3)
                .width(ui.available_width()),
        );
    }
    let answers: Option<Vec<String>> = questions
        .iter()
        .enumerate()
        .map(|(index, question)| draft.answer(index, question))
        .collect();
    let send = MaterialButton::filled("Answer").enabled(answers.is_some());
    let sent = ui.add(send).clicked();
    answers.filter(|_| sent).map(|answers| ask.answer(&answers))
}
