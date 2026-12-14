//! Recognizing what is in photos, on this computer.
//!
//! A [`Model`] turns pictures and short English phrases into vectors in one
//! space, so a picture can be compared with any phrase. It runs SigLIP on the
//! CPU from a model folder in the Hugging Face layout (`config.json`,
//! `model.safetensors`, `spiece.model`). [`tags`] decides from those vectors
//! which tags a picture has. Nothing here reaches the network.

mod model;
pub mod tags;
pub mod tokenizer;

use std::path::Path;

use candle_core::{DType, Device, Module, Tensor};
use candle_nn::VarBuilder;
use image::RgbImage;
use image::imageops::FilterType;

pub use tags::Classifier;
pub use tokenizer::Tokenizer;

/// The model MediaNest uses, as named on Hugging Face. Its folder takes the
/// part after the slash for a name.
pub const MODEL_REPOSITORY: &str = "google/siglip-base-patch16-224";

/// The exact revision of [`MODEL_REPOSITORY`] that is downloaded, so what is
/// fetched is the model MediaNest was tested with and never whatever the
/// repository holds today.
pub const MODEL_REVISION: &str = "7fd15f0689c79d79e38b1c2e2e2370a7bf2761ed";

/// A file of the model: its name, and the size and SHA-256 it has in
/// [`MODEL_REVISION`].
#[derive(Clone, Copy, Debug)]
pub struct ModelFile {
    pub name: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

/// The files a model folder holds.
pub const MODEL_FILES: [ModelFile; 3] = [
    ModelFile {
        name: "config.json",
        bytes: 432,
        sha256: "cd85b3d28829722820bcb89a2cfbb4160e55fd359249a3044da724166a8d9688",
    },
    ModelFile {
        name: "model.safetensors",
        bytes: 812_672_320,
        sha256: "2c63cb7d1f2e95ba501893cbb8faeb4ea9a3af295498d35097126228659c2af8",
    },
    ModelFile {
        name: "spiece.model",
        bytes: 798_330,
        sha256: "1e5036bed065526c3c212dfbe288752391797c4bb1a284aa18c9a0b23fcaf8ec",
    },
];

/// Phrases the model can read, offered as a starting vocabulary: one tag
/// per line, its name, a colon, and phrases separated by semicolons.
pub const SUGGESTED_TAGS: &str = include_str!("../data/tags.txt");

#[derive(Debug, thiserror::Error)]
pub enum VisionError {
    #[error("the model folder has no {0}")]
    Missing(&'static str),
    #[error("could not read the model: {0}")]
    Io(#[from] std::io::Error),
    #[error("the model is not usable: {0}")]
    Format(String),
    #[error("the model failed: {0}")]
    Compute(#[from] candle_core::Error),
}

pub type Result<T, E = VisionError> = std::result::Result<T, E>;

/// A tag of the suggested vocabulary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuggestedTag {
    pub name: String,
    pub phrases: Vec<String>,
}

/// The tags of [`SUGGESTED_TAGS`].
#[must_use]
pub fn suggested_tags() -> Vec<SuggestedTag> {
    SUGGESTED_TAGS
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| {
            let (name, phrases) = line.split_once(':')?;
            Some(SuggestedTag {
                name: name.trim().to_owned(),
                phrases: phrases
                    .split(';')
                    .map(str::trim)
                    .filter(|phrase| !phrase.is_empty())
                    .map(str::to_owned)
                    .collect(),
            })
        })
        .collect()
}

/// A loaded model.
pub struct Model {
    vision: model::VisionTower,
    text: model::TextTower,
    tokenizer: Tokenizer,
    logit_scale: f32,
    logit_bias: f32,
    threads: rayon::ThreadPool,
}

impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model").finish_non_exhaustive()
    }
}

fn scalar(tensors: &std::collections::HashMap<String, Tensor>, name: &str) -> Result<f32> {
    let value = tensors
        .get(name)
        .ok_or_else(|| VisionError::Format(format!("no {name}")))?;
    Ok(value
        .flatten_all()?
        .to_vec1::<f32>()?
        .first()
        .copied()
        .unwrap_or(0.0))
}

