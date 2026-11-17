//! The Models mode of the editor: MLD files, records, models and motions, an orbit viewport rendered
//! by `render.rs`, motion playback, and the model's architecture: the object tree, an inspector for
//! one object (transform, eval flags, motion record, vertex and polygon chunks) and the raw record.

use crate::fbx_export;
use crate::ninja::njcm::{Poly, Tree};
use crate::ninja::pose::{self, Mark};
use crate::paths;
use crate::render::{self, Camera, Options, NO_OBJECT};
use crate::scene::{LoadedModel, ModelFile};
use eframe::egui::{self, Color32, RichText};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Objects,
    Model,
    Record,
}

/// Tree facts the panels need, computed once per model.
struct TreeInfo {
    parents: Vec<Option<usize>>,
    depth: Vec<usize>,
    /// End (exclusive) of each object's subtree in pre-order.
    end: Vec<usize>,
    record: Vec<Option<usize>>,
    /// Objects that use each model.
    users: Vec<usize>,
}

impl TreeInfo {
    fn new(tree: &Tree) -> TreeInfo {
        let n = tree.nodes.len();
        let parents = tree.parents();
        let mut depth = vec![0; n];
        for i in 0..n {
            if let Some(p) = parents[i] {
                depth[i] = depth[p] + 1;
            }
        }
        let mut end = vec![n; n];
        let mut open: Vec<usize> = Vec::new();
        for j in 0..n {
            while let Some(&t) = open.last() {
                if depth[t] < depth[j] {
                    break;
                }
                end[t] = j;
                open.pop();
            }
            open.push(j);
        }
        let mut users = vec![0; tree.models.len()];
        for node in &tree.nodes {
            if let Some(m) = node.model {
                users[m] += 1;
            }
        }
        TreeInfo { parents, depth, end, record: pose::record_of(tree), users }
    }
}

pub struct ModelsState {
    files: Vec<PathBuf>,
    root: PathBuf,
    filter: String,
    file: Option<ModelFile>,
    file_name: String,
    record: usize,
    model: Option<usize>,
    motion: Option<usize>,
    loaded: Option<LoadedModel>,
    info: Option<TreeInfo>,
    frame: f32,
    frames: u32,
    playing: bool,
    speed: f32,
    fps: f32,
    cam: Option<Camera>,
    opts: Options,
    skeleton: bool,
    texture: Option<egui::TextureHandle>,
    dirty: bool,
    size: (usize, usize),
    triangles: usize,
    error: Option<String>,
    tab: Tab,
    /// The selected object, its tree rows folded away, and a pending scroll to it.
    selected: Option<usize>,
    collapsed: HashSet<usize>,
    scroll_to_selected: bool,
    /// From the last render: object per pixel, object origins, triangles drawn per object.
    ids: Vec<u32>,
    joints: Vec<Option<[f32; 3]>>,
    drawn: Vec<u32>,
    /// Result of the last FBX export.
    export_note: Option<String>,
}

impl ModelsState {
    pub fn new() -> Self {
        ModelsState {
            files: Vec::new(),
            root: PathBuf::new(),
            filter: String::new(),
            file: None,
            file_name: String::new(),
            record: 0,
            model: None,
            motion: None,
            loaded: None,
            info: None,
            frame: 0.0,
            frames: 0,
            playing: false,
            speed: 1.0,
            fps: 30.0,
            cam: None,
            opts: Options::default(),
            skeleton: false,
            texture: None,
            dirty: true,
            size: (0, 0),
            triangles: 0,
            error: None,
            tab: Tab::Objects,
            selected: None,
            collapsed: HashSet::new(),
            scroll_to_selected: false,
            ids: Vec::new(),
            joints: Vec::new(),
            drawn: Vec::new(),
            export_note: None,
        }
    }

