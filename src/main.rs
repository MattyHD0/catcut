// En la versión final no se abre la consola de Windows junto a la ventana.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
mod i18n;

mod app;
mod config;
mod ffmpeg;
mod geometry;
mod icons;
mod job;
mod media;
mod mix;
mod presets;
mod setup;
mod timeline;
mod update;

/// Ícono de la ventana y de la barra de tareas; build.rs lo dibuja desde assets/app_icon/catcut.svg.
fn app_icon() -> egui::IconData {
    egui::IconData {
        rgba: include_bytes!(concat!(env!("OUT_DIR"), "/icon_256.rgba")).to_vec(),
        width: 256,
        height: 256,
    }
}

fn main() -> eframe::Result {
    let initial_file = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("CatCut")
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([900.0, 600.0])
            .with_drag_and_drop(true)
            .with_icon(app_icon()),
        ..Default::default()
    };
    eframe::run_native(
        "CatCut",
        options,
        Box::new(move |cc| Ok(Box::new(app::CatCutApp::new(cc, initial_file)))),
    )
}
