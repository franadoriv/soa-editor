//! Settings shared by a mod project and the port launched by Play.
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path, process::Command};

const FILE_NAME: &str = "project-settings.json";
// GameCube action and its default physical binding. Names are shared with live_settings.h.
const ACTIONS: [(&str, &str); 12] = [
    ("A", "south"),
    ("B", "east"),
    ("X", "west"),
    ("Y", "north"),
    ("Z", "rb"),
    ("L", "lt"),
    ("R", "rt"),
    ("START", "start"),
    ("UP", "up"),
    ("DOWN", "down"),
    ("LEFT", "left"),
    ("RIGHT", "right"),
];
// Keyboard action, name in the editor and default key used by the native ports.
const KEY_ACTIONS: [(&str, &str, &str); 20] = [
    ("A", "A", "Z"),
    ("B", "B", "X"),
    ("X", "X", "A"),
    ("Y", "Y", "S"),
    ("Z", "Z", "C"),
    ("L", "L", "Q"),
    ("R", "R", "W"),
    ("START", "Start", "Enter"),
    ("UP", "D-pad up", "Up"),
    ("DOWN", "D-pad down", "Down"),
    ("LEFT", "D-pad left", "Left"),
    ("RIGHT", "D-pad right", "Right"),
    ("STICK_UP", "Main stick up", "T"),
    ("STICK_DOWN", "Main stick down", "G"),
    ("STICK_LEFT", "Main stick left", "F"),
    ("STICK_RIGHT", "Main stick right", "H"),
    ("C_UP", "C-stick up", "I"),
    ("C_DOWN", "C-stick down", "K"),
    ("C_LEFT", "C-stick left", "J"),
    ("C_RIGHT", "C-stick right", "L"),
];
const KEYS: &[&str] = &[
    "Unassigned",
    "Space",
    "Enter",
    "Up",
    "Down",
    "Left",
    "Right",
    "Tab",
    "Backspace",
    "Left Shift",
    "Right Shift",
    "Left Ctrl",
    "Right Ctrl",
    "A",
    "B",
    "C",
    "D",
    "E",
    "F",
    "G",
    "H",
    "I",
    "J",
    "K",
    "L",
    "M",
    "N",
    "O",
    "P",
    "Q",
    "R",
    "S",
    "T",
    "U",
    "V",
    "W",
    "X",
    "Y",
    "Z",
    "0",
    "1",
    "2",
    "3",
    "4",
    "5",
    "6",
    "7",
    "8",
    "9",
    "Insert",
    "Delete",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
];

const INPUTS: [(&str, &str); 17] = [
    ("none", "Unassigned"),
    ("south", "South (A / Cross)"),
    ("east", "East (B / Circle)"),
    ("west", "West (X / Square)"),
    ("north", "North (Y / Triangle)"),
    ("lb", "Left shoulder"),
    ("rb", "Right shoulder"),
    ("lt", "Left trigger"),
    ("rt", "Right trigger"),
    ("ls", "Left stick click"),
    ("rs", "Right stick click"),
    ("start", "Start / Menu"),
    ("back", "Back / Select"),
    ("up", "D-pad up"),
    ("down", "D-pad down"),
    ("left", "D-pad left"),
    ("right", "D-pad right"),
];

fn pressed_binding(event: &egui::Event) -> Option<&'static str> {
    let egui::Event::Key {
        key,
        physical_key,
        pressed: true,
        repeat: false,
        ..
    } = event
    else {
        return None;
    };
    // SDL samples physical scancodes. Win32 samples layout-dependent virtual keys.
    let key = if cfg!(target_os = "macos") {
        physical_key.unwrap_or(*key)
    } else {
        *key
    };
    KEYS.contains(&key.name()).then_some(key.name())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectSettings {
    width: u32,
    height: u32,
    bindings: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    keyboard: BTreeMap<String, String>,
    swap_sticks: bool,
}

impl Default for ProjectSettings {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 960,
            bindings: BTreeMap::new(),
            keyboard: BTreeMap::new(),
            swap_sticks: false,
        }
    }
}

