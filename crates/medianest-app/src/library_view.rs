//! An open library: the main pages, the pages the menu reaches, activity and
//! change events.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::gio;
use medianest_service::catalog::{Scope, Sort, View};
use medianest_service::core::query::Query;
use medianest_service::{Event, JobState, Lane};

use crate::chrome::Chrome;
use crate::context::{Ctx, Destination};
use crate::i18n::tr;
use crate::pages::activity::Activity;
use crate::pages::timeline::{TimelineKind, TimelineOptions, TimelinePage};
use crate::pages::{Section, folders, health, places, review, river, tags};
use crate::util::{self, Debounce};

type Handler<T> = Box<dyn Fn(&Rc<T>)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SectionId {
    River,
    Photos,
    Places,
    Tags,
    Folders,
    Review,
    Trash,
    Health,
}

impl SectionId {
    const ALL: [Self; 8] = [
        Self::River,
        Self::Photos,
        Self::Places,
        Self::Tags,
        Self::Folders,
        Self::Review,
        Self::Trash,
        Self::Health,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::River => "river",
            Self::Photos => "photos",
            Self::Places => "places",
            Self::Tags => "tags",
            Self::Folders => "folders",
            Self::Review => "review",
            Self::Trash => "trash",
            Self::Health => "health",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|section| section.key() == key)
    }

    fn title(self) -> String {
        match self {
            Self::River => tr("Home"),
            Self::Photos => tr("Gallery"),
            Self::Places => tr("Places"),
            Self::Tags => tr("Tags"),
            Self::Folders => tr("Folders"),
            Self::Review => tr("Review"),
            Self::Trash => tr("Trash"),
            Self::Health => tr("Library Health"),
        }
    }
}

pub struct LibraryView {
    ctx: Rc<Ctx>,
    page: adw::NavigationPage,
    stack: gtk::Stack,
    chrome: Rc<Chrome>,
    sections: RefCell<HashMap<SectionId, Rc<dyn Section>>>,
    current: Cell<SectionId>,
    activity: Rc<Activity>,
    counts_debounce: Debounce,
}

impl std::fmt::Debug for LibraryView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LibraryView").finish_non_exhaustive()
    }
}

impl LibraryView {
    pub fn new(ctx: Rc<Ctx>) -> Rc<Self> {
        let title = library_title(&ctx);
        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(120)
            .build();
        let chrome = Chrome::new();
        let activity = Activity::new(Rc::clone(&ctx));

        let toolbar = adw::ToolbarView::new();
        toolbar.set_content(Some(&stack));
        toolbar.add_bottom_bar(activity.widget());
        let page = adw::NavigationPage::builder()
            .title(&title)
            .tag("library")
            .child(&toolbar)
            .build();

        let this = Rc::new(Self {
            ctx,
            page,
            stack,
            chrome,
            sections: RefCell::default(),
            current: Cell::new(SectionId::River),
            activity,
            counts_debounce: Debounce::new(400),
        });
        this.setup();
        this.show(SectionId::River);
        this.refresh_counts();
        this
    }

    pub fn ctx(&self) -> Rc<Ctx> {
        Rc::clone(&self.ctx)
    }

    pub fn page(&self) -> &adw::NavigationPage {
        &self.page
    }

    pub fn title(&self) -> String {
        library_title(&self.ctx)
    }

    /// Stops listening; the window is about to close the library.
    pub fn shutdown(&self) {
        self.sections.borrow_mut().clear();
    }

    fn setup(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.stack.connect_visible_child_name_notify(move |stack| {
            let (Some(this), Some(id)) = (
                weak.upgrade(),
                stack
                    .visible_child_name()
                    .and_then(|name| SectionId::from_key(&name)),
            ) else {
                return;
            };
            this.current.set(id);
            this.section(id).shown();
        });

        let weak = Rc::downgrade(self);
        self.ctx.set_navigate(move |destination| {
            let Some(this) = weak.upgrade() else {
                return;
            };
            match destination {
                Destination::Review => this.show(SectionId::Review),
                Destination::Folders => this.show(SectionId::Folders),
                Destination::Search(text) => {
                    this.show(SectionId::Photos);
                    if let Some(section) = this.sections.borrow().get(&SectionId::Photos) {
                        section.search(&text);
                    }
                }
                Destination::Moment(_) | Destination::Trip(_) => {
                    this.show(SectionId::River);
                    if let Some(section) = this.sections.borrow().get(&SectionId::River) {
                        section.open(&destination);
                    }
                }
            }
        });

        self.install_actions();

        // Library events.
        let events = self.ctx.library.subscribe();
        let weak = Rc::downgrade(self);
        util::spawn(async move {
            while let Ok(event) = events.recv().await {
                let Some(this) = weak.upgrade() else {
                    break;
                };
                this.handle(&event);
            }
        });
    }

