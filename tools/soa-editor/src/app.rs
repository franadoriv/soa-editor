//! The editor window, laid out as the big engines' editors are: a menu bar and a toolbar; docks of panels
//! (Content, Outliner, Details, Output, Problems; `workspace.rs`) around the open documents (a script, as
//! its listing or its Lua source; the scene's map; a model file); a status bar. The documents can be split
//! in two panes, scripts in one and the map or model in the other, with the map of the script shown loaded
//! beside it. The layout, the project and the open documents are kept between runs (eframe's storage).

use crate::paths;
use crate::project::{Entry, Origin, Project, Saved};
use crate::scene_view::SceneAction;
use crate::script_edit::{Action, LuaEditor};
use crate::sct::{
    self,
    ops::OPS,
    text,
    view::{self, Listing, Style},
};
use crate::theme;
use crate::workspace::{self, Dock, Layout, Panel};
use eframe::egui::{self, Color32, RichText};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

/// wgpu's default also probes OpenGL, and on some Windows drivers that probe shows a
/// "LoadLibrary failed with error 126" dialog. Use DX12 on Windows unless WGPU_BACKEND says otherwise.
fn wgpu_options() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::egui_wgpu::{wgpu, WgpuSetup, WgpuSetupCreateNew};
    let mut setup = WgpuSetupCreateNew::without_display_handle();
    let preferred = if cfg!(windows) { wgpu::Backends::DX12 } else { wgpu::Backends::PRIMARY };
    setup.instance_descriptor.backends = wgpu::Backends::from_env().unwrap_or(preferred);
    eframe::egui_wgpu::WgpuConfiguration { wgpu_setup: WgpuSetup::CreateNew(setup), ..Default::default() }
}

/// The key of the editor's state in eframe's storage.
const STORE: &str = "workspace";

