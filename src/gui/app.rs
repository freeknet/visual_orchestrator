// ============================================================================
// Module:       gui::app
// Description:  The window's state, and how its parts are laid out.
//
// Dependencies: egui, egui_material3, std::sync::mpsc; the sibling modules, crate::{board, feed}
// ============================================================================

//! The app.
//!
//! [`App::show`] draws one frame: it takes in what the feed has sent, works
//! out the moment being looked at, and hands a [`View`] of it to each part.
//! The parts report clicks, which are applied here once the frame is laid
//! out, so nothing changes under a part that is still drawing.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;

use egui::{Frame, Margin, Panel, Rect, Ui};
use egui_material3::tokens::ColorRole;
use egui_material3::{
    MaterialButton, MaterialChip, MaterialTopAppBar, NavigationItem, NavigationRail,
};

use super::{agents, inspector, lanes, map, marks, table, theme, transport};
use crate::activity::{Agent, Kind};
use crate::board::{Board, Heat, Scope};
use crate::feed::{self, Snapshot};
use crate::repo::Repo;
use crate::treemap::{Layout, Tree};

/// Width of the agents panel.
const SIDE: f32 = 340.0;

/// How long after its last entry an agent is still shown on the map while
/// replaying.
const LINGER_MS: i64 = 60_000;

/// Something that can be selected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// A file, by path.
    File(Arc<str>),
    /// An area, by index.
    Area(usize),
}

/// The page in the middle of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// The codebase as a map.
    Map,
    /// Agents along time.
    Lanes,
    /// Files as a list.
    Files,
}

impl Page {
    /// Every page, in the rail's order.
    const ALL: [Self; 3] = [Self::Map, Self::Lanes, Self::Files];

    /// Its icon and name in the rail.
    fn item(self) -> NavigationItem {
        match self {
            Self::Map => NavigationItem::new("dashboard", "Map"),
            Self::Lanes => NavigationItem::new("view_timeline", "Timeline"),
            Self::Files => NavigationItem::new("description", "Files"),
        }
    }
}

/// What the parts of the window draw from.
pub(crate) struct View<'a> {
    /// The data, through the scope in force.
    pub(crate) board: &'a Board,
    /// The map at [`View::moment`].
    pub(crate) heat: &'a Heat,
    /// The moment being looked at, Unix milliseconds.
    pub(crate) moment: i64,
    /// Whether that is the latest moment rather than one gone back to.
    pub(crate) following: bool,
    /// The one agent whose work is shown.
    pub(crate) only: Option<&'a Arc<str>>,
    /// What is selected.
    pub(crate) selected: Option<&'a Place>,
    /// The area filling the map.
    pub(crate) zoom: Option<usize>,
}

impl View<'_> {
    /// How long before the moment `at` was. Live, that is real time, so a
    /// tile cools while an agent thinks; in a replay it is working time, so
    /// a break does not wipe the map.
    pub(crate) fn age(&self, at: i64) -> i64 {
        if self.following && self.board.is_live() {
            self.moment - at
        } else {
            self.board.clock.working(self.moment) - self.board.clock.working(at)
        }
    }

    /// Whether `agent` was there at the moment.
    pub(crate) fn is_present(&self, agent: &Agent) -> bool {
        if self.following && self.board.is_live() {
            agent.state.is_live()
        } else {
            agent.is_session() || self.moment <= agent.last + LINGER_MS
        }
    }
}

/// The window's state.
pub struct App {
    /// Where new snapshots arrive.
    snapshots: Option<Receiver<Snapshot>>,
    /// The latest one, through the scope.
    board: Board,
    /// The repository as a tree, rebuilt when its files change.
    tree: Tree,
    /// The repository `tree` was built from.
    tree_of: Arc<Repo>,
    /// The map's geometry, and the space and zoom it was worked out for.
    layout: Option<(Rect, Option<usize>, Layout)>,
    /// The page showing: an index into [`Page::ALL`].
    page: usize,
    /// Which kinds are shown.
    kinds: [bool; 3],
    /// Dark or light.
    dark: bool,
    /// The moment gone back to; `None` follows the latest.
    playhead: Option<i64>,
    /// Whether the replay is running.
    playing: bool,
    /// Index into [`transport::SPEEDS`].
    speed: usize,
    /// The one agent whose work is shown.
    only: Option<Arc<str>>,
    /// What is selected.
    selected: Option<Place>,
    /// The area filling the map.
    zoom: Option<usize>,
    /// Whether a scope was picked by hand, or a first one has been.
    scoped: bool,
}

impl App {
    /// An app fed by `snapshots`.
    #[must_use]
    pub fn new(ctx: &egui::Context, snapshots: Receiver<Snapshot>) -> Self {
        let dark = ctx.system_theme() != Some(egui::Theme::Light);
        theme::install(ctx, dark);
        Self {
            snapshots: Some(snapshots),
            board: Board::default(),
            tree: Tree::default(),
            tree_of: Arc::default(),
            layout: None,
            page: 0,
            kinds: [true; 3],
            dark,
            playhead: None,
            playing: false,
            speed: 1,
            only: None,
            selected: None,
            zoom: None,
            scoped: false,
        }
    }

