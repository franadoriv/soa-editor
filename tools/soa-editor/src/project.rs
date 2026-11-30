//! A mod project: the field scripts a user changed or added, as Lua source, and their compiled SCTs.
//!
//! ```text
//! <project>/scripts/field/<name>.lua   the source, only for scripts that were changed or created
//! <project>/build/field/<name>.sct     compiled on every save; the PC port reads it with
//!                                      SOAL_SCT_DIR=<project>/build
//! ```
//!
//! A script that is not in the project is the disc's own. Both folders hold the game's text when a script
//! comes from the disc: the default project lives under the ignored `mods/` folder and is never committed.
//!
//! A new scene needs a map as well as a script: the game loads `field/meNNNx.sct` and `field/aNNNx.mld`
//! for scene `meNNNx` (`mapInitSceneAndLoadScript`, `mapStartSceneLoads`). `<project>/scenes.txt` gives each
//! new scene an existing scene whose map it uses, one `new existing` pair a line (`me201z me201a`); the
//! build writes them as file aliases to `build/aliases.txt` (`field/a201z.mld field/a201a.mld`), which the
//! PC port and the disc image both follow.
//!
//! Objects moved or added in the Scene mode are kept as text, one map a file, only what changed:
//!
//! ```text
//! <project>/maps/a101b.txt             4114 copy 4113              a new object, a copy of 4113
//!                                      4114 position 0 16 -125     (also rotation, in degrees, and scale)
//!                                      4114 value 8 35             a word of its value list
//! <project>/build/field/a101b.mld      the disc's map with those changes, written by the build (map_file.rs)
//! ```

use crate::sct;
use crate::sct::messages::Texts;
use std::path::{Path, PathBuf};

pub struct Project {
    pub root: PathBuf,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Origin {
    /// Only on the disc.
    Disc,
    /// On the disc and changed in the project.
    Modified,
    /// Only in the project.
    New,
}

#[derive(Clone, Debug)]
pub struct Entry {
    /// File name without `.sct`, as the disc spells it (`me201a`, `ME355A`).
    pub stem: String,
    pub origin: Origin,
    pub disc: Option<PathBuf>,
    /// The project's source has no compiled SCT, or a newer one than it.
    pub stale: bool,
}

/// What saving a script did.
pub enum Saved {
    /// The source is saved and compiled to an SCT of this many bytes.
    Compiled(usize),
    /// The source is saved; it does not compile, and the previous SCT (if any) is kept.
    NotCompiled(String),
}

fn stem_of(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let (stem, ext) = name.rsplit_once('.')?;
    ext.eq_ignore_ascii_case("sct").then(|| stem.to_string())
}

/// A name for a new script: letters, digits and `_`, at most 27 so that `name.sct` and its NUL fit the
/// game's 32-byte scene name buffer (`mapPendingWarpName`).
pub fn check_name(stem: &str) -> Result<(), String> {
    if stem.is_empty() || stem.len() > 27 || !stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err("a script name is 1 to 27 letters, digits or _".into());
    }
    Ok(())
}

/// A field of a map record that the Scene mode can change, and where it is in the 0x68-byte record
/// (docs/formats.md, "Map files: a scene's objects").
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    Position,
    Rotation,
    Scale,
}

impl Field {
    pub const ALL: [Field; 3] = [Field::Position, Field::Rotation, Field::Scale];

    pub fn word(self) -> &'static str {
        match self {
            Field::Position => "position",
            Field::Rotation => "rotation",
            Field::Scale => "scale",
        }
    }

    pub fn offset(self) -> usize {
        match self {
            Field::Position => 0x44,
            Field::Rotation => 0x50,
            Field::Scale => 0x5C,
        }
    }
}

/// One changed field of one object of a map.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct MapEdit {
    pub id: u32,
    pub field: Field,
    pub value: [f32; 3],
}

/// Everything a project changes in one map.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct MapChanges {
    /// New objects: (id, id of the object it is a copy of).
    pub copies: Vec<(u32, u32)>,
    pub fields: Vec<MapEdit>,
    /// Words of value lists: (id, index, value).
    pub values: Vec<(u32, usize, i32)>,
    pub textures: std::collections::BTreeMap<(u32,usize),String>,
}