impl ProjectSettings {
    fn validate(&self) -> Result<(), String> {
        if !(320..=7680).contains(&self.width) || !(240..=4320).contains(&self.height) {
            return Err("Choose a width of 320–7680 and a height of 240–4320.".into());
        }
        for (action, input) in &self.bindings {
            if !ACTIONS.iter().any(|(a, _)| a == action) || !INPUTS.iter().any(|(i, _)| i == input)
            {
                return Err(format!("Unknown controller binding {action} → {input}"));
            }
        }
        for (action, key) in &self.keyboard {
            if !KEY_ACTIONS.iter().any(|(id, _, _)| id == action) || !KEYS.contains(&key.as_str()) {
                return Err(format!("Unknown keyboard binding {action} → {key}"));
            }
        }
        Ok(())
    }

    pub fn load(root: &Path) -> Result<Option<Self>, String> {
        let path = root.join(FILE_NAME);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let settings: Self =
            serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        settings
            .validate()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Some(settings))
    }

    fn save(&self, root: &Path, original: &Option<Self>) -> Result<(), String> {
        self.validate()?;
        std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
        let lock = std::fs::File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join(".project-settings.lock"))
            .map_err(|e| e.to_string())?;
        lock.lock().map_err(|e| e.to_string())?;
        let current = Self::load(root)?;
        if current.as_ref() == Some(self) {
            return Ok(());
        }
        if &current != original {
            return Err(
                "Project settings changed on disk. Cancel and reopen to load the latest settings."
                    .into(),
            );
        }
        crate::assets::atomic_write(
            &root.join(FILE_NAME),
            &serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?,
        )
    }

    fn binding(&self, action: (&'static str, &'static str)) -> &str {
        self.bindings.get(action.0).map_or(action.1, String::as_str)
    }

    fn set_binding(&mut self, action: (&'static str, &'static str), input: &str) {
        if input == action.1 {
            self.bindings.remove(action.0);
        } else {
            self.bindings.insert(action.0.into(), input.into());
        }
    }

    fn key<'a>(&'a self, action: &str, default: &'a str) -> &'a str {
        self.keyboard.get(action).map_or(default, String::as_str)
    }

    pub fn configure(&self, command: &mut Command) {
        command
            .env("SOAL_WINDOW_WIDTH", self.width.to_string())
            .env("SOAL_WINDOW_HEIGHT", self.height.to_string());
        command.env("SOAL_SWAP_STICKS", if self.swap_sticks { "1" } else { "0" });
        for action in ACTIONS {
            command.env(format!("SOAL_BIND_{}", action.0), self.binding(action));
        }
        for (action, _, default) in KEY_ACTIONS {
            command.env(format!("SOAL_KEY_{action}"), self.key(action, default));
        }
    }

    fn display_ui(&mut self, ui: &mut egui::Ui) {
        ui.strong("Display / Window");
        ui.add_space(8.);
        egui::Grid::new("play-resolution")
            .num_columns(2)
            .spacing([24., 9.])
            .show(ui, |ui| {
                ui.label("Window size");
                let presets = [
                    (640, 480),
                    (960, 720),
                    (1280, 720),
                    (1280, 960),
                    (1920, 1080),
                    (2560, 1440),
                ];
                let current = (self.width, self.height);
                let label = if presets.contains(&current) {
                    format!("{} × {}", self.width, self.height)
                } else {
                    "Custom".into()
                };
                egui::ComboBox::from_id_salt("resolution-presets")
                    .selected_text(label)
                    .width(155.)
                    .show_ui(ui, |ui| {
                        for (w, h) in presets {
                            if ui
                                .selectable_label(current == (w, h), format!("{w} × {h}"))
                                .clicked()
                            {
                                (self.width, self.height) = (w, h);
                            }
                        }
                    });
                ui.end_row();
                for (name, value, range) in [
                    ("Width", &mut self.width, 320..=7680),
                    ("Height", &mut self.height, 240..=4320),
                ] {
                    ui.label(name);
                    ui.add(egui::DragValue::new(value).range(range).suffix(" px"));
                    ui.end_row();
                }
            });
        ui.add_space(12.);
        ui.weak("Play opens at this size. The game keeps its original 4:3 picture.");
    }

    fn keyboard_ui(&mut self, ui: &mut egui::Ui) {
        ui.weak("Open a binding, then press a key or choose one from the list.");
        ui.add_space(6.);
        egui::Grid::new("keyboard-bindings")
            .striped(true)
            .spacing([16., 4.])
            .show(ui, |ui| {
                ui.strong("GameCube input");
                ui.strong("Key");
                ui.end_row();
                for (action, label, default) in KEY_ACTIONS {
                    let current = self.key(action, default);
                    ui.label(label);
                    let mut change = None;
                    let salt = ("keyboard", action);
                    let was_open = egui::Popup::is_any_open(ui.ctx());
                    egui::ComboBox::from_id_salt(salt)
                        .selected_text(current)
                        .width(120.)
                        .show_ui(ui, |ui| {
                            if was_open {
                                let captured = ui.input_mut(|input| {
                                    let (index, key) = input.events.iter().enumerate().find_map(
                                        |(i, event)| pressed_binding(event).map(|key| (i, key)),
                                    )?;
                                    input.events.remove(index);
                                    Some(key)
                                });
                                if let Some(key) = captured {
                                    change = Some(key);
                                    ui.close();
                                    return;
                                }
                            }
                            for &key in KEYS {
                                if ui.selectable_label(key == current, key).clicked() {
                                    change = Some(key);
                                }
                            }
                        });
                    if current != "Unassigned" {
                        let shared: Vec<_> = KEY_ACTIONS
                            .iter()
                            .filter(|(id, _, fallback)| {
                                *id != action && self.key(id, fallback) == current
                            })
                            .map(|(_, name, _)| *name)
                            .collect();
                        if !shared.is_empty() {
                            ui.weak(format!("Also triggers {}", shared.join(", ")));
                        }
                    }
                    if let Some(key) = change {
                        if key == default {
                            self.keyboard.remove(action);
                        } else {
                            self.keyboard.insert(action.into(), key.into());
                        }
                    }
                    ui.end_row();
                }
            });
    }

    fn gamepad_ui(&mut self, ui: &mut egui::Ui) {
        ui.strong("GameCube controller · Port 1");
        ui.add_space(6.);
        ui.checkbox(&mut self.swap_sticks, "Swap main stick and C-stick");
        ui.add_space(6.);
        egui::Grid::new("gamepad-bindings")
            .striped(true)
            .spacing([32., 4.])
            .show(ui, |ui| {
                ui.strong("GameCube input");
                ui.strong("Physical control");
                ui.end_row();
                for action in ACTIONS {
                    let current = self.binding(action);
                    let label = INPUTS.iter().find(|(key, _)| *key == current).unwrap().1;
                    ui.label(action.0);
                    let mut changed = None;
                    egui::ComboBox::from_id_salt(action.0)
                        .selected_text(label)
                        .width(175.)
                        .show_ui(ui, |ui| {
                            for (value, name) in INPUTS {
                                if ui.selectable_label(value == current, name).clicked() {
                                    changed = Some(value);
                                }
                            }
                        });
                    if let Some(value) = changed {
                        self.set_binding(action, value);
                    }
                    ui.end_row();
                }
            });
    }
}

