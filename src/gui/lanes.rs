// ============================================================================
// Module:       gui::lanes
// Description:  One row per agent over time: which area it was in, and when.
//
// Dependencies: egui, egui_material3; super::{app, marks, theme, transport}
// ============================================================================

//! The lanes: the same story as the map, told along time. A block is a
//! stretch an agent spent in one area, coloured by the weightiest thing it
//! did there.

use egui::{Align2, Rect, ScrollArea, Sense, Stroke, Ui, pos2, vec2};
use egui_material3::MaterialTooltip;
use egui_material3::tokens::{ColorRole, TypeRole};

use super::app::{Place, View};
use super::transport::across;
use super::{marks, theme};

/// Height of a lane.
const LANE: f32 = 56.0;

/// Room for an agent's letter and name.
const NAMES: f32 = 210.0;

/// A pause this long in one area starts a new block.
const PAUSE_MS: i64 = 120_000;

/// Draws the lanes; the area of a block that was clicked.
pub(crate) fn show(ui: &mut Ui, view: &View<'_>) -> Option<Place> {
    let mut click = None;
    let clock = &view.board.clock;
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (letter, agent) in view.board.agents() {
                let size = vec2(ui.available_width(), LANE);
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                let ctx = ui.ctx().clone();
                let painter = ui.painter().clone();
                let ink = theme::role(&ctx, ColorRole::OnSurface);
                let muted = theme::role(&ctx, ColorRole::OnSurfaceVariant);
                marks::badge(
                    &painter,
                    rect.left_center() + vec2(16.0, 0.0),
                    11.0,
                    &letter,
                );
                let text = rect.left_center() + vec2(38.0, 0.0);
                let room = NAMES - 50.0;
                let (name, style) = (agent.name.as_str(), TypeRole::LabelLarge);
                theme::line(&painter, text, Align2::LEFT_BOTTOM, name, style, ink, room);
                let role = agent.role.as_deref().unwrap_or("Session");
                let style = TypeRole::BodySmall;
                theme::line(&painter, text, Align2::LEFT_TOP, role, style, muted, room);

                let track = Rect::from_min_max(
                    pos2(rect.left() + NAMES, rect.top() + 8.0),
                    pos2(rect.right() - 8.0, rect.bottom() - 8.0),
                );
                painter.rect_filled(track, 8.0, theme::role(&ctx, ColorRole::SurfaceContainer));
                for (index, stint) in view.board.stints(&agent.key, PAUSE_MS).iter().enumerate() {
                    let left = across(track, clock.working(stint.from), clock.length());
                    let right = across(track, clock.working(stint.to), clock.length());
                    let block = Rect::from_min_max(
                        pos2(left, track.top() + 3.0),
                        pos2(right.max(left + 4.0) - 1.0, track.bottom() - 3.0),
                    );
                    let past = stint.from <= view.moment;
                    let fill = theme::kind(&ctx, stint.kind);
                    let fill = fill.gamma_multiply(if past { 1.0 } else { 0.25 });
                    painter.rect_filled(block, 4.0, fill);
                    let areas = &view.board.snapshot.repo.areas;
                    let area = areas.get(stint.area).map_or("", String::as_str);
                    if block.width() > 44.0 && past {
                        theme::line(
                            &painter,
                            block.left_center() + vec2(6.0, 0.0),
                            Align2::LEFT_CENTER,
                            marks::short_area(area),
                            TypeRole::LabelSmall,
                            theme::ink_on(fill),
                            block.width() - 10.0,
                        );
                    }
                    let id = ui.scope_id().with(("stint", &agent.key, index));
                    let response = ui.interact(block.expand(1.0), id, Sense::click());
                    MaterialTooltip::new(format!(
                        "{area}\n{} touches in {}, from {}",
                        stint.count,
                        marks::duration(stint.to - stint.from),
                        marks::clock_time(stint.from)
                    ))
                    .show_for(&response);
                    if response.clicked() {
                        click = Some(Place::Area(stint.area));
                    }
                }
                let now = across(track, clock.working(view.moment), clock.length());
                painter.vline(now, rect.y_range(), Stroke::new(2.0, ink));
            }
        });
    click
}
