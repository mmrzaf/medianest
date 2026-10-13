//! Labels in the preferences: the recognition model, and the labels it looks
//! for with the phrases that describe them.

use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use medianest_service::VisionStatus;
use medianest_service::catalog::Label;

use crate::context::Ctx;
use crate::i18n::{tr, trf, trn};
use crate::util;

/// The "Labels" group of the library preferences.
pub fn group(ctx: &Rc<Ctx>, dialog: &adw::PreferencesDialog) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(tr("Labels"))
        .description(tr(
            "A recognition model on this computer finds what photos show. Nothing is sent anywhere.",
        ))
        .build();
    let model = adw::ActionRow::builder()
        .title(tr("Recognition Model"))
        .build();
    let choose = gtk::Button::builder()
        .label(tr("_Choose Folder…"))
        .use_underline(true)
        .valign(gtk::Align::Center)
        .tooltip_text(tr(
            "A folder with config.json, model.safetensors and spiece.model",
        ))
        .build();
    model.add_suffix(&choose);
    let labels = adw::ActionRow::builder()
        .title(tr("Labels"))
        .activatable(true)
        .build();
    labels.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    group.add(&model);
    group.add(&labels);

    let refresh: Rc<dyn Fn()> = {
        let ctx = Rc::clone(ctx);
        // Weak: the rows hold this through their handlers.
        let (model, labels) = (model.downgrade(), labels.downgrade());
        Rc::new(move || {
            let ctx = Rc::clone(&ctx);
            let (model, labels) = (model.clone(), labels.clone());
            util::spawn(async move {
                let found = ctx
                    .call(|library| Ok((library.vision_status()?, library.labels()?.len())))
                    .await;
                let (Some(model), Some(labels)) = (model.upgrade(), labels.upgrade()) else {
                    return;
                };
                if let Ok((status, count)) = found {
                    model.set_subtitle(&glib::markup_escape_text(&model_text(&status)));
                    labels.set_subtitle(&trn("{} label", "{} labels", count as u64));
                }
            });
        })
    };
    refresh();

    let weak_dialog = dialog.downgrade();
    let ctx_choose = Rc::clone(ctx);
    let refreshing = Rc::clone(&refresh);
    let model_row = model.downgrade();
    choose.connect_clicked(move |button| {
        let chooser = gtk::FileDialog::builder()
            .title(tr("Choose the Model Folder"))
            .modal(true)
            .build();
        let ctx = Rc::clone(&ctx_choose);
        let refresh = Rc::clone(&refreshing);
        let (button, row) = (button.clone(), model_row.clone());
        let parent = weak_dialog
            .upgrade()
            .and_then(|dialog| dialog.root())
            .and_downcast::<gtk::Window>();
        chooser.select_folder(parent.as_ref(), gio::Cancellable::NONE, move |chosen| {
            let folder = chosen.ok().and_then(|file| file.path());
            if let (Some(folder), Some(row)) = (folder, row.upgrade()) {
                install(&ctx, folder, &button, &row, refresh);
            }
        });
    });

    let ctx = Rc::clone(ctx);
    let weak_dialog = dialog.downgrade();
    labels.connect_activated(move |_| {
        if let Some(dialog) = weak_dialog.upgrade() {
            dialog.push_subpage(&list_page(&ctx, &dialog, Rc::clone(&refresh)));
        }
    });
    group
}

fn model_text(status: &VisionStatus) -> String {
    match &status.model {
        Some(name) => trf(
            "{} · looked at {} of {} photos",
            &[
                name,
                &util::number(status.seen),
                &util::number(status.pictures),
            ],
        ),
        None => tr("None. Download google/siglip-base-patch16-224 and choose its folder."),
    }
}

fn install(
    ctx: &Rc<Ctx>,
    folder: PathBuf,
    button: &gtk::Button,
    row: &adw::ActionRow,
    refresh: Rc<dyn Fn()>,
) {
    button.set_sensitive(false);
    row.set_subtitle(&tr("Checking the model…"));
    let ctx = Rc::clone(ctx);
    let button = button.clone();
    util::spawn(async move {
        let installed = ctx
            .call(move |library| library.install_model(&folder))
            .await;
        button.set_sensitive(true);
        match installed {
            Ok(name) => ctx.toast(&trf("Installed {}", &[&name])),
            Err(error) => ctx.error(&tr("Could not install the model"), &error),
        }
        refresh();
    });
}

/// The page listing every label, to add, open and change them.
struct LabelList {
    ctx: Rc<Ctx>,
    dialog: glib::WeakRef<adw::PreferencesDialog>,
    list: gtk::ListBox,
    /// Tells the preferences that labels changed.
    changed: Rc<dyn Fn()>,
}

