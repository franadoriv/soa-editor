//! The Inspector's look, as the engines' inspectors have it: a header for what is selected, then its
//! components. A component is a bar (a fold arrow, an icon, a title) and under it rows of a label and its
//! value. What few people need (records, raw values, paths) goes in a component that starts folded.

use crate::theme;
use eframe::egui::{self, Align2, Color32, FontId, Rect, RichText, Sense, UiBuilder};

const BAR: Color32 = Color32::from_rgb(40, 40, 40);
const BAR_HEIGHT: f32 = 24.0;
/// The tints of the X, Y and Z fields.
const AXES: [Color32; 3] = [Color32::from_rgb(224, 92, 92), Color32::from_rgb(120, 190, 90), Color32::from_rgb(92, 148, 232)];

/// What is selected: an icon tile, its name, its kind at the right, and a dim line under the name.
pub fn header(ui: &mut egui::Ui, icon: &str, title: &str, kind: &str, note: &str, note_color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 42.0), Sense::hover());
    let p = ui.painter_at(rect);
    let tile = Rect::from_min_size(rect.min + egui::vec2(2.0, 4.0), egui::vec2(34.0, 34.0));
    p.rect_filled(tile, 5.0, theme::WIDGET);
    p.text(tile.center(), Align2::CENTER_CENTER, icon, FontId::proportional(18.0), theme::TEXT_STRONG);
    let left = tile.right() + 10.0;
    let mut right = rect.right() - 2.0;
    if !kind.is_empty() {
        let galley = p.layout_no_wrap(kind.to_owned(), FontId::proportional(11.0), theme::TEXT);
        let chip = Rect::from_min_size(
            egui::pos2(right - galley.size().x - 14.0, tile.top() + 1.0),
            egui::vec2(galley.size().x + 14.0, 18.0),
        );
        p.rect_filled(chip, 9.0, theme::WIDGET);
        p.galley(chip.center() - galley.size() / 2.0, galley, theme::TEXT);
        right = chip.left() - 6.0;
    }
    let text = ui.painter_at(Rect::from_min_max(egui::pos2(left, rect.top()), egui::pos2(right.max(left), rect.bottom())));
    text.text(egui::pos2(left, tile.top() + 9.0), Align2::LEFT_CENTER, title, FontId::proportional(16.0), theme::TEXT_STRONG);
    let note_area = ui.painter_at(Rect::from_min_max(egui::pos2(left, rect.top()), rect.max));
    note_area.text(egui::pos2(left, tile.bottom() - 7.0), Align2::LEFT_CENTER, note, FontId::proportional(11.0), note_color);
    ui.add_space(2.0);
}

/// A component: its bar and, while it is open, its rows. A click on the bar folds it; `open` is how it
/// starts, and the choice is kept per `id`.
pub fn component<R>(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, icon: &str, title: &str, open: bool, body: impl FnOnce(&mut egui::Ui) -> R) -> Option<R> {
    component_with(ui, id, icon, title, open, |_| {}, body)
}

