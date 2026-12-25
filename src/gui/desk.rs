// ============================================================================
// Module:       gui::desk
// Description:  The desk page: every conversation by what it needs, beside the
//               one being read.
//
// Dependencies: egui, egui_material3; super::{asks, launch, marks, review, theme,
//               thread}, crate::{activity, crew, desk, digest, editor, feed, forge}
// ============================================================================

//! The desk page.
//!
//! The list on the left is the inbox: conversations on their shelves, work
//! that has yet to start, and other repositories. The rest is one
//! conversation, or the form that starts a new one. Everything a click asks
//! for comes back as an [`Act`], which the app carries out.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{Frame, Margin, Panel, ScrollArea, Ui, vec2};
use egui_material3::icon::MaterialIcon;
use egui_material3::iconbutton::MaterialIconButton;
use egui_material3::tokens::{ColorRole, TypeRole};
use egui_material3::{
    ListItem, MaterialButton, MaterialCard2, MaterialInput, MaterialList, MaterialProgress,
};
use serde_json::Value;

use super::review::Work;
use super::{asks, launch, marks, theme, thread};
use crate::activity::{Agent, State};
use crate::crew::{Crew, Member, Order, Stage};
use crate::desk::{Entry, Shelf};
use crate::digest::{self, Hit, Turn};
use crate::editor::Editor;
use crate::feed::Snapshot;
use crate::forge::Proposal;
use crate::wire::Ask;

/// Width of the list.
const LIST: f32 = 400.0;

/// Settled conversations listed until more are asked for.
const SETTLED: usize = 12;

/// Something a click asks the app to do.
pub(crate) enum Act {
    /// Read this conversation.
    Open(Arc<str>),
    /// Fill in a new piece of work.
    Compose,
    /// Take on a new piece of work.
    Launch(Order),
    /// Say something to a session.
    Say(Arc<str>, String),
    /// Say it to a copy of a session.
    Copy(Arc<str>, String),
    /// Answer a request.
    Reply(Arc<str>, Ask, Value),
    /// Stop an agent.
    Stop(Arc<str>),
    /// Start waiting work now.
    Start(String),
    /// Drop waiting work.
    Forget(String),
    /// Change how many work at once.
    AtOnce(usize),
    /// Call a conversation settled, or not.
    Settle(Arc<str>, bool),
    /// Show a session on the map, at a moment or as it is.
    Map(Arc<str>, Option<i64>),
    /// Merge a worktree, for the task it was for.
    Merge(String, String),
    /// Throw a worktree away.
    Discard(String),
    /// Copy a conversation's digest to the clipboard.
    Brief(Arc<str>),
    /// Look at another repository.
    Watch(PathBuf),
    /// Say it to a session at a later moment, Unix milliseconds.
    Later(Arc<str>, String, i64),
    /// Write, but do not send, a reply to a session.
    Suggest(Arc<str>, String),
    /// Open or close the review of a session's changes.
    Review(Arc<str>, bool),
    /// Commit these files of a session's checkout, with this message.
    Commit(Arc<str>, Vec<String>, String),
    /// Push the branch of a session's checkout.
    Push(Arc<str>),
    /// Start writing a pull request for a session's work.
    Draft(Arc<str>),
    /// Open it.
    Propose(Arc<str>, Proposal),
    /// Copy text to the clipboard.
    Clip(String),
    /// Open a file in the editor, at a line.
    Edit(PathBuf, Option<u32>),
    /// Open a terminal where a session works.
    Terminal(Arc<str>),
    /// Fetch the repository's issues.
    Issues,
}

/// What the page draws from.
pub(crate) struct Data<'a> {
    /// Everything known.
    pub(crate) snapshot: &'a Snapshot,
    /// The conversations on their shelves.
    pub(crate) entries: &'a [Entry],
    /// The agents this window runs.
    pub(crate) crew: &'a Crew,
    /// The editor files are opened in.
    pub(crate) editor: Option<&'a Editor>,
    /// Now, Unix milliseconds.
    pub(crate) now: i64,
}

impl<'a> Data<'a> {
    /// The session called `session`.
    pub(crate) fn agent(&self, session: &str) -> Option<&'a Agent> {
        self.snapshot
            .agents
            .iter()
            .find(|agent| agent.key.as_ref() == session)
    }

    /// The repository's root.
    pub(crate) fn root(&self) -> &'a Path {
        &self.snapshot.repo.root
    }
}

