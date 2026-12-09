//! Folders: where the photos are. The library's own folder, folders linked
//! in place, and the folders inside each.

use iced::widget::{Space, column};
use iced::{Element, Length, Task};
use medianest_service::catalog::{Scope, Sort, Source, View};
use medianest_service::core::query::Query;
use medianest_service::core::{PathBytes, SourceId, SourceKind, SourceStatus};
use medianest_service::{FolderNode, Lane, Library};

use super::{Action, Command, Destination, PhotoSet, timeline};
use crate::dialogs::{Dialog, folder};
use crate::format;
use crate::icons;
use crate::menu::{Entry, Menu};
use crate::theme::space;
use crate::widgets;

const MAX_WIDTH: f32 = 760.0;

/// The list of sources.
#[derive(Debug, Default)]
pub struct Folders {
    sources: Option<Result<Vec<Source>, String>>,
    generation: u64,
}

#[derive(Clone, Debug)]
pub enum Message {
    Loaded(u64, Result<Vec<Source>, String>),
    Open(SourceId, String),
    Add,
    Back,
}

/// One source's folder, or a folder inside it.
#[derive(Debug)]
pub struct Folder {
    source: SourceId,
    relpath: PathBytes,
    title: String,
    loaded: Option<Result<Loaded, String>>,
    generation: u64,
}

#[derive(Clone, Debug)]
pub struct Loaded {
    source: Source,
    node: FolderNode,
}

#[derive(Clone, Debug)]
pub enum FolderMessage {
    Loaded(u64, Result<Option<Loaded>, String>),
    Photos,
    Open(PathBytes, String),
    ShowMenu,
    Rescan,
    Watch(bool),
    Rename,
    Relocate,
    Relocated(Option<std::path::PathBuf>),
    Done(Result<String, String>),
    Reveal,
    Remove,
    Back,
}

impl Folders {
    pub fn reload(&mut self, library: &Library) -> Task<Message> {
        self.generation += 1;
        let generation = self.generation;
        Task::perform(
            library.run(|library| library.sources().map_err(|error| error.to_string())),
            move |result| {
                Message::Loaded(
                    generation,
                    result.unwrap_or_else(|| Err("the library closed".to_owned())),
                )
            },
        )
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::Loaded(generation, result) => {
                if generation == self.generation {
                    self.sources = Some(result);
                }
                Action::None
            }
            Message::Open(source, title) => Action::Go(Destination::Folder {
                source,
                relpath: PathBytes::from(std::path::Path::new("")),
                title,
            }),
            Message::Add => Action::Command(Command::AddFolder),
            Message::Back => Action::Back,
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let header = widgets::back_header(
            "Folders".to_owned(),
            None,
            Message::Back,
            widgets::icon_button(icons::ADD, "Add a Folder…", Some(Message::Add)),
        );
        let body: Element<'_, Message> = match &self.sources {
            None => Space::new().width(Length::Fill).height(Length::Fill).into(),
            Some(Err(error)) => widgets::empty(
                icons::WARNING,
                "Could Not Load Folders",
                error.as_str(),
                Vec::new(),
            ),
            Some(Ok(sources)) => {
                let row_of = |source: &Source| {
                    let title = title_of(source);
                    widgets::list_row(
                        Some(icon_of(source)),
                        title.clone(),
                        Some(details(source)),
                        None,
                        Some(Message::Open(source.id, title)),
                    )
                };
                let managed: Vec<_> = sources
                    .iter()
                    .filter(|source| source.kind == SourceKind::Managed)
                    .map(row_of)
                    .collect();
                let mut linked: Vec<_> = sources
                    .iter()
                    .filter(|source| source.kind == SourceKind::Linked)
                    .map(row_of)
                    .collect();
                if linked.is_empty() {
                    linked.push(widgets::list_row(
                        Some(icons::ADD),
                        "Add a Folder…",
                        Some("Show photos from a folder without copying them".to_owned()),
                        None,
                        Some(Message::Add),
                    ));
                }
                widgets::page_scroll(
                    column![
                        widgets::group(
                            Some("Library"),
                            Some("Imported photos and videos, kept by MediaNest."),
                            managed,
                        ),
                        widgets::group(
                            Some("Linked Folders"),
                            Some(
                                "Folders shown in place. Their files stay where they are, and \
                                 changes there show up here."
                            ),
                            linked,
                        ),
                    ]
                    .spacing(space::XL),
                    MAX_WIDTH,
                )
            }
        };
        column![header, body].into()
    }
}

