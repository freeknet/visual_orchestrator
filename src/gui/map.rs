// ============================================================================
// Module:       gui::map
// Description:  Draws the codebase map: areas, file tiles, and where each agent is.
//
// Dependencies: egui, egui_material3; super::{marks, theme}, crate::{board, treemap}
// ============================================================================

//! The map.
//!
//! A tile's hue says what happened to the file and its strength says how
//! recently: a touch glows, then settles to a tint that stays for as long
//! as the session is in view. So the bright tiles are *now* and the tinted
//! ones are *so far*. Untouched code stays grey.

use egui::{Align2, Color32, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use egui_material3::MaterialTooltip;
use egui_material3::icon::{Icon, SymbolOptions, paint_icon};
use egui_material3::tokens::motion::{MotionScheme, SpringSpeed, animate_value_with_spring};
use egui_material3::tokens::{ColorRole, TypeRole};

use super::app::{Place, View};
use super::{marks, theme};
use crate::activity::{Kind, State, Target};
use crate::board::Mark;
use crate::treemap::Layout;

/// How long a glow takes to fade by half, in working milliseconds.
const HALF_LIFE: f32 = 75_000.0;

/// How much of its colour a touched tile keeps once the glow is gone.
const SETTLED: f32 = 0.26;

/// The corner of an area.
const AREA_CORNER: f32 = 10.0;

/// The most a tile's corner is rounded.
const TILE_CORNER: f32 = 3.0;

/// The corner of a tile: less on a small one, which would otherwise be drawn
/// as a dot and lose the area its size stands for.
fn tile_corner(rect: Rect) -> f32 {
    (rect.width().min(rect.height()) * 0.15).min(TILE_CORNER)
}

/// What a click on the map asks for.
pub(crate) enum Click {
    /// Show this place's details.
    Select(Place),
    /// Fill the map with this area, or go back to all of them.
    Zoom(Option<usize>),
}

/// How strongly a place touched `age` working milliseconds ago is coloured.
fn strength(age: i64) -> f32 {
    let glow = (-(age.max(0) as f32) / HALF_LIFE * std::f32::consts::LN_2).exp();
    SETTLED + (1.0 - SETTLED) * glow
}

/// Draws the map in all the space there is.
pub(crate) fn show(ui: &mut Ui, view: &View<'_>, layout: &Layout) -> Option<Click> {
    let mut click = None;
    let repo = &view.board.snapshot.repo;
    let ctx = ui.ctx().clone();
    let painter = ui.painter().clone();
    let area_fill = theme::role(&ctx, ColorRole::SurfaceContainer);
    let quiet = theme::role(&ctx, ColorRole::SurfaceContainerHighest);
    let muted = theme::role(&ctx, ColorRole::OnSurfaceVariant);
    let strong = theme::role(&ctx, ColorRole::OnSurface);

    for tile in &layout.areas {
        let name = repo.areas.get(tile.area).map_or("", String::as_str);
        let mark = view.heat.areas.get(&tile.area);
        painter.rect_filled(tile.rect, AREA_CORNER, area_fill);
        if view.selected == Some(&Place::Area(tile.area)) {
            outline(&painter, tile.rect, AREA_CORNER, strong);
        }
        if tile.title.height() <= 0.0 {
            continue;
        }
        let id = ui.scope_id().with(("area", tile.area));
        let response = ui.interact(tile.title, id, Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        if response.hovered() {
            let hover = strong.gamma_multiply(0.08);
            painter.rect_filled(tile.title, AREA_CORNER, hover);
        }
        let mut right = tile.title.right() - 8.0;
        // Tests and builds belong to the crate, not a file: say so here.
        if let Some(mark) = mark
            && mark.of(Kind::Check).1 > 0
        {
            let age = view.age(mark.of(Kind::Check).0);
            // An icon this small needs more colour than a tile does.
            let color =
                area_fill.lerp_to_gamma(theme::kind(&ctx, Kind::Check), strength(age).max(0.6));
            let icon =
                Rect::from_center_size(pos2(right - 7.0, tile.title.center().y), vec2(14.0, 14.0));
            let options = SymbolOptions::default();
            paint_icon(&painter, icon, &Icon::from("terminal"), &options, color);
            right -= 18.0;
        }
        theme::line(
            &painter,
            tile.title.left_center() + vec2(8.0, 0.0),
            Align2::LEFT_CENTER,
            marks::short_area(name),
            TypeRole::LabelMedium,
            if mark.is_some() { strong } else { muted },
            right - tile.title.left() - 12.0,
        );
        let tip = mark.map_or_else(|| "Untouched".to_owned(), marks::summary);
        MaterialTooltip::new(format!("{name}\n{tip}")).show_for(&response);
        if response.double_clicked() {
            click = Some(Click::Zoom(match view.zoom {
                Some(_) => None,
                None => Some(tile.area),
            }));
        } else if response.clicked() {
            click = Some(Click::Select(Place::Area(tile.area)));
        }
    }

    let pointer = ui
        .rect_contains_pointer(ui.max_rect())
        .then(|| ctx.pointer_hover_pos())
        .flatten();
    for tile in &layout.files {
        let Some(file) = repo.files.get(tile.file) else {
            continue;
        };
        let mark = view.heat.files.get(file.path.as_str());
        let fill = match mark {
            Some(mark) => {
                let kind = mark.kind();
                let age = view.age(mark.latest());
                quiet.lerp_to_gamma(theme::kind(&ctx, kind), strength(age))
            }
            None => quiet,
        };
        let corner = tile_corner(tile.rect);
        painter.rect_filled(tile.rect, corner, fill);
        tile_name(&painter, tile.rect, &file.path, mark, fill, muted);
        let selected = matches!(view.selected, Some(Place::File(path)) if **path == *file.path);
        if selected {
            outline(&painter, tile.rect, corner, strong);
        }
        if pointer.is_some_and(|pointer| tile.rect.contains(pointer)) {
            let id = ui.scope_id().with(("file", tile.file));
            let response = ui.interact(tile.rect, id, Sense::click());
            if response.hovered() {
                outline(&painter, tile.rect, corner, strong);
            }
            let tip = mark.map_or_else(|| "Untouched".to_owned(), marks::summary);
            MaterialTooltip::new(format!("{}\n{tip}", file.path)).show_for(&response);
            if response.clicked() {
                click = Some(Click::Select(Place::File(file.path.as_str().into())));
            }
        }
    }
    agents(ui, view, layout);
    click
}

/// Rings `rect`, just outside it, so the ring never covers what it marks.
fn outline(painter: &egui::Painter, rect: Rect, corner: f32, color: Color32) {
    let stroke = Stroke::new(2.0, color);
    painter.rect_stroke(rect, corner, stroke, StrokeKind::Outside);
}

/// Writes a file's name on its tile, when there is room to read it.
fn tile_name(
    painter: &egui::Painter,
    rect: Rect,
    path: &str,
    mark: Option<&Mark>,
    fill: Color32,
    muted: Color32,
) {
    /// The least room a name is worth writing in.
    const ROOM: egui::Vec2 = vec2(34.0, 16.0);
    if rect.width() < ROOM.x || rect.height() < ROOM.y {
        return;
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    let color = match mark {
        Some(_) => theme::ink_on(fill),
        None => muted.gamma_multiply(0.75),
    };
    theme::line(
        painter,
        rect.min + vec2(5.0, 2.0),
        Align2::LEFT_TOP,
        name,
        TypeRole::LabelSmall,
        color,
        rect.width() - 8.0,
    );
}

/// Puts each agent's letter on the tile it is at, gliding from the last.
fn agents(ui: &Ui, view: &View<'_>, layout: &Layout) {
    /// The letter's disc.
    const RADIUS: f32 = 10.0;
    let ctx = ui.ctx();
    let repo = &view.board.snapshot.repo;
    let space = ui.max_rect().shrink(RADIUS);
    let mut taken: Vec<egui::Pos2> = Vec::new();
    for (letter, agent) in view.board.agents() {
        let Some(touch) = view.heat.places.get(&agent.key) else {
            continue;
        };
        if !view.is_present(agent) {
            continue;
        }
        let tile = match touch.target {
            Target::File => repo.file(&touch.path).and_then(|file| {
                let tile = layout.files.iter().find(|tile| tile.file == file)?;
                Some(tile.rect)
            }),
            Target::Folder => None,
        };
        // Off the map (a deleted file, a folder, another area while zoomed
        // in): stand on the area's title, or nowhere.
        //
        // On a tile it keeps to the bottom right corner: the name is at the
        // top left. A tile too small for both is covered from its middle.
        let corner = |rect: Rect| {
            pos2(
                (rect.right() - RADIUS - 3.0).max(rect.center().x),
                (rect.bottom() - RADIUS - 3.0).max(rect.center().y),
            )
        };
        let spot = tile.map(corner).or_else(|| {
            let area = repo.area_of(&touch.path)?;
            let tile = layout.areas.iter().find(|tile| tile.area == area)?;
            Some(pos2(
                tile.rect.right() - RADIUS * 2.0,
                tile.rect.top() + RADIUS,
            ))
        });
        let Some(mut spot) = spot else {
            continue;
        };
        while taken
            .iter()
            .any(|other| other.distance(spot) < RADIUS * 1.8)
        {
            spot.x += RADIUS * 2.0;
        }
        taken.push(spot);
        let spot = space.clamp(spot);
        let spring = MotionScheme::Expressive.spatial(SpringSpeed::Default);
        let id = egui::Id::unique(("agent", &agent.key));
        let at = pos2(
            animate_value_with_spring(ctx, id.with("x"), spot.x, spring),
            animate_value_with_spring(ctx, id.with("y"), spot.y, spring),
        );
        let working = view.following && agent.state == State::Working;
        if working && !egui_material3::MaterialTheme::reduce_motion(ctx) {
            pulse(ui, at, RADIUS);
        }
        marks::badge(ui.painter(), at, RADIUS, &letter);
    }
}

/// A slow ring around an agent that is working right now.
fn pulse(ui: &Ui, center: egui::Pos2, radius: f32) {
    /// Seconds per ring.
    const PERIOD: f64 = 1.8;
    /// Time between frames. The whole window is redrawn for each, and it is
    /// meant to be left open beside other work, so no more than the ring
    /// needs to be seen moving.
    const FRAME: std::time::Duration = std::time::Duration::from_millis(90);
    let phase = (ui.input(|input| input.time) / PERIOD).fract() as f32;
    let color = theme::role(ui.ctx(), ColorRole::InverseSurface).gamma_multiply(0.7 - phase * 0.7);
    ui.painter()
        .circle_stroke(center, radius + 2.0 + phase * 14.0, Stroke::new(2.0, color));
    ui.ctx().request_repaint_after(FRAME);
}

#[cfg(test)]
mod tests {
    use super::{HALF_LIFE, SETTLED, strength};

    #[test]
    fn a_touch_glows_then_settles() {
        assert!((strength(0) - 1.0).abs() < 1e-5, "full at first");
        let half = strength(HALF_LIFE as i64);
        assert!(
            (half - (1.0 + SETTLED) / 2.0).abs() < 1e-3,
            "half way: {half}"
        );
        assert!(
            (strength(i64::MAX / 4) - SETTLED).abs() < 1e-5,
            "then a tint"
        );
    }
}
