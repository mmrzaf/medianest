//! Tags: every name on your photos, chosen by you or found by MediaNest.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::gdk;
use medianest_service::Event;
use medianest_service::catalog::{Tag, View};
use medianest_service::core::TagId;
use medianest_service::core::query::Query;

use super::Section;
use super::timeline::{TimelineKind, TimelineOptions, TimelinePage};
use crate::context::Ctx;
use crate::frame;
use crate::i18n::{tr, trf};
use crate::textures;
use crate::tile::{self, Tile};
use crate::util::{self, Debounce};

const CARD_WIDTH: i32 = 240;
const CARD_HEIGHT: i32 = 170;
/// Past this many tags the page offers a filter.
const FILTER_FROM: usize = 12;

/// A tag with the picture that stands for it.
struct Entry {
    tag: Tag,
    cover: Option<gdk::Texture>,
}

pub struct TagsPage {
    this: std::rc::Weak<Self>,
    ctx: Rc<Ctx>,
    nav: adw::NavigationView,
    flow: gtk::FlowBox,
    filter: gtk::SearchEntry,
    stack: gtk::Stack,
    entries: RefCell<Vec<Entry>>,
    stale: Cell<bool>,
    debounce: Debounce,
}

impl TagsPage {
    pub fn new(ctx: Rc<Ctx>) -> Rc<Self> {
        let add = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .action_name("tags.new")
            .tooltip_text(tr("New Tag"))
            .build();
        let header = frame::header(&tr("Tags"));
        header.pack_end(&add);

        let filter = gtk::SearchEntry::builder()
            .placeholder_text(tr("Filter tags"))
            .visible(false)
            .build();
        let flow = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(true)
            .column_spacing(tile::GAP.unsigned_abs())
            .row_spacing(tile::GAP.unsigned_abs())
            .min_children_per_line(1)
            .max_children_per_line(12)
            .valign(gtk::Align::Start)
            .build();
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .build();
        content.append(&filter);
        content.append(&flow);
        let scroller = frame::scrolled(&content, frame::CARDS_WIDTH);
        let empty = frame::status(
            "mn-tag-symbolic",
            &tr("No Tags"),
            &tr(
                "Select photos and press T to tag them. Once a recognition model is installed, \
                 MediaNest also tags every photo by what it shows.",
            ),
        );
        let stack = gtk::Stack::new();
        stack.add_named(&scroller, Some("tags"));
        stack.add_named(&empty, Some("empty"));

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&stack));
        let nav = adw::NavigationView::new();
        nav.add(
            &adw::NavigationPage::builder()
                .title(tr("Tags"))
                .tag("tags")
                .child(&toolbar)
                .build(),
        );

        let this = Rc::new_cyclic(|weak| Self {
            this: weak.clone(),
            ctx,
            nav,
            flow,
            filter,
            stack,
            entries: RefCell::default(),
            stale: Cell::new(true),
            debounce: Debounce::new(300),
        });
        this.install_actions();
        let weak = this.this.clone();
        this.filter.connect_search_changed(move |_| {
            if let Some(this) = weak.upgrade() {
                this.render();
            }
        });
        this
    }

    fn install_actions(&self) {
        let group = gtk::gio::SimpleActionGroup::new();
        let new = gtk::gio::SimpleAction::new("new", None);
        let weak = self.this.clone();
        new.connect_activate(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.create();
            }
        });
        group.add_action(&new);
        self.nav.insert_action_group("tags", Some(&group));
    }

    /// Asks for a tag that MediaNest looks for in photos.
    fn create(&self) {
        let ctx = Rc::clone(&self.ctx);
        let weak = self.this.clone();
        tag_form(&self.ctx, None, move |form| {
            let ctx = Rc::clone(&ctx);
            let weak = weak.clone();
            util::spawn(async move {
                let result = ctx
                    .call(move |library| {
                        library.add_recognized_tag(&form.name, &form.phrases)?;
                        library.read(|db| db.tag_by_name(&form.name))
                    })
                    .await;
                match result {
                    Ok(Some(_)) => {
                        if let Some(this) = weak.upgrade() {
                            this.reload();
                        }
                    }
                    Ok(None) => {}
                    Err(error) => ctx.error(&tr("Could not add the tag"), &error),
                }
            });
        });
    }

    fn reload(&self) {
        self.stale.set(false);
        let ctx = Rc::clone(&self.ctx);
        let weak = self.this.clone();
        util::spawn(async move {
            let found = ctx
                .call(|library| {
                    let mut tags = library.read(|db| db.tags())?;
                    tags.sort_by(|a, b| {
                        b.count
                            .cmp(&a.count)
                            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                    });
                    let mut result = Vec::with_capacity(tags.len());
                    for tag in tags {
                        let pixels = if tag.count > 0 {
                            library
                                .tag_cover(&tag)?
                                .and_then(|id| library.read(|db| db.asset(id)).ok())
                                .and_then(|asset| {
                                    textures::decode_jpeg(&library.thumbnail_path(asset.uuid)).ok()
                                })
                        } else {
                            None
                        };
                        result.push((tag, pixels));
                    }
                    Ok(result)
                })
                .await;
            let Some(this) = weak.upgrade() else { return };
            match found {
                Ok(found) => {
                    *this.entries.borrow_mut() = found
                        .into_iter()
                        .map(|(tag, pixels)| Entry {
                            tag,
                            cover: pixels.map(textures::Pixels::texture),
                        })
                        .collect();
                    this.render();
                }
                Err(error) => this.ctx.error(&tr("Could not load tags"), &error),
            }
        });
    }

    /// Shows the cards of the tags the filter lets through.
    fn render(&self) {
        let entries = self.entries.borrow();
        self.flow.remove_all();
        self.stack
            .set_visible_child_name(if entries.is_empty() { "empty" } else { "tags" });
        self.filter.set_visible(entries.len() > FILTER_FROM);
        let needle = self.filter.text().to_lowercase();
        for entry in entries
            .iter()
            .filter(|entry| needle.is_empty() || entry.tag.name.to_lowercase().contains(&needle))
        {
            self.flow.append(&self.card(entry));
        }
    }

    fn card(&self, entry: &Entry) -> gtk::Widget {
        let tag = &entry.tag;
        let subtitle = if tag.count == 0 {
            tr("No photos yet")
        } else {
            util::items(tag.count)
        };
        let button = Tile {
            textures: entry.cover.as_slice(),
            title: &tag.name,
            subtitle: &subtitle,
            height: CARD_HEIGHT,
            placeholder_icon: Some("mn-tag-symbolic"),
            badge: tag.is_recognized().then(|| {
                (
                    "edit-find-symbolic",
                    tr("MediaNest finds this in your photos"),
                )
            }),
            small: false,
        }
        .build();
        let weak = self.this.clone();
        let tag = tag.clone();
        button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.open(&tag);
            }
        });
        // A card is as wide as it is told, whatever size its picture has.
        adw::Clamp::builder()
            .maximum_size(CARD_WIDTH)
            .child(&button)
            .build()
            .upcast()
    }

    fn open(&self, tag: &Tag) {
        let query = format!("tag:\"{}\"", tag.name.replace('"', ""));
        let page = TimelinePage::new(
            Rc::clone(&self.ctx),
            TimelineOptions {
                title: tag.name.clone(),
                view: View::library().with_query(Query::parse(&query)),
                kind: TimelineKind::Tag(tag.id),
                searchable: false,
                empty_icon: "mn-tag-symbolic",
                empty_title: tr("Nothing Tagged"),
                empty_description: tr("Select photos anywhere and press T to give them this tag."),
            },
        );
        page.add_header_widget(&self.tag_menu(tag, &page));
        self.nav.push(&page.navigation_page());
    }

    /// The menu of a tag's page: rename it, change what MediaNest looks for,
    /// merge it into another tag or delete it.
    fn tag_menu(&self, tag: &Tag, page: &Rc<TimelinePage>) -> gtk::MenuButton {
        let menu = gtk::gio::Menu::new();
        menu.append(Some(&tr("_Edit…")), Some("tag.edit"));
        menu.append(Some(&tr("_Merge Into…")), Some("tag.merge"));
        let danger = gtk::gio::Menu::new();
        danger.append(Some(&tr("_Delete Tag…")), Some("tag.delete"));
        menu.append_section(None, &danger);
        let button = gtk::MenuButton::builder()
            .icon_name("document-edit-symbolic")
            .menu_model(&menu)
            .tooltip_text(tr("Tag"))
            .build();

        let group = gtk::gio::SimpleActionGroup::new();
        let current = Rc::new(RefCell::new(tag.clone()));

        let edit = gtk::gio::SimpleAction::new("edit", None);
        let (ctx, current_edit, page_ref) = (
            Rc::clone(&self.ctx),
            Rc::clone(&current),
            Rc::downgrade(page),
        );
        edit.connect_activate(move |_, _| {
            let snapshot = current_edit.borrow().clone();
            let (ctx2, current, page_ref) =
                (Rc::clone(&ctx), Rc::clone(&current_edit), page_ref.clone());
            tag_form(&ctx, Some(&snapshot), move |form| {
                let (ctx, current, page_ref) =
                    (Rc::clone(&ctx2), Rc::clone(&current), page_ref.clone());
                let id = snapshot.id;
                util::spawn(async move {
                    let (name, recognized, phrases) =
                        (form.name.clone(), form.recognized, form.phrases.clone());
                    match ctx
                        .call(move |library| {
                            library.edit_tag(id, &name, recognized, &phrases)?;
                            library.read(|db| db.tags())
                        })
                        .await
                    {
                        Ok(tags) => {
                            if let Some(tag) = tags
                                .into_iter()
                                .find(|tag| tag.name.eq_ignore_ascii_case(&form.name))
                            {
                                if let Some(page) = page_ref.upgrade() {
                                    page.set_title(&tag.name);
                                    page.set_view(View::library().with_query(Query::parse(
                                        &format!("tag:\"{}\"", tag.name.replace('"', "")),
                                    )));
                                }
                                *current.borrow_mut() = tag;
                            }
                        }
                        Err(error) => ctx.error(&tr("Could not change the tag"), &error),
                    }
                });
            });
        });
        group.add_action(&edit);

        let merge = gtk::gio::SimpleAction::new("merge", None);
        let (ctx, current_merge, nav) =
            (Rc::clone(&self.ctx), Rc::clone(&current), self.nav.clone());
        merge.connect_activate(move |_, _| {
            let snapshot = current_merge.borrow().clone();
            let (ctx2, nav) = (Rc::clone(&ctx), nav.clone());
            util::spawn(async move {
                let Ok(all) = ctx2.call(|library| library.read(|db| db.tags())).await else {
                    return;
                };
                merge_dialog(&ctx2, &snapshot, all, move || {
                    nav.pop();
                });
            });
        });
        group.add_action(&merge);

        let delete = gtk::gio::SimpleAction::new("delete", None);
        let (ctx, current_delete, nav) =
            (Rc::clone(&self.ctx), Rc::clone(&current), self.nav.clone());
        delete.connect_activate(move |_, _| {
            let tag = current_delete.borrow().clone();
            let (ctx2, nav) = (Rc::clone(&ctx), nav.clone());
            ctx.confirm(
                &trf("Delete the Tag “{}”?", &[&tag.name]),
                &tr("The tag is removed from every photo. The photos stay in your library."),
                &tr("_Delete"),
                true,
                move || {
                    let ctx = ctx2;
                    nav.pop();
                    util::spawn(async move {
                        if let Err(error) =
                            ctx.call(move |library| library.delete_tag(tag.id)).await
                        {
                            ctx.error(&tr("Could not delete the tag"), &error);
                        }
                    });
                },
            );
        });
        group.add_action(&delete);
        page.root().insert_action_group("tag", Some(&group));
        button
    }
}