pub fn run(
    located: Result<PathBuf, String>,
    open: Option<String>,
    goto: Option<usize>,
    project: Option<PathBuf>,
    edit: bool,
    run: bool,
    scene: Option<(String, Option<u32>)>,
    split: Option<String>,
    texts: bool,
) -> ExitCode {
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
            theme::apply(&cc.egui_ctx);
            let stored: Stored = cc.storage.and_then(|s| eframe::get_value(s, STORE)).unwrap_or_default();
            let mut app = App::new(located, project, stored);
            match split.as_deref() {
                Some("side") => app.set_split(Split::SideBySide),
                Some("stacked") => app.set_split(Split::Stacked),
                Some("none") => app.set_split(Split::None),
                Some(other) => app.fail(format!("--split {other}: side, stacked or none")),
                None => {}
            }
            // the 3D views draw on the graphics card, unless SOA_EDITOR_CPU asks for the CPU renderer
            if let Some(state) = cc.wgpu_render_state.as_ref()
                && std::env::var_os("SOA_EDITOR_CPU").is_none()
            {
                let gpu = crate::gpu::Gpu::new(state);
                app.scene.set_gpu(gpu.clone());
                app.models.set_gpu(gpu);
                app.report(Level::Info, format!("3D views: {} ({:?})", state.adapter.get_info().name, state.adapter.get_info().backend));
            }
            if let Some(name) = open {
                app.open_named(&name, edit, goto);
                if texts && app.script().is_some() {
                    app.show_message(app.active, 0);
                }
            }
            if run {
                app.play();
            }
            if let Some((stem, object)) = &scene {
                app.open_script(stem, true, true);
                app.show_scene(stem, *object);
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

/// What is kept between runs.
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    layout: Layout,
    project: Option<String>,
    documents: Vec<StoredDoc>,
    active: usize,
    content: ContentKind,
    /// Grows with Reset layout: the docks' ids, so that they forget their sizes.
    panel_salt: u32,
    split: Split,
    map_beside: bool,
}

impl Default for Stored {
    fn default() -> Self {
        Stored {
            layout: Layout::default(),
            project: None,
            documents: Vec::new(),
            active: 0,
            content: ContentKind::default(),
            panel_salt: 0,
            split: Split::default(),
            map_beside: true,
        }
    }
}

/// The document area: one pane, or two (scripts in the first; the scene and the model file in the second)
/// side by side or one above the other.
#[derive(Serialize, Deserialize, Default, PartialEq, Eq, Clone, Copy)]
enum Split {
    #[default]
    None,
    SideBySide,
    Stacked,
}

#[derive(Serialize, Deserialize)]
enum StoredDoc {
    Script { stem: String, lua: bool },
    Scene { stem: String },
    Models { file: String },
}

#[derive(Serialize, Deserialize, Default, PartialEq, Eq, Clone, Copy)]
enum ContentKind {
    #[default]
    Scripts,
    Models,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Info,
    Done,
    Warn,
    Error,
    /// A line the PC port printed.
    Port,
}

impl Level {
    fn color(self) -> Color32 {
        match self {
            Level::Info => theme::TEXT,
            Level::Done => color(Style::Str),
            Level::Warn => theme::ORANGE,
            Level::Error => theme::RED,
            Level::Port => theme::TEXT_DIM,
        }
    }
}

struct LogLine {
    /// Seconds since the editor started.
    at: f32,
    level: Level,
    text: String,
}

/// A script's listing: the parsed SCT, its analysis and the rows shown.
struct ListingDoc {
    name: String,
    script: sct::Script,
    an: sct::Analysis,
    listing: Listing,
}

#[derive(PartialEq, Clone, Copy)]
enum View {
    Listing,
    Lua,
    /// The messages, apart from the Lua text (`sct::messages`).
    Texts,
}

/// An open script: its listing (from the project's compiled SCT when there is one), its Lua source once
/// asked for, the view shown, and the listing's selection.
struct ScriptDoc {
    stem: String,
    view: View,
    listing: Option<ListingDoc>,
    /// Why there is no listing.
    note: Option<String>,
    editor: Option<LuaEditor>,
    selected: Option<usize>,
    scroll_to: Option<usize>,
    back: Vec<usize>,
    /// The Texts tab: the message selected, the filter, the id being typed for it, a scroll to it.
    text_sel: Option<usize>,
    text_filter: String,
    text_id: String,
    text_scroll: bool,
}

enum Document {
    Script(Box<ScriptDoc>),
    /// The scene open in `App::scene`.
    Scene,
    /// The model file open in `App::models`.
    Models,
}

struct Tab {
    doc: Document,
    /// Opened by a single click in Content: the next single click opens its script in this tab instead.
    preview: bool,
}

#[derive(PartialEq, Clone, Copy)]
enum Kind {
    Listing,
    Lua,
    Scene,
    Models,
}

/// A line of the Problems panel and where a click goes.
struct Problem {
    level: Level,
    text: String,
    /// Open this script's Lua at this line.
    lua: Option<(String, Option<usize>)>,
    /// Show this row of the active listing.
    row: Option<usize>,
}

enum ContentAction {
    Restore,
    Preview,
    Lua,
    Listing,
    Map,
    Play,
}

struct App {
    layout: Layout,
    panel_salt: u32,
    tabs: Vec<Tab>,
    active: usize,
    /// The split of the document area, the document each pane shows, and whether the map of the script
    /// shown is loaded into the second pane (`beside_for`: the script it was loaded for).
    split: Split,
    shown: [Option<usize>; 2],
    map_beside: bool,
    beside_for: Option<String>,
    models: crate::models_view::ModelsState,
    scene: crate::scene_view::SceneState,
    root_input: String,
    files: Vec<PathBuf>,
    project: Project,
    project_input: String,
    /// The disc's scripts and the project's.
    entries: Vec<Entry>,
    content: ContentKind,
    content_filter: String,
    /// The name being typed for a new script, and for a new scene the scene whose map it uses.
    new_name: Option<(String, String)>,
    label_filter: String,
    show_text_labels: bool,
    log: Vec<LogLine>,
    show_port_log: bool,
    /// The last message, for the status bar.
    message: Option<(Level, String)>,
    started: Instant,
    /// The PC port started by Play, while it runs, and its scene; how its last run ended, and the fatal
    /// error it printed, if any.
    play: Option<std::process::Child>,
    play_stem: Option<String>,
    port_end: Option<String>,
    port_fatal: Option<String>,
    /// What the running scene's script has run (kept after the port closes), and when the file was read.
    trace: Option<crate::play::Trace>,
    trace_read: Option<(Instant, Option<std::time::SystemTime>)>,
    /// How much of the port's log has been read into Output, and when.
    port_log: u64,
    port_log_read: Instant,
    /// A document whose unsaved changes wait for a decision before it closes; the window, likewise.
    closing: Option<usize>,
    /// A script to restore to the disc's version (or to delete, if new), once confirmed.
    restoring: Option<String>,
    quitting: bool,
    may_quit: bool,
    folders_window: bool,
    help_window: bool,
    /// The scene's last status message, already logged.
    scene_status: Option<(bool, String)>,
    /// The Lua documents' text editor on Windows (Monaco), why it is not used, and where the Lua document
    /// shown this frame wants it (its area, its document).
    monaco: Option<crate::monaco::Monaco>,
    monaco_off: Option<String>,
    monaco_slot: Option<(egui::Rect, usize)>,
    /// SOA_MONACO_DEMO was acted on (suggest, signature, hover, trace: for the editor's captures).
    monaco_demo: bool,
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

pub(crate) fn color(style: Style) -> Color32 {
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

/// A path without `.` and `..` (the defaults are made from the crate's folder), for showing.
fn tidy(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir if matches!(out.components().next_back(), Some(Component::Normal(_))) => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// A path in the Details: its name, and the whole path dim, cut to the panel's width (the whole of it on hover).
fn path_label(ui: &mut egui::Ui, what: &str, p: &str) {
    ui.label(what);
    ui.add(egui::Label::new(RichText::new(p).small().color(theme::TEXT_DIM)).truncate()).on_hover_text(p);
}

/// The labels of a script's Lua text (`::name::`), with their lines (1-based).
fn lua_labels(text: &str) -> Vec<(usize, String)> {
    text.lines()
        .enumerate()
        .filter_map(|(k, l)| {
            let t = l.trim();
            let name = t.strip_prefix("::")?.strip_suffix("::")?;
            (!name.is_empty() && !name.contains(' ')).then(|| (k + 1, name.to_string()))
        })
        .collect()
}

impl ScriptDoc {
    fn new(stem: String) -> Self {
        ScriptDoc {
            stem,
            view: View::Listing,
            listing: None,
            note: None,
            editor: None,
            selected: None,
            scroll_to: None,
            back: Vec::new(),
            text_sel: None,
            text_filter: String::new(),
            text_id: String::new(),
            text_scroll: false,
        }
    }

    fn dirty(&self) -> bool {
        self.editor.as_ref().is_some_and(|e| e.dirty())
    }

    fn go(&mut self, row: usize) {
        if let Some(cur) = self.selected {
            self.back.push(cur);
        }
        self.selected = Some(row);
        self.scroll_to = Some(row);
    }
}

impl App {
    fn new(located: Result<PathBuf, String>, project: Option<PathBuf>, stored: Stored) -> Self {
        let project = tidy(&project.or_else(|| stored.project.as_ref().map(PathBuf::from)).unwrap_or_else(Project::default_root));
        let mut app = App {
            layout: stored.layout.clone().sane(),
            panel_salt: stored.panel_salt,
            tabs: Vec::new(),
            active: 0,
            split: stored.split,
            shown: [None; 2],
            map_beside: stored.map_beside,
            beside_for: None,
            models: crate::models_view::ModelsState::new(),
            scene: Default::default(),
            root_input: String::new(),
            files: Vec::new(),
            project_input: project.display().to_string(),
            project: Project::new(project),
            entries: Vec::new(),
            content: stored.content,
            content_filter: String::new(),
            new_name: None,
            label_filter: String::new(),
            show_text_labels: true,
            log: Vec::new(),
            show_port_log: true,
            message: None,
            started: Instant::now(),
            play: None,
            play_stem: None,
            port_end: None,
            port_fatal: None,
            trace: None,
            trace_read: None,
            port_log: 0,
            port_log_read: Instant::now(),
            closing: None,
            restoring: None,
            quitting: false,
            may_quit: false,
            folders_window: false,
            help_window: false,
            scene_status: None,
            monaco: None,
            monaco_off: None,
            monaco_slot: None,
            monaco_demo: false,
        };
        match located {
            Ok(dir) => app.set_root(dir),
            Err(e) => app.fail(e),
        }
        app.report(Level::Info, format!("project: {}", app.project.root.display()));
        // the documents open when the editor last closed
        for d in &stored.documents {
            match d {
                StoredDoc::Script { stem, lua } => app.open_script(stem, *lua, true),
                StoredDoc::Scene { stem } => app.show_scene(stem, None),
                StoredDoc::Models { file } => app.open_model(file),
            }
        }
        app.active = stored.active.min(app.tabs.len().saturating_sub(1));
        app
    }

    fn stored(&self) -> Stored {
        let documents = self
            .tabs
            .iter()
            .filter_map(|t| match &t.doc {
                Document::Script(d) => Some(StoredDoc::Script { stem: d.stem.clone(), lua: d.view == View::Lua }),
                Document::Scene => self.scene.scene.clone().map(|stem| StoredDoc::Scene { stem }),
                Document::Models => {
                    (!self.models.file_name().is_empty()).then(|| StoredDoc::Models { file: self.models.file_name().to_string() })
                }
            })
            .collect();
        Stored {
            layout: self.layout.clone(),
            project: Some(self.project.root.display().to_string()),
            documents,
            active: self.active,
            content: self.content,
            panel_salt: self.panel_salt,
            split: self.split,
            map_beside: self.map_beside,
        }
    }

    fn report(&mut self, level: Level, text: impl Into<String>) {
        let text = text.into();
        if level != Level::Port {
            self.message = Some((level, text.clone()));
        }
        self.log.push(LogLine { at: self.started.elapsed().as_secs_f32(), level, text });
        if self.log.len() > 20_000 {
            self.log.drain(..5_000);
        }
    }

    fn fail(&mut self, e: impl Into<String>) {
        self.report(Level::Error, e);
    }

    fn set_root(&mut self, dir: PathBuf) {
        let dir = tidy(&dir);
        self.root_input = dir.display().to_string();
        crate::script_help::load_game(&dir);
        self.models.set_root(&dir);
        self.scene.set_root(&dir);
        self.files = paths::scripts(&dir);
        if self.files.is_empty() {
            self.fail(format!("no .sct files in {}", dir.join("field").display()));
        } else {
            self.report(Level::Info, format!("disc: {} ({} scripts, {} model files)", dir.display(), self.files.len(), self.models.files().len()));
        }
        self.refresh();
    }

    fn refresh(&mut self) {
        self.entries = self.project.library(&self.files);
    }

    fn entry(&self, stem: &str) -> Option<Entry> {
        self.entries.iter().find(|e| e.stem.eq_ignore_ascii_case(stem)).cloned()
    }

    /// The disc's files folder (the parent of `field/`).
    fn disc_dir(&self) -> Option<PathBuf> {
        self.files.first().and_then(|p| p.parent()?.parent()).map(Path::to_path_buf)
    }

    // ----- documents

    fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    fn kind(&self) -> Option<Kind> {
        Some(match &self.tab()?.doc {
            Document::Script(d) if d.view == View::Lua && d.editor.is_some() => Kind::Lua,
            Document::Script(_) => Kind::Listing,
            Document::Scene => Kind::Scene,
            Document::Models => Kind::Models,
        })
    }

    fn script(&self) -> Option<&ScriptDoc> {
        match &self.tab()?.doc {
            Document::Script(d) => Some(d),
            _ => None,
        }
    }

    fn script_mut(&mut self) -> Option<&mut ScriptDoc> {
        match &mut self.tabs.get_mut(self.active)?.doc {
            Document::Script(d) => Some(d),
            _ => None,
        }
    }

    fn find_script(&self, stem: &str) -> Option<usize> {
        self.tabs.iter().position(|t| matches!(&t.doc, Document::Script(d) if d.stem.eq_ignore_ascii_case(stem)))
    }

    fn dirty(&self, t: &Tab) -> bool {
        match &t.doc {
            Document::Script(d) => d.dirty(),
            Document::Scene => self.scene.unsaved(),
            Document::Models => false,
        }
    }

    fn title(&self, t: &Tab) -> String {
        let dot = if self.dirty(t) { " ●" } else { "" };
        match &t.doc {
            Document::Script(d) if d.view == View::Lua => format!("📝 {}.lua{dot}", d.stem),
            Document::Script(d) if d.view == View::Texts => format!("💬 {}.texts{dot}", d.stem),
            Document::Script(d) => format!("📄 {}.sct{dot}", d.stem),
            Document::Scene => format!(
                "🗺 {} · {}{dot}",
                self.scene.map_name().unwrap_or_default(),
                self.scene.scene.clone().unwrap_or_default()
            ),
            Document::Models => format!("🧊 {}", self.models.file_name().rsplit('/').next().unwrap_or("Models")),
        }
    }

    /// The scene of the active document, to play or to show the map of.
    fn scene_target(&self) -> Option<String> {
        let stem = match &self.tab()?.doc {
            Document::Script(d) => d.stem.clone(),
            Document::Scene => self.scene.scene.clone()?,
            Document::Models => return None,
        };
        crate::project::scene_of(&stem).map(|_| stem)
    }

    fn load_listing(&self, stem: &str) -> Result<ListingDoc, String> {
        let entry = self.entry(stem).ok_or_else(|| format!("no script {stem}"))?;
        let built = self.project.sct_path(&entry.stem);
        let sct = if entry.origin != Origin::Disc && built.is_file() { Some(built) } else { entry.disc.clone() };
        let path = sct.ok_or("not compiled yet: there is no .sct to list")?;
        let script = paths::load(&path).and_then(|d| sct::parse(&d))?;
        let an = sct::walk(&script);
        let listing = view::build(&script, &an);
        Ok(ListingDoc { name: format!("{}.sct", entry.stem), script, an, listing })
    }

    fn load_editor(&self, stem: &str) -> Result<LuaEditor, String> {
        let entry = self.entry(stem).ok_or_else(|| format!("no script {stem}"))?;
        let (text, texts) = self.project.source_and_texts(&entry)?;
        let mut ed = LuaEditor::new(entry.stem.clone(), entry.origin, text).with_texts(texts);
        if entry.origin == Origin::New && crate::project::scene_of(&entry.stem).is_some() {
            ed.scene_map = Some(self.project.scene_map(&entry.stem).ok_or_else(|| {
                format!("no map: the game loads field/a{}.mld; give it a scene in scenes.txt", &entry.stem[2..])
            }));
        }
        if entry.stale {
            ed.check(self.project.sct_path(&entry.stem).is_file());
        }
        Ok(ed)
    }

    /// Read a script's listing again (after it was compiled).
    fn reload_listing(&mut self, stem: &str) {
        let Some(i) = self.find_script(stem) else { return };
        let listing = self.load_listing(stem);
        if let Document::Script(d) = &mut self.tabs[i].doc {
            match listing {
                Ok(l) => {
                    d.listing = Some(l);
                    d.note = None;
                }
                Err(e) => d.note = Some(e),
            }
            d.selected = None;
            d.back.clear();
        }
    }

    /// Open a script, or show it if it is open: with `lua` in its Lua view. Without `pin` it opens in the
    /// preview tab (a click in Content), which the next click reuses.
    fn open_script(&mut self, stem: &str, lua: bool, pin: bool) {
        let Some(entry) = self.entry(stem) else {
            self.fail(format!("no script {stem}"));
            return;
        };
        let i = match self.find_script(&entry.stem) {
            Some(i) => i,
            None => {
                let mut d = ScriptDoc::new(entry.stem.clone());
                match self.load_listing(&entry.stem) {
                    Ok(l) => {
                        d.scroll_to = Some(0);
                        d.listing = Some(l);
                    }
                    Err(e) => {
                        d.note = Some(e);
                        if !lua {
                            // nothing to list: show its source instead
                            return self.open_script(stem, true, pin);
                        }
                    }
                }
                let tab = Tab { doc: Document::Script(Box::new(d)), preview: !pin };
                let preview = self.tabs.iter().position(|t| t.preview && !self.dirty(t));
                match preview {
                    Some(p) if !pin => {
                        self.tabs[p] = tab;
                        p
                    }
                    _ => {
                        self.tabs.push(tab);
                        self.tabs.len() - 1
                    }
                }
            }
        };
        if pin {
            self.tabs[i].preview = false;
        }
        self.active = i;
        if lua {
            let need = matches!(&self.tabs[i].doc, Document::Script(d) if d.editor.is_none());
            let editor = if need { Some(self.load_editor(&entry.stem)) } else { None };
            match editor {
                Some(Err(e)) => self.fail(e),
                Some(Ok(ed)) => {
                    if let Some((false, msg)) = &ed.status {
                        self.report(Level::Warn, format!("{}: {msg}", ed.stem));
                    }
                    if let Document::Script(d) = &mut self.tabs[i].doc {
                        d.editor = Some(ed);
                        d.view = View::Lua;
                    }
                }
                None => {
                    if let Document::Script(d) = &mut self.tabs[i].doc {
                        d.view = View::Lua;
                    }
                }
            }
        }
    }

    /// `--open`: a script (listing, or Lua with `edit`, at word `goto`) or a model file.
    fn open_named(&mut self, name: &str, edit: bool, goto: Option<usize>) {
        if name.to_ascii_lowercase().ends_with(".mld") {
            self.open_model(name);
            return;
        }
        let file = Path::new(name).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let stem = file.rsplit_once('.').map_or(file.as_str(), |p| p.0).to_string();
        self.open_script(&stem, edit, true);
        if let Some(d) = self.script_mut()
            && let Some(row) = goto.and_then(|w| d.listing.as_ref()?.listing.row_of.get(&w).copied())
        {
            d.go(row);
        }
    }

    fn open_model(&mut self, name: &str) {
        let Ok(root) = paths::locate(Some(Path::new(self.root_input.trim()))) else { return };
        self.models.open_named(&root, name);
        self.show_models();
    }

    fn show_models(&mut self) {
        self.active = match self.tabs.iter().position(|t| matches!(t.doc, Document::Models)) {
            Some(i) => i,
            None => {
                self.tabs.push(Tab { doc: Document::Models, preview: false });
                self.tabs.len() - 1
            }
        };
    }

    /// Close a document; one with unsaved changes asks first unless `force`.
    fn close_tab(&mut self, i: usize, force: bool) {
        if i >= self.tabs.len() {
            return;
        }
        if !force && self.dirty(&self.tabs[i]) {
            self.closing = Some(i);
            return;
        }
        let tab = self.tabs.remove(i);
        if matches!(tab.doc, Document::Scene) && self.scene.unsaved() {
            // its changes were discarded: forget them
            self.scene.clear();
        }
        if self.active > i || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        for s in &mut self.shown {
            *s = match *s {
                Some(j) if j == i => None,
                Some(j) if j > i => Some(j - 1),
                other => other,
            };
        }
    }

    // ----- saving, building, playing

    /// Save the Lua of document `i` and compile it. Returns false when it could not be saved.
    fn save_script(&mut self, i: usize) -> bool {
        let Some(Tab { doc: Document::Script(d), .. }) = self.tabs.get_mut(i) else { return false };
        let Some(ed) = &mut d.editor else { return true };
        let stem = ed.stem.clone();
        match self.project.save(&stem, &ed.text, &ed.texts) {
            Ok(saved) => {
                let on_disc = self
                    .files
                    .iter()
                    .any(|p| p.file_stem().is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(&stem)));
                ed.saved_as(if on_disc { Origin::Modified } else { Origin::New }, match saved {
                    Saved::Compiled(n) => Ok(n),
                    Saved::NotCompiled(e) => Err(e),
                });
                let (ok, msg) = ed.status.clone().unwrap_or((true, String::new()));
                self.tabs[i].preview = false;
                self.report(if ok { Level::Done } else { Level::Error }, format!("{stem}: {msg}"));
                self.refresh();
                self.reload_listing(&stem);
                true
            }
            Err(e) => {
                self.fail(format!("{stem}: {e}"));
                false
            }
        }
    }

    fn save_scene(&mut self) {
        let Some(map) = self.scene.map_name() else { return };
        let edits = self.scene.edits();
        let result = self.save_map(&map, &edits);
        self.scene.saved(edits, result);
    }

    fn save_active(&mut self) {
        match self.tab().map(|t| &t.doc) {
            Some(Document::Script(_)) => {
                self.save_script(self.active);
            }
            Some(Document::Scene) => self.save_scene(),
            _ => {}
        }
    }

    fn save_all(&mut self) {
        for i in 0..self.tabs.len() {
            if matches!(&self.tabs[i].doc, Document::Script(d) if d.dirty()) {
                self.save_script(i);
            }
        }
        if self.scene.unsaved() {
            self.save_scene();
        }
    }

    fn any_dirty(&self) -> bool {
        self.tabs.iter().any(|t| self.dirty(t))
    }

    /// Compile the project's scripts and write its changed maps. Returns false on the first failure.
    fn compile(&mut self) -> bool {
        let Some(disc) = self.disc_dir() else {
            self.fail("no disc loaded");
            return false;
        };
        let results: Vec<_> = self.project.build().into_iter().chain(self.project.build_maps(&disc)).collect();
        let n = results.len();
        for (name, r) in results {
            if let Err(e) | Ok(Saved::NotCompiled(e)) = r {
                self.fail(format!("{name}: {e}"));
                return false;
            }
        }
        self.refresh();
        self.report(Level::Done, format!("compiled: {n} files of the project are up to date"));
        true
    }

    /// Can a scene be run in the port, and why not.
    fn play_ready(&self, stem: &str) -> Result<(), String> {
        crate::play::ready(stem)?;
        if self.files.is_empty() {
            return Err("no disc loaded".into());
        }
        Ok(())
    }

    /// Start the port in the scene of the active document (`play.rs`): unsaved scripts and the map are
    /// saved first and the project compiled; a script of the disc that was not changed runs as the disc has it.
    fn play(&mut self) {
        let Some(stem) = self.scene_target() else {
            self.fail("open a scene's script (meNNNx) or its map to play it");
            return;
        };
        if let Err(e) = self.play_ready(&stem) {
            self.fail(e);
            return;
        }
        self.stop_play();
        self.save_all();
        if !self.compile() {
            return;
        }
        let Some(disc) = self.disc_dir() else { return };
        self.trace = None;
        self.trace_read = None;
        match crate::play::launch(&stem, &self.project, &disc) {
            Ok(child) => {
                self.play = Some(child);
                self.play_stem = Some(stem.clone());
                self.port_end = None;
                self.port_fatal = None;
                self.port_log = 0;
                self.report(Level::Info, format!("▶ {stem} started in the PC port"));
            }
            Err(e) => self.fail(e),
        }
    }

    fn stop_play(&mut self) {
        if let Some(mut child) = self.play.take() {
            let _ = child.kill();
            let _ = child.wait();
            self.report(Level::Info, "■ the port was stopped");
        }
    }

    /// The map file of a scene's script: its own (`me101b` → `field/a101b.mld`), or for a new scene the map
    /// of the scene it names in scenes.txt.
    fn map_of_script(&self, stem: &str) -> Option<String> {
        let source = self.project.scene_map(stem).unwrap_or_else(|| stem.to_string());
        crate::project::map_of(&source)
    }

    /// Open the map of scene `stem` with `object` selected.
    fn show_scene(&mut self, stem: &str, object: Option<u32>) {
        if let Some(i) = self.load_scene(stem, object) {
            self.active = i;
        }
    }

    /// Load the map of scene `stem` into the scene document (made if there is none), `object` selected;
    /// the document's index, None when it could not.
    fn load_scene(&mut self, stem: &str, object: Option<u32>) -> Option<usize> {
        let Some(map) = self.map_of_script(stem) else {
            self.fail(format!("{stem} is not a scene"));
            return None;
        };
        if self.scene.unsaved() && !self.scene.scene.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(stem)) {
            self.fail(format!(
                "the map of {} has unsaved changes: save them (Ctrl+S in its document) or close it first",
                self.scene.scene.clone().unwrap_or_default()
            ));
            return None;
        }
        // the script's object blocks: the open text, else the project's or the disc's script
        let open = self.find_script(stem).and_then(|i| match &self.tabs[i].doc {
            Document::Script(d) => d.editor.as_ref().map(|e| e.text.clone()),
            _ => None,
        });
        let text = open.or_else(|| self.entry(stem).and_then(|e| self.project.source(&e).ok())).unwrap_or_default();
        let blocks = crate::script_help::object_blocks(&text);
        let edits = self.project.map_edits(&map).unwrap_or_default();
        self.scene.open(stem, &map, blocks, edits);
        if let Some(id) = object {
            self.scene.select_id(id);
        }
        Some(match self.tabs.iter().position(|t| matches!(t.doc, Document::Scene)) {
            Some(i) => i,
            None => {
                self.tabs.push(Tab { doc: Document::Scene, preview: false });
                self.tabs.len() - 1
            }
        })
    }

    /// The pane a document goes to when the area is split: scripts in the first, pictures in the second.
    fn pane_of(&self, i: usize) -> usize {
        match self.tabs.get(i).map(|t| &t.doc) {
            Some(Document::Script(_)) | None => 0,
            Some(_) if self.split == Split::None => 0,
            Some(_) => 1,
        }
    }

    /// With the area split, load the map of the script shown into the second pane.
    fn follow_script(&mut self) {
        if self.split == Split::None || !self.map_beside {
            return;
        }
        let Some(stem) = self.script().map(|d| d.stem.clone()) else { return };
        if self.beside_for.as_deref() == Some(stem.as_str()) {
            return;
        }
        self.beside_for = Some(stem.clone());
        if self.map_of_script(&stem).is_none() || self.scene.scene.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(&stem)) {
            return;
        }
        if self.scene.unsaved() {
            self.report(Level::Warn, format!("the map of {stem} is not shown: the map open has unsaved changes"));
            return;
        }
        if let Some(i) = self.load_scene(&stem, None) {
            self.shown[1] = Some(i);
        }
    }

    /// Add to the scene's script an event block for a new object, a copy of another's, and save it.
    fn add_object_block(&mut self, id: u32, from: u32, flag: Option<(usize, usize)>) -> Result<String, String> {
        let stem = self.scene.scene.clone().ok_or("no scene open")?;
        let entry = self.entry(&stem).ok_or_else(|| format!("no script {stem}"))?;
        let open = self.find_script(&stem);
        let (text, texts) = match open.map(|i| &self.tabs[i].doc) {
            Some(Document::Script(d)) if d.editor.is_some() => {
                let ed = d.editor.as_ref().unwrap();
                (ed.text.clone(), ed.texts.clone())
            }
            _ => self.project.source_and_texts(&entry)?,
        };
        let text = crate::script_help::copy_object_block(&text, from, id, flag)?;
        let saved = self.project.save(&entry.stem, &text, &texts)?;
        self.refresh();
        self.scene.blocks = crate::script_help::object_blocks(&text);
        if let Some(i) = open {
            let ed = self.load_editor(&stem);
            if let (Document::Script(d), Ok(ed)) = (&mut self.tabs[i].doc, ed) {
                d.editor = Some(ed);
            }
            self.reload_listing(&stem);
        }
        match saved {
            Saved::Compiled(_) => Ok(format!("added ::M{id:05}:: to {stem} in the project, compiled")),
            Saved::NotCompiled(e) => Err(format!("added ::M{id:05}:: to {stem}, but it does not compile: {e}")),
        }
    }

    /// Keep a map's changes in the project and write the changed map for the PC port.
    fn save_map(&mut self, map: &str, edits: &crate::project::MapChanges) -> Result<String, String> {
        self.project.set_map_edits(map, edits)?;
        let disc = self.disc_dir().ok_or("no disc loaded")?;
        for (name, r) in self.project.build_maps(&disc) {
            if let Err(e) | Ok(Saved::NotCompiled(e)) = r {
                return Err(format!("{name}: {e}"));
            }
        }
        Ok(if edits.is_empty() {
            format!("{map} is as on the disc again; the project no longer changes it")
        } else {
            format!("saved in {}; the PC port reads the changed map (Play)", self.project.root.join("maps").display())
        })
    }

    /// Put script `stem` back as the disc has it: the project's copy removed (a new script deleted), and the
    /// unsaved text of its document dropped.
    fn restore(&mut self, stem: &str) {
        let open = self.find_script(stem);
        match (self.entry(stem).map(|e| e.origin), open) {
            (Some(Origin::Disc), Some(i)) => {
                if let Document::Script(d) = &mut self.tabs[i].doc
                    && let Some(ed) = &mut d.editor
                {
                    ed.text = ed.saved.clone();
                    ed.status = None;
                }
                self.report(Level::Info, format!("{stem}: the unsaved changes were discarded"));
            }
            (Some(_), Some(i)) => self.remove(i),
            (Some(Origin::Disc), None) | (None, _) => {}
            (Some(origin), None) => {
                if let Err(e) = self.project.remove(stem) {
                    self.fail(e);
                }
                self.refresh();
                let what = if origin == Origin::New { "deleted from the project" } else { "restored to the disc's script" };
                self.report(Level::Info, format!("{stem}: {what}"));
            }
        }
    }

    /// The editor's Delete/Revert of a project script.
    fn remove(&mut self, i: usize) {
        let stem = match &self.tabs[i].doc {
            Document::Script(d) => d.stem.clone(),
            _ => return,
        };
        if let Err(e) = self.project.remove(&stem) {
            self.fail(e);
        }
        self.refresh();
        if self.entry(&stem).is_some() {
            self.report(Level::Info, format!("{stem}: reverted to the disc's script"));
            let ed = self.load_editor(&stem);
            if let Document::Script(d) = &mut self.tabs[i].doc {
                d.editor = ed.ok();
            }
            self.reload_listing(&stem);
        } else {
            self.report(Level::Info, format!("{stem}: deleted from the project"));
            self.close_tab(i, true);
        }
    }

    fn create(&mut self, stem: &str, map: &str) {
        if let Err(e) = crate::project::check_name(stem) {
            self.fail(e);
            return;
        }
        if self.entry(stem).is_some() {
            self.fail(format!("a script {stem} exists already"));
            return;
        }
        if crate::project::scene_of(stem).is_some() {
            // a scene needs a map: the game loads field/aNNNx.mld with field/meNNNx.sct
            let known = self.entry(map).is_some_and(|e| e.origin != Origin::New);
            if crate::project::scene_of(map).is_none() || !known {
                self.fail(format!("{stem} is a scene: give the disc's scene whose map it uses, e.g. me201a"));
                return;
            }
            if let Err(e) = self.project.set_scene_map(stem, map) {
                self.fail(e);
                return;
            }
        }
        match self.project.save(stem, &crate::project::template(stem), &Default::default()) {
            Ok(_) => {
                self.new_name = None;
                self.refresh();
                self.report(Level::Done, format!("{stem}: created in the project"));
                self.open_script(stem, true, true);
            }
            Err(e) => self.fail(e),
        }
    }

    fn set_project(&mut self) {
        let dirty = self.tabs.iter().any(|t| matches!(&t.doc, Document::Script(d) if d.dirty()));
        if dirty {
            self.fail("save or close the scripts with unsaved changes before changing the project");
            return;
        }
        self.project = Project::new(tidy(Path::new(self.project_input.trim())));
        self.project_input = self.project.root.display().to_string();
        self.tabs.retain(|t| !matches!(t.doc, Document::Script(_)));
        self.active = 0;
        self.refresh();
        self.report(Level::Info, format!("project: {}", self.project.root.display()));
    }

    // ----- what the port tells

    /// Follow the port: its end, its trace, its log.
    fn watch_port(&mut self, ctx: &egui::Context) {
        if let Some(child) = &mut self.play
            && let Ok(Some(status)) = child.try_wait()
        {
            self.play = None;
            self.tail_port_log();
            match self.port_fatal.clone() {
                Some(fatal) => {
                    let frame = fatal.rsplit_once("frame ").map(|(_, f)| format!(" at retrace {f}")).unwrap_or_default();
                    self.port_end = Some(format!("the port crashed{frame} (Output has its log)"));
                    self.report(Level::Error, format!("■ the port crashed: {fatal}; its call stack is in build/editor-play/run.log (python tools/port/callers.py names it)"));
                }
                None => {
                    self.port_end = Some("the port closed".into());
                    self.report(Level::Info, format!("■ the port closed ({status})"));
                }
            }
        }
        if self.play.is_none() {
            return;
        }
        // the trace file, read when it changed, about seven times a second
        let due = self.trace_read.is_none_or(|(at, _)| at.elapsed() >= Duration::from_millis(140));
        if due {
            let path = crate::play::trace_path();
            let stamp = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            if self.trace_read.is_none_or(|(_, s)| s != stamp)
                && let Some(t) = crate::play::read_trace(&path)
            {
                self.trace = Some(t);
            }
            self.trace_read = Some((Instant::now(), stamp));
        }
        if self.port_log_read.elapsed() >= Duration::from_millis(300) {
            self.tail_port_log();
        }
        ctx.request_repaint_after(Duration::from_millis(150));
    }

    /// Read what the port printed since the last look into Output.
    fn tail_port_log(&mut self) {
        use std::io::{Read, Seek, SeekFrom};
        self.port_log_read = Instant::now();
        let Ok(mut f) = std::fs::File::open(crate::play::log_path()) else { return };
        let len = f.metadata().map_or(0, |m| m.len());
        if len < self.port_log {
            self.port_log = 0;
        }
        if len == self.port_log || f.seek(SeekFrom::Start(self.port_log)).is_err() {
            return;
        }
        let mut buf = Vec::new();
        let _ = f.take((len - self.port_log).min(1 << 18)).read_to_end(&mut buf);
        let Some(end) = buf.iter().rposition(|&b| b == b'\n') else { return };
        self.port_log += end as u64 + 1;
        for line in String::from_utf8_lossy(&buf[..end]).lines() {
            let line = line.trim_end();
            if !line.is_empty() {
                if let Some(at) = line.find("FATAL: ") {
                    self.port_fatal = Some(line[at + 7..].to_string());
                }
                self.report(Level::Port, line.to_string());
            }
        }
    }

    fn problems(&self) -> Vec<Problem> {
        let mut out = Vec::new();
        for e in self.entries.iter().filter(|e| e.stale) {
            let open = self.find_script(&e.stem).and_then(|i| match &self.tabs[i].doc {
                Document::Script(d) => d.editor.as_ref().and_then(|ed| ed.status.clone()),
                _ => None,
            });
            let text = match open {
                Some((false, msg)) => format!("{}: {msg}", e.stem),
                _ => format!("{}.lua does not compile; the .sct, if any, is the last version that compiled", e.stem),
            };
            out.push(Problem { level: Level::Error, text, lua: Some((e.stem.clone(), None)), row: None });
        }
        for t in &self.tabs {
            if let Document::Script(d) = &t.doc
                && let Some(ed) = &d.editor
                && let Some((false, msg)) = &ed.status
                && !self.entries.iter().any(|e| e.stale && e.stem.eq_ignore_ascii_case(&d.stem))
            {
                out.push(Problem { level: Level::Error, text: format!("{}: {msg}", d.stem), lua: Some((d.stem.clone(), ed.goto_line)), row: None });
            }
        }
        if let Some(d) = self.script()
            && let Some(l) = &d.listing
        {
            for (k, msg) in &l.an.problems {
                out.push(Problem {
                    level: Level::Warn,
                    text: format!("{} word {k}: {msg}", l.name),
                    lua: None,
                    row: l.listing.row_of.get(k).copied(),
                });
            }
        }
        out
    }

    // ----- the frame

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let kind = self.kind();
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("➕ New script…").clicked() {
                    self.new_script();
                    ui.close();
                }
                ui.separator();
                let dirty = self.tab().is_some_and(|t| self.dirty(t));
                if ui.add_enabled(dirty, egui::Button::new("💾 Save").shortcut_text("Ctrl+S")).clicked() {
                    self.save_active();
                    ui.close();
                }
                if ui.add_enabled(self.any_dirty(), egui::Button::new("💾 Save all").shortcut_text("Ctrl+Shift+S")).clicked() {
                    self.save_all();
                    ui.close();
                }
                if ui.add_enabled(!self.tabs.is_empty(), egui::Button::new("Close document").shortcut_text("Ctrl+W")).clicked() {
                    self.close_tab(self.active, false);
                    ui.close();
                }
                ui.separator();
                if ui.button("📁 Disc and project folders…").clicked() {
                    self.folders_window = true;
                    ui.close();
                }
                if ui.button("Show the project folder").clicked() {
                    let _ = std::fs::create_dir_all(&self.project.root);
                    let _ = std::process::Command::new(if cfg!(windows) { "explorer" } else { "xdg-open" }).arg(&self.project.root).spawn();
                    ui.close();
                }
                ui.separator();
                if ui.button("Quit").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    ui.close();
                }
            });
            ui.menu_button("Edit", |ui| {
                if ui.add_enabled(kind == Some(Kind::Lua), egui::Button::new("🔍 Find…").shortcut_text("Ctrl+F")).clicked() {
                    if self.monaco_slot.is_some()
                        && let Some(m) = &mut self.monaco
                    {
                        m.send(&serde_json::json!({ "t": "action", "id": "actions.find" }));
                    } else if let Some(ed) = self.script_mut().and_then(|d| d.editor.as_mut()) {
                        ed.open_find();
                    }
                    ui.close();
                }
                let back = kind == Some(Kind::Listing) && self.script().is_some_and(|d| !d.back.is_empty());
                if ui.add_enabled(back, egui::Button::new("◀ Back").shortcut_text("Alt+←")).clicked() {
                    self.listing_back();
                    ui.close();
                }
            });
            ui.menu_button("View", |ui| {
                for p in Panel::ALL {
                    let mut shown = self.layout.where_is(p).is_some();
                    if ui.checkbox(&mut shown, format!("{} {}", p.icon(), p.title())).changed() {
                        self.layout.toggle(p);
                    }
                }
                ui.separator();
                ui.label(RichText::new("Documents").small().color(theme::TEXT_DIM));
                for (split, label) in [(Split::None, "One pane"), (Split::SideBySide, "Two panes, side by side"), (Split::Stacked, "Two panes, one above the other")] {
                    if ui.radio(self.split == split, label).clicked() {
                        self.set_split(split);
                        ui.close();
                    }
                }
                ui.checkbox(&mut self.map_beside, "Show the map of the script shown beside it");
                ui.separator();
                if ui.button("Reset layout").clicked() {
                    self.layout = Layout::default();
                    self.panel_salt += 1;
                    ui.close();
                }
            });
            ui.menu_button("Build", |ui| {
                if ui.button("🔨 Compile the project").clicked() {
                    self.compile();
                    ui.close();
                }
                let target = self.scene_target();
                if ui.add_enabled(target.is_some(), egui::Button::new("▶ Play").shortcut_text("F5")).clicked() {
                    self.play();
                    ui.close();
                }
                if ui.add_enabled(self.play.is_some(), egui::Button::new("■ Stop").shortcut_text("Shift+F5")).clicked() {
                    self.stop_play();
                    ui.close();
                }
            });
            ui.menu_button("Help", |ui| {
                if ui.button("Keys and mouse…").clicked() {
                    self.help_window = true;
                    ui.close();
                }
            });
        });
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let tool = |ui: &mut egui::Ui, enabled: bool, text: &str, tip: &str| -> bool {
            ui.add_enabled(enabled, egui::Button::new(text).min_size(egui::vec2(0.0, 26.0)))
                .on_hover_text(tip)
                .on_disabled_hover_text(tip)
                .clicked()
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let dirty = self.tab().is_some_and(|t| self.dirty(t));
            if tool(ui, dirty, "💾 Save", "save the document (Ctrl+S); a script is compiled too") {
                self.save_active();
            }
            if tool(ui, self.any_dirty(), "💾 Save all", "save every document with changes (Ctrl+Shift+S)") {
                self.save_all();
            }
            ui.separator();
            if tool(ui, !self.files.is_empty(), "🔨 Compile", "compile the project's scripts and write its changed maps") {
                self.compile();
            }
            let target = self.scene_target();
            let map = target.as_deref().and_then(|s| self.map_of_script(s));
            let on_map = matches!(self.tab().map(|t| &t.doc), Some(Document::Scene));
            let label = match &map {
                Some(m) => format!("🗺 Map {}", m.rsplit('/').next().unwrap_or(m).trim_end_matches(".mld")),
                None => "🗺 Map".to_string(),
            };
            if tool(ui, map.is_some() && !on_map, &label, "open this scene's map: every object where the game places it")
                && let Some(stem) = target.clone()
            {
                self.show_scene(&stem, None);
            }
            ui.separator();
            for (split, tip) in [
                (Split::SideBySide, "two panes side by side: scripts on the left, the map of the script shown on the right (again: one pane)"),
                (Split::Stacked, "two panes one above the other: scripts above, the map of the script shown below (again: one pane)"),
            ] {
                if split_button(ui, self.split == split, split == Split::SideBySide, tip) {
                    self.set_split(if self.split == split { Split::None } else { split });
                }
            }
            ui.separator();
            let ready = match &target {
                Some(s) => self.play_ready(s),
                None => Err("open a scene's script (meNNNx) or its map to play it".to_string()),
            };
            let tip = match &ready {
                Ok(()) => format!(
                    "start the PC port straight in {} (F5); unsaved documents are saved and the project compiled first",
                    target.clone().unwrap_or_default()
                ),
                Err(e) => e.clone(),
            };
            let play = egui::Button::new(RichText::new("▶  Play").strong().color(Color32::WHITE))
                .fill(theme::GREEN)
                .min_size(egui::vec2(84.0, 26.0));
            if ui.add_enabled(ready.is_ok(), play).on_hover_text(&tip).on_disabled_hover_text(&tip).clicked() {
                self.play();
            }
            let stop = egui::Button::new(RichText::new("■  Stop").color(if self.play.is_some() { Color32::WHITE } else { theme::TEXT_DIM }))
                .fill(if self.play.is_some() { Color32::from_rgb(150, 50, 50) } else { theme::WIDGET })
                .min_size(egui::vec2(70.0, 26.0));
            if ui.add_enabled(self.play.is_some(), stop).on_hover_text("close the port's window (Shift+F5)").clicked() {
                self.stop_play();
            }
            if let Some(stem) = self.play.as_ref().and(self.play_stem.as_ref()) {
                ui.label(RichText::new(format!("{stem} is running in the PC port")).color(theme::GREEN));
            }
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            let project = self.project.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let changed = self.entries.iter().filter(|e| e.origin != Origin::Disc).count();
            if ui
                .add(egui::Label::new(RichText::new(format!("📁 project {project} · {changed} changed scripts")).small()).sense(egui::Sense::click()))
                .on_hover_text(format!("{}\nclick: the disc and project folders", self.project.root.display()))
                .clicked()
            {
                self.folders_window = true;
            }
            let disc = if self.files.is_empty() { "no disc".to_string() } else { format!("💿 disc · {} scripts", self.files.len()) };
            if ui.add(egui::Label::new(RichText::new(disc).small()).sense(egui::Sense::click())).on_hover_text(&self.root_input).clicked() {
                self.folders_window = true;
            }
            if let Some(d) = self.script()
                && let Some(l) = &d.listing
            {
                let s = |k: &str| l.an.stats.get(k).copied().unwrap_or(0);
                ui.label(
                    RichText::new(format!(
                        "{} · {} words · {} labels · {} instructions · {} text blocks",
                        l.name,
                        l.script.words.len(),
                        l.script.labels.len(),
                        s("instructions"),
                        s("text blocks")
                    ))
                    .small()
                    .color(theme::TEXT_DIM),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (text, c) = match (&self.play, &self.play_stem) {
                    (Some(_), Some(s)) => (format!("▶ {s} in the PC port"), theme::GREEN),
                    _ => ("port idle".to_string(), theme::TEXT_DIM),
                };
                ui.label(RichText::new(text).small().color(c));
                if let Some((level, msg)) = &self.message {
                    let r = ui.add(egui::Label::new(RichText::new(msg).small().color(level.color())).truncate().sense(egui::Sense::click()));
                    if r.on_hover_text("click: Output").clicked() {
                        self.layout.open(Panel::Output);
                    }
                }
            });
        });
    }

    fn new_script(&mut self) {
        self.layout.open(Panel::Content);
        self.content = ContentKind::Scripts;
        self.new_name = Some((String::new(), String::new()));
    }

    fn new_script_form(&mut self, ui: &mut egui::Ui) {
        let Some((name, map)) = &mut self.new_name else { return };
        let mut create = false;
        let mut cancel = false;
        egui::Frame::group(ui.style()).fill(theme::BASE).show(ui, |ui| {
            ui.label(RichText::new("New script").strong());
            let edit = ui.add(egui::TextEdit::singleline(name).hint_text("name, e.g. me201z").desired_width(f32::INFINITY));
            create |= edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if crate::project::scene_of(name.trim()).is_some() {
                ui.label(RichText::new("a scene: on the map of").small());
                let edit = ui.add(egui::TextEdit::singleline(map).hint_text("a disc scene, e.g. me201a").desired_width(f32::INFINITY));
                create |= edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            } else if !name.trim().is_empty() {
                ui.label(RichText::new("not a scene name (me, three digits, a letter)").color(theme::TEXT_DIM).small());
            }
            ui.horizontal(|ui| {
                create |= ui.button("Create").clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        if cancel {
            self.new_name = None;
        } else if create && let Some((n, m)) = self.new_name.clone() {
            self.create(n.trim(), m.trim());
        }
    }

    /// The Content panel: the disc's and the project's scripts, or the disc's model files.
    fn content_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let add = egui::Button::new(RichText::new("➕ Add").color(Color32::WHITE)).fill(theme::GREEN);
            if ui.add(add).on_hover_text("a new script in the project").clicked() {
                self.new_script();
            }
            ui.selectable_value(&mut self.content, ContentKind::Scripts, "📄 Scripts");
            ui.selectable_value(&mut self.content, ContentKind::Models, "🧊 Models");
        });
        ui.add(egui::TextEdit::singleline(&mut self.content_filter).hint_text("🔍 search").desired_width(f32::INFINITY));
        if self.new_name.is_some() {
            self.new_script_form(ui);
        }
        match self.content {
            ContentKind::Scripts => self.content_scripts(ui),
            ContentKind::Models => self.content_models(ui),
        }
    }

    fn content_scripts(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("● changed   + new   ⚠ does not compile   double-click: Lua").color(theme::TEXT_DIM).small());
        let filter = self.content_filter.to_ascii_lowercase();
        let shown: Vec<&Entry> =
            self.entries.iter().filter(|e| filter.is_empty() || e.stem.to_ascii_lowercase().contains(&filter)).collect();
        let current = self.script().map(|d| d.stem.clone());
        let mut chosen: Option<(String, ContentAction)> = None;
        let row_h = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical().id_salt("content-scripts").auto_shrink(false).show_rows(ui, row_h, shown.len(), |ui, range| {
            for e in &shown[range] {
                let mark = match e.origin {
                    Origin::Disc => "   ",
                    Origin::Modified => "● ",
                    Origin::New => "+ ",
                };
                let mut text = RichText::new(format!("{mark}{}{}", e.stem, if e.stale { "  ⚠" } else { "" }));
                text = match e.origin {
                    Origin::Disc => text,
                    Origin::Modified => text.color(theme::ORANGE),
                    Origin::New => text.color(color(Style::Str)),
                };
                let is_current = current.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(&e.stem));
                let resp = row(ui, row_h, is_current, text);
                if resp.double_clicked() {
                    chosen = Some((e.stem.clone(), ContentAction::Lua));
                } else if resp.clicked() {
                    chosen = Some((e.stem.clone(), ContentAction::Preview));
                }
                let scene = crate::project::scene_of(&e.stem).is_some();
                let restorable = e.origin != Origin::Disc;
                resp.context_menu(|ui| {
                    if ui.button("📝 Open the Lua").clicked() {
                        chosen = Some((e.stem.clone(), ContentAction::Lua));
                    }
                    if ui.button("📄 Open the listing").clicked() {
                        chosen = Some((e.stem.clone(), ContentAction::Listing));
                    }
                    if scene {
                        if ui.button("🗺 Open its map").clicked() {
                            chosen = Some((e.stem.clone(), ContentAction::Map));
                        }
                        if ui.button("▶ Play").clicked() {
                            chosen = Some((e.stem.clone(), ContentAction::Play));
                        }
                    }
                    if restorable {
                        ui.separator();
                        let label = if e.origin == Origin::New { "🗑 Delete from the project…" } else { "↺ Restore from the disc…" };
                        if ui.button(label).clicked() {
                            chosen = Some((e.stem.clone(), ContentAction::Restore));
                        }
                    }
                });
            }
        });
        if let Some((stem, what)) = chosen {
            match what {
                ContentAction::Preview => self.open_script(&stem, false, false),
                ContentAction::Lua => self.open_script(&stem, true, true),
                ContentAction::Listing => {
                    self.open_script(&stem, false, true);
                    if let Some(d) = self.script_mut() {
                        d.view = View::Listing;
                    }
                }
                ContentAction::Map => {
                    self.open_script(&stem, false, false);
                    self.show_scene(&stem, None);
                }
                ContentAction::Play => {
                    self.open_script(&stem, false, false);
                    self.play();
                }
                ContentAction::Restore => self.restoring = Some(stem),
            }
        }
    }

    fn content_models(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("model and map files of the disc").color(theme::TEXT_DIM).small());
        let filter = self.content_filter.to_ascii_lowercase();
        let root = self.models.root().to_path_buf();
        let names: Vec<String> = self
            .models
            .files()
            .iter()
            .map(|p| p.strip_prefix(&root).unwrap_or(p).to_string_lossy().replace('\\', "/"))
            .filter(|n| filter.is_empty() || n.to_ascii_lowercase().contains(&filter))
            .collect();
        let open = self.models.file_name().to_string();
        let mut chosen = None;
        let row_h = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical().id_salt("content-models").auto_shrink(false).show_rows(ui, row_h, names.len(), |ui, range| {
            for name in &names[range] {
                let resp = row(ui, row_h, *name == open, RichText::new(name.as_str()));
                if resp.clicked() {
                    chosen = Some(name.clone());
                }
            }
        });
        if let Some(name) = chosen {
            self.models.open_path(&root.join(&name));
            self.show_models();
        }
    }

    /// The Outliner: the active document's labels, objects or records.
    fn outliner_ui(&mut self, ui: &mut egui::Ui) {
        match self.kind() {
            None => {
                ui.label(RichText::new("Open a document: its labels, objects or records show here.").color(theme::TEXT_DIM));
            }
            Some(Kind::Scene) => self.scene.outliner_ui(ui),
            Some(Kind::Models) => self.models.outliner_ui(ui),
            Some(Kind::Lua) => self.lua_outline(ui),
            Some(Kind::Listing) => self.listing_outline(ui),
        }
    }

    fn lua_outline(&mut self, ui: &mut egui::Ui) {
        ui.add(egui::TextEdit::singleline(&mut self.label_filter).hint_text("🔍 filter labels").desired_width(f32::INFINITY));
        let filter = self.label_filter.to_ascii_lowercase();
        let Some(ed) = self.script_mut().and_then(|d| d.editor.as_mut()) else { return };
        let labels: Vec<(usize, String)> =
            lua_labels(&ed.text).into_iter().filter(|(_, n)| filter.is_empty() || n.to_ascii_lowercase().contains(&filter)).collect();
        workspace::section(ui, &format!("{} labels", labels.len()));
        let mut go = None;
        let row_h = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical().id_salt("lua-outline").auto_shrink(false).show_rows(ui, row_h, labels.len(), |ui, range| {
            for (line, name) in &labels[range] {
                let object = name.strip_prefix('M').and_then(|n| n.parse::<u32>().ok());
                let text = match object {
                    Some(id) => RichText::new(format!("{name}   object {id}")).color(color(Style::Label)),
                    None => RichText::new(name.as_str()).color(color(Style::Label)),
                };
                if row(ui, row_h, false, text).on_hover_text(format!("line {line}")).clicked() {
                    go = Some(*line);
                }
            }
        });
        if go.is_some() {
            ed.goto_line = go;
        }
    }

    fn listing_outline(&mut self, ui: &mut egui::Ui) {
        ui.add(egui::TextEdit::singleline(&mut self.label_filter).hint_text("🔍 filter labels").desired_width(f32::INFINITY));
        ui.checkbox(&mut self.show_text_labels, "text labels");
        let filter = self.label_filter.to_ascii_lowercase();
        let show_text = self.show_text_labels;
        let Some(d) = self.script_mut() else { return };
        let Some(doc) = &d.listing else {
            ui.label(RichText::new(d.note.clone().unwrap_or_default()).color(theme::TEXT_DIM));
            return;
        };
        let shown: Vec<usize> = doc
            .script
            .labels
            .iter()
            .filter(|l| {
                let is_text = doc.an.instrs.get(&((l.offset / 4) as usize)).is_some_and(|i| i.text.is_some());
                (show_text || !is_text) && (filter.is_empty() || l.name.to_ascii_lowercase().contains(&filter))
            })
            .map(|l| l.index)
            .collect();
        let mut go = None;
        let row_h = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical().id_salt("labels").auto_shrink(false).show_rows(ui, row_h, shown.len(), |ui, range| {
            for &i in &shown[range] {
                let label = &doc.script.labels[i];
                let row = doc.listing.label_rows[i];
                let is_text = doc.an.instrs.get(&((label.offset / 4) as usize)).is_some_and(|x| x.text.is_some());
                let text = RichText::new(format!("#{i}  {}{}", label.name, if is_text { "  (text)" } else { "" }))
                    .color(if is_text { theme::TEXT_DIM } else { color(Style::Label) });
                if self::row(ui, row_h, d.selected == Some(row), text).clicked() {
                    go = Some(row);
                }
            }
        });
        if let Some(r) = go {
            d.go(r);
        }
    }

    /// The Details: what is selected in the active document.
    fn details_ui(&mut self, ui: &mut egui::Ui) {
        match self.kind() {
            None => {
                ui.label(RichText::new("Select something: an instruction, an object, a model's part.").color(theme::TEXT_DIM));
            }
            Some(Kind::Scene) => {
                if let Some(a) = self.scene.details_ui(ui) {
                    self.scene_action(a);
                }
            }
            Some(Kind::Models) => self.models.details_ui(ui),
            Some(Kind::Lua) => self.script_details(ui),
            Some(Kind::Listing) => self.inspector(ui),
        }
    }

    fn scene_action(&mut self, a: SceneAction) {
        match a {
            SceneAction::OpenBlock(id) => {
                if let Some(stem) = self.scene.scene.clone() {
                    self.open_script(&stem, true, true);
                    if let Some(ed) = self.script_mut().and_then(|d| d.editor.as_mut()) {
                        ed.goto_line = crate::script_help::label_line(&ed.text, &format!("M{id:05}"));
                    }
                }
            }
            SceneAction::Save(map, edits) => {
                let result = self.save_map(&map, &edits);
                let ok = result.is_ok();
                self.scene.saved(edits, result);
                if ok && std::mem::take(&mut self.scene.play_after_save) {
                    self.play();
                }
            }
            SceneAction::Play => self.play(),
            SceneAction::AddBlock { id, from, flag } => {
                let result = self.add_object_block(id, from, flag);
                self.scene.status = Some(match result {
                    Ok(m) => (true, m),
                    Err(e) => (false, e),
                });
            }
        }
    }

    /// The Details of a script open as Lua: where it comes from, its files, its scene and map.
    fn script_details(&mut self, ui: &mut egui::Ui) {
        let Some(d) = self.script() else { return };
        let stem = d.stem.clone();
        let entry = self.entry(&stem);
        let map = self.map_of_script(&stem);
        let mut action = None;
        ui.label(RichText::new(format!("{stem}.sct")).heading().strong());
        let origin = match entry.as_ref().map(|e| e.origin) {
            Some(Origin::Disc) => "from the disc, not changed in the project",
            Some(Origin::Modified) => "changed in the project",
            Some(Origin::New) => "new in the project",
            None => "?",
        };
        ui.label(RichText::new(origin).color(theme::TEXT_DIM));
        workspace::section(ui, "Files");
        if let Some(p) = entry.as_ref().and_then(|e| e.disc.clone()) {
            path_label(ui, "on the disc", &p.display().to_string());
        }
        let lua = self.project.lua_path(&stem);
        path_label(ui, "Lua source", &if lua.is_file() { lua.display().to_string() } else { "not in the project yet (made on the first save)".into() });
        let sct = self.project.sct_path(&stem);
        path_label(ui, "compiled", &if sct.is_file() { sct.display().to_string() } else { "not in the project".into() });
        path_label(ui, "the PC port reads the project from", &format!("SOAL_SCT_DIR={}", self.project.sct_dir().display()));
        if crate::project::scene_of(&stem).is_some() {
            workspace::section(ui, "Scene");
            if let Some(m) = &map {
                ui.label(format!("loads its map {m}"));
                if ui.button("🗺 Open the map").clicked() {
                    action = Some(ContentAction::Map);
                }
            }
            if ui.add_enabled(self.play_ready(&stem).is_ok(), egui::Button::new("▶ Play this scene")).clicked() {
                action = Some(ContentAction::Play);
            }
        }
        if let Some(t) = &self.trace
            && t.is_of(&stem)
        {
            workspace::section(ui, "Last run");
            ui.label(format!("{} instructions ran, retrace {}", t.ran.len(), t.frame));
        }
        match action {
            Some(ContentAction::Map) => self.show_scene(&stem, None),
            Some(ContentAction::Play) => self.play(),
            _ => {}
        }
    }

    /// The Details of a listing: the instruction selected.
    fn inspector(&self, ui: &mut egui::Ui) {
        let Some(d) = self.script() else { return };
        let (Some(doc), Some(i)) = (&d.listing, d.selected) else {
            ui.label(RichText::new("Click a line of the listing to inspect it.").color(theme::TEXT_DIM));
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
            ui.label(RichText::new(view::mnemonic(ins.op)).heading().strong().color(color(Style::Command)));
            workspace::section(ui, "Instruction");
            egui::Grid::new("facts").num_columns(2).striped(true).show(ui, |ui| {
                let mut fact = |k: &str, v: String| {
                    ui.label(RichText::new(k).color(theme::TEXT_DIM));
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
                    workspace::section(ui, "Text");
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
            workspace::section(ui, "Raw words");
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

    fn output_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.small_button("Clear").clicked() {
                self.log.clear();
            }
            ui.checkbox(&mut self.show_port_log, "the port's log");
            ui.label(RichText::new(crate::play::log_path().display().to_string()).small().color(theme::TEXT_DIM));
        });
        let shown: Vec<&LogLine> = self.log.iter().filter(|l| self.show_port_log || l.level != Level::Port).collect();
        let row_h = ui.text_style_height(&egui::TextStyle::Monospace);
        egui::ScrollArea::both().id_salt("output").auto_shrink(false).stick_to_bottom(true).show_rows(ui, row_h, shown.len(), |ui, range| {
            for l in &shown[range] {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{:>8.1}", l.at)).monospace().color(theme::TEXT_DIM));
                    let tag = if l.level == Level::Port { "port " } else { "     " };
                    ui.label(RichText::new(format!("{tag}{}", l.text)).monospace().color(l.level.color()));
                });
            }
        });
    }

    fn problems_ui(&mut self, ui: &mut egui::Ui) {
        let problems = self.problems();
        if problems.is_empty() {
            ui.label(RichText::new("No problems: every script of the project compiles.").color(theme::TEXT_DIM));
            return;
        }
        let mut chosen = None;
        egui::ScrollArea::vertical().id_salt("problems").auto_shrink(false).show(ui, |ui| {
            for (k, p) in problems.iter().enumerate() {
                let icon = if p.level == Level::Error { "⛔" } else { "⚠" };
                let text = RichText::new(format!("{icon} {}", p.text)).color(p.level.color());
                if ui.add(egui::Button::selectable(false, text).wrap()).clicked() {
                    chosen = Some(k);
                }
            }
        });
        if let Some(k) = chosen {
            let p = &problems[k];
            if let Some((stem, line)) = p.lua.clone() {
                self.open_script(&stem, true, true);
                if let Some(ed) = self.script_mut().and_then(|d| d.editor.as_mut()) {
                    ed.goto_line = line.or(ed.goto_line);
                }
            } else if let Some(row) = p.row
                && let Some(d) = self.script_mut()
            {
                d.view = View::Listing;
                d.go(row);
            }
        }
    }

    fn dock_frame() -> egui::Frame {
        egui::Frame::NONE.fill(theme::PANEL).inner_margin(egui::Margin::symmetric(6, 4))
    }

    /// The left and bottom docks, and the right side with its upper and lower docks.
    fn docks(&mut self, ui: &mut egui::Ui) {
        let salt = self.panel_salt;
        if self.layout.active(Dock::Left).is_some() {
            let panel = egui::Panel::left(("dock-left", salt)).resizable(true).default_size(250.0).min_size(160.0);
            panel.frame(Self::dock_frame()).show(ui, |ui| self.dock_contents(ui, Dock::Left));
        }
        let upper = self.layout.active(Dock::Right).is_some();
        let lower = self.layout.active(Dock::RightLower).is_some();
        if upper || lower {
            let panel = egui::Panel::right(("dock-right", salt)).resizable(true).default_size(380.0).min_size(180.0);
            panel.frame(egui::Frame::NONE.fill(theme::BORDER)).show(ui, |ui| {
                if upper && lower {
                    let height = ui.available_height() * 0.38;
                    let top = egui::Panel::top(("dock-right-upper", salt)).resizable(true).default_size(height).min_size(80.0);
                    top.frame(Self::dock_frame()).show(ui, |ui| self.dock_contents(ui, Dock::Right));
                    egui::CentralPanel::default().frame(Self::dock_frame()).show(ui, |ui| self.dock_contents(ui, Dock::RightLower));
                } else {
                    let dock = if upper { Dock::Right } else { Dock::RightLower };
                    egui::CentralPanel::default().frame(Self::dock_frame()).show(ui, |ui| self.dock_contents(ui, dock));
                }
            });
        }
        if self.layout.active(Dock::Bottom).is_some() {
            let panel = egui::Panel::bottom(("dock-bottom", salt)).resizable(true).default_size(170.0).min_size(70.0);
            panel.frame(Self::dock_frame()).show(ui, |ui| self.dock_contents(ui, Dock::Bottom));
        }
    }

    /// A dock: its tabs and the panel shown.
    fn dock_contents(&mut self, ui: &mut egui::Ui, dock: Dock) {
        let Some(active) = self.layout.active(dock) else { return };
        let problems = if self.layout.where_is(Panel::Problems) == Some(dock) { self.problems().len() } else { 0 };
        let event = workspace::tab_strip(ui, &self.layout, dock, |p| (p == Panel::Problems && problems > 0).then(|| problems.to_string()));
        if let Some(e) = event {
            self.layout.apply(e);
        }
        ui.add_space(2.0);
        match active {
            Panel::Content => self.content_ui(ui),
            Panel::Outliner => self.outliner_ui(ui),
            Panel::Details => self.details_ui(ui),
            Panel::Output => self.output_ui(ui),
            Panel::Problems => self.problems_ui(ui),
        }
    }

    fn listing_back(&mut self) {
        if let Some(d) = self.script_mut()
            && let Some(r) = d.back.pop()
        {
            d.selected = Some(r);
            d.scroll_to = Some(r);
        }
    }

    fn set_split(&mut self, split: Split) {
        self.split = split;
        self.beside_for = None;
    }

    /// The document area: one pane, or two.
    fn documents(&mut self, ui: &mut egui::Ui) {
        self.follow_script();
        if self.active < self.tabs.len() {
            let p = self.pane_of(self.active);
            self.shown[p] = Some(self.active);
        }
        let salt = self.panel_salt;
        let line = egui::Frame::NONE.fill(theme::BORDER);
        match self.split {
            Split::None => return self.pane(ui, None),
            Split::SideBySide => {
                let half = ui.available_width() * 0.5;
                egui::Panel::right(("doc-pane-2", salt))
                    .resizable(true)
                    .default_size(half)
                    .min_size(240.0)
                    .frame(line.inner_margin(egui::Margin { left: 2, ..Default::default() }))
                    .show(ui, |ui| self.pane(ui, Some(1)));
            }
            Split::Stacked => {
                let half = ui.available_height() * 0.5;
                egui::Panel::bottom(("doc-pane-2-below", salt))
                    .resizable(true)
                    .default_size(half)
                    .min_size(160.0)
                    .frame(line.inner_margin(egui::Margin { top: 2, ..Default::default() }))
                    .show(ui, |ui| self.pane(ui, Some(1)));
            }
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| self.pane(ui, Some(0)));
    }

    /// A pane of documents: its tabs and the one shown. `None`: the only pane, with every document.
    fn pane(&mut self, ui: &mut egui::Ui, pane: Option<usize>) {
        let docs: Vec<usize> = (0..self.tabs.len()).filter(|&i| pane.is_none_or(|p| self.pane_of(i) == p)).collect();
        let shown = match pane {
            None => (self.active < self.tabs.len()).then_some(self.active),
            Some(p) => self.shown[p].filter(|i| docs.contains(i)).or(docs.first().copied()),
        };
        let focused = shown.is_some() && shown == Some(self.active);
        let area = ui.max_rect();
        let mut activate = None;
        let mut close = None;
        let mut close_others = None;
        egui::Frame::NONE.fill(theme::BASE).inner_margin(egui::Margin { left: 4, right: 4, top: 4, bottom: 0 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::horizontal().id_salt(("doc-tabs", pane)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 1.0;
                    for &i in &docs {
                        let t = &self.tabs[i];
                        let mut text = RichText::new(self.title(t));
                        if t.preview {
                            text = text.italics();
                        }
                        let (resp, closed) = workspace::tab(ui, ui.scope_id().with(("doc-tab", i)), Some(i) == shown, text, true);
                        if resp.clicked() {
                            activate = Some((i, false));
                        }
                        if resp.double_clicked() {
                            activate = Some((i, true));
                        }
                        if closed {
                            close = Some(i);
                        }
                        let resp = if t.preview { resp.on_hover_text("preview: the next script you click opens here; double-click keeps it") } else { resp };
                        resp.context_menu(|ui| {
                            if ui.button("Close").clicked() {
                                close = Some(i);
                            }
                            if ui.button("Close the others").clicked() {
                                close_others = Some(i);
                            }
                        });
                    }
                    if docs.is_empty() {
                        ui.add_space(30.0);
                    }
                });
            });
        });
        if pane.is_some() && focused {
            // the pane that the toolbar, the Outliner and the Details speak of
            let top = egui::Rect::from_min_size(area.min, egui::vec2(area.width(), 2.0));
            ui.painter().rect_filled(top, 0.0, theme::ACCENT);
        }
        let frame = egui::Frame::NONE.fill(theme::DOC).inner_margin(egui::Margin::symmetric(8, 6));
        frame.show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            match shown {
                Some(i) => self.document_body(ui, i),
                None if pane == Some(1) => {
                    ui.centered_and_justified(|ui| {
                        ui.label(RichText::new("The map of the script shown appears here (View → Show the map of the script shown beside it), and so do the maps and model files you open.").color(theme::TEXT_DIM));
                    });
                }
                None => self.welcome(ui),
            }
        });
        // a click anywhere in a pane brings its document to the front
        if let Some(i) = shown
            && i != self.active
            && ui.input(|inp| inp.pointer.any_pressed() && inp.pointer.interact_pos().is_some_and(|p| area.contains(p)))
        {
            self.active = i;
        }
        if let Some((i, pin)) = activate {
            self.active = i;
            if pin {
                self.tabs[i].preview = false;
            }
        }
        if let Some(i) = close {
            self.close_tab(i, false);
        }
        if let Some(keep) = close_others {
            for i in (0..self.tabs.len()).rev() {
                if i != keep && docs.contains(&i) && !self.dirty(&self.tabs[i]) {
                    self.close_tab(i, true);
                }
            }
            self.active = self.active.min(self.tabs.len().saturating_sub(1));
        }
    }

    /// Document `i`: a script, the scene, the model file.
    fn document_body(&mut self, ui: &mut egui::Ui, i: usize) {
        match &self.tabs[i].doc {
            Document::Script(_) => self.script_ui(ui, i),
            Document::Scene => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Scene {}", self.scene.scene.clone().unwrap_or_default())).strong());
                    ui.label(RichText::new(self.scene.map_name().unwrap_or_default()).color(theme::TEXT_DIM));
                    if ui.small_button("⟲ Frame all").clicked() {
                        self.scene.reset_view();
                    }
                });
                self.scene.viewport_ui(ui);
            }
            Document::Models => self.models.viewport_ui(ui),
        }
    }

    fn welcome(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.25);
            ui.label(RichText::new("Skies of Arcadia Legends editor").size(22.0).color(theme::TEXT_STRONG));
            ui.add_space(8.0);
            ui.label(RichText::new("Open a script or a model file from Content: a click shows it, a double click opens a script's Lua.").color(theme::TEXT_DIM));
            ui.label(RichText::new("F5 starts the scene of the document shown in the PC port.").color(theme::TEXT_DIM));
            ui.add_space(12.0);
            if ui.button("➕ New script…").clicked() {
                self.new_script();
            }
        });
    }

    fn script_ui(&mut self, ui: &mut egui::Ui, i: usize) {
        let mut switch = None;
        let mut back = false;
        if let Some(Tab { doc: Document::Script(d), .. }) = self.tabs.get(i) {
            let view = if d.editor.is_some() { d.view } else { View::Listing };
            let can_go_back = !d.back.is_empty();
            let count = d.editor.as_ref().map(|e| e.texts.messages.len());
            ui.horizontal(|ui| {
                if ui.add(egui::Button::selectable(view == View::Listing, "📄 Listing")).on_hover_text("the compiled script, word by word").clicked() {
                    switch = Some(View::Listing);
                }
                if ui.add(egui::Button::selectable(view == View::Lua, "📝 Lua")).on_hover_text("the script's source: edit, save and compile").clicked() {
                    switch = Some(View::Lua);
                }
                let texts = match count {
                    Some(n) => format!("💬 Texts ({n})"),
                    None => "💬 Texts".to_string(),
                };
                if ui.add(egui::Button::selectable(view == View::Texts, texts)).on_hover_text("the script's messages, one record each: what PRINT_MES and SELECT show").clicked() {
                    switch = Some(View::Texts);
                }
                if view == View::Listing && can_go_back && ui.small_button("◀ Back").clicked() {
                    back = true;
                }
            });
        }
        if back || switch.is_some() {
            self.active = i;
        }
        if back {
            self.listing_back();
        }
        match switch {
            Some(View::Lua) => {
                let stem = self.script().map(|d| d.stem.clone()).unwrap_or_default();
                self.open_script(&stem, true, true);
            }
            Some(View::Listing) => {
                if let Some(d) = self.script_mut() {
                    d.view = View::Listing;
                }
            }
            Some(View::Texts) => {
                // the messages come with the Lua text
                let stem = self.script().map(|d| d.stem.clone()).unwrap_or_default();
                self.open_script(&stem, true, true);
                if let Some(d) = self.script_mut() {
                    d.view = View::Texts;
                }
            }
            None => {}
        }
        if matches!(self.tabs.get(i), Some(Tab { doc: Document::Script(d), .. }) if d.view == View::Texts && d.editor.is_some()) {
            return self.texts_ui(ui, i);
        }
        let Some(Tab { doc: Document::Script(d), .. }) = self.tabs.get_mut(i) else { return };
        if d.view == View::Lua
            && let Some(ed) = &mut d.editor
        {
            let port = if self.play.is_some() { None } else { Some(self.port_end.as_deref().unwrap_or("the port is not running")) };
            let action = if self.monaco_off.is_none() && crate::monaco::available() {
                // the text is Monaco, placed over the rest of the document after the frame (sync_monaco)
                let (action, _) = ed.header(ui, self.trace.as_ref(), port);
                let rect = ui.available_rect_before_wrap();
                ui.allocate_rect(rect, egui::Sense::hover());
                self.monaco_slot = Some((rect, i));
                action
            } else {
                ed.ui(ui, self.trace.as_ref(), port)
            };
            let stem = d.stem.clone();
            match action {
                Action::Save => {
                    self.save_script(i);
                }
                Action::Remove => self.restoring = Some(stem.clone()),
                Action::Scene(object) => self.show_scene(&stem, object),
                Action::None => {}
            }
            return;
        }
        let (select, jump) = listing(ui, d);
        if let Some(r) = jump {
            d.go(r);
        } else if let Some(r) = select {
            d.selected = Some(r);
        }
    }

    /// Show message `k` of document `i` in its Texts tab.
    fn show_message(&mut self, i: usize, k: usize) {
        self.active = i;
        if let Document::Script(d) = &mut self.tabs[i].doc {
            d.view = View::Texts;
            d.text_sel = Some(k);
            d.text_scroll = true;
            d.text_filter.clear();
            d.text_id = d.editor.as_ref().and_then(|e| e.texts.messages.get(k)).map(|m| m.id.clone()).unwrap_or_default();
        }
    }

    /// The Texts tab: the script's messages as records (`<name>.texts.json`), a list and the one selected.
    fn texts_ui(&mut self, ui: &mut egui::Ui, i: usize) {
        use crate::sct::messages::Message;
        let port = if self.play.is_some() { None } else { Some(self.port_end.as_deref().unwrap_or("the port is not running")) };
        let trace = self.trace.clone();
        let Some(Tab { doc: Document::Script(d), .. }) = self.tabs.get_mut(i) else { return };
        let ScriptDoc { stem, editor, text_sel, text_filter, text_id, text_scroll, view, .. } = &mut **d;
        let Some(ed) = editor else { return };
        let (action, _) = ed.header(ui, trace.as_ref(), port);
        let stem = stem.clone();
        let n = ed.texts.messages.len();
        if text_sel.is_some_and(|k| k >= n) {
            *text_sel = None;
        }
        let (mut pick, mut add, mut dup, mut del, mut goto, mut fail) = (None, false, false, false, None, None);
        // the list
        egui::Panel::left(("texts-list", &stem))
            .resizable(true)
            .default_size(440.0)
            .min_size(240.0)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin { right: 8, ..Default::default() }))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("➕ New message").on_hover_text("after the one selected, with the next id").clicked() {
                        add = true;
                    }
                    ui.add(egui::TextEdit::singleline(text_filter).hint_text("🔍 id or text").desired_width(f32::INFINITY));
                });
                let filter = text_filter.to_lowercase();
                let shown: Vec<usize> = (0..n)
                    .filter(|&k| {
                        let m = &ed.texts.messages[k];
                        filter.is_empty() || m.id.to_lowercase().contains(&filter) || m.text.to_lowercase().contains(&filter)
                    })
                    .collect();
                let what = if n == 0 {
                    "no messages apart: this script keeps them in its Lua text, or has none".to_string()
                } else {
                    format!("{} of {n} messages", shown.len())
                };
                ui.label(RichText::new(what).small().color(theme::TEXT_DIM));
                if n == 0 {
                    let tip = "take the message blocks (::id:: and text(…)) out of the Lua text into this list; \
                               the rest of the text stays as written, and they compile back where they were";
                    if ui.button("⇥ Move the Lua text's messages here").on_hover_text(tip).clicked() {
                        let (code, texts) = crate::sct::messages::split_text(&ed.text);
                        if texts.is_empty() {
                            fail = Some("the Lua text has no message block that can move".to_string());
                        } else {
                            ed.text = code;
                            ed.texts = texts;
                        }
                    }
                }
                let row_h = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
                let mut area = egui::ScrollArea::vertical().id_salt(("texts-scroll", &stem)).auto_shrink(false);
                if *text_scroll
                    && let Some(pos) = text_sel.and_then(|k| shown.iter().position(|&s| s == k))
                {
                    area = area.vertical_scroll_offset((pos as f32 - 5.0).max(0.0) * (row_h + ui.spacing().item_spacing.y));
                }
                *text_scroll = false;
                area.show_rows(ui, row_h, shown.len(), |ui, range| {
                    for &k in &shown[range] {
                        let m = &ed.texts.messages[k];
                        let text = RichText::new(format!("{}   {}", m.id, crate::script_help::message_preview(m)));
                        if row(ui, row_h, *text_sel == Some(k), text).clicked() {
                            pick = Some(k);
                        }
                    }
                });
            });
        // the message selected
        egui::CentralPanel::default().frame(egui::Frame::NONE.inner_margin(egui::Margin { left: 8, ..Default::default() })).show(ui, |ui| {
            let Some(k) = *text_sel else {
                ui.centered_and_justified(|ui| {
                    ui.label(RichText::new("Choose a message in the list, or make a new one.").color(theme::TEXT_DIM));
                });
                return;
            };
            egui::ScrollArea::vertical().id_salt(("text-detail", &stem)).auto_shrink(false).show(ui, |ui| {
                let old = ed.texts.messages[k].id.clone();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("ID").strong());
                    let field = ui.add(egui::TextEdit::singleline(text_id).desired_width(200.0).font(egui::TextStyle::Monospace));
                    let changed = text_id.trim() != old;
                    let enter = field.lost_focus() && ui.input(|inp| inp.key_pressed(egui::Key::Enter));
                    if changed && (ui.button("Rename").clicked() || enter) {
                        let new = text_id.trim().to_string();
                        match crate::sct::messages::check_id(&new) {
                            Err(e) => fail = Some(e),
                            Ok(()) if ed.texts.get(&new).is_some() || crate::script_help::label_line(&ed.text, &new).is_some() => {
                                fail = Some(format!("{new} is the name of something else in this script already"))
                            }
                            Ok(()) => {
                                ed.texts.messages[k].id = new.clone();
                                ed.text = replace_word(&ed.text, &old, &new);
                                *text_id = new;
                            }
                        }
                    }
                    if changed {
                        ui.label(RichText::new("Rename: the script's PRINT_MES and SELECT follow").small().color(theme::TEXT_DIM));
                    }
                });
                let uses = word_lines(&ed.text, &ed.texts.messages[k].id);
                let m = &mut ed.texts.messages[k];
                crate::workspace::section(ui, "Text");
                ui.label(
                    RichText::new("\\h(《Name》) names who speaks; a new line here is a new line in the box; \\e ends it, as in the disc's messages")
                        .small()
                        .color(theme::TEXT_DIM),
                );
                ui.add(egui::TextEdit::multiline(&mut m.text).code_editor().desired_rows(6).desired_width(f32::INFINITY));
                if crate::sct::lua::lua_to_text(&m.text).is_none() {
                    ui.colored_label(theme::RED, "the text has characters the game's Shift-JIS cannot hold");
                }
                crate::workspace::section(ui, "In the game's box");
                let box_text = crate::sct::text::dialogue(&m.text.replace('\n', "\\n"));
                egui::Frame::NONE
                    .fill(Color32::from_rgb(22, 30, 54))
                    .stroke(egui::Stroke::new(1.0, Color32::from_rgb(96, 116, 168)))
                    .corner_radius(4)
                    .inner_margin(egui::Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width().min(560.0));
                        if let Some(who) = &box_text.speaker {
                            ui.label(RichText::new(who).strong().color(Color32::from_rgb(255, 214, 120)));
                        }
                        for l in &box_text.lines {
                            ui.label(RichText::new(l).color(Color32::WHITE));
                        }
                    });
                crate::workspace::section(ui, "Shown by");
                if uses.is_empty() {
                    ui.label(RichText::new("no line of the script shows it: PRINT_MES(name, default2) does").color(theme::TEXT_DIM));
                }
                for (line, text) in &uses {
                    let label = egui::Label::new(RichText::new(format!("line {line}: {}", text.trim())).monospace()).sense(egui::Sense::click());
                    if ui.add(label).on_hover_text("show it in the Lua").clicked() {
                        goto = Some(*line);
                    }
                }
                crate::workspace::section(ui, "Placed");
                ui.label(
                    RichText::new(match &m.before {
                        Some(b) => format!("compiled in before ::{b}::, where the disc has it"),
                        None => "compiled in at the end of the script".to_string(),
                    })
                    .color(theme::TEXT_DIM),
                );
                ui.horizontal(|ui| {
                    ui.label("skip header");
                    let mut h = m.header.clone().unwrap_or_default();
                    let tip = "the expression of the block's skip header: 1 in the disc's messages; empty: none";
                    if ui.add(egui::TextEdit::singleline(&mut h).desired_width(80.0)).on_hover_text(tip).changed() {
                        m.header = if h.trim().is_empty() { None } else { Some(h) };
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    dup = ui.button("⧉ Duplicate").on_hover_text("a copy after it, with the next id").clicked();
                    let tip = if uses.is_empty() { "delete it" } else { "delete it: the lines that show it will not compile until they change" };
                    del = ui.button("🗑 Delete").on_hover_text(tip).clicked();
                });
            });
        });
        if let Some(k) = pick {
            *text_sel = Some(k);
            *text_id = ed.texts.messages[k].id.clone();
        }
        if add || dup {
            let base = text_sel.map(|k| ed.texts.messages[k].clone());
            let id = ed.texts.next_id(base.as_ref().map(|m| m.id.as_str()));
            let text = match (&base, dup) {
                (Some(b), true) => b.text.clone(),
                (Some(b), false) => match crate::sct::text::dialogue(&b.text.replace('\n', "\\n")).speaker {
                    Some(who) => format!("\\h(《{who}》)…\\e"),
                    None => "…\\e".to_string(),
                },
                (None, _) => "…\\e".to_string(),
            };
            let header = base.as_ref().map_or(Some("1".to_string()), |b| b.header.clone());
            let before = base.as_ref().and_then(|b| b.before.clone());
            let at = text_sel.map_or(ed.texts.messages.len(), |k| k + 1);
            ed.texts.messages.insert(at, Message { id: id.clone(), text, header, before });
            *text_sel = Some(at);
            *text_id = id;
            *text_scroll = true;
        }
        if del && let Some(k) = *text_sel {
            ed.texts.messages.remove(k);
            let left = ed.texts.messages.len();
            *text_sel = (left > 0).then(|| k.min(left - 1));
            *text_id = text_sel.map(|k| ed.texts.messages[k].id.clone()).unwrap_or_default();
        }
        if let Some(line) = goto {
            ed.goto_line = Some(line);
            *view = View::Lua;
        }
        let stem = stem.clone();
        if let Some(e) = fail {
            self.fail(e);
        }
        match action {
            Action::Save => {
                self.save_script(i);
            }
            Action::Remove => self.restoring = Some(stem),
            Action::Scene(object) => self.show_scene(&stem, object),
            Action::None => {}
        }
    }

    fn folders(&mut self, ctx: &egui::Context) {
        let mut open = self.folders_window;
        let mut load = false;
        let mut set = false;
        egui::Window::new("Disc and project").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
            egui::Grid::new("folders").num_columns(3).spacing([8.0, 6.0]).show(ui, |ui| {
                ui.label("Disc files");
                let e = ui.add(egui::TextEdit::singleline(&mut self.root_input).desired_width(420.0));
                load |= e.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                load |= ui.button("Load").clicked();
                ui.end_row();
                ui.label("Project");
                let e = ui.add(egui::TextEdit::singleline(&mut self.project_input).desired_width(420.0));
                set |= e.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                set |= ui.button("Open").on_hover_text("a mod project folder; created on the first save").clicked();
                ui.end_row();
            });
            ui.label(RichText::new("The disc: the extracted files (the folder that holds field/). The project: the changed and new scripts and maps.").small().color(theme::TEXT_DIM));
        });
        self.folders_window = open;
        if load {
            match paths::locate(Some(Path::new(self.root_input.trim()))) {
                Ok(d) => self.set_root(d),
                Err(e) => self.fail(e),
            }
        }
        if set {
            self.set_project();
        }
    }

    fn help(&mut self, ctx: &egui::Context) {
        let mut open = self.help_window;
        egui::Window::new("Keys and mouse").open(&mut open).collapsible(false).show(ctx, |ui| {
            egui::Grid::new("keys").num_columns(2).striped(true).spacing([16.0, 4.0]).show(ui, |ui| {
                for (k, what) in [
                    ("F5", "Play: the scene of the document shown, in the PC port"),
                    ("Shift+F5", "Stop the port"),
                    ("Ctrl+S", "Save the document (a script is compiled too)"),
                    ("Ctrl+Shift+S", "Save all"),
                    ("Ctrl+W", "Close the document"),
                    ("Ctrl+Tab", "Next document"),
                    ("Ctrl+F", "Find in the Lua"),
                    ("Ctrl+click", "In the Lua: go to the label"),
                    ("Right click", "In the Lua on an object's number: show it on the map; on a tab: move or close it"),
                    ("Alt+←", "Back, in a listing"),
                    ("Drag", "In a picture: turn the camera; right drag moves it, the wheel zooms"),
                    ("Ctrl+drag", "In a scene: move the selected object along the floor"),
                ] {
                    ui.label(RichText::new(k).monospace().strong());
                    ui.label(what);
                    ui.end_row();
                }
            });
        });
        self.help_window = open;
    }

    /// The dialogs that ask about unsaved changes: before a document closes, before the window closes.
    fn unsaved_dialogs(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.may_quit && self.any_dirty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.quitting = true;
        }
        if let Some(stem) = self.restoring.clone() {
            let origin = self.entry(&stem).map(|e| e.origin);
            let unsaved = self.find_script(&stem).is_some_and(|i| self.dirty(&self.tabs[i]));
            let mut choice = None;
            egui::Modal::new(egui::Id::unique("restoring")).show(ctx, |ui| {
                ui.set_max_width(460.0);
                let (title, what, button) = match origin {
                    Some(Origin::New) => (
                        format!("Delete {stem}?"),
                        "It is not on the disc: its Lua source and its compiled script are deleted from the project.".to_string(),
                        "🗑 Delete",
                    ),
                    Some(Origin::Modified) => (
                        format!("Restore {stem} to the disc's version?"),
                        format!(
                            "The project's {stem}.lua and its compiled script are deleted{}; the game and the editor use the disc's script again.",
                            if unsaved { ", and the unsaved changes are lost" } else { "" }
                        ),
                        "↺ Restore",
                    ),
                    _ => (
                        format!("Discard the changes to {stem}?"),
                        "The script is not in the project: only its unsaved changes are lost, and it shows the disc's version again.".to_string(),
                        "↺ Restore",
                    ),
                };
                ui.label(RichText::new(title).heading());
                ui.add_space(4.0);
                ui.label(what);
                ui.label(RichText::new("This cannot be undone.").color(theme::ORANGE));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let go = egui::Button::new(RichText::new(button).color(Color32::WHITE)).fill(Color32::from_rgb(150, 50, 50));
                    if ui.add(go).clicked() {
                        choice = Some(true);
                    }
                    if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        choice = Some(false);
                    }
                });
            });
            match choice {
                Some(true) => {
                    self.restoring = None;
                    self.restore(&stem);
                }
                Some(false) => self.restoring = None,
                None => {}
            }
        }
        if let Some(i) = self.closing {
            let Some(t) = self.tabs.get(i) else {
                self.closing = None;
                return;
            };
            let name = self.title(t);
            let mut choice = None;
            egui::Modal::new(egui::Id::unique("closing")).show(ctx, |ui| {
                ui.label(RichText::new("Unsaved changes").heading());
                ui.label(format!("{name} has changes that are not saved."));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("💾 Save").clicked() {
                        choice = Some(0);
                    }
                    if ui.button("Discard").clicked() {
                        choice = Some(1);
                    }
                    if ui.button("Cancel").clicked() {
                        choice = Some(2);
                    }
                });
            });
            match choice {
                Some(0) => {
                    self.active = i;
                    self.save_active();
                    self.closing = None;
                    self.close_tab(i, true);
                }
                Some(1) => {
                    self.closing = None;
                    self.close_tab(i, true);
                }
                Some(_) => self.closing = None,
                None => {}
            }
        }
        if self.quitting {
            let names: Vec<String> = self.tabs.iter().filter(|t| self.dirty(t)).map(|t| self.title(t)).collect();
            let mut choice = None;
            egui::Modal::new(egui::Id::unique("quitting")).show(ctx, |ui| {
                ui.label(RichText::new("Unsaved changes").heading());
                ui.label("These documents have changes that are not saved:");
                for n in &names {
                    ui.label(format!("  {n}"));
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("💾 Save all and quit").clicked() {
                        choice = Some(0);
                    }
                    if ui.button("Quit without saving").clicked() {
                        choice = Some(1);
                    }
                    if ui.button("Cancel").clicked() {
                        choice = Some(2);
                    }
                });
            });
            match choice {
                Some(0) | Some(1) => {
                    if choice == Some(0) {
                        self.save_all();
                    }
                    self.quitting = false;
                    self.may_quit = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Some(_) => self.quitting = false,
                None => {}
            }
        }
    }

    fn keys(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        let shift_cmd = Modifiers::COMMAND | Modifiers::SHIFT;
        if ctx.input_mut(|i| i.consume_key(shift_cmd, Key::S)) {
            self.save_all();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
            self.save_active();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::W)) && !self.tabs.is_empty() {
            self.close_tab(self.active, false);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Tab)) && !self.tabs.is_empty() {
            self.active = (self.active + 1) % self.tabs.len();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::F5)) {
            self.stop_play();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F5)) {
            self.play();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::ALT, Key::ArrowLeft)) {
            self.listing_back();
        }
    }

    /// Log what the scene document reported.
    fn note_scene_status(&mut self) {
        if self.scene.status != self.scene_status {
            self.scene_status = self.scene.status.clone();
            if let Some((ok, msg)) = self.scene_status.clone() {
                self.report(if ok { Level::Done } else { Level::Error }, msg);
            }
        }
    }
}