impl Folder {
    #[must_use]
    pub fn new(source: SourceId, relpath: PathBytes, title: String) -> Self {
        Self {
            source,
            relpath,
            title,
            loaded: None,
            generation: 0,
        }
    }

    fn is_root(&self) -> bool {
        self.relpath.as_bytes().is_empty()
    }

    pub fn reload(&mut self, library: &Library) -> Task<FolderMessage> {
        self.generation += 1;
        let generation = self.generation;
        let (source, relpath) = (self.source, self.relpath.clone());
        Task::perform(
            library.run(move |library| {
                let sources = library.sources().map_err(|error| error.to_string())?;
                let Some(record) = sources.into_iter().find(|record| record.id == source) else {
                    return Ok(None);
                };
                let root = library.folders(source).map_err(|error| error.to_string())?;
                Ok(find(root, &relpath).map(|node| Loaded {
                    source: record,
                    node,
                }))
            }),
            move |result| {
                FolderMessage::Loaded(
                    generation,
                    result.unwrap_or_else(|| Err("the library closed".to_owned())),
                )
            },
        )
    }

    pub fn update(&mut self, library: &Library, message: FolderMessage) -> Action<FolderMessage> {
        let source = match &self.loaded {
            Some(Ok(loaded)) => Some(&loaded.source),
            _ => None,
        };
        match message {
            FolderMessage::Loaded(generation, result) => {
                if generation != self.generation {
                    return Action::None;
                }
                match result {
                    Ok(Some(loaded)) => {
                        if self.is_root() {
                            self.title = title_of(&loaded.source);
                        }
                        self.loaded = Some(Ok(loaded));
                    }
                    // The source was removed, or the folder is gone from it.
                    Ok(None) => return Action::Back,
                    Err(error) => self.loaded = Some(Err(error)),
                }
                Action::None
            }
            FolderMessage::Photos => Action::Go(Destination::Photos(PhotoSet {
                kind: timeline::Kind::Fixed,
                title: self.title.clone(),
                view: View {
                    scope: Scope::Directory {
                        source: self.source,
                        relpath: self.relpath.clone(),
                    },
                    query: Query::default(),
                    sort: Sort::NewestFirst,
                },
            })),
            FolderMessage::Open(relpath, title) => Action::Go(Destination::Folder {
                source: self.source,
                relpath,
                title,
            }),
            FolderMessage::ShowMenu => {
                source.map_or(Action::None, |source| Action::Menu(self.menu(source)))
            }
            FolderMessage::Rescan => {
                let id = self.source;
                Action::Run(Task::perform(
                    library.run(move |library| library.scan(Some(id), Lane::Foreground)),
                    |_| FolderMessage::Done(Ok("Looking for changes".to_owned())),
                ))
            }
            FolderMessage::Watch(watch) => {
                let id = self.source;
                Action::Run(Task::perform(
                    library.run(move |library| {
                        library
                            .set_source_watch(id, watch)
                            .map(|()| {
                                if watch {
                                    "Changes in this folder now show up as they happen".to_owned()
                                } else {
                                    "This folder is no longer watched".to_owned()
                                }
                            })
                            .map_err(|error| format!("Could not change watching: {error}"))
                    }),
                    done,
                ))
            }
            FolderMessage::Rename => source.map_or(Action::None, |source| {
                Action::Dialog(Dialog::RenameFolder(folder::Rename::new(source)))
            }),
            FolderMessage::Relocate => Action::Run(Task::perform(
                rfd::AsyncFileDialog::new()
                    .set_title("Where Is the Folder Now?")
                    .pick_folder(),
                |folder| FolderMessage::Relocated(folder.map(|handle| handle.path().to_path_buf())),
            )),
            FolderMessage::Relocated(None) => Action::None,
            FolderMessage::Relocated(Some(path)) => {
                let id = self.source;
                Action::Run(Task::perform(
                    library.run(move |library| {
                        library
                            .relocate_source(id, &path)
                            .map(|_| "Checking the folder in its new place".to_owned())
                            .map_err(|error| format!("Could not use that folder: {error}"))
                    }),
                    done,
                ))
            }
            FolderMessage::Done(Ok(note)) if note.is_empty() => Action::None,
            FolderMessage::Done(Ok(note)) => Action::Note(note),
            FolderMessage::Done(Err(error)) => Action::Error(error),
            FolderMessage::Reveal => {
                let path = match source {
                    Some(source) => source.path.to_path_buf().join(self.relpath.as_path()),
                    None => return Action::None,
                };
                Action::Run(Task::perform(crate::system::reveal(path), |result| {
                    FolderMessage::Done(result.map(|()| String::new()))
                }))
            }
            FolderMessage::Remove => source.map_or(Action::None, |source| {
                Action::Dialog(Dialog::RemoveFolder(folder::Remove::new(source)))
            }),
            FolderMessage::Back => Action::Back,
        }
    }