    fn install_actions(self: &Rc<Self>) {
        let window = &self.ctx.window;
        let action = |name: &str, run: Handler<Self>| {
            let weak = Rc::downgrade(self);
            let action = gio::SimpleAction::new(name, None);
            action.connect_activate(move |_, _| {
                if let Some(this) = weak.upgrade() {
                    run(&this);
                }
            });
            window.add_action(&action);
        };
        action(
            "import",
            Box::new(|this| crate::dialogs::import::choose(&this.ctx)),
        );
        action(
            "add-folder",
            Box::new(|this| folders::choose_folder(&this.ctx)),
        );
        action(
            "preferences",
            Box::new(|this| crate::dialogs::preferences::show(&this.ctx)),
        );
        action("undo", Box::new(|this| this.ctx.undo()));
        action(
            "search",
            Box::new(|this| {
                this.show(SectionId::Photos);
                if let Some(section) = this.sections.borrow().get(&SectionId::Photos) {
                    section.search("");
                }
            }),
        );
        action("go-back", Box::new(|this| this.show(SectionId::River)));
        for target in SectionId::ALL {
            action(
                &format!("go-{}", target.key()),
                Box::new(move |this| this.show(target)),
            );
        }
        for name in ["select-all", "zoom-in", "zoom-out"] {
            action(
                name,
                Box::new(move |this| {
                    if let Some(section) = this.sections.borrow().get(&this.current.get()) {
                        section.command(name);
                    }
                }),
            );
        }
    }

    /// The page for `id`, made the first time it is asked for.
    fn section(self: &Rc<Self>, id: SectionId) -> Rc<dyn Section> {
        if let Some(section) = self.sections.borrow().get(&id) {
            return Rc::clone(section);
        }
        let ctx = Rc::clone(&self.ctx);
        let chrome = Rc::clone(&self.chrome);
        let section: Rc<dyn Section> = match id {
            SectionId::River => river::RiverPage::new(ctx, &chrome),
            SectionId::Photos => {
                let page = TimelinePage::library(ctx);
                page.add_start_widget(&Chrome::back_button());
                page
            }
            SectionId::Places => places::PlacesPage::new(ctx),
            SectionId::Tags => tags::TagsPage::new(ctx),
            SectionId::Folders => folders::FoldersPage::new(ctx),
            SectionId::Review => review::ReviewPage::new(ctx),
            SectionId::Health => health::HealthPage::new(ctx),
            SectionId::Trash => {
                let page = TimelinePage::new(
                    ctx,
                    TimelineOptions {
                        title: id.title(),
                        view: View {
                            scope: Scope::Trash,
                            query: Query::default(),
                            sort: Sort::NewestFirst,
                        },
                        kind: TimelineKind::Trash,
                        searchable: false,
                        empty_icon: "user-trash-symbolic",
                        empty_title: tr("Trash Is Empty"),
                        empty_description: tr(
                            "Deleted items move to the system trash. You can restore them from here until the trash is emptied.",
                        ),
                    },
                );
                page.add_start_widget(&Chrome::back_button());
                page
            }
        };
        // Registered first: adding the page can announce it as visible.
        self.sections.borrow_mut().insert(id, Rc::clone(&section));
        self.stack.add_named(&section.widget(), Some(id.key()));
        section
    }

    fn show(self: &Rc<Self>, id: SectionId) {
        self.section(id);
        self.stack.set_visible_child_name(id.key());
    }

    fn handle(self: &Rc<Self>, event: &Event) {
        match event {
            Event::ThumbnailReady(_, uuid) => {
                self.ctx.filmstrips.forget(*uuid);
                self.ctx.loader.thumbnail_ready(*uuid);
            }
            Event::ThumbnailFailed(id) => self.ctx.loader.thumbnail_failed(*id),
            Event::Job(job) => {
                self.activity.update(job);
                if job.state.is_finished() && job.lane == Lane::Foreground {
                    self.job_finished(job);
                }
            }
            Event::ContentChanged
            | Event::AssetsChanged(_)
            | Event::ReviewChanged
            | Event::SourcesChanged => {
                self.schedule_counts();
            }
            Event::MomentsChanged | Event::TagsChanged => {}
        }
        if !matches!(event, Event::ThumbnailReady(..) | Event::ThumbnailFailed(_)) {
            let current = self.current.get();
            for (id, section) in self.sections.borrow().iter() {
                section.event(event, *id == current);
            }
        }
    }

    fn job_finished(&self, job: &medianest_service::JobSnapshot) {
        match job.state {
            JobState::Completed if !job.summary.is_empty() => self.ctx.toast(&job.summary),
            JobState::Failed => self.ctx.error(
                &job.title,
                job.error.as_deref().unwrap_or(&tr("something went wrong")),
            ),
            _ => {}
        }
    }

    fn schedule_counts(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.counts_debounce.call(move || {
            if let Some(this) = weak.upgrade() {
                this.refresh_counts();
            }
        });
    }

    fn refresh_counts(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let ctx = Rc::clone(&self.ctx);
        util::spawn(async move {
            let result = ctx
                .call(|library| {
                    let stats = library.read(medianest_service::catalog::Db::stats)?;
                    let review: u64 = library.review_counts()?.iter().map(|(_, n)| n).sum();
                    Ok((stats, review))
                })
                .await;
            let Some(this) = weak.upgrade() else {
                return;
            };
            let Ok((stats, review)) = result else {
                return;
            };
            this.chrome.set_counts(review, stats.trashed);
        });
    }
}

pub fn library_title(ctx: &Ctx) -> String {
    ctx.library
        .root()
        .file_name()
        .map_or_else(|| tr("Library"), |name| name.to_string_lossy().into_owned())
}
