// ============================================================================
// Module:       crew (integration test)
// Description:  Runs agents through a stand-in for Claude Code: this program,
//               started again.
//
// Dependencies: anyhow, egui, egui_kittest, serde_json, tempfile, visual_orchestrator
// ============================================================================

//! The crew against real processes.
//!
//! Claude Code itself costs money and needs an account, so the crew is
//! given a stand-in that speaks the same protocol. It has to be a program;
//! this test is one, so it starts itself and plays the part when it sees
//! Claude Code's flags. That is why it has its own `main`.

use std::fs;
use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use anyhow::{Context as _, ensure};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use serde_json::{Value, json};
use visual_orchestrator::crew::{
    Begin, Crew, End, Mode, Order, Place, Program, Stage, new_session,
};
use visual_orchestrator::feed::{Feed, Source};
use visual_orchestrator::gui::app::App;

/// The longest anything here may take.
const PATIENCE: Duration = Duration::from_secs(20);

/// Prints one line of the protocol.
fn say(value: &Value) -> anyhow::Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{value}")?;
    out.flush()?;
    Ok(())
}

/// Plays Claude Code: what it does depends on the prompt.
fn stand_in(args: &[String]) -> anyhow::Result<ExitCode> {
    let mut log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("started.log")?;
    writeln!(log, "{}", args.join(" "))?;
    let done = |error: bool, text: &str| {
        say(&json!({"type": "result", "is_error": error, "result": text, "total_cost_usd": 0.5}))?;
        say(&json!({"type": "system", "subtype": "session_state_changed", "state": "idle"}))
    };
    let mut code = ExitCode::SUCCESS;
    for line in std::io::stdin().lock().lines() {
        let said: Value = serde_json::from_str(&line?)?;
        if let Some(prompt) = said.pointer("/message/content").and_then(Value::as_str) {
            writeln!(log, "prompt: {prompt}")?;
            match prompt {
                "ask" => say(&json!({
                    "type": "control_request", "request_id": "r1",
                    "request": {"subtype": "can_use_tool", "tool_name": "Bash",
                        "input": {"command": "ls"}}
                }))?,
                "fail" => {
                    done(true, "no credit")?;
                    code = ExitCode::FAILURE;
                }
                "hang" => {}
                _ => done(false, "done")?,
            }
        } else if let Some(answer) = said.pointer("/response/response/behavior") {
            writeln!(log, "answer: {answer}")?;
            done(false, "done")?;
        } else if said.pointer("/request/subtype") == Some(&json!("interrupt")) {
            done(true, "interrupted")?;
        }
    }
    Ok(code)
}

/// A repository with one commit, in `dir`.
fn repository(dir: &Path) -> anyhow::Result<PathBuf> {
    let root = dir.join("demo");
    fs::create_dir_all(&root)?;
    fs::write(root.join("a.txt"), "one\n")?;
    for args in [
        &["init", "-q"][..],
        &["add", "a.txt"],
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "first",
        ],
    ] {
        let status = Command::new("git").current_dir(&root).args(args).status()?;
        ensure!(status.success(), "git {args:?}");
    }
    Ok(root)
}

/// A crew whose Claude Code is this program.
fn crew() -> anyhow::Result<Crew> {
    let path = std::env::current_exe()?;
    Ok(Crew::new(
        Program {
            path,
            claude_dir: None,
        },
        || {},
    ))
}

/// Work in `root` that asks `prompt`.
fn order(root: &Path, prompt: &str) -> Order {
    Order {
        session: new_session(),
        name: prompt.to_owned(),
        prompt: prompt.to_owned(),
        root: root.to_path_buf(),
        place: Place::Here,
        begin: Begin::Fresh,
        model: None,
        mode: Mode::Ask,
        after: None,
        from: None,
    }
}

