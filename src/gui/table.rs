// ============================================================================
// Module:       gui::table
// Description:  The files view: everything touched, most changed first.
//
// Dependencies: egui, egui_material3; super::{app, marks, theme}
// ============================================================================

//! The files view: the map as a list. It holds what the map cannot, files
//! that are gone and tiles too small to read, and it can be read by
//! keyboard and screen reader.

use std::cell::Cell;
use std::sync::Arc;

use egui::{ScrollArea, Ui, vec2};
use egui_material3::tokens::{ColorRole, TypeRole};
use egui_material3::{ListItem, MaterialList};

use super::app::{Place, View};
use super::{marks, theme};

/// The most files listed.
const LISTED: usize = 300;

/// Height of a row: two dense lines and 4 dp either side.
const ROW: f32 = 44.0;

/// Draws the list; the file that was clicked.
pub(crate) fn show(ui: &mut Ui, view: &View<'_>) -> Option<Place> {
    let mut files: Vec<_> = view.heat.files.iter().collect();
    files.sort_by_key(|(path, mark)| {
        let changed = u64::from(mark.added) + u64::from(mark.removed);
        (
            std::cmp::Reverse((changed, mark.latest())),
            Arc::clone(path),
        )
    });
    if files.is_empty() {
        theme::label(
            ui,
            "No files touched yet.",
            TypeRole::BodyLarge,
            ColorRole::OnSurfaceVariant,
        );
        return None;
    }
    let clicked: Cell<Option<usize>> = Cell::new(None);
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut list = MaterialList::new()
                .id(egui::Id::unique("files"))
                .dividers(false)
                .fill_width(true);
            for (index, (path, mark)) in files.iter().take(LISTED).enumerate() {
                let name = path.rsplit('/').next().unwrap_or(path);
                let selected =
                    matches!(view.selected, Some(Place::File(chosen)) if chosen == *path);
                let letters: Vec<String> = mark
                    .agents
                    .iter()
                    .filter_map(|agent| view.board.letter_of(agent))
                    .collect();
                // A file at the root is its own path: say it once.
                let said = marks::summary(mark);
                let detail = match path.rsplit_once('/') {
                    Some((folder, _)) => format!("{folder} · {said}"),
                    None => said,
                };
                let kind = mark.kind();
                let clicked = &clicked;
                list = list.item(
                    ListItem::new(name)
                        .dense(true)
                        .selected(selected)
                        .leading_ui(vec2(16.0, 16.0), move |ui, _| marks::swatch(ui, kind))
                        .row_height(ROW)
                        .secondary_text(detail)
                        .trailing_text(letters.join(" "))
                        .on_click(move || clicked.set(Some(index))),
                );
            }
            ui.add(list);
        });
    let (path, _) = files.get(clicked.get()?)?;
    Some(Place::File(Arc::clone(path)))
}
