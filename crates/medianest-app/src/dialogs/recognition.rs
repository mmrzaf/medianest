//! Recognition: asking once to download the model that tags photos by what
//! they show, downloading it, and its place in the preferences.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib::translate::IntoGlib;
use gtk::{gio, glib};
use medianest_service::VisionStatus;
use medianest_service::vision::{MODEL_FILES, MODEL_REPOSITORY};
use soup::prelude::*;

use crate::context::Ctx;
use crate::i18n::{tr, trf, trn};
use crate::util;

/// Bytes read from the network at a time.
const CHUNK: usize = 256 * 1024;
/// About how much the model weighs, for telling people before they agree.
const MODEL_SIZE: &str = "800 MB";

/// Offers the download of the recognition model once, when the library has
/// none. The answer is remembered, so it is never asked again unasked; the
/// preferences can download it later.
pub fn offer(ctx: &Rc<Ctx>) {
    let wanted = ctx.library.settings().understand_library
        && !ctx.library.has_model()
        && !ctx.config.borrow().model_offered;
    if !wanted {
        return;
    }
    let dialog = adw::AlertDialog::new(
        Some(&tr("Tag Your Photos Automatically?")),
        Some(&trf(
            "MediaNest can tag every photo by what it shows, such as dog, beach or document, so \
             you can find photos by typing a word. This happens on this computer; no photo \
             leaves it.\n\nIt needs a recognition model, about {} from Hugging Face. This is the \
             only download, and it happens once.",
            &[MODEL_SIZE],
        )),
    );
    dialog.add_responses(&[("later", &tr("_Not Now")), ("download", &tr("_Download"))]);
    dialog.set_response_appearance("download", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("download"));
    dialog.set_close_response("later");
    let answer = Rc::clone(ctx);
    dialog.connect_response(None, move |_, response| {
        answer.config.borrow_mut().model_offered = true;
        answer.config_changed();
        if response == "download" {
            download(&answer, || {});
        }
    });
    dialog.present(Some(&ctx.window));
}

/// Downloads the model into a folder, installs it, and calls `done`.
/// Installing starts the tagging of every photo.
pub fn download(ctx: &Rc<Ctx>, done: impl Fn() + 'static) {
    let bar = gtk::ProgressBar::builder().show_text(true).build();
    let dialog = adw::AlertDialog::new(
        Some(&tr("Downloading the Recognition Model")),
        Some(&tr("Photos are tagged as soon as it is ready.")),
    );
    dialog.set_extra_child(Some(&bar));
    dialog.add_response("cancel", &tr("_Cancel"));
    dialog.set_close_response("cancel");
    let cancelled = Rc::new(Cell::new(false));
    let flag = Rc::clone(&cancelled);
    dialog.connect_response(None, move |_, _| flag.set(true));
    dialog.present(Some(&ctx.window));

    let ctx = Rc::clone(ctx);
    util::spawn(async move {
        let folder = staging_folder();
        let fetched = fetch_model(&folder, &bar, &cancelled).await;
        // Cancelling is an answer, not a failure: nothing is said about it.
        let installed = if cancelled.get() {
            None
        } else {
            Some(match fetched {
                Ok(()) => {
                    bar.set_text(Some(&tr("Checking the model…")));
                    bar.pulse();
                    let from = folder.clone();
                    ctx.call(move |library| library.install_model(&from)).await
                }
                Err(reason) => Err(reason),
            })
        };
        if let Err(error) = std::fs::remove_dir_all(&folder) {
            tracing::warn!(%error, folder = %folder.display(), "could not remove the downloaded files");
        }
        dialog.force_close();
        match installed {
            Some(Ok(_)) => {
                ctx.toast(&tr(
                    "Recognition model ready. MediaNest is tagging your photos.",
                ));
            }
            Some(Err(reason)) => ctx.error(&tr("Could not get the recognition model"), &reason),
            None => {}
        }
        done();
    });
}

/// Where the model is downloaded to before it is checked and installed. The
/// folder is named like the model, which becomes the name of its install.
fn staging_folder() -> PathBuf {
    let name = MODEL_REPOSITORY
        .rsplit('/')
        .next()
        .unwrap_or(MODEL_REPOSITORY);
    glib::user_cache_dir()
        .join("medianest")
        .join("downloads")
        .join(name)
}

async fn fetch_model(
    folder: &Path,
    bar: &gtk::ProgressBar,
    cancelled: &Rc<Cell<bool>>,
) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    let session = soup::Session::new();
    for (index, file) in MODEL_FILES.iter().enumerate() {
        let url = format!("https://huggingface.co/{MODEL_REPOSITORY}/resolve/main/{file}");
        let step = (index, MODEL_FILES.len());
        fetch(&session, &url, &folder.join(file), bar, cancelled, step).await?;
        if cancelled.get() {
            return Ok(());
        }
    }
    Ok(())
}

