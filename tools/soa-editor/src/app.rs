//! The editor window: scripts, labels, the readable listing and an inspector.

use crate::paths;
use crate::sct::{
    self,
    ops::OPS,
    text,
    view::{self, Listing, Style},
};
use eframe::egui::{self, Color32, RichText};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// wgpu's default also probes OpenGL, and on some Windows drivers that probe shows a
/// "LoadLibrary failed with error 126" dialog. Use DX12 on Windows unless WGPU_BACKEND says otherwise.
fn wgpu_options() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::egui_wgpu::{wgpu, WgpuSetup, WgpuSetupCreateNew};
    let mut setup = WgpuSetupCreateNew::without_display_handle();
    let preferred = if cfg!(windows) { wgpu::Backends::DX12 } else { wgpu::Backends::PRIMARY };
    setup.instance_descriptor.backends = wgpu::Backends::from_env().unwrap_or(preferred);
    eframe::egui_wgpu::WgpuConfiguration { wgpu_setup: WgpuSetup::CreateNew(setup), ..Default::default() }
}

pub fn run(located: Result<PathBuf, String>, open: Option<String>, goto: Option<usize>) -> ExitCode {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1440.0, 820.0])
            .with_maximized(true)
            .with_title("Skies of Arcadia Legends editor"),
        wgpu_options: wgpu_options(),
        ..Default::default()
    };
    let result = eframe::run_native(
        "soa-editor",
        options,
        Box::new(move |cc| {
            add_cjk_fallback(&cc.egui_ctx);
            let mut app = App::new(located, open);
            if let Some(row) = goto.and_then(|w| app.doc.as_ref()?.listing.row_of.get(&w).copied()) {
                app.go(row);
            }
            Ok(Box::new(app))
        }),
    );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

/// Some names keep Japanese characters; use a system CJK font as a fallback when one is installed.
fn add_cjk_fallback(ctx: &egui::Context) {
    let candidates = [
        "C:/Windows/Fonts/msgothic.ttc",
        "C:/Windows/Fonts/YuGothM.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
    ];
    let Some(bytes) = candidates.iter().find_map(|p| std::fs::read(p).ok()) else { return };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert("cjk".into(), egui::FontData::from_owned(bytes).into());
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts.families.entry(family).or_default().push("cjk".into());
    }
    ctx.set_fonts(fonts);
}

struct Doc {
    name: String,
    script: sct::Script,
    an: sct::Analysis,
    listing: Listing,
}

#[derive(PartialEq, Clone, Copy)]
enum Mode {
    Scripts,
    Models,
}

struct App {
    mode: Mode,
    models: crate::models_view::ModelsState,
    root_input: String,
    files: Vec<PathBuf>,
    file_filter: String,
    error: Option<String>,
    doc: Option<Doc>,
    label_filter: String,
    show_text_labels: bool,
    selected: Option<usize>,
    scroll_to: Option<usize>,
    back: Vec<usize>,
}

/// Where a command's name comes from, for the tooltip and the inspector.
fn provenance(op: &crate::sct::ops::Op) -> String {
    match op.kind {
        "original" => "original name (game diagnostics)".to_string(),
        "control" if !op.original.is_empty() => format!("keyword; original name {}", op.original),
        "control" => "interpreter keyword".to_string(),
        "descriptive" => format!("descriptive name, {} confidence", op.confidence),
        _ => "error stub".to_string(),
    }
}

fn color(style: Style) -> Color32 {
    match style {
        Style::Plain => Color32::from_rgb(200, 200, 200),
        Style::Keyword => Color32::from_rgb(198, 120, 221),
        Style::Command => Color32::from_rgb(97, 175, 239),
        Style::Number => Color32::from_rgb(209, 154, 102),
        Style::Var => Color32::from_rgb(224, 108, 117),
        Style::Str => Color32::from_rgb(152, 195, 121),
        Style::Text => Color32::from_rgb(235, 232, 210),
        Style::Speaker => Color32::from_rgb(229, 192, 123),
        Style::Dim => Color32::from_rgb(115, 120, 128),
        Style::Jump => Color32::from_rgb(86, 182, 194),
        Style::Label => Color32::from_rgb(255, 210, 60),
        Style::Problem => Color32::from_rgb(255, 90, 90),
    }
}