#[derive(Clone, Copy)]
pub struct EditorOptions {
    pub zoom: u16,
}

pub enum SettingsDialog {
    Project {
        original: Option<ProjectSettings>,
        draft: ProjectSettings,
        input_map: bool,
        keyboard_page: bool,
        error: Option<String>,
    },
    Editor(EditorOptions),
}

pub enum Finish {
    Cancel,
    ProjectSaved,
    EditorSaved(EditorOptions),
}

impl SettingsDialog {
    pub fn project(root: &Path) -> Result<Self, String> {
        let original = ProjectSettings::load(root)?;
        Ok(Self::Project {
            draft: original.clone().unwrap_or_default(),
            original,
            input_map: false,
            keyboard_page: false,
            error: None,
        })
    }

    pub fn show(&mut self, ctx: &egui::Context, root: &Path) -> Option<Finish> {
        let mut finish = None;
        let modal = egui::Modal::new(egui::Id::unique("configuration-dialog")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.).clamp(180., 550.));
            let height = (ctx.content_rect().height() - 190.).clamp(70., 330.);
            let is_project = matches!(self, Self::Project { .. });
            ui.heading(if is_project {
                "Project Settings"
            } else {
                "Editor Settings"
            });
            ui.add_space(5.);
            match self {
                Self::Project {
                    draft,
                    input_map,
                    keyboard_page,
                    ..
                } => {
                    ui.horizontal(|ui| {
                        ui.selectable_value(input_map, false, "General");
                        ui.selectable_value(input_map, true, "Input Map");
                    });
                    ui.separator();
                    if *input_map {
                        ui.horizontal(|ui| {
                            ui.selectable_value(keyboard_page, false, "Gamepad");
                            ui.selectable_value(keyboard_page, true, "Keyboard");
                        });
                    }
                    egui::ScrollArea::vertical()
                        .id_salt(("project-page", *input_map, *keyboard_page))
                        .max_height(height)
                        .show(ui, |ui| {
                            ui.set_min_height(height);
                            if *input_map && *keyboard_page {
                                draft.keyboard_ui(ui);
                            } else if *input_map {
                                draft.gamepad_ui(ui);
                            } else {
                                draft.display_ui(ui);
                            }
                        });
                }
                Self::Editor(options) => {
                    ui.label("General");
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .max_height(height)
                        .show(ui, |ui| {
                            ui.set_min_height(height);
                            ui.strong("Interface");
                            ui.horizontal(|ui| {
                                ui.label("Interface scale");
                                ui.add(egui::Slider::new(&mut options.zoom, 75..=175).suffix("%"));
                            });
                        });
                }
            }
            ui.separator();
            if let Self::Project {
                error: Some(message),
                ..
            } = self
            {
                ui.colored_label(crate::theme::RED, message);
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button("Restore defaults").clicked() {
                    match self {
                        Self::Project {
                            draft,
                            input_map: true,
                            keyboard_page: true,
                            ..
                        } => {
                            draft.keyboard.clear();
                        }
                        Self::Project {
                            draft,
                            input_map: true,
                            ..
                        } => {
                            draft.bindings.clear();
                            draft.swap_sticks = false;
                        }
                        Self::Project { draft, .. } => {
                            let defaults = ProjectSettings::default();
                            (draft.width, draft.height) = (defaults.width, defaults.height);
                        }
                        Self::Editor(options) => {
                            *options = EditorOptions { zoom: 100 }
                        }
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Save").clicked() {
                        match self {
                            Self::Project {
                                draft,
                                original,
                                error,
                                ..
                            } => match draft.save(root, original) {
                                Ok(()) => finish = Some(Finish::ProjectSaved),
                                Err(e) => *error = Some(e),
                            },
                            Self::Editor(options) => finish = Some(Finish::EditorSaved(*options)),
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        finish = Some(Finish::Cancel);
                    }
                });
            });
        });
        if finish.is_none() && modal.should_close() {
            finish = Some(Finish::Cancel);
        }
        finish
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn play_uses_the_saved_project_with_defaults_for_missing_bindings() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(ProjectSettings::load(root).unwrap(), None);
        std::fs::write(
            root.join(FILE_NAME),
            r#"{"width":960,"height":540,"bindings":{"A":"lb","B":"none"},"swap_sticks":true}"#,
        )
        .unwrap();
        let project = ProjectSettings::load(root).unwrap().unwrap();
        let mut launch = Command::new("soal");
        project.configure(&mut launch);
        let env: BTreeMap<_, _> = launch
            .get_envs()
            .map(|(key, value)| (key.to_str().unwrap(), value.unwrap().to_str().unwrap()))
            .collect();
        for (key, value) in [
            ("SOAL_WINDOW_WIDTH", "960"),
            ("SOAL_WINDOW_HEIGHT", "540"),
            ("SOAL_BIND_A", "lb"),
            ("SOAL_BIND_B", "none"),
            ("SOAL_BIND_Z", "rb"),
            ("SOAL_KEY_STICK_UP", "T"),
            ("SOAL_KEY_START", "Enter"),
            ("SOAL_SWAP_STICKS", "1"),
        ] {
            assert_eq!(env[key], value);
        }
        assert_eq!(env.len(), ACTIONS.len() + KEY_ACTIONS.len() + 3);
    }

    #[test]
    fn stale_dialog_and_invalid_file_preserve_settings_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let defaults = ProjectSettings::default();
        let other = ProjectSettings {
            width: 1920,
            ..defaults.clone()
        };
        other.save(root, &None).unwrap();
        assert!(defaults.save(root, &None).is_err());
        assert_eq!(ProjectSettings::load(root).unwrap(), Some(other));
        for contents in [
            r#"{"keyboard":{"A":"Escape"}}"#,
            r#"{"keyboard":{"MOVE":"X"}}"#,
            r#"{"height":0}"#,
            r#"{"bindings":{"R":"unknown"}}"#,
            "{",
        ] {
            std::fs::write(root.join(FILE_NAME), contents).unwrap();
            assert!(SettingsDialog::project(root).is_err());
            assert!(defaults.save(root, &None).is_err());
            assert_eq!(
                std::fs::read_to_string(root.join(FILE_NAME)).unwrap(),
                contents
            );
        }
    }
}
