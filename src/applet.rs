//! The panel button and its menu.
use crate::engine::{Command, LoginRestore, Row, State, Target};
use crate::model::validate_name;
use crate::text;
use crate::wayland::APP_ID;
use cosmic::app::{Core, Task};
use cosmic::iced::window::Id;
use cosmic::iced::{Alignment, Length, Limits, Rectangle, Subscription};
use cosmic::surface::action::{app_popup, destroy_popup};
use cosmic::widget::{self, Column, Row as Line, button, divider, dropdown::popup_dropdown, icon};
use cosmic::{Application, Element};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const ICON: &[u8] = include_bytes!("../resources/io.github.NikolayBalkandzhiyski.CosmicSessionManager-symbolic.svg");
const SEARCH_FROM: usize = 6;

/// A step that waits for the user.
#[derive(Clone, Debug, PartialEq, Default)]
enum Editing {
    #[default]
    Nothing,
    New(String),
    Rename(String, String),
    Delete(String),
    CloseAll,
}

#[derive(Clone, Debug)]
pub enum Message {
    Surface(cosmic::surface::Action<Message>),
    PopupClosed(Id),
    Refresh,
    Search(String),
    Edit(u8, String),
    Typed(String),
    Confirm,
    Cancel,
    Do(Command),
    LoginChoice(usize),
}

const NEW: u8 = 0;
const RENAME: u8 = 1;
const DELETE: u8 = 2;
const CLOSE_ALL: u8 = 3;

pub struct Flags {
    pub state: Arc<Mutex<State>>,
    pub commands: Sender<Command>,
    /// Show the menu in an ordinary window, for trying it out.
    pub preview: bool,
}

pub struct App {
    core: Core,
    popup: Option<Id>,
    flags: Flags,
    state: State,
    editing: Editing,
    search: String,
    login_labels: Vec<String>,
    login_values: Vec<LoginRestore>,
    input: widget::Id,
}

impl App {
    fn send(&self, command: Command) {
        let _ = self.flags.commands.send(command);
    }

    fn refresh(&mut self) {
        if let Ok(state) = self.flags.state.lock() {
            self.state = state.clone();
        }
        self.login_labels = vec!["Off".into(), "Last session".into()];
        self.login_values = vec![LoginRestore::Off, LoginRestore::Last];
        for c in &self.state.configs {
            self.login_labels.push(c.name.clone());
            self.login_values.push(LoginRestore::Config(c.id.clone()));
        }
    }

