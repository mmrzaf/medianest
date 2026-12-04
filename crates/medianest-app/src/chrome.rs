//! The window furniture of the front page: the import button and the main
//! menu, which also reaches the pages that have no button of their own.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::i18n::tr;

pub struct Chrome {
    menu: gio::Menu,
    places: gio::Menu,
    menu_buttons: RefCell<Vec<glib::WeakRef<gtk::MenuButton>>>,
    attention: Cell<bool>,
}

impl Chrome {
    pub fn new() -> Rc<Self> {
        let places = gio::Menu::new();
        let menu = gio::Menu::new();
        menu.append_section(Some(&tr("Library")), &places);
        let import = gio::Menu::new();
        import.append(Some(&tr("_Import…")), Some("win.import"));
        import.append(Some(&tr("_Add Folder…")), Some("win.add-folder"));
        menu.append_section(None, &import);
        let files = gio::Menu::new();
        files.append(Some(&tr("_New Library…")), Some("win.new-library"));
        files.append(Some(&tr("_Open Library…")), Some("win.open-library"));
        files.append(Some(&tr("_Close Library")), Some("win.close-library"));
        menu.append_section(None, &files);
        let app = gio::Menu::new();
        app.append(Some(&tr("_Preferences")), Some("win.preferences"));
        app.append(Some(&tr("_Keyboard Shortcuts")), Some("app.shortcuts"));
        app.append(Some(&tr("_About MediaNest")), Some("app.about"));
        menu.append_section(None, &app);

        let this = Rc::new(Self {
            menu,
            places,
            menu_buttons: RefCell::default(),
            attention: Cell::new(false),
        });
        this.set_counts(0, 0);
        this
    }

    /// Puts the import button and the main menu in `header`.
    pub fn dress(&self, header: &adw::HeaderBar) {
        let import = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .action_name("win.import")
            .tooltip_text(tr("Import Photos and Videos"))
            .build();
        header.pack_start(&import);
        let menu = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&self.menu)
            .primary(true)
            .tooltip_text(tr("Main Menu"))
            .build();
        menu.set_css_classes(if self.attention.get() {
            &["needs-attention"]
        } else {
            &[]
        });
        header.pack_end(&menu);

        self.menu_buttons.borrow_mut().push(menu.downgrade());
    }

    /// Leaves a secondary page for the front page.
    pub fn back_button() -> gtk::Button {
        gtk::Button::builder()
            .icon_name("go-previous-symbolic")
            .action_name("win.go-back")
            .tooltip_text(tr("Back"))
            .build()
    }

    /// Lists the pages the menu reaches, with how many items need a look.
    pub fn set_counts(&self, review: u64, trashed: u64) {
        self.places.remove_all();
        let with_count = |title: String, count: u64| {
            if count > 0 {
                format!("{title} · {}", crate::util::number(count))
            } else {
                title
            }
        };
        self.places.append(Some(&tr("_Tags")), Some("win.go-tags"));
        self.places
            .append(Some(&tr("_Folders")), Some("win.go-folders"));
        self.places.append(
            Some(&with_count(tr("_Review"), review)),
            Some("win.go-review"),
        );
        self.places.append(
            Some(&with_count(tr("T_rash"), trashed)),
            Some("win.go-trash"),
        );
        self.places
            .append(Some(&tr("Library _Health")), Some("win.go-health"));

        let attention = review > 0;
        self.attention.set(attention);
        self.menu_buttons
            .borrow_mut()
            .retain(|button| button.upgrade().is_some());
        for button in self
            .menu_buttons
            .borrow()
            .iter()
            .filter_map(|b| b.upgrade())
        {
            if attention {
                button.add_css_class("needs-attention");
            } else {
                button.remove_css_class("needs-attention");
            }
        }
    }
}
