// ============================================================================
// Module:       screenshot (example)
// Description:  Renders every page headlessly to PNG files, from a real
//               repository's sessions.
//
// Dependencies: anyhow, egui_kittest (headless harness and wgpu renderer),
//               visual_orchestrator
// ============================================================================

//! `cargo run --example screenshot -- <repository> [out folder] [session name]`
//!
//! Drives the real app, so a picture is what the window shows. The output
//! folder defaults to `target/screenshots`: these are build output, not
//! files to keep.

use std::path::PathBuf;

use anyhow::Context as _;
use visual_orchestrator::board::Scope;
use visual_orchestrator::cli::Cli;
use visual_orchestrator::feed::{Feed, Snapshot};
use visual_orchestrator::gui::app::{App, Page, Place};

/// One picture.
struct Shot {
    /// Its file name, without the extension.
    name: &'static str,
    /// The page to turn to.
    page: Page,
    /// Dark or light.
    dark: bool,
    /// How far through the session.
    share: Option<f32>,
    /// A file to select.
    file: Option<&'static str>,
    /// Whether to open the session on the desk.
    read: bool,
}

/// Renders `shot` of `snapshot`.
fn render(
    shot: &Shot,
    snapshot: &Snapshot,
    scope: Option<&Scope>,
) -> anyhow::Result<image::RgbaImage> {
    let snapshot = snapshot.clone();
    let scope = scope.cloned();
    let mut app: Option<App> = None;
    let mut harness = egui_kittest::Harness::builder()
        .with_size([1480.0, 920.0])
        .wgpu()
        .build_ui(move |ui| {
            let app = app.get_or_insert_with(|| {
                let mut app = App::with_snapshot(ui.ctx(), snapshot.clone(), shot.dark);
                if let Some(scope) = &scope {
                    app.look_at(scope.clone());
                }
                app.open(shot.page);
                if shot.read
                    && let Some(agent) = snapshot.agents.iter().find(|a| match &scope {
                        Some(Scope::Session(session)) => a.key == *session,
                        Some(Scope::Live) | None => a.is_session(),
                    })
                {
                    app.read(agent.session.clone());
                }
                if let Some(share) = shot.share {
                    app.seek_share(share);
                }
                app.select(shot.file.map(|path| Place::File(path.into())));
                app
            });
            app.show(ui);
        });
    harness.run_steps(8);
    harness.render().map_err(|error| anyhow::anyhow!("{error}"))
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let repo = args.next().context("name a repository")?;
    let out = args
        .next()
        .unwrap_or_else(|| PathBuf::from("target/screenshots"));
    let session = std::env::args().nth(3);
    std::fs::create_dir_all(&out)?;
    let cli = Cli {
        repo,
        claude_dir: None,
        claude: None,
        editor: None,
        once: false,
    };
    let snapshot = Feed::open(cli.source()?)?.poll()?;
    let scope = match session {
        Some(name) => {
            let agent = snapshot
                .agents
                .iter()
                .find(|agent| agent.is_session() && agent.name.contains(&name))
                .with_context(|| format!("no session is called {name}"))?;
            Some(Scope::Session(std::sync::Arc::clone(&agent.session)))
        }
        None => None,
    };
    let edited = "crates/strobe-gfx/src/vr.rs";
    let shot = |name, page, dark, share, file| Shot {
        name,
        page,
        dark,
        share,
        file,
        read: name == "desk-thread",
    };
    for shot in [
        shot("desk-new", Page::Desk, true, None, None),
        shot("desk-thread", Page::Desk, false, None, None),
        shot("map-dark", Page::Map, true, None, None),
        shot("map-light", Page::Map, false, Some(0.5), None),
        shot("map-file", Page::Map, true, Some(0.7), Some(edited)),
        shot("lanes", Page::Lanes, true, Some(0.6), None),
        shot("files", Page::Files, false, None, None),
    ] {
        let path = out.join(format!("{}.png", shot.name));
        render(&shot, &snapshot, scope.as_ref())?.save(&path)?;
        println!("{}", path.display());
    }
    Ok(())
}
