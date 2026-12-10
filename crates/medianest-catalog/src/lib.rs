//! The SQLite catalog of a MediaNest library.
//!
//! A catalog records sources, assets, file locations, user metadata, the
//! review inbox and the journal of file operations. It never touches media
//! files. One [`Writer`] owns all writes; any number of read-only [`Db`]
//! connections may query concurrently thanks to WAL journaling.

mod convert;
mod db;
mod error;
mod export;
mod moments;
mod recognition;
mod records;
pub mod schema;
mod vectors;
mod view;
mod writer;

pub use db::Db;
pub use error::{CatalogError, Result};
pub use export::{
    EXPORT_FORMAT, EXPORT_VERSION, ExportedAsset, ExportedPath, MetadataExport, parse_hash,
};
pub use moments::{
    LocalRange, Moment, MomentChanges, MomentCounts, MomentDraft, MomentItem, MomentName,
    PlaceName, SourceFactsRow, Trip, TripDraft, match_ids, moment_eligible_sql, month_day,
};
pub use recognition::{Subject, TagExample};
pub use records::{
    Asset, AssetTag, Facet, FileLocation, FileRecord, JobRecord, JobState, LibraryStats, MapPoint,
    Operation, ReviewItem, Source, Tag, ThumbnailWork, TimelineItem, flags,
};
pub use vectors::{ModelScale, VectorStore};
pub use view::{Area, Scope, Sort, View};
pub use writer::{Added, NewFile, ReviewSubject, UserMetadata, Writer};
