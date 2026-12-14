//! Recognition: finding tags in pictures with a model on this computer.
//!
//! The model is installed once per computer, under [`models_home`], from a
//! folder that holds its files. Pictures are looked at from their thumbnails; their vectors are
//! kept next to the thumbnail cache. The tags that are looked for, their
//! phrases and the user's corrections live in the catalog, and so do the
//! tags each picture was found to have, recomputed whenever tags,
//! corrections, pictures or moments change. Nothing here reaches the network.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::MutexGuard;

use medianest_catalog::{ModelScale, Subject, Tag, VectorStore};
use medianest_core::{AssetId, AssetUuid, MomentId, TagId};
use medianest_vision::tags::{Classifier, mean_direction, sigmoid, similar_tags, smooth, yielding};
use medianest_vision::{MODEL_FILES, Model, suggested_tags};
use serde::Serialize;

use crate::events::Event;
use crate::jobs::JobContext;
use crate::{Error, Library, Result, lock};

/// Pictures looked at together.
const BATCH: usize = 8;
/// Set once the suggested tags were offered, so removing them is final.
const SUGGESTED_KEY: &str = "tags_suggested";

/// Where recognition models are installed.
#[must_use]
pub fn models_home() -> PathBuf {
    medianest_media::folders::data().join("models")
}

/// A tag ready to be found in pictures.
struct ScoredTag {
    id: TagId,
    direction: Vec<f32>,
    /// The user marked some picture as showing it.
    taught: bool,
    classifier: Classifier,
    corrections: HashMap<AssetId, bool>,
}

/// What recognizing pictures can do right now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct VisionStatus {
    /// The installed model, if any.
    pub model: Option<String>,
    /// Pictures the model can look at.
    pub pictures: u64,
    /// Of those, pictures the model has looked at.
    pub seen: u64,
}

/// The phrases a tag made from its name alone starts with: the name as
/// it is and with an article, which the model reads as one thing, so
/// "rocket" means the vehicle more than the salad or a pet's name, while a
/// name such as "snow" keeps its own sense.
fn default_phrases(name: &str) -> Vec<String> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = name.to_lowercase();
    if ["a ", "an ", "the "]
        .iter()
        .any(|article| lower.starts_with(article))
    {
        return vec![format!("a photo of {name}")];
    }
    let article = if lower.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    };
    vec![
        format!("a photo of {name}"),
        format!("a photo of {article} {name}"),
    ]
}

