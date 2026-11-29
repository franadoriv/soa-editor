//! The Scene document: a scene's map file drawn with every object where the game places it, a list of the
//! objects, and the one selected, whose position, rotation, scale and treasure entry can be changed, which
//! can be duplicated, and all of it saved into the project (`project.rs`, `maps/<map>.txt`; the build writes
//! the changed map for the PC port, `map_file.rs`).
//!
//! A map (`field/aNNNx.mld`, loaded for scene `meNNNx` by mapStartSceneLoads) is an MLD whose 0x68-byte
//! records are the scene's objects (`MapRecord`, include/game/field/map_scene.h): id +4, a value list +0x10
//! (count, then words), the model list +0x14, a name +0x24, then position +0x44, rotation in degrees +0x50
//! and scale +0x5C, three floats each. mapInitTaskFromRecord copies them into the object's work (the angles
//! times 65536/360) and takes the record's first model (mldRecordGetModelByIndex(…, 0)). The id is the
//! number scripts use (`OP_TREASURE(4113)`, the block `::M04113::`).
//!
//! **[I]** The angles are applied in the order the editor's model walk uses for objects (Z, Y, X); the
//! objects seen so far turn about Y only, where the order does not matter.

use crate::gpu;
use crate::gvr::Texture;
use crate::project::{Field, MapChanges, MapEdit};
use crate::ninja::motion::Rot;
use crate::ninja::pose::{self, Local, Mark, Tri};
use crate::render::{self, Camera, Options, NO_OBJECT};
use crate::scene::ModelFile;
use crate::theme;
use eframe::egui::{self, Color32, RichText};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct SceneObject {
    pub record: usize,
    pub id: u32,
    pub name: String,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub scale: [f32; 3],
    /// The record's value list.
    pub values: Vec<i32>,
    /// Triangles its model has (0 when it has none: a trigger zone, a manager).
    pub triangles: usize,
    /// Position, rotation and scale as the disc has them (a new object's: its template's).
    pub orig: [[f32; 3]; 3],
    pub orig_values: Vec<i32>,
    /// A new object: the id of the object it is a copy of.
    pub copy_of: Option<u32>,
    /// Its model's triangles in the model's own space (owner and node: the object's index).
    local: Vec<Tri>,
}

impl SceneObject {
    fn field(&self, f: Field) -> [f32; 3] {
        match f {
            Field::Position => self.pos,
            Field::Rotation => self.rot,
            Field::Scale => self.scale,
        }
    }

    fn field_mut(&mut self, f: Field) -> &mut [f32; 3] {
        match f {
            Field::Position => &mut self.pos,
            Field::Rotation => &mut self.rot,
            Field::Scale => &mut self.scale,
        }
    }

    fn orig(&self, f: Field) -> [f32; 3] {
        self.orig[Field::ALL.iter().position(|&g| g == f).unwrap()]
    }

    pub fn changed(&self) -> bool {
        Field::ALL.iter().any(|&f| self.field(f) != self.orig(f)) || self.values != self.orig_values
    }

    /// Its triangles where the object stands.
    fn world(&self) -> impl Iterator<Item = Tri> + '_ {
        let angle = |deg: f32| (deg * 65536.0 / 360.0) as i32;
        let m = Local { pos: self.pos, rot: Rot::Angles(self.rot.map(angle)), scl: self.scale, zxy: false }.matrix();
        self.local.iter().map(move |t| {
            let mut t = *t;
            for v in &mut t.v {
                v.pos = pose::point(&m, v.pos);
                let n = pose::vector(&m, v.nrm);
                let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-6);
                v.nrm = n.map(|c| c / l);
            }
            t
        })
    }

    /// The treasure entry OP_TREASURE reads for this object: value 8 when there are more than 8.
    pub fn treasure(&self) -> Option<usize> {
        (self.name == "treasure").then(|| self.values.get(8).map(|&v| v as usize)).flatten()
    }
}

/// What the Scene document asks the rest of the editor to do.
pub enum SceneAction {
    /// Open the scene's script at the event block of this object.
    OpenBlock(u32),
    /// Keep these changes of the map (its file name) in the project and build it.
    Save(String, MapChanges),
    /// Add to the scene's script an event block for new object `id`, a copy of `from`'s, with the treasure
    /// flag changed (old, new) for a chest.
    AddBlock { id: u32, from: u32, flag: Option<(usize, usize)> },
    /// Start the scene in the PC port.
    Play,
}

