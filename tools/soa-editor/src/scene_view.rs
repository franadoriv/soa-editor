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
    material_names: Vec<String>,
    texture_base: u16,
    bindings: std::collections::BTreeMap<usize,String>,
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
        Field::ALL.iter().any(|&f| self.field(f) != self.orig(f)) || self.values != self.orig_values || !self.bindings.is_empty()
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

/// What a click in the Hierarchy asks of the rest of the editor.
pub enum Outline {
    /// Show the scene's script.
    Script,
    /// Show the interaction of this object: its event block in the scene's script.
    Interaction(u32),
}

/// What the Inspector's Interaction component is told about the selected object.
pub struct Subject {
    pub id: u32,
    /// A new object: the object it is a copy of, and for a chest its treasure flag and the copy's.
    pub copy_of: Option<u32>,
    pub flag: Option<(usize, usize)>,
}

struct HistoryEntry {
    label: String,
    edits: MapChanges,
    selected_id: Option<u32>,
}

#[derive(Default)]
struct SceneHistory {
    undo: std::collections::VecDeque<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    drag: Option<egui::Id>,
}

pub struct SceneState {
    history: SceneHistory,
    camera_before_isolation: Option<Camera>,
    root: PathBuf,
    pub project_root: PathBuf,
    imported: std::collections::HashMap<String,u16>,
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
    pub(crate) error: Option<String>,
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
            history: Default::default(),
            camera_before_isolation: None,
            project_root: Default::default(),
            imported: Default::default(),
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
        let project = std::mem::take(&mut self.project_root);
        *self = SceneState::default();
        self.root = root;
        self.project_root = project;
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
        let Some(path) = self.find(file) else {
            self.error = Some(format!("no {file} in the disc's field folder"));
            return;
        };
        if self.map.as_deref() == Some(path.as_path()) && self.scene.as_deref() == Some(scene) {
            self.blocks = blocks;
            return;
        }
        match load(&path) {
            Ok((objects, textures)) => {
                self.blocks = blocks;
                self.objects = objects;
                self.textures = textures;
                self.imported.clear();
                self.history = SceneHistory::default();
                self.camera_before_isolation = None;
                self.selected = None;
                self.hidden.clear();
                self.scroll_to_selected = false;
                self.error = self.apply_edits(&edits);
                self.rebuild();
                self.cam = self.framing();
                self.saved = edits;
                self.status = None;
                self.scene = Some(scene.to_string());
                self.map = Some(path);
                self.dirty = true;
            }
            Err(e) => self.error = Some(format!("{}: {e}", path.display())),
        }
    }

    // Start from the disc records. History stores only project edits, never meshes or pixels.
    fn apply_edits(&mut self, edits: &MapChanges) -> Option<String> {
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
        let mut texture_error = None;
        for (&(id, slot), asset) in &edits.textures {
            if let Some(obj) = self.objects.iter_mut().find(|o| o.id == id) {
                obj.bindings.insert(slot, asset.clone());
            }
            if !self.imported.contains_key(asset)
                && let Err(e) = self.reload_asset(asset)
            {
                texture_error = Some(e);
            }
        }
        texture_error
    }

    fn snapshot(&self, label: String) -> HistoryEntry {
        HistoryEntry { label, edits: self.edits(), selected_id: self.selected.map(|i| self.objects[i].id) }
    }

    fn checkpoint(&mut self, label: String, drag: Option<egui::Id>) {
        if drag.is_some() && self.history.drag == drag {
            return;
        }
        self.history.drag = drag;
        self.history.redo.clear();
        if self.history.undo.len() == 128 {
            self.history.undo.pop_front();
        }
        self.history.undo.push_back(self.snapshot(label));
    }

    pub fn finish_drag(&mut self) {
        self.history.drag = None;
    }

    pub fn history_label(&self, redo: bool) -> Option<&str> {
        let entry = if redo { self.history.redo.last() } else { self.history.undo.back() };
        entry.map(|e| e.label.as_str())
    }

    pub fn step_history(&mut self, redo: bool) {
        let entry = if redo { self.history.redo.pop() } else { self.history.undo.pop_back() };
        let Some(entry) = entry else { return };
        self.finish_drag();
        self.status = Some((true, format!("{}: {}", if redo { "Redo" } else { "Undo" }, entry.label)));
        let reverse = self.snapshot(entry.label);
        if redo {
            self.history.undo.push_back(reverse);
        } else {
            self.history.redo.push(reverse);
        }
        self.objects.retain(|o| o.copy_of.is_none());
        for o in &mut self.objects {
            [o.pos, o.rot, o.scale] = o.orig;
            o.values.clone_from(&o.orig_values);
            o.bindings.clear();
        }
        self.error = self.apply_edits(&entry.edits);
        self.hidden.clear();
        let index = entry.selected_id.and_then(|id| self.objects.iter().position(|o| o.id == id));
        self.select(index, false);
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
            out.textures.extend(o.bindings.iter().map(|(&slot,asset)| ((o.id,slot),asset.clone())));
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
            material_names: t.material_names.clone(),
            texture_base: t.texture_base,
            bindings: Default::default(),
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
        self.checkpoint(format!("Duplicate object {}", self.objects[i].id), None);
        let mut copy = self.copy_object(i, id);
        copy.pos = self.objects[i].pos;
        copy.pos[0] += 20.0;
        copy.rot = self.objects[i].rot;
        copy.scale = self.objects[i].scale;
        copy.values = self.objects[i].values.clone();
        copy.bindings = self.objects[i].bindings.clone();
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

    pub fn reload_asset(&mut self, id: &str) -> Result<(), String> {
        let texture = Some(Arc::new(crate::assets::preview(&self.project_root, id)?));
        if let Some(&slot) = self.imported.get(id) {
            self.textures[slot as usize] = texture;
        } else {
            let slot = u16::try_from(self.textures.len()).map_err(|_| "too many scene textures")?;
            self.imported.insert(id.to_string(), slot);
            self.textures.push(texture);
        }
        self.mesh_dirty = true;
        self.dirty = true;
        Ok(())
    }

    fn set_transform(&mut self, index: usize, field: Field, value: [f32; 3], drag: Option<egui::Id>) {
        if self.objects[index].field(field) == value {
            return;
        }
        self.checkpoint(format!("Change {} on {}", field.word(), self.objects[index].id), drag);
        *self.objects[index].field_mut(field) = value;
        self.rebuild();
    }

    fn assign(&mut self, index: usize, slot: usize, asset: Option<(&str, &str)>) -> Result<(), String> {
        if self.objects[index].bindings.get(&slot).map(String::as_str) == asset.map(|(id, _)| id) {
            return Ok(());
        }
        let object = self.objects[index].id;
        let material = &self.objects[index].material_names[slot];
        if let Some((id, name)) = asset {
            let label = format!("Assign {name} to {material} on {object}");
            if !self.imported.contains_key(id) {
                self.reload_asset(id)?;
            }
            self.checkpoint(label, None);
            self.objects[index].bindings.insert(slot, id.into());
        } else {
            self.checkpoint(format!("Restore {material} on {object}"), None);
            self.objects[index].bindings.remove(&slot);
        }
        self.rebuild();
        Ok(())
    }

    /// All the triangles where the objects stand now, the selected one marked.
    fn rebuild(&mut self) {
        let sel = self.selected;
        self.tris.clear();
        self.backdrops.clear();
        for (i, o) in self.objects.iter().enumerate() {
            if self.isolated() && Some(i) != sel { continue; }
            let world: Vec<Tri> = o.world().collect();
            if let Some((lo, hi)) = pose::bounds(&world)
                && is_backdrop(o, lo, hi)
            {
                self.backdrops.push((i, lo, hi));
                if !self.isolated() && self.hidden.contains(&i) {
                    continue;
                }
            }
            self.tris.extend(world.into_iter().map(|mut t| {
                if let Some(slot) = t.tex.and_then(|v| v.checked_sub(o.texture_base))
                    && let Some(id) = o.bindings.get(&(slot as usize))
                    && let Some(&index) = self.imported.get(id)
                {
                    t.tex = Some(index);
                }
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

    /// Select the object with this id, if the map has one, without moving the camera.
    pub fn select_quietly(&mut self, id: u32) {
        if let Some(i) = self.objects.iter().position(|o| o.id == id)
            && self.selected != Some(i)
        {
            self.select(Some(i), false);
        }
    }

    fn select(&mut self, i: Option<usize>, focus: bool) {
        if i.is_none()
            && let Some(previous) = self.camera_before_isolation.take()
        {
            self.cam = Some(previous);
        }
        self.selected = i;
        self.reveal_selected();
        self.rebuild();
        if focus {
            self.frame_selected();
        }
    }

    fn reveal_selected(&mut self) {
        self.scroll_to_selected = self.selected.is_some();
        if let Some(i) = self.selected {
            let object = &self.objects[i];
            let filter = self.filter.to_lowercase();
            if !object.name.to_lowercase().contains(&filter) && !object.id.to_string().contains(&filter) {
                self.filter.clear();
            }
        }
    }

    pub fn frame_selected(&mut self) {
        let Some(i) = self.selected else { return };
        let object = &self.objects[i];
        let world: Vec<_> = object.world().collect();
        let (lo, hi) = pose::bounds(&world).unwrap_or_else(|| (object.pos.map(|x| x - 5.0), object.pos.map(|x| x + 5.0)));
        let mut framed = Camera::frame(lo, hi);
        if let Some(previous) = self.cam {
            framed.yaw = previous.yaw;
            framed.pitch = previous.pitch;
        }
        if self.size.0 > 0 && self.size.1 > self.size.0 {
            framed.dist *= self.size.1 as f32 / self.size.0 as f32;
        }
        // In an interior the overhead angle can put a wall or the roof between the eye
        // and the object. Prefer the current angle, then try nearby views on the orbit.
        if !self.isolated() && !world.is_empty() {
            let visible =
                |camera: &Camera| render::pick(&self.tris, &self.textures, camera, 101, 101, 50, 50, self.options()) == Some(i as u32);
            if !visible(&framed) {
                let yaw = framed.yaw;
                'orbit: for pitch in [0.22, 0.55, -0.15, 1.15] {
                    for turn in [0., 0.25, -0.25, 0.5, -0.5, 0.75, -0.75, 1.] {
                        let candidate = Camera { yaw: yaw + turn * std::f32::consts::PI, pitch, ..framed };
                        if visible(&candidate) {
                            framed = candidate;
                            break 'orbit;
                        }
                    }
                }
            }
        }
        self.cam = Some(framed);
        self.reveal_selected();
        self.dirty = true;
    }

    pub fn isolated(&self) -> bool {
        self.camera_before_isolation.is_some()
    }

    pub fn toggle_isolation(&mut self) {
        if let Some(previous) = self.camera_before_isolation.take() {
            self.cam = Some(previous);
        } else if self.selected.is_some() {
            self.camera_before_isolation = self.cam;
            self.frame_selected();
        }
        self.rebuild();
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

    /// Put a disc object back as the disc has it.
    fn revert(&mut self, i: usize) {
        self.checkpoint(format!("Revert object {}", self.objects[i].id), None);
        let o = &mut self.objects[i];
        [o.pos, o.rot, o.scale] = o.orig;
        o.values.clone_from(&o.orig_values);
        o.bindings.clear();
        self.rebuild();
    }

    /// Remove a new object.
    fn remove(&mut self, i: usize) {
        self.checkpoint(format!("Remove object {}", self.objects[i].id), None);
        self.objects.remove(i);
        self.renumber();
        self.select(None, false);
    }

    /// How many objects are new or changed.
    pub fn changed_objects(&self) -> usize {
        self.objects.iter().filter(|o| o.copy_of.is_some() || o.changed()).count()
    }

    /// The Hierarchy: the scene, then its objects by kind, filtered. A click selects an object and turns
    /// the camera to it; the script mark beside the scene or an object asks for its script.
    pub fn outliner_ui(&mut self, ui: &mut egui::Ui) -> Option<Outline> {
        let Some(scene) = self.scene.clone() else {
            ui.label(RichText::new("No scene open.").color(theme::TEXT_DIM));
            return None;
        };
        if ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Filter objects by ID or type").desired_width(f32::INFINITY)).changed() {
            self.scroll_to_selected = false;
        }
        let filter = self.filter.to_lowercase();
        let mut groups = std::collections::BTreeMap::new();
        for (i, object) in self.objects.iter().enumerate() {
            if filter.is_empty() || object.name.to_lowercase().contains(&filter) || object.id.to_string().contains(&filter) {
                groups.entry(object.name.clone()).or_insert_with(Vec::new).push(i);
            }
        }
        let script_mark = |ui: &mut egui::Ui, tip: &str| {
            ui.add(egui::Button::new(RichText::new("📜").small()).frame(false)).on_hover_text(tip).clicked()
        };
        let mut pick = None;
        let mut ask = None;
        let (mut frame, mut duplicate, mut remove, mut revert) = (None, None, None, None);
        let mut group_ready = false;
        let mut row_drawn = false;
        egui::ScrollArea::vertical().id_salt(("scene-tree", &scene)).auto_shrink(false).show(ui, |ui| {
            let reveal = self.scroll_to_selected || !filter.is_empty();
            let id = ui.make_persistent_id(("scene-root", &scene));
            let mut root = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true);
            if reveal {
                root.set_open(true);
            }
            let root_open = root.openness(ui.ctx()) >= 1.0;
            let header = root.show_header(ui, |ui| {
                ui.label(RichText::new(&scene).strong());
                if script_mark(ui, "the scene's script") {
                    ask = Some(Outline::Script);
                }
            });
            header.body(|ui| {
                let ids: Vec<_> = self.blocks.iter().copied()
                    .filter(|id| filter.is_empty() || id.to_string().contains(&filter)).collect();
                if !ids.is_empty() {
                    egui::CollapsingHeader::new(format!("Script interactions ({})", ids.len()))
                        .id_salt(("actor-events", &scene)).open((!filter.is_empty()).then_some(true)).show(ui, |ui| {
                            for id in ids {
                                if ui.selectable_label(false, format!("Actor {id}")).on_hover_text("its event block in the scene's script").clicked() {
                                    ask = Some(Outline::Interaction(id));
                                }
                            }
                        });
                }
                for (kind, indices) in groups {
                    let selected = self.selected.is_some_and(|i| indices.contains(&i));
                    let expand = !filter.is_empty() || (selected && self.scroll_to_selected);
                    let group = egui::CollapsingHeader::new(format!("{kind}  ({})", indices.len()))
                        .id_salt(("object-kind", &kind)).open(expand.then_some(true))
                        .show(ui, |ui| {
                            for i in indices {
                                let obj = &self.objects[i];
                                let (mark, color) = if obj.copy_of.is_some() {
                                    ("+ ", theme::GREEN)
                                } else if obj.changed() {
                                    ("● ", theme::ORANGE)
                                } else if obj.triangles == 0 {
                                    ("", theme::TEXT_DIM)
                                } else {
                                    ("", theme::TEXT)
                                };
                                let scripted = self.blocks.contains(&obj.id);
                                let row = ui.horizontal(|ui| {
                                    let row = ui.selectable_label(self.selected == Some(i),
                                        RichText::new(format!("{mark}{}", obj.id)).monospace().color(color));
                                    if scripted && script_mark(ui, "its interaction in the scene's script") {
                                        ask = Some(Outline::Interaction(obj.id));
                                    }
                                    row
                                }).inner;
                                if self.scroll_to_selected && self.selected == Some(i) {
                                    row_drawn = true;
                                    row.scroll_to_me(Some(egui::Align::Center));
                                }
                                if row.clicked() { pick = Some(i); }
                                row.context_menu(|ui| {
                                    if ui.button("Frame in the view").clicked() {
                                        frame = Some(i);
                                    }
                                    if scripted && ui.button("📜 Edit its interaction").clicked() {
                                        ask = Some(Outline::Interaction(obj.id));
                                    }
                                    ui.separator();
                                    if ui.button("Duplicate").clicked() {
                                        duplicate = Some(i);
                                    }
                                    if obj.copy_of.is_some() && ui.button("🗑 Remove").clicked() {
                                        remove = Some(i);
                                    }
                                    if obj.copy_of.is_none() && obj.changed() && ui.button("↺ Revert to the disc's").clicked() {
                                        revert = Some(i);
                                    }
                                });
                            }
                        });
                    if selected {group_ready = group.fully_open();}
                }
            });
            if row_drawn && group_ready && root_open { self.scroll_to_selected = false; }
        });
        if self.scroll_to_selected { ui.ctx().request_repaint(); }
        if let Some(i) = pick.or(frame) {
            self.select(Some(i), true);
        }
        if let Some(i) = duplicate {
            self.duplicate(i);
        } else if let Some(i) = remove {
            self.remove(i);
        } else if let Some(i) = revert {
            self.revert(i);
        }
        ask
    }

    /// The Inspector of the selected object, as components: Transform, Treasure (a chest), Materials,
    /// Interaction (drawn by `interaction`, which knows the scene's script) and, folded, the record's
    /// details. False when no object is selected.
    pub fn inspector_ui(
        &mut self,
        ui: &mut egui::Ui,
        assets: &[(String, crate::assets::Asset)],
        interaction: &mut dyn FnMut(&mut egui::Ui, &Subject),
    ) -> bool {
        use crate::inspector;
        let Some(sel) = self.selected.filter(|&i| i < self.objects.len()) else { return false };
        let mut assignment = None;
        let mut transform = None;
        let mut treasure = None;
        let (mut duplicate, mut remove, mut revert) = (false, false, false);
        let chests: Vec<(u32, Option<usize>)> = self.objects.iter().map(|o| (o.id, o.treasure())).collect();
        egui::ScrollArea::vertical().id_salt("scene-details").auto_shrink(false).show(ui, |ui| {
            let o = &self.objects[sel];
            let chest = o.treasure();
            let (note, note_color) = match o.copy_of {
                Some(from) => (format!("New object · a copy of {from}"), theme::GREEN),
                None if o.changed() => ("Changed from the disc".to_string(), theme::ORANGE),
                None => ("As on the disc".to_string(), theme::TEXT_DIM),
            };
            let icon = if chest.is_some() { "🎁" } else if o.triangles == 0 { "⬚" } else { "📦" };
            inspector::header(ui, icon, &o.id.to_string(), &o.name, &note, note_color);
            ui.horizontal(|ui| {
                if ui.button("📋 Duplicate").on_hover_text("a new object, a copy of this one, with the next free id").clicked() {
                    duplicate = true;
                }
                if o.copy_of.is_some() && ui.button("🗑 Remove").on_hover_text("remove this new object").clicked() {
                    remove = true;
                }
                if o.copy_of.is_none() && o.changed() && ui.button("↺ Revert").on_hover_text("back to the disc's values").clicked() {
                    revert = true;
                }
            });
            inspector::component(ui, "transform", "📐", "Transform", true, |ui| {
                for (f, label, speed) in [(Field::Position, "Position", 0.5), (Field::Rotation, "Rotation", 1.0), (Field::Scale, "Scale", 0.01)] {
                    if let Some((value, drag)) = inspector::vec3(ui, label, o.field(f), o.orig(f), speed) {
                        transform = Some((f, value, drag));
                    }
                }
            });
            if let Some(k) = chest {
                inspector::component(ui, "treasure", "🎁", "Treasure", true, |ui| {
                    inspector::row(ui, "Entry", o.values[8] != o.orig_values.get(8).copied().unwrap_or(o.values[8]), |ui| {
                        let mut value = o.values[8];
                        let response = ui.add(egui::DragValue::new(&mut value).range(0..=118).update_while_editing(false));
                        if response.changed() {
                            treasure = Some((value, response.dragged().then_some(response.id)));
                        }
                    });
                    inspector::info(ui, "Contents", &crate::script_help::treasure(k).unwrap_or_else(|| "?".into()));
                    let shared: Vec<String> =
                        chests.iter().filter(|(id, t)| *id != o.id && *t == Some(k)).map(|(id, _)| id.to_string()).collect();
                    if !shared.is_empty() {
                        ui.colored_label(
                            theme::ORANGE,
                            format!("⚠ Chest {} has the same entry: they share its flag, so opening one empties the other", shared.join(", ")),
                        );
                    }
                });
            }
            if !o.material_names.is_empty() {
                inspector::component(ui, "materials", "🎨", "Materials", true, |ui| {
                    for (slot, name) in o.material_names.iter().enumerate() {
                        let current = o.bindings.get(&slot);
                        let label = current
                            .map(|id| assets.iter().find(|(k, _)| k == id).map_or(id.as_str(), |(_, a)| a.name.as_str()))
                            .unwrap_or("Original");
                        let target = ui
                            .scope(|ui| {
                                inspector::row(ui, name, current.is_some(), |ui| {
                                    egui::ComboBox::from_id_salt(("material", o.id, slot))
                                        .selected_text(label)
                                        .width(ui.available_width() - 8.0)
                                        .show_ui(ui, |ui| {
                                            if ui.selectable_label(current.is_none(), "Original").clicked() {
                                                assignment = Some((slot, None));
                                            }
                                            for (id, a) in assets {
                                                if ui.selectable_label(current == Some(id), &a.name).on_hover_text(id).clicked() {
                                                    assignment = Some((slot, Some(id.clone())));
                                                }
                                            }
                                        });
                                });
                            })
                            .response
                            .on_hover_text("Choose an imported texture or drop one here from the Library");
                        if let Some(id) = target.dnd_release_payload::<crate::library::DraggedTexture>() {
                            assignment = Some((slot, Some(id.0.clone())));
                        }
                    }
                });
            }
            let from = o.copy_of;
            let flag = from.and_then(|from| chests.iter().find(|(id, _)| *id == from).and_then(|(_, t)| *t)).zip(chest);
            interaction(ui, &Subject { id: o.id, copy_of: from, flag: flag.map(|(a, b)| (0x800 + a, 0x800 + b)) });
            inspector::component(ui, "details", "ℹ", "Details", false, |ui| {
                inspector::info(ui, "Kind", &o.name);
                inspector::info(ui, "Record", &o.record.to_string());
                inspector::info(ui, "Triangles", &if o.triangles == 0 { "none (not drawn)".to_string() } else { o.triangles.to_string() });
                if let Some(k) = chest {
                    inspector::info(ui, "Opened flag", &format!("0x{:x}", 0x800 + k));
                }
                if !o.values.is_empty() {
                    inspector::info(ui, "Values", &format!("{:?}", o.values));
                }
            });
            if let Some((false, msg)) = &self.status {
                ui.add_space(4.0);
                ui.colored_label(theme::RED, msg);
            }
        });
        if let Some((slot, id)) = assignment {
            let asset = id.as_deref().map(|id| {
                let name = assets.iter().find(|(key, _)| key == id).map_or(id, |(_, asset)| asset.name.as_str());
                (id, name)
            });
            if let Err(e) = self.assign(sel, slot, asset) { self.status = Some((false, e)); }
        }
        let id = self.objects[sel].id;
        if let Some((field, value, drag)) = transform {
            self.set_transform(sel, field, value, drag);
        }
        if let Some((value, drag)) = treasure {
            self.checkpoint(format!("Change treasure entry on {id}"), drag);
            self.objects[sel].values[8] = value;
        }
        if duplicate {
            self.duplicate(sel);
        } else if remove {
            self.remove(sel);
        } else if revert {
            self.revert(sel);
        }
        true
    }

    /// The picture: a click selects, a drag turns the camera, a right drag moves it, the wheel zooms, and
    /// Ctrl+drag moves the selected object along the floor.
    pub fn viewport_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(e) = &self.error {
            ui.colored_label(theme::RED, e);
        }
        if self.objects.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.label("Open a scene: double-click one in the Library.")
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
        if let (Some(cam), Some(object)) = (self.cam, self.selected.map(|i| &self.objects[i]))
            && object.local.is_empty()
            && let Some((x, y)) = cam.screen_point(object.pos, size.0, size.1)
        {
            let center = resp.rect.min + resp.rect.size() * egui::vec2(x / size.0 as f32, y / size.1 as f32);
            painter.circle_stroke(center, 7.0, egui::Stroke::new(2.0, theme::ACCENT));
            painter.text(center + egui::vec2(10.0, 0.0), egui::Align2::LEFT_CENTER,
                format!("{} {}", object.id, object.name), egui::FontId::proportional(12.0), theme::TEXT_STRONG);
        }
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
            let mut pos = self.objects[i].pos;
            pos[0] += (fz * d.x - fx * d.y) * k;
            pos[2] += (-fx * d.x - fz * d.y) * k;
            self.set_transform(i, Field::Position, pos, Some(resp.id));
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
        self.camera_before_isolation = None;
        self.hidden.clear();
        self.rebuild();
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
            material_names: Vec::new(),
            texture_base: 0,
            bindings: Default::default(),
        };
        o.orig = [o.pos, o.rot, o.scale];
        let me = objects.len();
        if let Some(block) = model
            && let Ok(loaded) = file.model(block)
            && let Ok(posed) = pose::build(&loaded.tree, None, Mark::None)
        {
            let base = textures.len() as u16;
            o.texture_base = base;
            o.material_names = loaded.block.textures;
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
            material_names: chest.material_names.clone(),
            bindings: chest.bindings.clone(),
            ..*chest
        };
        let dx = moved.world().zip(chest.world()).map(|(a, b)| a.v[0].pos[0] - b.v[0].pos[0]).fold(0.0f32, f32::max);
        assert!((dx - 10.0).abs() < 1e-3 && moved.changed());
        moved.pos = moved.orig[0];
        assert!(!moved.changed());
        let entries: Vec<(u32, Option<usize>)> = objects.iter().filter(|o| o.name == "treasure").map(|o| (o.id, o.treasure())).collect();
        assert_eq!(entries, vec![(4110, Some(36)), (4111, Some(37)), (4112, Some(35)), (4113, Some(34))]);
    }

    #[test]
    fn scene_history_groups_a_drag_and_preserves_save_points() {
        let files = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/disc-extract/files");
        if !files.join("field/a101b.mld").is_file() {
            return;
        }
        let mut scene = SceneState::default();
        scene.set_root(&files);
        scene.open("me101b", "field/a101b.mld", vec![], MapChanges::default());
        scene.filter = "ground".into();
        assert!(scene.select_id(4113));
        assert!(scene.filter.is_empty() && scene.scroll_to_selected);
        let index = scene.selected.unwrap();
        assert_eq!(render::pick(&scene.tris, &scene.textures, &scene.cam.unwrap(), 101, 101, 50, 50, scene.options()), Some(index as u32));
        let original = scene.objects[index].pos;
        let drag = Some(egui::Id::unique("drag-x"));
        scene.set_transform(index, Field::Position, [1., 2., 3.], drag);
        scene.set_transform(index, Field::Position, [4., 5., 6.], drag);
        scene.finish_drag();
        scene.saved(scene.edits(), Ok("Saved".into()));
        scene.step_history(false);
        assert_eq!(scene.objects[index].pos, original);
        assert!(scene.history_label(false).is_none() && scene.unsaved());
        scene.step_history(true);
        assert!(!scene.unsaved());
        scene.duplicate(index);
        let copy = scene.objects.last().unwrap().id;
        scene.step_history(false);
        assert!(scene.objects.iter().all(|o| o.id != copy));
        scene.step_history(true);
        assert_eq!(scene.objects[scene.selected.unwrap()].id, copy);
        scene.step_history(false);
        scene.set_transform(index, Field::Scale, [2.; 3], None);
        assert!(scene.history_label(true).is_none());
        let previous = scene.cam.unwrap();
        scene.toggle_isolation();
        assert!(scene.tris.iter().all(|t| t.owner as usize == index));
        scene.toggle_isolation();
        assert_eq!(scene.cam.unwrap().target, previous.target);
        assert_eq!(scene.cam.unwrap().dist, previous.dist);
        scene.clear();
        assert!(scene.history_label(false).is_none());
    }

    fn write_png(path: &Path, w: usize, h: usize, rgba: &[u8]) {
        let f = std::fs::File::create(path).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w as u32, h as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.write_header().unwrap().write_image_data(rgba).unwrap();
    }

    #[test]
    fn png_reimport_keeps_object_binding_and_shared_chests_independent() {
        let files = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/disc-extract/files");
        if !files.join("field/a101b.mld").is_file() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let project = crate::project::Project::new(tmp.path().join("mod"));
        let source = tmp.path().join("check.png");
        let red = [255, 0, 0, 255];
        let blue = [0, 0, 255, 255];
        write_png(&source, 7, 5, &red.repeat(35));
        let id = crate::assets::import(&project.root, &source).unwrap();
        let mut scene = SceneState::default();
        scene.set_root(&files);
        scene.project_root = project.root.clone();
        scene.open("me101b", "field/a101b.mld", vec![], MapChanges::default());
        assert!(scene.select_id(4113));
        let index = scene.selected.unwrap();
        scene.assign(index, 0, Some((&id, "check.png"))).unwrap();
        assert_eq!(scene.history_label(false), Some("Assign check.png to td16f049 on 4113"));
        scene.step_history(false);
        assert!(!scene.objects[index].bindings.contains_key(&0));
        scene.step_history(true);
        assert_eq!(scene.objects[index].bindings[&0], id);
        scene.objects[index].pos[0] += 10.0;
        let edits = scene.edits();
        project.set_map_edits("a101b.mld", &edits).unwrap();
        assert_eq!(project.map_edits("a101b.mld").unwrap(), edits);

        let check_build = |expected: [u8; 4]| {
            assert!(project.build_maps(&files).into_iter().all(|(_, r)| r.is_ok()));
            let mut model = ModelFile::open(&project.map_output("a101b.mld")).unwrap();
            for object in [4112, 4113] {
                let rec = model.mld.records.iter().find(|r| be32(&model.data, r.offset + 4) == object).unwrap();
                let m = model.model(rec.models[0].unwrap()).unwrap();
                if object == 4113 {
                    assert_eq!(m.block.textures[0], id);
                    let pixels = m.textures[0].as_ref().unwrap();
                    assert_eq!((pixels.width, pixels.height), (7, 5));
                    assert_eq!(pixels.rgba, expected.repeat(35));
                } else {
                    assert_ne!(m.block.textures[0], id);
                }
            }
        };
        check_build(red);
        write_png(&source, 7, 5, &blue.repeat(35));
        crate::assets::reimport(&project.root, &id, &source).unwrap();
        scene.reload_asset(&id).unwrap();
        assert_eq!(scene.edits(), edits);
        check_build(blue);
        let mut reopened = SceneState::default();
        reopened.set_root(&files);
        reopened.project_root = project.root.clone();
        reopened.open("me101b", "field/a101b.mld", vec![], project.map_edits("a101b.mld").unwrap());
        assert_eq!(reopened.edits(), edits);
        assert_eq!(reopened.textures[reopened.imported[&id] as usize].as_ref().unwrap().rgba, blue.repeat(35));
        std::fs::write(&source, b"invalid PNG").unwrap();
        assert!(crate::assets::reimport(&project.root, &id, &source).is_err());
        check_build(blue);
        scene.assign(index, 0, None).unwrap();
        assert!(scene.edits().textures.is_empty());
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
