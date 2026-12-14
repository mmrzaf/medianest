//! Playing a video in the viewer: frames from the media player, and the
//! controls under them.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use iced::widget::{row, slider, text};
use iced::{Alignment, Element, Length, Task};
use medianest_service::media::player::{self, Player};

use super::surface::{Shown, Surface};
use crate::format;
use crate::icons;
use crate::theme::{self, size, space};
use crate::widgets;
use crate::work::{self, Feed};

static NEXT: AtomicU64 = AtomicU64::new(1);

/// A video being played, or being opened.
#[derive(Debug)]
pub struct Playback {
    /// Which playback this is. Everything that answers for one carries it, so
    /// what a video stepped past reports is not taken for the next one's.
    id: u64,
    player: Option<Arc<Player>>,
    feed: Option<Feed<player::Event>>,
    surface: Surface,
    info: Option<player::Info>,
    position: Duration,
    /// Where the reader is dragging the position to.
    dragging: Option<Duration>,
    playing: bool,
    ended: bool,
    muted: bool,
    error: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Message {
    Opened(Result<Arc<Player>, String>),
    Player(player::Event),
    TogglePlay,
    Drag(f64),
    Seek,
    ToggleMute,
}

impl Playback {
    #[must_use]
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Starts opening the video at `path`.
    pub fn open(path: PathBuf, muted: bool) -> (Self, Task<Message>) {
        let playback = Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            player: None,
            feed: None,
            surface: Surface::new(),
            info: None,
            position: Duration::ZERO,
            dragging: None,
            playing: false,
            ended: false,
            muted,
            error: None,
        };
        let task = Task::perform(
            work::blocking(move || {
                Player::open(&path, true)
                    .map(Arc::new)
                    .map_err(|error| error.to_string())
            }),
            |result| {
                Message::Opened(
                    result.unwrap_or_else(|| Err("the video stopped opening".to_owned())),
                )
            },
        );
        (playback, task)
    }

    /// The player's reports, while it is open.
    #[must_use]
    pub fn feed(&self) -> Option<&Feed<player::Event>> {
        self.feed.as_ref()
    }

    /// The newest frame, to draw.
    #[must_use]
    pub fn shown(&self) -> Option<&Shown> {
        self.surface.shown()
    }

    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn update(&mut self, message: Message) {
        match message {
            Message::Opened(Ok(player)) => {
                player.set_audio(self.muted, 1.0);
                self.feed = Some(Feed::new(player.events()));
                self.player = Some(player);
            }
            Message::Opened(Err(error)) => self.error = Some(error),
            Message::Player(event) => self.event(event),
            Message::TogglePlay => self.toggle(),
            Message::Drag(seconds) => {
                self.dragging = Some(Duration::from_secs_f64(seconds.max(0.0)));
            }
            Message::Seek => {
                if let (Some(player), Some(target)) = (&self.player, self.dragging.take()) {
                    self.position = target;
                    self.ended = false;
                    player.seek(target);
                }
            }
            Message::ToggleMute => {
                self.muted = !self.muted;
                if let Some(player) = &self.player {
                    player.set_audio(self.muted, 1.0);
                }
            }
        }
    }

    fn event(&mut self, event: player::Event) {
        let Some(player) = &self.player else {
            return;
        };
        match event {
            player::Event::Prepared(info) => {
                self.info = Some(info);
                if player.play() {
                    self.playing = true;
                }
            }
            player::Event::Frame => {
                if let Some(frame) = player.take_frame() {
                    if let Some(position) = frame.position {
                        self.position = position;
                    }
                    self.surface.show(frame);
                }
            }
            player::Event::Seeked => {
                if let Some(position) = player.position() {
                    self.position = position;
                }
            }
            player::Event::Ended => {
                self.playing = false;
                self.ended = true;
                player.pause();
            }
            player::Event::Failed(error) => {
                self.playing = false;
                self.error = Some(error);
            }
        }
    }

    /// Plays or pauses; at the end, plays again from the start.
    pub fn toggle(&mut self) {
        let Some(player) = &self.player else {
            return;
        };
        if self.playing {
            if player.pause() {
                self.playing = false;
            }
        } else {
            if self.ended {
                self.ended = false;
                self.position = Duration::ZERO;
                player.seek(Duration::ZERO);
            }
            if player.play() {
                self.playing = true;
            }
        }
    }

    /// Stops the video. The player is released away from the interface,
    /// since stopping GStreamer can wait on its threads.
    pub fn close(self) {
        if let Some(player) = self.player {
            drop(work::blocking(move || drop(player)));
        }
    }

    /// The controls under the video.
    pub fn controls(&self) -> Element<'_, Message> {
        let duration = self.info.and_then(|info| info.duration).unwrap_or_default();
        let position = self.dragging.unwrap_or(self.position).min(duration);
        let seekable = self.info.is_some_and(|info| info.seekable) && !duration.is_zero();
        let time = |value: Duration| {
            format::duration(u64::try_from(value.as_millis()).unwrap_or(u64::MAX))
        };
        let bar: Element<'_, Message> = if seekable {
            slider(
                0.0..=duration.as_secs_f64(),
                position.as_secs_f64(),
                Message::Drag,
            )
            .step(0.01)
            .on_release(Message::Seek)
            .width(Length::Fill)
            .into()
        } else {
            iced::widget::Space::new().width(Length::Fill).into()
        };
        row![
            widgets::photo_button(
                if self.playing {
                    icons::PAUSE
                } else {
                    icons::PLAY
                },
                if self.playing { "Pause" } else { "Play" },
                Message::TogglePlay,
            ),
            text(time(position))
                .size(size::SMALL)
                .font(theme::MEDIUM)
                .color(theme::ON_PHOTO),
            bar,
            text(time(duration))
                .size(size::SMALL)
                .font(theme::MEDIUM)
                .color(theme::ON_PHOTO),
            widgets::photo_button(
                if self.muted {
                    icons::MUTED
                } else {
                    icons::VOLUME
                },
                if self.muted { "Unmute" } else { "Mute" },
                Message::ToggleMute,
            ),
        ]
        .spacing(space::M)
        .align_y(Alignment::Center)
        .into()
    }
}