impl Model {
    /// Loads a model folder. Computation uses at most `threads` threads.
    pub fn load(folder: &Path, threads: usize) -> Result<Self> {
        for file in MODEL_FILES {
            if !folder.join(file.name).is_file() {
                return Err(VisionError::Missing(file.name));
            }
        }
        let config: model::Config =
            serde_json::from_slice(&std::fs::read(folder.join("config.json"))?)
                .map_err(|error| VisionError::Format(error.to_string()))?;
        for tower in [&config.text_config, &config.vision_config] {
            if tower.hidden_act != "gelu_pytorch_tanh" {
                return Err(VisionError::Format(format!(
                    "unsupported activation {}",
                    tower.hidden_act
                )));
            }
        }
        let device = Device::Cpu;
        let tensors = candle_core::safetensors::load(folder.join("model.safetensors"), &device)?;
        let logit_scale = scalar(&tensors, "logit_scale")?.exp();
        let logit_bias = scalar(&tensors, "logit_bias")?;
        let vb = VarBuilder::from_tensors(tensors, DType::F32, &device);
        let tokenizer = Tokenizer::from_bytes(&std::fs::read(folder.join("spiece.model"))?)?;
        Ok(Self {
            vision: model::VisionTower::new(&config.vision_config, &vb.pp("vision_model"))?,
            text: model::TextTower::new(&config.text_config, &vb.pp("text_model"))?,
            tokenizer,
            logit_scale,
            logit_bias,
            threads: rayon::ThreadPoolBuilder::new()
                .num_threads(threads.max(1))
                .thread_name(|index| format!("vision-{index}"))
                .build()
                .map_err(|error| VisionError::Format(error.to_string()))?,
        })
    }

    /// How much a unit logit of similarity counts: `exp(t)` of SigLIP.
    #[must_use]
    pub const fn logit_scale(&self) -> f32 {
        self.logit_scale
    }

    #[must_use]
    pub const fn logit_bias(&self) -> f32 {
        self.logit_bias
    }

    /// Width and height of the pictures the model looks at.
    #[must_use]
    pub const fn image_size(&self) -> usize {
        self.vision.image_size
    }

    /// The model's input for a picture: resized to a square without
    /// cropping, channels first, values in `[-1, 1]`.
    fn pixels(&self, picture: &RgbImage) -> Vec<f32> {
        let size = u32::try_from(self.image_size()).unwrap_or(224);
        let resized = image::imageops::resize(picture, size, size, FilterType::Triangle);
        let plane = resized.as_raw().len() / 3;
        let mut pixels = vec![0.0f32; resized.as_raw().len()];
        for (index, value) in resized.as_raw().iter().enumerate() {
            pixels[(index % 3) * plane + index / 3] = f32::from(*value) / 127.5 - 1.0;
        }
        pixels
    }

    fn rows(tensor: &Tensor) -> Result<Vec<Vec<f32>>> {
        Ok(model::normalize(tensor)?.to_vec2::<f32>()?)
    }

    /// Unit-length vectors of pictures.
    pub fn embed_pictures(&self, pictures: &[RgbImage]) -> Result<Vec<Vec<f32>>> {
        if pictures.is_empty() {
            return Ok(Vec::new());
        }
        let size = self.image_size();
        let pixels: Vec<f32> = pictures
            .iter()
            .flat_map(|picture| self.pixels(picture))
            .collect();
        self.threads.install(|| {
            let input = Tensor::from_vec(pixels, (pictures.len(), 3, size, size), &Device::Cpu)?;
            Self::rows(&self.vision.forward(&input)?)
        })
    }

    /// Unit-length vectors of phrases.
    pub fn embed_phrases(&self, phrases: &[&str]) -> Result<Vec<Vec<f32>>> {
        if phrases.is_empty() {
            return Ok(Vec::new());
        }
        let length = self.text.length;
        let ids: Vec<u32> = phrases
            .iter()
            .flat_map(|phrase| self.tokenizer.encode_padded(phrase, length))
            .collect();
        self.threads.install(|| {
            let input = Tensor::from_vec(ids, (phrases.len(), length), &Device::Cpu)?;
            Self::rows(&self.text.forward(&input)?)
        })
    }

    /// The tokenizer, for checking how phrases are read.
    #[must_use]
    pub const fn tokenizer(&self) -> &Tokenizer {
        &self.tokenizer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggested_tags_are_well_formed() {
        let tags = suggested_tags();
        assert!(tags.len() >= 30, "{}", tags.len());
        let mut names: Vec<&str> = tags.iter().map(|tag| tag.name.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), tags.len(), "names are unique");
        for tag in &tags {
            assert!(!tag.phrases.is_empty(), "{} has phrases", tag.name);
            assert_eq!(tag.name, tag.name.to_lowercase());
        }
    }

    #[test]
    fn missing_files_are_reported() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(matches!(
            Model::load(dir.path(), 1),
            Err(VisionError::Missing("config.json"))
        ));
    }
}