impl MapChanges {
    pub fn is_empty(&self) -> bool {
        self.copies.is_empty() && self.fields.is_empty() && self.values.is_empty() && self.textures.is_empty()
    }
}

/// A map file (uncompressed) with the changes made: copies first, then fields and values.
pub fn apply_map_changes(data: &[u8], c: &MapChanges) -> Result<Vec<u8>, String> {
    let mut out = crate::map_file::add_copies(data, &c.copies)?;
    for e in &c.fields {
        crate::map_file::set_floats(&mut out, e.id, e.field.offset(), e.value)?;
    }
    for &(id, index, value) in &c.values {
        crate::map_file::set_value(&mut out, id, index, value)?;
    }
    Ok(out)
}

/// Number and part of a scene name as the game reads it (`mapParseWarpName`): `me`, three digits up to 599
/// and a letter, any case (`me201a` is 201, `a`).
pub fn scene_of(stem: &str) -> Option<(u16, char)> {
    let b = stem.as_bytes();
    if b.len() != 6 || !b[..2].eq_ignore_ascii_case(b"me") || !b[2..5].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let number: u16 = stem[2..5].parse().ok()?;
    let part = (b[5] as char).to_ascii_lowercase();
    (number <= 599 && part.is_ascii_lowercase()).then_some((number, part))
}

/// The map file the game loads for a scene.
pub fn map_of(stem: &str) -> Option<String> {
    scene_of(stem).map(|(n, p)| format!("field/a{n:03}{p}.mld"))
}

/// The source of a new script: `init` and `loop` (the interpreter needs both), each a label header and
/// `stop()`.
pub fn template(stem: &str) -> String {
    format!(
        "-- {stem}.sct: a new field script (docs/lua-scripting.md, \"The Lua text form\")\n\
         version(2002, 6, 14, 0)\n\
         ::init::\nskip(1)\nstop()\n\
         ::loop::\nskip(1)\nstop()\n"
    )
}