/// What the page remembers between frames.
#[derive(Default)]
pub(crate) struct Page {
    /// The conversation being read; `None` shows the form.
    pub(crate) open: Option<Arc<str>>,
    /// Its turns, worked out when it or the data changes.
    pub(crate) turns: Vec<Turn>,
    /// What is being searched for.
    pub(crate) query: String,
    /// What the search found, and what it was for.
    hits: (String, Vec<Hit>),
    /// Whether every settled conversation is listed.
    all: bool,
    /// Replies being written, by session.
    pub(crate) drafts: HashMap<Arc<str>, String>,
    /// Answers being chosen, by request.
    pub(crate) answers: HashMap<String, asks::Draft>,
    /// Turns opened up, by session and their first line.
    pub(crate) opened: HashSet<(Arc<str>, usize)>,
    /// Whether the conversation is shown from its start.
    pub(crate) whole: bool,
    /// The worktree about to be thrown away.
    pub(crate) discarding: Option<String>,
    /// The form.
    pub(crate) form: launch::Form,
    /// What is known of each session's checkout.
    pub(crate) works: HashMap<Arc<str>, Work>,
}

impl Page {
    /// Turns to `session`, or to the form.
    pub(crate) fn open(&mut self, session: Option<Arc<str>>) {
        if self.open != session {
            self.open = session;
            self.whole = false;
            self.turns.clear();
        }
    }

    /// Works out again what depends on `snapshot`.
    pub(crate) fn refresh(&mut self, snapshot: &Snapshot) {
        self.turns = self
            .open
            .as_ref()
            .and_then(|open| snapshot.agents.iter().find(|agent| agent.key == *open))
            .map(|agent| digest::turns(agent, touches_of(snapshot, agent)))
            .unwrap_or_default();
        self.hits.0.clear();
        self.search(snapshot);
    }

    /// Searches again if what is searched for has changed.
    fn search(&mut self, snapshot: &Snapshot) {
        if self.hits.0 != self.query {
            self.hits = (self.query.clone(), digest::find(snapshot, &self.query));
        }
    }
}

/// The touches of `agent` and its subagents, oldest first.
pub(crate) fn touches_of<'a>(
    snapshot: &'a Snapshot,
    agent: &Agent,
) -> impl Iterator<Item = &'a crate::activity::Touch> {
    let team: HashSet<&str> = snapshot
        .agents
        .iter()
        .filter(|other| other.session == agent.session)
        .map(|other| other.key.as_ref())
        .collect();
    snapshot
        .touches
        .iter()
        .filter(move |touch| team.contains(touch.agent.as_ref()))
}

/// Draws the page; what was asked for.
pub(crate) fn show(ui: &mut Ui, data: &Data<'_>, page: &mut Page) -> Option<Act> {
    page.search(data.snapshot);
    let plain = Frame::new().fill(theme::role(ui.ctx(), ColorRole::Surface));
    let listed = Panel::left("inbox")
        .frame(plain.inner_margin(Margin {
            left: 0,
            right: 12,
            top: 0,
            bottom: 0,
        }))
        .exact_size(LIST)
        .resizable(false)
        .show_separator_line(false)
        .show(ui, |ui| list(ui, data, page))
        .inner;
    let read = egui::CentralPanel::default()
        .frame(plain.inner_margin(Margin {
            left: 12,
            right: 24,
            top: 0,
            bottom: 12,
        }))
        .show(ui, |ui| {
            let open = page.open.clone();
            match open.and_then(|open| data.agent(&open)) {
                Some(agent) => thread::show(ui, data, page, agent),
                None => launch::show(ui, data, &mut page.form),
            }
        })
        .inner;
    listed.or(read)
}

/// The inbox.
fn list(ui: &mut Ui, data: &Data<'_>, page: &mut Page) -> Option<Act> {
    let mut act = None;
    ui.horizontal(|ui| {
        let new = MaterialButton::filled("New agent").leading_icon("add");
        if ui.add(new).clicked() {
            act = Some(Act::Compose);
        }
        ui.add(
            MaterialInput::outlined(&mut page.query)
                .id_salt("search")
                .placeholder("Search conversations")
                .leading_icon("search")
                .density(-3)
                .width(ui.available_width()),
        );
    });
    ui.add_space(8.0);
    ScrollArea::vertical()
        .id_salt("inbox")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            // A click on a card's words is a click on the card, not the
            // start of a selection.
            ui.style_mut().interaction.selectable_labels = false;
            if !page.query.trim().is_empty() {
                if let Some(found) = results(ui, data, page) {
                    act = Some(found);
                }
                return;
            }
            for shelf in Shelf::ALL {
                if let Some(found) = shelf_of(ui, data, page, shelf) {
                    act = Some(found);
                }
                if shelf == Shelf::Working
                    && let Some(found) = waiting(ui, data)
                {
                    act = Some(found);
                }
            }
            if let Some(found) = elsewhere(ui, data) {
                act = Some(found);
            }
        });
    act
}

