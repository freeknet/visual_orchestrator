// ============================================================================
// Module:       gui::transport
// Description:  The timeline: activity over the session, a playhead, and replay.
//
// Dependencies: egui, egui_material3; super::{app, marks, theme}, crate::activity
// ============================================================================

//! The transport.
//!
//! The strip is the session's activity as bars, in working time: long
//! breaks are folded to a notch. Dragging it moves the whole window back to
//! that moment; Play runs on from there. At the right-hand end the window
//! follows what is happening now.

use egui::{Align2, Rect, Sense, Stroke, Ui, pos2, vec2};
use egui_material3::iconbutton::{IconButtonSize, MaterialIconButton};
use egui_material3::tokens::{ColorRole, TypeRole};
use egui_material3::{MaterialTooltip, SegmentedButton};

use super::app::View;
use super::{marks, theme};
use crate::activity::Kind;

/// Replay speeds: working seconds shown per second.
pub(crate) const SPEEDS: [(&str, f32); 3] = [("10×", 10.0), ("60×", 60.0), ("240×", 240.0)];

/// The strip's height.
const STRIP: f32 = 44.0;

/// What the transport asks for.
pub(crate) enum Click {
    /// Start or stop the replay.
    Play(bool),
    /// Look at this real moment.
    Seek(i64),
    /// Go back to following the end.
    Follow,
}

/// Draws the transport.
pub(crate) fn show(
    ui: &mut Ui,
    view: &View<'_>,
    playing: bool,
    speed: &mut usize,
) -> Option<Click> {
    let mut click = None;
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let (icon, name) = if playing {
            ("pause", "Pause")
        } else {
            ("play_arrow", "Replay")
        };
        let play = MaterialIconButton::filled(icon)
            .size(IconButtonSize::Small)
            .label(name);
        if ui.add_enabled(!view.board.clock.is_empty(), play).clicked() {
            click = Some(Click::Play(!playing));
        }
        ui.allocate_ui(vec2(150.0, STRIP), |ui| {
            ui.vertical(|ui| {
                ui.set_width(150.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(4.0);
                let live = view.following && view.board.is_live();
                let title = if live {
                    "Live".to_owned()
                } else if view.board.clock.is_empty() {
                    // There is no moment to give the time of.
                    "Waiting".to_owned()
                } else {
                    marks::clock_time(view.moment)
                };
                theme::label(ui, &title, TypeRole::TitleSmall, ColorRole::OnSurface);
                let clock = &view.board.clock;
                let detail = format!(
                    "{} of {}",
                    marks::duration(clock.working(view.moment)),
                    marks::duration(clock.length())
                );
                theme::label(
                    ui,
                    &detail,
                    TypeRole::BodySmall,
                    ColorRole::OnSurfaceVariant,
                );
            });
        });
        /// Room for the speed buttons and the follow button.
        const TAIL: f32 = 250.0;
        let width = (ui.available_width() - TAIL).max(120.0);
        if let Some(moment) = strip(ui, view, width) {
            click = Some(Click::Seek(moment));
        }
        ui.add(
            SegmentedButton::single(speed)
                .id_salt("speed")
                .label("Replay speed")
                .segments(SPEEDS.map(|(name, _)| name))
                .show_check(false)
                .density(-2),
        );
        let follow = MaterialIconButton::standard("skip_next").label("Go to the latest");
        if ui.add_enabled(!view.following, follow).clicked() {
            click = Some(Click::Follow);
        }
    });
    click
}

/// Where a working position falls across `rect`.
pub(crate) fn across(rect: Rect, working: i64, length: i64) -> f32 {
    rect.left() + rect.width() * (working as f32 / length.max(1) as f32).clamp(0.0, 1.0)
}

/// The strip; the moment dragged or clicked to, if it was.
fn strip(ui: &mut Ui, view: &View<'_>, width: f32) -> Option<i64> {
    /// A bar and the gap after it.
    const BAR: f32 = 5.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, STRIP), Sense::click_and_drag());
    let ctx = ui.ctx().clone();
    let painter = ui.painter();
    let clock = &view.board.clock;
    painter.rect_filled(
        rect,
        8.0,
        theme::role(&ctx, ColorRole::SurfaceContainerHighest),
    );
    let inside = rect.shrink2(vec2(8.0, 5.0));
    if clock.is_empty() {
        theme::line(
            painter,
            rect.center(),
            Align2::CENTER_CENTER,
            "Nothing has happened yet",
            TypeRole::BodySmall,
            theme::role(&ctx, ColorRole::OnSurfaceVariant),
            rect.width(),
        );
        return None;
    }
    let outline = theme::role(&ctx, ColorRole::OutlineVariant);
    for (at, _) in clock.folds() {
        let x = across(inside, at, clock.length());
        painter.vline(x, rect.y_range(), Stroke::new(1.0, outline));
    }
    let bars = view
        .board
        .histogram((inside.width() / BAR).max(1.0) as usize);
    let most = bars
        .iter()
        .map(|bar| bar.iter().sum::<u32>())
        .max()
        .unwrap_or(1)
        .max(1) as f32;
    let now = across(inside, clock.working(view.moment), clock.length());
    for (index, bar) in bars.iter().enumerate() {
        let left = inside.left() + index as f32 * BAR;
        let ahead = left > now;
        let mut bottom = inside.bottom();
        // Edits at the foot, where their height is easiest to compare.
        for (kind, count) in Kind::ALL.iter().zip(bar).rev() {
            if *count == 0 {
                continue;
            }
            // Square root: one busy minute must not flatten the rest.
            let share = *count as f32 / bar.iter().sum::<u32>().max(1) as f32;
            let total = (bar.iter().sum::<u32>() as f32 / most).sqrt() * inside.height();
            let height = (total * share).max(2.0);
            let piece =
                Rect::from_min_max(pos2(left, bottom - height), pos2(left + BAR - 1.5, bottom));
            let color = theme::kind(&ctx, *kind);
            painter.rect_filled(
                piece,
                1.0,
                color.gamma_multiply(if ahead { 0.3 } else { 1.0 }),
            );
            bottom -= height + 1.0;
        }
    }
    let ink = theme::role(&ctx, ColorRole::OnSurface);
    painter.vline(now, rect.y_range(), Stroke::new(2.0, ink));
    painter.circle_filled(pos2(now, rect.top()), 5.0, ink);

    let pointer = response.hover_pos().or(response.interact_pointer_pos())?;
    let share = ((pointer.x - inside.left()) / inside.width()).clamp(0.0, 1.0);
    let moment = clock.real((share * clock.length() as f32) as i64);
    MaterialTooltip::new(marks::clock_time(moment))
        .anchor(egui_material3::tooltip::TooltipAnchor::Pointer)
        .show_for(&response);
    (response.dragged() || response.clicked()).then_some(moment)
}