    /// Write the selected model, its skeleton, skin, textures and the record's motions to
    /// extracted/assets-output/fbx/ (the same file `--fbx` writes).
    fn export_fbx(&mut self) {
        let (Some(file), Some(model), Some(m)) = (self.file.as_ref(), self.loaded.as_ref(), self.model) else { return };
        let stem = Path::new(&self.file_name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let name = format!("{stem}_r{}_m{m}", self.record);
        let result = fbx_export::export(file, model, self.record, &name, None, &[]).and_then(|ex| {
            let out = paths::output_path(&format!("fbx/{name}.fbx"))?;
            std::fs::write(&out, &ex.bytes).map_err(|e| format!("{}: {e}", out.display()))?;
            let mut note = format!("Wrote {} ({} KB, {} motions)", out.display(), ex.bytes.len().div_ceil(1024), ex.stats.stacks);
            if ex.stats.missing_textures > 0 {
                note += &format!("; {} textures are not in this file", ex.stats.missing_textures);
            }
            Ok(note)
        });
        self.export_note = Some(result.unwrap_or_else(|e| format!("FBX export failed: {e}")));
    }

    /// Scan the disc folder for MLD files. Called on start and by Load, so added or removed files show
    /// up without restarting; an open file stays open.
    pub fn set_root(&mut self, files: &Path) {
        self.root = files.to_path_buf();
        self.files = paths::files_with_extension(files, "mld");
    }

    /// Open a file by name (`player.mld` or `field/xxx.mld`) relative to the disc's files folder.
    pub fn open_named(&mut self, files: &Path, name: &str) {
        self.set_root(files);
        let wanted = name.replace('\\', "/").to_ascii_lowercase();
        let found = self.files.iter().find(|p| {
            let rel = p.strip_prefix(files).unwrap_or(p).to_string_lossy().replace('\\', "/").to_ascii_lowercase();
            rel == wanted || rel.ends_with(&format!("/{wanted}"))
        });
        if let Some(p) = found.cloned() {
            self.open(&p);
        }
    }

    fn open(&mut self, path: &Path) {
        match ModelFile::open(path) {
            Ok(f) => {
                self.file_name = path.strip_prefix(&self.root).unwrap_or(path).to_string_lossy().replace('\\', "/");
                self.file = Some(f);
                self.select_record(0);
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn select_record(&mut self, r: usize) {
        self.record = r;
        let first = self.file.as_ref().and_then(|f| f.mld.records.get(r)).and_then(|rec| rec.models.iter().position(|m| m.is_some()));
        self.motion = None;
        self.select_model(first);
    }

    fn select_model(&mut self, m: Option<usize>) {
        self.model = m;
        self.loaded = None;
        self.info = None;
        self.cam = None;
        self.error = None;
        self.selected = None;
        self.collapsed.clear();
        self.dirty = true;
        let (Some(file), Some(m)) = (self.file.as_mut(), m) else { return };
        let Some(off) = file.mld.records.get(self.record).and_then(|r| r.models.get(m).copied().flatten()) else { return };
        match file.model(off) {
            Ok(model) => {
                self.info = Some(TreeInfo::new(&model.tree));
                self.loaded = Some(model);
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn select_motion(&mut self, m: Option<usize>) {
        self.motion = m;
        self.frame = 0.0;
        self.frames = 0;
        self.playing = m.is_some();
        self.dirty = true;
    }

    /// Select an object (or nothing), unfold its ancestors and scroll the tree to it.
    fn select_object(&mut self, n: Option<usize>) {
        self.selected = n;
        self.dirty = true;
        if let (Some(n), Some(info)) = (n, &self.info) {
            let mut p = info.parents.get(n).copied().flatten();
            while let Some(i) = p {
                self.collapsed.remove(&i);
                p = info.parents[i];
            }
            self.scroll_to_selected = true;
        }
    }

    fn motion_offset(&self) -> Option<usize> {
        let rec = self.file.as_ref()?.mld.records.get(self.record)?;
        rec.motions.get(self.motion?).copied().flatten()
    }

    fn mark(&self) -> Mark {
        match self.selected {
            Some(n) if self.opts.pick_drawn => Mark::Drawn(n),
            Some(n) => Mark::Moved(n),
            None => Mark::None,
        }
    }

    /// Pose and render into the viewport texture.
    fn redraw(&mut self, ctx: &egui::Context) {
        self.dirty = false;
        let mark = self.mark();
        let (Some(file), Some(model)) = (self.file.as_ref(), self.loaded.as_ref()) else { return };
        let mut motion = None;
        let parsed;
        if let Some(off) = self.motion_offset() {
            match file.motion(off) {
                Ok(p) => {
                    parsed = p;
                    match &parsed.1 {
                        Some(m) => {
                            if let Err(e) = m.validate(pose::motion_records(&model.tree)) {
                                self.error = Some(format!("this motion does not fit the model: {e}"));
                            } else {
                                self.frames = m.frames;
                                motion = Some((m, self.frame));
                            }
                        }
                        None => self.error = Some(format!("{} motions are not played yet", parsed.0)),
                    }
                }
                Err(e) => self.error = Some(e),
            }
        }
        let posed = match pose::build(&model.tree, motion, mark) {
            Ok(p) => p,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        self.triangles = posed.tris.len();
        self.drawn = vec![0; model.tree.nodes.len()];
        for t in &posed.tris {
            if let Some(c) = self.drawn.get_mut(t.owner as usize) {
                *c += 1;
            }
        }
        if self.cam.is_none() {
            // frame the static pose so the camera does not jump while a motion plays
            let still = pose::build(&model.tree, None, Mark::None).map(|p| p.tris).unwrap_or_default();
            self.cam = pose::bounds(if still.is_empty() { &posed.tris } else { &still }).map(|(lo, hi)| Camera::frame(lo, hi));
        }
        let Some(cam) = self.cam else { return };
        let (w, h) = self.size;
        if w < 8 || h < 8 {
            return;
        }
        let opts = Options { highlight: self.selected.is_some(), ..self.opts };
        let mut frame = render::render(&posed.tris, &model.textures, &cam, w, h, opts);
        if self.skeleton
            && let Some(info) = &self.info
        {
            render::skeleton(&mut frame, &cam, &posed.joints, &info.parents, self.selected);
        }
        let image = egui::ColorImage::from_rgba_unmultiplied([w, h], &frame.rgba);
        match &mut self.texture {
            Some(t) => t.set(image, egui::TextureOptions::LINEAR),
            None => self.texture = Some(ctx.load_texture("model-viewport", image, egui::TextureOptions::LINEAR)),
        }
        self.ids = frame.ids;
        self.joints = posed.joints;
    }

    /// The object under a point of the viewport image.
    fn object_at(&self, rect: egui::Rect, pos: egui::Pos2) -> Option<usize> {
        let (w, h) = self.size;
        if w == 0 || h == 0 || !rect.contains(pos) {
            return None;
        }
        let x = ((pos.x - rect.min.x) / rect.width() * w as f32) as usize;
        let y = ((pos.y - rect.min.y) / rect.height() * h as f32) as usize;
        let id = *self.ids.get(y.min(h - 1) * w + x.min(w - 1))?;
        (id != NO_OBJECT).then_some(id as usize)
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let mut open = None;
        egui::Panel::left("mld-files").default_size(190.0).show(ui, |ui| {
            ui.heading("Model files");
            ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("filter"));
            let filter = self.filter.to_ascii_lowercase();
            let shown: Vec<&PathBuf> = self
                .files
                .iter()
                .filter(|p| filter.is_empty() || p.to_string_lossy().to_ascii_lowercase().contains(&filter))
                .collect();
            let row_h = ui.text_style_height(&egui::TextStyle::Body);
            egui::ScrollArea::vertical().id_salt("mld-list").auto_shrink(false).show_rows(ui, row_h, shown.len(), |ui, range| {
                for p in &shown[range] {
                    let name = p.strip_prefix(&self.root).unwrap_or(p).to_string_lossy().replace('\\', "/");
                    if ui.selectable_label(name == self.file_name, &name).clicked() {
                        open = Some((*p).clone());
                    }
                }
            });
        });
        if let Some(p) = open {
            self.open(&p);
        }

        let mut pick_record = None;
        let mut pick_model = None;
        let mut pick_motion = None;
        if let Some(file) = &self.file {
            egui::Panel::left("mld-contents").default_size(250.0).show(ui, |ui| {
                ui.heading("Records");
                egui::ScrollArea::vertical().id_salt("records").max_height(180.0).auto_shrink([false, true]).show(ui, |ui| {
                    for r in &file.mld.records {
                        let label = format!("#{} {}  ({} models, {} motions)", r.index, r.name, r.models.iter().flatten().count(), r.motions.iter().flatten().count());
                        if ui.selectable_label(self.record == r.index, label).clicked() {
                            pick_record = Some(r.index);
                        }
                    }
                });
                ui.separator();
                if let Some(rec) = file.mld.records.get(self.record) {
                    ui.label(RichText::new("Models").strong());
                    for (i, m) in rec.models.iter().enumerate() {
                        if m.is_some() && ui.selectable_label(self.model == Some(i), format!("model {i}")).clicked() {
                            pick_model = Some(i);
                        }
                    }
                    ui.separator();
                    ui.label(RichText::new("Motions").strong());
                    if ui.selectable_label(self.motion.is_none(), "(none: bind pose)").clicked() {
                        pick_motion = Some(None);
                    }
                    let need = self.loaded.as_ref().map(|m| pose::motion_records(&m.tree));
                    egui::ScrollArea::vertical().id_salt("motions").auto_shrink(false).show(ui, |ui| {
                        for (i, off) in rec.motions.iter().enumerate() {
                            let Some(off) = off else { continue };
                            let (text, playable) = match file.motion(*off) {
                                Ok((tag, Some(m))) => {
                                    let fits = need.is_some_and(|n| m.validate(n).is_ok());
                                    (format!("motion {i}  {tag}  {} frames{}{}", m.frames, if m.spline { "  spline" } else { "" }, if fits { "" } else { "  (other model)" }), fits)
                                }
                                Ok((tag, None)) => (format!("motion {i}  {tag}"), false),
                                Err(e) => (format!("motion {i}  error: {e}"), false),
                            };
                            let rt = if playable { RichText::new(text) } else { RichText::new(text).color(Color32::GRAY) };
                            if ui.selectable_label(self.motion == Some(i), rt).clicked() {
                                pick_motion = Some(Some(i));
                            }
                        }
                    });
                }
            });
        }
        if let Some(r) = pick_record {
            self.select_record(r);
        }
        if let Some(m) = pick_model {
            self.select_model(Some(m));
        }
        if let Some(m) = pick_motion {
            self.select_motion(m);
        }

        let mut pick_object: Option<Option<usize>> = None;
        egui::Panel::right("model-info").default_size(340.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Objects, "Objects");
                ui.selectable_value(&mut self.tab, Tab::Model, "Model");
                ui.selectable_value(&mut self.tab, Tab::Record, "Record");
            });
            ui.separator();
            if let Some(e) = &self.error {
                ui.colored_label(Color32::from_rgb(255, 110, 110), e);
                ui.separator();
            }
            match self.tab {
                Tab::Objects => {
                    if self.loaded.is_some() {
                        pick_object = self.objects_tab(ui);
                    } else {
                        ui.label("Choose a model file, then a record and a model.");
                    }
                }
                Tab::Model => self.model_tab(ui),
                Tab::Record => self.record_tab(ui),
            }
        });
        if let Some(n) = pick_object {
            self.select_object(n);
        }

        egui::CentralPanel::default().show(ui, |ui| {
            let mut hovered = None;
            ui.horizontal(|ui| {
                let label = if self.playing { "⏸ Pause" } else { "▶ Play" };
                if ui.add_enabled(self.motion.is_some(), egui::Button::new(label)).clicked() {
                    self.playing = !self.playing;
                }
                let max = self.frames.max(1) as f32;
                if ui.add_enabled(self.motion.is_some(), egui::Slider::new(&mut self.frame, 0.0..=max).text("frame")).changed() {
                    self.dirty = true;
                }
                ui.add(egui::Slider::new(&mut self.speed, 0.1..=3.0).text("speed"));
                if ui.checkbox(&mut self.opts.textures, "textures").changed()
                    | ui.checkbox(&mut self.opts.lighting, "lighting").changed()
                    | ui.checkbox(&mut self.skeleton, "skeleton").changed()
                {
                    self.dirty = true;
                }
                if ui.button("Reset view").clicked() {
                    self.cam = None;
                    self.dirty = true;
                }
                let tip = "Write this model with its skeleton, skin, textures and every motion of the record that fits it to one FBX file under extracted/assets-output/fbx/";
                if ui.add_enabled(self.loaded.is_some(), egui::Button::new("Export FBX")).on_hover_text(tip).clicked() {
                    self.export_fbx();
                }
            });
            if let Some(note) = &self.export_note {
                ui.label(RichText::new(note).small());
            }
            let avail = ui.available_size();
            let size = (avail.x.max(16.0) as usize, avail.y.max(16.0) as usize);
            if size != self.size {
                self.size = size;
                self.dirty = true;
            }
            if self.playing && self.frames > 0 {
                let dt = ui.input(|i| i.stable_dt).min(0.1);
                self.frame = (self.frame + dt * self.fps * self.speed) % self.frames as f32;
                self.dirty = true;
                ui.ctx().request_repaint();
            }
            if self.dirty {
                self.redraw(ui.ctx());
            }
            let Some(tex) = &self.texture else {
                ui.centered_and_justified(|ui| ui.label("Choose a model."));
                return;
            };
            let resp = ui.add(egui::Image::new(tex).fit_to_exact_size(avail).sense(egui::Sense::click_and_drag()));
            if let Some(pos) = resp.hover_pos() {
                hovered = self.object_at(resp.rect, pos);
            }
            if resp.clicked()
                && let Some(pos) = resp.interact_pointer_pos()
            {
                // a click picks the object under the pointer; the background clears the selection
                let hit = self.object_at(resp.rect, pos);
                self.select_object(hit);
                if hit.is_some() {
                    self.tab = Tab::Objects;
                }
            }
            if let Some(n) = hovered {
                let painter = ui.painter_at(resp.rect);
                let what = if self.opts.pick_drawn { "drawn by" } else { "moved by" };
                painter.text(resp.rect.left_bottom() + egui::vec2(8.0, -8.0), egui::Align2::LEFT_BOTTOM, format!("{what} object #{n}"), egui::FontId::proportional(14.0), Color32::from_rgb(230, 230, 230));
            }
            if let Some(cam) = self.cam.as_mut() {
                let d = resp.drag_delta();
                if resp.dragged_by(egui::PointerButton::Primary) && d != egui::Vec2::ZERO {
                    cam.yaw -= d.x * 0.01;
                    cam.pitch = (cam.pitch + d.y * 0.01).clamp(-1.5, 1.5);
                    self.dirty = true;
                }
                if resp.dragged_by(egui::PointerButton::Secondary) && d != egui::Vec2::ZERO {
                    let eye = cam.eye();
                    let f = [cam.target[0] - eye[0], cam.target[1] - eye[1], cam.target[2] - eye[2]];
                    let len = (f[0] * f[0] + f[2] * f[2]).sqrt().max(1e-6);
                    let right = [f[2] / len, 0.0, -f[0] / len];
                    let k = cam.dist * 0.002;
                    cam.target[0] += right[0] * d.x * k;
                    cam.target[2] += right[2] * d.x * k;
                    cam.target[1] += d.y * k;
                    self.dirty = true;
                }
                if resp.hovered() {
                    let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                    if scroll != 0.0 {
                        cam.dist *= (1.0 - scroll * 0.002).clamp(0.5, 1.5);
                        self.dirty = true;
                    }
                }
            }
            if self.dirty {
                ui.ctx().request_repaint();
            }
        });
    }

    /// The object tree and the inspector of the selected object. Returns a new selection.
    fn objects_tab(&mut self, ui: &mut egui::Ui) -> Option<Option<usize>> {
        let (Some(model), Some(info)) = (&self.loaded, &self.info) else { return None };
        let tree = &model.tree;
        let mut pick: Option<Option<usize>> = None;
        let mut toggle: Option<usize> = None;
        let mut fold_all: Option<bool> = None;
        ui.horizontal(|ui| {
            ui.label("Highlight:");
            if ui.radio_value(&mut self.opts.pick_drawn, false, "what it moves").changed()
                | ui.radio_value(&mut self.opts.pick_drawn, true, "what it draws").changed()
            {
                self.dirty = true;
            }
        });
        ui.horizontal(|ui| {
            ui.label(format!("{} objects", tree.nodes.len()));
            if ui.small_button("Expand all").clicked() {
                fold_all = Some(false);
            }
            if ui.small_button("Collapse all").clicked() {
                fold_all = Some(true);
            }
            if self.selected.is_some() && ui.small_button("Clear selection").clicked() {
                pick = Some(None);
            }
        });

        // visible rows: pre-order, skipping the subtrees of folded objects
        let mut rows = Vec::new();
        let mut i = 0;
        while i < tree.nodes.len() {
            rows.push(i);
            i = if self.collapsed.contains(&i) { info.end[i] } else { i + 1 };
        }
        let row_h = ui.text_style_height(&egui::TextStyle::Monospace);
        let step = row_h + ui.spacing().item_spacing.y;
        let mut area = egui::ScrollArea::vertical().id_salt("object-tree").max_height(ui.available_height() * 0.45).auto_shrink([false, true]);
        if self.scroll_to_selected {
            self.scroll_to_selected = false;
            if let Some(r) = self.selected.and_then(|s| rows.iter().position(|&x| x == s)) {
                area = area.vertical_scroll_offset((r as f32 - 4.0).max(0.0) * step);
            }
        }
        area.show_rows(ui, row_h, rows.len(), |ui, range| {
            for &n in &rows[range] {
                let node = &tree.nodes[n];
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.add_space(info.depth[n] as f32 * 12.0);
                    let has_children = info.end[n] > n + 1;
                    let arrow = if !has_children { "  " } else if self.collapsed.contains(&n) { "▸" } else { "▾" };
                    if ui.add(egui::Label::new(RichText::new(arrow).monospace()).sense(egui::Sense::click())).clicked() && has_children {
                        toggle = Some(n);
                    }
                    let mut text = format!("#{n}");
                    if let Some(m) = node.model {
                        text += &format!("  model {m}");
                    }
                    if node.flags != 0 {
                        text += &format!("  0x{:x}", node.flags);
                    }
                    let mut rt = RichText::new(text).monospace();
                    if node.flags & 8 != 0 || self.joints.get(n).is_some_and(|j| j.is_none()) {
                        rt = rt.color(Color32::GRAY);
                    } else if node.model.is_some() {
                        rt = rt.color(Color32::from_rgb(170, 220, 255));
                    }
                    if ui.selectable_label(self.selected == Some(n), rt).clicked() {
                        pick = Some(if self.selected == Some(n) { None } else { Some(n) });
                    }
                });
            }
        });
        if let Some(t) = toggle
            && !self.collapsed.remove(&t)
        {
            self.collapsed.insert(t);
        }
        match fold_all {
            Some(true) => self.collapsed = (0..tree.nodes.len()).filter(|&n| info.end[n] > n + 1).collect(),
            Some(false) => self.collapsed.clear(),
            None => {}
        }
        ui.separator();
        egui::ScrollArea::vertical().id_salt("object-inspector").auto_shrink(false).show(ui, |ui| match self.selected {
            Some(n) if n < tree.nodes.len() => {
                if let Some(p) = inspector(ui, model, info, n, self.joints.get(n).copied().flatten(), self.drawn.get(n).copied()) {
                    pick = Some(Some(p));
                }
            }
            _ => {
                ui.label("Select an object in the tree, or click the model.");
            }
        });
        pick
    }

    fn model_tab(&self, ui: &mut egui::Ui) {
        let Some(m) = &self.loaded else {
            ui.label("Choose a model file, then a record and a model.");
            return;
        };
        egui::Grid::new("model-facts").num_columns(2).striped(true).show(ui, |ui| {
            let mut row = |k: &str, v: String| {
                ui.label(k);
                ui.label(v);
                ui.end_row();
            };
            row("File", self.file_name.clone());
            row("Record / model", format!("{} / {}", self.record, self.model.unwrap_or(0)));
            row("Block", format!("0x{:x}, 0x{:x} bytes", m.block.offset, m.block.size));
            row("NJCM", format!("0x{:x}", m.block.njcm));
            row("Objects", m.tree.nodes.len().to_string());
            row("Models with geometry", m.tree.models.len().to_string());
            row("Triangles", self.triangles.to_string());
            row("Motion records", pose::motion_records(&m.tree).to_string());
        });
        ui.separator();
        ui.label(RichText::new("Textures (NJTL)").strong());
        egui::ScrollArea::vertical().id_salt("tex-list").show(ui, |ui| {
            for (i, name) in m.block.textures.iter().enumerate() {
                let found = m.textures.get(i).and_then(|t| t.as_ref());
                let text = match found {
                    Some(t) => format!("{i}: {name}  {}x{}", t.width, t.height),
                    None => format!("{i}: {name}  (not in this file)"),
                };
                ui.label(text);
            }
        });
    }

    /// The selected record's 0x68 bytes, word by word, with what each field is known to be.
    fn record_tab(&self, ui: &mut egui::Ui) {
        let Some(file) = &self.file else {
            ui.label("Choose a model file.");
            return;
        };
        let Some(rec) = file.mld.records.get(self.record) else { return };
        let Some(bytes) = file.data.get(rec.offset..rec.offset + 0x68) else {
            ui.label("The record runs past the file.");
            return;
        };
        let word = |o: usize| u32::from_be_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
        ui.label(format!("Record #{} at 0x{:x}: {}", rec.index, rec.offset, rec.name));
        ui.label(RichText::new("Layout from docs/formats.md (MLD and NMLD); fields marked unknown are not decoded.").weak());
        ui.separator();
        egui::ScrollArea::vertical().id_salt("record-fields").show(ui, |ui| {
            egui::Grid::new("record-grid").num_columns(3).striped(true).show(ui, |ui| {
                let mut o = 0;
                while o < 0x68 {
                    if o == 0x24 {
                        ui.label(RichText::new("+0x24").monospace());
                        ui.label(RichText::new("32 bytes").monospace());
                        ui.label(format!("name \"{}\"", rec.name));
                        ui.end_row();
                        o = 0x44;
                        continue;
                    }
                    let w = word(o);
                    let what = match o {
                        0x00 | 0x04 => "number, meaning unknown".to_string(),
                        0x14 => format!("model list ({} entries)", rec.models.len()),
                        0x18 => "secondary list, owner unknown".to_string(),
                        0x1C => format!("motion list ({} entries)", rec.motions.len()),
                        0x08 | 0x0C | 0x10 | 0x20 => "file offset, target unknown".to_string(),
                        _ => {
                            let f = f32::from_bits(w);
                            if w != 0 && f.is_finite() && (1e-4..1e7).contains(&f.abs()) {
                                format!("unknown (as a float: {f})")
                            } else {
                                "unknown".to_string()
                            }
                        }
                    };
                    ui.label(RichText::new(format!("+0x{o:02x}")).monospace());
                    ui.label(RichText::new(format!("{w:08x}")).monospace());
                    ui.label(what);
                    ui.end_row();
                    o += 4;
                }
            });
        });
    }
}

fn color_chip(ui: &mut egui::Ui, c: [u8; 4]) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, Color32::from_rgb(c[0], c[1], c[2]));
}

