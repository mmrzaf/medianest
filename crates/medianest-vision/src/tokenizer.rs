//! A SentencePiece unigram tokenizer, enough for short English phrases.
//!
//! Reads the pieces and scores of a `spiece.model` file and splits text into
//! the most likely sequence of pieces. Characters no piece covers are spelled
//! out as UTF-8 byte pieces. Text is canonicalized first the way the model's
//! training text was: lowercased, without punctuation, with single spaces.

use std::collections::HashMap;

use crate::VisionError;

/// The word-boundary marker SentencePiece puts before each word.
const BOUNDARY: char = '\u{2581}';

/// Unknown characters score this much below the least likely piece.
const UNKNOWN_PENALTY: f32 = 10.0;

/// Kinds of pieces in a model file.
const NORMAL: u64 = 1;
const UNKNOWN: u64 = 2;
const CONTROL: u64 = 3;
const USER_DEFINED: u64 = 4;
const BYTE: u64 = 6;

#[derive(Clone, Debug)]
pub struct Tokenizer {
    /// Pieces text can be split into, with their id and log probability.
    pieces: HashMap<String, (u32, f32)>,
    /// Ids of the pieces `<0x00>` to `<0xFF>`, when the model has them.
    bytes: Option<Vec<u32>>,
    unknown: u32,
    end: u32,
    /// Longest piece, in characters.
    longest: usize,
    lowest_score: f32,
}

/// Reads a protobuf varint, advancing `at`.
fn varint(data: &[u8], at: &mut usize) -> Result<u64, VisionError> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *data
            .get(*at)
            .ok_or_else(|| VisionError::Format("the tokenizer file is cut short".into()))?;
        *at += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(VisionError::Format(
        "the tokenizer file has a malformed number".into(),
    ))
}

/// One field of a protobuf message: its number and raw value.
enum Field<'a> {
    Varint(u64),
    Fixed32([u8; 4]),
    Bytes(&'a [u8]),
    Other,
}

/// Splits a protobuf message into its fields.
fn fields(data: &[u8]) -> Result<Vec<(u64, Field<'_>)>, VisionError> {
    let short = || VisionError::Format("the tokenizer file is cut short".into());
    let mut at = 0;
    let mut found = Vec::new();
    while at < data.len() {
        let key = varint(data, &mut at)?;
        let field = match key & 7 {
            0 => Field::Varint(varint(data, &mut at)?),
            1 => {
                at = at
                    .checked_add(8)
                    .filter(|end| *end <= data.len())
                    .ok_or_else(short)?;
                Field::Other
            }
            2 => {
                let length = usize::try_from(varint(data, &mut at)?).map_err(|_| short())?;
                let end = at
                    .checked_add(length)
                    .filter(|end| *end <= data.len())
                    .ok_or_else(short)?;
                let bytes = &data[at..end];
                at = end;
                Field::Bytes(bytes)
            }
            5 => {
                let end = at
                    .checked_add(4)
                    .filter(|end| *end <= data.len())
                    .ok_or_else(short)?;
                let mut bytes = [0u8; 4];
                bytes.copy_from_slice(&data[at..end]);
                at = end;
                Field::Fixed32(bytes)
            }
            _ => {
                return Err(VisionError::Format(
                    "the tokenizer file is not a SentencePiece model".into(),
                ));
            }
        };
        found.push((key >> 3, field));
    }
    Ok(found)
}

/// Lowercases, removes ASCII punctuation and collapses whitespace.
#[must_use]
pub fn canonicalize(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|ch| !ch.is_ascii_punctuation())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

