#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod app;
mod crop;
mod detect;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1150.0, 720.0])
            .with_min_inner_size([620.0, 560.0])
            .with_drag_and_drop(true),
        clipboard_shortcuts: false,
        ..Default::default()
    };
    eframe::run_native(
        "Perspective Crop",
        options,
        Box::new(|context| Ok(Box::new(app::CropApp::new(context)))),
    )
}