pub struct SceneState {
    root: PathBuf,
    /// The scene typed or opened (`me101b`), and the map file shown.
    pub input: String,
    pub scene: Option<String>,
    map: Option<PathBuf>,
    pub objects: Vec<SceneObject>,
    tris: Vec<Tri>,
    textures: Vec<Option<Arc<Texture>>>,
    pub selected: Option<usize>,
    cam: Option<Camera>,
    /// The picture's size: in pixels on the graphics card, in points on the CPU.
    size: (usize, usize),
    /// The picture: drawn on the graphics card (its triangles there need sending again when
    /// `mesh_dirty`), or on the CPU (with the object of every pixel).
    gpu: Option<gpu::Viewport>,
    shown: Option<egui::TextureId>,
    mesh_dirty: bool,
    texture: Option<egui::TextureHandle>,
    ids: Vec<u32>,
    /// Pictures drawn, and the last object found under the pointer (pixel, picture, object).
    draws: u64,
    hover: Option<((usize, usize), u64, Option<usize>)>,
    dirty: bool,
    error: Option<String>,
    filter: String,
    /// The backdrops (`is_backdrop`) with their bounds, and those not drawn: the camera is outside them.
    backdrops: Vec<(usize, [f32; 3], [f32; 3])>,
    hidden: Vec<usize>,
    scroll_to_selected: bool,
    /// Ids of the objects that have an event block in the scene's script.
    pub blocks: Vec<u32>,
    /// The changes as the project last kept them, and what the last save said.
    saved: MapChanges,
    pub status: Option<(bool, String)>,
    /// Play was pressed with unsaved changes: play once they are saved.
    pub play_after_save: bool,
}