impl LabelList {
    /// Shows the labels again, and tells the preferences.
    fn refresh(self: &Rc<Self>) {
        (self.changed)();
        let this = Rc::clone(self);
        util::spawn(async move {
            let Ok(labels) = this.ctx.call(|library| library.labels()).await else {
                return;
            };
            this.list.remove_all();
            if labels.is_empty() {
                this.list.append(
                    &adw::ActionRow::builder()
                        .title(tr("No labels yet"))
                        .sensitive(false)
                        .build(),
                );
            }
            for label in labels {
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(&label.name))
                    .subtitle(glib::markup_escape_text(&label_text(&label)))
                    .subtitle_lines(1)
                    .activatable(true)
                    .build();
                row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                let weak = Rc::downgrade(&this);
                row.connect_activated(move |_| {
                    let Some(this) = weak.upgrade() else { return };
                    if let Some(dialog) = this.dialog.upgrade() {
                        dialog.push_subpage(&edit_page(&this, &label));
                    }
                });
                this.list.append(&row);
            }
        });
    }

    fn add(self: &Rc<Self>, name: String) {
        let this = Rc::clone(self);
        util::spawn(async move {
            if let Err(error) = this
                .ctx
                .call(move |library| library.add_label(&name, &[]))
                .await
            {
                this.ctx.error(&tr("Could not add the label"), &error);
            }
            this.refresh();
        });
    }

    fn add_suggested(self: &Rc<Self>) {
        let this = Rc::clone(self);
        util::spawn(async move {
            match this
                .ctx
                .call(|library| library.add_suggested_labels())
                .await
            {
                Ok(0) => this.ctx.toast(&tr("Every suggested label is here already")),
                Ok(added) => {
                    this.ctx
                        .toast(&trn("Added {} label", "Added {} labels", added as u64))
                }
                Err(error) => this.ctx.error(&tr("Could not add the labels"), &error),
            }
            this.refresh();
        });
    }

    /// Closes the page of one label and shows the list again.
    fn back(&self) {
        if let Some(dialog) = self.dialog.upgrade() {
            dialog.pop_subpage();
        }
    }
}

fn list_page(
    ctx: &Rc<Ctx>,
    dialog: &adw::PreferencesDialog,
    changed: Rc<dyn Fn()>,
) -> adw::NavigationPage {
    let add = adw::EntryRow::builder()
        .title(tr("New Label"))
        .show_apply_button(true)
        .build();
    let suggested = adw::ButtonRow::builder()
        .title(tr("Add Suggested Labels"))
        .start_icon_name("list-add-symbolic")
        .build();
    let top = adw::PreferencesGroup::builder()
        .description(tr(
            "Mark photos in their information to teach a label what it looks like.",
        ))
        .build();
    top.add(&add);
    top.add(&suggested);
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let all = adw::PreferencesGroup::new();
    all.add(&list);
    let page = adw::PreferencesPage::new();
    page.add(&top);
    page.add(&all);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&page));
    let navigation = adw::NavigationPage::builder()
        .title(tr("Labels"))
        .child(&toolbar)
        .build();

    let this = Rc::new(LabelList {
        ctx: Rc::clone(ctx),
        dialog: dialog.downgrade(),
        list,
        changed,
    });
    this.refresh();
    // The rows of the page keep the list alive as long as the page lives.
    let list = Rc::clone(&this);
    add.connect_apply(move |row| {
        let name = row.text().trim().to_owned();
        if !name.is_empty() {
            row.set_text("");
            list.add(name);
        }
    });
    suggested.connect_activated(move |_| this.add_suggested());
    navigation
}

fn label_text(label: &Label) -> String {
    let mut parts = vec![trn("{} photo", "{} photos", label.count)];
    if label.examples > 0 {
        parts.push(trn("{} marked", "{} marked", label.examples));
    }
    parts.push(label.phrases.join("; "));
    parts.join(" · ")
}

/// One label: its name and phrases, and deleting it.
fn edit_page(list: &Rc<LabelList>, label: &Label) -> adw::NavigationPage {
    let name = adw::EntryRow::builder().title(tr("Name")).build();
    name.set_text(&label.name);
    let names = adw::PreferencesGroup::new();
    names.add(&name);

    let phrases = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(12)
        .bottom_margin(12)
        .left_margin(12)
        .right_margin(12)
        .height_request(120)
        .css_classes(["card"])
        .build();
    phrases.buffer().set_text(&label.phrases.join("\n"));
    let described = adw::PreferencesGroup::builder()
        .title(tr("Phrases"))
        .description(tr(
            "One per line, such as “a photo of a red car”. A photo has the label when it \
             looks like what these describe.",
        ))
        .build();
    described.add(&phrases);

    let remove = gtk::Button::builder()
        .label(tr("_Delete Label"))
        .use_underline(true)
        .halign(gtk::Align::Center)
        .css_classes(["destructive-action", "pill"])
        .build();
    let removing = adw::PreferencesGroup::new();
    removing.add(&remove);

    let page = adw::PreferencesPage::new();
    page.add(&names);
    page.add(&described);
    page.add(&removing);
    let save = gtk::Button::builder()
        .label(tr("_Save"))
        .use_underline(true)
        .css_classes(["suggested-action"])
        .build();
    let header = adw::HeaderBar::new();
    header.pack_end(&save);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&page));
    let navigation = adw::NavigationPage::builder()
        .title(label.name.clone())
        .child(&toolbar)
        .build();

    let id = label.id;
    let this = Rc::clone(list);
    save.connect_clicked(move |_| {
        let this = Rc::clone(&this);
        let new_name = name.text().trim().to_owned();
        let buffer = phrases.buffer();
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
        let lines: Vec<String> = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        util::spawn(async move {
            match this
                .ctx
                .call(move |library| library.edit_label(id, &new_name, &lines))
                .await
            {
                Ok(()) => {
                    this.back();
                    this.refresh();
                }
                Err(error) => this.ctx.error(&tr("Could not change the label"), &error),
            }
        });
    });
    let this = Rc::clone(list);
    let label_name = label.name.clone();
    remove.connect_clicked(move |_| {
        let inner = Rc::clone(&this);
        this.ctx.confirm(
            &trf("Delete “{}”?", &[&label_name]),
            &tr("Photos stay. Marks made for this label are forgotten."),
            &tr("_Delete"),
            true,
            move || {
                let this = inner;
                util::spawn(async move {
                    match this.ctx.call(move |library| library.remove_label(id)).await {
                        Ok(()) => {
                            this.back();
                            this.refresh();
                        }
                        Err(error) => this.ctx.error(&tr("Could not delete the label"), &error),
                    }
                });
            },
        );
    });
    navigation
}
