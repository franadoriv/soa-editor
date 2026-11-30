//! The editor window, laid out as the engines' editors are (Godot's above all). One scene is open at a
//! time, and it is made of what the game loads for it: its map, its script and its dialogues. The bar at
//! the top has the menus, the workspaces of the main screen (Scene, Script, Dialogs, and Models for the
//! model viewer) and Save, Compile, Play and Stop. Docks of panels (`workspace.rs`) stand around the main
//! screen: Hierarchy (the scene's objects), Inspector (what is selected, `inspector.rs`), Library, Output
//! and Problems. The layout, the project and the open scene are kept between runs (eframe's storage).

use crate::inspector;
use crate::paths::{self, tidy};
use crate::project::{Entry, Origin, Project, Saved};
use crate::scene_view::{Outline, Subject};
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

/// The editor's icon (`assets/icon.png`), for its window and, on macOS, the Dock.
fn icon() -> Option<egui::IconData> {
    let mut reader = png::Decoder::new(&include_bytes!("../assets/icon.png")[..]).read_info().ok()?;
    let mut rgba = vec![0; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut rgba).ok()?;
    rgba.truncate(frame.buffer_size());
    (frame.color_type == png::ColorType::Rgba && frame.bit_depth == png::BitDepth::Eight)
        .then(|| egui::IconData { rgba, width: frame.width, height: frame.height })
}

/// The key of the editor's state in eframe's storage.
const STORE: &str = "workspace";

pub fn run(
    located: Result<PathBuf, String>,
    root_given: bool,
    open: Option<String>,
    goto: Option<usize>,
    project: Option<PathBuf>,
    edit: bool,
    run: bool,
    scene: Option<(String, Option<u32>)>,
    texts: bool,
) -> ExitCode {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1440.0, 820.0])
        .with_maximized(true)
        .with_title("Skies of Arcadia Legends editor");
    if let Some(icon) = icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        wgpu_options: wgpu_options(),
        ..Default::default()
    };
    let result = eframe::run_native(
        "soa-editor",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            let stored: Stored = cc.storage.and_then(|s| eframe::get_value(s, STORE)).unwrap_or_default();
            // without --root: the disc folder chosen in the window last time, while it is still there
            let remembered = stored.root.as_deref().filter(|_| !root_given).and_then(|r| paths::locate(Some(Path::new(r))).ok());
            let located = remembered.map_or(located, Ok);
            // as Unity's Hub and Godot do: the projects first, unless the command line says what to open
            let choose = project.is_none() && open.is_none() && scene.is_none() && !run;
            let mut app = App::new(located, project, stored);
            if choose {
                app.show_manager(false);
            }
            cc.egui_ctx.set_zoom_factor(f32::from(app.ui_scale) / 100.0);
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
                    app.show_message(0);
                }
            }
            if run {
                app.play();
            }
            if let Some((stem, object)) = &scene {
                app.open_scene(stem, *object);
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
    ui_scale: u16,
    layout: Layout,
    /// The disc's files folder, the mod project, and the projects opened before (most recent first).
    root: Option<String>,
    project: Option<String>,
    recent: Vec<String>,
    /// The scene open, the model file open, and what the main screen showed.
    scene: Option<String>,
    models: Option<String>,
    workspace: Workspace,
    content: ContentKind,
    /// Grows with Reset layout: the docks' ids, so that they forget their sizes.
    panel_salt: u32,
}

impl Default for Stored {
    fn default() -> Self {
        Stored {
            ui_scale: 100,
            layout: Layout::default(),
            root: None,
            project: None,
            recent: Vec::new(),
            scene: None,
            models: None,
            workspace: Workspace::default(),
            content: ContentKind::default(),
            panel_salt: 0,
        }
    }
}

/// What the main screen shows: one of the three views of the open scene (its map with every object, its
/// script, its dialogues), or the model viewer.
#[derive(Serialize, Deserialize, Default, PartialEq, Eq, Clone, Copy, Debug)]
enum Workspace {
    #[default]
    Scene,
    Script,
    Dialogs,
    Models,
}

impl Workspace {
    const ALL: [Workspace; 4] = [Workspace::Scene, Workspace::Script, Workspace::Dialogs, Workspace::Models];

    fn label(self) -> &'static str {
        match self {
            Workspace::Scene => "🗺 Scene",
            Workspace::Script => "📜 Script",
            Workspace::Dialogs => "💬 Dialogs",
            Workspace::Models => "📦 Models",
        }
    }

    fn tip(self) -> &'static str {
        match self {
            Workspace::Scene => "the scene's map, with every object where the game places it",
            Workspace::Script => "the scene's script: its Lua source, and each object's interaction",
            Workspace::Dialogs => "the scene's dialogues: the messages its script shows",
            Workspace::Models => "the model viewer: a model file's models and motions",
        }
    }
}

#[derive(Serialize, Deserialize, Default, PartialEq, Eq, Clone, Copy)]
enum ContentKind {
    #[default]
    Library,
    Files,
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

/// How the Script workspace shows the script.
#[derive(PartialEq, Clone, Copy)]
enum View {
    /// The whole script: its Lua source.
    Lua,
    /// One object's interaction: its event block, by itself.
    Actors,
    /// The compiled script, word by word (read when first asked for).
    Listing,
}

/// The open scene's script: its Lua source (with its messages), how the Script workspace shows it, and
/// its compiled listing once asked for, with the listing's selection.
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
    dialogues: crate::dialogues::DialogueEditor,
    actors: crate::actor_scripts::ActorView,
}

/// A scene to show: the workspace, and an object to select in it.
#[derive(Clone)]
struct Target {
    stem: String,
    workspace: Workspace,
    object: Option<u32>,
}

/// What waits while the open scene's unsaved changes are saved or discarded.
enum Leave {
    Close,
    Open(Target),
}

/// What a click in the Inspector asks for.
enum Ask {
    Script,
    Dialogs,
    Interaction(u32),
    NewInteraction(u32),
    AddBlock { id: u32, from: u32, flag: Option<(usize, usize)> },
    Message(usize),
    Line(usize),
}

/// A line of the Problems panel and where a click goes.
struct Problem {
    level: Level,
    text: String,
    /// Open this script's Lua at this line.
    lua: Option<(String, Option<usize>)>,
    /// Show this row of the listing.
    row: Option<usize>,
}

enum ContentAction {
    Restore,
    Script,
    Listing,
    Map,
    Play,
}

struct App {
    /// The Project Manager, while it is shown in place of the editor, and whether there is an editor to
    /// go back to (not when the editor has just started); the projects opened before.
    manager: Option<crate::project_manager::Manager>,
    manager_back: bool,
    recent: Vec<PathBuf>,
    settings: Option<crate::settings::SettingsDialog>,
    /// The Export window, while it is open.
    export: Option<crate::export::Export>,
    ui_scale: u16,
    layout: Layout,
    panel_salt: u32,
    /// What the main screen shows.
    workspace: Workspace,
    /// The script of the open scene. One scene is open at a time; its map is in `scene`.
    doc: Option<Box<ScriptDoc>>,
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
    browser: crate::file_browser::Browser,
    library: crate::library::Library,
    /// In the Script workspace, the Hierarchy lists the script's labels instead of the scene's objects.
    script_outline: bool,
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
    /// The scene's unsaved changes wait for a decision before it closes or another opens; the window,
    /// likewise.
    leaving: Option<Leave>,
    /// A script to restore to the disc's version (or to delete, if new), once confirmed.
    restoring: Option<String>,
    quitting: bool,
    may_quit: bool,
    folders_window: bool,
    help_window: bool,
    /// The scene's last status message, already logged.
    scene_status: Option<(bool, String)>,
    /// The Lua text editor on Windows (Monaco), why it is not used, and where the script shown this frame
    /// wants it.
    monaco: Option<crate::monaco::Monaco>,
    monaco_off: Option<String>,
    monaco_slot: Option<egui::Rect>,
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
            view: View::Lua,
            listing: None,
            note: None,
            editor: None,
            selected: None,
            scroll_to: None,
            back: Vec::new(),
            dialogues: Default::default(),
            actors: Default::default(),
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
        let legacy = stored.layout.is_legacy_default();
        let mut app = App {
            manager: None,
            manager_back: false,
            recent: stored.recent.iter().map(|p| tidy(Path::new(p))).collect(),
            settings: None,
            export: None,
            ui_scale: stored.ui_scale.clamp(75, 175),
            layout: if legacy { Layout::default() } else { stored.layout.clone().sane() },
            panel_salt: stored.panel_salt,
            workspace: Workspace::Scene,
            doc: None,
            models: crate::models_view::ModelsState::new(),
            scene: Default::default(),
            root_input: String::new(),
            files: Vec::new(),
            project_input: project.display().to_string(),
            project: Project::new(project),
            entries: Vec::new(),
            content: if legacy { ContentKind::Library } else { stored.content },
            content_filter: String::new(),
            browser: Default::default(),
            library: Default::default(),
            script_outline: false,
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
            leaving: None,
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
        app.scene.project_root=app.project.root.clone();
        if app.project.root.is_dir() {
            crate::project_manager::Manager::opened(&mut app.recent, &app.project.root);
        }
        match located {
            Ok(dir) => app.set_root(dir),
            Err(e) => app.fail(e),
        }
        app.report(Level::Info, format!("project: {}", app.project.root.display()));
        // the scene and the model file open when the editor last closed
        if let Some(file) = &stored.models {
            app.open_model(file);
        }
        if let Some(stem) = &stored.scene {
            app.load(stem);
        }
        if app.has(stored.workspace) {
            app.workspace = stored.workspace;
        }
        app
    }

    fn stored(&self) -> Stored {
        Stored {
            ui_scale: self.ui_scale,
            layout: self.layout.clone(),
            root: (!self.files.is_empty()).then(|| self.root_input.clone()),
            project: Some(self.project.root.display().to_string()),
            recent: self.recent.iter().map(|p| p.display().to_string()).collect(),
            scene: self.current().map(str::to_owned),
            models: (!self.models.file_name().is_empty()).then(|| self.models.file_name().to_string()),
            workspace: self.workspace,
            content: self.content,
            panel_salt: self.panel_salt,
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
        self.browser.reset();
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
        self.library.refresh(&self.project,self.models.root(),&self.entries,self.models.files());
        self.browser.refresh();
    }

    fn entry(&self, stem: &str) -> Option<Entry> {
        self.entries.iter().find(|e| e.stem.eq_ignore_ascii_case(stem)).cloned()
    }

    /// The disc's files folder (the parent of `field/`).
    fn disc_dir(&self) -> Option<PathBuf> {
        self.files.first().and_then(|p| p.parent()?.parent()).map(Path::to_path_buf)
    }

    // ----- the open scene

    /// The scene open: its script's name, else its map's.
    fn current(&self) -> Option<&str> {
        self.doc.as_ref().map(|d| d.stem.as_str()).or(self.scene.scene.as_deref())
    }

    fn is_open(&self, stem: &str) -> bool {
        self.current().is_some_and(|s| s.eq_ignore_ascii_case(stem))
    }

    /// Whether a workspace has something to show.
    fn has(&self, w: Workspace) -> bool {
        match w {
            Workspace::Scene => self.scene.scene.is_some(),
            Workspace::Script | Workspace::Dialogs => self.doc.is_some(),
            Workspace::Models => true,
        }
    }

    fn script(&self) -> Option<&ScriptDoc> {
        self.doc.as_deref()
    }

    fn script_mut(&mut self) -> Option<&mut ScriptDoc> {
        self.doc.as_deref_mut()
    }

    fn editor_mut(&mut self) -> Option<&mut LuaEditor> {
        self.doc.as_deref_mut().and_then(|d| d.editor.as_mut())
    }

    /// Whether `stem` is the script open.
    fn has_script(&self, stem: &str) -> bool {
        self.doc.as_ref().is_some_and(|d| d.stem.eq_ignore_ascii_case(stem))
    }

    fn script_dirty(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.dirty())
    }

    fn any_dirty(&self) -> bool {
        self.script_dirty() || self.scene.unsaved()
    }

    /// How the Script workspace shows the script; a script whose source could not be read is listed.
    fn view(&self) -> Option<View> {
        self.doc.as_ref().map(|d| if d.editor.is_some() { d.view } else { View::Listing })
    }

