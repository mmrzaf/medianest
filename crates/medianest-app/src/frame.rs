//! What every page of a library has in common: the header, the width and
//! margins of its content, and its empty state. Pages build on these instead
//! of choosing their own, so that they look and sit alike.

use adw::prelude::*;

use crate::chrome::Chrome;

/// Widest a page of rows and forms grows. It matches `AdwPreferencesPage`, so
/// pages built from either look the same.
pub const LIST_WIDTH: i32 = 600;
/// Widest a page of cards grows.
pub const CARDS_WIDTH: i32 = 1180;
/// Space between the edge of the window and a page's content.
pub const MARGIN: i32 = 18;

/// The header of a page reached from the menu: Back, then the title.
pub fn header(title: &str) -> adw::HeaderBar {
    let header = adw::HeaderBar::builder()
        .title_widget(&adw::WindowTitle::new(title, ""))
        .build();
    header.pack_start(&Chrome::back_button());
    header
}

/// A page's content in a scrolling column no wider than `width`.
pub fn scrolled(content: &impl IsA<gtk::Widget>, width: i32) -> gtk::ScrolledWindow {
    let clamp = adw::Clamp::builder()
        .maximum_size(width)
        .margin_top(MARGIN + 6)
        .margin_bottom(MARGIN + 6)
        .margin_start(MARGIN)
        .margin_end(MARGIN)
        .child(content)
        .build();
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&clamp)
        .build()
}

/// What a page shows when it has nothing to list.
pub fn status(icon: &str, title: &str, description: &str) -> adw::StatusPage {
    adw::StatusPage::builder()
        .icon_name(icon)
        .title(title)
        .description(description)
        .vexpand(true)
        .build()
}