    fn menu(&self, source: &Source) -> Menu<FolderMessage> {
        let mut menu = Menu::top_right(vec![
            Entry::new(icons::REFRESH, "Look for Changes", FolderMessage::Rescan),
            Entry::new(icons::FOLDER, "Show in Files", FolderMessage::Reveal),
        ]);
        if self.is_root() && source.kind == SourceKind::Linked {
            menu = menu
                .group(vec![
                    Entry::new(
                        icons::CLOCK,
                        "Watch for Changes",
                        FolderMessage::Watch(!source.watch),
                    )
                    .checked(source.watch),
                    Entry::new(icons::EDIT, "Rename…", FolderMessage::Rename),
                    Entry::new(
                        icons::PIN,
                        "Moved to Another Place…",
                        FolderMessage::Relocate,
                    ),
                ])
                .group(vec![
                    Entry::new(icons::TRASH, "Remove From Library…", FolderMessage::Remove)
                        .destructive(),
                ]);
        }
        menu
    }

    pub fn view(&self) -> Element<'_, FolderMessage> {
        let detail = match &self.loaded {
            Some(Ok(loaded)) if self.is_root() => Some(details(&loaded.source)),
            Some(Ok(loaded)) => Some(format::items(loaded.node.total)),
            _ => None,
        };
        let header = widgets::back_header(
            self.title.clone(),
            detail,
            FolderMessage::Back,
            widgets::icon_button(icons::MORE, "Folder", Some(FolderMessage::ShowMenu)),
        );
        let body: Element<'_, FolderMessage> = match &self.loaded {
            None => Space::new().width(Length::Fill).height(Length::Fill).into(),
            Some(Err(error)) => widgets::empty(
                icons::WARNING,
                "Could Not Read the Folder",
                error.as_str(),
                Vec::new(),
            ),
            Some(Ok(loaded)) => {
                let mut content = column![].spacing(space::XL);
                if self.is_root() && loaded.source.status == SourceStatus::Offline {
                    content = content.push(widgets::group(
                        None,
                        None,
                        vec![widgets::list_row(
                            Some(icons::WARNING),
                            "Not Connected",
                            Some(
                                "The folder cannot be reached. Connect its drive, or tell \
                                 MediaNest where it went."
                                    .to_owned(),
                            ),
                            Some(
                                widgets::text_button(
                                    None,
                                    "Find It…",
                                    Some(FolderMessage::Relocate),
                                    widgets::Kind::Secondary,
                                )
                                .into(),
                            ),
                            None,
                        )],
                    ));
                }
                content = content.push(widgets::group(
                    None,
                    None,
                    vec![widgets::list_row(
                        Some(icons::PHOTO),
                        "All Photos and Videos",
                        Some(format::items(loaded.node.total)),
                        None,
                        (loaded.node.total > 0).then_some(FolderMessage::Photos),
                    )],
                ));
                if !loaded.node.children.is_empty() {
                    let rows = loaded
                        .node
                        .children
                        .iter()
                        .map(|child| {
                            widgets::list_row(
                                Some(icons::FOLDER),
                                child.name.as_str(),
                                Some(format::items(child.total)),
                                None,
                                Some(FolderMessage::Open(
                                    child.relpath.clone(),
                                    child.name.clone(),
                                )),
                            )
                        })
                        .collect();
                    content = content.push(widgets::group(Some("Folders"), None, rows));
                }
                widgets::page_scroll(content, MAX_WIDTH)
            }
        };
        column![header, body].into()
    }
}

