//! Typed resource catalog. Collections hold resource keys, so a resource can appear in several folders.
use crate::{
    assets,
    project::{Entry, Origin, Project},
};
use eframe::egui;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Scene,
    Script,
    Model,
    Audio,
    Texture,
}
impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Scene => "Scenes",
            Self::Script => "Scripts",
            Self::Model => "Models",
            Self::Audio => "Audio",
            Self::Texture => "Textures",
        }
    }
}

struct Row {
    kind: Kind,
    name: String,
    key: String,
    details: String,
    state: &'static str,
}
#[derive(Default)]
pub struct Library {
    rows: Vec<Row>,
    pub assets: Vec<(String, assets::Asset)>,
    collections: BTreeMap<String, BTreeSet<String>>,
    collection_error: Option<String>,
    kind: Option<Kind>,
    collection: Option<String>,
    new_folder: Option<String>,
    selected: Option<String>,
    thumb: Option<(String, egui::TextureHandle)>,
    sort: usize,
    reverse: bool,
}

pub struct DraggedTexture(pub String);

pub enum Action {
    Import,
    Reimport(String),
    Open(Kind, String),
    Error(String),
}

impl Library {
    pub fn refresh(&mut self, project: &Project, disc: &Path, entries: &[Entry], models: &[PathBuf]) {
        self.rows.clear();
        self.thumb = None;
        self.assets = assets::list(&project.root);
        let folders = project.root.join("assets/collections.json");
        self.collection_error = None;
        self.collections = match std::fs::read(folders) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                self.collection_error = Some(e.to_string());
                Default::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
            Err(e) => {
                self.collection_error = Some(e.to_string());
                Default::default()
            }
        };
        let aliases: BTreeMap<_, _> = project.scenes().unwrap_or_default().into_iter().collect();
        let edited = project.edited_maps();
        for e in entries {
            let state = match e.origin {
                Origin::Disc => "Disc",
                Origin::Modified => "Modified",
                Origin::New => "New",
            };
            let name = e.stem.clone();
            self.rows.push(Row {
                kind: Kind::Script,
                key: format!("Scripts/{name}"),
                name: name.clone(),
                details: "Field script · Lua / SCT".into(),
                state,
            });
            if let Some(map) = crate::project::map_of(aliases.get(&name).unwrap_or(&name))
                && disc.join(&map).is_file()
            {
                let modified = edited.iter().any(|m| map.ends_with(m));
                self.rows.push(Row {
                    kind: Kind::Scene,
                    key: format!("Scenes/{name}"),
                    name,
                    details: map,
                    state: if modified && state == "Disc" { "Modified" } else { state },
                });
            }
        }
        for model in models {
            let name = model
                .strip_prefix(disc)
                .unwrap_or(model)
                .to_string_lossy()
                .replace('\\', "/");
            self.rows.push(Row {
                kind: Kind::Model,
                key: format!("Models/{name}"),
                name,
                details: "MLD".into(),
                state: "Disc",
            });
        }
        if let Ok(files) = std::fs::read_dir(disc.join("sound")) {
            let names: BTreeSet<_> = files
                .flatten()
                .map(|e| e.file_name().to_string_lossy().to_lowercase())
                .collect();
            for left in &names {
                if let Some(name) = left.strip_suffix("_l.dsp")
                    && names.contains(&format!("{name}_r.dsp"))
                {
                    self.rows.push(Row {
                        kind: Kind::Audio,
                        key: format!("Audio/{name}"),
                        name: name.into(),
                        details: "Stereo DSP · L / R".into(),
                        state: "Disc",
                    });
                }
            }
        }
        for (id, a) in &self.assets {
            self.rows.push(Row {
                kind: Kind::Texture,
                key: format!("Textures/{id}"),
                name: a.name.clone(),
                details: "PNG → RGB5A3".into(),
                state: "Imported",
            });
        }
        self.sort_rows();
    }

    fn sort_rows(&mut self) {
        self.rows.sort_by(|a, b| {
            let order = match self.sort {
                1 => a.kind.name().cmp(b.kind.name()),
                2 => a.details.cmp(&b.details),
                3 => a.state.cmp(b.state),
                _ => a.name.cmp(&b.name),
            };
            let order = order.then(a.key.cmp(&b.key));
            if self.reverse { order.reverse() } else { order }
        });
    }

    fn save_folders(&mut self, root: &Path, folders: &BTreeMap<String, BTreeSet<String>>) -> Result<(), String> {
        if let Some(e) = &self.collection_error {
            return Err(format!("Cannot read collections: {e}"));
        }
        let dir = root.join("assets");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("collections.lock"))
            .map_err(|e| e.to_string())?;
        lock.lock().map_err(|e| e.to_string())?;
        let path = dir.join("collections.json");
        let mut merged: BTreeMap<String, BTreeSet<String>> = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
            Err(e) => return Err(e.to_string()),
        };
        for (name, desired) in folders {
            let before = self.collections.get(name);
            if before == Some(desired) {
                continue;
            }
            let set = merged.entry(name.clone()).or_default();
            if let Some(old) = before {
                for key in old.difference(desired) {
                    set.remove(key);
                }
                set.extend(desired.difference(old).cloned());
            } else {
                set.extend(desired.iter().cloned());
            }
        }
        assets::atomic_write(&path, &serde_json::to_vec_pretty(&merged).map_err(|e| e.to_string())?)?;
        self.collections = merged;
        Ok(())
    }

    pub fn imported(&mut self, id: &str, root: &Path) -> Result<(), String> {
        let key = format!("Textures/{id}");
        if let Some(name) = &self.collection {
            let mut folders = self.collections.clone();
            folders.entry(name.clone()).or_default().insert(key.clone());
            self.save_folders(root, &folders)?;
        } else {
            self.kind = Some(Kind::Texture);
        }
        self.selected = Some(key);
        self.thumb = None;
        Ok(())
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, root: &Path, filter: &str) -> Option<Action> {
        let mut action = None;
        let mut edit_folder = None;
        let mut sort = None;
        egui::Panel::left("asset-folders")
            .resizable(true)
            .default_size(116.0)
            .min_size(75.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("asset-types").show(ui, |ui| {
                    if ui
                        .selectable_label(self.collection.is_none() && self.kind.is_none(), "All assets")
                        .clicked()
                    {
                        self.kind = None;
                        self.collection = None;
                    }
                    for kind in [Kind::Scene, Kind::Script, Kind::Model, Kind::Texture, Kind::Audio] {
                        if ui
                            .selectable_label(self.collection.is_none() && self.kind == Some(kind), kind.name())
                            .clicked()
                        {
                            self.kind = Some(kind);
                            self.collection = None;
                        }
                    }
                    ui.separator();
                    if ui.small_button("+ Collection").clicked() {
                        self.new_folder = Some(String::new());
                    }
                    for name in self.collections.keys() {
                        if ui
                            .selectable_label(self.collection.as_ref() == Some(name), name)
                            .clicked()
                        {
                            self.collection = Some(name.clone());
                            self.kind = None;
                        }
                    }
                });
            });
        if let Some(name) = &mut self.new_folder {
            let mut create = false;
            let mut cancel = false;
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(name).hint_text("Collection name"));
                create = ui.button("Create").clicked();
                cancel = ui.button("Cancel").clicked();
            });
            let name = name.trim().to_owned();
            if create && !name.is_empty() {
                let mut folders = self.collections.clone();
                folders.entry(name.clone()).or_default();
                match self.save_folders(root, &folders) {
                    Ok(()) => {
                        self.collection = Some(name);
                        self.new_folder = None;
                    }
                    Err(e) => action = Some(Action::Error(e)),
                }
            } else if cancel {
                self.new_folder = None;
            }
        }
        if let Some(id) = self.selected.as_deref().and_then(|k| k.strip_prefix("Textures/"))
            && self.assets.iter().any(|(k, _)| k == id)
        {
            if self.thumb.as_ref().is_none_or(|(k, _)| k != id) {
                match assets::preview(root, id) {
                    Ok(t) => {
                        let image = egui::ColorImage::from_rgba_unmultiplied([t.width, t.height], &t.rgba);
                        self.thumb = Some((
                            id.to_string(),
                            ui.ctx().load_texture(id, image, egui::TextureOptions::NEAREST),
                        ));
                    }
                    Err(e) => {
                        ui.colored_label(crate::theme::RED, e);
                    }
                }
            }
            ui.horizontal(|ui| {
                if let Some((_, tex)) = &self.thumb {
                    ui.add(
                        egui::Image::new(tex).fit_to_exact_size(tex.size_vec2() * (40.0 / tex.size_vec2().max_elem())),
                    );
                    ui.label(format!("{} × {}", tex.size()[0], tex.size()[1]));
                }
                if ui.button("Reimport PNG").clicked() {
                    action = Some(Action::Reimport(id.into()));
                }
            });
        }
        let query = filter.to_lowercase();
        let folder = self.collection.as_ref().and_then(|name| self.collections.get(name));
        let visible: Vec<_> = self
            .rows
            .iter()
            .filter(|r| {
                self.kind.is_none_or(|k| r.kind == k)
                    && folder.is_none_or(|f| f.contains(&r.key))
                    && (query.is_empty()
                        || r.name.to_lowercase().contains(&query)
                        || r.details.to_lowercase().contains(&query))
            })
            .collect();
        let widths = [0.31, 0.15, 0.36, 0.18].map(|fraction| (ui.available_width() - 28.0).max(140.0) * fraction);
        ui.horizontal(|ui| {
            for (i, title) in ["Name", "Type", "Details", "Status"].iter().enumerate() {
                if ui.add_sized([widths[i], 18.0], egui::Button::new(*title)).clicked() {
                    sort = Some(i);
                }
            }
        });
        if visible.is_empty() {
            ui.weak(if self.kind == Some(Kind::Texture) {
                "Import a PNG or drop one here."
            } else {
                "No matching resources."
            });
        }
        egui::ScrollArea::vertical()
            .id_salt((
                "library-table",
                self.collection.as_deref(),
                self.kind.map(|k| k.name()),
                filter,
            ))
            .show_rows(ui, ui.spacing().interact_size.y, visible.len(), |ui, range| {
                for row in &visible[range] {
                    ui.horizontal(|ui| {
                        let button =
                            egui::Button::selectable(self.selected.as_ref() == Some(&row.key), &row.name).truncate();
                        let resp = ui.add_sized(
                            [widths[0], 18.0],
                            if row.kind == Kind::Texture {
                                button.sense(egui::Sense::click_and_drag())
                            } else {
                                button
                            },
                        );
                        if resp.drag_started()
                            && let Some(id) = row.key.strip_prefix("Textures/")
                        {
                            resp.dnd_set_drag_payload(DraggedTexture(id.to_owned()));
                        }
                        if resp.clicked() {
                            self.selected = Some(row.key.clone());
                        }
                        if resp.double_clicked() {
                            action = Some(Action::Open(row.kind, row.key.split_once('/').unwrap().1.into()));
                        }
                        resp.context_menu(|ui| {
                            if let Some(name) = &self.collection
                                && ui.button("Remove from this collection").clicked()
                            {
                                edit_folder = Some((name.clone(), row.key.clone(), false));
                                ui.close();
                            }
                            for (name, items) in &self.collections {
                                if !items.contains(&row.key) && ui.button(format!("Add to {name}")).clicked() {
                                    edit_folder = Some((name.clone(), row.key.clone(), true));
                                    ui.close();
                                }
                            }
                        });
                        for (i, value) in [row.kind.name(), &row.details, row.state].iter().enumerate() {
                            ui.add_sized([widths[i + 1], 18.0], egui::Label::new(*value).truncate())
                                .on_hover_text(*value);
                        }
                    });
                }
            });
        if let Some(i) = sort {
            self.reverse = self.sort == i && !self.reverse;
            self.sort = i;
            self.sort_rows();
        }
        if let Some((name, key, add)) = edit_folder {
            let mut folders = self.collections.clone();
            let keys = folders.entry(name).or_default();
            if add {
                keys.insert(key);
            } else {
                keys.remove(&key);
            }
            match self.save_folders(root, &folders) {
                Ok(()) => {}
                Err(e) => action = Some(Action::Error(e)),
            }
        }
        action
    }
}
