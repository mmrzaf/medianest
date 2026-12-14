//! The interface's icons: one drawn set, tinted to the text they sit with.

use iced::widget::svg::{self, Svg};
use iced::{Color, Length, Theme};

/// An icon of the set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Icon(&'static [u8]);

macro_rules! icons {
    ($($name:ident => $file:literal),* $(,)?) => {
        $(pub const $name: Icon = Icon(include_bytes!(concat!("../../../data/icons/ui/", $file, ".svg")));)*
    };
}

icons! {
    ADD => "add",
    BACK => "back",
    CALENDAR => "calendar",
    CHECK => "check",
    CLOCK => "clock",
    CLOSE => "close",
    COPY => "copy",
    EDIT => "edit",
    EXPORT => "export",
    FOLDER => "folder",
    FORWARD => "forward",
    FULLSCREEN => "fullscreen",
    FULLSCREEN_EXIT => "fullscreen-exit",
    GRID => "grid",
    HEALTH => "health",
    HEART => "heart",
    HEART_FILLED => "heart-filled",
    HIDDEN => "hidden",
    DOWNLOAD => "download",
    HELP => "help",
    INFO => "info",
    LIBRARY => "library",
    LIVE => "live",
    MAP => "map",
    MENU => "menu",
    MOMENTS => "moments",
    MORE => "more",
    MUTED => "muted",
    OPEN_EXTERNAL => "open-external",
    PAUSE => "pause",
    PHOTO => "photo",
    PIN => "pin",
    PLACE => "place",
    PLAY => "play",
    REFRESH => "refresh",
    REMOVE => "remove",
    RESTORE => "restore",
    REVIEW => "review",
    ROTATE => "rotate",
    SEARCH => "search",
    SELECT => "select",
    SETTINGS => "settings",
    STAR => "star",
    STAR_FILLED => "star-filled",
    TAG => "tag",
    TRASH => "trash",
    UNSELECTED => "unselected",
    VIDEO => "video",
    VISIBLE => "visible",
    VOLUME => "volume",
    WARNING => "warning",
    ZOOM_IN => "zoom-in",
    ZOOM_OUT => "zoom-out",
}

impl Icon {
    pub fn handle(self) -> svg::Handle {
        svg::Handle::from_memory(self.0)
    }

    /// The icon at `size`, in the theme's text color.
    pub fn view<'a>(self, size: f32) -> Svg<'a> {
        svg(self.handle())
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .style(|theme: &Theme, _| svg::Style {
                color: Some(theme.extended_palette().background.base.text),
            })
    }

    /// The icon at `size`, in `color`.
    pub fn colored<'a>(self, size: f32, color: Color) -> Svg<'a> {
        svg(self.handle())
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .style(move |_: &Theme, _| svg::Style { color: Some(color) })
    }
}

fn svg<'a>(handle: svg::Handle) -> Svg<'a> {
    Svg::new(handle)
}

/// MediaNest's own icon, as drawn.
pub const APP_SVG: &[u8] = include_bytes!("../../../data/icons/medianest.svg");

/// MediaNest's own icon, in its colors.
pub fn app<'a>(size: f32) -> Svg<'a> {
    svg(svg::Handle::from_memory(APP_SVG))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
}