impl App {
    fn new(located: Result<PathBuf, String>, open: Option<String>) -> Self {
        let mut app = App {
            mode: Mode::Scripts,
            models: crate::models_view::ModelsState::new(),
            root_input: String::new(),
            files: Vec::new(),
            file_filter: String::new(),
            error: None,
            doc: None,
            label_filter: String::new(),
            show_text_labels: true,
            selected: None,
            scroll_to: None,
            back: Vec::new(),
        };
        match located {
            Ok(dir) => app.set_root(dir),
            Err(e) => app.error = Some(e),
        }
        if let Some(name) = open {
            if name.to_ascii_lowercase().ends_with(".mld") {
                app.mode = Mode::Models;
                if let Ok(root) = paths::locate(Some(Path::new(app.root_input.trim()))) {
                    app.models.open_named(&root, &name);
                }
            } else {
                let wanted = Path::new(&name).file_name().map(|n| n.to_ascii_lowercase());
                if let Some(p) = app.files.iter().find(|p| p.file_name().map(|n| n.to_ascii_lowercase()) == wanted).cloned() {
                    app.open(&p);
                }
            }
        }
        app
    }

    fn set_root(&mut self, dir: PathBuf) {
        self.root_input = dir.display().to_string();
        self.models.set_root(&dir);
        self.files = paths::scripts(&dir);
        self.error = if self.files.is_empty() { Some("no .sct files in field/".into()) } else { None };
    }

    fn open(&mut self, path: &Path) {
        match paths::load(path).and_then(|d| sct::parse(&d)) {
            Ok(script) => {
                let an = sct::walk(&script);
                let listing = view::build(&script, &an);
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.doc = Some(Doc { name, script, an, listing });
                self.selected = None;
                self.scroll_to = Some(0);
                self.back.clear();
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn go(&mut self, row: usize) {
        if let Some(cur) = self.selected {
            self.back.push(cur);
        }
        self.selected = Some(row);
        self.scroll_to = Some(row);
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.mode, Mode::Scripts, RichText::new("Scripts").strong());
            ui.selectable_value(&mut self.mode, Mode::Models, RichText::new("Models").strong());
            ui.separator();
            ui.label("Disc:");
            let edit = ui.add(egui::TextEdit::singleline(&mut self.root_input).desired_width(460.0));
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button("Load").clicked() || enter {
                match paths::locate(Some(Path::new(self.root_input.trim()))) {
                    Ok(d) => self.set_root(d),
                    Err(e) => self.error = Some(e),
                }
            }
            if ui.add_enabled(!self.back.is_empty(), egui::Button::new("◀ Back")).clicked()
                && let Some(r) = self.back.pop() {
                    self.selected = Some(r);
                    self.scroll_to = Some(r);
                }
            if let Some(e) = &self.error {
                ui.colored_label(color(Style::Problem), e);
            }
        });
    }

    fn status(&self, ui: &mut egui::Ui) {
        let Some(doc) = &self.doc else {
            ui.label("Choose a script on the left.");
            return;
        };
        let s = |k: &str| doc.an.stats.get(k).copied().unwrap_or(0);
        let v = doc.script.version;
        ui.label(format!(
            "{}   version {}.{}.{}.{}   {} words   {} labels   {} instructions   {} text blocks   {} parallel   problems: {}",
            doc.name,
            v[0],
            v[1],
            v[2],
            v[3],
            doc.script.words.len(),
            doc.script.labels.len(),
            s("instructions"),
            s("text blocks"),
            s("parallel prefixes"),
            doc.an.problems.len()
        ));
    }

    fn files_panel(&mut self, ui: &mut egui::Ui) -> Option<PathBuf> {
        let mut chosen = None;
        ui.heading("Scripts");
        ui.add(egui::TextEdit::singleline(&mut self.file_filter).hint_text("filter"));
        let filter = self.file_filter.to_ascii_lowercase();
        let current = self.doc.as_ref().map(|d| d.name.clone());
        egui::ScrollArea::vertical().id_salt("files").auto_shrink(false).show(ui, |ui| {
            for p in &self.files {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if !filter.is_empty() && !name.to_ascii_lowercase().contains(&filter) {
                    continue;
                }
                if ui.selectable_label(current.as_deref() == Some(&name), &name).clicked() {
                    chosen = Some(p.clone());
                }
            }
        });
        chosen
    }