fn be32(d: &[u8], o: usize) -> u32 {
    d.get(o..o + 4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn f3(d: &[u8], o: usize) -> [f32; 3] {
    [0, 1, 2].map(|k| f32::from_bits(be32(d, o + 4 * k)))
}

impl Default for SceneState {
    fn default() -> Self {
        SceneState {
            root: PathBuf::new(),
            input: String::new(),
            scene: None,
            map: None,
            objects: Vec::new(),
            tris: Vec::new(),
            textures: Vec::new(),
            selected: None,
            cam: None,
            size: (0, 0),
            gpu: None,
            shown: None,
            mesh_dirty: true,
            texture: None,
            ids: Vec::new(),
            draws: 0,
            hover: None,
            dirty: false,
            error: None,
            filter: String::new(),
            backdrops: Vec::new(),
            hidden: Vec::new(),
            scroll_to_selected: false,
            blocks: Vec::new(),
            saved: MapChanges::default(),
            status: None,
            play_after_save: false,
        }
    }
}

impl SceneState {
    pub fn set_root(&mut self, files: &Path) {
        self.root = files.to_path_buf();
    }

    /// Draw on the graphics card from now on.
    pub fn set_gpu(&mut self, gpu: Arc<gpu::Gpu>) {
        self.gpu = Some(gpu::Viewport::new(gpu));
        self.mesh_dirty = true;
        self.dirty = true;
    }

    /// Forget the map (and its changes), keeping the disc's folder and the graphics card.
    pub fn clear(&mut self) {
        let root = std::mem::take(&mut self.root);
        let gpu = self.gpu.take();
        *self = SceneState::default();
        self.root = root;
        self.gpu = gpu;
    }

    /// The map file of `field/` whose name is `name`, whatever the case.
    fn find(&self, name: &str) -> Option<PathBuf> {
        let dir = self.root.join("field");
        std::fs::read_dir(&dir).ok()?.filter_map(|e| e.ok()).map(|e| e.path()).find(|p| {
            p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
        })
    }

    /// Open the map of scene `scene` (`me101b`), which is `map` (`field/a101b.mld`, or another scene's map
    /// for a new scene); `blocks` are the ids with an event block in its script.
    pub fn open(&mut self, scene: &str, map: &str, blocks: Vec<u32>, edits: MapChanges) {
        let file = map.rsplit('/').next().unwrap_or(map);
        self.input = scene.to_string();
        self.blocks = blocks;
        let Some(path) = self.find(file) else {
            self.error = Some(format!("no {file} in the disc's field folder"));
            return;
        };
        if self.map.as_deref() == Some(path.as_path()) && self.scene.as_deref() == Some(scene) {
            return;
        }
        match load(&path) {
            Ok((objects, textures)) => {
                self.objects = objects;
                self.textures = textures;
                for &(id, from) in &edits.copies {
                    if let Some(i) = self.objects.iter().position(|o| o.id == from) {
                        let copy = self.copy_object(i, id);
                        self.objects.push(copy);
                    }
                }
                self.renumber();
                for e in &edits.fields {
                    if let Some(o) = self.objects.iter_mut().find(|o| o.id == e.id) {
                        *o.field_mut(e.field) = e.value;
                    }
                }
                for &(id, k, v) in &edits.values {
                    if let Some(slot) = self.objects.iter_mut().find(|o| o.id == id).and_then(|o| o.values.get_mut(k)) {
                        *slot = v;
                    }
                }
                self.rebuild();
                self.cam = self.framing();
                self.saved = edits;
                self.status = None;
                self.selected = None;
                self.scene = Some(scene.to_string());
                self.map = Some(path);
                self.error = None;
                self.dirty = true;
            }
            Err(e) => self.error = Some(format!("{}: {e}", path.display())),
        }
    }

    /// The map's file name (`a101b.mld`).
    pub fn map_name(&self) -> Option<String> {
        Some(self.map.as_ref()?.file_name()?.to_string_lossy().to_ascii_lowercase())
    }

    /// Every new object, and every field and value that differs from the disc.
    pub fn edits(&self) -> MapChanges {
        let mut out = MapChanges::default();
        for o in &self.objects {
            if let Some(from) = o.copy_of {
                out.copies.push((o.id, from));
            }
            for f in Field::ALL {
                if o.field(f) != o.orig(f) {
                    out.fields.push(MapEdit { id: o.id, field: f, value: o.field(f) });
                }
            }
            for (k, (v, w)) in o.values.iter().zip(&o.orig_values).enumerate() {
                if v != w {
                    out.values.push((o.id, k, *v));
                }
            }
        }
        out
    }

    /// A new object: a copy of object `i` (as the disc has it, so that its changes are recorded) with id `id`.
    fn copy_object(&self, i: usize, id: u32) -> SceneObject {
        let t = &self.objects[i];
        SceneObject {
            record: self.objects.len(),
            id,
            name: t.name.clone(),
            pos: t.orig[0],
            rot: t.orig[1],
            scale: t.orig[2],
            values: t.orig_values.clone(),
            triangles: t.triangles,
            orig: t.orig,
            orig_values: t.orig_values.clone(),
            copy_of: Some(t.copy_of.unwrap_or(t.id)),
            local: t.local.clone(),
        }
    }

    /// Give every triangle its object's index again (after objects were added or removed).
    fn renumber(&mut self) {
        for (i, o) in self.objects.iter_mut().enumerate() {
            for t in &mut o.local {
                t.owner = i as u16;
                for v in &mut t.v {
                    v.node = i as u16;
                }
            }
        }
    }

    /// Duplicate object `i`: the copy takes the next free id and stands a little aside.
    fn duplicate(&mut self, i: usize) {
        let mut id = self.objects[i].id + 1;
        while self.objects.iter().any(|o| o.id == id) {
            id += 1;
        }
        let mut copy = self.copy_object(i, id);
        copy.pos = self.objects[i].pos;
        copy.pos[0] += 20.0;
        copy.rot = self.objects[i].rot;
        copy.scale = self.objects[i].scale;
        copy.values = self.objects[i].values.clone();
        self.objects.push(copy);
        self.renumber();
        let n = self.objects.len() - 1;
        self.select(Some(n), true);
    }

    /// After the project kept the changes.
    pub fn saved(&mut self, edits: MapChanges, status: Result<String, String>) {
        if status.is_ok() {
            self.saved = edits;
        }
        self.status = Some(match status {
            Ok(m) => (true, m),
            Err(e) => (false, e),
        });
    }

    /// All the triangles where the objects stand now, the selected one marked.
    fn rebuild(&mut self) {
        let sel = self.selected;
        self.tris.clear();
        self.backdrops.clear();
        for (i, o) in self.objects.iter().enumerate() {
            let world: Vec<Tri> = o.world().collect();
            if let Some((lo, hi)) = pose::bounds(&world)
                && is_backdrop(o, lo, hi)
            {
                self.backdrops.push((i, lo, hi));
                if self.hidden.contains(&i) {
                    continue;
                }
            }
            self.tris.extend(world.into_iter().map(|mut t| {
                for v in &mut t.v {
                    v.mark = if Some(v.node as usize) == sel { 1.0 } else { 0.0 };
                }
                t
            }));
        }
        self.mesh_dirty = true;
        self.dirty = true;
    }

    /// Hide the backdrops the camera is outside of (seen from outside, a sky hides the whole map), show
    /// those it is inside of.
    fn update_backdrops(&mut self) {
        let Some(eye) = self.cam.map(|c| c.eye()) else { return };
        let hidden: Vec<usize> = self
            .backdrops
            .iter()
            .filter(|(_, lo, hi)| !(0..3).all(|k| eye[k] >= lo[k] && eye[k] <= hi[k]))
            .map(|b| b.0)
            .collect();
        if hidden != self.hidden {
            self.hidden = hidden;
            self.rebuild();
        }
    }

    /// Select the object with this id and turn the camera to it.
    pub fn select_id(&mut self, id: u32) -> bool {
        let Some(i) = self.objects.iter().position(|o| o.id == id) else {
            self.error = Some(format!("no object {id} in this map"));
            return false;
        };
        self.select(Some(i), true);
        true
    }

    fn select(&mut self, i: Option<usize>, focus: bool) {
        self.selected = i;
        self.scroll_to_selected = true;
        self.rebuild();
        if focus
            && let (Some(i), Some(cam)) = (i, self.cam.as_mut())
        {
            let own: Vec<Tri> = self.tris.iter().filter(|t| t.owner as usize == i).copied().collect();
            let radius = pose::bounds(&own).map_or(20.0, |(lo, hi)| (0..3).map(|k| (hi[k] - lo[k]) * 0.5).fold(0.0, f32::max));
            cam.target = self.objects[i].pos;
            cam.dist = (radius * 6.0).clamp(40.0, 400.0);
        }
        self.dirty = true;
    }

    fn options(&self) -> Options {
        Options { highlight: self.selected.is_some(), pick_drawn: true, ..Options::default() }
    }

    fn redraw(&mut self, ctx: &egui::Context) {
        self.dirty = false;
        let (Some(cam), (w, h)) = (self.cam, self.size) else { return };
        if w < 8 || h < 8 {
            return;
        }
        self.update_backdrops();
        self.draws += 1;
        let opts = self.options();
        if let Some(vp) = &mut self.gpu {
            if self.mesh_dirty {
                vp.set_mesh(&self.tris, &self.textures);
                self.mesh_dirty = false;
            }
            self.shown = Some(vp.draw(&cam, [w as u32, h as u32], opts));
            self.ids.clear();
            return;
        }
        let frame = render::render(&self.tris, &self.textures, &cam, w, h, opts);
        let image = egui::ColorImage::from_rgba_unmultiplied([w, h], &frame.rgba);
        match &mut self.texture {
            Some(t) => t.set(image, egui::TextureOptions::LINEAR),
            None => self.texture = Some(ctx.load_texture("scene-viewport", image, egui::TextureOptions::LINEAR)),
        }
        self.ids = frame.ids;
    }

    /// The object under a point of the picture: from the CPU's ids, or a ray through the triangles.
    fn object_at(&mut self, rect: egui::Rect, pos: egui::Pos2) -> Option<usize> {
        let (w, h) = self.size;
        if w == 0 || h == 0 || !rect.contains(pos) {
            return None;
        }
        let x = (((pos.x - rect.min.x) / rect.width() * w as f32) as usize).min(w - 1);
        let y = (((pos.y - rect.min.y) / rect.height() * h as f32) as usize).min(h - 1);
        if !self.ids.is_empty() {
            let id = *self.ids.get(y * w + x)?;
            return (id != NO_OBJECT).then_some(id as usize);
        }
        if let Some((at, draw, hit)) = self.hover
            && at == (x, y)
            && draw == self.draws
        {
            return hit;
        }
        let cam = self.cam?;
        let hit = render::pick(&self.tris, &self.textures, &cam, w, h, x, y, self.options()).map(|i| i as usize);
        self.hover = Some(((x, y), self.draws, hit));
        hit
    }

    /// Changes not kept in the project yet.
    pub fn unsaved(&self) -> bool {
        self.edits() != self.saved
    }

    /// The Outliner: the map's objects, filtered; a click selects one and turns the camera to it.
    pub fn outliner_ui(&mut self, ui: &mut egui::Ui) {
        if self.objects.is_empty() {
            ui.label(RichText::new("No scene open.").color(theme::TEXT_DIM));
            return;
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(self.scene.clone().unwrap_or_default()).strong());
            if let Some(m) = self.map_name() {
                ui.label(RichText::new(m).color(theme::TEXT_DIM));
            }
            ui.label(RichText::new(format!("{} objects", self.objects.len())).color(theme::TEXT_DIM));
        });
        ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("🔍 filter: id or type").desired_width(f32::INFINITY));
        let filter = self.filter.to_ascii_lowercase();
        let mut pick = None;
        egui::ScrollArea::vertical().id_salt("scene-list").auto_shrink(false).show(ui, |ui| {
            ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
            for (i, o) in self.objects.iter().enumerate() {
                let mark = if o.copy_of.is_some() { "+ " } else if o.changed() { "● " } else { "  " };
                let label = format!("{mark}{:>5}  {}", o.id, o.name);
                if !filter.is_empty() && !label.to_ascii_lowercase().contains(&filter) {
                    continue;
                }
                let color = if o.copy_of.is_some() {
                    theme::GREEN
                } else if o.changed() {
                    theme::ORANGE
                } else if o.triangles == 0 {
                    theme::TEXT_DIM
                } else {
                    theme::TEXT
                };
                let r = ui.selectable_label(self.selected == Some(i), RichText::new(label).monospace().color(color));
                if self.scroll_to_selected && self.selected == Some(i) {
                    r.scroll_to_me(Some(egui::Align::Center));
                }
                if r.clicked() {
                    pick = Some(i);
                }
            }
            });
        });
        self.scroll_to_selected = false;
        if let Some(i) = pick {
            self.select(Some(i), true);
        }
    }

    /// The Details: the selected object's record, position, rotation, scale and treasure entry; Duplicate,
    /// Remove, Revert; its event block; Save to project and Play.
    pub fn details_ui(&mut self, ui: &mut egui::Ui) -> Option<SceneAction> {
        let mut action = None;
        if self.objects.is_empty() {
            ui.label(RichText::new("No scene open.").color(theme::TEXT_DIM));
            return None;
        }
        let mut moved = false;
        let (mut duplicate, mut remove) = (None, None);
        let chests: Vec<(u32, Option<usize>)> = self.objects.iter().map(|o| (o.id, o.treasure())).collect();
        let sel = self.selected;
        egui::ScrollArea::vertical().id_salt("scene-details").auto_shrink(false).show(ui, |ui| {
            if let Some(o) = sel.and_then(|i| self.objects.get_mut(i)) {
                ui.label(RichText::new(format!("{}  {}", o.id, o.name)).heading().strong());
                ui.label(RichText::new(match o.copy_of {
                    Some(from) => format!("new object, a copy of {from}"),
                    None if o.changed() => "changed from the disc".to_string(),
                    None => "as on the disc".to_string(),
                }).color(theme::TEXT_DIM));
                crate::workspace::section(ui, "Transform");
                egui::Grid::new("scene-object").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                    for (f, label, speed) in [(Field::Position, "Position", 0.5), (Field::Rotation, "Rotation (°)", 1.0), (Field::Scale, "Scale", 0.01)] {
                        ui.label(label);
                        ui.horizontal(|ui| {
                            let orig = o.orig(f);
                            let value = o.field_mut(f);
                            for (k, axis) in ["X", "Y", "Z"].iter().enumerate() {
                                let changed = value[k] != orig[k];
                                let tint = [Color32::from_rgb(200, 70, 70), Color32::from_rgb(90, 170, 70), Color32::from_rgb(70, 120, 210)][k];
                                ui.label(RichText::new(*axis).small().strong().color(tint));
                                let mut d = egui::DragValue::new(&mut value[k]).speed(speed).max_decimals(2);
                                if changed {
                                    d = d.prefix("●");
                                }
                                moved |= ui.add_sized([58.0, 20.0], d).changed();
                            }
                        });
                        ui.end_row();
                    }
                });
                ui.label(RichText::new("Ctrl+drag in the picture moves it along the floor").small().color(theme::TEXT_DIM));
                crate::workspace::section(ui, "Record");
                egui::Grid::new("scene-record").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                    ui.label("record");
                    ui.label(o.record.to_string());
                    ui.end_row();
                    ui.label("triangles");
                    ui.label(if o.triangles == 0 { "none (not drawn)".to_string() } else { o.triangles.to_string() });
                    ui.end_row();
                    if !o.values.is_empty() {
                        ui.label("values");
                        ui.label(RichText::new(format!("{:?}", o.values)).small().color(theme::TEXT_DIM));
                        ui.end_row();
                    }
                    if o.name == "treasure" && o.values.len() > 8 {
                        ui.label("treasure entry");
                        if ui.add(egui::DragValue::new(&mut o.values[8]).range(0..=118)).changed() {
                            moved = true;
                        }
                        ui.end_row();
                    }
                });
                if let Some(k) = o.treasure() {
                    let what = crate::script_help::treasure(k).unwrap_or_else(|| "?".into());
                    ui.label(format!("a chest: treasure entry {k}, flag 0x{:x}: {what}", 0x800 + k));
                    let shared: Vec<String> =
                        chests.iter().filter(|(id, t)| *id != o.id && *t == Some(k)).map(|(id, _)| id.to_string()).collect();
                    if !shared.is_empty() {
                        ui.colored_label(theme::ORANGE, format!(
                            "chest {} has the same entry: they share its flag, so opening one empties the other",
                            shared.join(", ")
                        ));
                    }
                }
                crate::workspace::section(ui, "Script");
                if self.blocks.contains(&o.id) {
                    if ui.button(format!("📝 Open its block ::M{:05}::", o.id)).clicked() {
                        action = Some(SceneAction::OpenBlock(o.id));
                    }
                } else if let Some(from) = o.copy_of.filter(|f| self.blocks.contains(f)) {
                    let flag = chests.iter().find(|(id, _)| *id == from).and_then(|(_, t)| *t).zip(o.treasure());
                    if ui.button(format!("➕ Add its event block (a copy of ::M{from:05}::)")).clicked() {
                        action = Some(SceneAction::AddBlock { id: o.id, from, flag: flag.map(|(a, b)| (0x800 + a, 0x800 + b)) });
                    }
                } else {
                    ui.label(RichText::new("the scene's script has no event block for it").small().color(theme::TEXT_DIM));
                }
                crate::workspace::section(ui, "Object");
                ui.horizontal_wrapped(|ui| {
                    if ui.button("⧉ Duplicate").on_hover_text("a new object, a copy of this one, with the next free id").clicked() {
                        duplicate = sel;
                    }
                    if o.copy_of.is_some() && ui.button("🗑 Remove").on_hover_text("remove this new object").clicked() {
                        remove = sel;
                    }
                    if o.copy_of.is_none() && o.changed() && ui.button("↺ Revert").on_hover_text("back to the disc's values").clicked() {
                        for f in Field::ALL {
                            *o.field_mut(f) = o.orig(f);
                        }
                        o.values = o.orig_values.clone();
                        moved = true;
                    }
                });
            } else {
                ui.label(RichText::new("Click an object in the picture or the Outliner.").color(theme::TEXT_DIM));
            }
            ui.separator();
            let edits = self.edits();
            let unsaved = edits != self.saved;
            let n = self.objects.iter().filter(|o| o.copy_of.is_some() || o.changed()).count();
            ui.label(RichText::new(match (n, unsaved) {
                (0, _) => "the map is as on the disc".to_string(),
                (n, true) => format!("{n} objects changed, not saved"),
                (n, false) => format!("{n} objects changed, saved in the project"),
            }).color(if unsaved { theme::ORANGE } else { theme::TEXT_DIM }));
            ui.horizontal(|ui| {
                if ui.add_enabled(unsaved, egui::Button::new("💾 Save to project")).on_hover_text("keep the changes in maps/<map>.txt and write the changed map for the PC port").clicked()
                    && let Some(map) = self.map_name()
                {
                    action = Some(SceneAction::Save(map, edits.clone()));
                }
                if ui.button("▶ Play").on_hover_text("save, then start this scene in the PC port").clicked() {
                    if unsaved && let Some(map) = self.map_name() {
                        action = Some(SceneAction::Save(map, edits.clone()));
                        self.play_after_save = true;
                    } else {
                        action = Some(SceneAction::Play);
                    }
                }
            });
            if let Some((ok, msg)) = &self.status {
                ui.colored_label(if *ok { theme::GREEN } else { theme::RED }, msg);
            }
        });
        if moved {
            self.rebuild();
        }
        if let Some(i) = duplicate {
            self.duplicate(i);
        }
        if let Some(i) = remove {
            self.objects.remove(i);
            self.renumber();
            self.select(None, false);
        }
        action
    }

    /// The picture: a click selects, a drag turns the camera, a right drag moves it, the wheel zooms, and
    /// Ctrl+drag moves the selected object along the floor.
    pub fn viewport_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(e) = &self.error {
            ui.colored_label(theme::RED, e);
        }
        if self.objects.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.label("Open a scene: choose a script in Content and press 🗺 Map, or right-click an object's number in its Lua.")
            });
            return;
        }
        let avail = ui.available_size();
        // on the graphics card the picture has the screen's pixels
        let scale = if self.gpu.is_some() { ui.ctx().pixels_per_point() } else { 1.0 };
        let size = ((avail.x * scale).round().max(16.0) as usize, (avail.y * scale).round().max(16.0) as usize);
        if size != self.size {
            self.size = size;
            self.dirty = true;
        }
        if self.dirty {
            self.redraw(ui.ctx());
        }
        let image = match (self.shown, &self.texture) {
            (Some(id), _) if self.gpu.is_some() => egui::Image::new(egui::load::SizedTexture::new(id, avail)),
            (_, Some(tex)) => egui::Image::new(tex),
            _ => return,
        };
        let resp = ui.add(image.fit_to_exact_size(avail).sense(egui::Sense::click_and_drag()));
        let hovered = resp.hover_pos().and_then(|p| self.object_at(resp.rect, p));
        if resp.clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            let hit = self.object_at(resp.rect, p);
            self.select(hit, false);
        }
        let painter = ui.painter_at(resp.rect);
        painter.text(
            resp.rect.left_top() + egui::vec2(10.0, 8.0),
            egui::Align2::LEFT_TOP,
            "drag: turn   right drag: move   wheel: zoom   Ctrl+drag: move the object",
            egui::FontId::proportional(11.0),
            Color32::from_white_alpha(110),
        );
        if let Some(i) = hovered {
            let o = &self.objects[i];
            painter.text(
                resp.rect.left_bottom() + egui::vec2(10.0, -8.0),
                egui::Align2::LEFT_BOTTOM,
                format!("object {} ({})", o.id, o.name),
                egui::FontId::proportional(14.0),
                Color32::from_rgb(230, 230, 230),
            );
        }
        let ctrl = ui.input(|i| i.modifiers.command);
        let d = resp.drag_delta();
        if ctrl
            && resp.dragged_by(egui::PointerButton::Primary)
            && d != egui::Vec2::ZERO
            && let (Some(i), Some(cam)) = (self.selected, self.cam)
        {
            // along the floor: right and away from the camera
            let eye = cam.eye();
            let f = [cam.target[0] - eye[0], cam.target[2] - eye[2]];
            let len = (f[0] * f[0] + f[1] * f[1]).sqrt().max(1e-6);
            let (fx, fz) = (f[0] / len, f[1] / len);
            let k = cam.dist * 0.002;
            let o = &mut self.objects[i];
            o.pos[0] += (fz * d.x - fx * d.y) * k;
            o.pos[2] += (-fx * d.x - fz * d.y) * k;
            self.rebuild();
        } else if let Some(cam) = self.cam.as_mut() {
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
    }

    /// Frame the whole map again.
    pub fn reset_view(&mut self) {
        self.cam = self.framing();
        self.dirty = true;
    }

    /// The camera that shows the map from above, framed on what is not a backdrop (all of it when nothing
    /// else is left), so that the playable part fills the picture.
    fn framing(&self) -> Option<Camera> {
        let near: Vec<Tri> = self.tris.iter().filter(|t| !self.backdrops.iter().any(|b| b.0 == t.owner as usize)).copied().collect();
        let (lo, hi) = pose::bounds(&near).or_else(|| pose::bounds(&self.tris))?;
        let mut cam = Camera::frame(lo, hi);
        cam.pitch = 0.8;
        Some(cam)
    }
}

