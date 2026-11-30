//! Run a scene in the PC port: the project's scripts (`SOAL_SCT_DIR`), the scene to start in
//! (`SOAL_SCENE`, which skips the title and its menus), and a memory card of its own under
//! `build/editor-play/`, so that the user's saves are not touched. The port's log goes there too, and the
//! trace of what the scene's script runs (`SOAL_SCT_TRACE`, port/host/script_trace.c), which the Script workspace
//! shows as highlighted lines.

use crate::project::{scene_of, Project};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

/// The repository (two levels above this crate): the port's build is found from it.
pub fn repository() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    std::path::absolute(&dir).unwrap_or(dir)
}

/// The PC port's program: SOAL_PORT, else the repository's build.
pub fn port_program() -> PathBuf {
    std::env::var_os("SOAL_PORT").map(PathBuf::from).unwrap_or_else(|| {
        if cfg!(windows) {
            repository().join("build/port-win/soal.exe")
        } else if cfg!(target_os = "macos") {
            repository().join("build/port-macos/soal")
        } else {
            repository().join("build/port/soal")
        }
    })
}

/// Where the port writes the trace of the running script.
pub fn trace_path() -> PathBuf {
    repository().join("build").join("editor-play").join("trace.bin")
}

/// The port's log (what it prints) for a run started by the editor.
pub fn log_path() -> PathBuf {
    repository().join("build").join("editor-play").join("run.log")
}

/// What the scene's script has run, as the port last wrote it.
#[derive(Clone, Debug, PartialEq)]
pub struct Trace {
    /// Grows with every script the game loads.
    pub generation: u32,
    pub frame: u32,
    /// The script's file name as the game opened it (`field/me201a.sct`).
    pub script: String,
    /// The main thread's last instruction: a word position in the code.
    pub current: Option<usize>,
    /// Word positions where an instruction started.
    pub ran: Vec<usize>,
}

impl Trace {
    /// Does the trace belong to script `stem`?
    pub fn is_of(&self, stem: &str) -> bool {
        let file = self.script.rsplit('/').next().unwrap_or("");
        file.rsplit_once('.').is_some_and(|(s, _)| s.eq_ignore_ascii_case(stem))
    }
}

/// Read a trace file; None while it is missing or being written.
pub fn read_trace(path: &Path) -> Option<Trace> {
    let b = std::fs::read(path).ok()?;
    let word = |at: usize| -> Option<u32> { Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?)) };
    if b.get(..8)? != b"SCTTRACE" || word(8)? != 1 {
        return None;
    }
    let (generation, frame, current, n) = (word(12)?, word(16)?, word(20)?, word(24)? as usize);
    let script = String::from_utf8_lossy(b.get(28..28 + n)?).into_owned();
    let words = word(28 + n)? as usize;
    let bits = b.get(32 + n..)?;
    if bits.len() != words.div_ceil(8) {
        return None;
    }
    let ran = (0..words).filter(|k| bits[k / 8] >> (k % 8) & 1 == 1).collect();
    Some(Trace { generation, frame, script, current: (current != u32::MAX).then_some(current as usize), ran })
}

/// Why a script cannot be started, if it cannot.
pub fn ready(stem: &str) -> Result<(), String> {
    if scene_of(stem).is_none() {
        return Err(format!("{stem} is not a scene (me, three digits, a letter): only scenes can be started"));
    }
    if !port_program().is_file() {
        return Err(format!("no PC port at {}: build it with `make build port`", port_program().display()));
    }
    Ok(())
}

/// Start the port in scene `stem` with the project's compiled scripts; `disc` is the disc's files folder
/// (the parent of `field/`). The project must be built already.
pub fn launch(stem: &str, project: &Project, disc: &Path) -> Result<Child, String> {
    ready(stem)?;
    let settings = crate::settings::ProjectSettings::load(&project.root)?;
    let repo = repository().canonicalize().unwrap_or_else(|_| repository());
    // The macOS guest mounts the checkout as its working directory.
    let guest_path = |p: &Path| {
        let path = crate::paths::tidy(&std::path::absolute(p).unwrap_or_else(|_| p.to_owned()));
        if cfg!(target_os = "macos") { path.strip_prefix(&repo).unwrap_or(&path).to_owned() } else { path }
    };
    let out = repo.join("build").join("editor-play");
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let _ = std::fs::remove_file(trace_path());
    let mut command = Command::new(port_program());
    command.current_dir(&repo);
    if let Some(settings) = settings { settings.configure(&mut command); }
    for key in ["SOAL_FRAMES", "SOAL_DUMP", "SOAL_VIDEO", "SOAL_WAV", "SOAL_PAD", "SOAL_POKE", "SOAL_SCENE_SELECT", "SOAL_WINDOW"] {
        command.env_remove(key);
    }
    command
        .env("SOAL_SCENE", stem)
        .env("SOAL_SCT_DIR", guest_path(&project.sct_dir()))
        .env("SOAL_DISC", guest_path(disc))
        .env("SOAL_CARD", guest_path(&out.join("card-a.raw")))
        .env("SOAL_SCT_TRACE", guest_path(&trace_path()));
    let dol = disc.join("..").join("sys").join("main.dol");
    if dol.is_file() {
        command.env("SOAL_DOL", guest_path(&dol));
    }
    let log = std::fs::File::create(log_path()).map_err(|e| e.to_string())?;
    command.stderr(log.try_clone().map_err(|e| e.to_string())?).stdout(log);
    command.spawn().map_err(|e| format!("{}: {e}", port_program().display()))
}
