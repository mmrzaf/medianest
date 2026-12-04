//! The sections of a library and the pages they push.

pub mod activity;
pub mod folders;
pub mod health;
pub mod places;
pub mod review;
pub mod river;
pub mod similar;
pub mod tags;
pub mod timeline;

use medianest_service::Event;

use crate::context::Destination;

/// A page of a library, such as Home, the Gallery or Tags.
pub trait Section {
    fn widget(&self) -> gtk::Widget;

    /// The section became visible.
    fn shown(&self) {}

    /// Something changed in the library.
    fn event(&self, _event: &Event, _visible: bool) {}

    /// Start searching for `text`.
    fn search(&self, _text: &str) {}

    /// A window shortcut such as `select-all` or `zoom-in`.
    fn command(&self, _name: &str) {}

    /// Show something this section holds, such as a moment.
    fn open(&self, _destination: &Destination) {}
}
