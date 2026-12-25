// ============================================================================
// Module:       gui::marks
// Description:  Marks shared by every view: agent letters, swatches, wording.
//
// Dependencies: egui, egui_material3, jiff; super::theme, crate::{activity, board}
// ============================================================================

//! Marks and wording used in more than one view, so an agent or a time
//! looks the same wherever it appears.

use egui::{Align2, FontId, Painter, Pos2, Sense, Ui, vec2};
use egui_material3::MaterialTheme;
use egui_material3::tokens::ColorRole;

use super::theme;
use crate::activity::{Kind, State};
use crate::board::Mark;

/// Paints an agent's letter: a disc in inverse ink, ringed so it stands
/// clear of whatever is under it.
pub(crate) fn badge(painter: &Painter, center: Pos2, radius: f32, letter: &str) {
    let ctx = painter.ctx();
    let fill = theme::role(ctx, ColorRole::InverseSurface);
    painter.circle_filled(center, radius + 2.0, theme::role(ctx, ColorRole::Surface));
    painter.circle_filled(center, radius, fill);
    let size = if letter.len() > 1 {
        radius
    } else {
        radius * 1.25
    };
    painter.text(
        center,
        Align2::CENTER_CENTER,
        letter,
        FontId::new(
            size,
            egui_material3::tokens::typography::font_family(ctx, 700),
        ),
        theme::role(ctx, ColorRole::InverseOnSurface),
    );
}

/// An agent's letter, laid out in a row.
pub(crate) fn badge_ui(ui: &mut Ui, radius: f32, letter: &str) {
    let side = radius * 2.0 + 4.0;
    let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    badge(ui.painter(), rect.center(), radius, letter);
}

/// A kind's colour, as a rounded square, laid out in a row.
pub(crate) fn swatch(ui: &mut Ui, kind: Kind) {
    let (rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, 3.0, theme::kind(ui.ctx(), kind));
}

/// A swatch as tall as the filter chip it stands beside. A row centres each
/// widget on what is already in it, so a short first one would sit high.
pub(crate) fn legend(ui: &mut Ui, kind: Kind) {
    /// The height of a filter chip.
    const CHIP: f32 = 32.0;
    let (rect, _) = ui.allocate_exact_size(vec2(12.0, CHIP), Sense::hover());
    let square = egui::Rect::from_center_size(rect.center(), vec2(12.0, 12.0));
    ui.painter()
        .rect_filled(square, 3.0, theme::kind(ui.ctx(), kind));
}

/// The colour a state's icon takes.
pub(crate) fn state_color(ctx: &egui::Context, state: State) -> egui::Color32 {
    let theme = MaterialTheme::of(ctx);
    match state {
        State::Working => theme.color(ColorRole::Primary),
        State::Waiting => theme.color(ColorRole::Error),
        State::Idle | State::Ended => theme.color(ColorRole::OnSurfaceVariant),
    }
}

/// The icon for a state, so it is never told by colour alone.
pub(crate) fn state_icon(state: State) -> &'static str {
    match state {
        State::Working => "bolt",
        State::Waiting => "notifications_active",
        State::Idle => "bedtime",
        State::Ended => "check_circle",
    }
}

/// `time` as a clock reading, with the date when it is not today's.
pub(crate) fn clock_time(time: i64) -> String {
    let Ok(stamp) = jiff::Timestamp::from_millisecond(time) else {
        return String::new();
    };
    let zone = jiff::tz::TimeZone::system();
    let local = stamp.to_zoned_datetime(zone.clone());
    let today = jiff::Timestamp::now().to_zoned_datetime(zone).date();
    let form = if local.date() == today {
        "%H:%M:%S"
    } else {
        "%b %-d, %H:%M:%S"
    };
    local.strftime(form).to_string()
}

/// How long ago `time` was, as of `now`: near things in minutes, far ones by
/// their date.
pub(crate) fn ago(time: i64, now: i64) -> String {
    /// A day, in milliseconds.
    const DAY: i64 = 86_400_000;
    match now - time {
        ..60_000 => "now".to_owned(),
        past @ 60_000..DAY => format!("{} ago", duration(past)),
        _ => jiff::Timestamp::from_millisecond(time).map_or_else(
            |_| String::new(),
            |stamp| {
                let zone = jiff::tz::TimeZone::system();
                stamp.to_zoned_datetime(zone).strftime("%b %-d").to_string()
            },
        ),
    }
}

/// `count` things called `thing`.
pub(crate) fn count(count: usize, thing: &str) -> String {
    match count {
        1 => format!("1 {thing}"),
        _ => format!("{count} {thing}s"),
    }
}

/// A length of time in its largest whole unit.
pub(crate) fn duration(ms: i64) -> String {
    let seconds = ms.max(0) / 1000;
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3_600 => format!("{} min", seconds / 60),
        3_600..172_800 => format!("{} h {:02} min", seconds / 3_600, seconds / 60 % 60),
        _ => format!("{} days", seconds / 86_400),
    }
}

/// What happened to a place, in a line: `edited 12 times, +340 −20`.
pub(crate) fn summary(mark: &Mark) -> String {
    let mut parts: Vec<String> = Kind::ALL
        .iter()
        .rev()
        .filter_map(|kind| {
            let (_, count) = mark.of(*kind);
            let word = kind.label().to_lowercase();
            match count {
                0 => None,
                1 => Some(format!("{word} once")),
                _ => Some(format!("{word} {count} times")),
            }
        })
        .collect();
    if mark.added + mark.removed > 0 {
        parts.insert(
            1.min(parts.len()),
            format!("+{} −{}", mark.added, mark.removed),
        );
    }
    parts.join(", ")
}

/// An area's short name: `crates/strobe-app` is `strobe-app`.
pub(crate) fn short_area(area: &str) -> &str {
    area.rsplit('/').next().unwrap_or(area)
}

#[cfg(test)]
mod tests {
    use super::{duration, short_area};

    #[test]
    fn durations_use_their_largest_unit() {
        let words: Vec<String> = [900, 61_000, 3_700_000, 400_000_000]
            .into_iter()
            .map(duration)
            .collect();
        assert_eq!(words, ["0 s", "1 min", "1 h 01 min", "4 days"], "units");
    }

    #[test]
    fn a_crate_goes_by_its_own_name() {
        assert_eq!(short_area("crates/strobe-app"), "strobe-app", "nested");
        assert_eq!(short_area("docs"), "docs", "top level");
    }
}
