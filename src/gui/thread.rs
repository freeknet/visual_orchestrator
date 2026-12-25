// ============================================================================
// Module:       gui::thread
// Description:  One conversation: what was asked, what came of it, what it
//               waits for, and a place to reply.
//
// Dependencies: egui, egui_material3; super::{asks, desk, marks, review,
//               theme},
//               crate::{activity, crew, digest, plan, worktree}
// ============================================================================

//! One conversation, read as turns.
//!
//! A turn shows the prompt and the outcome, with the work between them
//! folded into a line of numbers. That line opens it up, and leads to the
//! map at that moment: what was said and what it did to the code are the
//! same story told twice.

use std::sync::Arc;

use egui::{Align, Layout, Panel, ScrollArea, Ui};
use egui_material3::icon::MaterialIcon;
use egui_material3::iconbutton::MaterialIconButton;
use egui_material3::tokens::{ColorRole, TypeRole};
use egui_material3::{MaterialButton, MaterialCard2, MaterialChip, MaterialInput};

use super::desk::{Act, Data, Page, is_someone_elses};
use super::{asks, marks, review, theme};
use crate::activity::{Agent, Halt, Speaker};
use crate::crew::{End, Member, Stage};
use crate::desk::Shelf;
use crate::digest::{self, Turn};
use crate::plan::Progress;
use crate::worktree::Tree;

/// Turns shown until the rest are asked for.
const RECENT: usize = 8;

/// Lines of a prompt shown while its turn is folded.
const PROMPT: usize = 5;

/// Lines of an outcome shown while its turn is folded.
const OUTCOME: usize = 10;

/// The widest a conversation is set: longer lines are hard to read.
const WIDE: f32 = 860.0;

/// Draws the conversation of `agent`; what was asked for.
pub(crate) fn show(ui: &mut Ui, data: &Data<'_>, page: &mut Page, agent: &Agent) -> Option<Act> {
    let mut act = None;
    let mut keep = |found: Option<Act>| {
        if found.is_some() {
            act = found;
        }
    };
    keep(header(ui, data, page, agent));
    keep(checkout(ui, data, page, agent));
    if let Some(work) = page.works.get_mut(&agent.key)
        && work.open
    {
        keep(review::show(ui, data, work, agent));
        return act;
    }
    let foot = Panel::bottom("reply")
        .frame(egui::Frame::new())
        .resizable(false)
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(WIDE));
            foot(ui, data, page, agent)
        });
    keep(foot.inner);
    let body = ScrollArea::vertical()
        // Each conversation keeps its own place.
        .id_salt(("thread", &agent.key))
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(WIDE));
            ui.spacing_mut().item_spacing.y = 8.0;
            turns(ui, page, agent)
        });
    keep(body.inner);
    act
}

/// Its name, where it stands, and what can be done with it.
fn header(ui: &mut Ui, data: &Data<'_>, page: &Page, agent: &Agent) -> Option<Act> {
    let mut act = None;
    let work = page.works.get(&agent.key);
    let session = || Arc::clone(&agent.session);
    let member = data.crew.member(&agent.key);
    let settled = data
        .entries
        .iter()
        .any(|entry| entry.session == agent.session && entry.shelf == Shelf::Settled);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (icon, name) = if settled {
                ("mark_email_unread", "Bring back")
            } else {
                ("done", "Settle")
            };
            if ui
                .add(MaterialIconButton::standard(icon).label(name))
                .clicked()
            {
                act = Some(Act::Settle(session(), !settled));
            }
            let brief = MaterialIconButton::standard("content_copy").label("Copy a summary");
            if ui.add(brief).clicked() {
                act = Some(Act::Brief(session()));
            }
            let terminal = MaterialIconButton::standard("terminal").label("Open a terminal there");
            if ui.add(terminal).clicked() {
                act = Some(Act::Terminal(session()));
            }
            let map = MaterialIconButton::standard("dashboard").label("Show on the map");
            if ui.add(map).clicked() {
                act = Some(Act::Map(session(), None));
            }
            if let Some(member) = member
                && member.is_running()
            {
                let stop = MaterialButton::outlined(if member.is_stopping() {
                    "Stopping"
                } else {
                    "Stop"
                })
                .leading_icon("stop")
                .enabled(!member.is_stopping());
                if ui.add(stop).clicked() {
                    act = Some(Act::Stop(session()));
                }
            }
            if let Some(work) = work
                && (work.open || work.has_changes())
            {
                let (icon, name) = if work.open {
                    ("chat", "Conversation")
                } else {
                    ("rate_review", "Review changes")
                };
                let turn = MaterialButton::filled_tonal(name).leading_icon(icon);
                if ui.add(turn).clicked() {
                    act = Some(Act::Review(session(), !work.open));
                }
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                theme::label(ui, &agent.name, TypeRole::TitleLarge, ColorRole::OnSurface);
            });
        });
    });
    let mut facts = vec![agent.state.label().to_owned()];
    facts.extend(agent.branch.clone());
    let calls = usize::try_from(agent.calls).unwrap_or(usize::MAX);
    facts.push(marks::count(calls, "tool call"));
    if let Some(member) = member
        && member.cost > 0.0
    {
        facts.push(format!("${:.2}", member.cost));
    }
    if let Some(standing) = work.and_then(|work| work.standing.as_ref()) {
        let commits = |count: u32| usize::try_from(count).unwrap_or(0);
        if let Some(ahead @ 1..) = standing.ahead {
            facts.push(format!("{} to push", commits(ahead)));
        }
        if standing.behind > 0 {
            facts.push(format!("{} to pull", commits(standing.behind)));
        }
    }
    let pull = work.and_then(|work| work.pull.as_ref());
    ui.horizontal(|ui| {
        let muted = ColorRole::OnSurfaceVariant;
        if let Some(pull) = pull {
            let text = format!("Pull request #{}: {}", pull.number, pull.standing());
            ui.hyperlink_to(text, &pull.url);
            if let Some(trouble) = pull.trouble()
                && !is_someone_elses(data, agent)
            {
                let fix = MaterialButton::text("Ask it to fix that");
                if ui.add(fix).clicked() {
                    act = Some(Act::Suggest(session(), trouble));
                }
            }
        } else if let Some(url) = &agent.talk.pull_request {
            ui.hyperlink_to("Pull request", url);
        }
        theme::label(ui, &facts.join(" · "), TypeRole::BodySmall, muted);
    });
    ui.add_space(8.0);
    act
}

