//! CodeWalker RS: desktop explorer, viewers and world view for GTA V files.
//!
//! Startup only: logging, settings, the eframe window (wgpu renderer with the device features
//! `cw-render` needs) and the [`app::CodeWalkerApp`].

mod app;
mod convert;
mod explorer;
mod export;
mod filetype;
mod game;
mod headless;
mod objects;
mod project;
mod settings;
mod toasts;
mod tools;
mod ui_icons;
mod viewers;
mod world;

use cw_render::{eframe, egui};

fn main() -> eframe::Result {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(
        "info,wgpu_core=warn,wgpu_hal=warn,naga=warn,eframe=warn,egui_wgpu=warn",
    ))
    .init();

    // `codewalker --render <json>`: draw a picture without a window and exit (MCP `render`)
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--render") {
        std::process::exit(headless::run(args.get(2).map_or("", String::as_str)));
    }

    let settings = settings::Settings::load();
    let files: Vec<std::path::PathBuf> = std::env::args_os()
        .skip(1)
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_file())
        .collect();

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: cw_render::wgpu_configuration(),
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1400.0, 860.0])
            .with_min_inner_size([640.0, 400.0])
            .with_drag_and_drop(true)
            .with_title("CodeWalker RS"),
        ..Default::default()
    };
    eframe::run_native(
        "CodeWalker RS",
        options,
        Box::new(move |cc| Ok(Box::new(app::CodeWalkerApp::new(cc, settings, files)))),
    )
}
