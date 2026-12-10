//! Correcting capture dates: set an exact date, shift by an amount (for a
//! camera whose clock was wrong), or go back to the date in the file.

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use iced::widget::{button, column, row, text, text_input};
use iced::{Alignment, Element, Length};
use medianest_service::core::{AssetId, CaptureTime, Confidence, DateSource};

use super::Action;
use crate::actions::Change;
use crate::format;
use crate::theme::{self, size, space};
use crate::widgets::{self, Kind};

pub const FIRST_FIELD: &str = "date-first";

const WIDTH: f32 = 480.0;
const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Set,
    Shift,
    Reset,
}

/// The fields, as typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Year,
    Month,
    Day,
    Hour,
    Minute,
    ShiftDays,
    ShiftHours,
    ShiftMinutes,
}

#[derive(Debug)]
pub struct Date {
    ids: Vec<AssetId>,
    /// The first item's date, to start from and to preview a shift.
    current: Option<i64>,
    mode: Mode,
    year: String,
    month: String,
    day: String,
    hour: String,
    minute: String,
    days: String,
    hours: String,
    minutes: String,
}

#[derive(Clone, Debug)]
pub enum Message {
    Mode(Mode),
    Edit(Field, String),
    Apply,
    Close,
}

impl Date {
    /// Changes the dates of `ids`, starting from `current`, the first
    /// one's date, or today.
    #[must_use]
    pub fn new(ids: Vec<AssetId>, current: Option<i64>) -> Self {
        let start = current
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map_or_else(
                || chrono::Local::now().naive_local(),
                |date| date.naive_utc(),
            );
        Self {
            ids,
            current,
            mode: Mode::Set,
            year: start.year().to_string(),
            month: start.month().to_string(),
            day: start.day().to_string(),
            hour: format!("{:02}", start.hour()),
            minute: format!("{:02}", start.minute()),
            days: "0".to_owned(),
            hours: "0".to_owned(),
            minutes: "0".to_owned(),
        }
    }

    /// The date typed in Set, if it is a real one.
    fn date(&self) -> Option<NaiveDateTime> {
        let day = NaiveDate::from_ymd_opt(
            self.year.trim().parse().ok()?,
            self.month.trim().parse().ok()?,
            self.day.trim().parse().ok()?,
        )?;
        let time = NaiveTime::from_hms_opt(
            self.hour.trim().parse().ok()?,
            self.minute.trim().parse().ok()?,
            0,
        )?;
        Some(NaiveDateTime::new(day, time))
    }

    /// The amount typed in Shift, if every field is a whole number.
    fn shift(&self) -> Option<i64> {
        let number = |text: &str| -> Option<i64> {
            let text = text.trim();
            if text.is_empty() {
                Some(0)
            } else {
                text.replace('−', "-").parse().ok()
            }
        };
        number(&self.days)?
            .checked_mul(DAY_MS)?
            .checked_add(number(&self.hours)?.checked_mul(HOUR_MS)?)?
            .checked_add(number(&self.minutes)?.checked_mul(MINUTE_MS)?)
    }