    /// An app showing one snapshot that never changes, for pictures and
    /// tests.
    #[must_use]
    pub fn with_snapshot(ctx: &egui::Context, snapshot: Snapshot, dark: bool) -> Self {
        let (_, silent) = std::sync::mpsc::channel();
        let mut app = Self::new(ctx, silent);
        app.snapshots = None;
        app.dark = dark;
        theme::apply(ctx, dark);
        app.take(snapshot);
        app
    }

    /// Turns to `page`.
    pub fn open(&mut self, page: Page) {
        self.page = Page::ALL
            .iter()
            .position(|candidate| *candidate == page)
            .unwrap_or_default();
    }

    /// Selects `place`, or nothing.
    pub fn select(&mut self, place: Option<Place>) {
        self.selected = place;
    }

    /// Goes back to a share of the way through the working time in view.
    pub fn seek_share(&mut self, share: f32) {
        let clock = &self.board.clock;
        self.playhead = Some(clock.real((clock.length() as f32 * share) as i64));
    }

    /// Looks at other sessions.
    pub fn look_at(&mut self, scope: Scope) {
        self.scoped = true;
        self.only = None;
        self.playhead = None;
        self.playing = false;
        self.board = Board::new(std::mem::take(&mut self.board.snapshot), scope);
    }

    /// Takes in a new snapshot.
    fn take(&mut self, snapshot: Snapshot) {
        let scope = if self.scoped {
            self.board.scope().clone()
        } else {
            self.scoped = !snapshot.agents.is_empty();
            Board::opening_scope(&snapshot)
        };
        if !Arc::ptr_eq(&self.tree_of, &snapshot.repo) {
            // Indices belong to the old list: keep what still means the same.
            let name = |area: usize| self.tree_of.areas.get(area).cloned();
            let find = |name: String| snapshot.repo.areas.iter().position(|a| *a == name);
            self.zoom = self.zoom.and_then(name).and_then(find);
            if let Some(Place::Area(area)) = self.selected {
                self.selected = name(area).and_then(find).map(Place::Area);
            }
            self.tree = Tree::new(&snapshot.repo);
            self.tree_of = Arc::clone(&snapshot.repo);
            self.layout = None;
        }
        self.board = Board::new(snapshot, scope);
    }

    /// Moves the replay on by the time since the last frame.
    fn advance(&mut self, ctx: &egui::Context) {
        if !self.playing {
            return;
        }
        let clock = &self.board.clock;
        let speed = transport::SPEEDS
            .get(self.speed)
            .map_or(1.0, |(_, speed)| *speed);
        let step = ctx.input(|input| input.stable_dt.min(0.1)) * speed * 1000.0;
        let from = clock.working(self.playhead.unwrap_or(i64::MAX));
        let to = from + step as i64;
        if to >= clock.length() {
            self.playing = false;
            self.playhead = None;
        } else {
            self.playhead = Some(clock.real(to));
        }
        ctx.request_repaint();
    }