/// A component whose bar has tools at its right end (small buttons).
pub fn component_with<R>(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    icon: &str,
    title: &str,
    open: bool,
    tools: impl FnOnce(&mut egui::Ui),
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<R> {
    let id = ui.make_persistent_id(("inspector-component", id));
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, open);
    ui.add_space(2.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), BAR_HEIGHT), Sense::click());
    if resp.clicked() {
        state.toggle(ui);
    }
    let p = ui.painter();
    p.rect_filled(rect, 3.0, if resp.hovered() { theme::HOVER } else { BAR });
    let c = egui::pos2(rect.left() + 11.0, rect.center().y);
    let arrow = if state.is_open() {
        vec![c + egui::vec2(-4.0, -2.5), c + egui::vec2(4.0, -2.5), c + egui::vec2(0.0, 3.5)]
    } else {
        vec![c + egui::vec2(-2.5, -4.0), c + egui::vec2(3.5, 0.0), c + egui::vec2(-2.5, 4.0)]
    };
    p.add(egui::Shape::convex_polygon(arrow, theme::TEXT_DIM, egui::Stroke::NONE));
    let mut x = rect.left() + 24.0;
    if !icon.is_empty() {
        p.text(egui::pos2(x + 7.0, rect.center().y), Align2::CENTER_CENTER, icon, FontId::proportional(13.0), theme::TEXT);
        x += 20.0;
    }
    p.text(egui::pos2(x, rect.center().y), Align2::LEFT_CENTER, title, FontId::proportional(13.0), theme::TEXT_STRONG);
    let area = Rect::from_min_max(egui::pos2(rect.center().x, rect.top()), rect.max - egui::vec2(4.0, 0.0));
    let mut tool_ui = ui.new_child(UiBuilder::new().max_rect(area).layout(egui::Layout::right_to_left(egui::Align::Center)));
    tools(&mut tool_ui);
    let margin = egui::Margin { left: 8, right: 2, top: 4, bottom: 6 };
    state.show_body_unindented(ui, |ui| egui::Frame::NONE.inner_margin(margin).show(ui, body).inner).map(|r| r.inner)
}

/// A row: its label in the left column, its value in the rest. `changed` marks a value that is not the
/// disc's, with a bar at the row's left edge and a brighter label.
pub fn row<R>(ui: &mut egui::Ui, label: &str, changed: bool, value: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        let width = (ui.available_width() * 0.34).clamp(64.0, 132.0);
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, ui.spacing().interact_size.y), Sense::hover());
        let color = if changed { theme::TEXT_STRONG } else { theme::TEXT };
        ui.painter_at(rect).text(rect.left_center(), Align2::LEFT_CENTER, label, FontId::proportional(13.0), color);
        if changed {
            let mark = Rect::from_min_max(egui::pos2(rect.left() - 6.0, rect.top() + 2.0), egui::pos2(rect.left() - 4.0, rect.bottom() - 2.0));
            ui.painter().rect_filled(mark, 1.0, theme::ORANGE);
            resp.on_hover_text("changed from the disc");
        }
        value(ui)
    })
    .inner
}

/// A row that only tells: its value dim, cut to the row's width (the whole of it on hover).
pub fn info(ui: &mut egui::Ui, label: &str, value: &str) {
    row(ui, label, false, |ui| {
        ui.add(egui::Label::new(RichText::new(value).color(theme::TEXT_DIM)).truncate()).on_hover_text(value);
    });
}

/// A row of three numbers, X, Y and Z, each as wide as the row allows. The new value when one was
/// edited, with the id of the field while it is dragged (one drag is one edit).
pub fn vec3(ui: &mut egui::Ui, label: &str, value: [f32; 3], original: [f32; 3], speed: f64) -> Option<([f32; 3], Option<egui::Id>)> {
    let mut out = None;
    row(ui, label, value != original, |ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        let letter = 11.0;
        let field = ((ui.available_width() - 3.0 * (letter + 3.0) - 6.0) / 3.0).max(34.0);
        let mut edited = value;
        for (k, axis) in ["X", "Y", "Z"].iter().enumerate() {
            let (r, _) = ui.allocate_exact_size(egui::vec2(letter, ui.spacing().interact_size.y), Sense::hover());
            ui.painter().text(r.center(), Align2::CENTER_CENTER, *axis, FontId::proportional(11.0), AXES[k]);
            let drag = egui::DragValue::new(&mut edited[k]).speed(speed).max_decimals(2).update_while_editing(false);
            let response = ui.add_sized([field, 20.0], drag);
            if response.changed() {
                out = Some((edited, response.dragged().then_some(response.id)));
            }
        }
    });
    out
}

/// A small dim line of advice or state, wrapped.
pub fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).small().color(theme::TEXT_DIM));
}

/// What the Inspector says when nothing is selected.
pub fn empty(ui: &mut egui::Ui, text: &str) {
    ui.add_space(12.0);
    ui.vertical_centered(|ui| ui.label(RichText::new(text).color(theme::TEXT_DIM)));
}
