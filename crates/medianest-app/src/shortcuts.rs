//! Keyboard shortcuts: one table that both the key handlers and the
//! Keyboard Shortcuts dialog read, so the list never disagrees with what
//! the keys do.

use iced::keyboard::{Key, Modifiers, key::Named};

/// Something a shortcut does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    // General
    Import,
    Search,
    OpenLibrary,
    Undo,
    Preferences,
    Shortcuts,
    CloseWindow,
    Quit,
    // Navigation
    Home,
    Back,
    Gallery,
    Places,
    Tags,
    // Photos, in a grid. The grid itself answers the keys of the first
    // few; they are listed so they can be learned.
    Open,
    Select,
    SelectAll,
    SelectNone,
    ExtendSelection,
    StopSelecting,
    ZoomIn,
    ZoomOut,
    Favorite,
    AddTag,
    Rate(u8),
    ChangeDate,
    RotateRight,
    RotateLeft,
    Hide,
    Export,
    Copy,
    Trash,
    Info,
    // Viewer
    Previous,
    Next,
    PictureZoomIn,
    PictureZoomOut,
    BestFit,
    OriginalSize,
    PlayPause,
    Fullscreen,
    Slideshow,
    Close,
}

/// Where a shortcut works.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Everywhere in an open library.
    General,
    Navigation,
    /// On a page of photos.
    Photos,
    Viewer,
}

impl Scope {
    pub const ALL: [Self; 4] = [Self::General, Self::Navigation, Self::Photos, Self::Viewer];

    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Navigation => "Navigation",
            Self::Photos => "Photos",
            Self::Viewer => "Viewer",
        }
    }
}