    fn labels_panel(&mut self, ui: &mut egui::Ui) -> Option<usize> {
        let doc = self.doc.as_ref()?;
        let mut go = None;
        ui.heading("Labels");
        ui.add(egui::TextEdit::singleline(&mut self.label_filter).hint_text("filter"));
        ui.checkbox(&mut self.show_text_labels, "show text labels");
        let filter = self.label_filter.to_ascii_lowercase();
        let shown: Vec<usize> = doc
            .script
            .labels
            .iter()
            .filter(|l| {
                let is_text = doc.an.instrs.get(&((l.offset / 4) as usize)).is_some_and(|i| i.text.is_some());
                (self.show_text_labels || !is_text) && (filter.is_empty() || l.name.to_ascii_lowercase().contains(&filter))
            })
            .map(|l| l.index)
            .collect();
        let row_h = ui.text_style_height(&egui::TextStyle::Body);
        egui::ScrollArea::vertical().id_salt("labels").auto_shrink(false).show_rows(ui, row_h, shown.len(), |ui, range| {
            for &i in &shown[range] {
                let label = &doc.script.labels[i];
                let row = doc.listing.label_rows[i];
                let is_text = doc.an.instrs.get(&((label.offset / 4) as usize)).is_some_and(|x| x.text.is_some());
                let text = RichText::new(format!("#{i}  {}{}", label.name, if is_text { "  (text)" } else { "" }))
                    .color(if is_text { color(Style::Dim) } else { color(Style::Label) });
                if ui.selectable_label(self.selected == Some(row), text).clicked() {
                    go = Some(row);
                }
            }
        });
        go
    }