/// A heading in the list.
fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(6.0);
    theme::label(ui, text, TypeRole::TitleSmall, ColorRole::OnSurfaceVariant);
}

/// One shelf.
fn shelf_of(ui: &mut Ui, data: &Data<'_>, page: &mut Page, shelf: Shelf) -> Option<Act> {
    let entries: Vec<&Entry> = data
        .entries
        .iter()
        .filter(|entry| entry.shelf == shelf)
        .collect();
    if entries.is_empty() {
        if shelf == Shelf::NeedsYou {
            heading(ui, "Nothing needs you");
        }
        return None;
    }
    heading(ui, &format!("{} ({})", shelf.label(), entries.len()));
    let mut act = None;
    let most = if shelf == Shelf::Settled && !page.all {
        SETTLED
    } else {
        entries.len()
    };
    for entry in entries.iter().take(most) {
        if let Some(agent) = data.agent(&entry.session)
            && card(
                ui,
                data,
                entry,
                agent,
                page.open.as_ref() == Some(&entry.session),
            )
        {
            act = Some(Act::Open(Arc::clone(&entry.session)));
        }
    }
    if entries.len() > most {
        let more = MaterialButton::text(format!("Show {} more", entries.len() - most));
        if ui.add(more).clicked() {
            page.all = true;
        }
    }
    act
}

/// One conversation; whether it was clicked.
fn card(ui: &mut Ui, data: &Data<'_>, entry: &Entry, agent: &Agent, open: bool) -> bool {
    let settled = entry.shelf == Shelf::Settled;
    let width = ui.available_width();
    let card = MaterialCard2::filled()
        .id_salt(&entry.session)
        .clickable(true)
        .selected(open)
        .label(format!("{}: {}", entry.shelf.label(), agent.name))
        .margin(0.0)
        .width(width)
        .content(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
            ui.horizontal(|ui| {
                let (icon, color) = match entry.shelf {
                    Shelf::NeedsYou => ("notifications_active", ColorRole::Error),
                    Shelf::Working => ("bolt", ColorRole::Primary),
                    Shelf::News => ("mark_email_unread", ColorRole::Primary),
                    Shelf::Settled => ("done", ColorRole::OnSurfaceVariant),
                };
                let color = theme::role(ui.ctx(), color);
                ui.add(MaterialIcon::new(icon).size(18.0).color(color));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // The mark of the open one goes in that corner.
                    let when = if open {
                        String::new()
                    } else {
                        marks::ago(agent.last, data.now)
                    };
                    ui.add_space(if open { 24.0 } else { 0.0 });
                    theme::label(ui, &when, TypeRole::BodySmall, ColorRole::OnSurfaceVariant);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        theme::label(ui, &agent.name, TypeRole::TitleSmall, ColorRole::OnSurface);
                    });
                });
            });
            if !entry.line.is_empty() {
                let color = if settled {
                    ColorRole::OnSurfaceVariant
                } else {
                    ColorRole::OnSurface
                };
                let rows = if settled { 1 } else { 3 };
                theme::paragraph(ui, &entry.line, TypeRole::BodySmall, color, rows);
            }
            let (done, total) = agent.talk.plan.count();
            if total > 0 && entry.shelf == Shelf::Working {
                ui.horizontal(|ui| {
                    ui.add(
                        MaterialProgress::linear()
                            .value(done as f32 / total as f32)
                            .width(120.0)
                            .label("Steps done"),
                    );
                    let text = format!("{done} of {total} steps");
                    theme::label(ui, &text, TypeRole::BodySmall, ColorRole::OnSurfaceVariant);
                });
            }
            if let Some(clash) = entry.clashes.first() {
                let name = clash.path.rsplit('/').next().unwrap_or(&clash.path);
                let more = match entry.clashes.len() {
                    1 => String::new(),
                    count => format!(", and {} more", count - 1),
                };
                let text = format!("{name} is being changed by {} too{more}", clash.with);
                ui.horizontal(|ui| {
                    let color = theme::role(ui.ctx(), ColorRole::Error);
                    ui.add(MaterialIcon::new("warning").size(16.0).color(color));
                    theme::label(ui, &text, TypeRole::BodySmall, ColorRole::Error);
                });
            }
        });
    ui.add(card).clicked()
}