impl Tokenizer {
    /// Reads a SentencePiece `.model` file.
    pub fn from_bytes(data: &[u8]) -> Result<Self, VisionError> {
        let mut pieces = HashMap::new();
        let mut bytes = vec![None; 256];
        let mut unknown = None;
        let mut end = None;
        let mut longest = 1;
        let mut lowest_score = 0.0f32;
        let mut id = 0u32;
        for (number, field) in fields(data)? {
            let (1, Field::Bytes(message)) = (number, field) else {
                continue;
            };
            let mut text = "";
            let mut score = 0.0f32;
            let mut kind = NORMAL;
            for (number, field) in fields(message)? {
                match (number, field) {
                    (1, Field::Bytes(value)) => {
                        text = std::str::from_utf8(value).map_err(|_| {
                            VisionError::Format("a tokenizer piece is not text".into())
                        })?;
                    }
                    (2, Field::Fixed32(value)) => score = f32::from_le_bytes(value),
                    (3, Field::Varint(value)) => kind = value,
                    _ => {}
                }
            }
            match kind {
                NORMAL | USER_DEFINED => {
                    longest = longest.max(text.chars().count());
                    lowest_score = lowest_score.min(score);
                    pieces.insert(text.to_owned(), (id, score));
                }
                UNKNOWN => unknown = Some(id),
                CONTROL if text == "</s>" => end = Some(id),
                BYTE => {
                    let value = text
                        .strip_prefix("<0x")
                        .and_then(|rest| rest.strip_suffix('>'))
                        .and_then(|hex| u8::from_str_radix(hex, 16).ok());
                    if let Some(value) = value {
                        bytes[usize::from(value)] = Some(id);
                    }
                }
                _ => {}
            }
            id += 1;
        }
        let bytes: Option<Vec<u32>> = bytes.into_iter().collect();
        Ok(Self {
            pieces,
            bytes,
            unknown: unknown
                .ok_or_else(|| VisionError::Format("the tokenizer has no unknown piece".into()))?,
            end: end.ok_or_else(|| VisionError::Format("the tokenizer has no end piece".into()))?,
            longest,
            lowest_score,
        })
    }

    /// The id that ends a text and pads it.
    #[must_use]
    pub const fn end(&self) -> u32 {
        self.end
    }

    /// Splits text into piece ids, without the end piece.
    #[must_use]
    pub fn encode(&self, text: &str) -> Vec<u32> {
        let text = canonicalize(text);
        if text.is_empty() {
            return Vec::new();
        }
        let normalized: Vec<char> = std::iter::once(BOUNDARY)
            .chain(text.chars().map(|ch| if ch == ' ' { BOUNDARY } else { ch }))
            .collect();
        // best[i]: score of the best split of the first i characters, and
        // where its last piece starts and what it is.
        let mut best: Vec<Option<(f32, usize, Option<u32>)>> = vec![None; normalized.len() + 1];
        best[0] = Some((0.0, 0, None));
        let mut candidate = String::new();
        for start in 0..normalized.len() {
            let Some((score, _, _)) = best[start] else {
                continue;
            };
            let mut matched = false;
            candidate.clear();
            for end in start + 1..=normalized.len().min(start + self.longest) {
                candidate.push(normalized[end - 1]);
                if let Some(&(id, piece_score)) = self.pieces.get(candidate.as_str()) {
                    matched |= end == start + 1;
                    let total = score + piece_score;
                    if best[end].is_none_or(|(known, _, _)| total > known) {
                        best[end] = Some((total, start, Some(id)));
                    }
                }
            }
            if !matched {
                // No piece for this character: it is unknown on its own.
                let total = score + self.lowest_score - UNKNOWN_PENALTY;
                if best[start + 1].is_none_or(|(known, _, _)| total > known) {
                    best[start + 1] = Some((total, start, None));
                }
            }
        }
        let mut ids = Vec::new();
        let mut at = normalized.len();
        while at > 0 {
            let Some((_, start, piece)) = best[at] else {
                break;
            };
            match (piece, &self.bytes) {
                (Some(id), _) => ids.push(id),
                (None, Some(bytes)) => {
                    let mut buffer = [0u8; 4];
                    let encoded = normalized[start].encode_utf8(&mut buffer);
                    for byte in encoded.bytes().rev() {
                        ids.push(bytes[usize::from(byte)]);
                    }
                }
                (None, None) => ids.push(self.unknown),
            }
            at = start;
        }
        ids.reverse();
        ids
    }