    fn name_problem(&self) -> Option<&'static str> {
        let (name, except) = match &self.editing {
            Editing::New(n) => (n, None),
            Editing::Rename(id, n) => (n, Some(id)),
            _ => return None,
        };
        let others = self.state.configs.iter().filter(|c| Some(&c.id) != except).map(|c| c.name.as_str());
        validate_name(name, others).err().map(text::name_error)
    }

    fn suggestion(&self) -> String {
        (1..)
            .map(|n| format!("Session {n}"))
            .find(|s| self.state.configs.iter().all(|c| !c.name.eq_ignore_ascii_case(s)))
            .unwrap_or_default()
    }

    fn icon_button<'a>(name: &'static str, tip: &'static str, message: Option<Message>) -> Element<'a, Message> {
        let button = button::icon(icon::from_name(name).size(16).handle()).on_press_maybe(message);
        widget::tooltip(button, widget::text::caption(tip), widget::tooltip::Position::Top).into()
    }

    fn name_field<'a>(&'a self, value: &'a str) -> Element<'a, Message> {
        let problem = self.name_problem();
        let mut column = Column::new().spacing(4).push(
            Line::new()
                .spacing(8)
                .align_y(Alignment::Center)
                .push(
                    widget::text_input("Name", value)
                        .id(self.input.clone())
                        .on_input(Message::Typed)
                        .on_submit(|_| Message::Confirm)
                        .width(Length::Fill),
                )
                .push(button::suggested("Save").on_press_maybe(problem.is_none().then_some(Message::Confirm)))
                .push(button::standard("Cancel").on_press(Message::Cancel)),
        );
        if let Some(problem) = problem {
            column = column.push(widget::text::caption(problem));
        }
        column.into()
    }

    fn row<'a>(&'a self, row: &'a Row, target: Target) -> Element<'a, Message> {
        if let Editing::Rename(id, value) = &self.editing {
            if *id == row.id && target != Target::Last {
                return self.name_field(value);
            }
        }
        if matches!(&self.editing, Editing::Delete(id) if *id == row.id && target != Target::Last) {
            return Line::new()
                .spacing(8)
                .align_y(Alignment::Center)
                .push(widget::text::body(format!("Delete {}?", row.name)).width(Length::Fill))
                .push(button::standard("Cancel").on_press(Message::Cancel))
                .push(button::destructive("Delete").on_press(Message::Confirm))
                .into();
        }
        let running = self.state.running.as_ref();
        let idle = running.is_none();
        let act = |command: Command| idle.then_some(Message::Do(command));
        let mut note = match running {
            Some((t, p)) if *t == target => format!("Placed {} of {}", p.placed, p.total),
            _ => format!(
                "{} · {} · {}",
                text::count(row.windows, "window"),
                text::count(row.monitors, "monitor"),
                when(row.saved_at)
            ),
        };
        if let Some((t, message)) = &self.state.result {
            if *t == target {
                note = message.clone();
            }
        }
        let title = if self.state.login_restore == login_value(&target) {
            format!("★ {}", row.name)
        } else {
            row.name.clone()
        };
        let mut line = Line::new().spacing(2).align_y(Alignment::Center).push(
            Column::new()
                .width(Length::Fill)
                .push(widget::text::body(title))
                .push(widget::text::caption(note)),
        );
        if running.is_some_and(|(t, _)| *t == target) {
            return line
                .push(Self::icon_button(
                    "view-restore-symbolic",
                    "Rearrange to saved positions",
                    Some(Message::Do(Command::Rearrange(target.clone()))),
                ))
                .push(button::standard("Stop").on_press(Message::Do(Command::Stop)))
                .into();
        }
        if target != Target::Last {
            if self.state.undo.as_ref() == Some(&row.id) {
                line = line.push(button::link("Undo").on_press(Message::Do(Command::Undo)));
            }
            line = line.push(Self::icon_button(
                "document-save-symbolic",
                "Save current state",
                act(Command::Overwrite(row.id.clone())),
            ));
        }
        line = line
            .push(Self::icon_button(
                "media-playback-start-symbolic",
                "Reopen saved apps",
                act(Command::Reopen(target.clone())),
            ))
            .push(Self::icon_button(
                "view-restore-symbolic",
                "Rearrange to saved positions",
                Some(Message::Do(Command::Rearrange(target.clone()))),
            ));
        if target != Target::Last {
            line = line
                .push(Self::icon_button(
                    "edit-symbolic",
                    "Rename",
                    Some(Message::Edit(RENAME, row.id.clone())),
                ))
                .push(Self::icon_button(
                    "user-trash-symbolic",
                    "Delete",
                    idle.then(|| Message::Edit(DELETE, row.id.clone())),
                ));
        }
        line.into()
    }

    fn menu(&self) -> Element<'_, Message> {
        let state = &self.state;
        let mut header = Line::new().spacing(8).align_y(Alignment::Center);
        header = if state.configs.len() >= SEARCH_FROM {
            header.push(widget::search_input("Search…", &self.search).on_input(Message::Search).width(Length::Fill))
        } else {
            header.push(widget::text::title4("Sessions").width(Length::Fill))
        };
        header = header.push(button::suggested("Save new").on_press(Message::Edit(NEW, String::new())));

        let mut column = Column::new().spacing(8).padding(12).push(header);
        if let Editing::New(value) = &self.editing {
            column = column.push(self.name_field(value));
        }
        for warning in &state.warnings {
            column = column.push(widget::text::caption(warning.clone()));
        }
        if let Some(last) = &state.last {
            column = column.push(self.row(last, Target::Last));
        }
        column = column.push(divider::horizontal::default());

        let search = self.search.to_lowercase();
        let mut list = Column::new().spacing(8);
        for c in state.configs.iter().filter(|c| c.name.to_lowercase().contains(&search)) {
            list = list.push(self.row(c, Target::Config(c.id.clone())));
        }
        if state.configs.is_empty() {
            list = list.push(widget::text::body("Nothing saved yet. Arrange your windows, then press Save new."));
        }
        column = column.push(widget::container(widget::scrollable(list)).max_height(360.0));
        column = column.push(divider::horizontal::default());

        let selected = self.login_values.iter().position(|v| *v == state.login_restore);
        column = column.push(
            Line::new()
                .align_y(Alignment::Center)
                .push(widget::text::body("Restore at login").width(Length::Fill))
                .push(popup_dropdown(
                    &self.login_labels[..],
                    selected,
                    Message::LoginChoice,
                    self.popup.unwrap_or(Id::NONE),
                    Message::Surface,
                    |m| m,
                )),
        );
        column = column.push(if self.editing == Editing::CloseAll {
            Element::from(
                Line::new()
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .push(
                        widget::text::body(format!("Close {}?", text::count(state.open_windows, "window")))
                            .width(Length::Fill),
                    )
                    .push(button::standard("Cancel").on_press(Message::Cancel))
                    .push(button::destructive("Close").on_press(Message::Confirm)),
            )
        } else {
            button::link("Close all open windows")
                .on_press_maybe((state.open_windows > 0).then(|| Message::Edit(CLOSE_ALL, String::new())))
                .into()
        });
        column.into()
    }
}

