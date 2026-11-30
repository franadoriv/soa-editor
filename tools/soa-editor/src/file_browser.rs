//! Browse the actual project and disc folders. Directory reads happen on navigation or refresh.
use eframe::egui;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Source {
    #[default]
    Project,
    Disc,
}

#[derive(Default)]
pub struct Browser {
    source: Source,
    folder: PathBuf,
    loaded: Option<PathBuf>,
    rows: Vec<(String, bool)>,
    error: Option<String>,
    selected: Option<String>,
}

impl Browser {
    pub fn refresh(&mut self) {
        self.loaded = None;
    }

    pub fn reset(&mut self) {
        self.folder.clear();
        self.selected = None;
        self.refresh();
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        project: &Path,
        disc: Option<&Path>,
        filter: &str,
    ) -> Option<(Source, PathBuf)> {
        let previous = self.source;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.source, Source::Project, "Project");
            ui.add_enabled_ui(disc.is_some(), |ui| {
                ui.selectable_value(&mut self.source, Source::Disc, "Disc")
            });
            if ui
                .small_button("↻")
                .on_hover_text("Refresh folder")
                .clicked()
            {
                self.refresh();
            }
        });
        if previous != self.source {
            self.reset();
        }
        let root = match self.source {
            Source::Project => project,
            Source::Disc => disc?,
        };
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!self.folder.as_os_str().is_empty(), egui::Button::new("↑"))
                .on_hover_text("Parent folder")
                .clicked()
            {
                self.folder.pop();
                self.selected = None;
            }
            let name = if self.folder.as_os_str().is_empty() {
                "/".into()
            } else {
                self.folder.display().to_string()
            };
            ui.label(name)
                .on_hover_text(root.join(&self.folder).display().to_string());
        });
        let dir = root.join(&self.folder);
        if self.loaded.as_ref() != Some(&dir) {
            self.rows.clear();
            self.error = None;
            match std::fs::read_dir(&dir) {
                Ok(entries) => {
                    for entry in entries.flatten() {
                        if let Ok(kind) = entry.file_type() {
                            self.rows.push((
                                entry.file_name().to_string_lossy().into_owned(),
                                kind.is_dir(),
                            ));
                        }
                    }
                    self.rows
                        .sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::NotFound
                        && self.source == Source::Project
                        && self.folder.as_os_str().is_empty() => {}
                Err(e) => self.error = Some(e.to_string()),
            }
            self.loaded = Some(dir);
        }
        if let Some(e) = &self.error {
            ui.label(e);
            return None;
        }
        if self.rows.is_empty() {
            ui.weak("Empty folder");
            if self.source == Source::Project
                && self.folder.as_os_str().is_empty()
                && disc.is_some()
                && ui.button("Browse disc scripts").clicked()
            {
                self.source = Source::Disc;
                self.folder = PathBuf::from("field");
                self.selected = None;
                return None;
            }
        }
        if let Some(name) = &self.selected {
            ui.horizontal_wrapped(|ui| {
                ui.weak(name);
                if ui.small_button("Copy path").clicked() {
                    ui.ctx()
                        .copy_text(root.join(&self.folder).join(name).display().to_string());
                }
            });
        }
        let query = filter.to_lowercase();
        let mut open = None;
        egui::ScrollArea::vertical()
            .id_salt(("file-browser", self.source == Source::Disc, &self.folder))
            .show(ui, |ui| {
                for (name, folder) in &self.rows {
                    if !name.to_lowercase().contains(&query) {
                        continue;
                    }
                    let label = if *folder {
                        format!("▸ {name}/")
                    } else {
                        name.clone()
                    };
                    if ui
                        .selectable_label(self.selected.as_ref() == Some(name), label)
                        .clicked()
                    {
                        open = Some((name.clone(), *folder));
                    }
                }
            });
        let (name, folder) = open?;
        if folder {
            self.folder.push(name);
            self.selected = None;
            None
        } else {
            self.selected = Some(name.clone());
            Some((self.source, self.folder.join(name)))
        }
    }
}