fn vec3(v: [f32; 3]) -> String {
    format!("{:.3}, {:.3}, {:.3}", v[0], v[1], v[2])
}

/// Eval flag bits and what the walks do with them (docs/models.md, "Objects").
const FLAGS: [(u32, &str); 8] = [
    (0x1, "no translate (static walk)"),
    (0x2, "no rotate (static walk)"),
    (0x4, "no scale (static walk)"),
    (0x8, "model not drawn"),
    (0x10, "children not walked (static walk)"),
    (0x20, "ZXY rotation order"),
    (0x40, "no motion record"),
    (0x400, "quaternion rotation"),
];

/// One object's facts. Returns an object to select when a link is clicked.
fn inspector(ui: &mut egui::Ui, model: &LoadedModel, info: &TreeInfo, n: usize, joint: Option<[f32; 3]>, drawn: Option<u32>) -> Option<usize> {
    let tree = &model.tree;
    let node = &tree.nodes[n];
    let mut go = None;
    ui.heading(format!("Object #{n}"));
    ui.horizontal(|ui| {
        ui.label("parent");
        match info.parents[n] {
            Some(p) => {
                if ui.link(format!("#{p}")).clicked() {
                    go = Some(p);
                }
            }
            None => {
                ui.label("none (top level)");
            }
        }
        if let Some(c) = node.child {
            ui.label("· first child");
            if ui.link(format!("#{c}")).clicked() {
                go = Some(c);
            }
        }
        if let Some(s) = node.sibling {
            ui.label("· next sibling");
            if ui.link(format!("#{s}")).clicked() {
                go = Some(s);
            }
        }
    });
    ui.label(format!("depth {} · {} objects below", info.depth[n], info.end[n] - n - 1));

    ui.separator();
    ui.label(RichText::new(format!("Eval flags 0x{:x}", node.flags)).strong());
    for (bit, text) in FLAGS {
        if node.flags & bit != 0 {
            ui.label(format!("  0x{bit:x}  {text}"));
        }
    }
    let other = node.flags & !FLAGS.iter().fold(0, |a, (b, _)| a | b);
    if other != 0 {
        ui.label(format!("  0x{other:x}  not used by the walks"));
    }
    match info.record[n] {
        Some(r) => ui.label(format!("Motion record {r}")),
        None => ui.label("No motion record (flag 0x40): keeps its own transform"),
    };

    ui.separator();
    ui.label(RichText::new("Transform").strong());
    egui::Grid::new("transform").num_columns(2).show(ui, |ui| {
        ui.label("position");
        ui.label(vec3(node.pos));
        ui.end_row();
        if node.flags & 0x400 != 0 {
            let q = node.quat;
            ui.label("quaternion");
            ui.label(format!("{:.4}, {:.4}, {:.4}, {:.4}", q[0], q[1], q[2], q[3]));
        } else {
            let deg = node.ang.map(|a| a as f32 * 360.0 / 65536.0);
            ui.label(if node.flags & 0x20 != 0 { "angles (ZXY)" } else { "angles (XYZ)" });
            ui.label(format!("{:.2}°, {:.2}°, {:.2}°", deg[0], deg[1], deg[2]))
                .on_hover_text(format!("raw 0x{:x}, 0x{:x}, 0x{:x} (0x10000 per turn)", node.ang[0], node.ang[1], node.ang[2]));
        }
        ui.end_row();
        ui.label("scale");
        ui.label(vec3(node.scl));
        ui.end_row();
        ui.label("origin now");
        ui.label(match joint {
            Some(j) => vec3(j),
            None => "not reached by the walk".to_string(),
        });
        ui.end_row();
    });

    ui.separator();
    let Some(mi) = node.model else {
        ui.label("No model: this object only transforms its children.");
        return go;
    };
    let m = &tree.models[mi];
    ui.label(RichText::new(format!("Model {mi}")).strong());
    if info.users[mi] > 1 {
        ui.label(format!("shared by {} objects", info.users[mi]));
    }
    ui.label(format!("bounding sphere: centre {}, radius {:.3}", vec3(m.center), m.radius));
    if let Some(d) = drawn {
        ui.label(format!("{d} triangles drawn by this object in the current pose"));
    }

    ui.add_space(4.0);
    ui.label(RichText::new(format!("Vertex chunks ({})", m.vertex.len())).strong());
    if m.vertex.is_empty() {
        ui.label("  none: the polygon chunks use vertices other objects wrote");
    }
    for c in &m.vertex {
        let count = c.verts.len();
        let text = if c.kind == 0x2C || c.kind == 0x25 {
            let nfs: Vec<u32> = c.verts.iter().filter_map(|v| v.nf).collect();
            let (lo, hi) = (nfs.iter().map(|f| f & 0xFFFF).min().unwrap_or(0), nfs.iter().map(|f| f & 0xFFFF).max().unwrap_or(0));
            let wmin = nfs.iter().map(|f| f >> 16).min().unwrap_or(0) as f32 / 255.0;
            let wmax = nfs.iter().map(|f| f >> 16).max().unwrap_or(0) as f32 / 255.0;
            format!(
                "0x{:02x} weighted · {} · {count} vertices · entries {}+{lo}..{} · weights {wmin:.2}–{wmax:.2}",
                c.kind,
                if c.flags == 0 { "overwrite" } else { "add" },
                c.index,
                c.index as u32 + hi
            )
        } else {
            let what = match c.kind {
                0x22 => "position",
                0x23 => "position, colour",
                0x29 => "position, normal",
                0x2A => "position, normal, colour",
                _ => "vertices",
            };
            format!("0x{:02x} {what} · {count} vertices · entries {}..{}", c.kind, c.index, c.index as usize + count.saturating_sub(1))
        };
        ui.label(RichText::new(format!("  {text}")).monospace());
    }

    ui.add_space(4.0);
    ui.label(RichText::new(format!("Polygon chunks ({})", m.poly.len())).strong());
    for p in &m.poly {
        match p {
            Poly::Blend(c) => {
                ui.label(RichText::new(format!("  blend mode 0x{:02x}", c >> 8)).monospace());
            }
            Poly::CacheStore(id) => {
                ui.label(RichText::new(format!("  store the rest of the list as {id} (not drawn now)")).monospace());
            }
            Poly::CacheDraw(id) => {
                ui.label(RichText::new(format!("  draw stored list {id}")).monospace());
            }
            Poly::Tiny { attr, tex } => {
                let id = (tex & 0x1FFF) as usize;
                let name = model.block.textures.get(id).map(String::as_str).unwrap_or("?");
                let size = model.textures.get(id).and_then(|t| t.as_ref()).map(|t| format!(" {}x{}", t.width, t.height)).unwrap_or_default();
                let mut wrap = Vec::new();
                for (bit, w) in [(0x2000, "clamp S"), (0x8000, "mirror S"), (0x1000, "clamp T"), (0x4000, "mirror T")] {
                    if attr & bit != 0 {
                        wrap.push(w);
                    }
                }
                let wrap = if wrap.is_empty() { String::new() } else { format!(" · {}", wrap.join(", ")) };
                ui.label(RichText::new(format!("  texture {id} {name}{size}{wrap} · attr 0x{attr:04x}")).monospace());
            }
            Poly::Material { attr, diffuse, ambient, specular } => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("  material 0x{:02x}", attr & 0xFF)).monospace());
                    for (label, c) in [("diffuse", diffuse), ("ambient", ambient), ("specular", specular)] {
                        if let Some(c) = c {
                            ui.label(RichText::new(format!("{label} #{:02x}{:02x}{:02x}{:02x}", c[0], c[1], c[2], c[3])).monospace());
                            color_chip(ui, *c);
                        }
                    }
                });
            }
            Poly::Strip { kind, flags, strips } => {
                let tris: usize = strips.iter().map(|s| s.verts.len().saturating_sub(2)).sum();
                let uv = match kind {
                    0x40 => "no UV",
                    0x41 => "UV/256",
                    _ => "UV/1024",
                };
                let alpha = if flags & 8 != 0 { " · use alpha" } else { "" };
                ui.label(RichText::new(format!("  strips 0x{kind:02x} ({uv}) · {} strips · {tris} triangles · flags 0x{flags:02x}{alpha}", strips.len())).monospace());
            }
            Poly::OtherStrip(kind) => {
                ui.label(RichText::new(format!("  strips 0x{kind:02x} (not drawn by this viewer)")).monospace());
            }
        }
    }
    go
}

#[cfg(test)]
mod tests {
    use super::TreeInfo;

    #[test]
    fn subtrees_are_index_ranges() {
        let info = TreeInfo::new(&crate::ninja::njcm::tests::sample());
        assert_eq!(info.depth, vec![0, 1, 2, 1, 2]);
        assert_eq!(info.end, vec![5, 3, 3, 5, 5]);
    }
}