impl App {
    /// Put Monaco over the Lua document shown (hidden while a menu, dialog or window of egui would be under
    /// it), keep its script, decorations, errors and line in step, and do what it asked.
    fn sync_monaco(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some((rect, i)) = self.monaco_slot else {
            if let Some(m) = &mut self.monaco {
                m.place(None, ctx.pixels_per_point());
            }
            self.monaco_messages();
            return;
        };
        if self.monaco.is_none() {
            match crate::monaco::Monaco::new(frame, ctx) {
                Ok(m) => {
                    self.monaco = Some(m);
                    self.report(Level::Info, format!("Lua editor: Monaco {} (the editor of Visual Studio Code)", crate::monaco::VERSION));
                }
                Err(e) => {
                    self.monaco_off = Some(e.clone());
                    self.fail(format!("the Lua editor Monaco did not start ({e}); the editor's own is used"));
                    return;
                }
            }
        }
        let covered = egui::Popup::is_any_open(ctx)
            || self.closing.is_some()
            || self.restoring.is_some()
            || self.quitting
            || self.folders_window
            || self.help_window;
        let demo = if self.monaco_demo { None } else { std::env::var("SOA_MONACO_DEMO").ok() };
        if demo.as_deref() == Some("trace") {
            // the last run's trace, its main thread's line shown as if it ran
            self.trace = crate::play::read_trace(&crate::play::trace_path());
        }
        let running = self.play.is_some() || demo.as_deref() == Some("trace");
        let trace = self.trace.clone();
        let Some(Tab { doc: Document::Script(d), .. }) = self.tabs.get_mut(i) else { return };
        let Some(ed) = &mut d.editor else { return };
        let m = self.monaco.as_mut().unwrap();
        m.place((!covered).then_some(rect), ctx.pixels_per_point());
        let stem = ed.stem.clone();
        m.show(&stem, &ed.text);
        if let Some(line) = ed.goto_line.take() {
            m.send(&serde_json::json!({ "t": "goto", "stem": stem, "line": line }));
        }
        let errors: Vec<serde_json::Value> =
            ed.error().into_iter().map(|(line, message)| serde_json::json!({ "line": line, "message": message })).collect();
        m.send_changed(&stem, "markers", serde_json::json!({ "t": "markers", "stem": stem, "errors": errors }));
        let (mut ran, mut current) = (Vec::new(), None);
        if let Some(t) = trace.as_ref().filter(|t| t.is_of(&stem))
            && let Ok(e) = ed.exec(t)
        {
            ran = e.ran.into_iter().collect();
            ran.sort_unstable();
            current = e.current.filter(|_| running);
        }
        let follow = ed.follow;
        if let Some(what) = demo {
            self.monaco_demo = true;
            m.send(&serde_json::json!({ "t": "demo", "what": what }));
        }
        m.send_changed(&stem, "decorate", serde_json::json!({ "t": "decorate", "stem": stem, "ran": ran, "current": current, "follow": follow }));
        // a click on egui gives it the keyboard back
        if ctx.input(|inp| inp.pointer.any_pressed() && inp.pointer.interact_pos().is_some_and(|p| !rect.contains(p))) {
            m.release_focus();
        }
        self.monaco_messages();
    }

