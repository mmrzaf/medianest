//! The application: one window that shows either the welcome screen or an
//! open library.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use iced::theme::Mode;
use iced::widget::{center, column, container, text};
use iced::{Color, Element, Size, Subscription, Task, Theme, keyboard, window};
use medianest_service::{Library, Settings};

use crate::accent;
use crate::config::{Appearance, Config};
use crate::library::{self, Leave, LibraryView};
use crate::shortcuts::{self, Scope, Shortcut};
use crate::theme::{self, size, space};
use crate::welcome;
use crate::widgets::{self, Kind};
use crate::work;

/// Smallest window that still shows a usable page.
const MIN_SIZE: Size = Size::new(400.0, 520.0);

pub fn run() -> iced::Result {
    let config = Config::load();
    let mut application = iced::application(App::boot, App::update, App::view)
        .title(App::title)
        .theme(App::theme)
        .subscription(App::subscription)
        .default_font(theme::FONT)
        .exit_on_close_request(false)
        .window(window::Settings {
            size: Size::new(config.window_width, config.window_height),
            maximized: config.window_maximized,
            min_size: Some(MIN_SIZE),
            icon: app_icon(),
            platform_specific: platform_settings(),
            ..window::Settings::default()
        });
    for font in theme::FONT_FILES {
        application = application.font(font);
    }
    application.run()
}

#[cfg(target_os = "linux")]
fn platform_settings() -> window::settings::PlatformSpecific {
    window::settings::PlatformSpecific {
        application_id: crate::APP_ID.to_owned(),
        ..window::settings::PlatformSpecific::default()
    }
}

#[cfg(not(target_os = "linux"))]
fn platform_settings() -> window::settings::PlatformSpecific {
    window::settings::PlatformSpecific::default()
}

/// Takes the window out of fullscreen if the library's viewer put it there.
fn leave_fullscreen(view: &LibraryView) -> Task<Message> {
    if view.is_fullscreen() {
        crate::viewer::window_mode(false)
    } else {
        Task::none()
    }
}

/// The application's icon, drawn from its SVG for the window.
fn app_icon() -> Option<window::Icon> {
    const EDGE: u32 = 128;
    let tree =
        resvg::usvg::Tree::from_data(crate::icons::APP_SVG, &resvg::usvg::Options::default())
            .inspect_err(|error| tracing::warn!(%error, "unreadable application icon"))
            .ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(EDGE, EDGE)?;
    let scale = EDGE as f32 / tree.size().width().max(tree.size().height());
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    // The pixmap holds premultiplied colors; the window wants them straight.
    let rgba = pixmap
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let color = pixel.demultiply();
            [color.red(), color.green(), color.blue(), color.alpha()]
        })
        .collect();
    window::icon::from_rgba(rgba, EDGE, EDGE)
        .inspect_err(|error| tracing::warn!(%error, "could not use the application icon"))
        .ok()
}

#[derive(Debug)]
enum Screen {
    Welcome,
    Opening {
        /// Tells this opening's result from an earlier one's.
        id: u64,
        path: PathBuf,
        how: How,
    },
    Library(Box<LibraryView>),
    /// The library is being closed so the window can.
    Closing,
}

/// What to do with the result of the opening `id`.
#[derive(Debug)]
enum Answer {
    /// It is the opening the window is waiting for.
    Show,
    /// Nobody wants it any more: release it, and then exit if the window was
    /// waiting only for that.
    Release { then_exit: bool },
}

/// A result is shown only if it answers the opening the window is showing.
/// Any other was replaced by a newer request or arrives while the window is
/// closing, which then finishes once the library is released.
fn answer_to(id: u64, waiting_for: Option<u64>, closing: bool) -> Answer {
    if waiting_for == Some(id) {
        Answer::Show
    } else {
        Answer::Release { then_exit: closing }
    }
}

/// How a library is being opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum How {
    Open,
    Create,
    /// After putting this catalog backup in place.
    Restore(PathBuf),
}

