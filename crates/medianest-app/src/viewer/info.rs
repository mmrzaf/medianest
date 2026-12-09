//! The information panel beside a photo: when, what, where, its tags and
//! its files.

use iced::widget::{Space, button, column, container, row, scrollable, text, text_input};
use iced::{Alignment, Element, Length, Padding};
use medianest_service::AssetDetail;
use medianest_service::catalog::AssetTag;
use medianest_service::core::{AssetSource, Confidence, FileStatus, SourceKind};

use super::Message;
use crate::format;
use crate::icons;
use crate::moment_text;
use crate::theme::{self, size, space};
use crate::widgets;

pub const WIDTH: f32 = 340.0;
/// Narrower windows show the panel under the picture, across the window.
pub const BESIDE_FROM: f32 = 2.0 * WIDTH;

/// A number without trailing zeros: 1.8, 50, 0.3.
fn trim_float(value: f32) -> String {
    let text = format!("{value:.1}");
    text.strip_suffix(".0").map_or(text.clone(), str::to_owned)
}

/// The lines describing the photo itself, as (title, value).
fn details(detail: &AssetDetail) -> Vec<(&'static str, String)> {
    let asset = &detail.asset;
    let mut rows = vec![("Name", asset.name.clone())];
    let mut size = Vec::new();
    if let Some((width, height)) = asset.display_size() {
        size.push(format!("{width} × {height}"));
    }
    if let Some(megapixels) = asset.megapixels().filter(|mp| *mp >= 0.1) {
        size.push(format!("{megapixels:.1} MP"));
    }
    size.push(format::bytes(asset.size));
    size.push(asset.format.label().to_owned());
    rows.push(("Size", size.join(" · ")));
    if let Some(duration) = asset.duration_ms {
        rows.push(("Length", format::duration(duration)));
    }
    if let Some(camera) = asset.camera_name() {
        rows.push(("Camera", camera));
    }
    if let Some(lens) = &asset.lens {
        rows.push(("Lens", lens.clone()));
    }
    let mut exposure = Vec::new();
    if let Some(aperture) = asset.aperture {
        exposure.push(format!("ƒ/{}", trim_float(aperture)));
    }
    if let Some(seconds) = asset.exposure_seconds {
        exposure.push(if seconds > 0.0 && seconds < 1.0 {
            format!("1/{} s", (1.0 / seconds).round())
        } else {
            format!("{} s", trim_float(seconds))
        });
    }
    if let Some(iso) = asset.iso {
        exposure.push(format!("ISO {iso}"));
    }
    if let Some(focal) = asset.focal_length_mm {
        match asset.focal_length_35mm {
            Some(equivalent) if (equivalent - focal).abs() > 0.5 => exposure.push(format!(
                "{} mm ({} mm eq.)",
                trim_float(focal),
                trim_float(equivalent)
            )),
            _ => exposure.push(format!("{} mm", trim_float(focal))),
        }
    }
    if !exposure.is_empty() {
        rows.push(("Exposure", exposure.join(" · ")));
    }
    if asset.source != AssetSource::Unknown {
        rows.push(("From", moment_text::source_name(asset.source).to_owned()));
    }
    if let Some(moment) = &detail.moment {
        rows.push((
            "Moment",
            moment_text::moment_title(moment, &detail.moment_tags),
        ));
    }
    rows
}

/// How sure the date is, and its time zone when known.
fn date_note(detail: &AssetDetail) -> String {
    let taken = &detail.asset.taken;
    let mut note = taken.source.describe().to_owned();
    if let Some(offset) = taken
        .offset_minutes
        .filter(|_| taken.confidence >= Confidence::High)
    {
        let sign = if offset < 0 { '−' } else { '+' };
        let offset = offset.unsigned_abs();
        note.push_str(&format!(" · UTC{sign}{}:{:02}", offset / 60, offset % 60));
    }
    if !taken.is_trustworthy() {
        note.push_str(" · may be wrong");
    }
    note
}

