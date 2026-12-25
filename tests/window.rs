// ============================================================================
// Module:       window (integration test)
// Description:  Drives the window headlessly: pages, selection, live updates.
//
// Dependencies: anyhow, egui, egui_kittest, visual_orchestrator
// ============================================================================

//! The window as a person uses it: find a control by its name, click it,
//! and read what the window then says.

use std::path::Path;
use std::sync::{Arc, mpsc};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use visual_orchestrator::activity::{
    Agent, Halt, Kind, Line, Speaker, State, Talk, Target, Touch, Via,
};
use visual_orchestrator::feed::{Snapshot, now_ms};
use visual_orchestrator::gui::app::App;
use visual_orchestrator::repo::Repo;

/// The one file these sessions touch.
const FILE: &str = "crates/core/src/lib.rs";

/// A repository with two files and nobody in it.
fn quiet() -> Snapshot {
    let files = vec![(FILE.to_owned(), 4_000), ("README.md".to_owned(), 900)];
    Snapshot {
        repo: Arc::new(Repo::from_files(Path::new("/demo"), files)),
        ..Snapshot::default()
    }
}

/// The same repository with a session called `name` editing [`FILE`].
fn busy(name: &str, state: State) -> Snapshot {
    let now = now_ms();
    let mut snapshot = quiet();
    snapshot.agents.push(Agent {
        key: "s1".into(),
        session: "s1".into(),
        name: name.to_owned(),
        role: None,
        state,
        branch: None,
        prompt: None,
        doing: None,
        first: now - 60_000,
        last: now,
        calls: 1,
        talk: Talk::default(),
    });
    snapshot.touches.push(Touch {
        at: now - 1_000,
        agent: "s1".into(),
        path: FILE.into(),
        target: Target::File,
        kind: Kind::Edit,
        via: Via::Tool,
        added: 3,
        removed: 1,
        diff: Arc::from(["@@ line 1".to_owned(), "+new".to_owned()]),
    });
    snapshot
}

/// A window fed by the returned sender.
fn window() -> (mpsc::Sender<Snapshot>, Harness<'static>) {
    let (send, receive) = mpsc::channel();
    let mut receive = Some(receive);
    let mut app: Option<App> = None;
    let mut harness = Harness::builder()
        .with_size([1280.0, 800.0])
        .build_ui(move |ui| {
            if let Some(receive) = receive.take() {
                app = Some(App::new(ui.ctx(), receive));
            }
            if let Some(app) = &mut app {
                app.tick(ui.ctx());
                app.show(ui);
            }
        });
    harness.run_steps(3);
    (send, harness)
}

#[test]
fn an_empty_window_says_what_to_do() -> anyhow::Result<()> {
    let (send, mut harness) = window();
    send.send(quiet())?;
    harness.run_steps(3);
    harness.get_by_label("Map").click();
    harness.run_steps(3);
    let help = harness.query_by_label_contains("No Claude Code session is running");
    assert!(help.is_some(), "it explains itself");
    assert!(
        harness.query_by_label("Waiting").is_some(),
        "and gives no time, for there is none to give"
    );
    Ok(())
}

#[test]
fn a_session_that_starts_appears_by_itself() -> anyhow::Result<()> {
    let (send, mut harness) = window();
    send.send(quiet())?;
    harness.run_steps(3);
    harness.get_by_label("Map").click();
    harness.run_steps(3);
    assert!(
        harness.query_by_label("Agent A: Tidy core").is_none(),
        "nobody yet"
    );
    send.send(busy("Tidy core", State::Working))?;
    harness.run_steps(3);
    assert!(
        harness.query_by_label("Agent A: Tidy core").is_some(),
        "its card is there"
    );
    assert!(harness.query_by_label("Running now").is_some(), "as live");
    Ok(())
}

#[test]
fn a_file_in_the_list_opens_its_details_and_closes_again() -> anyhow::Result<()> {
    let (send, mut harness) = window();
    send.send(busy("Tidy core", State::Ended))?;
    harness.run_steps(3);
    harness.get_by_label("Files").click();
    harness.run_steps(3);
    harness
        .get_by_role_and_label(egui::accesskit::Role::ListItem, "lib.rs")
        .click();
    harness.run_steps(3);
    assert!(
        harness.query_by_label(FILE).is_some(),
        "the panel gives the whole path"
    );
    harness.get_by_label("Back to agents").click();
    harness.run_steps(3);
    assert!(
        harness.query_by_label("Agent A: Tidy core").is_some(),
        "the agents are back"
    );
    Ok(())
}

#[test]
fn turning_every_kind_off_leaves_nothing_in_the_list() -> anyhow::Result<()> {
    let (send, mut harness) = window();
    send.send(busy("Tidy core", State::Ended))?;
    harness.run_steps(3);
    harness.get_by_label("Files").click();
    harness.run_steps(3);
    harness.get_by_label("Edited").click();
    harness.run_steps(3);
    assert!(
        harness.query_by_label("No files touched yet.").is_some(),
        "the only touch was an edit"
    );
    Ok(())
}