    /// The open scene, when the port can start in it.
    fn scene_target(&self) -> Option<String> {
        let stem = self.current()?;
        crate::project::scene_of(stem).map(|_| stem.to_owned())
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

    /// Read the script's listing again (after it was compiled), if it was read.
    fn reload_listing(&mut self) {
        let Some(stem) = self.doc.as_ref().filter(|d| d.listing.is_some() || d.note.is_some()).map(|d| d.stem.clone()) else { return };
        let listing = self.load_listing(&stem);
        if let Some(d) = &mut self.doc {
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

    /// Open scene `stem` in place of the one open: its script (the project's source, else the disc's
    /// script decompiled) and its map. False when there is neither.
    fn load(&mut self, stem: &str) -> bool {
        let entry = self.entry(stem);
        let name = entry.as_ref().map_or_else(|| stem.to_owned(), |e| e.stem.clone());
        let map = self.map_of_script(&name);
        if entry.is_none() && map.is_none() {
            self.fail(format!("no scene or script {stem}"));
            return false;
        }
        let mut doc = None;
        if entry.is_some() {
            let mut d = ScriptDoc::new(name.clone());
            match self.load_editor(&name) {
                Ok(ed) => {
                    if let Some((false, msg)) = &ed.status {
                        self.report(Level::Warn, format!("{}: {msg}", ed.stem));
                    }
                    d.editor = Some(ed);
                }
                Err(e) => {
                    // no source to show: its compiled listing instead
                    self.fail(format!("{name}: {e}"));
                    d.view = View::Listing;
                    match self.load_listing(&name) {
                        Ok(l) => {
                            d.scroll_to = Some(0);
                            d.listing = Some(l);
                        }
                        Err(e) => d.note = Some(e),
                    }
                }
            }
            doc = Some(Box::new(d));
        }
        self.scene.clear();
        self.scene_status = None;
        if let Some(map) = map {
            let text = doc.as_ref().and_then(|d| d.editor.as_ref()).map(|e| e.text.clone()).unwrap_or_default();
            let edits = self.project.map_edits(&map).unwrap_or_default();
            self.scene.open(&name, &map, crate::script_help::object_blocks(&text), edits);
            if self.scene.scene.is_none() {
                let e = self.scene.error.clone().unwrap_or_else(|| format!("could not open the map of {name}"));
                self.fail(e);
                if doc.is_none() {
                    return false;
                }
            }
        }
        self.doc = doc;
        self.workspace = if self.scene.scene.is_some() { Workspace::Scene } else { Workspace::Script };
        true
    }

    /// Show a scene: open it if another (or none) is open, then its workspace, with its object selected.
    /// When the scene open has unsaved changes it asks first, and the target waits (`leaving`). Whether
    /// the scene is shown now.
    fn go(&mut self, t: Target) -> bool {
        if !self.is_open(&t.stem) {
            if self.any_dirty() {
                self.leaving = Some(Leave::Open(t));
                return false;
            }
            if !self.load(&t.stem) {
                return false;
            }
        }
        self.workspace = if self.has(t.workspace) {
            t.workspace
        } else if self.doc.is_some() {
            Workspace::Script
        } else {
            Workspace::Scene
        };
        if let Some(id) = t.object
            && self.scene.scene.is_some()
            && self.scene.select_id(id)
        {
            self.script_outline = false;
            self.layout.open(Panel::Outliner);
        }
        true
    }

    /// Open scene `stem` on its map, with `object` selected.
    fn open_scene(&mut self, stem: &str, object: Option<u32>) -> bool {
        self.go(Target { stem: stem.to_owned(), workspace: Workspace::Scene, object })
    }

    /// Open scene `stem` on its script.
    fn open_script(&mut self, stem: &str) -> bool {
        let shown = self.go(Target { stem: stem.to_owned(), workspace: Workspace::Script, object: None });
        if shown {
            self.show_script();
        }
        shown
    }

    /// The Script workspace, on the whole script.
    fn show_script(&mut self) {
        if let Some(d) = &mut self.doc {
            if d.editor.is_some() {
                d.view = View::Lua;
            }
            self.workspace = Workspace::Script;
        }
    }

    /// The Script workspace, on a line of the whole script.
    fn show_line(&mut self, line: usize) {
        if let Some(ed) = self.editor_mut() {
            ed.goto_line = Some(line);
        }
        self.show_script();
    }

    /// The Script workspace, on the interaction of object `id`; the object is selected, when the map has it.
    fn show_interaction(&mut self, id: u32) {
        let Some(d) = &mut self.doc else { return };
        if d.editor.is_none() {
            return;
        }
        d.actors.selected = Some(id);
        d.view = View::Actors;
        self.workspace = Workspace::Script;
        self.scene.select_quietly(id);
    }

    /// The Script workspace, on the compiled listing, read now if it was not.
    fn show_listing(&mut self) {
        let Some(stem) = self.doc.as_ref().map(|d| d.stem.clone()) else { return };
        let listing = self.doc.as_ref().is_some_and(|d| d.listing.is_none()).then(|| self.load_listing(&stem));
        if let Some(d) = &mut self.doc {
            match listing {
                Some(Ok(l)) => {
                    d.listing = Some(l);
                    d.note = None;
                    d.scroll_to = Some(0);
                }
                Some(Err(e)) => d.note = Some(e),
                None => {}
            }
            d.view = View::Listing;
        }
        self.workspace = Workspace::Script;
    }

    /// The Dialogs workspace, on message `k` of the script.
    fn show_message(&mut self, k: usize) {
        let Some(d) = self.doc.as_deref_mut() else { return };
        if let Some(m) = d.editor.as_ref().and_then(|ed| ed.texts.messages.get(k)) {
            d.dialogues.select(&m.id);
        }
        self.workspace = Workspace::Dialogs;
    }

    /// `--open`: a scene's script (its Lua with `edit`, else its listing, at word `goto`) or a model file.
    fn open_named(&mut self, name: &str, edit: bool, goto: Option<usize>) {
        let path = Path::new(name);
        let relative = path.strip_prefix(&self.project.root).unwrap_or(path);
        if relative.starts_with("scripts/field") && relative.extension().is_some_and(|e| e == "lua") {
            self.open_resource(crate::file_browser::Source::Project, relative);
            return;
        }
        if name.to_ascii_lowercase().ends_with(".mld") {
            self.open_model(name);
            return;
        }
        let file = Path::new(name).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let stem = file.rsplit_once('.').map_or(file.as_str(), |p| p.0).to_string();
        if !self.open_script(&stem) {
            return;
        }
        if !edit {
            self.show_listing();
            if let Some(d) = self.script_mut()
                && let Some(row) = goto.and_then(|w| d.listing.as_ref()?.listing.row_of.get(&w).copied())
            {
                d.go(row);
            }
        }
    }

    fn open_model(&mut self, name: &str) {
        let Ok(root) = paths::locate(Some(Path::new(self.root_input.trim()))) else { return };
        self.models.open_named(&root, name);
        self.show_models();
    }

    fn show_models(&mut self) {
        self.workspace = Workspace::Models;
    }

    /// Close the scene; unsaved changes ask first unless `force`.
    fn close(&mut self, force: bool) {
        if !force && self.any_dirty() {
            self.leaving = Some(Leave::Close);
            return;
        }
        self.doc = None;
        self.scene.clear();
        self.scene_status = None;
    }

    // ----- saving, building, playing

    /// Save the script's Lua and messages and compile it. Returns false when it could not be saved.
    fn save_script(&mut self) -> bool {
        let Some(d) = &mut self.doc else { return false };
        let Some(ed) = &mut d.editor else { return true };
        let stem = ed.stem.clone();
        let original = Some((ed.origin, ed.saved.as_str(), &ed.saved_texts));
        match self.project.save_checked(&stem, &ed.text, &ed.texts, original) {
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
                if self.scene.scene.as_deref() == Some(&stem) {
                    self.scene.blocks = crate::script_help::object_blocks(&ed.text);
                }
                self.report(if ok { Level::Done } else { Level::Error }, format!("{stem}: {msg}"));
                self.refresh();
                self.reload_listing();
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

    /// Save what changed in the scene: its script (compiled too) and its map.
    fn save_all(&mut self) {
        if self.script_dirty() {
            self.save_script();
        }
        if self.scene.unsaved() {
            self.save_scene();
        }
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
            self.fail("open a scene (meNNNx) to play it");
            return;
        };
        if let Err(e) = self.play_ready(&stem) {
            self.fail(e);
            return;
        }
        self.stop_play();
        self.save_all();
        if self.any_dirty() || !self.compile() {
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

    /// Open the Export window with the project's choices (`export.rs`).
    fn show_export(&mut self) {
        match crate::export::Export::new(&self.project.root, &self.entries) {
            Ok(export) => self.export = Some(export),
            Err(e) => self.fail(e),
        }
    }

    /// The Export window, and what it asks: an export starts as Play does, with the unsaved changes saved
    /// and the project compiled.
    fn export_window(&mut self, ctx: &egui::Context) {
        let dirty = self.any_dirty();
        let Some(export) = self.export.as_mut() else { return };
        let was_running = export.running();
        let request = export.show(ctx, dirty);
        if was_running && !export.running() {
            match export.outcome.clone() {
                Some(Ok(summary)) => self.report(Level::Done, summary),
                Some(Err(why)) => self.report(Level::Error, format!("export: {why}")),
                None => {}
            }
        }
        match request {
            Some(crate::export::Request::Close) => {
                // the choices are the project's: kept for the next time
                let kept = self.export.take().map(|export| export.settings.save(&self.project.root));
                if let Some(Err(e)) = kept {
                    self.fail(e);
                }
            }
            Some(crate::export::Request::Start { run }) => {
                self.save_all();
                let built = !self.any_dirty() && self.compile();
                let disc = self.disc_dir();
                let Some(export) = self.export.as_mut() else { return };
                match disc {
                    Some(disc) if built => export.start(&self.project.root, &disc, run),
                    Some(_) => export.fail("The project does not save or compile: see Output."),
                    None => export.fail("No disc is loaded."),
                }
            }
            None => {}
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

    /// Add to the scene's script an event block for a new object, a copy of another's, and save it.
    fn add_object_block(&mut self, id: u32, from: u32, flag: Option<(usize, usize)>) -> Result<String, String> {
        let stem = self.scene.scene.clone().ok_or("no scene open")?;
        let entry = self.entry(&stem).ok_or_else(|| format!("no script {stem}"))?;
        let open = self.has_script(&stem);
        let ed = self.doc.as_ref().filter(|_| open).and_then(|d| d.editor.as_ref());
        let (text, texts) = match ed {
            Some(ed) => (ed.text.clone(), ed.texts.clone()),
            None => self.project.source_and_texts(&entry)?,
        };
        let (origin, saved_text, saved_texts) = match ed {
            Some(ed) => (ed.origin, ed.saved.clone(), ed.saved_texts.clone()),
            None => (entry.origin, text.clone(), texts.clone()),
        };
        let updated = crate::script_help::copy_object_block(&text, from, id, flag)?;
        let saved = self.project.save_checked(&entry.stem, &updated, &texts, Some((origin, saved_text.as_str(), &saved_texts)))?;
        self.refresh();
        self.scene.blocks = crate::script_help::object_blocks(&updated);
        if open {
            let ed = self.load_editor(&stem);
            if let (Some(d), Ok(ed)) = (&mut self.doc, ed) {
                d.editor = Some(ed);
            }
            self.reload_listing();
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
    /// unsaved changes of the open script dropped.
    fn restore(&mut self, stem: &str) {
        let open = self.has_script(stem);
        match (self.entry(stem).map(|e| e.origin), open) {
            (Some(Origin::Disc), true) => {
                if let Some(ed) = self.editor_mut() {
                    ed.text = ed.saved.clone();
                    ed.texts = ed.saved_texts.clone();
                    ed.status = None;
                }
                self.report(Level::Info, format!("{stem}: the unsaved changes were discarded"));
            }
            (Some(_), true) => self.remove(),
            (Some(Origin::Disc), false) | (None, _) => {}
            (Some(origin), false) => {
                if let Err(e) = self.project.remove(stem) {
                    self.fail(e);
                }
                self.refresh();
                let what = if origin == Origin::New { "deleted from the project" } else { "restored to the disc's script" };
                self.report(Level::Info, format!("{stem}: {what}"));
            }
        }
    }

    /// Remove the open script from the project: the disc's version shows again, and a new script closes.
    fn remove(&mut self) {
        let Some(stem) = self.doc.as_ref().map(|d| d.stem.clone()) else { return };
        if let Err(e) = self.project.remove(&stem) {
            self.fail(e);
        }
        self.refresh();
        if self.entry(&stem).is_some() {
            self.report(Level::Info, format!("{stem}: reverted to the disc's script"));
            let ed = self.load_editor(&stem).ok();
            if let Some(ed) = &ed
                && self.scene.scene.as_deref() == Some(stem.as_str())
            {
                self.scene.blocks = crate::script_help::object_blocks(&ed.text);
            }
            if let Some(d) = &mut self.doc {
                d.editor = ed;
            }
            self.reload_listing();
        } else {
            self.report(Level::Info, format!("{stem}: deleted from the project"));
            self.close(true);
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
                self.open_script(stem);
            }
            Err(e) => self.fail(e),
        }
    }

    fn set_project(&mut self) {
        if self.any_dirty() {
            self.fail("save or close the scene with unsaved changes before changing the project");
            return;
        }
        self.browser.reset();
        self.library = Default::default();
        self.doc = None;
        self.scene.clear();
        self.project = Project::new(tidy(Path::new(self.project_input.trim())));
        self.project_input = self.project.root.display().to_string();
        self.scene.project_root = self.project.root.clone();
        crate::project_manager::Manager::opened(&mut self.recent, &self.project.root);
        self.refresh();
        self.report(Level::Info, format!("project: {}", self.project.root.display()));
    }

    /// Show the Project Manager in place of the editor; `back`: there is an editor to go back to.
    fn show_manager(&mut self, back: bool) {
        self.manager = Some(crate::project_manager::Manager::new(self.recent.clone(), &self.project.root));
        self.manager_back = back;
    }

    /// The Project Manager, and what it asked for.
    fn manager_screen(&mut self, ui: &mut egui::Ui) {
        use crate::project_manager::{Action, Status};
        let Some(mut m) = self.manager.take() else { return };
        let action = {
            let disc = (!self.files.is_empty()).then(|| (self.root_input.as_str(), self.files.len()));
            m.ui(ui, &Status { disc, current: &self.project.root, can_close: self.manager_back })
        };
        self.recent.clone_from(&m.recent);
        match action {
            Some(Action::Close) => return,
            Some(Action::Root(dir)) => match paths::locate(Some(&dir)) {
                Ok(files) => {
                    m.error = None;
                    self.set_root(files);
                }
                Err(e) => m.error = Some(e),
            },
            Some(Action::Open(path)) => {
                let path = tidy(&path);
                if path == self.project.root {
                    crate::project_manager::Manager::opened(&mut self.recent, &path);
                    return;
                }
                if self.any_dirty() {
                    m.error = Some("the open scene has unsaved changes: go back to the editor and save or close it first".into());
                } else {
                    self.project_input = path.display().to_string();
                    self.set_project();
                    return;
                }
            }
            None => {}
        }
        self.manager = Some(m);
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
        let status = self.doc.as_ref().and_then(|d| d.editor.as_ref().map(|ed| (d.stem.as_str(), ed)));
        for e in self.entries.iter().filter(|e| e.stale) {
            let open = status.filter(|(stem, _)| stem.eq_ignore_ascii_case(&e.stem)).and_then(|(_, ed)| ed.status.clone());
            let text = match open {
                Some((false, msg)) => format!("{}: {msg}", e.stem),
                _ => format!("{}.lua does not compile; the .sct, if any, is the last version that compiled", e.stem),
            };
            out.push(Problem { level: Level::Error, text, lua: Some((e.stem.clone(), None)), row: None });
        }
        if let Some((stem, ed)) = status
            && let Some((false, msg)) = &ed.status
            && !self.entries.iter().any(|e| e.stale && e.stem.eq_ignore_ascii_case(stem))
        {
            out.push(Problem { level: Level::Error, text: format!("{stem}: {msg}"), lua: Some((stem.to_owned(), ed.goto_line)), row: None });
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

    /// The bar at the top, as Godot has it: the menus at the left, the main screen's workspaces in the
    /// middle, and Save, Compile, Play and Stop at the right.
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        use egui::UiBuilder;
        let mut menus_end = 0.0;
        let bar = egui::MenuBar::new().ui(ui, |ui| {
            ui.set_min_height(28.0);
            menus_end = self.menus(ui);
        });
        let row = bar.response.rect;
        let builder = UiBuilder::new().id_salt("bar-tools").max_rect(row).layout(egui::Layout::right_to_left(egui::Align::Center));
        let mut tools = ui.new_child(builder);
        self.run_tools(&mut tools);
        let tools_start = tools.min_rect().left();
        let width = Workspace::ALL.len() as f32 * (WORKSPACE_BUTTON.x + 2.0) + 2.0;
        let left = (row.center().x - width / 2.0).min(tools_start - 12.0 - width).max(menus_end + 12.0);
        let area = egui::Rect::from_min_size(egui::pos2(left, row.center().y - 13.0), egui::vec2(width, 26.0));
        ui.painter().rect_filled(area, 5.0, theme::FIELD);
        let builder = UiBuilder::new().id_salt("bar-workspaces").max_rect(area.shrink(2.0)).layout(egui::Layout::left_to_right(egui::Align::Center));
        let mut switcher = ui.new_child(builder);
        switcher.spacing_mut().item_spacing.x = 2.0;
        for (k, w) in Workspace::ALL.into_iter().enumerate() {
            let enabled = self.has(w);
            let tip = format!("{} ({}{})", w.tip(), if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" }, k + 1);
            let resp = workspace_button(&mut switcher, w.label(), self.workspace == w, enabled);
            let resp = if enabled { resp.on_hover_text(tip) } else { resp.on_hover_text("open a scene first: double-click one in the Library") };
            if resp.clicked() && enabled {
                self.workspace = w;
            }
        }
    }

    /// The menus; where they end.
    fn menus(&mut self, ui: &mut egui::Ui) -> f32 {
        let scene = self.workspace == Workspace::Scene && self.scene.scene.is_some();
        let lua = self.workspace == Workspace::Script && self.view() == Some(View::Lua);
        let listing = self.workspace == Workspace::Script && self.view() == Some(View::Listing);
        ui.menu_button("File", |ui| {
            if ui.button("➕ New script…").clicked() {
                self.new_script();
                ui.close();
            }
            ui.separator();
            if ui.add_enabled(self.any_dirty(), egui::Button::new("💾 Save").shortcut_text("Ctrl+S")).clicked() {
                self.save_all();
                ui.close();
            }
            if ui.add_enabled(self.current().is_some(), egui::Button::new("Close the scene").shortcut_text("Ctrl+W")).clicked() {
                self.close(false);
                ui.close();
            }
            ui.separator();
            if ui.button("📁 Disc and project folders…").clicked() {
                self.folders_window = true;
                ui.close();
            }
            if ui.button("Show the project folder").clicked() {
                let _ = std::fs::create_dir_all(&self.project.root);
                let _ = std::process::Command::new(if cfg!(windows) { "explorer" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" }).arg(&self.project.root).spawn();
                ui.close();
            }
            ui.separator();
            if ui.button("Quit").clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                ui.close();
            }
        });
        ui.menu_button("Project", |ui| {
            if ui.button("Project Manager…").on_hover_text("the list of projects: open another, or make a new one").clicked() {
                self.show_manager(true);
                ui.close();
            }
            ui.separator();
            if ui.button("Project Settings…").clicked() {
                match crate::settings::SettingsDialog::project(&self.project.root) {
                    Ok(dialog) => self.settings = Some(dialog),
                    Err(e) => self.fail(e),
                }
                ui.close();
            }
            ui.separator();
            if ui.button("📦 Export…").on_hover_text("the project as a folder to run in a browser: the scenes you choose and only the disc files they read").clicked() {
                self.show_export();
                ui.close();
            }
        });
        ui.menu_button("Edit", |ui| {
            if scene {
                for (redo, verb, shortcut) in [(false, "Undo", "Z"), (true, "Redo", "Shift+Z")] {
                    let label = self.scene.history_label(redo);
                    let button = egui::Button::new(label.map_or_else(|| verb.to_owned(), |edit| format!("{verb} {edit}")))
                        .shortcut_text(format!("{}{shortcut}", if cfg!(target_os="macos") { "⌘" } else { "Ctrl+" }));
                    if ui.add_enabled(label.is_some(), button).clicked() {
                        self.scene.step_history(redo);
                        ui.close();
                    }
                }
                ui.separator();
            }
            if ui.add_enabled(lua, egui::Button::new("🔍 Find…").shortcut_text("Ctrl+F")).clicked() {
                if self.monaco_slot.is_some()
                    && let Some(m) = &mut self.monaco
                {
                    m.send(&serde_json::json!({ "t": "action", "id": "actions.find" }));
                } else if let Some(ed) = self.editor_mut() {
                    ed.open_find();
                }
                ui.close();
            }
            let back = listing && self.script().is_some_and(|d| !d.back.is_empty());
            if ui.add_enabled(back, egui::Button::new("◀ Back").shortcut_text("Alt+←")).clicked() {
                self.listing_back();
                ui.close();
            }
        });
        ui.menu_button("Editor", |ui| {
            if ui.button("Editor Settings…").clicked() {
                self.settings = Some(crate::settings::SettingsDialog::Editor(crate::settings::EditorOptions {
                    zoom: (ui.ctx().zoom_factor() * 100.).round().clamp(75., 175.) as u16,
                }));
                ui.close();
            }
        });
        ui.menu_button("View", |ui| {
            ui.label(RichText::new("Main screen").small().color(theme::TEXT_DIM));
            for (k, w) in Workspace::ALL.into_iter().enumerate() {
                let button = egui::Button::selectable(self.workspace == w, w.label()).shortcut_text(format!("Ctrl+{}", k + 1));
                if ui.add_enabled(self.has(w), button).clicked() {
                    self.workspace = w;
                    ui.close();
                }
            }
            if ui.add_enabled(self.doc.is_some(), egui::Button::selectable(listing, "📄 The script's compiled listing")).clicked() {
                if listing { self.show_script() } else { self.show_listing() }
                ui.close();
            }
            ui.separator();
            ui.label(RichText::new("Panels").small().color(theme::TEXT_DIM));
            for p in Panel::ALL {
                let mut shown = self.layout.where_is(p).is_some();
                if ui.checkbox(&mut shown, format!("{} {}", p.icon(), p.title())).changed() {
                    self.layout.toggle(p);
                }
            }
            ui.separator();
            if ui.button("Reset layout").clicked() {
                self.layout = Layout::default();
                self.content = ContentKind::Library;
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
        let help = ui.menu_button("Help", |ui| {
            if ui.button("Keys and mouse…").clicked() {
                self.help_window = true;
                ui.close();
            }
        });
        help.response.rect.right()
    }

    /// The right end of the top bar, from the right: Stop, Play, Compile, Save.
    fn run_tools(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.x = 4.0;
        let stop = egui::Button::new(RichText::new("■").color(if self.play.is_some() { Color32::WHITE } else { theme::TEXT_DIM }))
            .fill(if self.play.is_some() { Color32::from_rgb(150, 50, 50) } else { theme::WIDGET })
            .min_size(egui::vec2(28.0, 24.0));
        if ui.add_enabled(self.play.is_some(), stop).on_hover_text("stop: close the port's window (Shift+F5)").clicked() {
            self.stop_play();
        }
        let target = self.scene_target();
        let ready = match &target {
            Some(s) => self.play_ready(s),
            None => Err("open a scene (meNNNx) to play it".to_string()),
        };
        let tip = match &ready {
            Ok(()) => format!(
                "start the PC port straight in {} (F5); unsaved changes are saved and the project compiled first",
                target.clone().unwrap_or_default()
            ),
            Err(e) => e.clone(),
        };
        let play = egui::Button::new(RichText::new("▶  Play").strong().color(Color32::WHITE)).fill(theme::GREEN).min_size(egui::vec2(76.0, 24.0));
        if ui.add_enabled(ready.is_ok(), play).on_hover_text(&tip).on_disabled_hover_text(&tip).clicked() {
            self.play();
        }
        ui.separator();
        let tool = |ui: &mut egui::Ui, enabled: bool, text: &str, tip: &str| -> bool {
            ui.add_enabled(enabled, egui::Button::new(text).min_size(egui::vec2(0.0, 24.0))).on_hover_text(tip).on_disabled_hover_text(tip).clicked()
        };
        if tool(ui, !self.files.is_empty(), "🔨", "compile the project's scripts and write its changed maps") {
            self.compile();
        }
        if tool(ui, self.any_dirty(), "💾 Save", "save the scene: its script (compiled too) and its map (Ctrl+S)") {
            self.save_all();
        }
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
            if ui.button("Import PNG…").clicked() {
                self.library_action(crate::library::Action::Import);
            }
            let add = egui::Button::new(RichText::new("➕ Add").color(Color32::WHITE)).fill(theme::GREEN);
            if ui.add(add).on_hover_text("a new script in the project").clicked() {
                self.new_script();
            }
            egui::ComboBox::from_id_salt("resource-view")
                .selected_text(match self.content {
                    ContentKind::Library => "Catalog",
                    ContentKind::Files => "Folders",
                    ContentKind::Scripts => "Scripts",
                    ContentKind::Models => "Models",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.content, ContentKind::Library, "Catalog");
                    ui.selectable_value(&mut self.content, ContentKind::Files, "Folders");
                    ui.selectable_value(&mut self.content, ContentKind::Scripts, "Scripts");
                    ui.selectable_value(&mut self.content, ContentKind::Models, "Models");
                });
        });
        ui.add(egui::TextEdit::singleline(&mut self.content_filter).hint_text("🔍 search").desired_width(f32::INFINITY));
        if self.files.is_empty() {
            self.no_disc_ui(ui);
        }
        if self.new_name.is_some() {
            self.new_script_form(ui);
        }
        match self.content {
            ContentKind::Library => {
                if let Some(action) = self.library.ui(ui, &self.project.root, &self.content_filter) {
                    self.library_action(action);
                }
            }
            ContentKind::Files => {
                let disc = self.disc_dir();
                if let Some((source, path)) = self.browser.ui(ui, &self.project.root, disc.as_deref(), &self.content_filter) {
                    self.open_resource(source, &path);
                }
            }
            ContentKind::Scripts => self.content_scripts(ui),
            ContentKind::Models => self.content_models(ui),
        }
    }

    fn import_png(&mut self, path: &Path) {
        let result = crate::assets::import(&self.project.root, path);
        match result {
            Ok(id) => {
                self.content = ContentKind::Library;
                self.layout.open(Panel::Content);
                self.content_filter.clear();
                self.refresh();
                if let Err(e) = self.library.imported(&id, &self.project.root) {
                    self.fail(e);
                } else {
                    self.report(Level::Done, format!("Imported {}", path.display()));
                }
            }
            Err(e) => self.fail(e),
        }
    }

    fn library_action(&mut self, action: crate::library::Action) {
        use crate::library::{Action, Kind};
        match action {
            Action::Import => {
                if let Some(paths) = rfd::FileDialog::new().add_filter("PNG textures", &["png"]).pick_files() {
                    for path in paths {
                        self.import_png(&path);
                    }
                }
            }
            Action::Reimport(id) => {
                let Some((_, a)) = self.library.assets.iter().find(|(k, _)| *k == id) else { return };
                let source = if a.source.is_file() {
                    Some(a.source.clone())
                } else {
                    rfd::FileDialog::new().add_filter("Locate the source PNG", &["png"]).pick_file()
                };
                let Some(source) = source else { return };
                let result = crate::assets::reimport(&self.project.root, &id, &source);
                if let Err(e) = result {
                    self.fail(e);
                    return;
                }
                if self.scene.scene.is_some()
                    && let Err(e) = self.scene.reload_asset(&id)
                {
                    self.fail(e);
                    return;
                }
                self.refresh();
                self.report(Level::Done, format!("Reimported {}", source.display()));
            }
            Action::Open(Kind::Scene, stem) => {
                self.open_scene(&stem, None);
            }
            Action::Open(Kind::Script, stem) => {
                self.open_script(&stem);
            }
            Action::Open(Kind::Model, name) => {
                self.models.open_path(&self.models.root().join(name));
                self.show_models();
            }
            Action::Open(Kind::Texture | Kind::Audio, _) => {}
            Action::Error(e) => self.fail(e),
        }
    }

    /// Open a file chosen in the Library's folders: a scene by its map, its script, its dialogues or an
    /// actor's file; a model file.
    fn open_resource(&mut self, source: crate::file_browser::Source, path: &Path) {
        use crate::file_browser::Source;
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return };
        let name = name.to_ascii_lowercase();
        let parent = path.parent().unwrap_or(Path::new(""));
        match source {
            Source::Disc if parent == Path::new("field") && name.ends_with(".sct") => {
                self.open_script(name.trim_end_matches(".sct"));
            }
            Source::Disc if name.ends_with(".mld") => {
                if parent == Path::new("field")
                    && let Some(map) = name.strip_prefix('a').and_then(|s| s.strip_suffix(".mld"))
                {
                    let stem = format!("me{map}");
                    if crate::project::scene_of(&stem).is_some() && self.entry(&stem).is_some() {
                        self.open_scene(&stem, None);
                        return;
                    }
                }
                self.models.open_path(&self.models.root().join(path));
                self.show_models();
            }
            Source::Project if path.starts_with("scripts/field") && name.ends_with(".lua") && parent != Path::new("scripts/field") => {
                let Some(stem) = path.strip_prefix("scripts/field").ok().and_then(|p| p.iter().next())
                    .and_then(|p| p.to_str()).and_then(|name| name.strip_suffix(".actors")) else { return };
                let paths = match crate::actor_scripts::files(&self.project.actors_dir(stem)) {
                    Ok(paths) => paths,
                    Err(e) => { self.fail(e); return; }
                };
                if let Some((id,_)) = paths.into_iter().find(|(_,p)| *p == self.project.root.join(path))
                    && self.open_script(stem)
                {
                    self.show_interaction(id);
                }
            }
            Source::Project if parent == Path::new("scripts/field") => {
                if let Some(stem) = name.strip_suffix(".lua") {
                    self.open_script(stem);
                } else if let Some(stem) = name.strip_suffix(".texts.json")
                    && self.open_script(stem)
                {
                    self.show_message(0);
                }
            }
            Source::Project if parent == Path::new("build/field") && name.ends_with(".sct") => {
                let stem = name.trim_end_matches(".sct");
                if self.entry(stem).is_some() && self.open_script(stem) {
                    self.show_listing();
                }
            }
            Source::Project if parent == Path::new("maps") => {
                if let Some(map) = name.strip_prefix('a').and_then(|s| s.strip_suffix(".txt")) {
                    let stem = format!("me{map}");
                    if self.entry(&stem).is_some() {
                        self.open_scene(&stem, None);
                    }
                }
            }
            _ => {}
        }
    }

    fn content_scripts(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("● changed   + new   ⚠ does not compile   double-click: open").color(theme::TEXT_DIM).small());
        let filter = self.content_filter.to_ascii_lowercase();
        let shown: Vec<&Entry> =
            self.entries.iter().filter(|e| filter.is_empty() || e.stem.to_ascii_lowercase().contains(&filter)).collect();
        let current = self.current().map(str::to_owned);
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
                let scene = crate::project::scene_of(&e.stem).is_some();
                if resp.double_clicked() {
                    chosen = Some((e.stem.clone(), if scene { ContentAction::Map } else { ContentAction::Script }));
                }
                let restorable = e.origin != Origin::Disc;
                resp.context_menu(|ui| {
                    if scene && ui.button("🗺 Open the scene").clicked() {
                        chosen = Some((e.stem.clone(), ContentAction::Map));
                    }
                    if ui.button("📜 Open its script").clicked() {
                        chosen = Some((e.stem.clone(), ContentAction::Script));
                    }
                    if ui.button("📄 Open its compiled listing").clicked() {
                        chosen = Some((e.stem.clone(), ContentAction::Listing));
                    }
                    if scene && ui.button("▶ Play").clicked() {
                        chosen = Some((e.stem.clone(), ContentAction::Play));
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
                ContentAction::Script => {
                    self.open_script(&stem);
                }
                ContentAction::Listing => {
                    if self.open_script(&stem) {
                        self.show_listing();
                    }
                }
                ContentAction::Map => {
                    self.open_scene(&stem, None);
                }
                ContentAction::Play => {
                    if self.open_scene(&stem, None) {
                        self.play();
                    }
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

    /// The Hierarchy: the open scene's objects. In the Script workspace it can list the script's labels
    /// instead, in Dialogs it lists the dialogues, in Models the file's records.
    fn outliner_ui(&mut self, ui: &mut egui::Ui) {
        match (self.workspace, self.view()) {
            (Workspace::Models, _) => return self.models.outliner_ui(ui),
            (Workspace::Dialogs, Some(_)) => {
                if let Some(d) = self.doc.as_deref_mut()
                    && let Some(ed) = &d.editor
                {
                    return d.dialogues.outline(ui, &ed.texts);
                }
            }
            (Workspace::Script, Some(View::Listing)) => return self.listing_outline(ui),
            (Workspace::Script, Some(View::Lua)) => {
                if self.scene.scene.is_none() {
                    return self.lua_outline(ui);
                }
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.script_outline, false, "Objects");
                    ui.selectable_value(&mut self.script_outline, true, "Labels");
                });
                if self.script_outline {
                    return self.lua_outline(ui);
                }
            }
            _ => {}
        }
        if self.scene.scene.is_none() {
            ui.label(RichText::new("Open a scene: its objects show here.").color(theme::TEXT_DIM));
            return;
        }
        let before = self.scene.selected;
        let asked = self.scene.outliner_ui(ui);
        // an object picked while an interaction is edited: its interaction, else the whole script
        if self.scene.selected != before
            && self.workspace == Workspace::Script
            && self.view() == Some(View::Actors)
            && let Some(id) = self.scene.selected.and_then(|i| self.scene.objects.get(i)).map(|o| o.id)
            && let Some(d) = self.doc.as_deref_mut()
            && let Some(ed) = &d.editor
        {
            if d.actors.has(&ed.text, id) {
                d.actors.selected = Some(id);
            } else {
                d.view = View::Lua;
            }
        }
        match asked {
            Some(Outline::Script) => self.show_script(),
            Some(Outline::Interaction(id)) => self.show_interaction(id),
            None => {}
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

    /// The Inspector: what is selected. In a scene that is an object (or, with none selected, the scene
    /// itself), whatever the workspace; in Dialogs the message, in a listing the instruction, in Models the
    /// model's parts.
    fn details_ui(&mut self, ui: &mut egui::Ui) {
        match (self.workspace, self.view()) {
            (Workspace::Models, _) => return self.models.details_ui(ui),
            (Workspace::Dialogs, Some(_)) => {
                let Some(d) = self.doc.as_deref_mut() else { return };
                let Some(ed) = &mut d.editor else { return };
                if let Some(line) = d.dialogues.inspector(ui, ed) {
                    self.show_line(line);
                }
                return;
            }
            (Workspace::Script, Some(View::Listing)) => return self.instruction_inspector(ui),
            _ => {}
        }
        if self.current().is_none() {
            return inspector::empty(ui, "Open a scene, then select an object.");
        }
        // while an interaction is edited, its actor is what is selected
        let actor = (self.workspace == Workspace::Script && self.view() == Some(View::Actors))
            .then(|| self.doc.as_ref().and_then(|d| d.actors.selected))
            .flatten();
        if let Some(id) = actor {
            self.scene.select_quietly(id);
        }
        let only_script = actor.filter(|id| !self.scene.objects.iter().any(|o| o.id == *id));
        let mut ask = None;
        if let Some(id) = only_script {
            egui::ScrollArea::vertical().id_salt("actor-details").auto_shrink(false).show(ui, |ui| {
                inspector::header(ui, "👤", &format!("Actor {id}"), "script", "No object with this ID in the map", theme::TEXT_DIM);
                interaction_ui(ui, self.doc.as_deref_mut(), &Subject { id, copy_of: None, flag: None }, &mut ask);
            });
        } else {
            let doc = &mut self.doc;
            let shown = self.scene.inspector_ui(ui, &self.library.assets, &mut |ui, subject| {
                interaction_ui(ui, doc.as_deref_mut(), subject, &mut ask);
            });
            if !shown {
                self.scene_inspector(ui, &mut ask);
            }
        }
        match ask {
            Some(Ask::Script) => self.show_script(),
            Some(Ask::Dialogs) => self.workspace = Workspace::Dialogs,
            Some(Ask::Interaction(id)) => self.show_interaction(id),
            Some(Ask::NewInteraction(id)) => {
                let result = self.editor_mut().map(|ed| crate::actor_scripts::new_interaction(&mut ed.text, id));
                match result {
                    Some(Ok(())) => self.show_interaction(id),
                    Some(Err(e)) => self.fail(e),
                    None => {}
                }
            }
            Some(Ask::AddBlock { id, from, flag }) => {
                let result = self.add_object_block(id, from, flag);
                self.scene.status = Some(match result {
                    Ok(m) => (true, m),
                    Err(e) => (false, e),
                });
            }
            Some(Ask::Message(k)) => self.show_message(k),
            Some(Ask::Line(line)) => self.show_line(line),
            None => {}
        }
    }

    /// The Inspector with no object selected: the scene itself. What it is made of, with a way to each
    /// part; its files, folded.
    fn scene_inspector(&self, ui: &mut egui::Ui, ask: &mut Option<Ask>) {
        let Some(stem) = self.current().map(str::to_owned) else { return };
        let entry = self.entry(&stem);
        let is_scene = crate::project::scene_of(&stem).is_some();
        let (note, note_color) = match entry.as_ref().map(|e| e.origin) {
            Some(Origin::Disc) if self.scene.changed_objects() > 0 => ("Map changed in the project", theme::ORANGE),
            Some(Origin::Disc) => ("As on the disc", theme::TEXT_DIM),
            Some(Origin::Modified) => ("Changed in the project", theme::ORANGE),
            Some(Origin::New) => ("New in the project", theme::GREEN),
            None => ("No script", theme::TEXT_DIM),
        };
        egui::ScrollArea::vertical().id_salt("scene-inspector").auto_shrink(false).show(ui, |ui| {
            inspector::header(ui, if is_scene { "🎬" } else { "📜" }, &stem, if is_scene { "Scene" } else { "Script" }, note, note_color);
            inspector::component(ui, "scene", "🎬", "Scene", true, |ui| {
                if is_scene {
                    let map = self.scene.map_name().or_else(|| self.map_of_script(&stem));
                    let map = map.as_deref().map_or("none", |m| m.rsplit('/').next().unwrap_or(m)).to_owned();
                    inspector::info(ui, "Map", &map);
                    if self.scene.scene.is_some() {
                        let changed = self.scene.changed_objects();
                        let objects = match changed {
                            0 => self.scene.objects.len().to_string(),
                            n => format!("{} · {n} changed", self.scene.objects.len()),
                        };
                        inspector::info(ui, "Objects", &objects);
                    }
                }
                if let Some(d) = &self.doc {
                    inspector::row(ui, "Script", d.dirty(), |ui| {
                        if ui.button("📜 Open the script").clicked() {
                            *ask = Some(Ask::Script);
                        }
                    });
                    if let Some(ed) = &d.editor {
                        inspector::row(ui, "Dialogs", false, |ui| {
                            if ui.button(format!("💬 {} messages", ed.texts.messages.len())).clicked() {
                                *ask = Some(Ask::Dialogs);
                            }
                        });
                    }
                }
            });
            if let Some(t) = &self.trace
                && t.is_of(&stem)
            {
                inspector::component(ui, "last-run", "▶", "Last run", true, |ui| {
                    inspector::info(ui, "Instructions", &format!("{} ran", t.ran.len()));
                    inspector::info(ui, "Retrace", &t.frame.to_string());
                });
            }
            if entry.is_some() {
                inspector::component(ui, "files", "📁", "Files", false, |ui| {
                    if let Some(p) = entry.as_ref().and_then(|e| e.disc.clone()) {
                        inspector::info(ui, "On the disc", &p.display().to_string());
                    }
                    let lua = self.project.lua_path(&stem);
                    inspector::info(ui, "Lua source", &if lua.is_file() { lua.display().to_string() } else { "not in the project yet (made on the first save)".into() });
                    let sct = self.project.sct_path(&stem);
                    inspector::info(ui, "Compiled", &if sct.is_file() { sct.display().to_string() } else { "not in the project".into() });
                    inspector::info(ui, "The port reads", &format!("SOAL_SCT_DIR={}", self.project.sct_dir().display()));
                });
            }
            if self.scene.scene.is_some() {
                ui.add_space(6.0);
                inspector::hint(ui, "Select an object in the Hierarchy or in the view to inspect it.");
            }
        });
    }

    /// The Inspector of a listing: the instruction selected. Its text first; how it is encoded, folded.
    fn instruction_inspector(&self, ui: &mut egui::Ui) {
        let Some(d) = self.script() else { return };
        let (Some(doc), Some(i)) = (&d.listing, d.selected) else {
            return inspector::empty(ui, "Click a line of the listing to inspect it.");
        };
        let row = &doc.listing.rows[i];
        let Some(ins) = row.instr.and_then(|s| doc.an.instrs.get(&s)) else {
            if let Some(a) = row.addr {
                inspector::header(ui, "📄", &format!("word {a}"), "Listing", "", theme::TEXT_DIM);
                for l in doc.script.labels.iter().filter(|l| (l.offset / 4) as usize == a) {
                    inspector::info(ui, &format!("label #{}", l.index), &format!("{}  (byte offset {})", l.name, l.offset));
                }
            }
            return;
        };
        let op = &OPS[ins.op];
        let words = &doc.script.words;
        egui::ScrollArea::vertical().id_salt("inspector").auto_shrink(false).show(ui, |ui| {
            inspector::header(ui, "📄", &view::mnemonic(ins.op), "Instruction", &provenance(op), theme::TEXT_DIM);
            if !op.note.is_empty() {
                ui.label(RichText::new(op.note).italics());
            }
            for note in &ins.notes {
                ui.colored_label(color(Style::Problem), format!("⚠ {note}"));
            }
            for o in ins.operands.iter().filter(|o| o.kind == sct::Kind::Ptr) {
                let addr = sct::relative(o.first, words[o.first]);
                if let Some(d) = text::text_block(&doc.an, words, addr) {
                    inspector::component(ui, ("text", o.first), "💬", "Text", true, |ui| {
                        if let Some(s) = &d.speaker {
                            ui.label(RichText::new(s).color(color(Style::Speaker)).strong());
                        }
                        for line in &d.lines {
                            ui.label(RichText::new(line).color(color(Style::Text)));
                        }
                        if !d.markers.is_empty() {
                            ui.label(RichText::new(format!("markers: {}", d.markers.join(" "))).color(color(Style::Dim)));
                        }
                    });
                }
            }
            inspector::component(ui, "instruction", "ℹ", "Details", false, |ui| {
                inspector::info(ui, "Words", &format!("{}..{}", ins.start, ins.end));
                inspector::info(ui, "Opcode", &format!("{}  {}", ins.op, view::mnemonic(ins.op)));
                inspector::info(ui, "Handler", op.handler);
                inspector::info(ui, "Operands", if op.grammar.is_empty() { "-" } else { op.grammar });
                inspector::info(ui, "Continue flag", &op.cont.to_string());
                inspector::info(ui, "Tag", &format!("0x{:04X}", op.tag));
                inspector::info(ui, "Parallel prefix", &ins.parallel.to_string());
                inspector::info(ui, "Main thread", if ins.parallel || op.cont { "continues at once" } else { "waits while this runs" });
                if ins.swapped {
                    inspector::info(ui, "Opcode word", "little-endian (swapped at run time)");
                }
            });
            inspector::component(ui, "raw-words", "", "Raw words", false, |ui| {
                let end = ins.end.min(ins.start + 96);
                for chunk in (ins.start..end).collect::<Vec<_>>().chunks(3) {
                    let line: Vec<String> = chunk.iter().map(|&k| format!("{:08x}", words[k])).collect();
                    ui.label(RichText::new(format!("{:>7}  {}", chunk[0], line.join(" "))).monospace());
                }
                if ins.end > end {
                    ui.label(RichText::new(format!("… {} more words", ins.end - end)).color(color(Style::Dim)));
                }
            });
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
                if self.open_script(&stem)
                    && let Some(ed) = self.editor_mut()
                {
                    ed.goto_line = line.or(ed.goto_line);
                }
            } else if let Some(row) = p.row {
                self.show_listing();
                if let Some(d) = self.script_mut() {
                    d.go(row);
                }
            }
        }
    }

    fn dock_frame() -> egui::Frame {
        egui::Frame::NONE.fill(theme::PANEL).inner_margin(egui::Margin::symmetric(6, 4))
    }

    /// The two sidebars and the bottom dock.
    fn docks(&mut self, ui: &mut egui::Ui) {
        let salt = self.panel_salt;
        for (left, top, bottom, width) in [
            (true, Dock::Left, Dock::LeftLower, 260.0),
            (false, Dock::Right, Dock::RightLower, 320.0),
        ] {
            let upper = self.layout.active(top).is_some();
            let lower = self.layout.active(bottom).is_some();
            if !upper && !lower { continue; }
            let side = if left { egui::Panel::left(("dock-left", salt)) } else { egui::Panel::right(("dock-right", salt)) };
            side.resizable(true).default_size(width).min_size(180.0).frame(egui::Frame::NONE.fill(theme::BORDER)).show(ui, |ui| {
                if upper && lower {
                    let height = ui.available_height() * 0.52;
                    egui::Panel::top(("side-upper", left, salt)).resizable(true).default_size(height).min_size(85.0)
                        .frame(Self::dock_frame()).show(ui, |ui| self.dock_contents(ui, top));
                }
                egui::CentralPanel::default().frame(Self::dock_frame()).show(ui, |ui| {
                    self.dock_contents(ui, if lower { bottom } else { top });
                });
            });
        }
        if self.layout.active(Dock::Bottom).is_some() {
            let panel = egui::Panel::bottom(("dock-bottom", salt)).resizable(true).default_size(240.0).min_size(70.0);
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

    /// The main screen: what is open (the scene, or in Models the model file) and its workspace.
    fn main_screen(&mut self, ui: &mut egui::Ui) {
        let mut close = false;
        egui::Frame::NONE.fill(theme::BASE).inner_margin(egui::Margin { left: 4, right: 4, top: 4, bottom: 0 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 1.0;
                if self.workspace == Workspace::Models {
                    let name = self.models.file_name().rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("Models").to_owned();
                    workspace::tab(ui, ui.scope_id().with("models-tab"), true, RichText::new(format!("📦 {name}")), false);
                } else if let Some(stem) = self.current() {
                    let dot = if self.any_dirty() { " ●" } else { "" };
                    let title = RichText::new(format!("🎬 {stem}{dot}"));
                    let (resp, closed) = workspace::tab(ui, ui.scope_id().with("scene-tab"), true, title, true);
                    resp.on_hover_text("the open scene: its map, its script and its dialogues");
                    close = closed;
                } else {
                    ui.add_space(30.0);
                    ui.allocate_space(egui::vec2(0.0, 26.0));
                }
            });
        });
        let frame = egui::Frame::NONE.fill(theme::DOC).inner_margin(egui::Margin::symmetric(8, 6));
        frame.show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            match self.workspace {
                Workspace::Models => self.models.viewport_ui(ui),
                _ if self.current().is_none() => self.welcome(ui),
                Workspace::Scene => self.scene_screen(ui),
                Workspace::Script => self.script_screen(ui),
                Workspace::Dialogs => self.dialogs_screen(ui),
            }
        });
        if close {
            self.close(false);
        }
    }

    fn welcome(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.25);
            ui.label(RichText::new("Skies of Arcadia Legends editor").size(22.0).color(theme::TEXT_STRONG));
            ui.add_space(8.0);
            if self.files.is_empty() {
                self.no_disc_ui(ui);
                return;
            }
            ui.label(RichText::new("Double-click a scene in the Library to open it: its map, its script and its dialogues.").color(theme::TEXT_DIM));
            ui.label(RichText::new("The buttons at the top switch between them. F5 starts the open scene in the PC port.").color(theme::TEXT_DIM));
            ui.add_space(12.0);
            if ui.button("➕ New script…").clicked() {
                self.new_script();
            }
        });
    }

    /// Shown while no game files are loaded: why, and a way to choose their folder.
    fn no_disc_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("The game's files were not found, so there are no scenes to list.").color(theme::ORANGE));
        ui.label(RichText::new("Extract your disc (the repository's README: dtk disc extract … build/disc-extract), or choose the folder that holds field/.").color(theme::TEXT_DIM));
        ui.add_space(6.0);
        if ui.button("📁 Choose the game files folder…").clicked() {
            self.choose_root();
        }
    }

    /// Ask for the folder of the extracted disc and load it.
    fn choose_root(&mut self) {
        let Some(dir) = rfd::FileDialog::new().set_title("The extracted disc: the folder that holds field/").pick_folder() else { return };
        match paths::locate(Some(&dir)) {
            Ok(d) => self.set_root(d),
            Err(e) => self.fail(e),
        }
    }

    /// The Scene workspace: the map, drawn with every object in place.
    fn scene_screen(&mut self, ui: &mut egui::Ui) {
        if self.scene.scene.is_none() {
            let stem = self.current().unwrap_or_default().to_owned();
            let why = self.scene.error.clone().unwrap_or_else(|| "it is not a scene (meNNNx)".into());
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new(format!("{stem} has no map to show: {why}")).color(theme::TEXT_DIM));
            });
            return;
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(self.scene.selected.is_some(), egui::Button::new("Frame (F)").small()).clicked() {
                self.scene.frame_selected();
            }
            let isolate = egui::Button::selectable(self.scene.isolated(), "Isolate").small();
            if ui.add_enabled(self.scene.selected.is_some(), isolate).on_hover_text("Show only this object; click again to restore the view").clicked() {
                self.scene.toggle_isolation();
            }
            if ui.small_button("⟲ Frame all").clicked() {
                self.scene.reset_view();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let map = self.scene.map_name().unwrap_or_default();
                ui.label(RichText::new(format!("{} · {} objects", map.rsplit('/').next().unwrap_or(&map), self.scene.objects.len())).small().color(theme::TEXT_DIM));
            });
        });
        self.scene.viewport_ui(ui);
    }

    /// The Script workspace: the scene's script as its Lua source, one object's interaction by itself, or
    /// the compiled listing.
    fn script_screen(&mut self, ui: &mut egui::Ui) {
        let Some(d) = self.doc.as_deref() else {
            ui.centered_and_justified(|ui| ui.label(RichText::new("This scene has no script.").color(theme::TEXT_DIM)));
            return;
        };
        let view = self.view().unwrap_or(View::Lua);
        let source = d.editor.is_some();
        let scene = crate::project::scene_of(&d.stem).is_some();
        let can_go_back = !d.back.is_empty();
        let mut switch = None;
        let mut back = false;
        ui.horizontal(|ui| {
            if ui.add_enabled(source, egui::Button::selectable(view == View::Lua, "Scene script")).on_hover_text("the whole script: edit, save and compile").clicked() {
                switch = Some(View::Lua);
            }
            if scene
                && ui.add_enabled(source, egui::Button::selectable(view == View::Actors, "Interactions")).on_hover_text("one object's event block at a time").clicked()
            {
                switch = Some(View::Actors);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::selectable(view == View::Listing, "📄 Compiled").small()).on_hover_text("the compiled script, word by word").clicked() {
                    switch = Some(if view == View::Listing { View::Lua } else { View::Listing });
                }
                if view == View::Listing && can_go_back && ui.small_button("◀ Back").clicked() {
                    back = true;
                }
            });
        });
        if back {
            self.listing_back();
        }
        match switch {
            Some(View::Listing) => self.show_listing(),
            Some(View::Lua) => self.show_script(),
            Some(View::Actors) => {
                if let Some(d) = &mut self.doc {
                    d.view = View::Actors;
                }
            }
            None => {}
        }
        match self.view() {
            Some(View::Actors) => self.actors_ui(ui),
            Some(View::Lua) => {
                let port = if self.play.is_some() { None } else { Some(self.port_end.as_deref().unwrap_or("the port is not running")) };
                let Some(d) = self.doc.as_deref_mut() else { return };
                let Some(ed) = &mut d.editor else { return };
                let action = if self.monaco_off.is_none() && crate::monaco::available() {
                    // the text is Monaco, placed over the rest of the screen after the frame (sync_monaco)
                    let (action, _) = ed.header(ui, self.trace.as_ref(), port);
                    let rect = ui.available_rect_before_wrap();
                    ui.allocate_rect(rect, egui::Sense::hover());
                    self.monaco_slot = Some(rect);
                    action
                } else {
                    ed.ui(ui, self.trace.as_ref(), port)
                };
                self.editor_action(action);
            }
            Some(View::Listing) => {
                let Some(d) = self.doc.as_deref_mut() else { return };
                let (select, jump) = listing(ui, d);
                if let Some(r) = jump {
                    d.go(r);
                } else if let Some(r) = select {
                    d.selected = Some(r);
                }
            }
            None => {}
        }
    }

