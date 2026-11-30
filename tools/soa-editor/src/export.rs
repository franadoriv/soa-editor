//! The Export window: the project as something to run outside the editor. One kind for now, the web
//! (`tools/port/web_export.py`: the PC port's game module with a host in JavaScript and WebGL2, and only
//! the disc files the chosen scenes read). The window chooses the scenes, where the game starts, the scene
//! of the title's New Game and the folder; the exporter runs as a child process whose lines are shown;
//! and an export can be served from this computer and opened in the browser (a page may not fetch its
//! files from `file:`).
//!
//! The choices are kept in the project (`export.json`).

use crate::project::{scene_of, Origin};
use crate::theme;
use eframe::egui::{self, Color32, RichText};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;

const FILE_NAME: &str = "export.json";
/// `Settings::start` for the title screen.
pub const TITLE: &str = "title";
/// The scene the game's own New Game starts in (`titleNewGameScriptPath`).
const OWN_NEW_GAME: &str = "me201a";

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Settings {
    /// The folder the export's folder is made in, and that one's name.
    pub folder: String,
    pub name: String,
    /// The scenes in the export, in lower case, sorted.
    pub scenes: Vec<String>,
    /// `title`, or the scene the game starts in without logos or title.
    pub start: String,
    /// The scene the title's New Game starts in.
    pub new_game: String,
    /// Keep the demos the title plays before it shows.
    pub attract: bool,
    /// Keep the title's menu (New Game, Continue). Without it START at the title begins a new game.
    pub saves: bool,
}

/// What stands at the export's folder.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    /// Nothing, or an empty folder.
    New,
    /// An earlier export: it is replaced.
    Replaced,
    /// A folder with other files, or a file: the exporter refuses it.
    Refused,
}

impl Settings {
    /// The choices for a project that has none: its own scenes, from the title, New Game in the first of
    /// its new scenes, into `build/web-export/<the project's name>` of the repository.
    pub fn first(project: &Path, rows: &[(String, Origin)]) -> Self {
        let own: Vec<String> = rows.iter().filter(|(_, o)| *o != Origin::Disc).map(|(s, _)| s.clone()).collect();
        let new_game = rows.iter().find(|(_, o)| *o == Origin::New).or(rows.iter().find(|(_, o)| *o != Origin::Disc));
        Settings {
            folder: crate::paths::tidy(&crate::play::repository().join("build").join("web-export")).display().to_string(),
            name: project.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "export".into()),
            new_game: new_game.map(|(s, _)| s.clone()).unwrap_or_default(),
            scenes: { let mut own = own; own.sort(); own },
            start: TITLE.into(),
            attract: false,
            saves: false,
        }
    }

    pub fn load(project: &Path) -> Result<Option<Self>, String> {
        let path = project.join(FILE_NAME);
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn save(&self, project: &Path) -> Result<(), String> {
        let path = project.join(FILE_NAME);
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(project).and_then(|()| std::fs::write(&path, text + "\n")).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn has(&self, scene: &str) -> bool {
        self.scenes.iter().any(|s| s == scene)
    }

    /// Put a scene in the export or take it out. The start and New Game's scene follow: a scene taken out
    /// is no longer either, and the first scene put in is New Game's.
    pub fn set(&mut self, scene: &str, on: bool) {
        self.scenes.retain(|s| s != scene);
        if on {
            self.scenes.push(scene.to_owned());
            self.scenes.sort();
            if self.new_game.is_empty() {
                self.new_game = scene.to_owned();
            }
        } else {
            if self.start == scene {
                self.start = TITLE.into();
            }
            if self.new_game == scene {
                self.new_game = self.scenes.first().cloned().unwrap_or_default();
            }
        }
    }

    /// The export's folder.
    pub fn out(&self) -> PathBuf {
        Path::new(self.folder.trim()).join(self.name.trim())
    }

    pub fn target(&self) -> Target {
        let out = self.out();
        let Ok(entries) = std::fs::read_dir(&out) else {
            return if out.exists() { Target::Refused } else { Target::New };
        };
        let empty = entries.filter_map(Result::ok).all(|e| e.file_name() == ".DS_Store");
        if empty {
            Target::New
        } else if out.join("manifest.json").is_file() && out.join("guest.wasm").is_file() {
            Target::Replaced
        } else {
            Target::Refused
        }
    }

    /// Why these choices cannot be exported, if they cannot.
    pub fn problem(&self) -> Option<String> {
        let name = self.name.trim();
        if self.scenes.is_empty() {
            Some("Choose at least one scene.".into())
        } else if self.start != TITLE && !self.has(&self.start) {
            Some(format!("The start, {}, is not one of the scenes of the export.", self.start))
        } else if !self.has(&self.new_game) {
            Some("Choose the scene New Game starts in, among the scenes of the export.".into())
        } else if self.folder.trim().is_empty() {
            Some("Choose the destination folder.".into())
        } else if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\', ':']) {
            Some("The folder's name is one name: no /, \\ or :, and no dot in front.".into())
        } else if self.target() == Target::Refused {
            Some(format!("{} holds other files and is not an earlier export: it is not replaced. Choose another name.", self.out().display()))
        } else {
            None
        }
    }

    /// The exporter's arguments after the script's name.
    pub fn arguments(&self, project: &Path, disc: &Path, frames: Option<u32>) -> Vec<String> {
        let mut v = vec![
            "--project".to_owned(), project.display().to_string(),
            "--disc".to_owned(), disc.display().to_string(),
            "--scenes".to_owned(), self.scenes.join(","),
            "--start".to_owned(), self.start.clone(),
            "--new-game".to_owned(), self.new_game.clone(),
            "--out".to_owned(), self.out().display().to_string(),
        ];
        if self.attract {
            v.push("--attract".into());
        }
        if self.saves {
            v.push("--saves".into());
        }
        if let Some(n) = frames {
            v.extend(["--frames".to_owned(), n.to_string()]);
        }
        v
    }
}

