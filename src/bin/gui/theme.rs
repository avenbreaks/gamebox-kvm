use eframe::egui::{self, Color32, RichText, Stroke, Vec2, vec2};

pub const BG: Color32 = Color32::from_rgb(13, 18, 29);
pub const TOP: Color32 = Color32::from_rgb(17, 24, 38);
pub const SIDE: Color32 = Color32::from_rgb(19, 26, 41);
pub const SURFACE: Color32 = Color32::from_rgb(22, 31, 48);
pub const LINE: Color32 = Color32::from_rgb(43, 55, 78);
pub const TEXT: Color32 = Color32::from_rgb(237, 244, 255);
pub const MUTED: Color32 = Color32::from_rgb(161, 178, 205);
pub const BLUE: Color32 = Color32::from_rgb(151, 188, 255);
pub const PRIMARY: Color32 = Color32::from_rgb(45, 93, 204);
pub const GREEN: Color32 = Color32::from_rgb(122, 230, 181);
pub const ORANGE: Color32 = Color32::from_rgb(255, 200, 119);
pub const RED: Color32 = Color32::from_rgb(255, 146, 151);

pub fn install(ctx: &egui::Context) {
    use egui::TextStyle::{Body, Button, Heading, Monospace, Small};
    let mut style = (*ctx.style()).clone();
    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(TEXT);
    visuals.panel_fill = BG;
    visuals.window_fill = TOP;
    visuals.extreme_bg_color = BG;
    visuals.faint_bg_color = SURFACE;
    visuals.window_stroke = Stroke::new(1.0_f32, LINE);
    visuals.selection.bg_fill = PRIMARY;
    visuals.hyperlink_color = BLUE;
    visuals.slider_trailing_fill = true;
    visuals.widgets.inactive.bg_fill = SURFACE;
    visuals.widgets.inactive.weak_bg_fill = SURFACE;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, LINE);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(38, 50, 72);
    visuals.widgets.hovered.weak_bg_fill = visuals.widgets.hovered.bg_fill;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BLUE);
    style.visuals = visuals;
    for (kind, size) in [(Body, 15.0), (Button, 15.0), (Heading, 25.0), (Small, 12.0)] {
        style
            .text_styles
            .insert(kind, egui::FontId::proportional(size));
    }
    style
        .text_styles
        .insert(Monospace, egui::FontId::monospace(13.0));
    style.spacing.item_spacing = vec2(9.0, 9.0);
    style.spacing.button_padding = vec2(12.0, 6.0);
    style.spacing.interact_size = vec2(34.0, 32.0);
    ctx.set_style(style);
}

pub fn label(ui: &mut egui::Ui, value: impl Into<String>, size: f32, color: Color32) {
    ui.label(RichText::new(value).size(size).color(color));
}

pub fn title(ui: &mut egui::Ui, value: impl Into<String>, size: f32) {
    ui.label(RichText::new(value).size(size).color(TEXT).strong());
}

pub fn kicker(ui: &mut egui::Ui, value: &str) {
    ui.label(RichText::new(value).size(11.0).color(BLUE).strong());
}

pub fn frame(fill: Color32, margin: i8) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .inner_margin(margin)
        .corner_radius(12)
        .stroke(Stroke::new(1.0_f32, LINE))
}

pub fn primary(value: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(value).strong().color(TEXT))
        .fill(PRIMARY)
        .stroke(Stroke::NONE)
        .min_size(vec2(115.0, 34.0))
}

pub fn pill(ui: &mut egui::Ui, name: &str, color: Color32) {
    egui::Frame::new()
        .fill(Color32::from_rgb(31, 43, 62))
        .inner_margin(egui::Margin::symmetric(9, 3))
        .corner_radius(12)
        .show(ui, |ui| {
            ui.label(RichText::new(name).size(12.0).strong().color(color));
        });
}

pub fn monitor(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(176.0, 98.0), egui::Sense::hover());
    let painter = ui.painter();
    let c = r.center();
    painter.circle_filled(c, 47.0, Color32::from_rgb(26, 42, 76));
    for (x, y) in [(-63.0, -24.0), (62.0, -20.0), (-58.0, 23.0), (65.0, 25.0)] {
        painter.circle_filled(c + vec2(x, y), 2.5, BLUE);
    }
    let screen = egui::Rect::from_center_size(c - vec2(0.0, 5.0), vec2(70.0, 44.0));
    painter.rect(
        screen,
        8,
        SIDE,
        Stroke::new(1.5_f32, BLUE),
        egui::StrokeKind::Inside,
    );
    painter.line_segment(
        [c + vec2(0.0, 17.0), c + vec2(0.0, 25.0)],
        Stroke::new(1.5_f32, BLUE),
    );
    painter.line_segment(
        [c + vec2(-14.0, 25.0), c + vec2(14.0, 25.0)],
        Stroke::new(1.5_f32, BLUE),
    );
    let plus = c - vec2(0.0, 5.0);
    painter.line_segment(
        [plus - vec2(7.0, 0.0), plus + vec2(7.0, 0.0)],
        Stroke::new(2.0_f32, BLUE),
    );
    painter.line_segment(
        [plus - vec2(0.0, 7.0), plus + vec2(0.0, 7.0)],
        Stroke::new(2.0_f32, BLUE),
    );
}
