//! The accent color the system's settings name, followed as it changes:
//! the desktop portal on Linux, the personalization settings on Windows.

use iced::futures::StreamExt;
use iced::{Color, Subscription};
use mundy::{Interest, Preferences};

/// The system's accent, now and whenever it changes; `None` when the system
/// names none.
pub fn changes() -> Subscription<Option<Color>> {
    Subscription::run(|| {
        Preferences::stream(Interest::AccentColor).map(|preferences| {
            preferences.accent_color.0.map(|accent| {
                let [red, green, blue, _] = accent.to_u8_array();
                Color::from_rgb8(red, green, blue)
            })
        })
    })
}
