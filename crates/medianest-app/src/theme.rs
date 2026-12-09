//! MediaNest's look: one calm identity, the same on every system.
//!
//! Colors come in two sets, light and dark, chosen by [`tokens`]. Sizes come
//! from the scales below. Widgets take their look from the style functions
//! here; nothing else in the interface names a color or a radius.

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

/// Text sizes, in logical pixels.
pub mod size {
    pub const CAPTION: f32 = 12.0;
    pub const SMALL: f32 = 13.0;
    pub const BODY: f32 = 14.0;
    pub const LEAD: f32 = 16.0;
    pub const TITLE: f32 = 20.0;
    pub const HEADLINE: f32 = 28.0;
    pub const DISPLAY: f32 = 40.0;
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
    pub const SMALL: f32 = 8.0;
    pub const MEDIUM: f32 = 12.0;
    pub const LARGE: f32 = 18.0;
    pub const XL: f32 = 24.0;
    pub const PILL: f32 = 999.0;
}

/// The colors of one appearance.
#[derive(Clone, Copy, Debug)]
pub struct Tokens {
    /// Behind everything.
    pub canvas: Color,
    /// Cards, panels and dialogs.
    pub surface: Color,
    /// Hovered and secondary surfaces.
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
    pub accent: Color,
    pub on_accent: Color,
    /// A wash of the accent, behind selected things.
    pub accent_soft: Color,
    pub danger: Color,
    pub shadow: Color,
}

pub const LIGHT: Tokens = Tokens {
    canvas: color!(0xf6f4ef),
    surface: color!(0xffffff),
    raised: color!(0xece9e2),
    sunken: color!(0xe6e2d9),
    line: Color::from_rgba(0.0, 0.0, 0.0, 0.08),
    text: color!(0x1e1d1a),
    muted: color!(0x67635b),
    faint: color!(0x99948a),
    accent: color!(0x2d6a5e),
    on_accent: color!(0xffffff),
    accent_soft: Color::from_rgba(0.176, 0.416, 0.369, 0.12),
    danger: color!(0xb3412f),
    shadow: Color::from_rgba(0.08, 0.06, 0.02, 0.16),
};

pub const DARK: Tokens = Tokens {
    canvas: color!(0x141413),
    surface: color!(0x1d1c1a),
    raised: color!(0x2a2926),
    sunken: color!(0x232220),
    line: Color::from_rgba(1.0, 1.0, 1.0, 0.08),
    text: color!(0xedeae3),
    muted: color!(0xa9a499),
    faint: color!(0x75716a),
    accent: color!(0x6cc2ae),
    on_accent: color!(0x0e2620),
    accent_soft: Color::from_rgba(0.424, 0.761, 0.682, 0.16),
    danger: color!(0xe2735f),
    shadow: Color::from_rgba(0.0, 0.0, 0.0, 0.45),
};

/// Over photos and video, whatever the appearance.
pub const SCRIM: Color = Color::from_rgba(0.0, 0.0, 0.0, 0.55);
pub const ON_PHOTO: Color = Color::WHITE;

/// The theme for an appearance.
#[must_use]
pub fn theme(mode: Mode) -> Theme {
    let (name, tokens) = if mode == Mode::Dark {
        ("MediaNest Dark", DARK)
    } else {
        ("MediaNest Light", LIGHT)
    };
    Theme::custom(
        name,
        Palette {
            background: tokens.canvas,
            text: tokens.text,
            primary: tokens.accent,
            success: tokens.accent,
            warning: color!(0xc98a1b),
            danger: tokens.danger,
        },
    )
}

/// The colors of the theme in use.
#[must_use]
pub fn tokens(theme: &Theme) -> &'static Tokens {
    if theme.extended_palette().is_dark {
        &DARK
    } else {
        &LIGHT
    }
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

fn lift(tokens: &Tokens, blur: f32, y: f32) -> Shadow {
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
    button_style(Some(background), t.on_accent, radius::PILL)
}

/// Any other action shown as a button.
pub fn secondary(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    let background = match status {
        button::Status::Hovered => t.sunken,
        button::Status::Pressed => t.line,
        button::Status::Disabled | button::Status::Active => t.raised,
    };
    let text = if status == button::Status::Disabled {
        t.faint
    } else {
        t.text
    };
    button_style(Some(background), text, radius::PILL)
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
    button_style(Some(background), Color::WHITE, radius::PILL)
}

/// A button that is only text or an icon until it is hovered.
pub fn flat(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    match status {
        button::Status::Hovered => button_style(Some(t.raised), t.text, radius::SMALL),
        button::Status::Pressed => button_style(Some(t.sunken), t.text, radius::SMALL),
        button::Status::Disabled => button_style(None, t.faint, radius::SMALL),
        button::Status::Active => button_style(None, t.text, radius::SMALL),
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
    button_style(Some(background), t.accent, radius::PILL)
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

/// A large round button floating over a page.
pub fn dock(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    let background = match status {
        button::Status::Hovered => t.raised,
        button::Status::Pressed => t.sunken,
        button::Status::Disabled | button::Status::Active => t.surface,
    };
    button::Style {
        background: Some(Background::Color(background)),
        text_color: t.text,
        border: Border {
            color: t.line,
            width: 1.0,
            radius: Radius::from(radius::PILL),
        },
        shadow: lift(t, 20.0, 6.0),
        snap: true,
    }
}

/// A row in a list or a menu.
pub fn row(theme: &Theme, status: button::Status) -> button::Style {
    button::Style {
        border: rounded(radius::MEDIUM),
        ..flat(theme, status)
    }
}

/// A tag or other label shown as a pill, not pressable itself.
pub fn chip_box(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(Background::Color(t.raised)),
        text_color: Some(t.text),
        border: Border::default().rounded(radius::PILL),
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
            radius: Radius::from(radius::PILL),
        },
        ..container::Style::default()
    }
}

/// A choice that leads on, set on a soft background.
pub fn choice(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    let background = match status {
        button::Status::Hovered => t.sunken,
        button::Status::Pressed => t.line,
        button::Status::Disabled | button::Status::Active => t.raised,
    };
    button_style(Some(background), t.text, radius::MEDIUM)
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
            button_style(Some(t.text), t.canvas, radius::PILL)
        } else {
            let background = if status == button::Status::Hovered {
                t.sunken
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
        t.accent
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
        t.accent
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
        shadow: lift(t, 28.0, 8.0),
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
        shadow: lift(t, 48.0, 16.0),
        ..floating(theme)
    }
}

/// Dims the window behind a dialog.
pub fn dim(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.4))),
        ..container::Style::default()
    }
}

/// Behind photos and video in the viewer.
pub fn stage(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(Background::Color(if theme.extended_palette().is_dark {
            Color::BLACK
        } else {
            t.canvas
        })),
        text_color: Some(t.text),
        ..container::Style::default()
    }
}

/// A darkened band over a photo, for text on it.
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
            radius: Radius::from(6.0),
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
