//! The editor's look: a dark theme in the manner of the big engines' editors (greys from #0f0f0f to #454545,
//! blue for selection, orange for the active object), the system's interface and code fonts when it has
//! them, and the text sizes. Applied once at start (`apply`).

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle, Vec2};

pub const FIELD: Color32 = Color32::from_rgb(15, 15, 15);
pub const BASE: Color32 = Color32::from_rgb(21, 21, 21);
pub const PANEL: Color32 = Color32::from_rgb(28, 28, 28);
pub const DOC: Color32 = Color32::from_rgb(34, 34, 34);
pub const TAB_ACTIVE: Color32 = Color32::from_rgb(38, 38, 38);
pub const WIDGET: Color32 = Color32::from_rgb(44, 44, 44);
pub const HOVER: Color32 = Color32::from_rgb(56, 56, 56);
pub const PRESSED: Color32 = Color32::from_rgb(69, 69, 69);
pub const BORDER: Color32 = Color32::from_rgb(10, 10, 10);
pub const LINE: Color32 = Color32::from_rgb(48, 48, 48);
pub const TEXT: Color32 = Color32::from_rgb(196, 196, 196);
pub const TEXT_STRONG: Color32 = Color32::from_rgb(236, 236, 236);
pub const TEXT_DIM: Color32 = Color32::from_rgb(138, 138, 138);
pub const ACCENT: Color32 = Color32::from_rgb(38, 128, 230);
pub const SELECTION: Color32 = Color32::from_rgb(14, 79, 143);
pub const ORANGE: Color32 = Color32::from_rgb(240, 160, 48);
pub const GREEN: Color32 = Color32::from_rgb(47, 143, 70);
pub const RED: Color32 = Color32::from_rgb(224, 80, 80);

fn widget(bg: Color32, stroke: Color32, fg: Color32) -> egui::style::WidgetVisuals {
    egui::style::WidgetVisuals {
        bg_fill: bg,
        weak_bg_fill: bg,
        bg_stroke: Stroke::new(1.0, stroke),
        corner_radius: CornerRadius::same(3),
        fg_stroke: Stroke::new(1.0, fg),
        expansion: 0.0,
    }
}

/// The first of these files that exists, as font data.
fn system_font(paths: &[&str]) -> Option<Vec<u8>> {
    paths.iter().find_map(|p| std::fs::read(p).ok())
}

fn fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let ui = system_font(&["C:/Windows/Fonts/segoeui.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"]);
    let code = system_font(&[
        "C:/Windows/Fonts/CascadiaMono.ttf",
        "C:/Windows/Fonts/consola.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    ]);
    // names keep Japanese characters: a CJK font after the others, when one is installed
    let cjk = system_font(&[
        "C:/Windows/Fonts/msgothic.ttc",
        "C:/Windows/Fonts/YuGothM.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
    ]);
    if let Some(b) = ui {
        fonts.font_data.insert("ui".into(), egui::FontData::from_owned(b).into());
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "ui".into());
    }
    if let Some(b) = code {
        fonts.font_data.insert("code".into(), egui::FontData::from_owned(b).into());
        fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "code".into());
    }
    if let Some(b) = cjk {
        fonts.font_data.insert("cjk".into(), egui::FontData::from_owned(b).into());
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts.families.entry(family).or_default().push("cjk".into());
        }
    }
    ctx.set_fonts(fonts);
}

pub fn apply(ctx: &egui::Context) {
    fonts(ctx);
    let mut style = (*ctx.global_style()).clone();
    style.text_styles = [
        (TextStyle::Small, FontId::proportional(11.0)),
        (TextStyle::Body, FontId::proportional(13.0)),
        (TextStyle::Button, FontId::proportional(13.0)),
        (TextStyle::Heading, FontId::proportional(15.0)),
        (TextStyle::Monospace, FontId::monospace(12.5)),
    ]
    .into();
    let s = &mut style.spacing;
    s.item_spacing = Vec2::new(6.0, 4.0);
    s.button_padding = Vec2::new(8.0, 3.0);
    s.interact_size.y = 22.0;
    s.window_margin = Margin::same(8);
    s.menu_margin = Margin::same(6);
    s.indent = 14.0;
    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = Color32::from_rgb(31, 31, 31);
    v.window_stroke = Stroke::new(1.0, BORDER);
    v.window_corner_radius = CornerRadius::same(4);
    v.menu_corner_radius = CornerRadius::same(4);
    v.extreme_bg_color = FIELD;
    v.faint_bg_color = Color32::from_rgb(26, 26, 26);
    v.code_bg_color = Color32::from_rgb(18, 18, 18);
    v.hyperlink_color = ACCENT;
    v.warn_fg_color = ORANGE;
    v.error_fg_color = RED;
    v.selection.bg_fill = SELECTION;
    v.selection.stroke = Stroke::new(1.0, Color32::from_rgb(110, 170, 240));
    v.widgets.noninteractive = widget(PANEL, LINE, TEXT);
    v.widgets.inactive = widget(WIDGET, Color32::from_rgb(58, 58, 58), TEXT);
    v.widgets.hovered = widget(HOVER, Color32::from_rgb(80, 80, 80), TEXT_STRONG);
    v.widgets.active = widget(PRESSED, ACCENT, Color32::WHITE);
    v.widgets.open = widget(Color32::from_rgb(48, 48, 48), LINE, TEXT_STRONG);
    v.striped = true;
    ctx.set_global_style(style);
}