/// **[I]** A backdrop: a `walluv` record (a sky or a sea around the whole map, read so from the name and
/// the size) or any record more than 2000 units across.
fn is_backdrop(o: &SceneObject, lo: [f32; 3], hi: [f32; 3]) -> bool {
    o.name == "walluv" || (0..3).any(|k| hi[k] - lo[k] > 2000.0)
}

/// The map's objects, all their triangles in the scene (each triangle's owner and vertices' node are the
/// object's index) and the textures, every model's list after the previous ones.
fn load(path: &Path) -> Result<(Vec<SceneObject>, Vec<Option<Arc<Texture>>>), String> {
    let mut file = ModelFile::open(path)?;
    let records: Vec<(usize, usize, Option<usize>)> =
        file.mld.records.iter().map(|r| (r.index, r.offset, r.models.first().copied().flatten())).collect();
    let mut objects = Vec::new();
    let mut textures: Vec<Option<Arc<Texture>>> = Vec::new();
    for (index, off, model) in records {
        let d = &file.data;
        let values_at = be32(d, off + 0x10) as usize;
        let count = if values_at != 0 { (be32(d, values_at) as usize).min(64) } else { 0 };
        let values: Vec<i32> = (0..count).map(|k| be32(d, values_at + 4 + 4 * k) as i32).collect();
        let name_bytes = &d[off + 0x24..off + 0x34];
        let name: String = name_bytes.iter().take_while(|&&c| c != 0).map(|&c| c as char).collect();
        let mut o = SceneObject {
            record: index,
            id: be32(d, off + 4),
            name,
            pos: f3(d, off + 0x44),
            rot: f3(d, off + 0x50),
            scale: f3(d, off + 0x5C),
            orig_values: values.clone(),
            values,
            triangles: 0,
            orig: [[0.0; 3]; 3],
            copy_of: None,
            local: Vec::new(),
        };
        o.orig = [o.pos, o.rot, o.scale];
        let me = objects.len();
        if let Some(block) = model
            && let Ok(loaded) = file.model(block)
            && let Ok(posed) = pose::build(&loaded.tree, None, Mark::None)
        {
            let base = textures.len() as u16;
            textures.extend(loaded.textures.iter().cloned());
            for mut t in posed.tris {
                for v in &mut t.v {
                    v.node = me as u16;
                    v.mark = 0.0;
                }
                t.tex = t.tex.map(|k| k + base);
                t.owner = me as u16;
                o.local.push(t);
            }
            o.triangles = o.local.len();
        }
        objects.push(o);
    }
    Ok((objects, textures))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the user's extracted disc only: the chests of the first room (ids, positions, treasure entries
    /// as the script's flags give them; no game text here).
    #[test]
    fn first_room_chests() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/disc-extract/files/field/a101b.mld");
        if !path.is_file() {
            return;
        }
        let (objects, _) = load(&path).unwrap();
        let chest = objects.iter().find(|o| o.id == 4113).unwrap();
        assert_eq!((chest.name.as_str(), chest.pos, chest.treasure()), ("treasure", [-40.0, 16.0, -125.0], Some(34)));
        assert!(chest.triangles > 0 && chest.world().all(|t| objects[t.owner as usize].id == 4113));
        // moved 10 along x, its triangles move with it
        let mut moved = SceneObject {
            pos: [-30.0, 16.0, -125.0],
            local: chest.local.clone(),
            orig: chest.orig,
            values: vec![],
            orig_values: vec![],
            name: String::new(),
            copy_of: None,
            ..*chest
        };
        let dx = moved.world().zip(chest.world()).map(|(a, b)| a.v[0].pos[0] - b.v[0].pos[0]).fold(0.0f32, f32::max);
        assert!((dx - 10.0).abs() < 1e-3 && moved.changed());
        moved.pos = moved.orig[0];
        assert!(!moved.changed());
        let entries: Vec<(u32, Option<usize>)> = objects.iter().filter(|o| o.name == "treasure").map(|o| (o.id, o.treasure())).collect();
        assert_eq!(entries, vec![(4110, Some(36)), (4111, Some(37)), (4112, Some(35)), (4113, Some(34))]);
    }

    fn write_png(path: &Path, w: usize, h: usize, rgba: &[u8]) {
        let f = std::fs::File::create(path).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w as u32, h as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.write_header().unwrap().write_image_data(rgba).unwrap();
    }

    /// With the user's extracted disc and a graphics adapter only: the card draws the first room, chest
    /// 4113 selected, as the CPU renderer does. Textures differ by their filtering (nearest on the CPU,
    /// bilinear with mipmaps on the card) and edges by multisampling; both pictures are written to
    /// build/editor-tests/ for looking at.
    #[test]
    fn the_card_draws_what_the_cpu_draws() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let Some(files) = ["extracted/GEAE8P/files", "build/disc-extract/files"].iter().map(|d| base.join(d)).find(|d| d.join("field/a101b.mld").is_file()) else {
            return;
        };
        let Some(gpu) = crate::gpu::Gpu::headless() else { return };
        let mut s = SceneState::default();
        s.set_root(&files);
        s.open("me101b", "field/a101b.mld", Vec::new(), MapChanges::default());
        assert!(s.select_id(4113));
        let (cam, opts, (w, h)) = (s.cam.unwrap(), s.options(), (640, 360));
        let t0 = std::time::Instant::now();
        let cpu = render::render(&s.tris, &s.textures, &cam, w, h, opts).rgba;
        let t1 = std::time::Instant::now();
        let hit = render::pick(&s.tris, &s.textures, &cam, w, h, w / 2, h / 2, opts);
        eprintln!("{} triangles: CPU picture {:?}, one pick {:?} (hit {hit:?})", s.tris.len(), t1 - t0, t1.elapsed());
        let mut vp = crate::gpu::Viewport::new(gpu);
        vp.set_mesh(&s.tris, &s.textures);
        let card = vp.picture(&cam, [w as u32, h as u32], opts);
        let out = base.join("build/editor-tests");
        std::fs::create_dir_all(&out).unwrap();
        write_png(&out.join("scene-cpu.png"), w, h, &cpu);
        write_png(&out.join("scene-gpu.png"), w, h, &card);
        // compare 8x8 blocks, which filtering and edges barely move
        let block = |img: &[u8], bx: usize, by: usize| -> [f32; 3] {
            let mut sum = [0f32; 3];
            for y in by * 8..by * 8 + 8 {
                for x in bx * 8..bx * 8 + 8 {
                    for k in 0..3 {
                        sum[k] += img[(y * w + x) * 4 + k] as f32;
                    }
                }
            }
            sum.map(|v| v / 64.0)
        };
        let (mut far, mut total) = (0, 0);
        for by in 0..h / 8 {
            for bx in 0..w / 8 {
                let (a, b) = (block(&cpu, bx, by), block(&card, bx, by));
                far += ((0..3).map(|k| (a[k] - b[k]).abs()).fold(0.0, f32::max) > 40.0) as usize;
                total += 1;
            }
        }
        eprintln!("{far} of {total} 8x8 blocks differ by more than 40");
        assert!(far * 100 < total * 3, "{far} of {total} blocks differ (pictures in {})", out.display());
    }
}