/// What the form asks for.
struct TagFormResult {
    name: String,
    /// MediaNest looks for the tag in photos.
    recognized: bool,
    /// What the tag looks like; empty means "a photo of" its name.
    phrases: Vec<String>,
}

/// Asks for a tag's name and whether MediaNest should find it in photos, and
/// what it looks like. Without a tag it makes a new one that is found.
fn tag_form(ctx: &Rc<Ctx>, tag: Option<&Tag>, done: impl Fn(TagFormResult) + 'static) {
    let editing = tag.is_some();
    let dialog = adw::AlertDialog::new(
        Some(&if editing {
            tr("Edit Tag")
        } else {
            tr("New Tag")
        }),
        Some(&tr(
            "MediaNest can look for a tag in every photo, on this computer, and add it where it \
             finds it. Mark photos in their information to teach it what the tag looks like.",
        )),
    );
    let name = adw::EntryRow::builder()
        .title(tr("Name"))
        .text(tag.map(|tag| tag.name.as_str()).unwrap_or_default())
        .activates_default(true)
        .build();
    let find = adw::SwitchRow::builder()
        .title(tr("Find in Photos"))
        .active(tag.is_none_or(Tag::is_recognized))
        .build();
    let phrases = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(10)
        .bottom_margin(10)
        .left_margin(12)
        .right_margin(12)
        .height_request(90)
        .css_classes(["card"])
        .build();
    if let Some(tag) = tag {
        phrases.buffer().set_text(&tag.phrases.join("\n"));
    }
    let described = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .build();
    described.append(
        &gtk::Label::builder()
            .label(tr(
                "What it looks like, one phrase per line, such as “a photo of a red car”",
            ))
            .xalign(0.0)
            .wrap(true)
            .css_classes(["caption", "dim-label"])
            .build(),
    );
    described.append(&phrases);
    find.bind_property("active", &described, "visible")
        .sync_create()
        .build();
    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    list.append(&name);
    list.append(&find);
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .build();
    content.append(&list);
    content.append(&described);
    dialog.set_extra_child(Some(&content));
    dialog.add_responses(&[
        ("cancel", &tr("_Cancel")),
        ("ok", &if editing { tr("_Save") } else { tr("_Add") }),
    ]);
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("ok"));
    dialog.set_close_response("cancel");
    let validate = {
        let (dialog, name) = (dialog.clone(), name.clone());
        move || dialog.set_response_enabled("ok", !name.text().trim().is_empty())
    };
    validate();
    name.connect_changed(move |_| validate());
    dialog.connect_response(None, move |_, response| {
        if response != "ok" {
            return;
        }
        let buffer = phrases.buffer();
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
        done(TagFormResult {
            name: name.text().trim().to_owned(),
            recognized: find.is_active(),
            phrases: text
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect(),
        });
    });
    dialog.present(Some(&ctx.window));
}

