//! Workspace docks on both sides and below the documents. Right-click a panel tab to move or close
//! it. The View menu reopens panels and eframe persists the layout between runs.

use crate::theme;
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Rect, RichText, Sense};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Panel {
    /// The disc's and the project's files: scripts and model files.
    Content,
    /// What the document holds: a script's labels, a scene's objects, a model file's records.
    Outliner,
    /// What is selected: an instruction, an object, a model's parts.
    Details,
    /// What the editor did and what the PC port printed.
    Output,
    /// Scripts that do not compile, and what the decoder found.
    Problems,
}

impl Panel {
    pub const ALL: [Panel; 5] = [Panel::Content, Panel::Outliner, Panel::Details, Panel::Output, Panel::Problems];

    pub fn title(self) -> &'static str {
        match self {
            Panel::Content => "Library",
            Panel::Outliner => "Hierarchy",
            Panel::Details => "Inspector",
            Panel::Output => "Output",
            Panel::Problems => "Problems",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Panel::Content => "📁",
            Panel::Outliner => "☰",
            Panel::Details => "ℹ",
            Panel::Output => "📃",
            Panel::Problems => "⚠",
        }
    }

    /// The dock a panel goes back to.
    fn home(self) -> Dock {
        match self {
            Panel::Content => Dock::Bottom,
            Panel::Outliner => Dock::Left,
            Panel::Details => Dock::Right,
            Panel::Output | Panel::Problems => Dock::Bottom,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Dock {
    Left,
    LeftLower,
    /// The right side's upper part, or all of it when the lower part is empty.
    Right,
    RightLower,
    Bottom,
}

impl Dock {
    pub const ALL: [Dock; 5] = [Dock::Left, Dock::Right, Dock::RightLower, Dock::Bottom, Dock::LeftLower];

    fn index(self) -> usize {
        match self {
            Dock::Left => 0,
            Dock::Right => 1,
            Dock::RightLower => 2,
            Dock::Bottom => 3,
            Dock::LeftLower => 4,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Dock::Left => "upper left",
            Dock::LeftLower => "lower left",
            Dock::Right => "upper right",
            Dock::RightLower => "lower right",
            Dock::Bottom => "bottom",
        }
    }
}

/// A dock's tabs, in order, and the one shown.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Stack {
    pub tabs: Vec<Panel>,
    pub active: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    docks: [Stack; 4],
    #[serde(default)]
    left_lower: Stack,
}

impl Default for Layout {
    fn default() -> Self {
        Layout {
            left_lower: Stack::default(),
            docks: [
                Stack { tabs: vec![Panel::Outliner], active: 0 },
                Stack { tabs: vec![Panel::Details], active: 0 },
                Stack::default(),
                Stack { tabs: vec![Panel::Content, Panel::Output, Panel::Problems], active: 0 },
            ],
        }
    }
}

pub enum TabEvent {
    Activate(Panel),
    Close(Panel),
    Move(Panel, Dock),
}

impl Layout {
    pub fn stack(&self, d: Dock) -> &Stack {
        if d == Dock::LeftLower { &self.left_lower } else { &self.docks[d.index()] }
    }

    fn stack_mut(&mut self, d: Dock) -> &mut Stack {
        if d == Dock::LeftLower { &mut self.left_lower } else { &mut self.docks[d.index()] }
    }

    pub fn where_is(&self, p: Panel) -> Option<Dock> {
        Dock::ALL.into_iter().find(|d| self.stack(*d).tabs.contains(&p))
    }

    pub fn active(&self, d: Dock) -> Option<Panel> {
        let s = self.stack(d);
        s.tabs.get(s.active).or(s.tabs.first()).copied()
    }

    pub fn close(&mut self, p: Panel) {
        for s in self.docks.iter_mut().chain([&mut self.left_lower]) {
            if let Some(k) = s.tabs.iter().position(|t| *t == p) {
                s.tabs.remove(k);
                if s.active >= k && s.active > 0 {
                    s.active -= 1;
                }
            }
        }
    }

    /// Show a panel: in its dock if it is in one, else back in its home dock; it becomes the dock's tab shown.
    pub fn open(&mut self, p: Panel) {
        let d = self.where_is(p).unwrap_or(p.home());
        let s = self.stack_mut(d);
        if !s.tabs.contains(&p) {
            s.tabs.push(p);
        }
        s.active = s.tabs.iter().position(|t| *t == p).unwrap_or(0);
    }

    pub fn move_to(&mut self, p: Panel, d: Dock) {
        self.close(p);
        let s = self.stack_mut(d);
        s.tabs.push(p);
        s.active = s.tabs.len() - 1;
    }

    pub fn toggle(&mut self, p: Panel) {
        if self.where_is(p).is_some() { self.close(p) } else { self.open(p) }
    }

    pub fn apply(&mut self, e: TabEvent) {
        match e {
            TabEvent::Activate(p) => self.open(p),
            TabEvent::Close(p) => self.close(p),
            TabEvent::Move(p, d) => self.move_to(p, d),
        }
    }

    /// Recognize the original four-dock arrangement when loading an existing workspace.
    pub fn is_legacy_default(&self) -> bool {
        if self.left_lower.tabs == [Panel::Content] && self.docks[0].tabs == [Panel::Outliner] && self.docks[1].tabs == [Panel::Details] && self.docks[2].tabs.is_empty() && self.docks[3].tabs == [Panel::Output, Panel::Problems] {
            return true;
        }
        self.left_lower.tabs.is_empty()
            && self.docks[0].tabs == [Panel::Content]
            && self.docks[1].tabs == [Panel::Outliner]
            && self.docks[2].tabs == [Panel::Details]
            && self.docks[3].tabs == [Panel::Output, Panel::Problems]
    }

    /// Keep each panel at most once when restoring a layout.
    pub fn sane(mut self) -> Self {
        let mut seen = Vec::new();
        for s in self.docks.iter_mut().chain([&mut self.left_lower]) {
            s.tabs.retain(|p| {
                let new = !seen.contains(p);
                seen.push(*p);
                new
            });
            s.active = s.active.min(s.tabs.len().saturating_sub(1));
        }
        self
    }
}

/// A tab: its text, a line above it when it is the one shown, and with `close` a × at its end. Returns the
/// tab's response and whether the × was clicked.
pub fn tab(ui: &mut egui::Ui, id: egui::Id, active: bool, text: RichText, close: bool) -> (egui::Response, bool) {
    let galley = egui::WidgetText::from(text).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Button);
    let pad = egui::vec2(10.0, 5.0);
    let close_w = if close { 18.0 } else { 0.0 };
    let size = egui::vec2(galley.size().x + pad.x * 2.0 + close_w, galley.size().y + pad.y * 2.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered();
    let fill = if active {
        theme::TAB_ACTIVE
    } else if hovered {
        theme::HOVER
    } else {
        Color32::TRANSPARENT
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius { nw: 3, ne: 3, sw: 0, se: 0 }, fill);
    if active {
        painter.rect_filled(Rect::from_min_size(rect.min, egui::vec2(rect.width(), 2.0)), 0.0, theme::ACCENT);
    }
    let color = if active { theme::TEXT_STRONG } else { theme::TEXT_DIM };
    painter.galley(rect.min + pad, galley, color);
    let mut closed = false;
    if close {
        let c = Rect::from_center_size(egui::pos2(rect.max.x - pad.x - 5.0, rect.center().y), egui::vec2(16.0, 16.0));
        let cr = ui.interact(c, id.with("close"), Sense::click());
        if cr.hovered() {
            ui.painter().rect_filled(c, 3.0, theme::PRESSED);
        }
        if active || hovered || cr.hovered() {
            ui.painter().text(c.center(), Align2::CENTER_CENTER, "×", FontId::proportional(14.0), color);
        }
        closed = cr.clicked();
    }
    let middle = resp.middle_clicked();
    (resp, closed || middle)
}

/// A dock's tab strip; `badge` adds a count to a tab's title (Problems). Returns what the user did.
pub fn tab_strip(ui: &mut egui::Ui, layout: &Layout, dock: Dock, badge: impl Fn(Panel) -> Option<String>) -> Option<TabEvent> {
    let mut event = None;
    let active = layout.active(dock);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        for &p in &layout.stack(dock).tabs {
            let title = match badge(p) {
                Some(b) => format!("{} {}  {b}", p.icon(), p.title()),
                None => format!("{} {}", p.icon(), p.title()),
            };
            let (resp, closed) = tab(ui, ui.scope_id().with(("panel-tab", p.title())), active == Some(p), RichText::new(title), false);
            if resp.clicked() {
                event = Some(TabEvent::Activate(p));
            }
            if closed {
                event = Some(TabEvent::Close(p));
            }
            resp.context_menu(|ui| {
                for d in Dock::ALL {
                    if d != dock && ui.button(format!("Move to the {} dock", d.name())).clicked() {
                        event = Some(TabEvent::Move(p, d));
                    }
                }
                ui.separator();
                if ui.button("Close").on_hover_text("the View menu shows it again").clicked() {
                    event = Some(TabEvent::Close(p));
                }
            });
        }
    });
    event
}