/// A key with the modifiers it needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Chord {
    ctrl: bool,
    shift: bool,
    alt: bool,
    key: Pressed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pressed {
    Char(&'static str),
    Named(Named),
}

const fn key(key: &'static str) -> Chord {
    Chord {
        ctrl: false,
        shift: false,
        alt: false,
        key: Pressed::Char(key),
    }
}

const fn named(key: Named) -> Chord {
    Chord {
        ctrl: false,
        shift: false,
        alt: false,
        key: Pressed::Named(key),
    }
}

const fn ctrl(chord: Chord) -> Chord {
    Chord {
        ctrl: true,
        ..chord
    }
}

const fn shift(chord: Chord) -> Chord {
    Chord {
        shift: true,
        ..chord
    }
}

const fn alt(chord: Chord) -> Chord {
    Chord { alt: true, ..chord }
}

/// One line of the table.
#[derive(Debug)]
pub struct Binding {
    pub shortcut: Shortcut,
    pub scope: Scope,
    /// What it does, for the dialog.
    pub description: &'static str,
    chords: &'static [Chord],
    /// Written out for the dialog when the chords do not say it well.
    label: Option<&'static str>,
}

const fn bind(
    shortcut: Shortcut,
    scope: Scope,
    description: &'static str,
    chords: &'static [Chord],
) -> Binding {
    Binding {
        shortcut,
        scope,
        description,
        chords,
        label: None,
    }
}

const fn listed(
    shortcut: Shortcut,
    scope: Scope,
    description: &'static str,
    label: &'static str,
) -> Binding {
    Binding {
        shortcut,
        scope,
        description,
        chords: &[],
        label: Some(label),
    }
}

use Scope::{General, Navigation, Photos, Viewer};

/// Every shortcut, in the order the dialog lists them.
pub const TABLE: &[Binding] = &[
    bind(Shortcut::Import, General, "Import", &[ctrl(key("i"))]),
    bind(Shortcut::Search, General, "Search", &[ctrl(key("f"))]),
    bind(
        Shortcut::OpenLibrary,
        General,
        "Open a library",
        &[ctrl(key("o"))],
    ),
    bind(Shortcut::Undo, General, "Undo", &[ctrl(key("z"))]),
    bind(
        Shortcut::Preferences,
        General,
        "Preferences",
        &[ctrl(key(","))],
    ),
    bind(
        Shortcut::Shortcuts,
        General,
        "Keyboard shortcuts",
        &[ctrl(key("?")), ctrl(shift(key("?"))), ctrl(shift(key("/")))],
    ),
    bind(
        Shortcut::CloseWindow,
        General,
        "Close the window",
        &[ctrl(key("w"))],
    ),
    bind(Shortcut::Quit, General, "Quit", &[ctrl(key("q"))]),
    bind(
        Shortcut::Home,
        Navigation,
        "Home",
        &[alt(named(Named::Home))],
    ),
    bind(
        Shortcut::Back,
        Navigation,
        "Back",
        &[alt(named(Named::ArrowLeft))],
    ),
    bind(Shortcut::Gallery, Navigation, "Gallery", &[ctrl(key("g"))]),
    bind(Shortcut::Places, Navigation, "Places", &[alt(key("1"))]),
    bind(Shortcut::Tags, Navigation, "Tags", &[alt(key("2"))]),
    listed(Shortcut::Open, Photos, "Open", "Enter"),
    listed(Shortcut::Select, Photos, "Select or deselect", "Space"),
    listed(Shortcut::SelectAll, Photos, "Select all", "Ctrl+A"),
    bind(
        Shortcut::SelectNone,
        Photos,
        "Select none",
        &[ctrl(shift(key("a"))), ctrl(shift(key("A")))],
    ),
    listed(
        Shortcut::ExtendSelection,
        Photos,
        "Extend the selection",
        "Shift+Arrows",
    ),
    listed(Shortcut::StopSelecting, Photos, "Stop selecting", "Esc"),
    listed(Shortcut::ZoomIn, Photos, "Larger tiles", "Ctrl+Plus"),
    listed(Shortcut::ZoomOut, Photos, "Smaller tiles", "Ctrl+Minus"),
    bind(Shortcut::Favorite, Photos, "Favorite", &[key("f")]),
    bind(Shortcut::AddTag, Photos, "Add a tag", &[key("t")]),
    Binding {
        shortcut: Shortcut::Rate(0),
        scope: Photos,
        description: "Rating",
        chords: &[],
        label: Some("0 – 5"),
    },
    bind(
        Shortcut::ChangeDate,
        Photos,
        "Change the date",
        &[ctrl(key("d"))],
    ),
    bind(
        Shortcut::RotateRight,
        Photos,
        "Rotate clockwise",
        &[ctrl(key("r"))],
    ),
    bind(
        Shortcut::RotateLeft,
        Photos,
        "Rotate counterclockwise",
        &[ctrl(shift(key("r"))), ctrl(shift(key("R")))],
    ),
    bind(Shortcut::Hide, Photos, "Hide", &[ctrl(key("h"))]),
    bind(Shortcut::Export, Photos, "Export", &[ctrl(key("e"))]),
    bind(Shortcut::Copy, Photos, "Copy the files", &[ctrl(key("c"))]),
    listed(Shortcut::Trash, Photos, "Move to the trash", "Delete"),
    bind(
        Shortcut::Info,
        Photos,
        "Show information",
        &[alt(named(Named::Enter))],
    ),
    bind(
        Shortcut::Previous,
        Viewer,
        "Previous",
        &[named(Named::ArrowLeft)],
    ),
    bind(Shortcut::Next, Viewer, "Next", &[named(Named::ArrowRight)]),
    bind(
        Shortcut::PictureZoomIn,
        Viewer,
        "Zoom in",
        &[key("+"), key("="), ctrl(key("+")), ctrl(key("="))],
    ),
    bind(
        Shortcut::PictureZoomOut,
        Viewer,
        "Zoom out",
        &[key("-"), ctrl(key("-"))],
    ),
    bind(Shortcut::BestFit, Viewer, "Best fit", &[ctrl(key("0"))]),
    bind(
        Shortcut::OriginalSize,
        Viewer,
        "Original size",
        &[ctrl(key("1"))],
    ),
    bind(Shortcut::Info, Viewer, "Information", &[key("i")]),
    bind(Shortcut::Favorite, Viewer, "Favorite", &[key("f")]),
    bind(Shortcut::AddTag, Viewer, "Add a tag", &[key("t")]),
    Binding {
        shortcut: Shortcut::Rate(0),
        scope: Viewer,
        description: "Rating",
        chords: &[],
        label: Some("0 – 5"),
    },
    bind(
        Shortcut::ChangeDate,
        Viewer,
        "Change the date",
        &[ctrl(key("d"))],
    ),
    bind(Shortcut::Export, Viewer, "Export", &[ctrl(key("e"))]),
    bind(Shortcut::Copy, Viewer, "Copy the file", &[ctrl(key("c"))]),
    bind(
        Shortcut::PlayPause,
        Viewer,
        "Play or pause",
        &[named(Named::Space), key("k")],
    ),
    bind(
        Shortcut::RotateRight,
        Viewer,
        "Rotate clockwise",
        &[ctrl(key("r"))],
    ),
    bind(
        Shortcut::RotateLeft,
        Viewer,
        "Rotate counterclockwise",
        &[ctrl(shift(key("r"))), ctrl(shift(key("R")))],
    ),
    bind(
        Shortcut::Trash,
        Viewer,
        "Move to the trash",
        &[named(Named::Delete)],
    ),
    bind(
        Shortcut::Fullscreen,
        Viewer,
        "Fullscreen",
        &[named(Named::F11)],
    ),
    bind(
        Shortcut::Slideshow,
        Viewer,
        "Slideshow",
        &[named(Named::F5)],
    ),
    bind(
        Shortcut::Close,
        Viewer,
        "Back to the photos",
        &[named(Named::Escape)],
    ),
];

impl Chord {
    fn matches(&self, key: &Key, modifiers: Modifiers) -> bool {
        if self.ctrl != modifiers.command()
            || self.alt != modifiers.alt()
            || (self.shift != modifiers.shift() && !self.shift_free())
        {
            return false;
        }
        match (self.key, key.as_ref()) {
            (Pressed::Char(want), Key::Character(got)) => want == got,
            (Pressed::Named(want), Key::Named(got)) => want == got,
            _ => false,
        }
    }

    /// Characters typed with Shift on some layouts, such as "?" and "+",
    /// match whether Shift is down or not.
    fn shift_free(&self) -> bool {
        !self.shift && matches!(self.key, Pressed::Char("?" | "+" | "="))
    }

    fn label(&self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".to_owned());
        }
        if self.alt {
            parts.push("Alt".to_owned());
        }
        if self.shift {
            parts.push("Shift".to_owned());
        }
        parts.push(match self.key {
            Pressed::Char(" ") => "Space".to_owned(),
            Pressed::Char(",") => "Comma".to_owned(),
            Pressed::Char("+") => "Plus".to_owned(),
            Pressed::Char("-") => "Minus".to_owned(),
            Pressed::Char(c) => c.to_uppercase(),
            Pressed::Named(Named::ArrowLeft) => "Left".to_owned(),
            Pressed::Named(Named::ArrowRight) => "Right".to_owned(),
            Pressed::Named(Named::Enter) => "Enter".to_owned(),
            Pressed::Named(Named::Escape) => "Esc".to_owned(),
            Pressed::Named(Named::Space) => "Space".to_owned(),
            Pressed::Named(other) => format!("{other:?}"),
        });
        parts.join("+")
    }
}

