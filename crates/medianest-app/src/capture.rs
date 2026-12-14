//! A developer aid: with `MEDIANEST_CAPTURE` naming a PNG file, the window is
//! saved to it a few seconds after it opens, once the first pictures have
//! landed, and the application exits. It captures only MediaNest's own
//! window, whatever else is on the screen. `MEDIANEST_CAPTURE_AFTER` sets the
//! seconds to wait, to drive the window first.

use std::path::PathBuf;
use std::time::Duration;

use iced::window;
use iced::{Size, Task};

/// How long the first pictures are given to arrive, unless asked otherwise.
const SETTLE: Duration = Duration::from_secs(6);

/// Where the capture goes, if one is asked for.
#[must_use]
pub fn requested() -> Option<PathBuf> {
    std::env::var_os("MEDIANEST_CAPTURE").map(PathBuf::from)
}

/// Waits, captures the window and exits.
pub fn task<Message: Send + 'static>(id: window::Id, file: PathBuf) -> Task<Message> {
    let settle = std::env::var("MEDIANEST_CAPTURE_AFTER")
        .ok()
        .and_then(|seconds| seconds.parse().ok())
        .map_or(SETTLE, Duration::from_secs);
    Task::perform(
        async move {
            smol::Timer::after(settle).await;
        },
        |()| (),
    )
    .then(move |()| window::screenshot(id))
    .then(move |screenshot| {
        if let Err(error) = save(&file, screenshot.size, &screenshot.rgba) {
            tracing::error!(%error, file = %file.display(), "could not save the capture");
        }
        iced::exit()
    })
}

fn save(file: &std::path::Path, size: Size<u32>, rgba: &[u8]) -> std::io::Result<()> {
    let output = std::io::BufWriter::new(std::fs::File::create(file)?);
    let mut encoder = png::Encoder::new(output, size.width, size.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(rgba))
        .map_err(std::io::Error::other)
}