fn place(detail: &AssetDetail) -> Option<(String, Option<String>)> {
    let asset = &detail.asset;
    let name = asset.place.as_ref().map(|place| {
        let mut name = place.city.clone();
        if let Some(region) = &place.region
            && !name.is_empty()
            && region != &name
        {
            name.push_str(", ");
            name.push_str(region);
        }
        if !name.is_empty() {
            name.push_str(", ");
        }
        name.push_str(&place.country);
        name
    });
    let point = asset
        .location
        .map(|point| format!("{:.5}, {:.5}", point.latitude, point.longitude));
    match (name, point) {
        (Some(name), point) => Some((name, point)),
        (None, Some(point)) => Some((point, None)),
        (None, None) => None,
    }
}

fn section<'a>(
    title: &'a str,
    action: Option<Element<'a, Message>>,
    rows: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut heading = row![
        widgets::muted(title)
            .size(size::CAPTION)
            .font(theme::SEMIBOLD)
            .width(Length::Fill)
    ]
    .align_y(Alignment::Center);
    if let Some(action) = action {
        heading = heading.push(action);
    }
    column![
        heading,
        container(column(rows).spacing(space::M))
            .padding(space::L)
            .width(Length::Fill)
            .style(theme::surface),
    ]
    .spacing(space::S)
    .into()
}

fn property<'a>(title: &'a str, value: String) -> Element<'a, Message> {
    column![
        widgets::muted(title).size(size::CAPTION),
        text(value).size(size::BODY),
    ]
    .spacing(2)
    .into()
}

/// A small text button beside a section's title.
fn link<'a>(label: &'a str, message: Message) -> Element<'a, Message> {
    button(text(label).size(size::SMALL))
        .padding([2, 8])
        .style(theme::link)
        .on_press(message)
        .into()
}

/// A tag of the photo: its name finds the others with it. One the model
/// found is outlined and can be confirmed; any can be taken off.
fn tag_chip(tag: &AssetTag, editable: bool) -> Element<'_, Message> {
    let small = |icon: icons::Icon, hint: &'static str, message: Message| {
        widgets::hint_for(
            button(icon.view(12.0))
                .padding(3)
                .style(theme::icon)
                .on_press(message),
            hint,
        )
    };
    let name = button(text(tag.name.as_str()).size(size::SMALL))
        .padding(0)
        .style(theme::plain_text)
        .on_press(Message::SearchTag(tag.name.clone()));
    let mut chip = row![widgets::hint_for(name, "Show Items With This Tag")]
        .spacing(2)
        .align_y(Alignment::Center);
    if editable {
        if tag.score.is_some() {
            chip = chip.push(small(icons::CHECK, "Correct", Message::ConfirmTag(tag.tag)));
        }
        chip = chip.push(small(
            icons::CLOSE,
            if tag.score.is_some() {
                "Not in This Photo"
            } else {
                "Remove Tag"
            },
            Message::RemoveTag(tag.tag),
        ));
    }
    container(chip)
        .padding(Padding {
            left: 10.0,
            right: if editable { 4.0 } else { 10.0 },
            top: 3.0,
            bottom: 3.0,
        })
        .style(if tag.score.is_some() {
            theme::chip_found
        } else {
            theme::chip_box
        })
        .into()
}

/// Five stars; pressing the current rating clears it.
fn stars<'a>(rating: u8, editable: bool) -> Element<'a, Message> {
    let mut line = row![].spacing(2);
    for value in 1..=5u8 {
        let filled = value <= rating;
        let star = (if filled {
            icons::STAR_FILLED
        } else {
            icons::STAR
        })
        .view(20.0)
        .style(move |theme: &iced::Theme, _| iced::widget::svg::Style {
            color: Some(if filled {
                theme::tokens(theme).accent_text
            } else {
                theme::tokens(theme).faint
            }),
        });
        let next = if value == rating { 0 } else { value };
        line = line.push(
            button(star)
                .padding(2)
                .style(theme::icon)
                .on_press_maybe(editable.then_some(Message::Rate(next))),
        );
    }
    line.into()
}