/// The scenes there are to choose from, of the editor's scripts: the project's first, then the disc's.
pub fn rows(entries: &[crate::project::Entry]) -> Vec<(String, Origin)> {
    let mut v: Vec<(String, Origin)> =
        entries.iter().filter(|e| scene_of(&e.stem).is_some()).map(|e| (e.stem.to_ascii_lowercase(), e.origin)).collect();
    v.sort_by(|a, b| (a.1 == Origin::Disc, &a.0).cmp(&(b.1 == Origin::Disc, &b.0)));
    v.dedup_by(|a, b| a.0 == b.0);
    v
}

/// The exporter needs the game module that the macOS build of the port leaves, and Python.
pub fn ready() -> Result<(), String> {
    let repo = crate::play::repository();
    for needed in ["build/port-macos/guest.wasm", "build/port-macos/soal", "tools/port/web_export.py"] {
        if !repo.join(needed).is_file() {
            return Err(format!("The web export needs {needed}, which the macOS build of the port leaves (python3 tools/port/build.py)."));
        }
    }
    Ok(())
}

fn python() -> std::ffi::OsString {
    std::env::var_os("SOAL_PYTHON").unwrap_or_else(|| if cfg!(windows) { "python".into() } else { "python3".into() })
}

/// Open a folder, or an address in the browser, with the system's program for it.
pub fn open_external(what: impl AsRef<std::ffi::OsStr>) {
    let program = if cfg!(windows) { "explorer" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let _ = Command::new(program).arg(what).spawn();
}

/// The exporter while it runs: a child process, and its lines as two threads read them.
struct Job {
    child: Child,
    lines: Receiver<String>,
}

impl Job {
    fn start(arguments: &[String]) -> Result<Job, String> {
        let repo = crate::play::repository();
        let mut child = Command::new(python())
            .current_dir(&repo)
            .arg(repo.join("tools").join("port").join("web_export.py"))
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{}: {e}", python().to_string_lossy()))?;
        let (send, lines) = std::sync::mpsc::channel();
        let (out, err) = (child.stdout.take(), child.stderr.take());
        let pipes: [Option<Box<dyn Read + Send>>; 2] = [out.map(|p| Box::new(p) as _), err.map(|p| Box::new(p) as _)];
        for pipe in pipes.into_iter().flatten() {
            let send = send.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                    if send.send(line).is_err() {
                        break;
                    }
                }
            });
        }
        Ok(Job { child, lines })
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// An export's folder served on this computer, until dropped.
pub struct Server {
    pub root: PathBuf,
    port: u16,
    stop: Arc<AtomicBool>,
}

