//! Reading photos and videos: metadata, pixels, thumbnails and place names.
//!
//! Nothing in this crate ever writes to a media file.

pub mod bmff;
pub mod dates;
pub mod decode;
pub mod exif;
pub mod folders;
pub mod geocode;
pub mod jpeg;
pub mod player;
pub mod probe;
pub mod sniff;
pub mod source;
pub mod thumbs;
pub mod video;
pub mod worker;

pub use decode::{DecodeError, Decoder, Size};
pub use probe::{MediaToolkit, ProbeError};
pub use sniff::{detect, has_media_extension};
pub use thumbs::{
    FILMSTRIP_FRAMES, PREVIEW_LONG_SIDE, THUMB_SHORT_SIDE, ThumbnailCache, ThumbnailError,
    ThumbnailFacts, ThumbnailSource, hash_distance, render,
};
pub use video::{Video, VideoError, VideoInfo};
pub use worker::{HELPER_FLAG, Isolation, WorkerError, run_helper_if_requested};
