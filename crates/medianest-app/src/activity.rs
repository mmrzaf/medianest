//! Work in progress, at the bottom of the window: imports, scans, checks.
//! A small card says what runs; opened, it lists every job with a way to
//! pause or stop it.

use std::collections::BTreeMap;

use iced::widget::{button, column, container, progress_bar, row, text};
use iced::{Alignment, Element, Length, Padding};
use medianest_service::{JobId, JobSnapshot, JobState, Lane, Library};

use crate::format;
use crate::icons;
use crate::theme::{self, size, space};
use crate::widgets;

const WIDTH: f32 = 340.0;

#[derive(Debug, Default)]
pub struct Activity {
    jobs: BTreeMap<JobId, JobSnapshot>,
    open: bool,
}

#[derive(Clone, Debug)]
pub enum Message {
    Toggle,
    Pause(JobId, bool),
    Stop(JobId),
}

impl Activity {
    /// Takes in news of a job. A finished job is returned, to be reported.
    pub fn job(&mut self, job: JobSnapshot) -> Option<JobSnapshot> {
        if job.state.is_finished() {
            self.jobs.remove(&job.id);
            if self.jobs.is_empty() {
                self.open = false;
            }
            Some(job)
        } else {
            self.jobs.insert(job.id, job);
            None
        }
    }

    /// Whether work the reader asked for is still running.
    #[must_use]
    pub fn is_busy(&self) -> bool {
        self.jobs.values().any(|job| job.lane == Lane::Foreground)
    }

    pub fn update(&mut self, library: &Library, message: Message) {
        match message {
            Message::Toggle => self.open = !self.open && !self.jobs.is_empty(),
            Message::Pause(id, paused) => library.pause_job(id, paused),
            Message::Stop(id) => library.cancel_job(id),
        }
    }

    /// The card, when anything runs.
    pub fn view(&self) -> Option<Element<'_, Message>> {
        // Work the reader asked for comes first.
        let main = self
            .jobs
            .values()
            .find(|job| job.lane == Lane::Foreground)
            .or_else(|| self.jobs.values().next())?;
        let mut title = main.title.clone();
        if self.jobs.len() > 1 {
            title = format!("{title} (+{} more)", self.jobs.len() - 1);
        }
        let summary = button(
            column![
                text(title)
                    .size(size::SMALL)
                    .font(theme::SEMIBOLD)
                    .wrapping(text::Wrapping::None),
                bar(main),
                widgets::muted(describe(main))
                    .size(size::CAPTION)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(space::XS),
        )
        .padding(Padding::from([10, 14]))
        .width(Length::Fill)
        .style(theme::row)
        .on_press(Message::Toggle);

        let mut card = column![].spacing(space::XS);
        if self.open {
            for job in self.jobs.values() {
                card = card.push(job_row(job));
            }
            card = card.push(widgets::divider());
        }
        card = card.push(summary);
        Some(
            container(card)
                .width(WIDTH)
                .padding(space::XS)
                .style(theme::floating)
                .into(),
        )
    }
}

fn bar(job: &JobSnapshot) -> Element<'_, Message> {
    #[allow(clippy::cast_possible_truncation)]
    let fraction = job.fraction().unwrap_or(0.0) as f32;
    progress_bar(0.0..=1.0, fraction)
        .girth(4)
        .style(theme::progress)
        .into()
}

fn job_row(job: &JobSnapshot) -> Element<'_, Message> {
    let paused = job.state == JobState::Paused;
    container(
        row![
            column![
                text(job.title.as_str())
                    .size(size::SMALL)
                    .font(theme::MEDIUM)
                    .wrapping(text::Wrapping::None),
                bar(job),
                widgets::muted(describe(job))
                    .size(size::CAPTION)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(space::XS)
            .width(Length::Fill),
            widgets::icon_button(
                if paused { icons::PLAY } else { icons::PAUSE },
                if paused { "Resume" } else { "Pause" },
                Some(Message::Pause(job.id, !paused)),
            ),
            widgets::icon_button(icons::CLOSE, "Stop", Some(Message::Stop(job.id))),
        ]
        .spacing(space::XS)
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([8, 4]).left(14))
    .into()
}

/// "120 of 400 · about 3 min left".
fn describe(job: &JobSnapshot) -> String {
    match job.state {
        JobState::Paused => return "Paused".to_owned(),
        JobState::Queued => return "Waiting…".to_owned(),
        _ => {}
    }
    let mut parts = Vec::new();
    if job.total > 0 {
        parts.push(format!(
            "{} of {}",
            format::number(job.done),
            format::number(job.total)
        ));
    }
    if let Some(remaining) = job.remaining_ms().filter(|ms| *ms > 5_000) {
        let minutes = remaining / 60_000;
        parts.push(if minutes >= 1 {
            format!("about {minutes} min left")
        } else {
            "less than a minute left".to_owned()
        });
    }
    if parts.is_empty() && !job.current.is_empty() {
        parts.push(job.current.clone());
    }
    parts.join(" · ")
}
