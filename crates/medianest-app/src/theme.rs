//! MediaNest's look: neutral greys, the system's accent color, and the
//! bundled Inter typeface.
//!
//! Colors come from [`tokens`], which reads the appearance and the accent
//! from the theme in use. Sizes come from the scales below. Widgets take
//! their look from the style functions here; nothing else in the interface
//! names a color or a radius.

use iced::border::Radius;
use iced::font::Weight;
use iced::theme::{Mode, Palette};
use iced::widget::{button, container, progress_bar, scrollable, text_input, toggler};
use iced::{Background, Border, Color, Font, Shadow, Theme, Vector, color};

/// The typeface, bundled so text looks the same everywhere.
pub const FONT: Font = Font::with_name("Inter");
pub const MEDIUM: Font = Font {
    weight: Weight::Medium,
    ..FONT
};
pub const SEMIBOLD: Font = Font {
    weight: Weight::Semibold,
    ..FONT
};

/// Font files embedded in the executable.
pub const FONT_FILES: [&[u8]; 3] = [
    include_bytes!("../../../data/fonts/Inter-Regular.otf"),
    include_bytes!("../../../data/fonts/Inter-Medium.otf"),
    include_bytes!("../../../data/fonts/Inter-SemiBold.otf"),
];

/// The width `content` takes on one line at `size` in `font`.
#[must_use]
pub fn text_width(content: &str, size: f32, font: Font) -> f32 {
    use iced::advanced::text::{self, LineHeight, Paragraph as _, Shaping, Text, Wrapping};
    let paragraph = <iced::Renderer as text::Renderer>::Paragraph::with_text(Text {
        content,
        bounds: iced::Size::INFINITE,
        size: iced::Pixels(size),
        line_height: LineHeight::default(),
        font,
        align_x: text::Alignment::Left,
        align_y: iced::alignment::Vertical::Top,
        shaping: Shaping::Auto,
        wrapping: Wrapping::None,
    });
    paragraph.min_width()
}

/// Text sizes, in logical pixels.
pub mod size {
    pub const CAPTION: f32 = 12.0;
    pub const SMALL: f32 = 13.0;
    pub const BODY: f32 = 14.0;
    pub const LEAD: f32 = 16.0;
    pub const TITLE: f32 = 20.0;
    pub const HEADLINE: f32 = 26.0;
}

/// Spacing, in logical pixels.
pub mod space {
    pub const XS: f32 = 4.0;
    pub const S: f32 = 8.0;
    pub const M: f32 = 12.0;
    pub const L: f32 = 16.0;
    pub const XL: f32 = 24.0;
    pub const XXL: f32 = 32.0;
}

/// Corner radii, in logical pixels.
pub mod radius {
    /// Thumbnails, chips and small controls.
    pub const SMALL: f32 = 4.0;
    /// Buttons, fields and rows.
    pub const MEDIUM: f32 = 6.0;
    /// Cards, menus and panels.
    pub const LARGE: f32 = 8.0;
    /// Dialogs.
    pub const XL: f32 = 12.0;
    pub const PILL: f32 = 999.0;
}

/// The accent when the system does not name one: the platform's own blue.
#[cfg(windows)]
pub const DEFAULT_ACCENT: Color = color!(0x0078d4);
#[cfg(not(windows))]
pub const DEFAULT_ACCENT: Color = color!(0x3584e4);

/// The colors of one appearance.
#[derive(Clone, Copy, Debug)]
pub struct Tokens {
    /// Behind everything.
    pub canvas: Color,
    /// Cards, panels and dialogs.
    pub surface: Color,
    /// Buttons and hovered rows.
    pub raised: Color,
    /// Placeholders and fields.
    pub sunken: Color,
    /// Hairlines between things.
    pub line: Color,
    pub text: Color,
    /// Secondary text.
    pub muted: Color,
    /// Text that only hints.
    pub faint: Color,
    /// Selection, focus, progress and the primary button.
    pub accent: Color,
    /// The accent as text or an icon on the canvas, readable on it.
    pub accent_text: Color,
    /// Text and icons on the accent.
    pub on_accent: Color,
    /// A wash of the accent, behind selected things.
    pub accent_soft: Color,
    pub danger: Color,
    pub shadow: Color,
    /// The map without tiles: sea and land.
    pub water: Color,
    pub land: Color,
}

