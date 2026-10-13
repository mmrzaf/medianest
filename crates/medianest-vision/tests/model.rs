//! The model against reference outputs of SigLIP-Base (patch 16, 224 px)
//! from an independent implementation.
//!
//! Needs the model, so it only runs when `MEDIANEST_VISION_MODEL` names a
//! folder holding `google/siglip-base-patch16-224`:
//! `MEDIANEST_VISION_MODEL=… cargo test --release -p medianest-vision --test model`.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::path::PathBuf;

use image::RgbImage;
use medianest_vision::{Model, suggested_labels};
use serde_json::Value;

fn golden() -> Value {
    serde_json::from_str(include_str!("golden.json")).expect("golden")
}

fn model_folder() -> Option<PathBuf> {
    std::env::var_os("MEDIANEST_VISION_MODEL").map(PathBuf::from)
}

fn vector(value: &Value) -> Vec<f32> {
    value
        .as_array()
        .expect("array")
        .iter()
        .map(|number| number.as_f64().expect("number") as f32)
        .collect()
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// The synthetic pictures the reference vectors were computed from.
fn picture(kind: u32) -> RgbImage {
    RgbImage::from_fn(224, 224, |x, y| {
        let channel = |c: u32| {
            let value = if kind == 0 {
                (x * 7 + y * 13 + c * 50) % 256
            } else {
                ((x ^ y) * 3 + c * 80) % 256
            };
            u8::try_from(value).expect("byte")
        };
        image::Rgb([channel(0), channel(1), channel(2)])
    })
}

#[test]
fn pictures_and_phrases_match_the_reference() {
    let Some(folder) = model_folder() else {
        return;
    };
    let model = Model::load(&folder, 4).expect("model");
    let golden = golden();
    let pictures = model
        .embed_pictures(&[picture(0), picture(1)])
        .expect("pictures");
    for (computed, expected) in pictures
        .iter()
        .zip(golden["pictures"].as_array().expect("list"))
    {
        let similarity = cosine(computed, &vector(expected));
        assert!(similarity > 0.9999, "picture similarity {similarity}");
    }
    let phrases = golden["phrases"].as_object().expect("phrases");
    let texts: Vec<&str> = phrases.keys().map(String::as_str).collect();
    let computed = model.embed_phrases(&texts).expect("phrases");
    for (text, vector_of) in texts.iter().zip(&computed) {
        let similarity = cosine(vector_of, &vector(&phrases[*text]));
        assert!(similarity > 0.9999, "{text}: similarity {similarity}");
    }
}

#[test]
fn phrases_are_read_like_the_reference_tokenizer() {
    let Some(folder) = model_folder() else {
        return;
    };
    let tokenizer = medianest_vision::Tokenizer::from_bytes(
        &std::fs::read(folder.join("spiece.model")).expect("read"),
    )
    .expect("tokenizer");
    let golden = golden();
    let tokens = golden["tokens"].as_object().expect("tokens");
    for label in suggested_labels() {
        for phrase in &label.phrases {
            assert!(tokens.contains_key(phrase), "{phrase} has reference tokens");
        }
    }
    for (phrase, expected) in tokens {
        let expected: Vec<u32> = expected
            .as_array()
            .expect("ids")
            .iter()
            .map(|id| u32::try_from(id.as_u64().expect("id")).expect("small"))
            .collect();
        assert_eq!(tokenizer.encode(phrase), expected, "{phrase}");
    }
}
