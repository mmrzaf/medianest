//! Just enough ISO base media file format parsing to size HEIF and AVIF
//! images and to read what MP4 and QuickTime movies record about themselves.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Displayed size of a HEIF/AVIF primary image, after its rotation property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeifInfo {
    pub width: u32,
    pub height: u32,
    /// Counter-clockwise rotation in quarter turns, from the `irot` property.
    pub quarter_turns: u8,
}

impl HeifInfo {
    /// Width and height as displayed.
    #[must_use]
    pub fn display_size(&self) -> (u32, u32) {
        if self.quarter_turns % 2 == 1 {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        }
    }
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let slice = self.data.get(self.pos..self.pos.checked_add(count)?)?;
        self.pos += count;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|bytes| bytes[0])
    }

    fn u16(&mut self) -> Option<u16> {
        self.take(2)
            .map(|bytes| u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> Option<u32> {
        self.take(4)
            .map(|bytes| u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> Option<u64> {
        self.take(8)
            .and_then(|bytes| bytes.try_into().ok())
            .map(u64::from_be_bytes)
    }

    fn i32(&mut self) -> Option<i32> {
        self.take(4)
            .map(|bytes| i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
}

/// Iterates `(type, payload)` boxes within a buffer.
fn boxes(data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut pos = 0usize;
    std::iter::from_fn(move || {
        let header = data.get(pos..pos + 8)?;
        let mut size = u64::from(u32::from_be_bytes([
            header[0], header[1], header[2], header[3],
        ]));
        let kind = [header[4], header[5], header[6], header[7]];
        let mut body_start = pos + 8;
        if size == 1 {
            let large = data.get(pos + 8..pos + 16)?;
            size = u64::from_be_bytes(large.try_into().ok()?);
            body_start = pos + 16;
        } else if size == 0 {
            size = u64::try_from(data.len() - pos).ok()?;
        }
        let end = pos.checked_add(usize::try_from(size).ok()?)?;
        if end > data.len() || end < body_start {
            return None;
        }
        let body = &data[body_start..end];
        pos = end;
        Some((kind, body))
    })
}

fn find<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data)
        .find(|(found, _)| found == kind)
        .map(|(_, body)| body)
}

/// Reads the body of the first top-level box of type `kind` into memory.
/// Metadata boxes are small; anything over `limit` bytes is refused.
fn read_top_level(path: &Path, kind: &[u8; 4], limit: u64) -> Option<Vec<u8>> {
    let mut file = File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    let mut pos = 0u64;
    while pos + 8 <= length {
        file.seek(SeekFrom::Start(pos)).ok()?;
        let mut header = [0u8; 16];
        file.read_exact(&mut header[..8]).ok()?;
        let mut size = u64::from(u32::from_be_bytes([
            header[0], header[1], header[2], header[3],
        ]));
        let mut header_len = 8u64;
        if size == 1 {
            file.read_exact(&mut header[8..16]).ok()?;
            size = u64::from_be_bytes(header[8..16].try_into().ok()?);
            header_len = 16;
        } else if size == 0 {
            size = length - pos;
        }
        if size < header_len {
            return None;
        }
        if &header[4..8] == kind {
            let body = size - header_len;
            if body > limit {
                return None;
            }
            let mut data = vec![0u8; usize::try_from(body).ok()?];
            file.read_exact(&mut data).ok()?;
            return Some(data);
        }
        pos = pos.checked_add(size)?;
    }
    None
}

/// Size and rotation of a HEIF or AVIF primary image.
#[must_use]
pub fn heif_info(path: &Path) -> Option<HeifInfo> {
    let meta = read_top_level(path, b"meta", 64 * 1024 * 1024)?;
    parse_meta(&meta)
}

fn parse_meta(meta: &[u8]) -> Option<HeifInfo> {
    // `meta` is a full box: skip version and flags.
    let children = meta.get(4..)?;
    let primary = {
        let pitm = find(children, b"pitm")?;
        let mut cursor = Cursor::new(pitm);
        let version = cursor.u8()?;
        cursor.take(3)?;
        if version == 0 {
            u32::from(cursor.u16()?)
        } else {
            cursor.u32()?
        }
    };
    let iprp = find(children, b"iprp")?;
    let ipco = find(iprp, b"ipco")?;
    let properties: Vec<([u8; 4], &[u8])> = boxes(ipco).collect();
    let ipma = find(iprp, b"ipma")?;
    let mut cursor = Cursor::new(ipma);
    let version = cursor.u8()?;
    let flags = cursor.take(3)?;
    let large_index = flags[2] & 1 == 1;
    let entries = cursor.u32()?;
    let mut info = HeifInfo {
        width: 0,
        height: 0,
        quarter_turns: 0,
    };
    for _ in 0..entries {
        let item = if version < 1 {
            u32::from(cursor.u16()?)
        } else {
            cursor.u32()?
        };
        let count = cursor.u8()?;
        for _ in 0..count {
            let index = if large_index {
                usize::from(cursor.u16()? & 0x7FFF)
            } else {
                usize::from(cursor.u8()? & 0x7F)
            };
            if item != primary || index == 0 {
                continue;
            }
            let Some((kind, body)) = properties.get(index - 1) else {
                continue;
            };
            match kind {
                b"ispe" => {
                    let mut property = Cursor::new(body);
                    property.take(4)?;
                    info.width = property.u32()?;
                    info.height = property.u32()?;
                }
                b"irot" => {
                    info.quarter_turns = body.first().copied().unwrap_or(0) & 0x3;
                }
                _ => {}
            }
        }
    }
    (info.width > 0 && info.height > 0).then_some(info)
}

/// What a movie's `moov` box records: its length, picture, and the tags
/// cameras and phones write.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Movie {
    pub duration_ms: Option<u64>,
    /// Picture size as displayed, with the track's rotation applied.
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Clockwise rotation of the picture in degrees: 0, 90, 180 or 270.
    pub rotation: u16,
    /// Seconds since 1904-01-01 UTC, as `mvhd` records the creation.
    pub created_1904: Option<u64>,
    /// QuickTime metadata (`com.apple.quicktime.make`, ...) and user data
    /// (`©xyz`, `©mak`, ...), keyed by name. A 3GPP `loci` place is given
    /// under `loci` in ISO 6709, the form `©xyz` uses.
    pub tags: HashMap<String, String>,
}

/// Reads a movie's `moov` box. `None` for files that are not MP4 or QuickTime.
#[must_use]
pub fn movie(path: &Path) -> Option<Movie> {
    let moov = read_top_level(path, b"moov", 256 * 1024 * 1024)?;
    Some(parse_moov(&moov))
}

fn parse_moov(moov: &[u8]) -> Movie {
    let mut movie = Movie::default();
    if let Some(mvhd) = find(moov, b"mvhd") {
        let mut cursor = Cursor::new(mvhd);
        let header = cursor.u8().and_then(|version| {
            cursor.take(3)?;
            if version == 1 {
                let created = cursor.u64()?;
                cursor.u64()?;
                Some((created, u64::from(cursor.u32()?), cursor.u64()?))
            } else {
                let created = u64::from(cursor.u32()?);
                cursor.u32()?;
                Some((created, u64::from(cursor.u32()?), u64::from(cursor.u32()?)))
            }
        });
        if let Some((created, timescale, duration)) = header {
            movie.created_1904 = Some(created).filter(|&seconds| seconds > 0);
            movie.duration_ms = (timescale > 0 && duration > 0 && duration != u64::MAX)
                .then(|| u64::try_from(u128::from(duration) * 1000 / u128::from(timescale)).ok())
                .flatten();
        }
    }
    if let Some((width, height, rotation)) = boxes(moov)
        .filter(|(kind, _)| kind == b"trak")
        .find_map(|(_, trak)| video_track(trak))
    {
        let turned = rotation % 180 == 90;
        movie.width = Some(if turned { height } else { width });
        movie.height = Some(if turned { width } else { height });
        movie.rotation = rotation;
    }
    if let Some(meta) = find(moov, b"meta") {
        read_metadata_tags(meta, &mut movie.tags);
    }
    if let Some(udta) = find(moov, b"udta") {
        read_user_data(udta, &mut movie.tags);
    }
    movie
}

/// Size and clockwise rotation of a video track, from `tkhd`; `None` for
/// other tracks.
fn video_track(trak: &[u8]) -> Option<(u32, u32, u16)> {
    let handler = find(find(trak, b"mdia")?, b"hdlr")?;
    if handler.get(8..12)? != b"vide" {
        return None;
    }
    let tkhd = find(trak, b"tkhd")?;
    let mut cursor = Cursor::new(tkhd);
    let version = cursor.u8()?;
    cursor.take(3)?;
    // Times, track id, reserved and duration, then reserved, layer,
    // alternate group, volume and reserved.
    cursor.take(if version == 1 { 32 } else { 20 })?;
    cursor.take(16)?;
    let matrix: Vec<i32> = (0..9).map(|_| cursor.i32()).collect::<Option<_>>()?;
    // Sizes are 16.16 fixed point.
    let width = cursor.u32()? >> 16;
    let height = cursor.u32()? >> 16;
    if width == 0 || height == 0 {
        return None;
    }
    let rotation = match (matrix[0].signum(), matrix[1].signum(), matrix[3].signum()) {
        (0, 1, -1) => 90,
        (-1, 0, 0) => 180,
        (0, -1, 1) => 270,
        _ => 0,
    };
    Some((width, height, rotation))
}

/// QuickTime metadata: a `keys` box names entries, an `ilst` box holds their
/// values by one-based index.
fn read_metadata_tags(meta: &[u8], tags: &mut HashMap<String, String>) {
    // QuickTime's `meta` is a plain box; MP4's is a full box with 4 more bytes.
    let children = if meta.get(4..8) == Some(b"hdlr") {
        meta
    } else {
        meta.get(4..).unwrap_or_default()
    };
    let (Some(keys), Some(ilst)) = (find(children, b"keys"), find(children, b"ilst")) else {
        return;
    };
    let mut cursor = Cursor::new(keys);
    let names: Vec<String> = (|| {
        cursor.take(4)?;
        let count = cursor.u32()?;
        let mut names = Vec::new();
        for _ in 0..count {
            let size = usize::try_from(cursor.u32()?).ok()?;
            cursor.take(4)?;
            let name = cursor.take(size.checked_sub(8)?)?;
            names.push(String::from_utf8_lossy(name).into_owned());
        }
        Some(names)
    })()
    .unwrap_or_default();
    for (kind, entry) in boxes(ilst) {
        let index = usize::try_from(u32::from_be_bytes(kind)).unwrap_or(0);
        let Some(name) = index.checked_sub(1).and_then(|index| names.get(index)) else {
            continue;
        };
        if let Some(value) = find(entry, b"data").and_then(text_value) {
            tags.insert(name.clone(), value);
        }
    }
}

/// The text of an `ilst` `data` box: a type (1 is UTF-8), a locale, the value.
fn text_value(data: &[u8]) -> Option<String> {
    let kind = u32::from_be_bytes(data.get(..4)?.try_into().ok()?);
    let text = data.get(8..).filter(|_| kind == 1)?;
    Some(String::from_utf8_lossy(text).trim().to_owned())
}

/// User data written by many cameras: `©xyz` (location), `©mak` and `©mod`,
/// each a 16-bit length, a language code and the text.
fn read_user_data(udta: &[u8], tags: &mut HashMap<String, String>) {
    for (kind, body) in boxes(udta) {
        if &kind == b"loci" {
            if let Some(place) = location_information(body) {
                tags.entry("loci".to_owned()).or_insert(place);
            }
            continue;
        }
        if kind[0] != 0xA9 {
            continue;
        }
        let mut cursor = Cursor::new(body);
        let Some(text) = cursor.u16().and_then(|length| {
            cursor.u16()?;
            cursor.take(usize::from(length))
        }) else {
            continue;
        };
        let name = format!("©{}", String::from_utf8_lossy(&kind[1..]));
        tags.entry(name)
            .or_insert_with(|| String::from_utf8_lossy(text).trim().to_owned());
    }
}

/// Reads a 3GPP `loci` box (TS 26.244) as an ISO 6709 string.
fn location_information(loci: &[u8]) -> Option<String> {
    let mut cursor = Cursor::new(loci);
    cursor.u32()?; // version and flags
    cursor.u16()?; // language
    while cursor.u8()? != 0 {} // the place's name
    cursor.u8()?; // role
    let mut fixed = || cursor.i32().map(|value| f64::from(value) / 65536.0);
    let (longitude, latitude, altitude) = (fixed()?, fixed()?, fixed()?);
    Some(format!("{latitude:+.6}{longitude:+.6}{altitude:+.3}/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = u32::try_from(body.len() + 8)
            .expect("size")
            .to_be_bytes()
            .to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn parses_primary_item_size_and_rotation() {
        let pitm = boxed(b"pitm", &[0, 0, 0, 0, 0, 1]);
        let mut ispe_body = vec![0, 0, 0, 0];
        ispe_body.extend_from_slice(&4032u32.to_be_bytes());
        ispe_body.extend_from_slice(&3024u32.to_be_bytes());
        let ispe = boxed(b"ispe", &ispe_body);
        let irot = boxed(b"irot", &[1]);
        let thumb_ispe = {
            let mut body = vec![0, 0, 0, 0];
            body.extend_from_slice(&320u32.to_be_bytes());
            body.extend_from_slice(&240u32.to_be_bytes());
            boxed(b"ispe", &body)
        };
        let ipco = boxed(b"ipco", &[ispe, irot, thumb_ispe].concat());
        // Two entries: item 1 -> props 1, 2; item 2 -> prop 3.
        let ipma = boxed(
            b"ipma",
            &[0, 0, 0, 0, 0, 0, 0, 2, 0, 1, 2, 0x81, 2, 0, 2, 1, 3],
        );
        let iprp = boxed(b"iprp", &[ipco, ipma].concat());
        let mut meta = vec![0, 0, 0, 0];
        meta.extend(pitm);
        meta.extend(iprp);
        let info = parse_meta(&meta).expect("info");
        assert_eq!(
            (info.width, info.height, info.quarter_turns),
            (4032, 3024, 1)
        );
        assert_eq!(info.display_size(), (3024, 4032));
    }

    #[test]
    fn malformed_boxes_do_not_panic() {
        assert!(parse_meta(&[0, 0, 0, 0, 0, 0, 0, 200, b'p', b'i', b't', b'm']).is_none());
        assert!(parse_meta(&[]).is_none());
        assert_eq!(boxes(&[0, 0, 0, 4, 1, 2, 3, 4]).count(), 0);
    }
    fn full(version_flags: u32, body: &[u8]) -> Vec<u8> {
        [&version_flags.to_be_bytes()[..], body].concat()
    }

    #[test]
    fn reads_a_phone_movie() {
        let mut mvhd = vec![];
        mvhd.extend_from_slice(&3_771_000_000u32.to_be_bytes());
        mvhd.extend_from_slice(&0u32.to_be_bytes());
        mvhd.extend_from_slice(&600u32.to_be_bytes());
        mvhd.extend_from_slice(&7407u32.to_be_bytes());
        let mvhd = boxed(b"mvhd", &full(0, &mvhd));
        let mut tkhd = vec![0u8; 20 + 16];
        for value in [0i32, 65536, 0, -65536, 0, 0, 0, 0, 1 << 30] {
            tkhd.extend_from_slice(&value.to_be_bytes());
        }
        tkhd.extend_from_slice(&(1920u32 << 16).to_be_bytes());
        tkhd.extend_from_slice(&(1080u32 << 16).to_be_bytes());
        let tkhd = boxed(b"tkhd", &full(0, &tkhd));
        let hdlr = boxed(b"hdlr", &full(0, &[0, 0, 0, 0, b'v', b'i', b'd', b'e']));
        let trak = boxed(b"trak", &[tkhd, boxed(b"mdia", &hdlr)].concat());
        let key = |name: &str| {
            let mut entry = u32::try_from(name.len() + 8)
                .expect("size")
                .to_be_bytes()
                .to_vec();
            entry.extend_from_slice(b"mdta");
            entry.extend_from_slice(name.as_bytes());
            entry
        };
        let keys = boxed(
            b"keys",
            &full(
                0,
                &[
                    &2u32.to_be_bytes()[..],
                    &key("com.apple.quicktime.make"),
                    &key("com.apple.quicktime.content.identifier"),
                ]
                .concat(),
            ),
        );
        let value = |index: u32, text: &str| {
            let data = boxed(
                b"data",
                &[&1u32.to_be_bytes()[..], &[0; 4], text.as_bytes()].concat(),
            );
            boxed(&index.to_be_bytes(), &data)
        };
        let ilst = boxed(b"ilst", &[value(1, "Apple"), value(2, "ABC-123")].concat());
        let meta = boxed(b"meta", &[boxed(b"hdlr", &[0; 24]), keys, ilst].concat());
        let location = b"+48.8584+002.2945/";
        let xyz = boxed(
            &[0xA9, b'x', b'y', b'z'],
            &[
                &u16::try_from(location.len()).expect("len").to_be_bytes()[..],
                &[0x15, 0xC7],
                location,
            ]
            .concat(),
        );
        let loci = boxed(
            b"loci",
            &[
                &[0; 4][..],
                &[0x15, 0xC7],
                b"\0\0",
                &150_372_i32.to_be_bytes(),
                &(-3_201_984_i32).to_be_bytes(),
                &0_i32.to_be_bytes(),
                b"earth\0\0",
            ]
            .concat(),
        );
        let udta = boxed(b"udta", &[xyz, loci].concat());
        let movie = parse_moov(&[mvhd, trak, meta, udta].concat());
        assert_eq!(movie.duration_ms, Some(12_345));
        assert_eq!(movie.created_1904, Some(3_771_000_000));
        assert_eq!(
            (movie.width, movie.height, movie.rotation),
            (Some(1080), Some(1920), 90)
        );
        assert_eq!(movie.tags["com.apple.quicktime.make"], "Apple");
        assert_eq!(
            movie.tags["com.apple.quicktime.content.identifier"],
            "ABC-123"
        );
        assert_eq!(movie.tags["©xyz"], "+48.8584+002.2945/");
        assert_eq!(movie.tags["loci"], "-48.858398+2.294495+0.000/");
    }

    #[test]
    fn damaged_movies_read_as_far_as_they_go() {
        let movie = parse_moov(&[0, 0, 0, 40, b'm', b'v', b'h', b'd', 0, 0]);
        assert_eq!(movie, Movie::default());
    }
}
