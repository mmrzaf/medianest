//! Recognized tags in a running library, with a tiny model of random weights: what
//! it recognizes is meaningless, but every step around it is real.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use medianest_catalog::View;
use medianest_core::AssetId;
use medianest_core::query::Query;
use medianest_media::MediaToolkit;
use medianest_service::{Event, JobState, Library, OpenOptions, Settings};

const SIZE: usize = 8;
const VOCABULARY: usize = 3 + 256 + 27;

fn options(dir: &Path) -> OpenOptions {
    OpenOptions {
        settings: Settings {
            watch_folders: false,
            backup_every_hours: 0,
            verify_every_days: 0,
            background_hashing: false,
            ..Settings::default()
        },
        toolkit: Some(MediaToolkit::in_process()),
        cache_root: Some(dir.join("cache")),
        models_root: Some(dir.join("models")),
    }
}

fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A SentencePiece model with control pieces, byte pieces, and `▁` and the
/// letters as pieces.
fn tokenizer_file() -> Vec<u8> {
    let mut pieces: Vec<(String, f32, u8)> = vec![
        ("<pad>".into(), 0.0, 3),
        ("</s>".into(), 0.0, 3),
        ("<unk>".into(), 0.0, 2),
    ];
    pieces.extend((0..=255u8).map(|byte| (format!("<0x{byte:02X}>"), 0.0, 6)));
    pieces.push(("\u{2581}".into(), -2.0, 1));
    pieces.extend(('a'..='z').map(|letter| (letter.to_string(), -3.0, 1)));
    let mut data = Vec::new();
    for (text, score, kind) in pieces {
        let mut piece = vec![0x0a, u8::try_from(text.len()).unwrap()];
        piece.extend_from_slice(text.as_bytes());
        piece.push(0x15);
        piece.extend_from_slice(&score.to_le_bytes());
        piece.extend_from_slice(&[0x18, kind]);
        data.push(0x0a);
        data.push(u8::try_from(piece.len()).unwrap());
        data.extend(piece);
    }
    data
}

/// A safetensors file of the given tensors, filled with small pseudo-random
/// values.
fn weights_file(tensors: &[(String, Vec<usize>)]) -> Vec<u8> {
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut header = serde_json::Map::new();
    let mut data: Vec<u8> = Vec::new();
    for (name, shape) in tensors {
        let count: usize = shape.iter().product();
        let start = data.len();
        for _ in 0..count {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let value = (seed % 2000) as f32 / 1000.0 - 1.0;
            let value = if name.ends_with("norm1.weight")
                || name.ends_with("norm2.weight")
                || name.ends_with("layernorm.weight")
                || name.ends_with("layer_norm.weight")
            {
                1.0
            } else {
                value * 0.3
            };
            data.extend_from_slice(&value.to_le_bytes());
        }
        header.insert(
            name.clone(),
            serde_json::json!({ "dtype": "F32", "shape": shape, "data_offsets": [start, data.len()] }),
        );
    }
    let mut header = serde_json::Value::Object(header).to_string().into_bytes();
    while !header.len().is_multiple_of(8) {
        header.push(b' ');
    }
    let mut file = (header.len() as u64).to_le_bytes().to_vec();
    file.extend(header);
    file.extend(data);
    file
}

fn tower(prefix: &str, tensors: &mut Vec<(String, Vec<usize>)>) {
    let layer = format!("{prefix}.encoder.layers.0");
    for norm in ["layer_norm1", "layer_norm2"] {
        tensors.push((format!("{layer}.{norm}.weight"), vec![SIZE]));
        tensors.push((format!("{layer}.{norm}.bias"), vec![SIZE]));
    }
    for projection in ["q_proj", "k_proj", "v_proj", "out_proj"] {
        tensors.push((
            format!("{layer}.self_attn.{projection}.weight"),
            vec![SIZE, SIZE],
        ));
        tensors.push((format!("{layer}.self_attn.{projection}.bias"), vec![SIZE]));
    }
    mlp(&format!("{layer}.mlp"), tensors);
}

fn mlp(prefix: &str, tensors: &mut Vec<(String, Vec<usize>)>) {
    tensors.push((format!("{prefix}.fc1.weight"), vec![2 * SIZE, SIZE]));
    tensors.push((format!("{prefix}.fc1.bias"), vec![2 * SIZE]));
    tensors.push((format!("{prefix}.fc2.weight"), vec![SIZE, 2 * SIZE]));
    tensors.push((format!("{prefix}.fc2.bias"), vec![SIZE]));
}

