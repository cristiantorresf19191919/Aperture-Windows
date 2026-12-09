#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod design;
mod ui;
fn main() -> eframe::Result {
    eframe::run_native(
        "Aperture",
        eframe::NativeOptions {
            viewport: eframe::egui::ViewportBuilder::default()
                .with_icon(crate::design::icon())
                .with_inner_size([1280., 820.])
                .with_min_inner_size([1000., 680.]),
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(ui::Studio::new(cc)))),
    )
}
