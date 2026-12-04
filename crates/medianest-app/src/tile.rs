//! A card made of pictures: a cover, or a mosaic of three, with a title
//! written over the bottom. Home, tags and every other collection use it.

use adw::prelude::*;
use gtk::gdk;

/// Space between cards, in every collection.
pub const GAP: i32 = 10;

/// Gap between the pictures of a mosaic.
const MOSAIC_GAP: i32 = 3;

pub struct Tile<'a> {
    /// One cover, or three for a mosaic. Empty draws a placeholder.
    pub textures: &'a [gdk::Texture],
    pub title: &'a str,
    /// A second line; small tiles leave it empty.
    pub subtitle: &'a str,
    pub height: i32,
    /// Shown while there is no cover.
    pub placeholder_icon: Option<&'a str>,
    /// A small round badge in the top corner, such as the one that marks a tag MediaNest finds.
    pub badge: Option<(&'a str, String)>,
    pub small: bool,
}

impl Tile<'_> {
    pub fn build(&self) -> gtk::Button {
        let overlay = gtk::Overlay::builder()
            .child(&pictures(self.textures, self.height))
            .build();
        if self.textures.is_empty() {
            if let Some(icon) = self.placeholder_icon {
                overlay.add_overlay(
                    &gtk::Image::builder()
                        .icon_name(icon)
                        .pixel_size(48)
                        .css_classes(["dim-label"])
                        .build(),
                );
            }
        }
        if let Some((icon, tooltip)) = &self.badge {
            overlay.add_overlay(
                &gtk::Image::builder()
                    .icon_name(*icon)
                    .halign(gtk::Align::End)
                    .valign(gtk::Align::Start)
                    .margin_top(8)
                    .margin_end(8)
                    .css_classes(["osd", "circular", "tile-badge"])
                    .tooltip_text(tooltip)
                    .build(),
            );
        }
        let text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::End)
            .css_classes(["tile-scrim"])
            .build();
        text.append(
            &gtk::Label::builder()
                .label(self.title)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(if self.small {
                    ["heading", "tile-title-small"]
                } else {
                    ["title-3", "tile-title"]
                })
                .build(),
        );
        if !self.small && !self.subtitle.is_empty() {
            text.append(
                &gtk::Label::builder()
                    .label(self.subtitle)
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["tile-subtitle"])
                    .build(),
            );
        }
        overlay.add_overlay(&text);
        let button = gtk::Button::builder()
            .child(&overlay)
            .hexpand(true)
            .vexpand(true)
            .css_classes(["flat", "tile"])
            .build();
        button.update_property(&[gtk::accessible::Property::Label(&format!(
            "{}, {}",
            self.title, self.subtitle
        ))]);
        button
    }
}

/// One picture, or a mosaic of three: a large one beside two stacked.
pub fn pictures(textures: &[gdk::Texture], height: i32) -> gtk::Widget {
    let one = |texture: Option<&gdk::Texture>| -> gtk::Picture {
        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Cover)
            .can_shrink(true)
            .hexpand(true)
            .vexpand(true)
            .overflow(gtk::Overflow::Hidden)
            .build();
        picture.set_paintable(texture);
        picture
    };
    let frame = if let [first, second, third, ..] = textures {
        let side = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(MOSAIC_GAP)
            .homogeneous(true)
            .hexpand(true)
            .build();
        side.append(&one(Some(second)));
        side.append(&one(Some(third)));
        let mosaic = gtk::Box::builder()
            .spacing(MOSAIC_GAP)
            .homogeneous(true)
            .build();
        mosaic.append(&one(Some(first)));
        mosaic.append(&side);
        mosaic.upcast::<gtk::Widget>()
    } else {
        one(textures.first()).upcast()
    };
    frame.set_overflow(gtk::Overflow::Hidden);
    frame.add_css_class("tile-frame");
    if height > 0 {
        frame.set_height_request(height);
    }
    frame
}