/// A complete model folder, one layer deep and eight wide.
fn tiny_model(folder: &Path) {
    fs::create_dir_all(folder).expect("folder");
    let tower_config = |extra: serde_json::Value| {
        let mut config = serde_json::json!({
            "hidden_size": SIZE, "intermediate_size": 2 * SIZE, "num_attention_heads": 2,
            "num_hidden_layers": 1, "layer_norm_eps": 1e-6, "hidden_act": "gelu_pytorch_tanh",
        });
        config
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        config
    };
    let config = serde_json::json!({
        "text_config": tower_config(serde_json::json!({ "max_position_embeddings": 8, "vocab_size": VOCABULARY })),
        "vision_config": tower_config(serde_json::json!({ "image_size": 32, "patch_size": 16, "num_channels": 3 })),
    });
    fs::write(folder.join("config.json"), config.to_string()).expect("config");
    let mut tensors: Vec<(String, Vec<usize>)> = vec![
        (
            "vision_model.embeddings.patch_embedding.weight".into(),
            vec![SIZE, 3, 16, 16],
        ),
        (
            "vision_model.embeddings.patch_embedding.bias".into(),
            vec![SIZE],
        ),
        (
            "vision_model.embeddings.position_embedding.weight".into(),
            vec![4, SIZE],
        ),
        ("vision_model.post_layernorm.weight".into(), vec![SIZE]),
        ("vision_model.post_layernorm.bias".into(), vec![SIZE]),
        ("vision_model.head.probe".into(), vec![1, 1, SIZE]),
        (
            "vision_model.head.attention.in_proj_weight".into(),
            vec![3 * SIZE, SIZE],
        ),
        (
            "vision_model.head.attention.in_proj_bias".into(),
            vec![3 * SIZE],
        ),
        (
            "vision_model.head.attention.out_proj.weight".into(),
            vec![SIZE, SIZE],
        ),
        (
            "vision_model.head.attention.out_proj.bias".into(),
            vec![SIZE],
        ),
        ("vision_model.head.layernorm.weight".into(), vec![SIZE]),
        ("vision_model.head.layernorm.bias".into(), vec![SIZE]),
        (
            "text_model.embeddings.token_embedding.weight".into(),
            vec![VOCABULARY, SIZE],
        ),
        (
            "text_model.embeddings.position_embedding.weight".into(),
            vec![8, SIZE],
        ),
        ("text_model.final_layer_norm.weight".into(), vec![SIZE]),
        ("text_model.final_layer_norm.bias".into(), vec![SIZE]),
        ("text_model.head.weight".into(), vec![SIZE, SIZE]),
        ("text_model.head.bias".into(), vec![SIZE]),
        ("logit_scale".into(), vec![1]),
        ("logit_bias".into(), vec![1]),
    ];
    tower("vision_model", &mut tensors);
    mlp("vision_model.head.mlp", &mut tensors);
    tower("text_model", &mut tensors);
    fs::write(folder.join("model.safetensors"), weights_file(&tensors)).expect("weights");
    fs::write(folder.join("spiece.model"), tokenizer_file()).expect("tokenizer");
}

fn photo(path: &Path, seed: u8) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("dir");
    }
    image::RgbImage::from_fn(120, 80, |x, y| {
        image::Rgb([
            seed.wrapping_add((x * 2) as u8),
            (y * 3) as u8,
            seed.wrapping_mul(7),
        ])
    })
    .save_with_format(path, image::ImageFormat::Png)
    .expect("save");
}

struct Session {
    dir: tempfile::TempDir,
    library: Library,
    photos: Vec<AssetId>,
}

impl Session {
    /// A library with four photos and their thumbnails.
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let library =
            Library::create_with(&dir.path().join("Library"), options(dir.path())).expect("create");
        let pictures = dir.path().join("Pictures");
        for (index, name) in [
            "IMG_20240501_100000.png",
            "IMG_20240501_101000.png",
            "IMG_20240501_102000.png",
            "IMG_20240601_100000.png",
        ]
        .iter()
        .enumerate()
        {
            photo(&pictures.join(name), u8::try_from(index * 40).unwrap());
        }
        let (_, job) = library.add_folder(&pictures).expect("add folder");
        assert_eq!(
            library.wait_for_job(job).expect("scan").state,
            JobState::Completed
        );
        let photos = library
            .read(|db| db.view_ids(&View::library()))
            .expect("ids");
        library.request_thumbnails(&photos);
        wait_until("thumbnails", || {
            library.read(|db| db.stats()).unwrap().thumbs_pending == 0
        });
        Self {
            dir,
            library,
            photos,
        }
    }

    fn model_folder(&self) -> PathBuf {
        let folder = self.dir.path().join("download/siglip-tiny");
        tiny_model(&folder);
        folder
    }

    fn settle(&self) {
        wait_until("moments jobs", || {
            !self
                .library
                .jobs()
                .iter()
                .any(|job| job.kind == "moments" && !job.state.is_finished())
        });
    }

    fn ids(&self, query: &str) -> Vec<AssetId> {
        self.library
            .read(|db| db.view_ids(&View::library().with_query(Query::parse(query))))
            .expect("search")
    }
}

