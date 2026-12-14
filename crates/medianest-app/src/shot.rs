//! A picture to show on a card: which photo, and how it is turned.

use medianest_service::catalog::{Asset, TimelineItem};
use medianest_service::core::{AssetId, AssetUuid};

use crate::card::Picture;
use crate::thumbnails::Thumbnails;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shot {
    pub id: AssetId,
    pub uuid: AssetUuid,
    /// Clockwise quarter turns chosen by the user.
    pub turns: u8,
}

impl Shot {
    #[must_use]
    pub fn of(asset: &Asset) -> Self {
        Self {
            id: asset.id,
            uuid: asset.uuid,
            turns: u8::try_from((asset.rotation / 90) % 4).unwrap_or(0),
        }
    }

    #[must_use]
    pub fn from_item(item: &TimelineItem) -> Self {
        Self {
            id: item.id,
            uuid: item.uuid,
            turns: item.quarter_turns % 4,
        }
    }

    /// What the thumbnail queue is asked for, to be drawn with its longer
    /// side `edge` logical pixels long.
    #[must_use]
    pub fn sized(self, edge: f32) -> (AssetId, AssetUuid, f32) {
        (self.id, self.uuid, edge)
    }

    /// Its thumbnail, once decoded.
    #[must_use]
    pub fn picture(self, thumbnails: &Thumbnails) -> Option<Picture> {
        thumbnails
            .get(self.uuid)
            .map(|handle| (handle.clone(), self.turns))
    }
}