    /// Do what the page asked.
    fn monaco_messages(&mut self) {
        use crate::monaco::FromPage;
        let Some(m) = &mut self.monaco else { return };
        for message in m.take() {
            match message {
                FromPage::Ready => {}
                FromPage::Text { stem, text } => {
                    if let Some(i) = self.find_script(&stem)
                        && let Document::Script(d) = &mut self.tabs[i].doc
                        && let Some(ed) = &mut d.editor
                    {
                        ed.text = text;
                    }
                }
                FromPage::Ask { id, kind, stem, line, col } => {
                    let doc = self.find_script(&stem);
                    let text = doc.and_then(|i| match &self.tabs[i].doc {
                        Document::Script(d) => d.editor.as_ref().map(|e| (e.text.clone(), e.texts.clone())),
                        _ => None,
                    });
                    let mut result = serde_json::Value::Null;
                    if let Some((t, texts)) = text {
                        let word = crate::script_help::word_at(&t, crate::monaco::char_index(&t, line, col));
                        match word.as_deref().and_then(|w| texts.messages.iter().position(|m| m.id == w)) {
                            Some(k) if kind == "define" => self.show_message(doc.unwrap(), k),
                            _ => result = answer(&kind, &t, &texts, line, col),
                        }
                    }
                    if let Some(m) = &mut self.monaco {
                        m.send(&serde_json::json!({ "t": "answer", "id": id, "result": result }));
                    }
                }
                FromPage::Key { key, stem } => {
                    let doc = stem.as_deref().and_then(|s| self.find_script(s));
                    match key.as_str() {
                        "save" => {
                            if let Some(i) = doc {
                                self.save_script(i);
                            }
                        }
                        "save-all" => self.save_all(),
                        "play" => {
                            if let Some(i) = doc {
                                self.active = i;
                            }
                            self.play();
                        }
                        "stop" => self.stop_play(),
                        "close" => {
                            if let Some(i) = doc {
                                self.close_tab(i, false);
                            }
                        }
                        "next" if !self.tabs.is_empty() => self.active = (self.active + 1) % self.tabs.len(),
                        _ => {}
                    }
                }
                FromPage::Scene { stem, object } => self.show_scene(&stem, object),
                FromPage::Focus { stem } => {
                    if let Some(i) = self.find_script(&stem) {
                        self.active = i;
                    }
                }
                FromPage::Log { text } => {
                    if std::env::var_os("SOA_MONACO_DEBUG").is_some() {
                        eprintln!("monaco page: {text}");
                    }
                    self.report(Level::Info, format!("Lua editor: {text}"));
                }
            }
        }
    }
}

