// ============================================================================
// Module:       gui::run
// Description:  Opens the window with eframe on wgpu and drives the app.
//
// Dependencies: eframe, anyhow; super::app::App, crate::{crew, desk, feed}
// ============================================================================

//! The runtime: the only module that names eframe.
//!
//! wgpu is pinned to D3D12 on Windows, as in aivideoeditor: left to choose,
//! it can pick a vendor's Vulkan driver, which is the least reliable thing
//! on a laptop with two GPUs. `WGPU_BACKEND` overrides it.

use super::app::App;
use crate::crew::Program;
use crate::desk;
use crate::editor::Editor;
use crate::feed::{Feed, Source};

/// The window's opening size.
const SIZE: [f32; 2] = [1480.0, 920.0];

/// The smallest size the layout holds together at.
const LEAST: [f32; 2] = [980.0, 600.0];

/// Hands eframe's frames to the app.
struct Shell {
    /// The app being driven.
    app: App,
}

impl eframe::App for Shell {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.app.tick(ctx);
    }

    fn on_exit(&mut self) {
        self.app.leave();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.app.show(ui);
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        // The theme's own background, so a resize never flashes.
        visuals.panel_fill.to_normalized_gamma_f32()
    }
}

/// The graphics backends to choose from.
fn backends() -> eframe::wgpu::Backends {
    match eframe::wgpu::Backends::from_env() {
        // A misspelled override names nothing, and nothing would open.
        Some(chosen) if !chosen.is_empty() => chosen,
        _ if cfg!(windows) => eframe::wgpu::Backends::DX12,
        _ => eframe::wgpu::Backends::PRIMARY,
    }
}

/// Opens the window on `source` and runs until it closes.
///
/// # Errors
///
/// When the folder is not a git repository, or no window can be created.
pub fn run(source: Source, program: Program, editor: Option<Editor>) -> anyhow::Result<()> {
    // Before the window, so a wrong folder is an error and not a blank one.
    let feed = Feed::open(source.clone())?;
    let mut wgpu_options = eframe::WgpuConfiguration::default();
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut wgpu_options.wgpu_setup {
        setup.instance_descriptor.backends = backends();
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(crate::NAME)
            .with_app_id(crate::APP_ID)
            .with_inner_size(SIZE)
            .with_min_inner_size(LEAST),
        renderer: eframe::Renderer::Wgpu,
        wgpu_options,
        ..Default::default()
    };
    eframe::run_native(
        crate::NAME,
        options,
        Box::new(move |cc| {
            let app = App::watching(&cc.egui_ctx, source, feed, program, desk::folder())?;
            let app = app.with_editor(editor);
            Ok(Box::new(Shell { app }))
        }),
    )
    .map_err(|error| anyhow::anyhow!("the window could not be opened: {error}"))
}