    fn listing(&mut self, ui: &mut egui::Ui) -> (Option<usize>, Option<usize>) {
        let Some(doc) = &self.doc else {
            ui.centered_and_justified(|ui| ui.label("Choose a script on the left."));
            return (None, None);
        };
        let row_h = ui.text_style_height(&egui::TextStyle::Monospace);
        let step = row_h + ui.spacing().item_spacing.y;
        let mut area = egui::ScrollArea::both().id_salt("listing").auto_shrink(false);
        if let Some(r) = self.scroll_to.take() {
            area = area.vertical_scroll_offset((r as f32 - 6.0).max(0.0) * step);
        }
        let (mut select, mut jump) = (None, None);
        area.show_rows(ui, row_h, doc.listing.rows.len(), |ui, range| {
            for i in range {
                let row = &doc.listing.rows[i];
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if self.selected == Some(i) {
                        let rect = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), row_h));
                        ui.painter().rect_filled(rect, 0.0, Color32::from_rgb(45, 52, 64));
                    }
                    let margin = match row.addr {
                        Some(a) => format!("{a:>7} "),
                        None => " ".repeat(8),
                    };
                    let gutter = if row.parallel { "& " } else { "  " };
                    let lead = format!("{margin}{gutter}{}", "    ".repeat(row.indent as usize));
                    if ui.add(egui::Label::new(RichText::new(lead).monospace().color(color(Style::Dim))).sense(egui::Sense::click())).clicked() {
                        select = Some(i);
                    }
                    for p in &row.pieces {
                        let mut rt = RichText::new(&p.text).monospace().color(color(p.style));
                        if p.style == Style::Jump {
                            rt = rt.underline();
                        }
                        let resp = ui.add(egui::Label::new(rt).sense(egui::Sense::click()).extend());
                        if resp.clicked() {
                            match p.jump {
                                Some(t) => jump = doc.listing.row_of.get(&t).copied(),
                                None => select = Some(i),
                            }
                        }
                        if p.style == Style::Command
                            && let Some(ins) = row.instr.and_then(|s| doc.an.instrs.get(&s)) {
                                let op = &OPS[ins.op];
                                resp.on_hover_text(format!("op {} · {} · {}\n{}", ins.op, op.handler, provenance(op), op.note));
                            }
                    }
                });
            }
        });
        (select, jump)
    }

    fn inspector(&self, ui: &mut egui::Ui) {
        ui.heading("Inspector");
        let (Some(doc), Some(i)) = (&self.doc, self.selected) else {
            ui.label("Click a line to inspect it.");
            return;
        };
        let row = &doc.listing.rows[i];
        let Some(ins) = row.instr.and_then(|s| doc.an.instrs.get(&s)) else {
            if let Some(a) = row.addr {
                ui.label(format!("word {a}"));
                for l in doc.script.labels.iter().filter(|l| (l.offset / 4) as usize == a) {
                    ui.label(format!("label #{}  {}  (byte offset {})", l.index, l.name, l.offset));
                }
            }
            return;
        };
        let op = &OPS[ins.op];
        let words = &doc.script.words;
        egui::ScrollArea::vertical().id_salt("inspector").auto_shrink(false).show(ui, |ui| {
            egui::Grid::new("facts").num_columns(2).striped(true).show(ui, |ui| {
                let mut fact = |k: &str, v: String| {
                    ui.label(RichText::new(k).color(color(Style::Dim)));
                    ui.label(v);
                    ui.end_row();
                };
                fact("words", format!("{}..{}", ins.start, ins.end));
                fact("opcode", format!("{}  {}", ins.op, view::mnemonic(ins.op)));
                fact("name", provenance(op));
                fact("handler", op.handler.to_string());
                fact("operands", if op.grammar.is_empty() { "-".into() } else { op.grammar.to_string() });
                fact("continue flag", op.cont.to_string());
                fact("tag", format!("0x{:04X}", op.tag));
                fact("parallel prefix", ins.parallel.to_string());
                fact(
                    "main thread",
                    if ins.parallel || op.cont { "continues at once".into() } else { "waits while this runs".into() },
                );
                if ins.swapped {
                    fact("opcode word", "little-endian (swapped at run time)".into());
                }
            });
            if !op.note.is_empty() {
                ui.add_space(6.0);
                ui.label(RichText::new(op.note).italics());
            }
            for note in &ins.notes {
                ui.colored_label(color(Style::Problem), format!("⚠ {note}"));
            }
            for o in ins.operands.iter().filter(|o| o.kind == sct::Kind::Ptr) {
                let addr = sct::relative(o.first, words[o.first]);
                if let Some(d) = text::text_block(&doc.an, words, addr) {
                    ui.separator();
                    if let Some(s) = &d.speaker {
                        ui.label(RichText::new(s).color(color(Style::Speaker)).strong());
                    }
                    for line in &d.lines {
                        ui.label(RichText::new(line).color(color(Style::Text)));
                    }
                    if !d.markers.is_empty() {
                        ui.label(RichText::new(format!("markers: {}", d.markers.join(" "))).color(color(Style::Dim)));
                    }
                }
            }
            ui.separator();
            ui.label(RichText::new("raw words").color(color(Style::Dim)));
            let end = ins.end.min(ins.start + 96);
            for chunk in (ins.start..end).collect::<Vec<_>>().chunks(3) {
                let line: Vec<String> = chunk.iter().map(|&k| format!("{:08x}", words[k])).collect();
                ui.label(RichText::new(format!("{:>7}  {}", chunk[0], line.join(" "))).monospace());
            }
            if ins.end > end {
                ui.label(RichText::new(format!("… {} more words", ins.end - end)).color(color(Style::Dim)));
            }
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui));
        if self.mode == Mode::Models {
            self.models.ui(ui);
            return;
        }
        egui::Panel::bottom("status").show(ui, |ui| self.status(ui));
        let chosen = egui::Panel::left("files").default_size(150.0).show(ui, |ui| self.files_panel(ui)).inner;
        if let Some(p) = chosen {
            self.open(&p);
        }
        if self.doc.is_some() {
            let go = egui::Panel::left("labels").default_size(250.0).show(ui, |ui| self.labels_panel(ui)).inner;
            if let Some(r) = go {
                self.go(r);
            }
        }
        egui::Panel::right("inspector").default_size(360.0).show(ui, |ui| self.inspector(ui));
        let (select, jump) = egui::CentralPanel::default().show(ui, |ui| self.listing(ui)).inner;
        if let Some(r) = jump {
            self.go(r);
        } else if let Some(r) = select {
            self.selected = Some(r);
        }
    }
}
