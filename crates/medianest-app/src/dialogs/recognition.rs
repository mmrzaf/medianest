//! The recognition model: offered once when a library has none, and
//! downloaded with its progress in view.

use iced::widget::{column, progress_bar};
use iced::{Element, Task};
use medianest_service::Library;

use super::Action;
use crate::format;
use crate::model::{self, Step};
use crate::theme::{self, space};
use crate::widgets::{self, Kind};

const WIDTH: f32 = 460.0;

/// The model being downloaded, then checked.
#[derive(Debug, Default)]
pub struct Download {
    /// Held to stop the download when the dialog closes.
    running: Option<model::Download>,
    step: Option<Step>,
}

#[derive(Clone, Debug)]
pub enum Message {
    /// The offer was taken.
    Accept,
    Step(Step),
    Close,
}

/// Asks once whether to tag photos by what they show.
pub fn offer<'a>() -> Element<'a, Message> {
    widgets::dialog(
        "Tag Your Photos Automatically?",
        column![
            widgets::label(
                "MediaNest can tag every photo by what it shows, such as dog, beach or \
                 document, so you can find photos by typing a word. This happens on this \
                 computer; no photo leaves it."
            ),
            widgets::muted(format!(
                "It needs a recognition model of about {} from Hugging Face, downloaded once. \
                 Preferences can download it later too.",
                model::SIZE
            )),
        ]
        .spacing(space::S),
        vec![
            widgets::text_button(None, "Not Now", Some(Message::Close), Kind::Secondary).into(),
            widgets::text_button(None, "Download", Some(Message::Accept), Kind::Primary).into(),
        ],
        WIDTH,
    )
}

impl Download {
    /// Starts the download, with the task that reports its steps.
    pub fn start(&mut self, library: &Library) -> Task<Message> {
        let (running, steps) = model::download(library.clone());
        self.running = Some(running);
        self.step = None;
        Task::run(steps, Message::Step)
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::Step(Step::Finished(Ok(_))) => Action::Done(
                "Recognition model ready. MediaNest is tagging your photos.".to_owned(),
            ),
            Message::Step(step) => {
                self.step = Some(step);
                Action::Stay
            }
            Message::Close => Action::Close,
            Message::Accept => Action::Stay,
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let (fraction, detail, failed) = match &self.step {
            None => (0.0, "Connecting…".to_owned(), false),
            Some(Step::Received(received, expected)) => {
                #[allow(clippy::cast_precision_loss)]
                let fraction = if *expected > 0 {
                    *received as f32 / *expected as f32
                } else {
                    0.0
                };
                (
                    fraction,
                    format!(
                        "{} of {}",
                        format::bytes(*received),
                        format::bytes(*expected)
                    ),
                    false,
                )
            }
            Some(Step::Checking) => (1.0, "Checking the model…".to_owned(), false),
            Some(Step::Finished(Err(error))) => (0.0, error.clone(), true),
            Some(Step::Finished(Ok(_))) => (1.0, String::new(), false),
        };
        let body: Element<'_, Message> = if failed {
            column![
                widgets::label("Check the connection and try again from Preferences."),
                widgets::danger(detail),
            ]
            .spacing(space::S)
            .into()
        } else {
            column![
                widgets::muted("Photos are tagged as soon as it is ready."),
                progress_bar(0.0..=1.0, fraction)
                    .girth(6)
                    .style(theme::progress),
                widgets::muted(detail),
            ]
            .spacing(space::S)
            .into()
        };
        widgets::dialog(
            if failed {
                "Could Not Get the Recognition Model"
            } else {
                "Downloading the Recognition Model"
            },
            body,
            vec![
                widgets::text_button(
                    None,
                    if failed { "Close" } else { "Cancel" },
                    Some(Message::Close),
                    Kind::Secondary,
                )
                .into(),
            ],
            WIDTH,
        )
    }
}