impl Project {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Project { root: root.into() }
    }

    /// `mods/main` in the repository (beside `extracted/`).
    pub fn default_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("mods").join("main")
    }

    pub fn lua_path(&self, stem: &str) -> PathBuf {
        self.root.join("scripts").join("field").join(format!("{stem}.lua"))
    }

    pub fn actors_dir(&self, stem: &str) -> PathBuf {
        self.lua_path(stem).with_file_name(format!("{stem}.actors"))
    }

    fn source_lock(&self) -> Result<std::fs::File, String> {
        let dir = self.root.join("build");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(".scene-sources.lock"))
            .map_err(|e| e.to_string())?;
        lock.lock().map_err(|e| e.to_string())?;
        Ok(lock)
    }

    fn expanded_source(&self, stem: &str) -> Result<String, String> {
        let main = crate::actor_scripts::read(&self.lua_path(stem))?;
        if !main.contains("-- @actor ") && !self.actors_dir(stem).exists() {
            return Ok(main);
        }
        crate::actor_scripts::expand(&main, &crate::actor_scripts::files(&self.actors_dir(stem))?)
    }

    /// The messages of a script, apart from its Lua text (`sct::messages`).
    pub fn texts_path(&self, stem: &str) -> PathBuf {
        self.root.join("scripts").join("field").join(format!("{stem}.texts.json"))
    }

    pub fn sct_path(&self, stem: &str) -> PathBuf {
        self.root.join("build").join("field").join(format!("{stem}.sct"))
    }

    /// `maps/a101b.txt` for the map `a101b.mld`.
    fn edits_path(&self, map: &str) -> PathBuf {
        let stem = map.rsplit('/').next().unwrap_or(map);
        let stem = stem.rsplit_once('.').map_or(stem, |p| p.0);
        self.root.join("maps").join(format!("{}.txt", stem.to_ascii_lowercase()))
    }

    /// The changes the project makes to a map (`a101b.mld`).
    pub fn map_edits(&self, map: &str) -> Result<MapChanges, String> {
        let path = self.edits_path(map);
        let Ok(text) = std::fs::read_to_string(&path) else { return Ok(MapChanges::default()) };
        let mut out = MapChanges::default();
        for (n, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let bad = || {
                format!("{} line {}: id copy ID | id position|rotation|scale x y z | id value N v", path.display(), n + 1)
            };
            let w: Vec<&str> = line.split_whitespace().collect();
            let id: u32 = w.first().and_then(|s| s.parse().ok()).ok_or_else(bad)?;
            match w[1..] {
                ["texture", slot, asset] if crate::assets::valid_id(asset) => {
                    out.textures.insert((id,slot.parse().map_err(|_|bad())?),asset.to_owned());
                }
                ["copy", from] => out.copies.push((id, from.parse().map_err(|_| bad())?)),
                ["value", index, v] => out.values.push((id, index.parse().map_err(|_| bad())?, v.parse().map_err(|_| bad())?)),
                [field, x, y, z] => {
                    let field = Field::ALL.into_iter().find(|f| f.word() == field).ok_or_else(bad)?;
                    let num = |s: &str| s.parse::<f32>().map_err(|_| bad());
                    out.fields.push(MapEdit { id, field, value: [num(x)?, num(y)?, num(z)?] });
                }
                _ => return Err(bad()),
            }
        }
        Ok(out)
    }

    /// Keep these changes for a map, replacing earlier ones; no changes remove the map from the project.
    pub fn set_map_edits(&self, map: &str, c: &MapChanges) -> Result<(), String> {
        let path = self.edits_path(map);
        if c.is_empty() {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(self.map_output(map));
            return Ok(());
        }
        let mut text = format!("# objects of {map} added or changed in the Scene mode (rotation in degrees)\n");
        for (id, from) in &c.copies {
            text += &format!("{id} copy {from}\n");
        }
        for e in &c.fields {
            text += &format!("{} {} {} {} {}\n", e.id, e.field.word(), e.value[0], e.value[1], e.value[2]);
        }
        for (id, index, value) in &c.values {
            text += &format!("{id} value {index} {value}\n");
        }
        for ((id, slot), asset) in &c.textures { text += &format!("{id} texture {slot} {asset}\n"); }
        crate::assets::atomic_write(&path,text.as_bytes())
    }

    /// Maps the project changes (`a101b.mld`).
    pub fn edited_maps(&self) -> Vec<String> {
        std::fs::read_dir(self.root.join("maps"))
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .filter_map(|e| Some(format!("{}.mld", e.file_name().to_str()?.strip_suffix(".txt")?)))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Where the build writes a changed map.
    pub fn map_output(&self, map: &str) -> PathBuf {
        let name = map.rsplit('/').next().unwrap_or(map).to_ascii_lowercase();
        self.sct_dir().join("field").join(name)
    }

    /// Write every changed map: the disc's file (`files/field/…`), uncompressed, with the edits applied.
    pub fn build_maps(&self, files: &Path) -> Vec<(String, Result<Saved, String>)> {
        self.edited_maps()
            .into_iter()
            .map(|map| {
                let r = (|| {
                    let field = files.join("field");
                    let source = std::fs::read_dir(&field)
                        .map_err(|e| format!("{}: {e}", field.display()))?
                        .filter_map(|e| e.ok())
                        .map(|e| e.path())
                        .find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(&map)))
                        .ok_or_else(|| format!("the disc has no field/{map}"))?;
                    let edits = self.map_edits(&map)?;
                    let data = apply_map_changes(&crate::paths::load(&source)?, &edits)?;
                    let data = if edits.textures.is_empty() { data } else {
                        crate::map_file::bind_textures(&data, &edits.textures, &self.root)?
                    };
                    let out = self.map_output(&map);
                    std::fs::create_dir_all(out.parent().unwrap()).map_err(|e| e.to_string())?;
                    crate::assets::atomic_write(&out,&data)?;
                    Ok(Saved::Compiled(data.len()))
                })();
                (map, r)
            })
            .collect()
    }

    pub fn scenes_path(&self) -> PathBuf {
        self.root.join("scenes.txt")
    }

    /// `scenes.txt`: (new scene, scene whose map it uses).
    pub fn scenes(&self) -> Result<Vec<(String, String)>, String> {
        let Ok(text) = std::fs::read_to_string(self.scenes_path()) else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let words: Vec<&str> = line.split_whitespace().collect();
            let [new, old] = words[..] else {
                return Err(format!("scenes.txt line {}: two scene names, the new one and the one whose map it uses", n + 1));
            };
            for name in [new, old] {
                if scene_of(name).is_none() {
                    return Err(format!("scenes.txt line {}: {name} is not a scene name (me, three digits, a letter)", n + 1));
                }
            }
            out.push((new.to_string(), old.to_string()));
        }
        Ok(out)
    }

    /// Record that a new scene uses the map of another (replacing an earlier line for it).
    pub fn set_scene_map(&self, new: &str, old: &str) -> Result<(), String> {
        let mut scenes = self.scenes()?;
        scenes.retain(|(n, _)| !n.eq_ignore_ascii_case(new));
        scenes.push((new.to_string(), old.to_string()));
        let mut text = String::from("# new scene, then the scene whose map it uses\n");
        for (n, o) in &scenes {
            text += &format!("{n} {o}\n");
        }
        std::fs::create_dir_all(&self.root).map_err(|e| e.to_string())?;
        std::fs::write(self.scenes_path(), text).map_err(|e| e.to_string())
    }

    /// The scene whose map a new scene uses, if `scenes.txt` names one.
    pub fn scene_map(&self, new: &str) -> Option<String> {
        self.scenes().ok()?.into_iter().find(|(n, _)| n.eq_ignore_ascii_case(new)).map(|(_, o)| o)
    }

    /// File aliases from `scenes.txt`: (path the game asks for, existing path it is).
    pub fn aliases(&self) -> Result<Vec<(String, String)>, String> {
        Ok(self.scenes()?.iter().map(|(n, o)| (map_of(n).unwrap(), map_of(o).unwrap())).collect())
    }

    /// Write `build/aliases.txt` for the PC port (removed when there are none).
    fn write_aliases(&self) -> Result<(), String> {
        let aliases = self.aliases()?;
        let path = self.sct_dir().join("aliases.txt");
        if aliases.is_empty() {
            let _ = std::fs::remove_file(&path);
            return Ok(());
        }
        let mut text = String::from("# written by soa-editor from scenes.txt: a file the game asks for, then the file it is\n");
        for (new, old) in aliases {
            text += &format!("{new} {old}\n");
        }
        std::fs::create_dir_all(self.sct_dir()).map_err(|e| e.to_string())?;
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The folder to give the PC port as `SOAL_SCT_DIR`.
    pub fn sct_dir(&self) -> PathBuf {
        self.root.join("build")
    }

    /// Stems of the project's sources.
    pub fn sources(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.root.join("scripts").join("field"))
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .filter_map(|e| {
                        if !e.path().is_file() { return None; }
                        let name = e.file_name().to_str()?.to_string();
                        name.strip_suffix(".lua").map(str::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default();
        v.sort_by_key(|s| s.to_ascii_lowercase());
        v
    }

    fn stale(&self, stem: &str) -> bool {
        let time = |p: PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let mut source = time(self.lua_path(stem)).max(time(self.texts_path(stem)));
        let dir = self.actors_dir(stem);
        if dir.is_dir() {
            let Ok(files) = crate::actor_scripts::files(&dir) else {
                return true;
            };
            source = source.max(time(dir)).max(files.into_values().filter_map(time).max());
        }
        match (source, time(self.sct_path(stem))) {
            (Some(lua), Some(sct)) => sct < lua,
            (Some(_), None) => true,
            _ => false,
        }
    }

    /// The disc's scripts and the project's, by name; a project source matches a disc script whatever the
    /// case of its name (the game's file lookups ignore case).
    pub fn library(&self, disc: &[PathBuf]) -> Vec<Entry> {
        let mut out: Vec<Entry> = disc
            .iter()
            .filter_map(|p| Some((stem_of(p)?, p.clone())))
            .map(|(stem, p)| Entry { stem, origin: Origin::Disc, disc: Some(p), stale: false })
            .collect();
        for stem in self.sources() {
            let stale = self.stale(&stem);
            match out.iter_mut().find(|e| e.stem.eq_ignore_ascii_case(&stem)) {
                Some(e) => {
                    e.origin = Origin::Modified;
                    e.stem = stem;
                    e.stale = stale;
                }
                None => out.push(Entry { stem, origin: Origin::New, disc: None, stale }),
            }
        }
        out.sort_by_key(|e| e.stem.to_ascii_lowercase());
        out
    }

    /// The Lua text of a script: the project's source, else the disc's script decompiled, its messages
    /// apart (`texts`).
    #[cfg(test)]
    pub fn source(&self, entry: &Entry) -> Result<String, String> {
        Ok(self.source_and_texts(entry)?.0)
    }

    /// The Lua text of a script and its messages: the project's files (a source written before the
    /// messages had a file of their own keeps them in its text), else the disc's script decompiled and
    /// taken apart.
    pub fn source_and_texts(&self, entry: &Entry) -> Result<(String, Texts), String> {
        if entry.origin != Origin::Disc {
            let _lock = self.source_lock()?;
            let text = self.expanded_source(&entry.stem)?;
            return Ok((text, self.texts(&entry.stem)?));
        }
        let disc = entry.disc.as_ref().ok_or("no disc file")?;
        let data = crate::paths::load(disc)?;
        let (doc, _) = sct::lua::decompile(&data)?;
        let (code, texts) = sct::messages::split(&doc);
        Ok((sct::lua::render(&code, &format!("{}.sct", entry.stem)), texts))
    }

    /// The project's texts file of a script (none: no messages apart).
    pub fn texts(&self, stem: &str) -> Result<Texts, String> {
        let path = self.texts_path(stem);
        match std::fs::read_to_string(&path) {
            Ok(s) => Texts::from_json(&s).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Texts::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Write the source and its messages and compile them; the SCT is replaced only when they compile.
    pub fn save(&self, stem: &str, text: &str, texts: &Texts) -> Result<Saved, String> {
        self.save_checked(stem, text, texts, None)
    }

    pub fn save_checked(
        &self,
        stem: &str,
        text: &str,
        texts: &Texts,
        original: Option<(Origin, &str, &Texts)>,
    ) -> Result<Saved, String> {
        let _lock = self.source_lock()?;
        let main = self.lua_path(stem);
        if let Some((origin, saved, saved_texts)) = original {
            let changed = if origin == Origin::Disc {
                main.try_exists().map_err(|e| e.to_string())?
            } else {
                !main.is_file() || self.expanded_source(stem)? != saved || &self.texts(stem)? != saved_texts
            };
            if changed {
                return Err(format!(
                    "{stem} changed on disk. Reopen its script to load those edits before saving."
                ));
            }
        }
        let dir = self.actors_dir(stem);
        let (root, parts) = crate::actor_scripts::partition(text)?;
        let mut paths = crate::actor_scripts::files(&dir)?;
        let mut updates = Vec::new();
        if main.is_file() && !paths.is_empty() {
            for (&id, path) in paths.iter().filter(|(id, _)| !parts.contains_key(id)) {
                // An unfinished Lua long string may hide an existing marker from the lexer.
                // Keep the module on disk until the author has actually removed its markers.
                let anchor = format!("-- @actor M{id:05}");
                let end = format!("-- @endactor M{id:05}");
                if text.lines().any(|l| l.trim_end() == anchor || l.trim_end() == end) {
                    return Err(format!("M{id:05} has an actor marker inside a string or comment. Check its boundaries before saving."));
                }
                updates.push((path.clone(), None));
            }
            paths.retain(|id,_| parts.contains_key(id));
        }
        for (id, body) in parts {
            let path = match paths.get(&id) {
                Some(path) => path.clone(),
                None => {
                    let path = dir.join(format!("M{id:05}.lua"));
                    if std::fs::symlink_metadata(&path).is_ok() {
                        return Err(format!("Actor destination already exists: {}", path.display()));
                    }
                    paths.insert(id, path.clone());
                    path
                }
            };
            updates.push((path, Some(body.into_bytes())));
        }
        updates.push((
            self.texts_path(stem),
            (!texts.is_empty()).then(|| texts.to_json().into_bytes()),
        ));
        updates.push((main, Some(root.into_bytes())));
        crate::actor_scripts::write_sources(updates)?;
        self.compile(stem, text, texts, &paths)
    }

    fn compile(
        &self,
        stem: &str,
        text: &str,
        texts: &Texts,
        paths: &std::collections::BTreeMap<u32, PathBuf>,
    ) -> Result<Saved, String> {
        match sct::messages::compile(text, texts) {
            Ok(bytes) => {
                crate::assets::atomic_write(&self.sct_path(stem), &bytes)?;
                Ok(Saved::Compiled(bytes.len()))
            }
            Err(e) => Ok(Saved::NotCompiled(crate::actor_scripts::diagnostic(text, &e, paths))),
        }
    }

    /// Compile every source again and write the aliases of `scenes.txt` (reported as `scenes.txt`).
    pub fn build(&self) -> Vec<(String, Result<Saved, String>)> {
        let _lock = match self.source_lock() {
            Ok(lock) => lock,
            Err(e) => return vec![("scripts".into(), Err(e))],
        };
        let mut out: Vec<(String, Result<Saved, String>)> = self
            .sources()
            .into_iter()
            .map(|stem| {
                let r = self.expanded_source(&stem).and_then(|text| {
                    self.compile(
                        &stem,
                        &text,
                        &self.texts(&stem)?,
                        &crate::actor_scripts::files(&self.actors_dir(&stem))?,
                    )
                });
                (stem, r)
            })
            .collect();
        if let Err(e) = self.write_aliases() {
            out.push(("scenes.txt".into(), Err(e)));
        }
        out
    }

    /// Take a script out of the project: the disc's version applies again (or a new script is gone).
    pub fn remove(&self, stem: &str) -> Result<(), String> {
        let _lock = self.source_lock()?;
        let paths = crate::actor_scripts::files(&self.actors_dir(stem))?;
        let updates = paths
            .into_values()
            .chain([self.lua_path(stem), self.texts_path(stem), self.sct_path(stem)])
            .map(|path| (path, None))
            .collect();
        crate::actor_scripts::write_sources(updates)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("soa-editor-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn new_script_saves_compiles_and_lists() {
        let root = temp("new");
        let p = Project::new(&root);
        check_name("me900a").unwrap();
        assert!(check_name("bad name").is_err());
        let Saved::Compiled(n) = p.save("me900a", &template("me900a"), &Texts::default()).unwrap() else { panic!("template does not compile") };
        assert!(n > 12 && p.sct_path("me900a").is_file());
        let disc = vec![PathBuf::from("x/field/ME201A.sct")];
        let lib = p.library(&disc);
        assert_eq!(lib.len(), 2);
        assert_eq!((lib[1].stem.as_str(), lib[1].origin, lib[1].stale), ("me900a", Origin::New, false));
        // a source that does not compile keeps the previous SCT and is marked stale
        std::thread::sleep(std::time::Duration::from_millis(20));
        let Saved::NotCompiled(e) = p.save("me900a", "version(2002, 6, 14, 0)\nnot_a_command()\n", &Texts::default()).unwrap() else {
            panic!("compiled")
        };
        assert!(e.starts_with("line 2:"), "{e}");
        assert_eq!(std::fs::metadata(p.sct_path("me900a")).unwrap().len() as usize, n);
        assert!(p.library(&disc)[1].stale);
        // a project source of a disc script, spelled in another case, marks it modified
        p.save("ME201A", &template("ME201A"), &Texts::default()).unwrap();
        let lib = p.library(&disc);
        assert_eq!((lib[0].origin, lib[0].disc.is_some()), (Origin::Modified, true));
        p.remove("ME201A").unwrap();
        assert_eq!(p.library(&disc)[0].origin, Origin::Disc);
        let texts = Texts::from_json(r#"{"messages": [{"id": "MHELLO", "text": "Hi\\e"}]}"#).unwrap();
        let code = "version(2002, 6, 14, 0)\n::init::\nskip(1)\nPRINT_MES(MHELLO, default2)\nstop()\n";
        let Saved::Compiled(_) = p.save("me901a", code, &texts).unwrap() else { panic!("not compiled") };
        assert!(p.texts_path("me901a").is_file());
        assert_eq!(p.texts("me901a").unwrap(), texts);
        assert!(p.build().iter().any(|(stem, r)| stem == "me901a" && matches!(r, Ok(Saved::Compiled(_)))));
        p.remove("me901a").unwrap();
        assert!(!p.texts_path("me901a").exists() && !p.sct_path("me901a").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn map_edits_round_trip_and_apply() {
        let root = temp("maps");
        let p = Project::new(&root);
        let edits = MapChanges {
            copies: vec![(4114, 4113)],
            fields: vec![
                MapEdit { id: 4113, field: Field::Position, value: [0.0, 16.0, -100.5] },
                MapEdit { id: 4113, field: Field::Rotation, value: [0.0, 90.0, 0.0] },
            ],
            values: vec![(4114, 8, 35)],
            ..Default::default()
        };
        p.set_map_edits("field/A101B.mld", &edits).unwrap();
        assert_eq!(p.edited_maps(), vec!["a101b.mld".to_string()]);
        assert_eq!(p.map_edits("a101b.mld").unwrap(), edits);
        // a map of two records; the second is object 4113
        let mut map = vec![0u8; 0x18 + 2 * 0x68];
        map[..8].copy_from_slice(&[0, 0, 0, 2, 0, 0, 0, 0x18]);
        map[0x18 + 0x68 + 4..0x18 + 0x68 + 8].copy_from_slice(&4113u32.to_be_bytes());
        let fields = MapChanges { fields: edits.fields.clone(), ..Default::default() };
        let map = apply_map_changes(&map, &fields).unwrap();
        let f = |o: usize| f32::from_bits(u32::from_be_bytes(map[o..o + 4].try_into().unwrap()));
        let rec = 0x18 + 0x68;
        assert_eq!((f(rec + 0x44), f(rec + 0x4C), f(rec + 0x54)), (0.0, -100.5, 90.0));
        let other = MapChanges { fields: vec![MapEdit { id: 1, field: Field::Scale, value: [1.0; 3] }], ..Default::default() };
        assert!(apply_map_changes(&map, &other).is_err());
        p.set_map_edits("a101b.mld", &MapChanges::default()).unwrap();
        assert!(p.edited_maps().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scene_names_and_aliases() {
        assert_eq!(scene_of("me201a"), Some((201, 'a')));
        assert_eq!(scene_of("ME355A"), Some((355, 'a')));
        assert_eq!((scene_of("me600a"), scene_of("me20a"), scene_of("me2011"), scene_of("xx201a")), (None, None, None, None));
        assert_eq!(map_of("me101B").as_deref(), Some("field/a101b.mld"));
        let root = temp("scenes");
        let p = Project::new(&root);
        p.set_scene_map("me201z", "me201a").unwrap();
        p.set_scene_map("me201z", "me101b").unwrap();
        assert_eq!(p.scene_map("ME201Z").as_deref(), Some("me101b"));
        assert_eq!(p.aliases().unwrap(), vec![("field/a201z.mld".to_string(), "field/a101b.mld".to_string())]);
        p.build();
        let written = std::fs::read_to_string(p.sct_dir().join("aliases.txt")).unwrap();
        assert!(written.lines().any(|l| l == "field/a201z.mld field/a101b.mld"), "{written}");
        std::fs::write(p.scenes_path(), "me201z\n").unwrap();
        assert!(p.scenes().is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