/// The worktree it works in, if it has one, and what can become of it.
fn checkout(ui: &mut Ui, data: &Data<'_>, page: &mut Page, agent: &Agent) -> Option<Act> {
    let tree: &Tree = data.crew.tree_of(data.root(), agent)?;
    let mut act = None;
    let width = ui.available_width().min(WIDE);
    let idle = !agent.state.is_live() && !data.crew.is_settling(&tree.name);
    let card = MaterialCard2::filled()
        .id_salt("checkout")
        .margin(0.0)
        .width(width)
        .content(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let discard = MaterialButton::text("Throw away").enabled(idle);
                    if ui.add(discard).clicked() {
                        page.discarding = Some(tree.name.clone());
                    }
                    let branch = &data.snapshot.repo.branch;
                    let onto = if branch.is_empty() { "yours" } else { branch };
                    let merge = MaterialButton::filled_tonal(format!("Merge into {onto}"))
                        .leading_icon("merge")
                        .enabled(idle && tree.files > 0);
                    if ui.add(merge).clicked() {
                        act = Some(Act::Merge(tree.name.clone(), agent.name.clone()));
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let color = theme::role(ui.ctx(), ColorRole::OnSurfaceVariant);
                        ui.add(MaterialIcon::new("account_tree").size(18.0).color(color));
                        let what = match tree.files {
                            0 => "Nothing changed in its checkout".to_owned(),
                            files => {
                                format!("{} changed in its checkout", marks::count(files, "file"))
                            }
                        };
                        theme::label(ui, &what, TypeRole::BodyMedium, ColorRole::OnSurface);
                    });
                });
            });
        });
    ui.add(card);
    ui.add_space(8.0);
    act
}

/// The turns, oldest first.
fn turns(ui: &mut Ui, page: &mut Page, agent: &Agent) -> Option<Act> {
    let mut act = None;
    let hidden = if page.whole {
        0
    } else {
        page.turns.len().saturating_sub(RECENT)
    };
    if hidden > 0 {
        let more = MaterialButton::text(format!("Show {hidden} earlier turns"));
        if ui.add(more).clicked() {
            page.whole = true;
        }
    }
    if page.turns.is_empty() {
        let text = "Nothing has been said here yet.";
        let muted = ColorRole::OnSurfaceVariant;
        theme::label(ui, text, TypeRole::BodyMedium, muted);
    }
    let count = page.turns.len();
    for (index, turn) in page.turns.iter().enumerate().skip(hidden) {
        let key = (Arc::clone(&agent.key), turn.lines.start);
        let mut open = page.opened.contains(&key);
        let latest = index + 1 == count;
        if turn_of(ui, agent, turn, &mut open, latest) {
            act = Some(Act::Map(Arc::clone(&agent.session), Some(turn.until)));
        }
        if open {
            page.opened.insert(key);
        } else {
            page.opened.remove(&key);
        }
    }
    let steps: Vec<_> = agent.talk.plan.steps().collect();
    if agent.state.is_live() && !steps.is_empty() {
        ui.add_space(4.0);
        let muted = ColorRole::OnSurfaceVariant;
        theme::label(ui, "Its plan", TypeRole::TitleSmall, muted);
        for step in steps {
            let (icon, ink) = match step.progress {
                Progress::Done => ("check_circle", muted),
                Progress::Active => ("bolt", ColorRole::OnSurface),
                Progress::Pending => ("radio_button_unchecked", muted),
            };
            row(ui, icon, &step.text, ink);
        }
    }
    ui.add_space(8.0);
    act
}