/// Waits until `ready` says so of `crew`.
fn wait(crew: &mut Crew, what: &str, ready: impl Fn(&Crew) -> bool) -> anyhow::Result<()> {
    let start = Instant::now();
    while !ready(crew) {
        crew.tick();
        ensure!(start.elapsed() < PATIENCE, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

/// Whether `session` is over, and ended like `end`.
fn ended(crew: &Crew, session: &str, end: &End) -> bool {
    crew.member(session)
        .is_some_and(|member| member.stage == Stage::Over(end.clone()))
}

/// It asks, is answered, finishes, and is resumed by the next message.
fn an_agent_is_answered_and_followed_up(root: &Path) -> anyhow::Result<()> {
    let mut crew = crew()?;
    let order = order(root, "ask");
    let id = order.session.clone();
    crew.take_on(order.clone());
    wait(&mut crew, "the request", |crew| {
        crew.member(&id)
            .is_some_and(|member| !member.asks.is_empty())
    })?;
    let ask = crew
        .member(&id)
        .and_then(|member| member.asks.first().cloned())
        .context("it asked")?;
    crew.reply(&id, &ask, &ask.allow(false));
    wait(&mut crew, "the end", |crew| ended(crew, &id, &End::Done))?;
    crew.say("more".to_owned(), order);
    wait(&mut crew, "the second end", |crew| {
        ended(crew, &id, &End::Done)
    })?;
    let log = fs::read_to_string(root.join("started.log"))?;
    ensure!(
        log.contains("answer: \"allow\""),
        "the answer arrived: {log}"
    );
    ensure!(log.contains(&format!("--resume {id}")), "it resumed: {log}");
    ensure!(log.matches("prompt: ask").count() == 1, "asked once: {log}");
    ensure!(log.contains("prompt: more"), "and was told more: {log}");
    ensure!(
        crew.member(&id).is_some_and(|member| member.cost > 0.0),
        "the cost is known"
    );
    Ok(())
}

/// Work that waits for other work starts after it, in the same worktree.
fn work_that_waits_starts_in_turn(root: &Path) -> anyhow::Result<()> {
    let mut crew = crew()?;
    crew.at_once = 1;
    let mut first = order(root, "first");
    first.place = Place::Worktree("shared".to_owned());
    let mut second = order(root, "second");
    second.place = first.place.clone();
    second.after = Some(first.session.clone());
    let (one, two) = (first.session.clone(), second.session.clone());
    crew.take_on(second);
    ensure!(crew.waiting().len() == 1, "held back");
    // Its predecessor was unknown a moment ago: it waits for a person.
    crew.forget(&two);
    let mut second = order(root, "second");
    second.place = first.place.clone();
    second.after = Some(one.clone());
    let two = second.session.clone();
    crew.take_on(first);
    crew.take_on(second);
    ensure!(crew.running() == 1, "one at a time");
    wait(&mut crew, "both", |crew| ended(crew, &two, &End::Done))?;
    let tree = root.join(".claude/worktrees/shared");
    let log = fs::read_to_string(tree.join("started.log"))?;
    let order = (log.find("prompt: first"), log.find("prompt: second"));
    ensure!(order.0.is_some() && order.0 < order.1, "in turn: {log}");
    wait(&mut crew, "the worktree", |crew| {
        crew.trees(root).iter().any(|tree| tree.files == 1)
    })
}

/// Work for later waits for its moment, then resumes the conversation.
fn work_for_later_waits_for_its_moment(root: &Path) -> anyhow::Result<()> {
    let mut crew = crew()?;
    let mut past = order(root, "");
    past.begin = Begin::Resume;
    let id = past.session.clone();
    let soon = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis(),
    )? + 400;
    crew.say_later("carry on".to_owned(), past, soon);
    crew.tick();
    ensure!(crew.next_due() == Some(soon), "it knows when");
    ensure!(crew.running() == 0, "not yet");
    ensure!(
        crew.waiting().first().map(|order| order.prompt.as_str()) == Some("carry on"),
        "what it is to say outlasts the window"
    );
    wait(&mut crew, "its moment", |crew| ended(crew, &id, &End::Done))?;
    let log = fs::read_to_string(root.join("started.log"))?;
    ensure!(log.contains(&format!("--resume {id}")), "it resumed: {log}");
    ensure!(log.contains("prompt: carry on"), "and was told: {log}");
    Ok(())
}

/// A failure is told, and nothing is built on it.
fn a_failure_holds_what_waits_for_it(root: &Path) -> anyhow::Result<()> {
    let mut crew = crew()?;
    let first = order(root, "fail");
    let mut second = order(root, "after");
    second.after = Some(first.session.clone());
    let (one, two) = (first.session.clone(), second.session.clone());
    crew.take_on(first);
    crew.take_on(second);
    wait(&mut crew, "the hold", |crew| {
        crew.member(&two)
            .is_some_and(|member| matches!(member.stage, Stage::Held(_)))
    })?;
    ensure!(
        ended(&crew, &one, &End::Failed("no credit".to_owned())),
        "it says why"
    );
    crew.start_now(&two);
    wait(&mut crew, "it anyway", |crew| ended(crew, &two, &End::Done))
}

/// Stopping is neither finishing nor failing.
fn a_stopped_agent_is_stopped(root: &Path) -> anyhow::Result<()> {
    let mut crew = crew()?;
    let order = order(root, "hang");
    let id = order.session.clone();
    crew.take_on(order);
    crew.stop(&id);
    wait(&mut crew, "the stop", |crew| {
        ended(crew, &id, &End::Stopped)
    })
}

/// A missing program is a failure that names it.
fn a_missing_program_is_named(root: &Path) -> anyhow::Result<()> {
    let program = Program {
        path: "no-such-claude".into(),
        claude_dir: None,
    };
    let mut crew = Crew::new(program, || {});
    let order = order(root, "x");
    let id = order.session.clone();
    crew.take_on(order);
    wait(&mut crew, "the failure", |crew| {
        crew.member(&id).is_some_and(|member| {
            matches!(&member.stage, Stage::Over(End::Failed(why)) if why.contains("no-such-claude"))
        })
    })
}

/// The box a prompt is typed in.
fn field<'h>(harness: &'h Harness<'_>) -> Option<egui_kittest::Node<'h>> {
    let role = egui::accesskit::Role::MultilineTextInput;
    harness.query_all_by_role(role).next()
}

/// The whole way round, by hand: fill in the form, start it, read what it
/// wants, allow it, and see it end.
fn the_window_runs_an_agent(root: &Path) -> anyhow::Result<()> {
    let claude_dir = root.with_file_name("claude");
    fs::create_dir_all(claude_dir.join("projects"))?;
    let source = Source {
        repo: root.to_path_buf(),
        claude_dir,
    };
    let shared = root.with_file_name("shared.git");
    // Whole, because a worktree would read a relative one from where it is.
    let at = shared.to_str().context("a path in Unicode")?;
    for args in [
        ["init", "--quiet", "--bare", at].as_slice(),
        &["remote", "add", "origin", at],
    ] {
        let done = Command::new("git").current_dir(root).args(args).status()?;
        ensure!(done.success(), "git {args:?} works");
    }
    let feed = Feed::open(source.clone())?;
    let program = Program {
        path: std::env::current_exe()?,
        claude_dir: None,
    };
    let mut parts = Some((source, feed, program));
    let mut app: Option<App> = None;
    let mut harness = Harness::builder()
        .with_size([1280.0, 800.0])
        .build_ui(move |ui| {
            if let Some((source, feed, program)) = parts.take() {
                app = App::watching(ui.ctx(), source, feed, program, None).ok();
            }
            if let Some(app) = &mut app {
                app.tick(ui.ctx());
                app.show(ui);
            }
        });
    let mut until = |what: &str, act: &dyn Fn(&Harness<'_>) -> bool| {
        let start = Instant::now();
        loop {
            harness.run_steps(2);
            if act(&harness) {
                return Ok(());
            }
            ensure!(start.elapsed() < PATIENCE, "waited too long for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let click = |harness: &Harness<'_>, name: &str| {
        let found = harness.query_all_by_label(name).last();
        if let Some(node) = &found {
            node.click();
        }
        found.is_some()
    };
    let seen =
        |harness: &Harness<'_>, name: &str| harness.query_all_by_label(name).next().is_some();
    until("the repository", &|h| seen(h, "demo"))?;
    until("the form", &|h| {
        let field = field(h);
        if let Some(field) = &field {
            field.click();
        }
        field.is_some()
    })?;
    until("the prompt", &|h| {
        let field = field(h);
        if let Some(field) = &field {
            field.type_text("ask");
        }
        field.is_some()
    })?;
    until("the start", &|h| click(h, "Start"))?;
    until("what it wants", &|h| {
        seen(h, "Needs you: ask") && seen(h, "Bash: ls")
    })?;
    until("the button", &|h| click(h, "Allow once"))?;
    until("its end", &|h| {
        h.query_all_by_label_contains("Merge into").next().is_some() && !seen(h, "Stop")
    })?;
    let mut trees = fs::read_dir(root.join(".claude/worktrees"))?;
    let tree = trees.next().context("it had a worktree")??.path();
    let log = fs::read_to_string(tree.join("started.log"))?;
    ensure!(log.contains("answer: \"allow\""), "it was allowed: {log}");
    // Its work is read, remarked on, and committed.
    until("the review", &|h| click(h, "Review changes"))?;
    until("a line of it", &|h| {
        let line = h.query_all_by_label_contains("Comment on line 1:").next();
        if let Some(line) = &line {
            line.click();
        }
        line.is_some()
    })?;
    until("the comment", &|h| {
        let field = field(h);
        if let Some(field) = &field {
            field.type_text("Say it shorter");
        }
        field.is_some()
    })?;
    until("it kept", &|h| click(h, "Comment"))?;
    until("it sent", &|h| click(h, "Send 1 comment"))?;
    until("it read", &|_| {
        let log = fs::read_to_string(tree.join("started.log")).unwrap_or_default();
        log.contains("started.log:1") && log.contains("Say it shorter")
    })?;
    until("the review again", &|h| {
        !seen(h, "Stop") && click(h, "Review changes")
    })?;
    // Pressed until it takes: it cannot be before the agent is known to have
    // ended.
    until("the commit", &|h| {
        click(h, "Commit 1 file");
        let status = Command::new("git")
            .current_dir(&tree)
            .args(["status", "--porcelain"])
            .output();
        status.is_ok_and(|output| output.stdout.is_empty())
    })?;
    // Then its branch goes to where the repository is shared.
    until("the push", &|h| {
        click(h, "Push the branch");
        let branches = Command::new("git")
            .arg("-C")
            .arg(&shared)
            .args(["branch", "--list", "agent/*"])
            .output();
        branches.is_ok_and(|output| !output.stdout.is_empty())
    })?;
    // Not opened, which would need GitHub: it is only written.
    until("the proposal", &|h| {
        click(h, "Open a pull request");
        seen(h, "Push and open pull request")
    })
}

/// A test, by name.
type Test = (&'static str, fn(&Path) -> anyhow::Result<()>);

/// Runs every test at once, each in a repository of its own.
fn run() -> anyhow::Result<()> {
    let tests: [Test; 7] = [
        ("window", the_window_runs_an_agent),
        ("answered", an_agent_is_answered_and_followed_up),
        ("in turn", work_that_waits_starts_in_turn),
        ("later", work_for_later_waits_for_its_moment),
        ("failure", a_failure_holds_what_waits_for_it),
        ("stopped", a_stopped_agent_is_stopped),
        ("missing", a_missing_program_is_named),
    ];
    let threads = tests.map(|(name, test)| {
        std::thread::spawn(move || {
            let temp = tempfile::tempdir()?;
            test(&repository(temp.path())?).with_context(|| name.to_owned())
        })
    });
    for thread in threads {
        match thread.join() {
            Ok(outcome) => outcome?,
            Err(_) => anyhow::bail!("a test died"),
        }
    }
    println!("{} crew tests passed", tests.len());
    Ok(())
}

fn main() -> anyhow::Result<ExitCode> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--permission-prompt-tool") {
        return stand_in(&args);
    }
    run()?;
    Ok(ExitCode::SUCCESS)
}
