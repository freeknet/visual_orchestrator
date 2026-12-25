// ============================================================================
// Module:       gui::theme
// Description:  Colours and text: Material 3 roles, and one colour per kind of touch.
//
// Dependencies: egui, egui_material3; crate::activity
// ============================================================================

//! The look.
//!
//! Everything structural comes from Material 3's baseline scheme through
//! egui-material3. The one thing added is a colour for each [`Kind`], and
//! those three are the only colours that carry meaning. They were checked
//! for colour-blind separation and contrast against the baseline surfaces
//! in both modes; change one only with the others.

use egui::text::{LayoutJob, TextWrapping};
use egui::{Align2, Color32, Painter, Pos2, Rect};
use egui_material3::MaterialTheme;
use egui_material3::theme::{MaterialThemeContext, ThemeMode, apply_theme_context};
use egui_material3::tokens::{ColorRole, TypeRole};

use crate::activity::Kind;

/// Installs the fonts and the theme.
pub(crate) fn install(ctx: &egui::Context, dark: bool) {
    egui_material3::fonts::install_outlined(ctx);
    apply(ctx, dark);
}

/// Switches between light and dark.
pub(crate) fn apply(ctx: &egui::Context, dark: bool) {
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    ctx.set_theme(if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
    let settings = MaterialThemeContext {
        theme_mode: mode,
        ..Default::default()
    };
    apply_theme_context(ctx, &settings, None::<fn() -> ThemeMode>);
    MaterialTheme::set(ctx, MaterialTheme::baseline(dark));
}

/// A Material colour role in the current theme.
pub(crate) fn role(ctx: &egui::Context, role: ColorRole) -> Color32 {
    MaterialTheme::of(ctx).color(role)
}

/// The colour that means `kind`.
pub(crate) fn kind(ctx: &egui::Context, kind: Kind) -> Color32 {
    let dark = MaterialTheme::of(ctx).is_dark;
    match (kind, dark) {
        (Kind::Read, true) => Color32::from_rgb(0x39, 0x87, 0xE5),
        (Kind::Read, false) => Color32::from_rgb(0x2A, 0x78, 0xD6),
        (Kind::Check, true) => Color32::from_rgb(0x19, 0x9E, 0x70),
        (Kind::Check, false) => Color32::from_rgb(0x1B, 0xAF, 0x7A),
        (Kind::Edit, true) => Color32::from_rgb(0xD9, 0x59, 0x26),
        (Kind::Edit, false) => Color32::from_rgb(0xEB, 0x68, 0x34),
    }
}

/// Black or white, whichever reads on `fill`.
pub(crate) fn ink_on(fill: Color32) -> Color32 {
    /// Where the two contrast equally, in relative luminance.
    const EVEN: f32 = 0.179;
    let linear = egui::Rgba::from(fill);
    let luminance = 0.2126 * linear.r() + 0.7152 * linear.g() + 0.0722 * linear.b();
    if luminance > EVEN {
        Color32::from_rgb(0x14, 0x12, 0x18)
    } else {
        Color32::WHITE
    }
}

/// Paints one line of `text`, cut with an ellipsis at `width`, and returns
/// where it went.
pub(crate) fn line(
    painter: &Painter,
    at: Pos2,
    anchor: Align2,
    text: &str,
    style: TypeRole,
    color: Color32,
    width: f32,
) -> Rect {
    let mut job = LayoutJob::single_section(
        text.to_owned(),
        style.style().text_format(painter.ctx(), color),
    );
    job.wrap = TextWrapping {
        max_width: width.max(0.0),
        max_rows: 1,
        break_anywhere: true,
        ..Default::default()
    };
    let galley = painter.layout_job(job);
    let rect = anchor.anchor_size(at, galley.size());
    painter.galley(rect.min, galley, color);
    rect
}

/// A label in a type style and colour role.
pub(crate) fn label(ui: &mut egui::Ui, text: &str, style: TypeRole, color: ColorRole) {
    let color = role(ui.ctx(), color);
    let mut job = style.style().layout_job(ui.ctx(), text, color);
    job.wrap.max_width = ui.available_width();
    ui.add(egui::Label::new(job).truncate());
}

/// Text on as many lines as it needs, up to `rows`.
pub(crate) fn paragraph(
    ui: &mut egui::Ui,
    text: &str,
    style: TypeRole,
    color: ColorRole,
    rows: usize,
) {
    let color = role(ui.ctx(), color);
    let mut job = style.style().layout_job(ui.ctx(), text, color);
    job.wrap = TextWrapping {
        max_width: ui.available_width(),
        max_rows: rows,
        ..Default::default()
    };
    let galley = ui.painter().layout_job(job);
    ui.label(galley);
}

/// Paints one line of a diff in `rect`, `indent` from its left. Added and
/// removed lines are tinted by `mark`; the text has to say it too, so that
/// neither depends on colour.
pub(crate) fn code(ui: &egui::Ui, rect: Rect, indent: f32, mark: char, text: &str) {
    let theme = MaterialTheme::of(ui.ctx());
    let ink = theme.color(ColorRole::OnSurface);
    let (fill, color) = match mark {
        '+' => (Some(theme.success().color), ink),
        '-' => (Some(theme.color(ColorRole::Error)), ink),
        _ => (None, theme.color(ColorRole::OnSurfaceVariant)),
    };
    if let Some(fill) = fill {
        ui.painter()
            .rect_filled(rect, 0.0, fill.gamma_multiply(0.18));
    }
    ui.painter()
        .with_clip_rect(rect.intersect(ui.clip_rect()))
        .text(
            rect.left_center() + egui::vec2(indent, 0.0),
            Align2::LEFT_CENTER,
            text.replace('\t', "    "),
            egui::FontId::monospace(11.0),
            color,
        );
}

#[cfg(test)]
mod tests {
    use super::ink_on;
    use egui::Color32;

    #[test]
    fn ink_reads_on_light_and_dark_fills() {
        assert_eq!(
            ink_on(Color32::from_rgb(0x21, 0x1F, 0x26)),
            Color32::WHITE,
            "dark"
        );
        assert_ne!(
            ink_on(Color32::from_rgb(0xF3, 0xED, 0xF7)),
            Color32::WHITE,
            "light"
        );
    }
}