    fn change(&self) -> Option<Change> {
        let ids = self.ids.clone();
        match self.mode {
            Mode::Set => self.date().map(|date| {
                Change::SetDate(
                    ids,
                    CaptureTime::floating(date, DateSource::Manual, Confidence::High),
                )
            }),
            Mode::Shift => self
                .shift()
                .filter(|shift| *shift != 0)
                .map(|shift| Change::ShiftDates(ids, shift)),
            Mode::Reset => Some(Change::ResetDates(ids)),
        }
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::Mode(mode) => {
                self.mode = mode;
                Action::Stay
            }
            Message::Edit(field, value) => {
                let target = match field {
                    Field::Year => &mut self.year,
                    Field::Month => &mut self.month,
                    Field::Day => &mut self.day,
                    Field::Hour => &mut self.hour,
                    Field::Minute => &mut self.minute,
                    Field::ShiftDays => &mut self.days,
                    Field::ShiftHours => &mut self.hours,
                    Field::ShiftMinutes => &mut self.minutes,
                };
                *target = value;
                Action::Stay
            }
            Message::Apply => self.change().map_or(Action::Stay, Action::Apply),
            Message::Close => Action::Close,
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let mode = |label: &'static str, mode: Mode| {
            button(text(label).size(size::BODY))
                .padding([6, 14])
                .style(theme::chip(self.mode == mode))
                .on_press(Message::Mode(mode))
        };
        let modes = row![
            mode("Set", Mode::Set),
            mode("Shift", Mode::Shift),
            mode("Use the File’s Date", Mode::Reset),
        ]
        .spacing(space::XS);
        let body: Element<'_, Message> = match self.mode {
            Mode::Set => {
                let preview = match self.date() {
                    Some(date) => {
                        widgets::muted(format::date_time(date.and_utc().timestamp_millis()))
                    }
                    None => widgets::danger("That is not a date"),
                };
                column![
                    row![
                        field("Day", &self.day, Field::Day, 56.0, true),
                        field("Month", &self.month, Field::Month, 64.0, false),
                        field("Year", &self.year, Field::Year, 80.0, false),
                        field("Hour", &self.hour, Field::Hour, 56.0, false),
                        field("Minute", &self.minute, Field::Minute, 64.0, false),
                    ]
                    .spacing(space::S)
                    .align_y(Alignment::End),
                    preview,
                ]
                .spacing(space::M)
                .into()
            }
            Mode::Shift => {
                let preview = match (self.shift(), self.current) {
                    (None, _) => widgets::danger("Use whole numbers, such as 2 or -3"),
                    (Some(shift), Some(from)) if shift != 0 => {
                        let to = from.saturating_add(shift);
                        widgets::muted(format!(
                            "{}, {} → {}, {}",
                            format::short_date(from),
                            format::time(from),
                            format::short_date(to),
                            format::time(to)
                        ))
                    }
                    (Some(_), _) => widgets::muted(
                        "Every item moves by the same amount. Use a minus sign to go back.",
                    ),
                };
                column![
                    row![
                        field("Days", &self.days, Field::ShiftDays, 80.0, true),
                        field("Hours", &self.hours, Field::ShiftHours, 80.0, false),
                        field("Minutes", &self.minutes, Field::ShiftMinutes, 80.0, false),
                    ]
                    .spacing(space::S),
                    preview,
                ]
                .spacing(space::M)
                .into()
            }
            Mode::Reset => widgets::muted(
                "Each item goes back to the date read from its file, and dates set or shifted \
                 here are forgotten.",
            )
            .into(),
        };
        let title = if self.ids.len() == 1 {
            "Change Date".to_owned()
        } else {
            format!(
                "Change Date of {}",
                format::count(self.ids.len() as u64, "Item", "Items")
            )
        };
        widgets::dialog(
            title,
            column![modes, body].spacing(space::L),
            vec![
                widgets::text_button(None, "Cancel", Some(Message::Close), Kind::Secondary).into(),
                widgets::text_button(
                    None,
                    "Change",
                    self.change().map(|_| Message::Apply),
                    Kind::Primary,
                )
                .into(),
            ],
            WIDTH,
        )
    }
}

/// A short field with its name above it.
fn field<'a>(
    label: &'a str,
    value: &'a str,
    which: Field,
    width: f32,
    first: bool,
) -> Element<'a, Message> {
    let mut input = text_input("", value)
        .on_input(move |value| Message::Edit(which, value))
        .on_submit(Message::Apply)
        .padding(8)
        .size(size::BODY)
        .width(Length::Fixed(width))
        .style(theme::field);
    if first {
        input = input.id(FIRST_FIELD);
    }
    column![widgets::muted(label).size(size::CAPTION), input]
        .spacing(4)
        .into()
}