const LIGHT: Tokens = Tokens {
    canvas: color!(0xffffff),
    surface: color!(0xffffff),
    raised: color!(0xebebeb),
    sunken: color!(0xf2f2f2),
    line: Color::from_rgba(0.0, 0.0, 0.0, 0.11),
    text: color!(0x1c1c1c),
    muted: color!(0x5e5e5e),
    faint: color!(0x8c8c8c),
    accent: DEFAULT_ACCENT,
    accent_text: DEFAULT_ACCENT,
    on_accent: Color::WHITE,
    accent_soft: DEFAULT_ACCENT,
    danger: color!(0xc01c28),
    shadow: Color::from_rgba(0.0, 0.0, 0.0, 0.14),
    water: color!(0xe2e5e8),
    land: color!(0xfafafa),
};

const DARK: Tokens = Tokens {
    canvas: color!(0x1c1c1c),
    surface: color!(0x262626),
    raised: color!(0x333333),
    sunken: color!(0x242424),
    line: Color::from_rgba(1.0, 1.0, 1.0, 0.10),
    text: color!(0xf2f2f2),
    muted: color!(0xa8a8a8),
    faint: color!(0x737373),
    accent: DEFAULT_ACCENT,
    accent_text: DEFAULT_ACCENT,
    on_accent: Color::WHITE,
    accent_soft: DEFAULT_ACCENT,
    danger: color!(0xff7b63),
    shadow: Color::from_rgba(0.0, 0.0, 0.0, 0.5),
    water: color!(0x15171a),
    land: color!(0x2c2c2c),
};

impl Tokens {
    /// The colors of an appearance with an accent.
    #[must_use]
    pub fn new(dark: bool, accent: Color) -> Self {
        let base = if dark { DARK } else { LIGHT };
        let accent = Color { a: 1.0, ..accent };
        Self {
            accent,
            accent_text: readable_on(accent, base.canvas),
            on_accent: on(accent),
            accent_soft: with_alpha(accent, if dark { 0.24 } else { 0.14 }),
            ..base
        }
    }
}

/// Over photos and video, whatever the appearance.
pub const SCRIM: Color = Color::from_rgba(0.0, 0.0, 0.0, 0.55);
pub const ON_PHOTO: Color = Color::WHITE;
/// Behind pictures in the viewer.
pub const STAGE: Color = color!(0x101010);

/// The theme for an appearance and an accent.
#[must_use]
pub fn theme(mode: Mode, accent: Option<Color>) -> Theme {
    let dark = mode == Mode::Dark;
    let tokens = Tokens::new(dark, accent.unwrap_or(DEFAULT_ACCENT));
    Theme::custom(
        if dark {
            "MediaNest Dark"
        } else {
            "MediaNest Light"
        },
        Palette {
            background: tokens.canvas,
            text: tokens.text,
            primary: tokens.accent,
            success: color!(0x2e8540),
            warning: color!(0xc98a1b),
            danger: tokens.danger,
        },
    )
}

/// The colors of the theme in use.
#[must_use]
pub fn tokens(theme: &Theme) -> Tokens {
    Tokens::new(theme.extended_palette().is_dark, theme.palette().primary)
}