/// What the editor knows at a position of a script, for the page: completions, a hover, a signature, the
/// line a label or object block is on, the object a number names.
fn answer(kind: &str, text: &str, texts: &crate::sct::messages::Texts, line: usize, col: usize) -> serde_json::Value {
    use crate::script_help::{self as help, Kind as K};
    use serde_json::json;
    let at = crate::monaco::char_index(text, line, col);
    match kind {
        "complete" => {
            let (prefix, items) = match help::prefix_at(text, at) {
                Some((_, p)) if !p.is_empty() => {
                    let items = help::complete(text, &p);
                    (p, items)
                }
                _ => (String::new(), help::items(text)),
            };
            let start = col.saturating_sub(prefix.encode_utf16().count());
            // the messages of the texts file, by their ids
            let lower = prefix.to_ascii_lowercase();
            let messages = texts.messages.iter().filter(|m| m.id.to_ascii_lowercase().starts_with(&lower)).map(|m| help::Item {
                label: m.id.clone(),
                insert: m.id.clone(),
                back: 0,
                detail: help::message_preview(m).chars().take(60).collect(),
                kind: K::Label,
            });
            let items: Vec<help::Item> = items.into_iter().chain(messages).collect();
            let items: Vec<serde_json::Value> = items
                .iter()
                .map(|it| {
                    let kind = match it.kind {
                        K::Command => "Command",
                        K::Keyword => "Keyword",
                        K::Variable => "Variable",
                        K::Label => "Label",
                    };
                    let doc = help::op_index(&it.label).filter(|_| it.kind == K::Command).map(|op| help::describe(op).join("\n"));
                    json!({ "label": it.label, "insert": it.insert, "back": it.back, "detail": it.detail, "kind": kind, "doc": doc })
                })
                .collect();
            json!({ "start": start, "items": items })
        }
        "hover" => match help::word_at(text, at).and_then(|w| texts.get(&w).map(help::describe_message)).or_else(|| help::describe_at(text, at)) {
            Some(lines) => json!({ "lines": lines }),
            None => serde_json::Value::Null,
        },
        "signature" => match help::call_at(text, at) {
            Some((op, active)) => {
                let args = help::arguments(crate::sct::ops::OPS[op].grammar);
                let params: Vec<&str> = args.split(", ").filter(|a| !a.is_empty()).collect();
                json!({ "label": help::signature(op), "params": params, "active": active, "doc": help::describe(op).join("\n") })
            }
            None => serde_json::Value::Null,
        },
        "define" => help::jump_at(text, at).map_or(serde_json::Value::Null, |l| json!(l)),
        "object" => help::object_at(text, at).map_or(serde_json::Value::Null, |o| json!(o)),
        _ => serde_json::Value::Null,
    }
}