impl Library {
    /// The folder of the installed model and its name.
    pub(crate) fn installed_model(&self) -> Option<(String, PathBuf)> {
        let mut folders: Vec<PathBuf> = std::fs::read_dir(&self.inner.models)
            .ok()?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                MODEL_FILES
                    .iter()
                    .all(|file| path.join(file.name).is_file())
            })
            .collect();
        folders.sort();
        let folder = folders.pop()?;
        let name = folder.file_name()?.to_string_lossy().into_owned();
        Some((name, folder))
    }

    /// Whether a recognition model is installed on this computer.
    #[must_use]
    pub fn has_model(&self) -> bool {
        self.installed_model().is_some()
    }

    fn vectors(&self) -> Result<MutexGuard<'_, Option<VectorStore>>> {
        let mut store = lock(&self.inner.vectors);
        if store.is_none() {
            let root = self.inner.cache.root();
            let name = root.file_name().map_or_else(
                || "library".into(),
                |name| name.to_string_lossy().into_owned(),
            );
            *store = Some(VectorStore::open(
                &root.with_file_name(format!("{name}.vectors.sqlite3")),
            )?);
        }
        Ok(store)
    }

    fn load_model(folder: &Path) -> Result<Model> {
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1));
        Ok(Model::load(folder, threads.max(1))?)
    }

    /// Installs a recognition model from a folder holding `config.json`,
    /// `model.safetensors` and `spiece.model`, such as a download of
    /// `google/siglip-base-patch16-224`. The model is checked, copied for
    /// every library on this computer, and replaces any model installed
    /// before. Returns its name.
    pub fn install_model(&self, folder: &Path) -> Result<String> {
        let model = Self::load_model(folder)?;
        model.embed_phrases(&["a photo of a dog"])?;
        drop(model);
        let name = folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.starts_with('.') && !name.is_empty())
            .ok_or_else(|| Error::Invalid("the model folder needs a name".into()))?;
        let models = &self.inner.models;
        let staging = models.join(format!(".{name}.part"));
        let target = models.join(&name);
        if staging.exists() {
            std::fs::remove_dir_all(&staging).map_err(Error::io(&staging))?;
        }
        std::fs::create_dir_all(&staging).map_err(Error::io(&staging))?;
        for file in MODEL_FILES {
            let destination = staging.join(file.name);
            std::fs::copy(folder.join(file.name), &destination).map_err(Error::io(&destination))?;
        }
        // The model in use stays where it is until the new one is in place:
        // it is moved aside, and put back if the new one cannot take its name.
        let previous = models.join(format!(".{name}.old"));
        if previous.exists() {
            std::fs::remove_dir_all(&previous).map_err(Error::io(&previous))?;
        }
        let replaced = target.exists();
        if replaced {
            std::fs::rename(&target, &previous).map_err(Error::io(&target))?;
        }
        if let Err(error) = std::fs::rename(&staging, &target) {
            if replaced && let Err(restore) = std::fs::rename(&previous, &target) {
                tracing::error!(%restore, "could not put the previous model back");
            }
            return Err(Error::io(&target)(error));
        }
        for entry in std::fs::read_dir(models)
            .map_err(Error::io(models))?
            .flatten()
        {
            let path = entry.path();
            if path != target && path.is_dir() {
                std::fs::remove_dir_all(&path).map_err(Error::io(&path))?;
            }
        }
        tracing::info!(model = %name, "recognition model installed");
        self.offer_suggested_tags()?;
        let _job = self.schedule_understanding();
        Ok(name)
    }

    /// Adds the suggested tags the first time a model is available.
    fn offer_suggested_tags(&self) -> Result<()> {
        let offered = self.read(|db| db.meta(SUGGESTED_KEY))?.is_some();
        if !offered {
            self.add_suggested_tags()?;
            self.write(|writer| writer.set_meta(SUGGESTED_KEY, "1"))?;
        }
        Ok(())
    }

    /// Makes the model look for every suggested tag the library is not
    /// looking for yet. Returns how many it started looking for.
    pub fn add_suggested_tags(&self) -> Result<usize> {
        let known = self.read(|db| db.tags())?;
        let mut added = 0;
        for tag in suggested_tags() {
            let norm = medianest_core::normalize_tag(&tag.name);
            let looked_for = known.iter().any(|known| {
                medianest_core::normalize_tag(&known.name) == norm && known.is_recognized()
            });
            if !looked_for {
                self.write(|writer| writer.create_recognized_tag(&tag.name, &tag.phrases))?;
                added += 1;
            }
        }
        if added > 0 {
            self.tags_edited(None)?;
        }
        Ok(added)
    }

    /// Whether a model is installed and how much of the library it has seen.
    pub fn vision_status(&self) -> Result<VisionStatus> {
        let subjects = self.read(|db| db.recognition_subjects())?;
        let model = self.installed_model().map(|(name, _)| name);
        let seen = match &model {
            Some(name) => {
                let store = self.vectors()?;
                let ids = store
                    .as_ref()
                    .map(|store| store.picture_ids(name))
                    .transpose()?
                    .unwrap_or_default();
                subjects
                    .iter()
                    .filter(|subject| ids.contains(&subject.uuid))
                    .count()
            }
            None => 0,
        };
        Ok(VisionStatus {
            model,
            pictures: subjects.len() as u64,
            seen: seen as u64,
        })
    }

    /// Adds a tag the model looks for, described by `phrases`; with none, by
    /// "a photo of" its name. A tag of that name starts being looked for.
    pub fn add_recognized_tag(&self, name: &str, phrases: &[String]) -> Result<TagId> {
        let phrases = if phrases.iter().all(|phrase| phrase.trim().is_empty()) {
            default_phrases(name)
        } else {
            phrases.to_vec()
        };
        let id = self.write(|writer| writer.create_recognized_tag(name, &phrases))?;
        self.tags_edited(Some(id))?;
        Ok(id)
    }

    /// Renames a tag and changes what the model looks for. With no phrases the
    /// model looks for the tag by its name when `recognized`, and does not
    /// look for it otherwise.
    pub fn edit_tag(
        &self,
        id: TagId,
        name: &str,
        recognized: bool,
        phrases: &[String],
    ) -> Result<TagId> {
        let id = self.rename_tag(id, name)?;
        let phrases = if !recognized {
            Vec::new()
        } else if phrases.iter().all(|phrase| phrase.trim().is_empty()) {
            default_phrases(name)
        } else {
            phrases.to_vec()
        };
        self.write(|writer| writer.set_tag_phrases(id, &phrases))?;
        self.tags_edited(Some(id))?;
        Ok(id)
    }

    /// Says that pictures show the tag (`true`) or do not (`false`), and
    /// refits the tag to every such correction made to it.
    pub fn correct_tag(&self, ids: &[AssetId], tag: TagId, shows: bool) -> Result<()> {
        for id in ids {
            self.write(|writer| writer.set_tag_example(tag, *id, Some(shows)))?;
        }
        self.tags_edited(Some(tag))
    }

    /// After the user changed what is looked for: finds which pictures have
    /// the tags again and tells the interface.
    fn tags_edited(&self, only: Option<TagId>) -> Result<()> {
        self.score_tags(only)?;
        self.emit(Event::TagsChanged);
        self.emit(Event::ContentChanged);
        Ok(())
    }

    /// Recomputes the tags pictures have, for one tag or all, and tells the
    /// interface when anything was computed.
    pub(crate) fn recognize(&self, only: Option<TagId>) -> Result<()> {
        if self.score_tags(only)? {
            self.emit(Event::TagsChanged);
            self.emit(Event::ContentChanged);
        }
        Ok(())
    }

    /// Vectors of phrases, made with the model when not stored yet.
    fn phrase_vectors(
        &self,
        model: &str,
        folder: &Path,
        phrases: &[&str],
    ) -> Result<HashMap<String, Vec<f32>>> {
        let mut found = HashMap::new();
        let mut missing = Vec::new();
        {
            let store = self.vectors()?;
            let Some(store) = store.as_ref() else {
                return Ok(found);
            };
            for phrase in phrases {
                match store.phrase(model, phrase)? {
                    Some(vector) => {
                        found.insert((*phrase).to_owned(), vector);
                    }
                    None => missing.push(*phrase),
                }
            }
        }
        if missing.is_empty() {
            return Ok(found);
        }
        let loaded = Self::load_model(folder)?;
        let vectors = loaded.embed_phrases(&missing)?;
        let mut store = self.vectors()?;
        if let Some(store) = store.as_mut() {
            store.set_scale(
                model,
                ModelScale {
                    scale: loaded.logit_scale(),
                    bias: loaded.logit_bias(),
                },
            )?;
            for (phrase, vector) in missing.iter().zip(vectors) {
                store.put_phrase(model, phrase, &vector)?;
                found.insert((*phrase).to_owned(), vector);
            }
        }
        Ok(found)
    }

    /// Finds which pictures have which tags and stores it. Returns whether
    /// anything was computed: nothing is without a model or picture vectors.
    pub(crate) fn score_tags(&self, only: Option<TagId>) -> Result<bool> {
        let Some((model, folder)) = self.installed_model() else {
            return Ok(false);
        };
        // Every tag is scored, even when only one is stored, because
        // tags are compared with one another on each picture.
        let tags: Vec<Tag> = self
            .read(|db| db.tags())?
            .into_iter()
            .filter(Tag::is_recognized)
            .collect();
        let phrases: Vec<&str> = tags
            .iter()
            .flat_map(|tag| tag.phrases.iter().map(String::as_str))
            .collect();
        let phrase_vectors = self.phrase_vectors(&model, &folder, &phrases)?;
        let (scale, pictures) = {
            let store = self.vectors()?;
            let Some(store) = store.as_ref() else {
                return Ok(false);
            };
            match store.scale(&model)? {
                Some(scale) => (scale, store.pictures(&model)?),
                None => return Ok(false),
            }
        };
        let subjects: Vec<(Subject, &[f32])> = self
            .read(|db| db.recognition_subjects())?
            .into_iter()
            .filter_map(|subject| {
                let vector = pictures.get(&subject.uuid)?.as_slice();
                Some((subject, vector))
            })
            .collect();
        let vector_of: HashMap<AssetId, &[f32]> = subjects
            .iter()
            .map(|(subject, vector)| (subject.id, *vector))
            .collect();
        let examples = self.read(|db| db.tag_examples())?;

        // One rule per tag that has phrase vectors.
        let mut scored = Vec::new();
        for tag in &tags {
            let found: Vec<&[f32]> = tag
                .phrases
                .iter()
                .filter_map(|phrase| phrase_vectors.get(phrase).map(Vec::as_slice))
                .collect();
            if found.is_empty() {
                continue;
            }
            let direction = mean_direction(&found);
            let corrections: HashMap<AssetId, bool> = examples
                .iter()
                .filter(|example| example.tag == tag.id)
                .map(|example| (example.asset, example.shows))
                .collect();
            let fitting: Vec<(&[f32], bool)> = corrections
                .iter()
                .filter_map(|(asset, shows)| Some((*vector_of.get(asset)?, *shows)))
                .collect();
            let classifier =
                Classifier::from_phrases(&direction, scale.scale, scale.bias).fitted(&fitting);
            scored.push(ScoredTag {
                id: tag.id,
                direction,
                taught: corrections.values().any(|shows| *shows),
                classifier,
                corrections,
            });
        }
        let directions: Vec<Vec<f32>> = scored.iter().map(|tag| tag.direction.clone()).collect();
        let similar = similar_tags(&directions);
        let taught: Vec<bool> = scored.iter().map(|tag| tag.taught).collect();

        // probabilities[tag][picture], zero where the tag yields.
        let mut probabilities = vec![vec![0.0f32; subjects.len()]; scored.len()];
        for (picture, (_, vector)) in subjects.iter().enumerate() {
            let logits: Vec<f32> = scored
                .iter()
                .map(|tag| tag.classifier.logit(vector))
                .collect();
            let yields = yielding(&logits, &similar, &taught);
            for (tag, (logit, yields)) in logits.iter().zip(yields).enumerate() {
                if !yields {
                    probabilities[tag][picture] = sigmoid(*logit);
                }
            }
        }

        // Pictures of each moment, by position in `subjects`.
        let mut moments: HashMap<MomentId, Vec<usize>> = HashMap::new();
        for (index, (subject, _)) in subjects.iter().enumerate() {
            if let Some(moment) = subject.moment {
                moments.entry(moment).or_default().push(index);
            }
        }
        let mut rows = Vec::new();
        for (tag, mut found) in scored.iter().zip(probabilities) {
            if only.is_some_and(|id| id != tag.id) {
                continue;
            }
            for members in moments.values() {
                let own: Vec<f32> = members.iter().map(|index| found[*index]).collect();
                for (index, smoothed) in members.iter().zip(smooth(&own)) {
                    found[*index] = smoothed;
                }
            }
            // Corrected pictures are decided by their corrections, in the catalog.
            for ((subject, _), probability) in subjects.iter().zip(found) {
                if probability >= 0.5 && !tag.corrections.contains_key(&subject.id) {
                    rows.push((subject.id, tag.id, probability));
                }
            }
        }
        self.write(|writer| writer.replace_recognized(only, &rows))?;
        Ok(true)
    }

    /// Looks at pictures the model has not seen yet. Returns how many it
    /// looked at.
    pub(crate) fn look_at_pictures(&self, context: &JobContext) -> Result<usize> {
        let Some((model, folder)) = self.installed_model() else {
            return Ok(0);
        };
        let subjects = self.read(|db| db.recognition_subjects())?;
        let seen = {
            let mut store = self.vectors()?;
            let Some(store) = store.as_mut() else {
                return Ok(0);
            };
            let keep: HashSet<AssetUuid> = subjects.iter().map(|subject| subject.uuid).collect();
            store.retain_pictures(&model, &keep)?;
            store.picture_ids(&model)?
        };
        let waiting: Vec<&Subject> = subjects
            .iter()
            .filter(|subject| subject.thumbnail_ready && !seen.contains(&subject.uuid))
            .collect();
        if waiting.is_empty() {
            return Ok(0);
        }
        context.set_total(waiting.len() as u64);
        context.set_current("Looking at photos");
        context.checkpoint()?;
        let loaded = Self::load_model(&folder)?;
        if let Some(store) = self.vectors()?.as_mut() {
            store.set_scale(
                &model,
                ModelScale {
                    scale: loaded.logit_scale(),
                    bias: loaded.logit_bias(),
                },
            )?;
        }
        let mut looked = 0;
        let mut unreadable = Vec::new();
        for batch in waiting.chunks(BATCH) {
            context.checkpoint()?;
            let mut pictures = Vec::with_capacity(batch.len());
            let mut uuids = Vec::with_capacity(batch.len());
            for subject in batch {
                match image::open(self.thumbnail_path(subject.uuid)) {
                    Ok(picture) => {
                        pictures.push(picture.to_rgb8());
                        uuids.push(subject.uuid);
                    }
                    Err(_) => unreadable.push(subject.id),
                }
            }
            let vectors = loaded.embed_pictures(&pictures)?;
            if let Some(store) = self.vectors()?.as_mut() {
                let pairs: Vec<(AssetUuid, Vec<f32>)> = uuids.into_iter().zip(vectors).collect();
                store.put_pictures(&model, &pairs)?;
            }
            looked += pictures.len();
            context.advance_by(batch.len() as u64);
        }
        if !unreadable.is_empty() {
            // Their thumbnails are gone from the cache: make them again.
            self.request_thumbnails(&unreadable);
        }
        Ok(looked)
    }

    /// Whether there are pictures the model can look at but has not.
    pub(crate) fn pictures_waiting(&self) -> bool {
        let Some((model, _)) = self.installed_model() else {
            return false;
        };
        let Ok(subjects) = self.read(|db| db.recognition_subjects()) else {
            return false;
        };
        let Ok(store) = self.vectors() else {
            return false;
        };
        let Some(store) = store.as_ref() else {
            return false;
        };
        let Ok(seen) = store.picture_ids(&model) else {
            return false;
        };
        subjects
            .iter()
            .any(|subject| subject.thumbnail_ready && !seen.contains(&subject.uuid))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_from_a_name_describe_a_photo_of_it() {
        assert_eq!(
            default_phrases(" red  car "),
            vec!["a photo of red car", "a photo of a red car"]
        );
        assert_eq!(
            default_phrases("Owl"),
            vec!["a photo of Owl", "a photo of an Owl"]
        );
        assert_eq!(default_phrases("the sea"), vec!["a photo of the sea"]);
    }
}