/// WCAG relative luminance.
fn luminance(color: Color) -> f32 {
    let linear = |c: f32| {
        if c <= 0.040_45 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

/// WCAG contrast ratio between two opaque colors.
fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// White on `background` while it reads (3:1, as for buttons and icons),
/// near black otherwise. Comparing the two ratios instead would put black
/// on mid-tone blues, where platforms put white.
fn on(background: Color) -> Color {
    if contrast(Color::WHITE, background) >= 3.0 {
        Color::WHITE
    } else {
        color!(0x1c1c1c)
    }
}

fn mix(a: Color, b: Color, amount: f32) -> Color {
    Color::from_rgb(
        a.r + (b.r - a.r) * amount,
        a.g + (b.g - a.g) * amount,
        a.b + (b.b - a.b) * amount,
    )
}

/// `color`, moved toward the text color just far enough to read as text on
/// `background` (contrast 4.5).
fn readable_on(color: Color, background: Color) -> Color {
    let toward = on(background);
    (0..=10)
        .map(|step| mix(color, toward, step as f32 / 10.0))
        .find(|candidate| contrast(*candidate, background) >= 4.5)
        .unwrap_or(toward)
}

fn with_alpha(color: Color, alpha: f32) -> Color {
    Color { a: alpha, ..color }
}

fn rounded(radius: f32) -> Border {
    Border {
        radius: Radius::from(radius),
        ..Border::default()
    }
}

fn lift(tokens: Tokens, blur: f32, y: f32) -> Shadow {
    Shadow {
        color: tokens.shadow,
        offset: Vector::new(0.0, y),
        blur_radius: blur,
    }
}

// ----- buttons ----------------------------------------------------------------

fn button_style(background: Option<Color>, text: Color, radius: f32) -> button::Style {
    button::Style {
        background: background.map(Background::Color),
        text_color: text,
        border: rounded(radius),
        shadow: Shadow::default(),
        snap: true,
    }
}

/// The one action a screen is about.
pub fn primary(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    let background = match status {
        button::Status::Hovered => t.accent.scale_alpha(0.9),
        button::Status::Pressed => t.accent.scale_alpha(0.8),
        button::Status::Disabled => with_alpha(t.accent, 0.4),
        button::Status::Active => t.accent,
    };
    button_style(Some(background), t.on_accent, radius::MEDIUM)
}

/// Any other action shown as a button.
pub fn secondary(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    let background = match status {
        button::Status::Hovered => mix(t.raised, t.text, 0.06),
        button::Status::Pressed => mix(t.raised, t.text, 0.12),
        button::Status::Disabled | button::Status::Active => t.raised,
    };
    let text = if status == button::Status::Disabled {
        t.faint
    } else {
        t.text
    };
    button_style(Some(background), text, radius::MEDIUM)
}

/// An action that removes or forgets something.
pub fn destructive(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    let background = match status {
        button::Status::Hovered => t.danger.scale_alpha(0.9),
        button::Status::Pressed => t.danger.scale_alpha(0.8),
        button::Status::Disabled => with_alpha(t.danger, 0.4),
        button::Status::Active => t.danger,
    };
    button_style(Some(background), on(t.danger), radius::MEDIUM)
}

/// A button that is only text or an icon until it is hovered.
pub fn flat(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    match status {
        button::Status::Hovered => button_style(Some(t.raised), t.text, radius::MEDIUM),
        button::Status::Pressed => button_style(Some(t.line), t.text, radius::MEDIUM),
        button::Status::Disabled => button_style(None, t.faint, radius::MEDIUM),
        button::Status::Active => button_style(None, t.text, radius::MEDIUM),
    }
}

/// A round icon button in a header.
pub fn icon(theme: &Theme, status: button::Status) -> button::Style {
    button::Style {
        border: rounded(radius::PILL),
        ..flat(theme, status)
    }
}

/// A round icon button that is switched on.
pub fn icon_on(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    let background = if status == button::Status::Hovered {
        t.accent_soft.scale_alpha(1.6)
    } else {
        t.accent_soft
    };
    button_style(Some(background), t.accent_text, radius::PILL)
}

/// A button floating over photos or video.
pub fn over_photo(_theme: &Theme, status: button::Status) -> button::Style {
    let alpha = match status {
        button::Status::Hovered => 0.7,
        button::Status::Pressed => 0.8,
        button::Status::Disabled => 0.25,
        button::Status::Active => 0.45,
    };
    button_style(
        Some(Color::from_rgba(0.0, 0.0, 0.0, alpha)),
        ON_PHOTO,
        radius::PILL,
    )
}

/// A row in a list or a menu.
pub fn row(theme: &Theme, status: button::Status) -> button::Style {
    flat(theme, status)
}

/// A tag or other label shown as a pill, not pressable itself.
pub fn chip_box(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(Background::Color(t.raised)),
        text_color: Some(t.text),
        border: Border::default().rounded(radius::SMALL),
        ..container::Style::default()
    }
}

/// A tag MediaNest found itself, not yet confirmed: outlined, not filled.
pub fn chip_found(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: None,
        text_color: Some(t.text),
        border: Border {
            color: t.line.scale_alpha(2.5),
            width: 1.0,
            radius: Radius::from(radius::SMALL),
        },
        ..container::Style::default()
    }
}

/// A choice that leads on, set on a soft background.
pub fn choice(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    let background = match status {
        button::Status::Hovered => mix(t.raised, t.text, 0.06),
        button::Status::Pressed => mix(t.raised, t.text, 0.12),
        button::Status::Disabled | button::Status::Active => t.raised,
    };
    button_style(Some(background), t.text, radius::LARGE)
}