    /// Draws one frame.
    pub fn show(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        // Only the newest matters: each holds everything.
        if let Some(snapshot) = self
            .snapshots
            .as_ref()
            .and_then(|snapshots| snapshots.try_iter().last())
        {
            self.take(snapshot);
        }
        self.advance(&ctx);
        let board = std::mem::take(&mut self.board);
        let moment = self.moment(&board);
        let heat = board.heat(moment, self.kinds, self.only.as_deref());
        let only = self.only.clone();
        let selected = self.selected.clone();
        let view = View {
            board: &board,
            heat: &heat,
            moment,
            following: self.playhead.is_none(),
            only: only.as_ref(),
            selected: selected.as_ref(),
            zoom: self.zoom,
        };
        let scope = self.lay_out(ui, &view);
        if view.following && board.is_live() {
            // Tiles cool with time even when nothing new arrives.
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
        self.board = board;
        if let Some(scope) = scope {
            self.look_at(scope);
        }
    }

    /// The moment being looked at. The board is passed in because it is out
    /// on loan while a frame is drawn.
    fn moment(&self, board: &Board) -> i64 {
        self.playhead.unwrap_or_else(|| {
            if board.is_live() {
                feed::now_ms()
            } else {
                // Nothing is running: the end is the last thing that
                // happened, not now.
                board.touches().next_back().map_or(0, |touch| touch.at)
            }
        })
    }

    /// Places every part of the window; the scope asked for, if one was.
    fn lay_out(&mut self, ui: &mut Ui, view: &View<'_>) -> Option<Scope> {
        let ctx = ui.ctx().clone();
        let surface = theme::role(&ctx, ColorRole::Surface);
        let plain = Frame::new().fill(surface);
        let mut scope = None;
        Panel::left("rail")
            .frame(plain)
            .exact_size(96.0)
            .resizable(false)
            .show_separator_line(false)
            .show(ui, |ui| {
                let mut rail = NavigationRail::new(&mut self.page).id_salt("pages");
                for page in Page::ALL {
                    rail = rail.item(page.item());
                }
                ui.add(rail);
            });
        Panel::top("bar")
            .frame(plain)
            .show_separator_line(false)
            .show(ui, |ui| self.bar(ui, view));
        Panel::bottom("transport")
            .frame(plain.inner_margin(Margin::symmetric(16, 8)))
            .exact_size(68.0)
            .resizable(false)
            .show_separator_line(false)
            .show(ui, |ui| {
                match transport::show(ui, view, self.playing, &mut self.speed) {
                    Some(transport::Click::Play(on)) => {
                        self.playing = on;
                        if on && self.playhead.is_none() {
                            // At the end there is nothing left to play.
                            self.playhead = Some(view.board.clock.real(0));
                        }
                    }
                    Some(transport::Click::Seek(moment)) => self.playhead = Some(moment),
                    Some(transport::Click::Follow) => {
                        self.playhead = None;
                        self.playing = false;
                    }
                    None => {}
                }
            });
        Panel::right("side")
            .frame(plain.inner_margin(Margin {
                left: 8,
                right: 16,
                top: 4,
                bottom: 0,
            }))
            .exact_size(SIDE)
            .resizable(false)
            .show_separator_line(false)
            .show(ui, |ui| {
                if let Some(place) = view.selected {
                    if inspector::show(ui, view, place) {
                        self.selected = None;
                    }
                    return;
                }
                match agents::show(ui, view) {
                    Some(agents::Click::Only(only)) => self.only = only,
                    Some(agents::Click::Scope(wanted)) => scope = Some(wanted),
                    None => {}
                }
            });
        egui::CentralPanel::default()
            .frame(plain.inner_margin(Margin {
                left: 0,
                right: 8,
                top: 0,
                bottom: 4,
            }))
            .show(ui, |ui| {
                self.filters(ui, view);
                ui.add_space(4.0);
                self.page(ui, view);
            });
        scope
    }

    /// The app bar: which repository this is.
    fn bar(&mut self, ui: &mut Ui, view: &View<'_>) {
        let repo = &view.board.snapshot.repo;
        let toggled = AtomicBool::new(false);
        let (icon, name) = if self.dark {
            ("light_mode", "Use the light theme")
        } else {
            ("dark_mode", "Use the dark theme")
        };
        let title = if repo.name.is_empty() {
            crate::NAME
        } else {
            repo.name.as_str()
        };
        let mut bar = MaterialTopAppBar::regular(title)
            .id_salt("bar")
            .action(icon, name, || toggled.store(true, Ordering::Relaxed));
        if !repo.files.is_empty() {
            bar = bar.subtitle(format!(
                "{} · {} files touched of {}",
                repo.branch,
                view.heat.files.len(),
                repo.files.len()
            ));
        }
        ui.add(bar);
        if toggled.load(Ordering::Relaxed) {
            self.dark = !self.dark;
            theme::apply(ui.ctx(), self.dark);
        }
    }

    /// The filter row, which is also the legend.
    fn filters(&mut self, ui: &mut Ui, view: &View<'_>) {
        ui.horizontal(|ui| {
            for (kind, on) in Kind::ALL.iter().zip(&mut self.kinds) {
                marks::legend(ui, *kind);
                ui.add(MaterialChip::filter(kind.label(), on));
                ui.add_space(8.0);
            }
            if let Some(only) = view.only
                && let Some(letter) = view.board.letter_of(only)
            {
                let chip = MaterialChip::input(format!("Only agent {letter}")).removable(true);
                let shown = chip.show(ui);
                if shown.removed() || shown.clicked() {
                    self.only = None;
                }
            }
            if let Some(area) = view.zoom {
                let areas = &view.board.snapshot.repo.areas;
                let name = areas.get(area).map_or("", String::as_str);
                let back = MaterialButton::text(format!("Whole map, from {name}"));
                if ui.add(back).clicked() {
                    self.zoom = None;
                }
            }
        });
    }

    /// The page showing.
    fn page(&mut self, ui: &mut Ui, view: &View<'_>) {
        let page = Page::ALL.get(self.page).copied().unwrap_or(Page::Map);
        let picked = match page {
            Page::Map => {
                let space = ui.available_rect_before_wrap();
                let fresh = self
                    .layout
                    .as_ref()
                    .is_some_and(|(at, zoom, _)| *at == space && *zoom == self.zoom);
                if !fresh {
                    let layout = self.tree.layout(space, self.zoom);
                    self.layout = Some((space, self.zoom, layout));
                }
                let click = self
                    .layout
                    .as_ref()
                    .and_then(|(_, _, layout)| map::show(ui, view, layout));
                match click {
                    Some(map::Click::Select(place)) => Some(place),
                    Some(map::Click::Zoom(zoom)) => {
                        self.zoom = zoom;
                        self.selected = None;
                        None
                    }
                    None => None,
                }
            }
            Page::Lanes => lanes::show(ui, view),
            Page::Files => table::show(ui, view),
        };
        if let Some(place) = picked {
            // A second click on the same thing puts it back.
            self.selected = (view.selected != Some(&place)).then_some(place);
        }
    }
}
