//! The Project Manager: the screen the editor opens on, as Unity's Hub and Godot's project list do. It
//! lists the mod projects (those opened before, and those under the repository's `mods/`), creates one,
//! and says what the editor needs to work (the game's files, the PC port) with a way to get each: the
//! game's files can be extracted here from the user's own disc image with `build/tools/dtk`.

use crate::theme;
use eframe::egui::{self, Align2, Color32, FontId, RichText, Sense};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// What the screen asks the editor to do.
pub enum Action {
    /// Open this project (made first, if it is new).
    Open(PathBuf),
    /// Use this folder as the game's files.
    Root(PathBuf),
    /// Back to the editor, with the project that is open.
    Close,
}

/// What the editor has, for the screen's Setup part.
pub struct Status<'a> {
    /// The game's files folder and how many scripts it has, when they were found.
    pub disc: Option<(&'a str, usize)>,
    /// The project open in the editor.
    pub current: &'a Path,
    /// Whether there is an editor to go back to (not when the editor has just started).
    pub can_close: bool,
}

struct Row {
    path: PathBuf,
    name: String,
    summary: String,
    exists: bool,
    /// Listed because it was opened before (it can be taken off the list), not only found in `mods/`.
    recent: bool,
}

/// A disc image being extracted by dtk.
struct Extract {
    child: Child,
    dest: PathBuf,
    log: PathBuf,
    started: Instant,
}

pub struct Manager {
    /// Projects opened before, most recent first; kept between runs.
    pub recent: Vec<PathBuf>,
    /// Where New project makes its folder, and where projects are looked for: the repository's `mods/`.
    pub base: PathBuf,
    rows: Vec<Row>,
    selected: Option<PathBuf>,
    filter: String,
    new_name: Option<String>,
    focus_name: bool,
    pub error: Option<String>,
    extract: Option<Extract>,
}

/// What a project folder holds, in a few words.
fn summary(root: &Path) -> String {
    let count = |dir: &Path, ext: &str| {
        std::fs::read_dir(dir)
            .map(|rd| rd.flatten().filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case(ext))).count())
            .unwrap_or(0)
    };
    let scripts = count(&root.join("scripts").join("field"), "lua");
    let maps = count(&root.join("maps"), "txt");
    let textures = std::fs::read_dir(root.join("assets").join("textures")).map(|rd| rd.flatten().filter(|e| e.path().is_dir()).count()).unwrap_or(0);
    let scenes = std::fs::read_to_string(root.join("scenes.txt"))
        .map(|t| t.lines().filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')).count())
        .unwrap_or(0);
    let mut parts = Vec::new();
    let mut add = |n: usize, one: &str, many: &str| {
        if n > 0 {
            parts.push(format!("{n} {}", if n == 1 { one } else { many }));
        }
    };
    add(scripts, "script", "scripts");
    add(scenes, "new scene", "new scenes");
    add(maps, "changed map", "changed maps");
    add(textures, "texture", "textures");
    if parts.is_empty() { "empty".to_string() } else { parts.join(" · ") }
}

/// Is `name` a folder name a project can have.
fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("give the project a name".into());
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("letters, digits, - and _ only: the name is the project's folder".into());
    }
    Ok(())
}

impl Manager {
    pub fn new(recent: Vec<PathBuf>, current: &Path) -> Self {
        let mut m = Manager {
            recent,
            base: crate::paths::tidy(&crate::play::repository().join("mods")),
            rows: Vec::new(),
            selected: Some(current.to_path_buf()),
            filter: String::new(),
            new_name: None,
            focus_name: false,
            error: None,
            extract: None,
        };
        m.refresh(current);
        m
    }