/// Something went wrong that the reader must hear about.
#[derive(Clone, Debug)]
struct Notice {
    title: String,
    message: String,
}

#[derive(Debug)]
pub struct App {
    config: Config,
    system: Mode,
    /// The system's accent color, if it names one.
    accent: Option<Color>,
    screen: Screen,
    welcome: welcome::State,
    window: Option<window::Id>,
    /// Device pixels per logical pixel.
    scale: f32,
    notice: Option<Notice>,
    /// The reader is asked whether to stop running work and close.
    asking_to_close: bool,
}

#[derive(Clone, Debug)]
pub enum Message {
    Key(keyboard::Event),
    /// Close even though work is running.
    CloseAnyway,
    KeepWorking,
    SystemTheme(Mode),
    SystemAccent(Option<Color>),
    WindowOpened(window::Id),
    WindowResized(Size),
    WindowScaled(f32),
    CloseRequested,
    Maximized(bool),
    Exit,
    Welcome(welcome::Message),
    Open(PathBuf),
    Create(PathBuf),
    /// A library opened, or why it did not; with a note to show in it.
    /// Carries the id of the opening it answers.
    Opened(u64, PathBuf, How, Result<(Library, Option<String>), String>),
    /// From the library opened as this session; any other is out of date.
    Library(u64, library::Message),
    /// A library finished closing.
    Closed,
    DismissNotice,
}

impl App {
    fn boot() -> (Self, Task<Message>) {
        let config = Config::load();
        let last = config
            .recent
            .first()
            .filter(|path| config.open_last && path.join(".medianest").is_dir())
            .cloned();
        let app = Self {
            config,
            system: Mode::Light,
            accent: None,
            screen: Screen::Welcome,
            welcome: welcome::State::default(),
            window: None,
            scale: 1.0,
            notice: None,
            asking_to_close: false,
        };
        let mut tasks = vec![
            iced::system::theme().map(Message::SystemTheme),
            window::oldest().and_then(|id| Task::done(Message::WindowOpened(id))),
        ];
        if let Some(path) = last {
            tasks.push(Task::done(Message::Open(path)));
        }
        (app, Task::batch(tasks))
    }

    fn title(&self) -> String {
        match &self.screen {
            Screen::Library(view) => format!("{} — MediaNest", view.name()),
            _ => "MediaNest".to_owned(),
        }
    }

    fn mode(&self) -> Mode {
        match self.config.appearance {
            Appearance::System => self.system,
            Appearance::Light => Mode::Light,
            Appearance::Dark => Mode::Dark,
        }
    }

