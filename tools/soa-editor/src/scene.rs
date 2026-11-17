//! An opened MLD: its records, models (with textures resolved by name) and motions.

use crate::gvr::{self, Texture};
use crate::ninja::{chunk, mld, motion, njcm};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

pub struct ModelFile {
    pub data: Vec<u8>,
    pub mld: mld::Mld,
    textures: HashMap<String, Option<Arc<Texture>>>,
}

pub struct LoadedModel {
    pub block: mld::ModelBlock,
    pub tree: njcm::Tree,
    /// Decoded textures in texture-id order (None when the name is not embedded in this file).
    pub textures: Vec<Option<Arc<Texture>>>,
}

impl ModelFile {
    pub fn open(path: &Path) -> Result<ModelFile, String> {
        let data = crate::paths::load(path)?;
        let mld = mld::parse(&data)?;
        Ok(ModelFile { data, mld, textures: HashMap::new() })
    }

    pub fn texture(&mut self, name: &str) -> Option<Arc<Texture>> {
        if let Some(t) = self.textures.get(name) {
            return t.clone();
        }
        let t = self
            .mld
            .textures
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(name))
            .and_then(|e| gvr::texture_record(&self.data, e.offset, e.size).ok())
            .map(Arc::new);
        self.textures.insert(name.to_string(), t.clone());
        t
    }

    pub fn model(&mut self, block_offset: usize) -> Result<LoadedModel, String> {
        let block = mld::model_block(&self.data, block_offset)?;
        let (_, res) = chunk(&self.data, block.njcm)?;
        let tree = njcm::parse(res)?;
        let names = block.textures.clone();
        let textures = names.iter().map(|n| self.texture(n)).collect();
        Ok(LoadedModel { block, tree, textures })
    }

    /// The motion chunk at a file offset: its tag, and the parsed motion for NMDM.
    pub fn motion(&self, off: usize) -> Result<(String, Option<motion::Motion<'_>>), String> {
        let (tag, res) = chunk(&self.data, off)?;
        let tag = String::from_utf8_lossy(tag).into_owned();
        if tag == "NMDM" { Ok((tag, Some(motion::parse(res)?))) } else { Ok((tag, None)) }
    }
}