fn recognized(session: &Session) -> Vec<medianest_catalog::Tag> {
    session
        .library
        .read(|db| db.tags())
        .expect("tags")
        .into_iter()
        .filter(medianest_catalog::Tag::is_recognized)
        .collect()
}

#[test]
fn without_a_model_nothing_is_recognized() {
    let session = Session::new();
    let status = session.library.vision_status().expect("status");
    assert_eq!((status.model, status.pictures, status.seen), (None, 4, 0));
    session.settle();
    assert!(recognized(&session).is_empty());
    assert!(session.ids("tag:dog").is_empty());

    // Photos marked by hand have their tags all the same.
    let first = session.photos[0];
    let dog = session.library.add_recognized_tag("dog", &[]).expect("add");
    session
        .library
        .correct_tag(&[first], dog, true)
        .expect("correct");
    assert_eq!(session.ids("tag:dog"), vec![first]);
    session
        .library
        .correct_tag(&[first], dog, false)
        .expect("correct");
    assert!(session.ids("tag:dog").is_empty());
}

#[test]
fn a_model_is_installed_checked_and_used() {
    let session = Session::new();
    session.settle();
    assert!(
        session
            .library
            .install_model(&session.dir.path().join("nowhere"))
            .is_err()
    );
    let events = session.library.subscribe();
    let name = session
        .library
        .install_model(&session.model_folder())
        .expect("install");
    assert_eq!(name, "siglip-tiny");
    assert!(
        session
            .dir
            .path()
            .join("models/siglip-tiny/model.safetensors")
            .is_file()
    );

    // The suggested tags are offered once, and the photos are looked at.
    let suggested = medianest_service::vision::suggested_tags().len();
    assert_eq!(recognized(&session).len(), suggested);
    session.settle();
    let status = session.library.vision_status().expect("status");
    assert_eq!(status.model.as_deref(), Some("siglip-tiny"));
    assert_eq!((status.pictures, status.seen), (4, 4));
    let mut saw_tags = false;
    while let Ok(event) = events.try_recv() {
        saw_tags |= event == Event::TagsChanged;
    }
    assert!(saw_tags);

    // Deleting every suggested tag is final: installing again adds none.
    for tag in recognized(&session) {
        session.library.delete_tag(tag.id).expect("remove");
    }
    session
        .library
        .install_model(&session.model_folder())
        .expect("install again");
    // The model replaced in place leaves no copy of itself beside it.
    let models: Vec<_> = fs::read_dir(session.dir.path().join("models"))
        .expect("models")
        .flatten()
        .map(|entry| entry.file_name())
        .collect();
    assert_eq!(models, ["siglip-tiny"]);
    assert!(recognized(&session).is_empty());
    assert_eq!(
        session.library.add_suggested_tags().expect("suggest"),
        suggested
    );
}

#[test]
fn corrections_decide_and_tags_can_be_edited() {
    let session = Session::new();
    session
        .library
        .install_model(&session.model_folder())
        .expect("install");
    session.settle();
    let (first, second) = (session.photos[0], session.photos[1]);

    // A tag made from its name alone is described by "a photo of" it.
    let bike = session
        .library
        .add_recognized_tag("Red Bike", &[])
        .expect("add");
    let made = session
        .library
        .read(|db| db.tags())
        .expect("tags")
        .into_iter()
        .find(|tag| tag.id == bike)
        .expect("tag");
    assert_eq!(
        made.phrases,
        vec!["a photo of Red Bike", "a photo of a Red Bike"]
    );

    session
        .library
        .correct_tag(&[first], bike, true)
        .expect("a bike");
    let found = session.library.read(|db| db.tags_of(first)).expect("tags");
    let tag = found
        .iter()
        .find(|found| found.tag == bike)
        .expect("the photo has the tag");
    assert_eq!(tag.score, None, "confirming makes it the user's");
    assert!(session.ids("tag:\"red bike\"").contains(&first));

    session
        .library
        .correct_tag(&[second], bike, false)
        .expect("not a bike");
    assert!(!session.ids("tag:\"red bike\"").contains(&second));
    let detail = session.library.asset_detail(second).expect("detail");
    assert!(detail.tags.iter().all(|found| found.tag != bike));

    let bike = session
        .library
        .edit_tag(
            bike,
            "tandem",
            true,
            &["a photo of a tandem bicycle".into()],
        )
        .expect("edit");
    assert!(
        session.ids("tag:tandem").contains(&first),
        "corrections stay"
    );
    assert!(session.ids("tag:\"red bike\"").is_empty());

    // Without recognition the tag stays on the photos the user chose.
    let bike = session
        .library
        .edit_tag(bike, "tandem", false, &[])
        .expect("stop looking");
    assert!(session.ids("tag:tandem").contains(&first));
    session.library.delete_tag(bike).expect("remove");
    assert!(session.ids("tag:tandem").is_empty());
}