/// A toolbar button that draws a window split in two (by a vertical line, or a horizontal one).
fn split_button(ui: &mut egui::Ui, on: bool, vertical: bool, tip: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(28.0, 26.0), egui::Sense::click());
    let fill = if on {
        theme::SELECTION
    } else if resp.hovered() {
        theme::HOVER
    } else {
        theme::WIDGET
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 3.0, fill);
    let r = rect.shrink2(egui::vec2(7.0, 7.0));
    let stroke = egui::Stroke::new(1.3, if on { theme::TEXT_STRONG } else { theme::TEXT });
    painter.rect_stroke(r, 1.0, stroke, egui::StrokeKind::Inside);
    let (a, b) = if vertical { (r.center_top(), r.center_bottom()) } else { (r.left_center(), r.right_center()) };
    painter.line_segment([a, b], stroke);
    resp.on_hover_text(tip).clicked()
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `text` with every whole word `from` (not part of a longer name) changed to `to`.
fn replace_word(text: &str, from: &str, to: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(from) {
        let before = rest[..at].chars().next_back();
        let after = rest[at + from.len()..].chars().next();
        out.push_str(&rest[..at]);
        if before.is_some_and(is_word_char) || after.is_some_and(is_word_char) {
            out.push_str(from);
        } else {
            out.push_str(to);
        }
        rest = &rest[at + from.len()..];
    }
    out.push_str(rest);
    out
}

