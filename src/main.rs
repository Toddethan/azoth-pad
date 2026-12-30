#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod hid;
#[cfg(windows)]
mod keys;
#[cfg(windows)]
mod log;
mod ui;
#[cfg(windows)]
mod windows;

use azoth_pad::engine::{Handle, Timing};
use eframe::egui;

#[cfg(windows)]
fn engine() -> Handle {
    Handle::spawn(windows::Windows::default(), windows::config_path(), Timing::default())
}

/// Elsewhere there is no driver to talk to, so show the window with a simulator.
#[cfg(not(windows))]
fn engine() -> Handle {
    use azoth_pad::sim::{autopilot, Sim};
    let sim = Sim::default();
    let path = std::env::temp_dir().join("azoth-pad-sim").join("azoth-pad.toml");
    let engine = Handle::spawn(sim.clone(), path, Timing::default());
    autopilot(sim, engine.clone());
    engine
}

fn run(renderer: eframe::Renderer, engine: Handle) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1080.0, 870.0])
            .with_min_inner_size([340.0, 380.0])
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default()),
        renderer,
        ..Default::default()
    };
    eframe::run_native("Azoth Pad", options, Box::new(|cc| Ok(Box::new(ui::App::new(cc, engine)))))
}

#[cfg(not(windows))]
fn main() -> eframe::Result {
    run(eframe::Renderer::Glow, engine())
}

#[cfg(windows)]
fn main() {
    log::start();
    azoth_pad::update::clean_up();
    if std::env::args().any(|a| a == "--check-keys") {
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(8));
            let result = keys::check();
            log::line(&format!("key check: {result:?}"));
            std::process::exit(result.is_err() as i32);
        });
    }
    let engine = engine();
    // DirectX first; OpenGL drivers are missing or broken on some PCs.
    for (name, renderer) in [("DirectX", eframe::Renderer::Wgpu), ("OpenGL", eframe::Renderer::Glow)] {
        log::line(&format!("opening the window with {name}"));
        match run(renderer, engine.clone()) {
            Ok(()) => return log::line("closed normally"),
            Err(e) => log::line(&format!("{name} failed: {e}")),
        }
    }
    log::show_error("Azoth Pad couldn't open its window.");
    std::process::exit(1);
}