fn login_value(target: &Target) -> LoginRestore {
    match target {
        Target::Last => LoginRestore::Last,
        Target::Config(id) => LoginRestore::Config(id.clone()),
    }
}

/// "3 min ago" style, which needs no time zone.
fn when(saved_at: u64) -> String {
    let age = (crate::platform::now() as u64).saturating_sub(saved_at);
    match age {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", age / 60),
        3600..86400 => format!("{} h ago", age / 3600),
        _ => format!("{} ago", text::count((age / 86400) as usize, "day")),
    }
}

impl Application for App {
    type Executor = cosmic::SingleThreadExecutor;
    type Flags = Flags;
    type Message = Message;
    const APP_ID: &'static str = APP_ID;

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(core: Core, flags: Flags) -> (Self, Task<Message>) {
        let mut app = Self {
            core,
            popup: None,
            flags,
            state: State::default(),
            editing: Editing::Nothing,
            search: String::new(),
            login_labels: Vec::new(),
            login_values: Vec::new(),
            input: widget::Id::unique(),
        };
        app.refresh();
        (app, Task::none())
    }

    fn on_close_requested(&self, id: Id) -> Option<Message> {
        Some(Message::PopupClosed(id))
    }

    fn subscription(&self) -> Subscription<Message> {
        if self.popup.is_some() || self.flags.preview {
            cosmic::iced::time::every(Duration::from_millis(300)).map(|_| Message::Refresh)
        } else {
            Subscription::none()
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Surface(action) => {
                self.refresh();
                return cosmic::task::message(cosmic::Action::Surface(action));
            }
            Message::PopupClosed(id) => {
                if self.popup == Some(id) {
                    self.popup = None;
                    self.editing = Editing::Nothing;
                    self.search.clear();
                    self.send(Command::ClearNotices);
                }
            }
            Message::Refresh => self.refresh(),
            Message::Search(text) => self.search = text,
            Message::Edit(what, id) => {
                let name = self.state.configs.iter().find(|c| c.id == id).map(|c| c.name.clone());
                self.editing = match what {
                    NEW => Editing::New(self.suggestion()),
                    RENAME => Editing::Rename(id, name.unwrap_or_default()),
                    DELETE => Editing::Delete(id),
                    _ => Editing::CloseAll,
                };
                return widget::text_input::focus(self.input.clone());
            }
            Message::Typed(value) => match &mut self.editing {
                Editing::New(name) | Editing::Rename(_, name) => *name = value,
                _ => {}
            },
            Message::Confirm => {
                if self.name_problem().is_some() {
                    return Task::none();
                }
                match std::mem::take(&mut self.editing) {
                    Editing::New(name) => self.send(Command::SaveNew(name)),
                    Editing::Rename(id, name) => self.send(Command::Rename(id, name)),
                    Editing::Delete(id) => self.send(Command::Delete(id)),
                    Editing::CloseAll => self.send(Command::CloseAll),
                    Editing::Nothing => {}
                }
            }
            Message::Cancel => self.editing = Editing::Nothing,
            Message::Do(command) => self.send(command),
            Message::LoginChoice(i) => {
                if let Some(value) = self.login_values.get(i) {
                    self.send(Command::SetLoginRestore(value.clone()));
                }
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        if self.flags.preview {
            return widget::container(self.menu()).width(460.0).into();
        }
        let popup = self.popup;
        let handle = icon::from_svg_bytes(ICON).symbolic(true);
        let button = self.core.applet.icon_button_from_handle(handle).on_press_with_rectangle(
            move |offset, bounds| {
                if let Some(id) = popup {
                    return Message::Surface(destroy_popup(id));
                }
                Message::Surface(app_popup::<App>(
                    |_| Default::default(),
                    move |app: &mut App| {
                        let id = Id::unique();
                        app.popup = Some(id);
                        let mut settings = app.core.applet.get_popup_settings(
                            app.core.main_window_id().unwrap(),
                            id,
                            None,
                            None,
                            None,
                        );
                        settings.positioner.anchor_rect = Rectangle {
                            x: (bounds.x - offset.x) as i32,
                            y: (bounds.y - offset.y) as i32,
                            width: bounds.width as i32,
                            height: bounds.height as i32,
                        };
                        settings
                    },
                    Some(Box::new(|app: &App| {
                        let container = app.core.applet.popup_container(app.menu()).limits(
                            Limits::NONE.min_width(460.0).max_width(460.0).min_height(1.0).max_height(700.0),
                        );
                        Element::from(container).map(cosmic::Action::App)
                    })),
                ))
            },
        );
        self.core
            .applet
            .applet_tooltip::<Message>(button, "Sessions", popup.is_some(), Message::Surface, None)
            .into()
    }

    fn view_window(&self, _id: Id) -> Element<'_, Message> {
        widget::text("").into()
    }

    fn style(&self) -> Option<cosmic::iced::theme::Style> {
        (!self.flags.preview).then(cosmic::applet::style)
    }
}