/// A row that is the current choice, as in navigation.
pub fn row_selected(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    let style = button_style(Some(t.accent_soft), t.text, radius::MEDIUM);
    if status == button::Status::Hovered {
        style.with_background(t.accent_soft.scale_alpha(1.5))
    } else {
        style
    }
}

/// A switch for a setting: the accent when on, a soft track when off.
pub fn switch(theme: &Theme, status: toggler::Status) -> toggler::Style {
    let t = tokens(theme);
    let (on, hovered, disabled) = match status {
        toggler::Status::Active { is_toggled } => (is_toggled, false, false),
        toggler::Status::Hovered { is_toggled } => (is_toggled, true, false),
        toggler::Status::Disabled { is_toggled } => (is_toggled, false, true),
    };
    let track = if on {
        t.accent
    } else {
        t.line.scale_alpha(2.5)
    };
    let track = if hovered {
        track.scale_alpha(0.85)
    } else {
        track
    };
    toggler::Style {
        background: Background::Color(if disabled {
            track.scale_alpha(0.4)
        } else {
            track
        }),
        background_border_width: 0.0,
        background_border_color: Color::TRANSPARENT,
        foreground: Background::Color(Color::WHITE),
        foreground_border_width: 0.0,
        foreground_border_color: Color::TRANSPARENT,
        text_color: None,
        border_radius: None,
        padding_ratio: 0.12,
    }
}

/// A small choice that can be on or off, such as a filter.
pub fn chip(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens(theme);
        if selected {
            button_style(Some(t.accent_soft), t.accent_text, radius::PILL)
        } else {
            let background = if status == button::Status::Hovered {
                mix(t.raised, t.text, 0.06)
            } else {
                t.raised
            };
            button_style(Some(background), t.text, radius::PILL)
        }
    }
}

/// Words that can be pressed, in the text's own color until hovered.
pub fn plain_text(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    let text = if status == button::Status::Hovered {
        t.accent_text
    } else {
        t.text
    };
    button_style(None, text, 0.0)
}

/// A link inside text.
pub fn link(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    let text = if status == button::Status::Hovered {
        t.text
    } else {
        t.accent_text
    };
    button_style(None, text, 0.0)
}

// ----- containers ---------------------------------------------------------------

/// Behind everything.
pub fn canvas(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(Background::Color(t.canvas)),
        text_color: Some(t.text),
        ..container::Style::default()
    }
}

/// A card, panel or group of settings.
pub fn surface(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(Background::Color(t.surface)),
        text_color: Some(t.text),
        border: Border {
            color: t.line,
            width: 1.0,
            radius: Radius::from(radius::LARGE),
        },
        ..container::Style::default()
    }
}

/// A side panel, set off from the canvas by a line.
pub fn panel(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(Background::Color(t.surface)),
        text_color: Some(t.text),
        border: Border {
            color: t.line,
            width: 1.0,
            radius: Radius::from(0.0),
        },
        ..container::Style::default()
    }
}

/// Something floating above the page: menus, toasts, the selection bar.
pub fn floating(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(Background::Color(t.surface)),
        text_color: Some(t.text),
        border: Border {
            color: t.line,
            width: 1.0,
            radius: Radius::from(radius::LARGE),
        },
        shadow: lift(t, 16.0, 4.0),
        snap: true,
    }
}

/// A dialog over a dimmed window.
pub fn dialog(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        border: Border {
            color: t.line,
            width: 1.0,
            radius: Radius::from(radius::XL),
        },
        shadow: lift(t, 32.0, 8.0),
        ..floating(theme)
    }
}

/// Dims the window behind a dialog.
pub fn dim(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.32))),
        ..container::Style::default()
    }
}

/// Behind photos and video in the viewer: dark in either appearance, so
/// pictures are judged against the same neutral ground.
pub fn stage(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(STAGE)),
        text_color: Some(ON_PHOTO),
        ..container::Style::default()
    }
}

/// The top edge of a photo darkened toward the window's edge, for the
/// title and buttons over it.
pub fn over_photo_top(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Gradient(iced::Gradient::Linear(
            iced::gradient::Linear::new(iced::Radians(std::f32::consts::PI))
                .add_stop(0.0, SCRIM)
                .add_stop(1.0, Color::TRANSPARENT),
        ))),
        text_color: Some(ON_PHOTO),
        ..container::Style::default()
    }
}