/// Work that has yet to start.
fn waiting(ui: &mut Ui, data: &Data<'_>) -> Option<Act> {
    let waiting: Vec<&Member> = data
        .crew
        .members()
        .iter()
        .filter(|member| member.is_waiting() && member.order.root == data.root())
        .collect();
    if waiting.is_empty() {
        return None;
    }
    let mut act = None;
    heading(ui, &format!("Up next ({})", waiting.len()));
    for member in waiting {
        let first = member
            .order
            .after
            .as_ref()
            .and_then(|after| data.crew.member(after));
        let why = match (&member.stage, first) {
            (Stage::Held(why), _) => why.clone(),
            (Stage::Queued, Some(first)) => format!("After {}", first.order.name),
            (Stage::Queued, None) if member.order.from > Some(data.now) => {
                format!("At {}", marks::clock_time(member.order.from.unwrap_or(0)))
            }
            (Stage::Queued | Stage::Running | Stage::Over(_), _) => "Waiting for room".to_owned(),
        };
        let session = &member.order.session;
        let width = ui.available_width();
        let card = MaterialCard2::outlined()
            .id_salt(session)
            .margin(0.0)
            .width(width)
            .content(|ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let name = &member.order.name;
                        let drop =
                            MaterialIconButton::standard("close").label(format!("Drop {name}"));
                        if ui.add(drop).clicked() {
                            act = Some(Act::Forget(session.clone()));
                        }
                        let start = MaterialIconButton::standard("play_arrow")
                            .label(format!("Start {name} now"));
                        if ui.add(start).clicked() {
                            act = Some(Act::Start(session.clone()));
                        }
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            theme::label(ui, name, TypeRole::TitleSmall, ColorRole::OnSurface);
                            let muted = ColorRole::OnSurfaceVariant;
                            theme::label(ui, &why, TypeRole::BodySmall, muted);
                        });
                    });
                });
            });
        ui.add(card);
    }
    act
}

/// What the search found.
fn results(ui: &mut Ui, data: &Data<'_>, page: &Page) -> Option<Act> {
    let hits = &page.hits.1;
    let title = match hits.len() {
        0 => "No conversation says that".to_owned(),
        1 => "1 conversation".to_owned(),
        count => format!("{count} conversations"),
    };
    heading(ui, &title);
    let clicked: Cell<Option<usize>> = Cell::new(None);
    let mut list = MaterialList::new()
        .id(egui::Id::unique("hits"))
        .fill_width(true);
    for (index, hit) in hits.iter().enumerate() {
        let name = data
            .agent(&hit.session)
            .map_or("", |agent| agent.name.as_str());
        let clicked = &clicked;
        list = list.item(
            ListItem::new(name)
                .selected(page.open.as_ref() == Some(&hit.session))
                .secondary_text(format!(
                    "{} · {}",
                    marks::ago(hit.at, data.now),
                    hit.excerpt
                ))
                .on_click(move || clicked.set(Some(index))),
        );
    }
    if !hits.is_empty() {
        ui.add(list);
    }
    let hit = hits.get(clicked.get()?)?;
    Some(Act::Open(Arc::clone(&hit.session)))
}

/// Other repositories, to switch to.
fn elsewhere(ui: &mut Ui, data: &Data<'_>) -> Option<Act> {
    let others = &data.snapshot.elsewhere;
    if others.is_empty() {
        return None;
    }
    heading(ui, "Other repositories");
    let clicked: Cell<Option<usize>> = Cell::new(None);
    let mut list = MaterialList::new()
        .id(egui::Id::unique("elsewhere"))
        .fill_width(true);
    for (index, other) in others.iter().enumerate() {
        let name = other
            .root
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        // This window's own agents ask here, not in a window of their own.
        let asking = data
            .crew
            .members()
            .iter()
            .filter(|member| member.order.root == other.root && !member.asks.is_empty())
            .count();
        let waiting = other.waiting.max(asking);
        let (icon, said) = match (waiting, other.live) {
            (0, 0) => ("folder", marks::ago(other.last, data.now)),
            (0, live) => ("sensors", format!("{live} open")),
            (waiting, live) => (
                "notifications_active",
                format!("{waiting} of {live} need you"),
            ),
        };
        let clicked = &clicked;
        list = list.item(
            ListItem::new(name)
                .leading_icon(icon)
                .secondary_text(said)
                .on_click(move || clicked.set(Some(index))),
        );
    }
    ui.add(list);
    let other = others.get(clicked.get()?)?;
    Some(Act::Watch(other.root.clone()))
}

/// Whether `agent` runs in a window of its own, where it has to be answered.
pub(crate) fn is_someone_elses(data: &Data<'_>, agent: &Agent) -> bool {
    let ours = data.crew.member(&agent.key).is_some_and(Member::is_running);
    match agent.state {
        State::Working | State::Waiting | State::Idle => !ours,
        State::Ended => false,
    }
}