    fn theme(&self) -> Theme {
        theme::theme(self.mode(), self.accent)
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions = vec![
            iced::system::theme_changes().map(Message::SystemTheme),
            accent::changes().map(Message::SystemAccent),
            window::resize_events().map(|(_, size)| Message::WindowResized(size)),
            window::close_requests().map(|_| Message::CloseRequested),
            iced::event::listen_with(|event, _, _| match event {
                iced::Event::Window(window::Event::Rescaled(scale)) => {
                    Some(Message::WindowScaled(scale))
                }
                _ => None,
            }),
            keyboard::listen().map(Message::Key),
        ];
        if let Screen::Library(view) = &self.screen {
            // A subscription's closure cannot capture, so the session is
            // made part of its identity instead.
            subscriptions.push(
                view.subscription()
                    .with(view.session())
                    .map(|(session, message)| Message::Library(session, message)),
            );
        }
        Subscription::batch(subscriptions)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let task = self.handle(message);
        let dark = self.mode() == Mode::Dark;
        if let Screen::Library(view) = &mut self.screen {
            view.set_dark_map(dark);
        }
        task
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SystemTheme(mode) => {
                if mode != Mode::None {
                    self.system = mode;
                }
                Task::none()
            }
            Message::SystemAccent(accent) => {
                self.accent = accent;
                Task::none()
            }
            Message::WindowOpened(id) => {
                self.window = Some(id);
                let capture = crate::capture::requested()
                    .map_or_else(Task::none, |file| crate::capture::task(id, file));
                Task::batch([window::scale_factor(id).map(Message::WindowScaled), capture])
            }
            Message::WindowScaled(scale) => {
                self.scale = scale;
                if let Screen::Library(view) = &mut self.screen {
                    view.set_scale(scale);
                }
                Task::none()
            }
            Message::WindowResized(size) => {
                self.config.window_width = size.width;
                self.config.window_height = size.height;
                if let Screen::Library(view) = &mut self.screen {
                    view.set_window_size(size);
                }
                Task::none()
            }
            Message::Key(event) => self.key(&event),
            Message::CloseRequested => self.close(),
            Message::CloseAnyway => {
                self.asking_to_close = false;
                self.save_window_and_exit()
            }
            Message::KeepWorking => {
                self.asking_to_close = false;
                Task::none()
            }
            Message::Maximized(maximized) => {
                self.config.window_maximized = maximized;
                self.finish_closing()
            }
            Message::Exit => iced::exit(),
            Message::Welcome(message) => {
                match welcome::update(&mut self.welcome, &mut self.config, message) {
                    welcome::Action::None => Task::none(),
                    welcome::Action::Run(task) => task.map(Message::Welcome),
                    welcome::Action::Open(path) => Task::done(Message::Open(path)),
                    welcome::Action::Create(path) => Task::done(Message::Create(path)),
                }
            }
            Message::Open(path) => self.start_opening(path, How::Open),
            Message::Create(path) => self.start_opening(path, How::Create),
            Message::Opened(id, path, how, result) => self.opened(id, path, &how, result),
            Message::Library(session, message) => match &mut self.screen {
                Screen::Library(view) if view.session() == session => match message {
                    library::Message::Leave(leave) => self.leave(leave),
                    message => view
                        .update(message, &mut self.config)
                        .map(move |message| Message::Library(session, message)),
                },
                _ => Task::none(),
            },
            Message::Closed => Task::none(),
            Message::DismissNotice => {
                self.notice = None;
                Task::none()
            }
        }
    }

    fn start_opening(&mut self, path: PathBuf, how: How) -> Task<Message> {
        if let Screen::Library(view) = &self.screen
            && view.root() == path
            && how == How::Open
        {
            return Task::none();
        }
        static NEXT_OPENING: AtomicU64 = AtomicU64::new(1);
        let id = NEXT_OPENING.fetch_add(1, Ordering::Relaxed);
        let previous = std::mem::replace(
            &mut self.screen,
            Screen::Opening {
                id,
                path: path.clone(),
                how: how.clone(),
            },
        );
        let (close, windowed) = match previous {
            Screen::Library(view) => {
                let windowed = leave_fullscreen(&view);
                (Some(view.into_library()), windowed)
            }
            _ => (None, Task::none()),
        };
        let (target, work) = (path.clone(), how.clone());
        let opening = Task::perform(
            work::serial(move || {
                if let Some(library) = close {
                    library.close();
                }
                let mut note = None;
                let opened = match work {
                    How::Create => Library::create(&target, Settings::default()),
                    How::Open => Library::open(&target, Settings::default()),
                    How::Restore(backup) => {
                        // The library opens either way: restored, or as it was.
                        note = Some(match Library::restore_backup(&target, &backup) {
                            Ok(saved) => format!(
                                "Backup restored. The previous catalog was saved as {}",
                                saved.display()
                            ),
                            Err(error) => format!("Could not restore the backup: {error}"),
                        });
                        Library::open(&target, Settings::default())
                    }
                };
                opened
                    .map(|library| (library, note))
                    .map_err(|error| error.to_string())
            }),
            move |result| {
                let result = result.unwrap_or_else(|| Err("opening stopped unexpectedly".into()));
                Message::Opened(id, path.clone(), how.clone(), result)
            },
        );
        Task::batch([windowed, opening])
    }

    fn opened(
        &mut self,
        id: u64,
        path: PathBuf,
        how: &How,
        result: Result<(Library, Option<String>), String>,
    ) -> Task<Message> {
        let waiting_for = match &self.screen {
            Screen::Opening { id, .. } => Some(*id),
            _ => None,
        };
        let closing = matches!(self.screen, Screen::Closing);
        match answer_to(id, waiting_for, closing) {
            Answer::Show => {}
            // The library an unwanted opening produced must not be left
            // holding its lock.
            Answer::Release { then_exit } => {
                let after = if then_exit {
                    Message::Exit
                } else {
                    Message::Closed
                };
                return match result {
                    Ok((library, _)) => {
                        Task::perform(work::serial(move || library.close()), move |_| {
                            after.clone()
                        })
                    }
                    Err(_) => Task::done(after),
                };
            }
        }
        match result {
            Ok((library, note)) => {
                self.config.remember(library.root());
                self.config.save();
                let (mut view, task) = LibraryView::new(library, &mut self.config);
                view.set_scale(self.scale);
                let note = note.map_or_else(Task::none, |note| view.note(note));
                let session = view.session();
                self.screen = Screen::Library(Box::new(view));
                Task::batch([task, note]).map(move |message| Message::Library(session, message))
            }
            Err(message) => {
                self.screen = Screen::Welcome;
                let create = *how == How::Create;
                if !create && !path.join(".medianest").exists() {
                    self.config.forget(&path);
                    self.config.save();
                }
                self.notice = Some(Notice {
                    title: if create {
                        "Could Not Create the Library".to_owned()
                    } else {
                        "Could Not Open the Library".to_owned()
                    },
                    message,
                });
                Task::none()
            }
        }
    }

    /// Shortcuts that work on every screen.
    fn key(&mut self, event: &keyboard::Event) -> Task<Message> {
        let keyboard::Event::KeyPressed { key, modifiers, .. } = event else {
            return Task::none();
        };
        // Tab moves between the fields of a dialog, which iced leaves to the
        // application.
        if matches!(key, keyboard::Key::Named(keyboard::key::Named::Tab)) {
            return if modifiers.shift() {
                iced::widget::operation::focus_previous()
            } else {
                iced::widget::operation::focus_next()
            };
        }
        match shortcuts::find(Scope::General, key, *modifiers) {
            Some(Shortcut::Quit | Shortcut::CloseWindow) => self.close(),
            Some(Shortcut::OpenLibrary) if !matches!(self.screen, Screen::Opening { .. }) => {
                Task::done(Message::Welcome(welcome::Message::ChooseLibrary))
            }
            _ => Task::none(),
        }
    }

    /// Leaves the open library: for the welcome screen, another library or a
    /// new one.
    fn leave(&mut self, leave: Leave) -> Task<Message> {
        match leave {
            Leave::Close => self.close_library(),
            Leave::Open => Task::done(Message::Welcome(welcome::Message::ChooseLibrary)),
            Leave::Create => {
                let closing = self.close_library();
                let start = Task::done(Message::Welcome(welcome::Message::StartNew));
                closing.chain(start)
            }
            Leave::Restore(backup) => match &self.screen {
                Screen::Library(view) => {
                    let root = view.root().to_path_buf();
                    self.start_opening(root, How::Restore(backup))
                }
                _ => Task::none(),
            },
        }
    }

    fn close_library(&mut self) -> Task<Message> {
        let previous = std::mem::replace(&mut self.screen, Screen::Welcome);
        if let Screen::Library(view) = previous {
            let windowed = leave_fullscreen(&view);
            let library = view.into_library();
            let closing = Task::perform(work::serial(move || library.close()), |_| Message::Closed);
            return Task::batch([windowed, closing]);
        }
        Task::none()
    }

    /// Closes the window, first asking if work the reader started would be
    /// stopped.
    fn close(&mut self) -> Task<Message> {
        if let Screen::Library(view) = &self.screen
            && view.is_busy()
        {
            self.asking_to_close = true;
            return Task::none();
        }
        self.save_window_and_exit()
    }

    /// Notes whether the window is maximized, then closes.
    fn save_window_and_exit(&mut self) -> Task<Message> {
        match self.window {
            Some(id) => window::is_maximized(id).map(Message::Maximized),
            None => self.finish_closing(),
        }
    }

    /// Saves the window's state and releases the library, then exits.
    fn finish_closing(&mut self) -> Task<Message> {
        self.config.save();
        let previous = std::mem::replace(&mut self.screen, Screen::Closing);
        match previous {
            Screen::Library(view) => {
                let library = view.into_library();
                Task::perform(work::serial(move || library.close()), |_| Message::Exit)
            }
            // An opening still under way ends the window when it reports:
            // the library it opens is released first.
            Screen::Opening { .. } => Task::none(),
            _ => Task::done(Message::Exit),
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let page: Element<'_, Message> = match &self.screen {
            Screen::Welcome => welcome::view(&self.welcome, &self.config).map(Message::Welcome),
            Screen::Opening { path, how, .. } => opening(path, how),
            Screen::Library(view) => {
                let session = view.session();
                view.view(&self.config)
                    .map(move |message| Message::Library(session, message))
            }
            Screen::Closing => center(widgets::muted("Closing…")).into(),
        };
        let page = container(page)
            .width(iced::Length::Fill)
            .height(iced::Length::Fill)
            .style(theme::canvas);
        let layer = if self.asking_to_close {
            Some(widgets::modal(
                widgets::dialog(
                    "Stop Work in Progress?",
                    widgets::label(
                        "MediaNest is still working on something you started. Stopping is safe: \
                         nothing is lost, and unfinished work is picked up next time.",
                    ),
                    vec![
                        widgets::text_button(
                            None,
                            "Keep Working",
                            Some(Message::KeepWorking),
                            Kind::Secondary,
                        )
                        .into(),
                        widgets::text_button(
                            None,
                            "Stop and Close",
                            Some(Message::CloseAnyway),
                            Kind::Destructive,
                        )
                        .into(),
                    ],
                    460.0,
                ),
                Message::KeepWorking,
            ))
        } else {
            self.notice.as_ref().map(|notice| {
                widgets::modal(
                    widgets::dialog(
                        &notice.title,
                        widgets::label(notice.message.as_str()),
                        vec![
                            widgets::text_button(
                                None,
                                "Close",
                                Some(Message::DismissNotice),
                                Kind::Primary,
                            )
                            .into(),
                        ],
                        440.0,
                    ),
                    Message::DismissNotice,
                )
            })
        };
        widgets::layered(page, layer)
    }
}

fn opening<'a>(path: &'a std::path::Path, how: &How) -> Element<'a, Message> {
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    center(
        column![
            text(match how {
                How::Open => "Opening the library…",
                How::Create => "Creating the library…",
                How::Restore(_) => "Restoring the backup…",
            })
            .size(size::TITLE)
            .font(theme::SEMIBOLD),
            widgets::muted(name),
        ]
        .spacing(space::S)
        .align_x(iced::Alignment::Center),
    )
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_opening_being_waited_for_is_shown() {
        assert!(matches!(answer_to(4, Some(4), false), Answer::Show));
        assert!(matches!(
            answer_to(3, Some(4), false),
            Answer::Release { then_exit: false }
        ));
    }

    #[test]
    fn an_opening_that_finishes_after_the_window_started_closing_is_released_then_exits() {
        assert!(matches!(
            answer_to(4, None, true),
            Answer::Release { then_exit: true }
        ));
    }

    #[test]
    fn an_opening_whose_screen_was_left_is_released() {
        assert!(matches!(
            answer_to(4, None, false),
            Answer::Release { then_exit: false }
        ));
    }
}