/// Saves `url` to `target`, showing how far along the whole download is:
/// `step` is the file's place among the files.
async fn fetch(
    session: &soup::Session,
    url: &str,
    target: &Path,
    bar: &gtk::ProgressBar,
    cancelled: &Rc<Cell<bool>>,
    step: (usize, usize),
) -> Result<(), String> {
    let message = soup::Message::new("GET", url).map_err(|error| error.to_string())?;
    let input = session
        .send_future(&message, glib::Priority::DEFAULT)
        .await
        .map_err(|error| error.to_string())?;
    if message.status() != soup::Status::Ok {
        return Err(format!(
            "{} ({})",
            message.reason_phrase().unwrap_or_default(),
            message.status().into_glib()
        ));
    }
    let total =
        u64::try_from(message.response_headers().map_or(0, |h| h.content_length())).unwrap_or(0);
    let output = gio::File::for_path(target)
        .replace_future(
            None,
            false,
            gio::FileCreateFlags::NONE,
            glib::Priority::DEFAULT,
        )
        .await
        .map_err(|error| error.to_string())?;
    let mut received = 0u64;
    loop {
        if cancelled.get() {
            return Ok(());
        }
        let bytes = input
            .read_bytes_future(CHUNK, glib::Priority::DEFAULT)
            .await
            .map_err(|error| error.to_string())?;
        if bytes.is_empty() {
            break;
        }
        received += bytes.len() as u64;
        output
            .write_all_future(bytes.to_vec(), glib::Priority::DEFAULT)
            .await
            .map_err(|(_, error)| error.to_string())?;
        #[allow(clippy::cast_precision_loss)]
        let within = if total > 0 {
            received as f64 / total as f64
        } else {
            0.0
        };
        #[allow(clippy::cast_precision_loss)]
        bar.set_fraction((step.0 as f64 + within) / step.1 as f64);
        bar.set_text(Some(&format!(
            "{} / {}",
            util::bytes(received),
            util::bytes(total.max(received))
        )));
    }
    output
        .close_future(glib::Priority::DEFAULT)
        .await
        .map_err(|error| error.to_string())
}

/// The "Recognition" group of the library preferences.
pub fn group(ctx: &Rc<Ctx>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(tr("Recognition"))
        .description(tr(
            "A recognition model on this computer tags photos by what they show. Only its \
             one-time download uses the internet; no photo leaves this computer.",
        ))
        .build();
    let model = adw::ActionRow::builder()
        .title(tr("Recognition Model"))
        .build();
    let get = gtk::Button::builder()
        .label(tr("_Download…"))
        .use_underline(true)
        .valign(gtk::Align::Center)
        .css_classes(["suggested-action"])
        .visible(false)
        .build();
    model.add_suffix(&get);
    let suggested = adw::ButtonRow::builder()
        .title(tr("Look for Suggested Tags"))
        .start_icon_name("list-add-symbolic")
        .build();
    group.add(&model);
    group.add(&suggested);

    let refresh: Rc<dyn Fn()> = {
        let ctx = Rc::clone(ctx);
        // Weak: the rows hold this through their handlers.
        let (model, get) = (model.downgrade(), get.downgrade());
        Rc::new(move || {
            let ctx = Rc::clone(&ctx);
            let (model, get) = (model.clone(), get.clone());
            util::spawn(async move {
                let found = ctx.call(|library| library.vision_status()).await;
                let (Some(model), Some(get)) = (model.upgrade(), get.upgrade()) else {
                    return;
                };
                if let Ok(status) = found {
                    model.set_subtitle(&glib::markup_escape_text(&model_text(&status)));
                    get.set_visible(status.model.is_none());
                }
            });
        })
    };
    refresh();

    let (ctx_get, refreshing) = (Rc::clone(ctx), Rc::clone(&refresh));
    get.connect_clicked(move |button| {
        button.set_sensitive(false);
        let (button, refresh) = (button.clone(), Rc::clone(&refreshing));
        download(&ctx_get, move || {
            button.set_sensitive(true);
            refresh();
        });
    });

    let ctx = Rc::clone(ctx);
    suggested.connect_activated(move |_| {
        let (ctx, refresh) = (Rc::clone(&ctx), Rc::clone(&refresh));
        util::spawn(async move {
            match ctx.call(|library| library.add_suggested_tags()).await {
                Ok(0) => ctx.toast(&tr("MediaNest looks for every suggested tag already")),
                Ok(added) => ctx.toast(&trn(
                    "MediaNest now looks for {} more tag",
                    "MediaNest now looks for {} more tags",
                    added as u64,
                )),
                Err(error) => ctx.error(&tr("Could not add the tags"), &error),
            }
            refresh();
        });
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
        None => trf("Not downloaded yet · about {}", &[MODEL_SIZE]),
    }
}
