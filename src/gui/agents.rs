// ============================================================================
// Module:       gui::agents
// Description:  The agents panel: who is in view, and which session to look at.
//
// Dependencies: egui, egui_material3; super::{app, marks, theme}, crate::{activity, board}
// ============================================================================

//! The agents panel.
//!
//! The top half is the agents in view, one card each, with the letter that
//! marks them everywhere else. The bottom half is every other session of
//! this repository, to switch to.

use std::cell::Cell;
use std::sync::Arc;

use egui::{ScrollArea, Ui, vec2};
use egui_material3::icon::MaterialIcon;
use egui_material3::tokens::{ColorRole, TypeRole};
use egui_material3::{ListItem, MaterialCard2, MaterialList};

use super::app::View;
use super::{marks, theme};
use crate::activity::Agent;
use crate::board::Scope;

/// What a click in the panel asks for.
pub(crate) enum Click {
    /// Show only this agent's work, or everyone's again.
    Only(Option<Arc<str>>),
    /// Look at other sessions.
    Scope(Scope),
}

/// Draws the panel.
pub(crate) fn show(ui: &mut Ui, view: &View<'_>) -> Option<Click> {
    let mut click = None;
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            let title = match view.board.scope() {
                Scope::Live => "Running now",
                Scope::Session(_) => "In this session",
            };
            theme::label(ui, title, TypeRole::TitleSmall, ColorRole::OnSurfaceVariant);
            let mut any = false;
            for (letter, agent) in view.board.agents() {
                any = true;
                if card(ui, view, &letter, agent) {
                    let on = view.only == Some(&agent.key);
                    click = Some(Click::Only((!on).then(|| Arc::clone(&agent.key))));
                }
            }
            if !any {
                theme::paragraph(
                    ui,
                    "No Claude Code session is running in this repository. Start one, or \
                     open an earlier session below.",
                    TypeRole::BodyMedium,
                    ColorRole::OnSurfaceVariant,
                    4,
                );
            }
            ui.add_space(8.0);
            if let Some(scope) = sessions(ui, view) {
                click = Some(Click::Scope(scope));
            }
        });
    click
}

/// One agent in view; whether it was clicked.
fn card(ui: &mut Ui, view: &View<'_>, letter: &str, agent: &Agent) -> bool {
    let selected = view.only == Some(&agent.key);
    let place = view.heat.places.get(&agent.key);
    let width = ui.available_width();
    let indent = if agent.is_session() { 0.0 } else { 16.0 };
    ui.horizontal(|ui| {
        ui.add_space(indent);
        let card = MaterialCard2::filled()
            .id_salt(&agent.key)
            .clickable(true)
            .selected(selected)
            .label(format!("Agent {letter}: {}", agent.name))
            .margin(0.0)
            .width(width - indent)
            .content(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
                ui.horizontal(|ui| {
                    marks::badge_ui(ui, 11.0, letter);
                    theme::label(ui, &agent.name, TypeRole::TitleSmall, ColorRole::OnSurface);
                });
                ui.horizontal(|ui| {
                    let color = marks::state_color(ui.ctx(), agent.state);
                    let icon = marks::state_icon(agent.state);
                    ui.add(MaterialIcon::new(icon).size(16.0).color(color));
                    let role = agent.role.as_deref().or(agent.branch.as_deref());
                    let state = agent.state.label();
                    let text =
                        role.map_or_else(|| state.to_owned(), |role| format!("{state} · {role}"));
                    theme::label(ui, &text, TypeRole::BodySmall, ColorRole::OnSurfaceVariant);
                });
                // Replaying, the last thing it did overall is the wrong
                // thing to show: say where it was at that moment.
                let doing = if view.following && agent.state.is_live() {
                    agent.doing.clone()
                } else {
                    place.map(|touch| format!("{} {}", touch.kind.label(), touch.path))
                };
                match doing {
                    Some(doing) => {
                        theme::label(ui, &doing, TypeRole::BodySmall, ColorRole::OnSurface);
                    }
                    None => theme::label(
                        ui,
                        "No files touched",
                        TypeRole::BodySmall,
                        ColorRole::OnSurfaceVariant,
                    ),
                }
            });
        ui.add(card).clicked()
    })
    .inner
}

/// The sessions not in view; the scope to switch to, if one was clicked.
fn sessions(ui: &mut Ui, view: &View<'_>) -> Option<Scope> {
    let picked: Cell<Option<usize>> = Cell::new(None);
    let live_click = Cell::new(false);
    let agents = &view.board.snapshot.agents;
    let current = match view.board.scope() {
        Scope::Live => None,
        Scope::Session(session) => Some(session),
    };
    let mut list = MaterialList::new()
        .id(egui::Id::unique("sessions"))
        .fill_width(true);
    let mut any = false;
    let running = agents.iter().any(|agent| agent.state.is_live());
    if running && current.is_some() {
        any = true;
        list = list.item(
            ListItem::new("Running now")
                .leading_icon("sensors")
                .secondary_text("Follow every live session")
                .on_click(|| live_click.set(true)),
        );
    }
    for (index, agent) in agents.iter().enumerate() {
        let shown = match current {
            Some(session) => *session == agent.session,
            None => agent.state.is_live(),
        };
        if !agent.is_session() || shown {
            continue;
        }
        any = true;
        let picked = &picked;
        list = list.item(
            ListItem::new(agent.name.as_str())
                .leading_icon("history")
                .secondary_text(format!(
                    "{} · {} tool calls",
                    marks::clock_time(agent.last),
                    agent.calls
                ))
                .on_click(move || picked.set(Some(index))),
        );
    }
    if any {
        theme::label(
            ui,
            "Other sessions",
            TypeRole::TitleSmall,
            ColorRole::OnSurfaceVariant,
        );
        ui.add(list);
    }
    if live_click.get() {
        return Some(Scope::Live);
    }
    let agent = agents.get(picked.get()?)?;
    Some(Scope::Session(Arc::clone(&agent.session)))
}