    /// List the projects again: those opened before, the one open, then the folders of `mods/`.
    pub fn refresh(&mut self, current: &Path) {
        let mut paths: Vec<(PathBuf, bool)> = self.recent.iter().map(|p| (p.clone(), true)).collect();
        if current.is_dir() && !paths.iter().any(|(p, _)| p == current) {
            paths.push((current.to_path_buf(), true));
        }
        let mut found: Vec<PathBuf> = std::fs::read_dir(&self.base)
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect())
            .unwrap_or_default();
        found.sort();
        for p in found {
            if !paths.iter().any(|(q, _)| *q == p) {
                paths.push((p, false));
            }
        }
        self.rows = paths
            .into_iter()
            .map(|(path, recent)| Row {
                name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string()),
                summary: if path.is_dir() { summary(&path) } else { "folder not found".into() },
                exists: path.is_dir(),
                recent,
                path,
            })
            .collect();
        if !self.selected.as_ref().is_some_and(|s| self.rows.iter().any(|r| r.path == *s)) {
            self.selected = self.rows.first().map(|r| r.path.clone());
        }
    }

    /// Put a project first in the list of those opened.
    pub fn opened(recent: &mut Vec<PathBuf>, path: &Path) {
        recent.retain(|p| p != path);
        recent.insert(0, path.to_path_buf());
        recent.truncate(12);
    }

    /// Make the folder of a new project named `name` under `base`.
    fn create(&self, name: &str) -> Result<PathBuf, String> {
        check_name(name)?;
        let path = self.base.join(name);
        if path.exists() {
            return Err(format!("{} exists already: open it instead", path.display()));
        }
        std::fs::create_dir_all(path.join("scripts").join("field")).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(path)
    }

    /// Start dtk on a disc image; the game's files go to `dest`.
    fn start_extract(&mut self, image: &Path, dest: &Path) {
        let repo = crate::play::repository();
        let dtk = repo.join("build").join("tools").join(if cfg!(windows) { "dtk.exe" } else { "dtk" });
        let log = repo.join("build").join("editor-disc-extract.log");
        let run = || -> Result<Child, String> {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let out = std::fs::File::create(&log).map_err(|e| format!("{}: {e}", log.display()))?;
            Command::new(&dtk)
                .args(["disc", "extract", "-q"])
                .arg(image)
                .arg(dest)
                .stdin(Stdio::null())
                .stderr(out.try_clone().map_err(|e| e.to_string())?)
                .stdout(out)
                .spawn()
                .map_err(|e| format!("{}: {e}", dtk.display()))
        };
        match run() {
            Ok(child) => {
                self.error = None;
                self.extract = Some(Extract { child, dest: dest.to_path_buf(), log, started: Instant::now() });
            }
            Err(e) => self.error = Some(format!("the disc image was not extracted: {e}")),
        }
    }

    /// Whether dtk, which the repository's build downloads, is there to extract a disc image.
    fn can_extract() -> bool {
        crate::play::repository().join("build").join("tools").join(if cfg!(windows) { "dtk.exe" } else { "dtk" }).is_file()
    }

    /// Follow a running extraction to its end.
    fn poll_extract(&mut self, ctx: &egui::Context) -> Option<Action> {
        let extract = self.extract.as_mut()?;
        match extract.child.try_wait() {
            Ok(None) => {
                ctx.request_repaint_after(Duration::from_millis(200));
                None
            }
            Ok(Some(status)) => {
                let extract = self.extract.take()?;
                if status.success() {
                    Some(Action::Root(extract.dest))
                } else {
                    let said = std::fs::read_to_string(&extract.log).unwrap_or_default();
                    let last = said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no message");
                    self.error = Some(format!("the disc image was not extracted ({status}): {last}"));
                    None
                }
            }
            Err(e) => {
                self.extract = None;
                self.error = Some(format!("the disc image was not extracted: {e}"));
                None
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, status: &Status) -> Option<Action> {
        let mut action = self.poll_extract(ui.ctx());
        let width = (ui.available_width() - 48.0).min(940.0);
        let margin = ((ui.available_width() - width) / 2.0).max(0.0);
        let height = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.add_space(margin);
            ui.allocate_ui_with_layout(egui::vec2(width, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.add_space(28.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Skies of Arcadia Legends editor").size(22.0).color(theme::TEXT_STRONG));
                        ui.label(RichText::new("Projects").size(15.0).color(theme::TEXT_DIM));
                    });
                    if status.can_close {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Back to the editor").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                action = Some(Action::Close);
                            }
                        });
                    }
                });
                ui.add_space(14.0);
                let setup = 150.0;
                let list_height = (ui.available_height() - setup - 40.0).max(160.0);
                let side = 236.0;
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(egui::vec2(width - side - 14.0, list_height), egui::Layout::top_down(egui::Align::Min), |ui| {
                        if let Some(open) = self.list(ui, status) {
                            action = Some(Action::Open(open));
                        }
                    });
                    ui.add_space(14.0);
                    ui.allocate_ui_with_layout(egui::vec2(side, list_height), egui::Layout::top_down(egui::Align::Min), |ui| {
                        if let Some(a) = self.buttons(ui) {
                            action = Some(a);
                        }
                    });
                });
                ui.add_space(10.0);
                if let Some(e) = &self.error {
                    ui.colored_label(theme::RED, e);
                }
                ui.add_space(4.0);
                if let Some(a) = self.setup(ui, status) {
                    action = Some(a);
                }
            });
        });
        action
    }

    /// The projects. Returns one to open (a double click, or Enter on the one selected).
    fn list(&mut self, ui: &mut egui::Ui, status: &Status) -> Option<PathBuf> {
        let mut open = None;
        ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("🔍 Filter projects").desired_width(f32::INFINITY));
        ui.add_space(4.0);
        let filter = self.filter.to_lowercase();
        let frame = egui::Frame::NONE.fill(theme::PANEL).corner_radius(4.0).inner_margin(4.0);
        frame.show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            egui::ScrollArea::vertical().id_salt("projects").auto_shrink(false).show(ui, |ui| {
                let shown: Vec<&Row> = self.rows.iter().filter(|r| filter.is_empty() || r.name.to_lowercase().contains(&filter)).collect();
                if shown.is_empty() {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| ui.label(RichText::new("No projects yet: make one with New project…").color(theme::TEXT_DIM)));
                }
                let mut select = None;
                for r in shown {
                    let selected = self.selected.as_ref() == Some(&r.path);
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 52.0), Sense::click());
                    let fill = if selected {
                        theme::SELECTION
                    } else if resp.hovered() {
                        theme::HOVER
                    } else {
                        Color32::TRANSPARENT
                    };
                    let p = ui.painter_at(rect);
                    p.rect_filled(rect, 4.0, fill);
                    let name_color = if r.exists { theme::TEXT_STRONG } else { theme::TEXT_DIM };
                    let name = p.text(rect.min + egui::vec2(14.0, 17.0), Align2::LEFT_CENTER, &r.name, FontId::proportional(15.0), name_color);
                    if r.path == status.current {
                        let chip = egui::Rect::from_min_size(egui::pos2(name.right() + 10.0, rect.top() + 8.0), egui::vec2(62.0, 18.0));
                        p.rect_filled(chip, 9.0, theme::GREEN);
                        let text = if status.can_close { "open now" } else { "last open" };
                        p.text(chip.center(), Align2::CENTER_CENTER, text, FontId::proportional(11.0), Color32::WHITE);
                    }
                    p.text(rect.min + egui::vec2(14.0, 37.0), Align2::LEFT_CENTER, r.path.display().to_string(), FontId::proportional(11.0), theme::TEXT_DIM);
                    let summary_color = if r.exists { theme::TEXT } else { theme::ORANGE };
                    p.text(egui::pos2(rect.right() - 14.0, rect.top() + 17.0), Align2::RIGHT_CENTER, &r.summary, FontId::proportional(12.0), summary_color);
                    if resp.clicked() {
                        select = Some(r.path.clone());
                    }
                    if resp.double_clicked() && r.exists {
                        open = Some(r.path.clone());
                    }
                }
                if select.is_some() {
                    self.selected = select;
                }
            });
        });
        if self.new_name.is_none()
            && ui.input(|i| i.key_pressed(egui::Key::Enter))
            && let Some(sel) = self.selected.clone().filter(|s| s.is_dir())
        {
            open = Some(sel);
        }
        open
    }

    /// New project, Open a folder, Open, Remove from the list.
    fn buttons(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let mut action = None;
        let wide = egui::vec2(ui.available_width(), 30.0);
        ui.add_space(26.0);
        if let Some(name) = &mut self.new_name {
            let mut create = false;
            let mut cancel = false;
            egui::Frame::NONE.fill(theme::PANEL).corner_radius(4.0).inner_margin(10.0).show(ui, |ui| {
                ui.label(RichText::new("New project").strong());
                let edit = ui.add(egui::TextEdit::singleline(name).hint_text("its name, e.g. my-mod").desired_width(f32::INFINITY));
                if std::mem::take(&mut self.focus_name) {
                    edit.request_focus();
                }
                create |= edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let place = self.base.join(if name.trim().is_empty() { "…" } else { name.trim() });
                ui.add(egui::Label::new(RichText::new(place.display().to_string()).small().color(theme::TEXT_DIM)).wrap());
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let make = egui::Button::new(RichText::new("Create").color(Color32::WHITE)).fill(theme::GREEN);
                    create |= ui.add(make).clicked();
                    cancel = ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
                });
            });
            if cancel {
                self.new_name = None;
                self.error = None;
            } else if create {
                let name = self.new_name.clone().unwrap_or_default();
                match self.create(name.trim()) {
                    Ok(path) => {
                        self.new_name = None;
                        self.error = None;
                        action = Some(Action::Open(path));
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        } else {
            let new = egui::Button::new(RichText::new("➕ New project…").color(Color32::WHITE)).fill(theme::GREEN).min_size(wide);
            if ui.add(new).on_hover_text("a new mod project: a folder under mods/ for the scripts, maps and textures you change").clicked() {
                self.new_name = Some(String::new());
                self.focus_name = true;
            }
            if ui.add(egui::Button::new("📁 Open a folder…").min_size(wide)).on_hover_text("a project kept somewhere else").clicked()
                && let Some(dir) = rfd::FileDialog::new().set_title("A mod project's folder").pick_folder()
            {
                action = Some(Action::Open(dir));
            }
        }
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(6.0);
        let selected = self.selected.clone().and_then(|s| self.rows.iter().find(|r| r.path == s));
        let exists = selected.is_some_and(|r| r.exists);
        let open = egui::Button::new(RichText::new("Open").strong()).min_size(wide);
        if ui.add_enabled(exists, open).on_hover_text("open the selected project (Enter, or a double click)").clicked()
            && let Some(r) = selected
        {
            action = Some(Action::Open(r.path.clone()));
        }
        let removable = selected.is_some_and(|r| r.recent && !r.path.starts_with(&self.base));
        let tip = if removable { "forget it here; its folder is not touched" } else { "projects in the repository's mods/ folder are always listed" };
        if ui.add_enabled(removable, egui::Button::new("Remove from the list").min_size(wide)).on_hover_text(tip).on_disabled_hover_text(tip).clicked()
            && let Some(path) = self.selected.take()
        {
            self.recent.retain(|p| *p != path);
            self.rows.retain(|r| r.path != path);
            self.selected = self.rows.first().map(|r| r.path.clone());
        }
        action
    }

    /// What the editor needs, and a way to get what is missing.
    fn setup(&mut self, ui: &mut egui::Ui, status: &Status) -> Option<Action> {
        let mut action = None;
        ui.label(RichText::new("SETUP").small().strong().color(theme::TEXT_DIM));
        let line = |ui: &mut egui::Ui, ok: bool, title: &str, detail: &str| {
            // a dot: green when it is there, orange when it is missing
            let (dot, _) = ui.allocate_exact_size(egui::vec2(12.0, ui.spacing().interact_size.y), Sense::hover());
            ui.painter().circle_filled(dot.center(), 4.5, if ok { theme::GREEN } else { theme::ORANGE });
            ui.label(RichText::new(title).color(theme::TEXT_STRONG));
            ui.add(egui::Label::new(RichText::new(detail).color(theme::TEXT_DIM)).truncate()).on_hover_text(detail);
        };
        egui::Frame::NONE.fill(theme::PANEL).corner_radius(4.0).inner_margin(10.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // the game's files
            ui.horizontal(|ui| {
                match status.disc {
                    Some((path, scripts)) => line(ui, true, "Game files", &format!("{scripts} scripts · {path}")),
                    None => line(ui, false, "Game files", "not found: the editor shows the game's own data, read from your disc"),
                }
            });
            if let Some(extract) = &self.extract {
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.add(egui::Spinner::new());
                    ui.label(format!("Extracting the disc image into {}… {} s", extract.dest.display(), extract.started.elapsed().as_secs()));
                });
            } else {
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    let choose = if status.disc.is_some() { "Change the folder…" } else { "Choose the folder…" };
                    if ui.small_button(choose).on_hover_text("the extracted disc: the folder that holds field/").clicked()
                        && let Some(dir) = rfd::FileDialog::new().set_title("The extracted disc: the folder that holds field/").pick_folder()
                    {
                        action = Some(Action::Root(dir));
                    }
                    if status.disc.is_none() {
                        if Self::can_extract() {
                            if ui.small_button("Extract from a disc image…").on_hover_text("your own disc image (ISO, GCM, RVZ…), extracted into build/disc-extract by build/tools/dtk").clicked()
                                && let Some(image) = rfd::FileDialog::new()
                                    .set_title("Your disc image of Skies of Arcadia Legends")
                                    .add_filter("Disc images", &["iso", "gcm", "rvz", "ciso", "gcz", "wia", "nfs"])
                                    .pick_file()
                            {
                                let dest = crate::paths::tidy(&crate::play::repository().join("build").join("disc-extract"));
                                self.start_extract(&image, &dest);
                            }
                        } else {
                            ui.label(RichText::new("or extract your disc image: see the repository's README (dtk disc extract … build/disc-extract)").small().color(theme::TEXT_DIM));
                        }
                    }
                });
            }
            ui.add_space(4.0);
            // the PC port, for Play
            let port = crate::paths::tidy(&crate::play::port_program());
            ui.horizontal(|ui| {
                if port.is_file() {
                    line(ui, true, "PC port", &format!("Play starts scenes in it · {}", port.display()));
                } else {
                    line(ui, false, "PC port", "not built: everything works but Play. Build it with python3 tools/port/build.py (the repository's README)");
                }
            });
            if cfg!(windows) {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if crate::monaco::assets().join("vs").join("loader.js").is_file() {
                        line(ui, true, "Monaco", "the script's text editor");
                    } else {
                        line(ui, false, "Monaco", "not fetched: the editor's own text field is used. Get it with python tools/soa-editor/fetch_monaco.py");
                    }
                });
            }
        });
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_recent_then_found_projects_and_makes_new_ones() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("mods");
        std::fs::create_dir_all(base.join("alpha").join("scripts").join("field")).unwrap();
        std::fs::write(base.join("alpha").join("scripts").join("field").join("me034z.lua"), "").unwrap();
        std::fs::write(base.join("alpha").join("scenes.txt"), "# new scenes\nme034z me034a\n").unwrap();
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let gone = dir.path().join("gone");
        let mut m = Manager::new(vec![elsewhere.clone(), gone.clone()], &elsewhere);
        m.base = base.clone();
        m.refresh(&elsewhere);
        let listed: Vec<(&str, &str, bool)> = m.rows.iter().map(|r| (r.name.as_str(), r.summary.as_str(), r.exists)).collect();
        assert_eq!(listed, [("elsewhere", "empty", true), ("gone", "folder not found", false), ("alpha", "1 script · 1 new scene", true)]);
        assert!(m.create("bad name").is_err() && m.create("alpha").is_err());
        let made = m.create("beta").unwrap();
        assert!(made.join("scripts").join("field").is_dir());
        let mut recent = vec![elsewhere.clone(), gone];
        Manager::opened(&mut recent, &made);
        Manager::opened(&mut recent, &elsewhere);
        assert_eq!(recent[..2], [elsewhere, made]);
    }
}