impl Binding {
    /// The keys, as the dialog shows them.
    #[must_use]
    pub fn keys(&self) -> String {
        if let Some(label) = self.label {
            return label.to_owned();
        }
        // Variants of one chord (with or without Shift) are shown once.
        let mut labels: Vec<String> = Vec::new();
        for chord in self.chords {
            let label = chord.label();
            if !labels
                .iter()
                .any(|known| known.eq_ignore_ascii_case(&label))
                && !(chord.key == Pressed::Char("=") || chord.key == Pressed::Char("/"))
                && !(chord.shift && matches!(chord.key, Pressed::Char("?")))
            {
                labels.push(label);
            }
        }
        labels.join(" or ")
    }
}

/// What the key does in `scope`, if anything.
#[must_use]
pub fn find(scope: Scope, key: &Key, modifiers: Modifiers) -> Option<Shortcut> {
    if matches!(scope, Photos | Viewer)
        && !modifiers.command()
        && !modifiers.alt()
        && let Key::Character(c) = key.as_ref()
        && let Ok(rating) = c.parse::<u8>()
        && rating <= 5
    {
        return Some(Shortcut::Rate(rating));
    }
    TABLE
        .iter()
        .filter(|binding| binding.scope == scope)
        .find(|binding| {
            binding
                .chords
                .iter()
                .any(|chord| chord.matches(key, modifiers))
        })
        .map(|binding| binding.shortcut)
}