/// A small heading inside a panel: dim, upper-case, as the engines' editors label their sections.
pub fn section(ui: &mut egui::Ui, text: &str) {
    ui.add_space(2.0);
    ui.label(RichText::new(text.to_uppercase()).small().strong().color(theme::TEXT_DIM));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panels_move_close_and_come_back() {
        let mut l = Layout::default();
        assert_eq!(l.where_is(Panel::Details), Some(Dock::Right));
        l.move_to(Panel::Details, Dock::Bottom);
        assert_eq!((l.where_is(Panel::Details), l.active(Dock::Bottom)), (Some(Dock::Bottom), Some(Panel::Details)));
        assert_eq!(l.active(Dock::Right), None);
        l.close(Panel::Details);
        assert_eq!(l.where_is(Panel::Details), None);
        l.open(Panel::Details);
        assert_eq!(l.where_is(Panel::Details), Some(Dock::Right));
        l.toggle(Panel::Output);
        assert_eq!((l.where_is(Panel::Output), l.active(Dock::Bottom)), (None, Some(Panel::Problems)));
        // a stored layout that names a panel twice keeps the first
        let mut twice = Layout::default();
        twice.left_lower.tabs.push(Panel::Outliner);
        assert_eq!(twice.sane(), Layout::default());
    }
}