/// A line of small text behind an icon.
fn row(ui: &mut Ui, icon: &str, text: &str, ink: ColorRole) {
    ui.horizontal_top(|ui| {
        let color = theme::role(ui.ctx(), ColorRole::OnSurfaceVariant);
        ui.add(MaterialIcon::new(icon).size(16.0).color(color));
        theme::paragraph(ui, text, TypeRole::BodySmall, ink, usize::MAX);
    });
}

/// One turn; whether it is to be shown on the map.
fn turn_of(ui: &mut Ui, agent: &Agent, turn: &Turn, open: &mut bool, latest: bool) -> bool {
    let mut map = false;
    let whole = |rows: usize| if *open { usize::MAX } else { rows };
    let (prompt_rows, outcome_rows) = (
        whole(PROMPT),
        whole(if latest { usize::MAX } else { OUTCOME }),
    );
    let width = ui.available_width();
    ui.add_space(8.0);
    if let Some(asked) = &turn.asked {
        let card = MaterialCard2::filled()
            .id_salt(("asked", turn.lines.start))
            .margin(0.0)
            .width(width)
            .content(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let when = format!("You · {}", marks::clock_time(turn.at));
                let muted = ColorRole::OnSurfaceVariant;
                theme::label(ui, &when, TypeRole::LabelMedium, muted);
                let ink = ColorRole::OnSurface;
                theme::paragraph(ui, asked, TypeRole::BodyMedium, ink, prompt_rows);
            });
        ui.add(card);
    }
    let worked = turn.lines.len() > 1 || turn.files > 0;
    ui.horizontal(|ui| {
        // Nothing has happened yet that could be unfolded.
        if !worked {
            return;
        }
        let mut facts = Vec::new();
        if turn.steps > 0 {
            facts.push(marks::count(turn.steps, "step"));
        }
        if turn.files > 0 {
            facts.push(format!(
                "{}, +{} −{}",
                marks::count(turn.files, "file"),
                turn.added,
                turn.removed
            ));
        }
        facts.push(marks::duration(turn.until - turn.at));
        let (icon, does) = if *open {
            ("expand_less", "Fold")
        } else {
            ("expand_more", "Unfold")
        };
        let fold = MaterialButton::text(facts.join(" · "))
            .leading_icon(icon)
            .label(format!("{does} this turn: {}", facts.join(", ")));
        if ui.add(fold).clicked() {
            *open = !*open;
        }
        if turn.files > 0 {
            let button = MaterialButton::text("On the map").leading_icon("dashboard");
            map = ui.add(button).clicked();
        }
    });
    if *open {
        let lines = agent.talk.lines.get(turn.lines.clone()).unwrap_or_default();
        for line in lines {
            let muted = ColorRole::OnSurfaceVariant;
            let (icon, ink) = match line.who {
                Speaker::Step => ("chevron_right", muted),
                Speaker::Note => ("info", muted),
                Speaker::Agent => ("chat", ColorRole::OnSurface),
                // Each has a place of its own in the turn.
                Speaker::You | Speaker::Question | Speaker::Answer => continue,
            };
            // The last word is the outcome, below.
            if turn.outcome.as_ref() != Some(&line.text) {
                row(ui, icon, &digest::plain(&line.text), ink);
            }
        }
    }
    for choice in &turn.choices {
        row(ui, "how_to_reg", choice, ColorRole::OnSurface);
    }
    if let Some(outcome) = &turn.outcome {
        theme::paragraph(
            ui,
            &digest::plain(outcome),
            TypeRole::BodyMedium,
            ColorRole::OnSurface,
            outcome_rows,
        );
    }
    map
}