/// The lines (1-based) of `text` where `word` stands as a whole word, with the line.
fn word_lines(text: &str, word: &str) -> Vec<(usize, String)> {
    text.lines()
        .enumerate()
        .filter(|(_, l)| {
            l.match_indices(word).any(|(at, _)| {
                !l[..at].chars().next_back().is_some_and(is_word_char) && !l[at + word.len()..].chars().next().is_some_and(is_word_char)
            })
        })
        .map(|(k, l)| (k + 1, l.to_string()))
        .collect()
}

/// A row of a list: the whole width, its text on the left.
fn row(ui: &mut egui::Ui, height: f32, selected: bool, text: RichText) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::click());
    let fill = if selected {
        theme::SELECTION
    } else if resp.hovered() {
        theme::HOVER
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 2.0, fill);
    let galley = egui::WidgetText::from(text).into_galley(ui, Some(egui::TextWrapMode::Truncate), rect.width() - 12.0, egui::TextStyle::Body);
    let pos = egui::pos2(rect.min.x + 6.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(pos, galley, if selected { theme::TEXT_STRONG } else { theme::TEXT });
    resp
}

/// The listing of a script: rows of words, a click selects a row, a click on a jump goes to its target.
fn listing(ui: &mut egui::Ui, d: &mut ScriptDoc) -> (Option<usize>, Option<usize>) {
    let Some(doc) = &d.listing else {
        ui.centered_and_justified(|ui| ui.label(d.note.clone().unwrap_or_else(|| "Nothing to list.".into())));
        return (None, None);
    };
    let row_h = ui.text_style_height(&egui::TextStyle::Monospace);
    let step = row_h + ui.spacing().item_spacing.y;
    let mut area = egui::ScrollArea::both().id_salt(("listing", &d.stem)).auto_shrink(false);
    if let Some(r) = d.scroll_to.take() {
        area = area.vertical_scroll_offset((r as f32 - 6.0).max(0.0) * step);
    }
    let (mut select, mut jump) = (None, None);
    area.show_rows(ui, row_h, doc.listing.rows.len(), |ui, range| {
        for i in range {
            let row = &doc.listing.rows[i];
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if d.selected == Some(i) {
                    let rect = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), row_h));
                    ui.painter().rect_filled(rect, 0.0, Color32::from_rgb(38, 52, 72));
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
                        && let Some(ins) = row.instr.and_then(|s| doc.an.instrs.get(&s))
                    {
                        let op = &OPS[ins.op];
                        resp.on_hover_text(format!("op {} · {} · {}\n{}", ins.op, op.handler, provenance(op), op.note));
                    }
                }
            });
        }
    });
    (select, jump)
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.monaco_slot = None;
        self.watch_port(&ctx);
        self.note_scene_status();
        let bar = egui::Frame::NONE.fill(theme::BASE).inner_margin(egui::Margin::symmetric(8, 3));
        egui::Panel::top("menu-bar").frame(bar).show(ui, |ui| self.menu_bar(ui));
        let tools = egui::Frame::NONE.fill(theme::BASE).inner_margin(egui::Margin { left: 8, right: 8, top: 2, bottom: 6 });
        egui::Panel::top("toolbar").frame(tools).show(ui, |ui| self.toolbar(ui));
        let status = egui::Frame::NONE.fill(Color32::from_rgb(0, 90, 158)).inner_margin(egui::Margin::symmetric(8, 2));
        let status = if self.play.is_some() { status.fill(Color32::from_rgb(28, 110, 52)) } else { status };
        egui::Panel::bottom("status-bar").frame(status).show(ui, |ui| self.status_bar(ui));
        self.docks(ui);
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(theme::BASE)).show(ui, |ui| self.documents(ui));
        self.folders(&ctx);
        self.help(&ctx);
        self.unsaved_dialogs(&ctx);
        self.keys(&ctx);
        self.sync_monaco(&ctx, frame);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, STORE, &self.stored());
    }
}