/// A darkened pill over a photo, for controls on it.
pub fn over_photo_band(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(SCRIM)),
        text_color: Some(ON_PHOTO),
        border: rounded(radius::PILL),
        ..container::Style::default()
    }
}

/// A small count, such as items needing review.
pub fn badge(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(Background::Color(t.accent)),
        text_color: Some(t.on_accent),
        border: rounded(radius::PILL),
        ..container::Style::default()
    }
}

/// A key on the keyboard, as shortcuts are written.
pub fn keycap(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(Background::Color(t.raised)),
        text_color: Some(t.text),
        border: Border {
            color: t.line,
            width: 1.0,
            radius: Radius::from(radius::SMALL),
        },
        ..container::Style::default()
    }
}

/// A bar of a chart.
pub fn bar(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(Background::Color(t.accent.scale_alpha(0.85))),
        border: rounded(2.0),
        ..container::Style::default()
    }
}

/// A one-pixel line between things.
pub fn hairline(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(tokens(theme).line)),
        ..container::Style::default()
    }
}

// ----- fields and scrolling -------------------------------------------------------

/// A text field.
pub fn field(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let t = tokens(theme);
    let border_color = match status {
        text_input::Status::Focused { .. } => t.accent,
        text_input::Status::Hovered => t.faint,
        text_input::Status::Active | text_input::Status::Disabled => t.line,
    };
    text_input::Style {
        background: Background::Color(t.sunken),
        border: Border {
            color: border_color,
            width: 1.0,
            radius: Radius::from(radius::MEDIUM),
        },
        icon: t.muted,
        placeholder: t.faint,
        value: t.text,
        selection: t.accent_soft.scale_alpha(2.0),
    }
}

/// Thin scrollbars that stay out of the way.
pub fn scrollbars(theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let t = tokens(theme);
    let mut style = scrollable::default(theme, status);
    let (hovered, dragged) = match status {
        scrollable::Status::Hovered {
            is_vertical_scrollbar_hovered,
            ..
        } => (is_vertical_scrollbar_hovered, false),
        scrollable::Status::Dragged {
            is_vertical_scrollbar_dragged,
            ..
        } => (false, is_vertical_scrollbar_dragged),
        scrollable::Status::Active { .. } => (false, false),
    };
    let scroller = if dragged || hovered { t.muted } else { t.faint };
    for rail in [&mut style.vertical_rail, &mut style.horizontal_rail] {
        rail.background = None;
        rail.border = rounded(radius::PILL);
        rail.scroller.background = Background::Color(with_alpha(scroller, 0.6));
        rail.scroller.border = rounded(radius::PILL);
    }
    style
}

/// How far along some work is.
pub fn progress(theme: &Theme) -> progress_bar::Style {
    let t = tokens(theme);
    progress_bar::Style {
        background: Background::Color(t.sunken),
        bar: Background::Color(t.accent),
        border: rounded(radius::PILL),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_on_the_accent_reads_on_light_and_dark_accents() {
        assert_eq!(on(color!(0x3584e4)), Color::WHITE);
        assert_ne!(on(color!(0xf6d32d)), Color::WHITE, "yellow takes dark text");
    }

    #[test]
    fn accent_text_reads_on_both_canvases_for_any_accent() {
        for accent in [
            color!(0x3584e4),
            color!(0xf6d32d),
            color!(0x2190a4),
            color!(0x0078d4),
            color!(0x1c1c1c),
            Color::WHITE,
        ] {
            for dark in [false, true] {
                let tokens = Tokens::new(dark, accent);
                assert!(
                    contrast(tokens.accent_text, tokens.canvas) >= 4.5,
                    "{accent:?} dark={dark}"
                );
                assert!(
                    contrast(tokens.on_accent, tokens.accent) >= 3.0,
                    "{accent:?}"
                );
            }
        }
    }

    #[test]
    fn the_theme_carries_its_accent() {
        let accent = color!(0x9141ac);
        assert_eq!(tokens(&theme(Mode::Dark, Some(accent))).accent, accent);
        assert_eq!(tokens(&theme(Mode::Light, None)).accent, DEFAULT_ACCENT);
        assert!(!theme(Mode::Light, None).extended_palette().is_dark);
    }
}