/// What it waits for, why it stopped, and the reply.
fn foot(ui: &mut Ui, data: &Data<'_>, page: &mut Page, agent: &Agent) -> Option<Act> {
    let mut act = None;
    ui.spacing_mut().item_spacing.y = 8.0;
    ui.add_space(8.0);
    let member = data.crew.member(&agent.key);
    if let Some(ask) = member.and_then(|member| member.asks.first()) {
        let draft = page.answers.entry(ask.id.clone()).or_default();
        // One at a time: each answer may change what the next one is about.
        return asks::show(ui, &agent.session, ask, draft);
    }
    let away = is_someone_elses(data, agent);
    if let Some(member) = member
        && member.is_waiting()
    {
        return waiting(ui, member);
    }
    if let Some(halt) = &agent.talk.halt
        && !agent.state.is_working()
    {
        if let Some(found) = halted(ui, data, agent, halt, away) {
            act = Some(found);
        }
    } else if let Some(member) = member
        && let Stage::Over(End::Failed(why)) = &member.stage
    {
        theme::paragraph(ui, why, TypeRole::BodyMedium, ColorRole::Error, 6);
    }
    let running = member.is_some_and(Member::is_running);
    let hint = if away {
        "It is open in another window. Reply there, or carry on here in a copy."
    } else if running {
        "Steer it: it reads this at its next step"
    } else {
        "Follow up"
    };
    let draft = page.drafts.entry(Arc::clone(&agent.key)).or_default();
    let input = MaterialInput::outlined(draft)
        .id_salt(("reply", &agent.key))
        .placeholder(hint)
        .multiline(true)
        .min_lines(2)
        .width(ui.available_width().min(WIDE));
    let typing = ui.add(input).has_focus();
    let command = egui::Modifiers::COMMAND;
    let keyed = typing && ui.input_mut(|i| i.consume_key(command, egui::Key::Enter));
    let ready = !draft.trim().is_empty();
    let quick = if ready || away || running || agent.talk.halt.is_some() {
        &[][..]
    } else if digest::open_question(agent).is_some() {
        &["Yes, go ahead", "No, leave it"]
    } else {
        &["Keep going", "Commit this"]
    };
    let send = MaterialButton::filled(if away { "Continue in a copy" } else { "Send" })
        .leading_icon("send")
        .enabled(ready);
    let sent = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let sent = ui.add(send).clicked();
        for text in quick {
            if ui.add(MaterialChip::suggestion(*text)).clicked() {
                let text = (*text).to_owned();
                act = Some(Act::Say(Arc::clone(&agent.session), text));
            }
        }
        sent
    });
    if (sent.inner || keyed) && ready {
        let text = std::mem::take(draft).trim().to_owned();
        let session = Arc::clone(&agent.session);
        act = Some(if away {
            Act::Copy(session, text)
        } else {
            Act::Say(session, text)
        });
    }
    act
}

/// What cut it short, and the ways to set it going again.
fn halted(ui: &mut Ui, data: &Data<'_>, agent: &Agent, halt: &Halt, away: bool) -> Option<Act> {
    /// Resuming on the very second a limit lifts can still be refused.
    const MARGIN: i64 = 60_000;
    /// What it is told. It has the whole conversation to go on.
    const CARRY_ON: &str = "Carry on where you left off.";
    let mut act = None;
    theme::paragraph(ui, &halt.why, TypeRole::BodyMedium, ColorRole::Error, 4);
    if away {
        // It has to be set going in its own window.
        return None;
    }
    let session = || Arc::clone(&agent.session);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let now = MaterialButton::filled("Carry on").leading_icon("play_arrow");
        if ui.add(now).clicked() {
            act = Some(Act::Say(session(), CARRY_ON.to_owned()));
        }
        let lifts = halt.lifts.map(|lifts| lifts + MARGIN);
        if let Some(lifts) = lifts.filter(|lifts| *lifts > data.now) {
            let text = format!("Carry on at {}", marks::clock_time(lifts));
            let later = MaterialButton::filled_tonal(text).leading_icon("schedule");
            if ui.add(later).clicked() {
                act = Some(Act::Later(session(), CARRY_ON.to_owned(), lifts));
            }
        }
    });
    act
}

/// Something it is to be told that has yet to be.
fn waiting(ui: &mut Ui, member: &Member) -> Option<Act> {
    let mut act = None;
    let when = member.order.from.map_or_else(
        || "Waiting for its turn".to_owned(),
        |from| format!("Carries on at {}", marks::clock_time(from)),
    );
    theme::label(ui, &when, TypeRole::BodyMedium, ColorRole::OnSurface);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let start = MaterialButton::filled_tonal("Now").leading_icon("play_arrow");
        if ui.add(start).clicked() {
            act = Some(Act::Start(member.order.session.clone()));
        }
        if ui.add(MaterialButton::text("Not at all")).clicked() {
            act = Some(Act::Forget(member.order.session.clone()));
        }
    });
    act
}
