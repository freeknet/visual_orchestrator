// ============================================================================
// Module:       gui::inspector
// Description:  Details of one file or area: who touched it, and the changes made.
//
// Dependencies: egui, egui_material3; super::{app, marks, theme}, crate::{activity, board}
// ============================================================================

//! The inspector: what the map says about one place, in words, and the
//! diffs behind an edited tile. It takes the agents panel's room while
//! something is selected.

use egui::{Align2, Frame, Margin, ScrollArea, Sense, Ui, vec2};
use egui_material3::iconbutton::MaterialIconButton;
use egui_material3::tokens::{ColorRole, TypeRole};
use egui_material3::{MaterialDivider, MaterialTheme};

use super::app::{Place, View};
use super::{marks, theme};
use crate::activity::{Kind, Touch, Via};
use crate::board::Mark;
use crate::repo;

/// The most changes and visits listed: the latest are the ones asked about.
const LISTED: usize = 40;

/// Draws the details of `place`; whether to close them.
pub(crate) fn show(ui: &mut Ui, view: &View<'_>, place: &Place) -> bool {
    let snapshot = &view.board.snapshot;
    let (path, mark) = match place {
        Place::File(path) => (path.as_ref(), view.heat.files.get(path)),
        Place::Area(area) => (
            snapshot.repo.areas.get(*area).map_or("", String::as_str),
            view.heat.areas.get(area),
        ),
    };
    let mut close = false;
    ui.spacing_mut().item_spacing.y = 6.0;
    ui.horizontal(|ui| {
        close = ui
            .add(MaterialIconButton::standard("arrow_back").label("Back to agents"))
            .clicked();
        let name = path.rsplit('/').next().unwrap_or(path);
        theme::label(ui, name, TypeRole::TitleMedium, ColorRole::OnSurface);
    });
    theme::paragraph(
        ui,
        path,
        TypeRole::BodySmall,
        ColorRole::OnSurfaceVariant,
        3,
    );
    let Some(mark) = mark else {
        ui.add_space(8.0);
        theme::paragraph(
            ui,
            "No agent in view has touched this yet.",
            TypeRole::BodyMedium,
            ColorRole::OnSurfaceVariant,
            2,
        );
        return close;
    };
    counts(ui, mark);
    ui.add(MaterialDivider::new());
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let inside = |touch: &&Touch| match place {
                Place::File(path) => touch.path == *path,
                Place::Area(area) => {
                    snapshot.repo.area_of(&touch.path) == Some(*area)
                        && (repo::is_within(&touch.path, path) || path == repo::ROOT_AREA)
                }
            };
            let touches = view
                .board
                .touches()
                .rev()
                .filter(|touch| touch.at <= view.moment)
                .filter(inside)
                .filter(|touch| view.only.is_none_or(|only| *only == touch.agent))
                .take(LISTED);
            for touch in touches {
                visit(ui, view, touch, matches!(place, Place::Area(_)));
            }
        });
    close
}

/// One row per kind of touch, with its count.
fn counts(ui: &mut Ui, mark: &Mark) {
    ui.horizontal(|ui| {
        for kind in Kind::ALL {
            let (_, count) = mark.of(kind);
            if count == 0 {
                continue;
            }
            marks::swatch(ui, kind);
            let color = theme::role(ui.ctx(), ColorRole::OnSurface);
            let text = format!("{} {count}", kind.label());
            let job = TypeRole::LabelMedium
                .style()
                .layout_job(ui.ctx(), text, color);
            ui.label(job);
            ui.add_space(6.0);
        }
        if mark.added + mark.removed > 0 {
            let text = format!("+{} −{}", mark.added, mark.removed);
            theme::label(
                ui,
                &text,
                TypeRole::LabelMedium,
                ColorRole::OnSurfaceVariant,
            );
        }
    });
}

/// One touch: who, what, when, and its diff.
fn visit(ui: &mut Ui, view: &View<'_>, touch: &Touch, named: bool) {
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        let letter = view.board.letter_of(&touch.agent).unwrap_or_default();
        marks::badge_ui(ui, 9.0, &letter);
        marks::swatch(ui, touch.kind);
        let how = match touch.via {
            Via::Tool => "",
            Via::Shell => " in the shell",
        };
        let what = if named {
            let name = touch.path.rsplit('/').next().unwrap_or(&touch.path);
            format!("{} {name}", touch.kind.label())
        } else {
            format!("{}{how}", touch.kind.label())
        };
        let when = marks::clock_time(touch.at);
        theme::label(
            ui,
            &format!("{what} · {when}"),
            TypeRole::BodySmall,
            ColorRole::OnSurface,
        );
    });
    if !touch.diff.is_empty() {
        diff(ui, &touch.diff);
    }
}

/// A change, line by line. Added and removed lines are tinted and keep
/// their `+` and `-`, so neither depends on colour.
fn diff(ui: &mut Ui, lines: &[String]) {
    /// Height of a line.
    const ROW: f32 = 15.0;
    let theme = MaterialTheme::of(ui.ctx());
    let added = theme.success().color.gamma_multiply(0.18);
    let removed = theme.color(ColorRole::Error).gamma_multiply(0.18);
    let ink = theme.color(ColorRole::OnSurface);
    let muted = theme.color(ColorRole::OnSurfaceVariant);
    Frame::new()
        .fill(theme.color(ColorRole::SurfaceContainerLowest))
        .corner_radius(8.0)
        .inner_margin(Margin::symmetric(0, 6))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for line in lines {
                let size = vec2(ui.available_width(), ROW);
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                let (fill, color) = match line.chars().next() {
                    Some('+') => (Some(added), ink),
                    Some('-') => (Some(removed), ink),
                    _ => (None, muted),
                };
                if let Some(fill) = fill {
                    ui.painter().rect_filled(rect, 0.0, fill);
                }
                ui.painter().with_clip_rect(rect).text(
                    rect.left_center() + vec2(8.0, 0.0),
                    Align2::LEFT_CENTER,
                    line.replace('\t', "    "),
                    egui::FontId::monospace(11.0),
                    color,
                );
            }
        });
}