/// The panel for the item shown. `caption` is what is typed in the
/// caption field; `editable` is false in the Trash.
pub fn view<'a>(
    detail: Option<&'a AssetDetail>,
    error: Option<&'a str>,
    rating: u8,
    caption: &'a str,
    editable: bool,
    width: Length,
) -> Element<'a, Message> {
    let body: Element<'a, Message> = match (detail, error) {
        (_, Some(error)) => widgets::muted(error).into(),
        (None, None) => Space::new().into(),
        (Some(detail), None) => {
            let asset = &detail.asset;
            let mut parts = column![].spacing(space::XL);
            parts = parts.push(section(
                "Date",
                editable.then(|| link("Change…", Message::ChangeDate)),
                vec![
                    column![
                        text(
                            asset
                                .taken
                                .local_ms
                                .map_or_else(|| "Unknown date".to_owned(), format::date_time)
                        )
                        .size(size::LEAD)
                        .font(theme::MEDIUM),
                        widgets::muted(date_note(detail)).size(size::SMALL),
                    ]
                    .spacing(2)
                    .into(),
                ],
            ));
            let mut about = vec![stars(rating, editable)];
            if editable {
                about.push(
                    text_input("Add a caption", caption)
                        .on_input(Message::Caption)
                        .on_submit(Message::SaveCaption)
                        .padding(8)
                        .size(size::BODY)
                        .style(theme::field)
                        .into(),
                );
            } else if let Some(caption) = asset.caption.as_deref().filter(|c| !c.is_empty()) {
                about.push(text(caption).size(size::BODY).into());
            }
            parts = parts.push(section("About", None, about));
            let mut tags: Vec<Element<'a, Message>> = detail
                .tags
                .iter()
                .map(|tag| tag_chip(tag, editable))
                .collect();
            if tags.is_empty() {
                tags.push(widgets::muted("No tags").size(size::SMALL).into());
            }
            parts = parts.push(section(
                "Tags",
                editable.then(|| link("Add…", Message::AddTag)),
                vec![row(tags).spacing(space::XS).wrap().into()],
            ));
            parts = parts.push(section(
                "Details",
                None,
                details(detail)
                    .into_iter()
                    .map(|(title, value)| property(title, value))
                    .collect(),
            ));
            if let Some((name, point)) = place(detail) {
                let mut rows = vec![
                    row![icons::PLACE.view(18.0), text(name).size(size::BODY)]
                        .spacing(space::S)
                        .into(),
                ];
                if let Some(point) = point {
                    rows.push(widgets::muted(point).size(size::SMALL).into());
                }
                parts = parts.push(section("Place", None, rows));
            }
            let files = detail
                .files
                .iter()
                .enumerate()
                .map(|(index, file)| {
                    let kind = match file.source_kind {
                        SourceKind::Managed => "In the library".to_owned(),
                        SourceKind::Linked => format!("In “{}”", file.source_name),
                    };
                    let status = match file.file.status {
                        FileStatus::Verified => file.file.checked_ms.map_or_else(
                            || "Verified".to_owned(),
                            |ms| format!("Verified {}", format::ago(ms)),
                        ),
                        FileStatus::Unverified => "Not checked yet".to_owned(),
                        FileStatus::Missing => "Missing; reconnect the disk or folder".to_owned(),
                        FileStatus::Changed => "Changed on disk; see Review".to_owned(),
                    };
                    let present = file.file.status != FileStatus::Missing;
                    row![
                        column![
                            text(kind).size(size::BODY).font(theme::MEDIUM),
                            widgets::muted(file.path().display().to_string()).size(size::SMALL),
                            widgets::muted(status).size(size::SMALL),
                        ]
                        .spacing(2)
                        .width(Length::Fill),
                        widgets::icon_button(
                            icons::FOLDER,
                            "Show in Files",
                            present.then_some(Message::RevealFile(index)),
                        ),
                    ]
                    .spacing(space::S)
                    .into()
                })
                .collect();
            parts = parts.push(section("Files", None, files));
            parts.into()
        }
    };
    container(
        scrollable(container(body).padding(Padding::from([space::L, space::XL])))
            .style(theme::scrollbars)
            .height(Length::Fill),
    )
    .width(width)
    .height(Length::Fill)
    .style(theme::panel)
    .into()
}