/// Asks which tag to merge `tag` into.
fn merge_dialog(ctx: &Rc<Ctx>, tag: &Tag, all: Vec<Tag>, merged: impl Fn() + 'static) {
    let others: Vec<Tag> = all.into_iter().filter(|other| other.id != tag.id).collect();
    if others.is_empty() {
        ctx.toast(&tr("There is no other tag to merge into"));
        return;
    }
    let dialog = adw::AlertDialog::new(
        Some(&trf("Merge “{}” Into…", &[&tag.name])),
        Some(&tr("Photos keep the other tag; this one is removed.")),
    );
    let names: Vec<&str> = others.iter().map(|other| other.name.as_str()).collect();
    let combo = adw::ComboRow::builder()
        .title(tr("Tag"))
        .model(&gtk::StringList::new(&names))
        .enable_search(true)
        .build();
    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).build();
    list.append(&combo);
    dialog.set_extra_child(Some(&list));
    dialog.add_responses(&[("cancel", &tr("_Cancel")), ("merge", &tr("_Merge"))]);
    dialog.set_response_appearance("merge", adw::ResponseAppearance::Suggested);
    let (ctx2, from) = (Rc::clone(ctx), tag.id);
    dialog.connect_response(Some("merge"), move |_, _| {
        let Some(into) = others.get(combo.selected() as usize).map(|other| other.id) else {
            return;
        };
        merged();
        merge(&ctx2, from, into);
    });
    dialog.present(Some(&ctx.window));
}

fn merge(ctx: &Rc<Ctx>, from: TagId, into: TagId) {
    let ctx = Rc::clone(ctx);
    util::spawn(async move {
        if let Err(error) = ctx
            .call(move |library| library.merge_tags(from, into))
            .await
        {
            ctx.error(&tr("Could not merge the tags"), &error);
        }
    });
}

impl Section for TagsPage {
    fn widget(&self) -> gtk::Widget {
        self.nav.clone().upcast()
    }

    fn shown(&self) {
        if self.stale.get() {
            self.reload();
        }
    }

    fn event(&self, event: &Event, visible: bool) {
        if matches!(event, Event::TagsChanged | Event::ContentChanged) {
            self.stale.set(true);
            if visible {
                let weak = self.this.clone();
                self.debounce.call(move || {
                    if let Some(this) = weak.upgrade() {
                        this.reload();
                    }
                });
            }
        }
    }
}