impl Server {
    pub fn start(root: PathBuf) -> Result<Server, String> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("no local port to serve on: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let (stopped, folder) = (stop.clone(), root.clone());
        std::thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let folder = folder.clone();
                        std::thread::spawn(move || {
                            let _ = serve(stream, &folder);
                        });
                    }
                    // nobody is asking (the listener does not block, so that the stop is seen)
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(15)),
                }
            }
        });
        Ok(Server { root, port, stop })
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// `%41` to `A`, for the path of a request.
fn percent_decoded(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut at = 0;
    while at < b.len() {
        let hex = (b[at] == b'%').then(|| text.get(at + 1..at + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        match hex {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(b[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Answer one GET with a file of the folder.
fn serve(stream: std::net::TcpStream, folder: &Path) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request = String::new();
    reader.read_line(&mut request)?;
    let mut header = String::new();
    while reader.read_line(&mut header)? > 2 {
        header.clear();
    }
    let mut stream = stream;
    let mut words = request.split_whitespace();
    let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or("/"));
    let path = percent_decoded(target.split(['?', '#']).next().unwrap_or("/"));
    let relative = path.trim_start_matches('/');
    let relative = if relative.is_empty() { "index.html" } else { relative };
    // a name inside the folder: no step up, no absolute part
    let inside = Path::new(relative).components().all(|c| matches!(c, std::path::Component::Normal(_)));
    let file = folder.join(relative);
    if method != "GET" || !inside || !file.is_file() {
        return stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    }
    let kind = match file.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript",
        Some("json") => "application/json",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    };
    let mut body = std::fs::File::open(&file)?;
    let length = body.metadata()?.len();
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n")?;
    std::io::copy(&mut body, &mut stream)?;
    Ok(())
}

/// What the window asks of the editor.
pub enum Request {
    Close,
    /// Export with the window's choices (the editor saves and compiles the project first), and then
    /// serve the export and open it in the browser.
    Start { run: bool },
}

pub struct Export {
    pub settings: Settings,
    rows: Vec<(String, Origin)>,
    filter: String,
    job: Option<Job>,
    run_after: bool,
    /// The exporter's lines, and how its last run ended: its summary, or why it failed.
    lines: Vec<String>,
    pub outcome: Option<Result<String, String>>,
    /// The folder of the last export made from this window.
    exported: Option<PathBuf>,
    pub server: Option<Server>,
    /// Retraces to follow each scene for; the exporter's own when None. For the tests.
    pub frames: Option<u32>,
    /// Open the browser when an export is served. Not in the tests.
    pub browser: bool,
}

impl Export {
    pub fn new(project: &Path, entries: &[crate::project::Entry]) -> Result<Self, String> {
        let rows = rows(entries);
        let settings = Settings::load(project)?.unwrap_or_else(|| Settings::first(project, &rows));
        Ok(Export {
            settings, rows, filter: String::new(), job: None, run_after: false, lines: Vec::new(), outcome: None, exported: None,
            server: None, frames: None, browser: true,
        })
    }

    pub fn running(&self) -> bool {
        self.job.is_some()
    }

    pub fn fail(&mut self, why: impl Into<String>) {
        self.outcome = Some(Err(why.into()));
    }

    /// Start the exporter. The project is saved and compiled already.
    pub fn start(&mut self, project: &Path, disc: &Path, run: bool) {
        self.lines.clear();
        self.outcome = None;
        self.server = None;
        self.run_after = run;
        let begun = ready()
            .and_then(|()| self.settings.save(project))
            // the exporter reads the compiled files there; a project without changes has none
            .and_then(|()| std::fs::create_dir_all(project.join("build")).map_err(|e| e.to_string()))
            .and_then(|()| Job::start(&self.settings.arguments(project, disc, self.frames)));
        match begun {
            Ok(job) => self.job = Some(job),
            Err(e) => self.fail(e),
        }
    }

    pub fn cancel(&mut self) {
        if self.job.take().is_some() {
            self.fail("The export was cancelled.");
        }
    }

    /// Serve the last export and open it in the browser.
    pub fn run(&mut self) {
        let Some(folder) = self.exported.clone() else { return };
        if self.server.as_ref().is_none_or(|s| s.root != folder) {
            match Server::start(folder) {
                Ok(server) => self.server = Some(server),
                Err(e) => return self.fail(e),
            }
        }
        if let (true, Some(server)) = (self.browser, &self.server) {
            open_external(server.url());
        }
    }

    /// Take the exporter's new lines; when it has ended, note how. True while it runs.
    pub fn poll(&mut self) -> bool {
        let Some(job) = &mut self.job else { return false };
        loop {
            match job.lines.try_recv() {
                Ok(line) => self.lines.push(line),
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        // both pipes are closed: the exporter has ended
        let status = job.child.wait().ok();
        self.job = None;
        if status.is_some_and(|s| s.success()) {
            let summary = self.lines.iter().find(|l| l.starts_with("exported ")).cloned().unwrap_or_else(|| "exported".into());
            self.outcome = Some(Ok(summary));
            self.exported = Some(self.settings.out());
            if self.run_after {
                self.run();
            }
        } else {
            let why = self.lines.iter().rev().find(|l| !l.trim().is_empty()).cloned().unwrap_or_else(|| "the exporter ended without a word".into());
            self.fail(why);
        }
        false
    }

    /// The window. `dirty`: the project has unsaved changes, which an export saves first.
    pub fn show(&mut self, ctx: &egui::Context, dirty: bool) -> Option<Request> {
        if self.poll() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let mut request = None;
        let running = self.running();
        let modal = egui::Modal::new(egui::Id::unique("export-window")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.0).clamp(300.0, 780.0));
            ui.label(RichText::new("Export").heading());
            ui.add_space(6.0);
            ui.horizontal_top(|ui| {
                // a box of a set height: a separator here would grow with the window, frame after frame
                egui::Frame::NONE.fill(theme::FIELD).inner_margin(egui::Margin::same(6)).corner_radius(3).show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(150.0);
                        ui.set_min_height(372.0);
                        ui.label(RichText::new("Platform").small().color(theme::TEXT_DIM));
                        let _ = ui.selectable_label(true, "🌐 Web (WebGL2)");
                        for later in ["💿 GameCube disc", "🖥 PC program"] {
                            ui.add_enabled(false, egui::Button::selectable(false, later)).on_disabled_hover_text("not made yet");
                        }
                    });
                });
                ui.add_enabled_ui(!running, |ui| ui.vertical(|ui| self.choices(ui)));
            });
            ui.add_space(4.0);
            ui.separator();
            self.progress(ui);
            let problem = ready().err().or_else(|| self.settings.problem());
            if let (Some(problem), false) = (&problem, running) {
                ui.colored_label(theme::ORANGE, problem);
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if running {
                    ui.spinner();
                    if ui.button("Cancel").clicked() {
                        self.cancel();
                    }
                    return;
                }
                let export = egui::Button::new(RichText::new("Export").strong().color(Color32::WHITE)).fill(theme::ACCENT);
                let tip = if dirty { "the unsaved changes are saved and the project compiled first" } else { "the project is compiled first" };
                if ui.add_enabled(problem.is_none(), export).on_hover_text(tip).clicked() {
                    request = Some(Request::Start { run: false });
                }
                if ui.add_enabled(problem.is_none(), egui::Button::new("Export and Run")).on_hover_text("export, then serve the folder from this computer and open it in the browser").clicked() {
                    request = Some(Request::Start { run: true });
                }
                if ui.button("Close").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    request = Some(Request::Close);
                }
            });
        });
        if modal.should_close() && !running {
            request = Some(Request::Close);
        }
        request
    }

    /// The right side: the scenes, where the game starts, the folder.
    fn choices(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Scenes in the export").strong());
            ui.label(RichText::new(format!("{} of {}", self.settings.scenes.len(), self.rows.len())).color(theme::TEXT_DIM));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Filter scenes").desired_width(150.0));
            });
        });
        let filter = self.filter.trim().to_ascii_lowercase();
        egui::Frame::NONE.fill(theme::FIELD).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("export-scenes").max_height(190.0).auto_shrink([false, false]).show(ui, |ui| {
                let mut change = None;
                for (stem, origin) in self.rows.iter().filter(|(s, _)| s.contains(&filter)) {
                    ui.horizontal(|ui| {
                        let mut on = self.settings.has(stem);
                        if ui.checkbox(&mut on, RichText::new(stem).monospace()).changed() {
                            change = Some((stem.clone(), on));
                        }
                        match origin {
                            Origin::New => ui.label(RichText::new("new").small().color(theme::GREEN)),
                            Origin::Modified => ui.label(RichText::new("changed").small().color(theme::ORANGE)),
                            Origin::Disc => ui.label(""),
                        };
                    });
                }
                if let Some((stem, on)) = change {
                    self.settings.set(&stem, on);
                }
                if self.rows.is_empty() {
                    ui.label(RichText::new("No disc is loaded: there are no scenes to choose.").color(theme::TEXT_DIM));
                }
            });
        });
        ui.add_space(6.0);
        let scenes = self.settings.scenes.clone();
        egui::Grid::new("export-choices").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
            ui.label("Starts in");
            let shown = if self.settings.start == TITLE { "Main menu (the title)".to_owned() } else { self.settings.start.clone() };
            egui::ComboBox::from_id_salt("export-start").width(200.0).selected_text(shown).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.settings.start, TITLE.to_owned(), "Main menu (the title)");
                for scene in &scenes {
                    ui.selectable_value(&mut self.settings.start, scene.clone(), RichText::new(scene).monospace());
                }
            });
            ui.end_row();
            ui.label("New Game starts in").on_hover_text("the scene the title's New Game enters, in place of the game's first one (me201a)");
            let shown = if self.settings.new_game.is_empty() { "—".to_owned() } else { self.settings.new_game.clone() };
            egui::ComboBox::from_id_salt("export-new-game").width(200.0).selected_text(RichText::new(shown).monospace()).show_ui(ui, |ui| {
                for scene in &scenes {
                    let label = if scene == OWN_NEW_GAME { format!("{scene}  (the game's own)") } else { scene.clone() };
                    ui.selectable_value(&mut self.settings.new_game, scene.clone(), RichText::new(label).monospace());
                }
            });
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut self.settings.attract, "Keep the demos the title plays (a larger export)");
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut self.settings.saves, "Saved games: the title's menu, with Continue")
                .on_hover_text("Without it, START at the title begins a new game. The browser does not keep the memory card between sessions.");
            ui.end_row();
            ui.label("Destination");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.settings.folder).desired_width(330.0));
                if ui.button("Browse…").clicked()
                    && let Some(folder) = rfd::FileDialog::new().set_directory(self.settings.folder.trim()).pick_folder()
                {
                    self.settings.folder = folder.display().to_string();
                }
            });
            ui.end_row();
            ui.label("Folder name");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.settings.name).desired_width(200.0));
                let (text, color) = match self.settings.target() {
                    Target::New => ("a new folder", theme::TEXT_DIM),
                    Target::Replaced => ("an earlier export: it is replaced", theme::ORANGE),
                    Target::Refused => ("not an export: it is not replaced", theme::RED),
                };
                ui.label(RichText::new(text).small().color(color));
            });
            ui.end_row();
        });
    }

    /// The exporter's last lines and how it ended.
    fn progress(&mut self, ui: &mut egui::Ui) {
        if self.lines.is_empty() && self.outcome.is_none() {
            ui.label(RichText::new("Only the disc files that the chosen scenes and the title read are copied. The folder holds the game's code and data: it is for your own use.").small().color(theme::TEXT_DIM));
            return;
        }
        match &self.outcome {
            // while it runs: the steps so far
            None => {
                let from = self.lines.len().saturating_sub(4);
                for line in &self.lines[from..] {
                    ui.label(RichText::new(line).monospace().small().color(theme::TEXT_DIM));
                }
            }
            Some(Ok(summary)) => {
                for note in self.lines.iter().filter_map(|l| l.strip_prefix("note: ")) {
                    ui.colored_label(theme::ORANGE, format!("⚠ {note}"));
                }
                // "exported 1 scene to <folder>: 48 files, 27.1 MB, in 26 s": the folder is shown above
                let sizes = summary.rsplit_once(": ").map_or(summary.as_str(), |(_, sizes)| sizes);
                ui.colored_label(theme::GREEN, format!("✔ Exported: {sizes}"));
                ui.horizontal(|ui| {
                    if ui.button("📁 Show the folder").clicked()
                        && let Some(folder) = &self.exported
                    {
                        open_external(folder);
                    }
                    if ui.button("▶ Run in the browser").on_hover_text("serve the folder from this computer and open it").clicked() {
                        self.run();
                    }
                    if let Some(server) = &self.server {
                        ui.label(RichText::new(format!("served at {}", server.url())).monospace().small());
                        if ui.small_button("stop").clicked() {
                            self.server = None;
                        }
                    }
                });
            }
            Some(Err(why)) => {
                ui.colored_label(theme::RED, format!("✖ {why}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole way, when the port is built and the disc extracted: the exporter makes the folder for a
    /// scene of the disc from the title, the folder is served, and a second export replaces it.
    #[test]
    fn the_exporter_makes_a_folder_that_is_served() {
        let disc = crate::play::repository().join("build").join("disc-extract").join("files");
        if ready().is_err() || !disc.join("field").join("me002a.sct").is_file() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("mine");
        let entries = [crate::project::Entry { stem: "me002a".into(), origin: Origin::Disc, disc: None, stale: false }];
        let mut export = Export::new(&project, &entries).unwrap();
        assert!(export.settings.scenes.is_empty(), "a project without scenes of its own starts with none chosen");
        export.settings.folder = dir.path().display().to_string();
        export.settings.name = "game".into();
        export.settings.set("me002a", true);
        assert_eq!(export.settings.problem(), None);
        export.frames = Some(1500);
        export.browser = false;
        export.start(&project, &disc, true);
        let began = std::time::Instant::now();
        while export.poll() {
            assert!(began.elapsed().as_secs() < 240, "the exporter does not end:\n{}", export.lines.join("\n"));
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let summary = export.outcome.clone().unwrap().unwrap_or_else(|e| panic!("{e}\n{}", export.lines.join("\n")));
        assert!(summary.starts_with("exported 1 scene"), "{summary}");
        let out = export.settings.out();
        for name in ["index.html", "soal.js", "gl.js", "guest.wasm", "card-a.raw", "disc/sys/main.dol"] {
            assert!(out.join(name).is_file(), "{name}");
        }
        let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(out.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["scenes"], serde_json::json!(["me002a"]));
        assert_eq!((manifest["start"].as_str(), manifest["env"]["SOAL_NEW_GAME_SCENE"].as_str(), manifest["env"]["SOAL_ATTRACT"].as_str()), (Some("title"), Some("me002a"), Some("0")));
        let files: Vec<String> = manifest["files"].as_object().unwrap().keys().map(|k| k.to_ascii_lowercase()).collect();
        for name in ["disc/files/field/me002a.sct", "disc/files/title/title0.mld", "disc/files/player.mld"] {
            assert!(files.iter().any(|f| f == name), "{name} is not in the export");
        }
        assert!(!files.iter().any(|f| f.contains("me299a") || f.contains("me201a")), "scenes that were not chosen are not exported");
        assert_eq!(Settings::load(&project).unwrap().as_ref(), Some(&export.settings), "the choices are kept in the project");
        // served, as Export and Run leaves it
        let server = export.server.as_ref().expect("the export is served");
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", server.port)).unwrap();
        write!(stream, "GET /manifest.json HTTP/1.1\r\n\r\n").unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200 OK") && answer.contains("\"me002a\""));
        assert_eq!(export.settings.target(), Target::Replaced, "the next export replaces this one");
    }

    fn settings(dir: &Path) -> Settings {
        Settings {
            folder: dir.display().to_string(), name: "game".into(), scenes: vec!["me034a".into(), "me034z".into()],
            start: TITLE.into(), new_game: "me034z".into(), attract: false, saves: false,
        }
    }

    #[test]
    fn the_choices_follow_the_scenes_and_are_kept_in_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let rows = vec![("me034z".to_owned(), Origin::New), ("me002a".to_owned(), Origin::Modified), ("me201a".to_owned(), Origin::Disc)];
        let mut s = Settings::first(&dir.path().join("black-moon"), &rows);
        assert_eq!((s.scenes.as_slice(), s.start.as_str(), s.new_game.as_str(), s.name.as_str()), (&["me002a".to_owned(), "me034z".to_owned()][..], TITLE, "me034z", "black-moon"));
        assert_eq!(s.problem(), None);
        s.start = "me002a".into();
        s.set("me002a", false);
        assert_eq!(s.start, TITLE, "a scene taken out is not the start");
        s.set("me034z", false);
        assert!(s.new_game.is_empty() && s.problem().unwrap().contains("at least one scene"));
        s.set("me201a", true);
        assert_eq!(s.new_game, "me201a", "the first scene put in is New Game's");
        s.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()).unwrap(), Some(s.clone()));
        let arguments = s.arguments(Path::new("/p"), Path::new("/d"), Some(600)).join(" ");
        assert!(arguments.contains("--scenes me201a --start title --new-game me201a") && arguments.ends_with("--frames 600"), "{arguments}");
        assert!(!arguments.contains("--saves"), "an export has no saved games unless asked: {arguments}");
        s.saves = true;
        assert!(s.arguments(Path::new("/p"), Path::new("/d"), None).ends_with(&["--saves".to_owned()]));
        s.saves = false;
        s.name = "../elsewhere".into();
        assert!(s.problem().unwrap().contains("one name"));
    }

    #[test]
    fn only_an_empty_folder_or_an_earlier_export_is_a_destination() {
        let dir = tempfile::tempdir().unwrap();
        let s = settings(dir.path());
        assert_eq!(s.target(), Target::New);
        std::fs::create_dir(s.out()).unwrap();
        assert_eq!(s.target(), Target::New, "an empty folder");
        std::fs::write(s.out().join("notes.txt"), "mine").unwrap();
        assert_eq!(s.target(), Target::Refused);
        assert!(s.problem().unwrap().contains("not an earlier export"));
        std::fs::write(s.out().join("manifest.json"), "{}").unwrap();
        std::fs::write(s.out().join("guest.wasm"), "").unwrap();
        assert_eq!((s.target(), s.problem()), (Target::Replaced, None));
    }

    #[test]
    fn an_export_is_served_from_its_folder_and_nothing_outside_it() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("game");
        std::fs::create_dir_all(folder.join("disc files")).unwrap();
        std::fs::write(folder.join("index.html"), "<p>the page</p>").unwrap();
        std::fs::write(folder.join("disc files").join("a.bin"), [1u8, 2, 3]).unwrap();
        std::fs::write(dir.path().join("secret.txt"), "outside").unwrap();
        let server = Server::start(folder).unwrap();
        let get = |target: &str| {
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", server.port)).unwrap();
            write!(stream, "GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
            let mut answer = Vec::new();
            stream.read_to_end(&mut answer).unwrap();
            answer
        };
        let page = String::from_utf8(get("/?auto")).unwrap();
        assert!(page.starts_with("HTTP/1.1 200 OK") && page.contains("text/html") && page.ends_with("<p>the page</p>"), "{page}");
        assert!(get("/disc%20files/a.bin").ends_with(&[b'\n', 1, 2, 3]));
        for outside in ["/../secret.txt", "/%2e%2e/secret.txt", "/missing.js"] {
            assert!(get(outside).starts_with(b"HTTP/1.1 404"), "{outside}");
        }
    }
}