/// The same, with the session having said `lines`.
fn talk(state: State, lines: &[(Speaker, &str)]) -> Snapshot {
    let mut snapshot = busy("Tidy core", state);
    let now = now_ms();
    if let Some(agent) = snapshot.agents.first_mut() {
        let lines = lines.iter().zip(1..).map(|((who, text), at)| Line {
            at: now - 60_000 + at,
            who: *who,
            text: (*text).into(),
        });
        agent.talk.lines = Arc::new(lines.collect());
    }
    snapshot
}

#[test]
fn a_question_nobody_answered_is_on_the_desk_until_it_is_settled() -> anyhow::Result<()> {
    let (send, mut harness) = window();
    send.send(talk(
        State::Ended,
        &[
            (Speaker::You, "Tidy the core"),
            (Speaker::Step, "Read lib.rs"),
            (Speaker::Agent, "Tidied. Shall I push it?"),
        ],
    ))?;
    harness.run_steps(3);
    harness.get_by_label("Needs you: Tidy core").click();
    harness.run_steps(3);
    assert!(
        harness.query_by_label("Tidied. Shall I push it?").is_some(),
        "the outcome is there to read"
    );
    assert!(
        harness
            .query_by_label_contains("Unfold this turn: 1 step")
            .is_some(),
        "and the work is folded"
    );
    harness.get_by_label("Settle").click();
    harness.run_steps(3);
    assert!(
        harness.query_by_label("Settled: Tidy core").is_some(),
        "it has moved"
    );
    assert!(
        harness.query_by_label("Nothing needs you").is_some(),
        "and the desk is clear"
    );
    Ok(())
}

#[test]
fn a_click_on_the_words_of_a_card_opens_it() -> anyhow::Result<()> {
    let (send, mut harness) = window();
    let said = [(Speaker::You, "Tidy"), (Speaker::Agent, "Tidied the core.")];
    send.send(talk(State::Ended, &said))?;
    harness.run_steps(3);
    harness.get_by_label("Tidied the core.").click();
    harness.run_steps(3);
    assert!(
        harness.query_by_label("Settle").is_some(),
        "the words are part of the card"
    );
    Ok(())
}

#[test]
fn work_cut_short_by_a_limit_can_be_carried_on_when_it_lifts() -> anyhow::Result<()> {
    let (send, mut harness) = window();
    let mut snapshot = talk(State::Ended, &[(Speaker::You, "Tidy the core")]);
    if let Some(agent) = snapshot.agents.first_mut() {
        agent.talk.halt = Some(Halt {
            why: "You have reached your limit".into(),
            lifts: Some(now_ms() + 3_600_000),
        });
    }
    send.send(snapshot)?;
    harness.run_steps(3);
    harness.get_by_label("Needs you: Tidy core").click();
    harness.run_steps(3);
    assert!(
        harness.query_by_label("Carry on").is_some(),
        "at once, if you like"
    );
    harness.get_by_label_contains("Carry on at").click();
    harness.run_steps(3);
    assert!(
        harness.query_by_label("Needs you: Tidy core").is_none(),
        "it no longer wants anything"
    );
    harness.get_by_label("Not at all").click();
    harness.run_steps(3);
    assert!(
        harness.query_by_label("Needs you: Tidy core").is_some(),
        "and does again once that is called off"
    );
    Ok(())
}

#[test]
fn what_is_said_most_often_is_one_click() -> anyhow::Result<()> {
    let (send, mut harness) = window();
    let mut said = vec![(Speaker::You, "Tidy"), (Speaker::Agent, "Shall I push it?")];
    send.send(talk(State::Ended, &said))?;
    harness.run_steps(3);
    harness.get_by_label("Needs you: Tidy core").click();
    harness.run_steps(3);
    assert!(
        harness.query_by_label("Yes, go ahead").is_some(),
        "a question can be answered"
    );
    said.pop();
    said.push((Speaker::Agent, "Tidied."));
    send.send(talk(State::Ended, &said))?;
    harness.run_steps(3);
    assert!(
        harness.query_by_label("Keep going").is_some(),
        "and work continued"
    );
    Ok(())
}

#[test]
fn a_session_open_elsewhere_is_carried_on_only_in_a_copy() -> anyhow::Result<()> {
    let (send, mut harness) = window();
    send.send(talk(State::Working, &[(Speaker::You, "Tidy the core")]))?;
    harness.run_steps(3);
    harness.get_by_label("Working: Tidy core").click();
    harness.run_steps(3);
    assert!(
        harness.query_by_label("Continue in a copy").is_some(),
        "two processes must not write one conversation"
    );
    assert!(
        harness.query_by_label("Send").is_none(),
        "so no plain reply"
    );
    assert!(
        harness.query_by_label("Stop").is_none(),
        "nor is it ours to stop"
    );
    Ok(())
}