    /// What the bar above the script's text asked for.
    fn editor_action(&mut self, action: Action) {
        let Some(stem) = self.doc.as_ref().map(|d| d.stem.clone()) else { return };
        match action {
            Action::Save => {
                self.save_script();
                if self.scene.unsaved() {
                    self.save_scene();
                }
            }
            Action::Remove => self.restoring = Some(stem),
            Action::Scene(object) => {
                self.open_scene(&stem, object);
            }
            Action::None => {}
        }
    }

    /// The Script workspace on one interaction: an object's event block, edited by itself.
    fn actors_ui(&mut self, ui: &mut egui::Ui) {
        let Some(d) = self.doc.as_deref_mut() else { return };
        let Some(ed) = &mut d.editor else { return };
        let (header, _) = ed.header(ui, None, None);
        let extract = d.actors.editor(ui, ed);
        if ed.goto_line.is_some() {
            d.view = View::Lua;
        }
        if let Some(id) = extract {
            if let Err(e) = d.actors.index.extract(&mut ed.text, id) {
                self.fail(e);
                return;
            }
            self.save_script();
        } else {
            self.editor_action(header);
        }
    }

    /// The Dialogs workspace: the script's messages as records (`<name>.texts.json`), a list and the one
    /// selected.
    fn dialogs_screen(&mut self, ui: &mut egui::Ui) {
        let port = self.play.is_none().then(|| self.port_end.as_deref().unwrap_or("the port is not running"));
        let inspector_visible = self.layout.where_is(Panel::Details)
            .is_some_and(|dock| self.layout.active(dock) == Some(Panel::Details));
        let Some(d) = self.doc.as_deref_mut() else {
            ui.centered_and_justified(|ui| ui.label(RichText::new("This scene has no script, so no dialogues.").color(theme::TEXT_DIM)));
            return;
        };
        let Some(ed) = &mut d.editor else {
            ui.centered_and_justified(|ui| ui.label(RichText::new("The script's source could not be read; its messages come with it.").color(theme::TEXT_DIM)));
            return;
        };
        let (action, _) = ed.header(ui, self.trace.as_ref(), port);
        let line = d.dialogues.ui(ui, ed, !inspector_visible);
        if let Some(line) = line {
            self.show_line(line);
        }
        self.editor_action(action);
    }

