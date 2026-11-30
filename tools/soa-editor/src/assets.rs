//! Project-owned texture sources and their GameCube representation.
use crate::gvr;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    pub source: PathBuf,
}

pub fn folder(root: &Path) -> PathBuf {
    root.join("assets/textures")
}

pub fn valid_id(id: &str) -> bool {
    id.starts_with("soa") && id.len() <= 26 && id.bytes().all(|c| c.is_ascii_alphanumeric())
}

pub fn list(root: &Path) -> Vec<(String, Asset)> {
    let mut rows = Vec::new();
    if let Ok(entries) = fs::read_dir(folder(root)) {
        for entry in entries.flatten() {
            let id = entry.file_name().to_string_lossy().into_owned();
            if valid_id(&id)
                && let Ok(bytes) = fs::read(entry.path().join("asset.json"))
                && let Ok(asset) = serde_json::from_slice::<Asset>(&bytes)
            {
                rows.push((id, asset));
            }
        }
    }
    rows.sort_by(|a, b| a.1.name.cmp(&b.1.name).then(a.0.cmp(&b.0)));
    rows
}

pub fn atomic_write(path: &Path, data: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("missing parent directory")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    tmp.write_all(data).map_err(|e| e.to_string())?;
    tmp.persist(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(())
}

fn read_source(path: &Path) -> Result<Vec<u8>, String> {
    if fs::metadata(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .len()
        > 32 << 20
    {
        return Err("PNG exceeds 32 MiB".into());
    }
    fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn import(root: &Path, path: &Path) -> Result<String, String> {
    let bytes = read_source(path)?;
    encode(&bytes)?;
    let library = folder(root);
    fs::create_dir_all(&library).map_err(|e| e.to_string())?;
    let dir = tempfile::Builder::new()
        .prefix("soa")
        .rand_bytes(12)
        .tempdir_in(library)
        .map_err(|e| e.to_string())?;
    let asset = Asset {
        name: path
            .file_name()
            .ok_or("missing PNG filename")?
            .to_string_lossy()
            .into_owned(),
        source: fs::canonicalize(path).map_err(|e| e.to_string())?,
    };
    fs::write(dir.path().join("source.png"), bytes).map_err(|e| e.to_string())?;
    atomic_write(
        &dir.path().join("asset.json"),
        &serde_json::to_vec_pretty(&asset).map_err(|e| e.to_string())?,
    )?;
    Ok(dir.keep().file_name().unwrap().to_string_lossy().into_owned())
}

pub fn reimport(root: &Path, id: &str, source: &Path) -> Result<(), String> {
    if !valid_id(id) {
        return Err("invalid asset ID".into());
    }
    let bytes = read_source(source)?;
    encode(&bytes)?;
    let dir = folder(root).join(id);
    let spec = dir.join("asset.json");
    let mut asset: Asset =
        serde_json::from_slice(&fs::read(&spec).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let path = fs::canonicalize(source).map_err(|e| e.to_string())?;
    if asset.source != path {
        asset.source = path;
        atomic_write(&spec, &serde_json::to_vec_pretty(&asset).map_err(|e| e.to_string())?)?;
    }
    atomic_write(&dir.join("source.png"), &bytes)
}

pub fn game_texture(root: &Path, id: &str) -> Result<Vec<u8>, String> {
    if !valid_id(id) {
        return Err("invalid asset ID".into());
    }
    encode(&read_source(&folder(root).join(id).join("source.png"))?)
}

pub fn preview(root: &Path, id: &str) -> Result<gvr::Texture, String> {
    let data = game_texture(root, id)?;
    gvr::gvrt(&data, 16)
}

/// A GCIX prefix keeps the GVRT pixels 32-byte aligned, as in the original MLDs.
fn encode(png: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoder = png::Decoder::new(png);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| format!("PNG: {e}"))?;
    let (w, h) = (reader.info().width as usize, reader.info().height as usize);
    if !(1..=1024).contains(&w) || !(1..=1024).contains(&h) {
        return Err(format!("PNG is {w} × {h}; GameCube textures support up to 1024 × 1024"));
    }
    let mut buf = vec![0; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(32 + gvr::image_size(w, h, 5).unwrap());
    out.extend_from_slice(b"GCIX\x08\0\0\0\0\0\0\0\0\0\0\0GVRT");
    out.extend_from_slice(&((gvr::image_size(w, h, 5).unwrap() + 8) as u32).to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 5]);
    out.extend_from_slice(&(w as u16).to_be_bytes());
    out.extend_from_slice(&(h as u16).to_be_bytes());
    for by in (0..h).step_by(4) {
        for bx in (0..w).step_by(4) {
            for y in by..by + 4 {
                for x in bx..bx + 4 {
                    let i = (y.min(h - 1) * w + x.min(w - 1)) * frame.color_type.samples();
                    let c = &buf[i..];
                    let (r, g, b, a) = match frame.color_type {
                        png::ColorType::Rgb => (c[0], c[1], c[2], 255),
                        png::ColorType::Rgba => (c[0], c[1], c[2], c[3]),
                        png::ColorType::Grayscale => (c[0], c[0], c[0], 255),
                        png::ColorType::GrayscaleAlpha => (c[0], c[0], c[0], c[1]),
                        _ => return Err("unexpanded indexed PNG".into()),
                    };
                    let pixel = if a == 255 {
                        0x8000 | ((r as u16 >> 3) << 10) | ((g as u16 >> 3) << 5) | (b as u16 >> 3)
                    } else {
                        ((a as u16 >> 5) << 12) | ((r as u16 >> 4) << 8) | ((g as u16 >> 4) << 4) | (b as u16 >> 4)
                    };
                    out.extend_from_slice(&pixel.to_be_bytes());
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tiled_png_preserves_corner_positions_and_transparency() {
        let (w, h) = (7, 5);
        let mut rgba = vec![0; w * h * 4];
        for (i, p) in rgba.chunks_exact_mut(4).enumerate() {
            p.copy_from_slice(&[i as u8 * 7, 31, 143, if i % 3 == 0 { 0 } else { 255 }]);
        }
        let mut bytes = vec![];
        {
            let mut enc = png::Encoder::new(&mut bytes, w as u32, h as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.write_header().unwrap().write_image_data(&rgba).unwrap();
        }
        let gvr = encode(&bytes).unwrap();
        assert_eq!(gvr.len() % 32, 0);
        let decoded = gvr::gvrt(&gvr, 16).unwrap();
        for (src, dst) in rgba.chunks_exact(4).zip(decoded.rgba.chunks_exact(4)) {
            assert_eq!(src[3], dst[3]);
            for channel in 0..3 {
                assert!(src[channel].abs_diff(dst[channel]) <= 16);
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("source.png");
        fs::write(&p, &bytes).unwrap();
        let id = import(tmp.path(), &p).unwrap();
        let other = import(tmp.path(), &p).unwrap();
        assert_ne!(id, other);
        fs::write(&p, b"not PNG").unwrap();
        assert!(reimport(tmp.path(), &id, &p).is_err());
        assert_eq!(game_texture(tmp.path(), &id).unwrap(), gvr);
    }
}