    /// Piece ids for the text model: the pieces, the end piece, then
    /// padding with the end piece, `length` ids in all.
    #[must_use]
    pub fn encode_padded(&self, text: &str, length: usize) -> Vec<u32> {
        let mut ids = self.encode(text);
        ids.truncate(length.saturating_sub(1));
        ids.resize(length, self.end);
        ids
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model file with the given pieces, as protobuf.
    fn model(pieces: &[(&str, f32, u64)]) -> Vec<u8> {
        let mut data = Vec::new();
        for (text, score, kind) in pieces {
            let mut piece = vec![0x0a, u8::try_from(text.len()).expect("short")];
            piece.extend_from_slice(text.as_bytes());
            piece.push(0x15);
            piece.extend_from_slice(&score.to_le_bytes());
            piece.extend_from_slice(&[0x18, u8::try_from(*kind).expect("kind")]);
            data.push(0x0a);
            data.push(u8::try_from(piece.len()).expect("short"));
            data.extend(piece);
        }
        data
    }

    fn tokenizer() -> Tokenizer {
        let mut pieces = vec![
            ("<pad>", 0.0, CONTROL),
            ("</s>", 0.0, CONTROL),
            ("<unk>", 0.0, UNKNOWN),
        ];
        let bytes: Vec<String> = (0..=255u8).map(|b| format!("<0x{b:02X}>")).collect();
        pieces.extend(bytes.iter().map(|b| (b.as_str(), 0.0, BYTE)));
        pieces.extend([
            ("\u{2581}", -3.0, NORMAL),
            ("\u{2581}a", -2.0, NORMAL),
            ("\u{2581}cat", -5.0, NORMAL),
            ("\u{2581}ca", -4.0, NORMAL),
            ("t", -4.0, NORMAL),
            ("c", -6.0, NORMAL),
            ("a", -3.0, NORMAL),
        ]);
        Tokenizer::from_bytes(&model(&pieces)).expect("model")
    }

    #[test]
    fn text_is_canonicalized() {
        assert_eq!(canonicalize("  A Photo,  of a CAT! "), "a photo of a cat");
        assert_eq!(canonicalize("night-time"), "nighttime");
        assert_eq!(canonicalize("...!"), "");
    }

    #[test]
    fn the_most_likely_split_wins() {
        let tokenizer = tokenizer();
        let id = |text: &str| tokenizer.pieces[text].0;
        // "▁cat" (-5) beats "▁ca" + "t" (-8).
        assert_eq!(
            tokenizer.encode("a cat"),
            vec![id("\u{2581}a"), id("\u{2581}cat")]
        );
        assert_eq!(tokenizer.encode("A, CAT"), tokenizer.encode("a cat"));
        assert!(tokenizer.encode("  ").is_empty());
    }

    #[test]
    fn unknown_characters_become_bytes() {
        let tokenizer = tokenizer();
        let ids = tokenizer.encode("aé");
        let boundary = tokenizer.pieces["\u{2581}a"].0;
        // é is 0xC3 0xA9; byte pieces start after the three control pieces.
        assert_eq!(ids, vec![boundary, 3 + 0xC3, 3 + 0xA9]);
    }

    #[test]
    fn padded_text_ends_and_pads_with_the_end_piece() {
        let tokenizer = tokenizer();
        let ids = tokenizer.encode_padded("a cat", 6);
        assert_eq!(ids.len(), 6);
        assert_eq!(&ids[2..], &[1, 1, 1, 1]);
        let long = tokenizer.encode_padded("a a a a a a a a", 4);
        assert_eq!(long.len(), 4);
        assert_eq!(long[3], tokenizer.end());
    }

    #[test]
    fn broken_files_are_refused() {
        assert!(Tokenizer::from_bytes(&[0x0a, 0x40, 0x01]).is_err());
        assert!(Tokenizer::from_bytes(&model(&[("a", -1.0, NORMAL)])).is_err());
    }
}