    fn folders(&mut self, ctx: &egui::Context) {
        let mut open = self.folders_window;
        let mut load = false;
        let mut set = false;
        let mut browse = false;
        egui::Window::new("Disc and project").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
            egui::Grid::new("folders").num_columns(3).spacing([8.0, 6.0]).show(ui, |ui| {
                ui.label("Disc files");
                let e = ui.add(egui::TextEdit::singleline(&mut self.root_input).desired_width(420.0));
                load |= e.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.horizontal(|ui| {
                    load |= ui.button("Load").clicked();
                    browse = ui.button("Browse…").clicked();
                });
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
        if browse {
            self.choose_root();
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
                    ("Ctrl+1 … Ctrl+4", "The main screen: Scene, Script, Dialogs, Models"),
                    ("Ctrl+Tab", "The next of them"),
                    ("F5", "Play: the open scene, in the PC port"),
                    ("Shift+F5", "Stop the port"),
                    ("Ctrl+S", "Save the scene: its script (compiled too) and its map"),
                    ("Ctrl+W", "Close the scene"),
                    ("Ctrl+Z, Ctrl+Shift+Z", "In the Scene: undo, redo"),
                    ("F", "In the Scene: frame the selected object"),
                    ("Drag", "In a picture: turn the camera; right drag moves it, the wheel zooms"),
                    ("Ctrl+drag", "In the Scene: move the selected object along the floor"),
                    ("Ctrl+F", "Find in the script"),
                    ("Ctrl+click", "In the script: go to the label"),
                    ("Right click", "In the script on an object's number: show it in the Scene; in the Hierarchy: the object's actions"),
                    ("Alt+←", "Back, in a compiled listing"),
                ] {
                    ui.label(RichText::new(k).monospace().strong());
                    ui.label(what);
                    ui.end_row();
                }
            });
        });
        self.help_window = open;
    }

    /// The dialogs that ask about unsaved changes: before the scene closes or another opens, before the
    /// window closes; and the one that asks before a script is restored or deleted.
    fn unsaved_dialogs(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.may_quit && self.any_dirty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.quitting = true;
        }
        if let Some(stem) = self.restoring.clone() {
            let origin = self.entry(&stem).map(|e| e.origin);
            let unsaved = self.has_script(&stem) && self.script_dirty();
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
        if let Some(leave) = &self.leaving {
            let name = self.current().unwrap_or_default().to_owned();
            let next = match leave {
                Leave::Open(t) => format!("Opening {} closes it: one scene is open at a time.", t.stem),
                Leave::Close => String::new(),
            };
            let mut choice = None;
            egui::Modal::new(egui::Id::unique("leaving")).show(ctx, |ui| {
                ui.set_max_width(460.0);
                ui.label(RichText::new("Unsaved changes").heading());
                ui.label(format!("{name} has changes that are not saved."));
                if !next.is_empty() {
                    ui.label(RichText::new(next).color(theme::TEXT_DIM));
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("💾 Save").clicked() {
                        choice = Some(0);
                    }
                    if ui.button("Discard").clicked() {
                        choice = Some(1);
                    }
                    if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        choice = Some(2);
                    }
                });
            });
            if choice == Some(0) {
                self.save_all();
            }
            match choice {
                // what could not be saved stays open; Output says why
                Some(0) if self.any_dirty() => self.leaving = None,
                Some(0) | Some(1) => {
                    let leave = self.leaving.take();
                    self.close(true);
                    if let Some(Leave::Open(t)) = leave {
                        self.go(t);
                    }
                }
                Some(_) => self.leaving = None,
                None => {}
            }
        }
        if self.quitting {
            let name = self.current().unwrap_or_default().to_owned();
            let mut choice = None;
            egui::Modal::new(egui::Id::unique("quitting")).show(ctx, |ui| {
                ui.label(RichText::new("Unsaved changes").heading());
                ui.label(format!("{name} has changes that are not saved."));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("💾 Save and quit").clicked() {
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
        if self.workspace == Workspace::Scene && self.scene.scene.is_some() && !ctx.output(|o| o.ime.is_some())
            && !egui::Popup::is_any_open(ctx) && !self.folders_window && !self.help_window
            && self.leaving.is_none() && self.restoring.is_none() && !self.quitting
        {
            if ctx.input_mut(|i| i.consume_key(shift_cmd, Key::Z)) {
                self.scene.step_history(true);
            } else if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z)) {
                self.scene.step_history(false);
            }
            if ctx.input_mut(|i| i.modifiers.is_none() && i.consume_key(Modifiers::NONE, Key::F)) {
                self.scene.frame_selected();
            }
        }
        if ctx.input_mut(|i| i.consume_key(shift_cmd, Key::S)) || ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
            self.save_all();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::W)) && self.current().is_some() {
            self.close(false);
        }
        for (key, w) in [Key::Num1, Key::Num2, Key::Num3, Key::Num4].into_iter().zip(Workspace::ALL) {
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, key)) && self.has(w) {
                self.workspace = w;
            }
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Tab)) {
            self.next_workspace();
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

    /// The next workspace that has something to show.
    fn next_workspace(&mut self) {
        let at = Workspace::ALL.iter().position(|w| *w == self.workspace).unwrap_or(0);
        if let Some(w) = (1..=Workspace::ALL.len()).map(|k| Workspace::ALL[(at + k) % Workspace::ALL.len()]).find(|w| self.has(*w)) {
            self.workspace = w;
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
    /// Put Monaco over the script shown (hidden while a menu, dialog or window of egui would be under
    /// it), keep its script, decorations, errors and line in step, and do what it asked.
    fn sync_monaco(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(rect) = self.monaco_slot else {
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
            || self.leaving.is_some()
            || self.restoring.is_some()
            || self.quitting
            || self.settings.is_some()
            || self.folders_window
            || self.help_window;
        let demo = if self.monaco_demo { None } else { std::env::var("SOA_MONACO_DEMO").ok() };
        if demo.as_deref() == Some("trace") {
            // the last run's trace, its main thread's line shown as if it ran
            self.trace = crate::play::read_trace(&crate::play::trace_path());
        }
        let running = self.play.is_some() || demo.as_deref() == Some("trace");
        let trace = self.trace.clone();
        let Some(d) = self.doc.as_deref_mut() else { return };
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
                    if self.has_script(&stem)
                        && let Some(ed) = self.editor_mut()
                    {
                        ed.text = text;
                    }
                }
                FromPage::Ask { id, kind, stem, line, col } => {
                    let text = self.doc.as_ref().filter(|d| d.stem.eq_ignore_ascii_case(&stem))
                        .and_then(|d| d.editor.as_ref()).map(|e| (e.text.clone(), e.texts.clone()));
                    let mut result = serde_json::Value::Null;
                    if let Some((t, texts)) = text {
                        let word = crate::script_help::word_at(&t, crate::monaco::char_index(&t, line, col));
                        match word.as_deref().and_then(|w| texts.messages.iter().position(|m| m.id == w)) {
                            Some(k) if kind == "define" => self.show_message(k),
                            _ => result = answer(&kind, &t, &texts, line, col),
                        }
                    }
                    if let Some(m) = &mut self.monaco {
                        m.send(&serde_json::json!({ "t": "answer", "id": id, "result": result }));
                    }
                }
                FromPage::Key { key, stem } => {
                    let open = stem.as_deref().is_some_and(|s| self.has_script(s));
                    match key.as_str() {
                        "save" if open => {
                            self.save_script();
                        }
                        "save-all" => self.save_all(),
                        "play" => self.play(),
                        "stop" => self.stop_play(),
                        "close" if open => self.close(false),
                        "next" => self.next_workspace(),
                        _ => {}
                    }
                }
                FromPage::Scene { stem, object } => {
                    self.open_scene(&stem, object);
                }
                FromPage::Focus { stem } => {
                    if self.has_script(&stem) {
                        self.workspace = Workspace::Script;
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

/// The Inspector's Interaction component of an object (or of an actor only the script knows): the way to
/// its event block in the scene's script, the dialogue it shows and what refers to it; or, when the
/// script has no block for it, the ways to add one.
fn interaction_ui(ui: &mut egui::Ui, doc: Option<&mut ScriptDoc>, subject: &Subject, ask: &mut Option<Ask>) {
    use crate::actor_scripts::Jump;
    let Some(d) = doc else { return };
    let Some(ed) = &d.editor else { return };
    let id = subject.id;
    let scripted = d.actors.has(&ed.text, id);
    let from = subject.copy_of.filter(|from| d.actors.has(&ed.text, *from));
    inspector::component(ui, "interaction", "📜", "Interaction", true, |ui| {
        if scripted {
            ui.horizontal(|ui| {
                if ui.button("📜 Edit script").on_hover_text("its event block in the scene's script, by itself").clicked() {
                    *ask = Some(Ask::Interaction(id));
                }
                ui.label(RichText::new(format!("::M{id:05}::")).monospace().color(theme::TEXT_DIM));
            });
            match d.actors.links(ui, ed, id) {
                Some(Jump::Message(k)) => *ask = Some(Ask::Message(k)),
                Some(Jump::Line(line)) => *ask = Some(Ask::Line(line)),
                None => {}
            }
        } else {
            inspector::hint(ui, "The scene's script has no event block for this object: nothing happens when the player talks to it or examines it.");
            ui.horizontal_wrapped(|ui| {
                if let Some(from) = from
                    && ui.button(format!("➕ Copy the interaction of {from}")).on_hover_text("add an event block that is a copy of the original's, and save the script").clicked()
                {
                    *ask = Some(Ask::AddBlock { id, from, flag: subject.flag });
                }
                if ui.button("➕ New interaction").on_hover_text("add an empty event block for this object to the script").clicked() {
                    *ask = Some(Ask::NewInteraction(id));
                }
            });
        }
    });
}

/// What the editor knows at a position of a script, for the page: completions, a hover, a signature, the
/// line a label or object block is on, the object a number names.
fn answer(kind: &str, text: &str, texts: &crate::sct::messages::Texts, line: usize, col: usize) -> serde_json::Value {
    use crate::script_help::{self as help, Kind as K};
    use serde_json::json;
    let at = crate::monaco::char_index(text, line, col);
    match kind {
        "folds" => json!(crate::script_edit::fold_ranges(text).iter().map(|(start,end)| json!({"start": start + 1, "end": end + 1})).collect::<Vec<_>>()),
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

/// The size of a button of the top bar's workspaces.
const WORKSPACE_BUTTON: egui::Vec2 = egui::vec2(92.0, 22.0);

/// A button of the top bar's workspaces: lit when it is the one shown, dim when it has nothing to show.
fn workspace_button(ui: &mut egui::Ui, text: &str, on: bool, enabled: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(WORKSPACE_BUTTON, egui::Sense::click());
    let fill = if on {
        theme::SELECTION
    } else if enabled && resp.hovered() {
        theme::HOVER
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 4.0, fill);
    let color = if on {
        Color32::WHITE
    } else if enabled {
        theme::TEXT
    } else {
        Color32::from_rgb(90, 90, 90)
    };
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(13.0), color);
    resp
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
        for file in ctx.input_mut(|i| std::mem::take(&mut i.raw.dropped_files)) {
            if self.settings.is_none() { self.import_png(file.path()); }
        }
        if ctx.input(|i| i.pointer.any_pressed() || !i.pointer.primary_down()) {
            self.scene.finish_drag();
        }
        self.monaco_messages();
        self.monaco_slot = None;
        self.watch_port(&ctx);
        self.note_scene_status();
        if self.manager.is_some() {
            egui::CentralPanel::default().frame(egui::Frame::NONE.fill(theme::BASE)).show(ui, |ui| self.manager_screen(ui));
            self.sync_monaco(&ctx, frame);
            return;
        }
        let bar = egui::Frame::NONE.fill(theme::BASE).inner_margin(egui::Margin::symmetric(8, 4));
        egui::Panel::top("top-bar").frame(bar).show(ui, |ui| self.top_bar(ui));
        let status = egui::Frame::NONE.fill(Color32::from_rgb(0, 90, 158)).inner_margin(egui::Margin::symmetric(8, 2));
        let status = if self.play.is_some() { status.fill(Color32::from_rgb(28, 110, 52)) } else { status };
        egui::Panel::bottom("status-bar").frame(status).show(ui, |ui| self.status_bar(ui));
        self.docks(ui);
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(theme::BASE)).show(ui, |ui| self.main_screen(ui));
        self.folders(&ctx);
        self.help(&ctx);
        self.unsaved_dialogs(&ctx);
        self.export_window(&ctx);
        if self.export.is_some() {
            // the window has the keys
        } else if let Some(dialog) = self.settings.as_mut() {
            if let Some(result) = dialog.show(&ctx, &self.project.root) {
                match result {
                    crate::settings::Finish::ProjectSaved => self.report(Level::Done, "Project settings saved for the next Play session"),
                    crate::settings::Finish::EditorSaved(options) => {
                        self.ui_scale = options.zoom;
                        ctx.set_zoom_factor(f32::from(options.zoom) / 100.);
                    }
                    crate::settings::Finish::Cancel => {}
                }
                self.settings = None;
            }
        } else {
            self.keys(&ctx);
        }
        self.sync_monaco(&ctx, frame);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, STORE, &self.stored());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pow_opens_from_scene_extracts_and_navigates_to_dialogue_and_movement() {
        let files = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/disc-extract/files");
        if !files.join("field/me002a.sct").is_file() {
            return;
        }
        let project = tempfile::tempdir().unwrap();
        let mut app = App::new(Ok(files), Some(project.path().into()), Stored::default());
        app.open_scene("me002a", None);
        let ctx = egui::Context::default();
        let mut frame = eframe::Frame::_new_kittest();
        let mut time = 0.0;
        let mut draw = |app: &mut App, events| {
            time += 0.12;
            let input = egui::RawInput {
                events,
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600., 1000.))),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut frame))
                .shapes
                .into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect().center())),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let mut click = |app: &mut App, label: &str, input: &str| {
            draw(app, vec![]);
            let screen = draw(app, vec![]);
            let pos = screen
                .iter()
                .find(|(text, _)| text.contains(label))
                .unwrap_or_else(|| panic!("missing {label}"))
                .1;
            for pressed in [true, false] {
                draw(
                    app,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
            if !input.is_empty() {
                draw(app, vec![egui::Event::Text(input.to_owned())]);
            }
        };
        click(&mut app, "Filter objects by ID or type", "3003");
        click(&mut app, "Actor 3003", "");
        click(&mut app, "Extract to actor file", "");
        let path = app.project.actors_dir("me002a").join("M03003.lua");
        assert!(std::fs::read_to_string(&path).unwrap().contains("LetsTalk(3003)"));
        assert!(app.project.sct_path("me002a").is_file());
        click(&mut app, "M00040000 ·", "");
        assert!(app.workspace == Workspace::Dialogs);
        assert_eq!(app.script_mut().unwrap().dialogues.selected, "M00040000");
        click(&mut app, "Add reply here", "");
        assert_eq!(app.script_mut().unwrap().dialogues.selected, "M00040015");
        click(&mut app, "Write the message…", "Arf!");
        click(&mut app, "Save and compile", "");
        assert!(std::fs::read_to_string(&path).unwrap().contains("PRINT_MES(M00040015, default2)"));
        assert!(app.project.texts("me002a").unwrap().get("M00040015").unwrap().text.contains("Arf!"));
        app.open_named("scripts/field/me002a.actors/M03003.lua", true, None);
        click(&mut app, "· MV · line", "");
        assert!(app.workspace == Workspace::Script && app.script_mut().unwrap().view == View::Lua);
    }

    #[test]
    fn scene_menu_and_shortcuts_undo_and_redo_the_inspector_action() {
        let files = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/disc-extract/files");
        if !files.join("field/a101b.mld").is_file() {
            return;
        }
        let project = tempfile::tempdir().unwrap();
        let mut app = App::new(Ok(files), Some(project.path().to_owned()), Stored::default());
        app.open_script("me101b");
        app.open_scene("me101b", Some(4113));
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut frame = eframe::Frame::_new_kittest();
        let mut time = 0.0;
        let mut draw = |app: &mut App, events: Vec<egui::Event>, modifiers: egui::Modifiers| {
            time += 0.12;
            let input = egui::RawInput {
                time: Some(time),
                events: std::iter::once(egui::Event::ModifiersChanged(modifiers)).chain(events).collect(),
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600., 1000.))),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut frame))
                .shapes
                .into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect().center())),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let none = egui::Modifiers::NONE;
        let mut click = |app: &mut App, label: &str| {
            let screen = draw(app, vec![], none);
            let pos = screen.iter().find(|(text, _)| text.contains(label)).expect(label).1;
            for pressed in [true, false] {
                draw(
                    app,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: none },
                    ],
                    none,
                );
            }
        };
        click(&mut app, "Duplicate");
        assert_eq!(app.scene.edits().copies.len(), 1);
        click(&mut app, "Edit");
        click(&mut app, "Undo Duplicate object 4113");
        assert!(app.scene.edits().copies.is_empty());
        let mut shortcut = |app: &mut App, modifiers| {
            for pressed in [true, false] {
                draw(app, vec![egui::Event::Key { key: egui::Key::Z, physical_key: None, pressed, repeat: false, modifiers }], modifiers);
            }
        };
        shortcut(&mut app, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT);
        assert_eq!(app.scene.edits().copies.len(), 1);
        shortcut(&mut app, egui::Modifiers::COMMAND);
        assert!(app.scene.edits().copies.is_empty());
    }

    #[test]
    fn settings_menus_save_and_cancel_in_their_own_scope() {
        let project = tempfile::tempdir().unwrap();
        let mut app = App::new(Err("No disc loaded".into()), Some(project.path().into()), Stored::default());
        let ctx = egui::Context::default();
        let mut frame = eframe::Frame::_new_kittest();
        let mut time = 0.0;
        let mut draw = |app: &mut App, events| {
            time += 0.12;
            let input = egui::RawInput {
                events,
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 800.))),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut frame)).shapes.into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect().center())),
                    _ => None,
                }).collect::<Vec<_>>()
        };
        fn click(app: &mut App, label: &str, draw: &mut impl FnMut(&mut App, Vec<egui::Event>) -> Vec<(String, egui::Pos2)>) {
            draw(app, vec![]);
            let screen = draw(app, vec![]);
            // The dialog is painted above the toolbar, which also has a Save button.
            let pos = screen.iter().rev().find(|(text, _)| text == label).expect(label).1;
            for pressed in [true, false] {
                draw(app, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                    pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
                }]);
            }
        }
        for label in ["Project", "Project Settings…", "1280 × 960", "1920 × 1080", "Input Map",
                      "South (A / Cross)", "Left shoulder", "Swap main stick and C-stick", "Keyboard", "Q", "Space", "W"] {
            click(&mut app, label, &mut draw);
        }
        // Capture P for the right trigger, then clear the left trigger via the picker.
        for pressed in [true, false] {
            draw(&mut app, vec![egui::Event::Key {
                key: egui::Key::P, physical_key: Some(egui::Key::P), pressed, repeat: false, modifiers: egui::Modifiers::NONE,
            }]);
        }
        for label in ["Space", "Unassigned", "Save"] {
            click(&mut app, label, &mut draw);
        }
        let path = project.path().join("project-settings.json");
        let saved = std::fs::read(&path).unwrap();
        let data: serde_json::Value = serde_json::from_slice(&saved).unwrap();
        assert_eq!(data["width"], 1920);
        assert_eq!(data["height"], 1080);
        assert_eq!(data["bindings"]["A"], "lb");
        assert_eq!(data["swap_sticks"], true);
        assert_eq!(data["keyboard"]["L"], "Unassigned");
        assert_eq!(data["keyboard"]["R"], "P");
        for label in ["Project", "Project Settings…", "Input Map", "Keyboard", "Restore defaults", "Cancel",
                      "Editor", "Editor Settings…", "Save"] {
            click(&mut app, label, &mut draw);
        }
        assert!(app.settings.is_none());
        assert_eq!(std::fs::read(&path).unwrap(), saved);
        for label in ["Project", "Project Settings…", "Input Map", "Keyboard", "Restore defaults", "Save"] {
            click(&mut app, label, &mut draw);
        }
        let reset: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert!(reset.get("keyboard").is_none());
        assert_eq!(reset["bindings"], data["bindings"]);
        assert_eq!(reset["swap_sticks"], true);
        assert_eq!(reset["width"], 1920);
    }

    #[test]
    fn one_scene_is_open_at_a_time_and_unsaved_changes_ask_before_another_opens() {
        let files = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/disc-extract/files");
        if !files.join("field/a101c.mld").is_file() { return; }
        let project = tempfile::tempdir().unwrap();
        let mut app = App::new(Ok(files), Some(project.path().into()), Stored::default());
        app.open_resource(crate::file_browser::Source::Disc, Path::new("field/a101b.mld"));
        assert_eq!(app.current(), Some("me101b"));
        assert!(app.workspace == Workspace::Scene && app.has_script("me101b"));
        app.open_resource(crate::file_browser::Source::Disc, Path::new("field/a101c.mld"));
        assert_eq!(app.current(), Some("me101c"));
        assert_eq!(app.scene.scene.as_deref(), Some("me101c"));
        assert!(!app.has_script("me101b"));
        app.editor_mut().unwrap().text.push_str("-- pending edit");
        // another scene waits for the answer; the edit is kept meanwhile
        assert!(!app.open_scene("me101b", Some(4113)));
        assert!(matches!(&app.leaving, Some(Leave::Open(t)) if t.stem == "me101b"));
        assert!(app.is_open("me101c") && app.script_dirty());
        // Discard
        let Some(Leave::Open(target)) = app.leaving.take() else { unreachable!() };
        app.close(true);
        assert!(app.go(target));
        assert_eq!(app.current(), Some("me101b"));
        assert_eq!(app.scene.selected.map(|i| app.scene.objects[i].id), Some(4113));
        // its script is a workspace of the same scene, not another document
        assert!(app.open_script("me101b"));
        assert!(app.workspace == Workspace::Script && app.scene.scene.as_deref() == Some("me101b"));
        assert_eq!(app.stored().scene.as_deref(), Some("me101b"));
    }

    #[test]
    fn the_inspector_keeps_the_selected_object_in_every_workspace() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let Some(files) = ["build/disc-extract/files", "extracted/GEAE8P/files"]
            .iter().map(|dir| repo.join(dir)).find(|dir| dir.join("field/a101b.mld").is_file())
        else { return };
        let mut app = App::new(Ok(files), Some(std::env::temp_dir().join("soa-test-empty-workspace")), Stored::default());
        app.open_resource(crate::file_browser::Source::Disc, Path::new("field/a101b.mld"));
        app.open_scene("me101b", Some(4113));
        app.open_script("me101b");

        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut frame = eframe::Frame::_new_kittest();
        let mut labels = Vec::new();
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1500.0, 860.0))),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| eframe::App::ui(&mut app, ui, &mut frame));
            labels = output.shapes.into_iter().filter_map(|shape| match shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            }).collect();
        }
        assert!(app.workspace == Workspace::Script);
        assert!(labels.iter().filter(|text| *text == "4113").count() >= 2, "the object is in the Hierarchy and in the Inspector");
        for label in ["Hierarchy", "Library", "Inspector", "🗺 Scene", "📜 Script", "💬 Dialogs", "treasure", "Transform", "Treasure", "Interaction", "Details"] {
            assert!(labels.iter().any(|text| text.contains(label)), "missing {label}");
        }
        // what few need is folded away
        assert!(!labels.iter().any(|text| text == "Record" || text == "Values"));
    }

    #[test]
    fn the_icon_is_a_square_picture_with_transparent_corners() {
        let icon = icon().expect("assets/icon.png decodes as RGBA");
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba[3], 0, "the corner is outside the rounded shape");
        assert_eq!(icon.rgba[(128 * 256 + 128) * 4 + 3], 255);
    }

    #[test]
    fn the_project_manager_makes_a_project_and_opens_another() {
        let dir = tempfile::tempdir().unwrap();
        let first = tidy(&dir.path().join("first"));
        std::fs::create_dir_all(first.join("scripts").join("field")).unwrap();
        let mut app = App::new(Err("No disc loaded".into()), Some(first.clone()), Stored::default());
        app.show_manager(false);
        let manager = app.manager.as_mut().unwrap();
        manager.base = tidy(&dir.path().join("mods"));
        manager.refresh(&first);
        let ctx = egui::Context::default();
        let mut frame = eframe::Frame::_new_kittest();
        let mut time = 0.0;
        let mut draw = |app: &mut App, events| {
            time += 0.12;
            let input = egui::RawInput {
                events,
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 800.))),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut frame)).shapes.into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect().center())),
                    _ => None,
                }).collect::<Vec<_>>()
        };
        fn click(app: &mut App, label: &str, draw: &mut impl FnMut(&mut App, Vec<egui::Event>) -> Vec<(String, egui::Pos2)>) {
            draw(app, vec![]);
            let screen = draw(app, vec![]);
            let pos = screen.iter().find(|(text, _)| text == label).unwrap_or_else(|| panic!("missing {label}")).1;
            for pressed in [true, false] {
                draw(app, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                    pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
                }]);
            }
        }
        // the editor starts on the projects: no menus, the project last open, what is missing
        let screen = draw(&mut app, vec![]);
        let has = |screen: &[(String, egui::Pos2)], text: &str| screen.iter().any(|(t, _)| t.contains(text));
        assert!(has(&screen, "Projects") && has(&screen, "first") && has(&screen, "Game files") && !has(&screen, "Build"));
        assert!(!has(&screen, "Back to the editor"));
        click(&mut app, "➕ New project…", &mut draw);
        draw(&mut app, vec![]);
        draw(&mut app, vec![egui::Event::Text("second".into())]);
        click(&mut app, "Create", &mut draw);
        let second = tidy(&dir.path().join("mods").join("second"));
        assert!(app.manager.is_none());
        assert_eq!(app.project.root, second);
        assert!(second.join("scripts").join("field").is_dir());
        assert!(has(&draw(&mut app, vec![]), "Build"), "the editor is back");
        // from the editor: the Project menu, another project, Open
        click(&mut app, "Project", &mut draw);
        click(&mut app, "Project Manager…", &mut draw);
        assert!(has(&draw(&mut app, vec![]), "Back to the editor"));
        let manager = app.manager.as_mut().unwrap();
        manager.base = tidy(&dir.path().join("mods"));
        manager.refresh(&second);
        click(&mut app, "first", &mut draw);
        click(&mut app, "Open", &mut draw);
        assert!(app.manager.is_none());
        assert_eq!(app.project.root, first);
        assert_eq!(app.stored().recent, [first.display().to_string(), second.display().to_string()]);
    }

    #[test]
    fn the_export_window_chooses_the_scenes_and_keeps_the_choices() {
        let files = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/disc-extract/files");
        if !files.join("field/me002a.sct").is_file() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let project = tidy(&dir.path().join("mine"));
        std::fs::create_dir_all(project.join("scripts").join("field")).unwrap();
        let mut app = App::new(Ok(files), Some(project.clone()), Stored::default());
        let ctx = egui::Context::default();
        let mut frame = eframe::Frame::_new_kittest();
        let mut time = 0.0;
        let mut draw = |app: &mut App, events| {
            time += 0.12;
            let input = egui::RawInput {
                events,
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 800.))),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut frame)).shapes.into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect().center())),
                    _ => None,
                }).collect::<Vec<_>>()
        };
        // the last text of that wording: the window is drawn over the editor, which may show the same
        fn click(app: &mut App, label: &str, draw: &mut impl FnMut(&mut App, Vec<egui::Event>) -> Vec<(String, egui::Pos2)>) {
            draw(app, vec![]);
            let screen = draw(app, vec![]);
            let pos = screen.iter().rev().find(|(text, _)| text == label).unwrap_or_else(|| panic!("missing {label}")).1;
            for pressed in [true, false] {
                draw(app, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                    pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
                }]);
            }
        }
        let has = |screen: &[(String, egui::Pos2)], text: &str| screen.iter().any(|(t, _)| t.contains(text));
        click(&mut app, "Project", &mut draw);
        click(&mut app, "📦 Export…", &mut draw);
        let screen = draw(&mut app, vec![]);
        for text in ["Web (WebGL2)", "Scenes in the export", "Main menu (the title)", "New Game starts in", "Folder name", "Choose at least one scene."] {
            assert!(has(&screen, text), "missing {text}");
        }
        assert!(app.export.as_ref().unwrap().settings.out().ends_with("build/web-export/mine"));
        // a scene of the disc, found with the filter: it becomes New Game's
        click(&mut app, "Filter scenes", &mut draw);
        draw(&mut app, vec![]);
        draw(&mut app, vec![egui::Event::Text("me002a".into())]);
        click(&mut app, "me002a", &mut draw);
        let settings = &app.export.as_ref().unwrap().settings;
        assert_eq!((settings.scenes.as_slice(), settings.start.as_str(), settings.new_game.as_str()), (&["me002a".to_owned()][..], "title", "me002a"));
        let screen = draw(&mut app, vec![]);
        assert!(has(&screen, "1 of ") && !has(&screen, "Choose at least one scene."));
        // a folder that holds something else is not a destination
        let export = app.export.as_mut().unwrap();
        export.settings.folder = dir.path().display().to_string();
        export.settings.name = "mine".into();
        let screen = draw(&mut app, vec![]);
        assert!(has(&screen, "not an export: it is not replaced") && has(&screen, "Choose another name."));
        app.export.as_mut().unwrap().settings.name = "game".into();
        assert!(has(&draw(&mut app, vec![]), "a new folder"));
        // closed and opened again: the choices are the project's
        let chosen = app.export.as_ref().unwrap().settings.clone();
        click(&mut app, "Close", &mut draw);
        assert!(app.export.is_none() && project.join("export.json").is_file());
        app.show_export();
        assert_eq!(app.export.as_ref().unwrap().settings, chosen);
    }
}