/// The keys of a shortcut, for menus: "Ctrl+I".
#[must_use]
pub fn keys_of(shortcut: Shortcut) -> Option<String> {
    TABLE
        .iter()
        .find(|binding| binding.shortcut == shortcut)
        .map(Binding::keys)
}

#[cfg(test)]
mod tests {
    use iced::keyboard::Key;

    use super::*;

    fn char_key(c: &str) -> Key {
        Key::Character(c.into())
    }

    #[test]
    fn keys_find_their_shortcut_in_their_scope_only() {
        assert_eq!(
            find(General, &char_key("i"), Modifiers::CTRL),
            Some(Shortcut::Import)
        );
        assert_eq!(find(General, &char_key("i"), Modifiers::empty()), None);
        assert_eq!(
            find(Viewer, &char_key("i"), Modifiers::empty()),
            Some(Shortcut::Info)
        );
        assert_eq!(
            find(Photos, &char_key("3"), Modifiers::empty()),
            Some(Shortcut::Rate(3))
        );
        assert_eq!(
            find(Photos, &char_key("R"), Modifiers::CTRL | Modifiers::SHIFT),
            Some(Shortcut::RotateLeft)
        );
        assert_eq!(
            find(Photos, &char_key("r"), Modifiers::CTRL),
            Some(Shortcut::RotateRight)
        );
    }

    #[test]
    fn the_viewer_changes_its_photo_with_the_keys_the_grid_uses() {
        for (key, modifiers) in [
            ("t", Modifiers::empty()),
            ("4", Modifiers::empty()),
            ("d", Modifiers::CTRL),
            ("e", Modifiers::CTRL),
        ] {
            assert_eq!(
                find(Viewer, &char_key(key), modifiers),
                find(Photos, &char_key(key), modifiers),
                "{key}"
            );
        }
        assert_eq!(
            find(Viewer, &char_key("1"), Modifiers::CTRL),
            Some(Shortcut::OriginalSize)
        );
    }

    #[test]
    fn shifted_characters_match_with_or_without_shift() {
        assert_eq!(
            find(General, &char_key("?"), Modifiers::CTRL | Modifiers::SHIFT),
            Some(Shortcut::Shortcuts)
        );
        assert_eq!(
            find(Viewer, &char_key("+"), Modifiers::SHIFT),
            Some(Shortcut::PictureZoomIn)
        );
    }

    #[test]
    fn the_dialog_reads_naturally() {
        assert_eq!(keys_of(Shortcut::Import).as_deref(), Some("Ctrl+I"));
        assert_eq!(keys_of(Shortcut::Shortcuts).as_deref(), Some("Ctrl+?"));
        assert_eq!(
            keys_of(Shortcut::Preferences).as_deref(),
            Some("Ctrl+Comma")
        );
        let zoom = TABLE
            .iter()
            .find(|b| b.shortcut == Shortcut::PictureZoomIn)
            .map(Binding::keys);
        assert_eq!(zoom.as_deref(), Some("Plus or Ctrl+Plus"));
        let play = TABLE
            .iter()
            .find(|b| b.shortcut == Shortcut::PlayPause)
            .map(Binding::keys);
        assert_eq!(play.as_deref(), Some("Space or K"));
    }
}