fn done(result: Option<Result<String, String>>) -> FolderMessage {
    FolderMessage::Done(result.unwrap_or_else(|| Err("the library closed".to_owned())))
}

/// The folder at `relpath` under `root`.
fn find(root: FolderNode, relpath: &PathBytes) -> Option<FolderNode> {
    if root.relpath == *relpath {
        return Some(root);
    }
    root.children.into_iter().find_map(|child| {
        let inside = relpath
            .as_bytes()
            .strip_prefix(child.relpath.as_bytes())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/"));
        if inside { find(child, relpath) } else { None }
    })
}

fn title_of(source: &Source) -> String {
    if source.kind == SourceKind::Managed {
        "Library Folder".to_owned()
    } else {
        source.name.clone()
    }
}

fn icon_of(source: &Source) -> icons::Icon {
    match (source.kind, source.status) {
        (_, SourceStatus::Offline) => icons::WARNING,
        (SourceKind::Managed, _) => icons::LIBRARY,
        (SourceKind::Linked, _) => icons::FOLDER,
    }
}

/// The path, size and state of a source, in one line.
fn details(source: &Source) -> String {
    let mut parts = vec![
        source.path.display(),
        format::items(source.file_count),
        format::bytes(source.total_bytes),
    ];
    match source.status {
        SourceStatus::Offline => parts.push("not connected".to_owned()),
        _ if source.problem_count > 0 => {
            parts.push(format::count(source.problem_count, "problem", "problems"));
        }
        _ => {}
    }
    if let Some(scanned) = source.scanned_ms {
        parts.push(format!("checked {}", format::ago(scanned)));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(relpath: &str, children: Vec<FolderNode>) -> FolderNode {
        FolderNode {
            source: SourceId(1),
            relpath: PathBytes::from(std::path::Path::new(relpath)),
            name: relpath.rsplit('/').next().unwrap_or_default().to_owned(),
            direct: 0,
            total: 0,
            children,
        }
    }

    #[test]
    fn finds_a_folder_by_its_path_and_not_by_a_prefix() {
        let root = node(
            "",
            vec![
                node("2024", vec![node("2024/05", Vec::new())]),
                node("2024 trip", Vec::new()),
            ],
        );
        let path = |p: &str| PathBytes::from(std::path::Path::new(p));
        assert_eq!(
            find(root.clone(), &path("2024/05")).map(|n| n.name),
            Some("05".into())
        );
        assert_eq!(
            find(root.clone(), &path("2024 trip")).map(|n| n.name),
            Some("2024 trip".into())
        );
        assert!(find(root, &path("2023")).is_none());
    }
}
