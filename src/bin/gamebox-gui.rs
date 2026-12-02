#[path = "gui/app.rs"]
mod app;
#[path = "gui/layout.rs"]
mod layout;
#[path = "gui/theme.rs"]
mod theme;
#[path = "gui/wizard_view.rs"]
mod wizard_view;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("io.github.avenbreaks.gamebox")
            .with_inner_size([1180.0, 790.0])
            .with_min_inner_size([960.0, 670.0]),
        ..Default::default()
    };
    eframe::run_native(
        "GameBox — Manajer VM",
        options,
        Box::new(|cc| {
            theme::install(&cc.egui_ctx);
            Ok(Box::new(app::Manager::new()))
        }),
    )
}

use eframe::egui;
