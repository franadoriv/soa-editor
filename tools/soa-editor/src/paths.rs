//! Finding the extracted disc. Nothing here writes to disk.

use std::path::{Path, PathBuf};

/// A path without `.` and `..` (the defaults are made from the crate's folder), for showing.
pub fn tidy(p: &Path) -> PathBuf {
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

/// Accepts an extraction root (`extracted/GEAE8P`), its `files/` folder, or a folder that holds
/// extractions (`extracted/`). Returns the `files/` folder.
pub fn files_dir(p: &Path) -> Option<PathBuf> {
    if p.join("field").is_dir() {
        return Some(p.to_path_buf());
    }
    if p.join("files").join("field").is_dir() {
        return Some(p.join("files"));
    }
    let mut subs: Vec<PathBuf> = std::fs::read_dir(p)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    subs.sort();
    subs.into_iter()
        .map(|s| s.join("files"))
        .find(|f| f.join("field").is_dir())
}

/// Where an extracted disc is looked for inside a folder: `build/disc-extract`, where the repository's
/// README extracts it (`dtk disc extract … build/disc-extract`), then `extracted`.
const PLACES: [&str; 2] = ["build/disc-extract", "extracted"];

/// Default search: those places two levels above this crate (the repository's), then beside the working
/// directory or the executable, or any of their parents.
pub fn default_candidates() -> Vec<PathBuf> {
    let mut roots = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")];
    if let Ok(cwd) = std::env::current_dir() {
        roots.extend(cwd.ancestors().map(Path::to_path_buf));
    }
    if let Ok(exe) = std::env::current_exe() {
        roots.extend(exe.ancestors().skip(1).map(Path::to_path_buf));
    }
    roots.iter().flat_map(|r| PLACES.iter().map(move |p| r.join(p))).collect()
}

pub fn locate(explicit: Option<&Path>) -> Result<PathBuf, String> {
    let candidates = match explicit {
        Some(p) => vec![p.to_path_buf()],
        None => default_candidates(),
    };
    candidates
        .iter()
        .find_map(|c| files_dir(c))
        .ok_or_else(|| match explicit {
            Some(p) => format!("no extracted disc (files/field) under {}", p.display()),
            None => "no extracted disc found (looked for field/ under build/disc-extract and extracted); pass --root <extracted folder>".to_string(),
        })
}

/// Every `.sct` file in `files/field`, sorted by name.
pub fn scripts(files: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(files.join("field"))
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("sct")))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|p| p.file_name().map(|n| n.to_ascii_lowercase()));
    v
}

/// Every file under `files/` with the extension, sorted by relative path.
pub fn files_with_extension(files: &Path, ext: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut dirs = vec![files.to_path_buf()];
    while let Some(d) = dirs.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.filter_map(|e| e.ok()) {
            let p = e.path();
            if p.is_dir() {
                dirs.push(p);
            } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)) {
                out.push(p);
            }
        }
    }
    out.sort_by_key(|p| p.strip_prefix(files).unwrap_or(p).to_string_lossy().to_ascii_lowercase());
    out
}

/// A path under the repository's ignored `extracted/assets-output/` (game-derived output stays there).
pub fn output_path(name: &str) -> Result<PathBuf, String> {
    let rel = Path::new(name);
    if rel.is_absolute() || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return Err("--out must be a plain relative path (it is placed under extracted/assets-output)".into());
    }
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("extracted").join("assets-output");
    let out = base.join(rel);
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

pub fn load(path: &Path) -> Result<Vec<u8>, String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if crate::aklz::is_aklz(&data) {
        crate::aklz::decompress(&data)
    } else {
        Ok(data)
    }
}
