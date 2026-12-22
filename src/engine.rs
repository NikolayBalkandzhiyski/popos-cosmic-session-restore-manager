//! Everything the applet does, apart from drawing the menu.
use crate::desktop::Desktop;
use crate::model::{Configuration, SavedWin, Snapshot, validate_name};
use crate::run::{Mode, Progress, Run};
use crate::session::{SessionRecord, rotate};
use crate::store::{Store, new_id, write_atomic};
use crate::text;
use std::collections::{BTreeSet, HashMap};
use std::fs::{File, OpenOptions};
use std::path::PathBuf;

const SAVE_EVERY: f64 = 10.0;
const REWRITE_EVERY: f64 = 60.0;
const MONITOR_PAUSE: f64 = 60.0;
const MONITORS_STABLE: f64 = 5.0;
const TAKE_OVER: f64 = 5.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Last,
    Config(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LoginRestore {
    #[default]
    Off,
    Last,
    Config(String),
}

impl LoginRestore {
    pub fn parse(s: &str) -> Self {
        match s {
            "last" => Self::Last,
            s => s.strip_prefix("config:").map_or(Self::Off, |id| Self::Config(id.into())),
        }
    }

    pub fn to_setting(&self) -> String {
        match self {
            Self::Off => "off".into(),
            Self::Last => "last".into(),
            Self::Config(id) => format!("config:{id}"),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Command {
    SaveNew(String),
    Overwrite(String),
    Undo,
    ClearNotices,
    Rename(String, String),
    Delete(String),
    Reopen(Target),
    Rearrange(Target),
    Stop,
    CloseAll,
    SetLoginRestore(LoginRestore),
    ShuttingDown(bool),
}

pub trait Settings {
    fn login_restore(&self) -> LoginRestore;
    fn set_login_restore(&mut self, value: &LoginRestore);
}

#[derive(Clone, Debug, Default)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub windows: usize,
    pub monitors: usize,
    pub saved_at: u64,
}

impl Row {
    fn new(id: &str, name: &str, windows: &[SavedWin], saved_at: u64) -> Self {
        let monitors: BTreeSet<&str> = windows.iter().map(|w| w.monitor.connector.as_str()).collect();
        Self {
            id: id.into(),
            name: name.into(),
            windows: windows.len(),
            monitors: monitors.len(),
            saved_at,
        }
    }
}

/// What the menu shows.
#[derive(Clone, Debug, Default)]
pub struct State {
    pub configs: Vec<Row>,
    pub last: Option<Row>,
    pub login_restore: LoginRestore,
    pub open_windows: usize,
    pub running: Option<(Target, Progress)>,
    pub result: Option<(Target, String)>,
    pub undo: Option<String>,
    pub warnings: Vec<String>,
}

struct Active {
    target: Target,
    mode: Mode,
    run: Run,
    stopped: bool,
    _lock: File,
}

pub struct Engine<D: Desktop> {
    pub desktop: D,
    store: Store,
    runtime: PathBuf,
    login_id: String,
    settings: Box<dyn Settings + Send>,
    /// Held by the one instance that auto-saves and restores at login.
    primary: Option<File>,
    record: SessionRecord,
    written: String,
    written_at: f64,
    checked_at: f64,
    monitors: (String, f64),
    pause_until: f64,
    login_pending: bool,
    shutting_down: bool,
    held: Option<BTreeSet<u64>>,
    active: Option<Active>,
    /// A rearrange that waits for another instance to stop its restore, and until when.
    queued: Option<(Target, f64)>,
    result: Option<(Target, String)>,
    undo: Option<Configuration>,
    desktop_ids: HashMap<String, Option<String>>,
    warning: Option<String>,
}

fn lock(path: PathBuf) -> Option<File> {
    let file = OpenOptions::new().create(true).write(true).truncate(false).open(path).ok()?;
    file.try_lock().ok()?;
    Some(file)
}

impl<D: Desktop> Engine<D> {
    pub fn new(desktop: D, store: Store, runtime: PathBuf, login_id: String, settings: Box<dyn Settings + Send>) -> Self {
        Self {
            desktop,
            store,
            runtime,
            login_id,
            settings,
            primary: None,
            record: SessionRecord::default(),
            written: String::new(),
            written_at: 0.0,
            checked_at: 0.0,
            monitors: (String::new(), 0.0),
            pause_until: 0.0,
            login_pending: false,
            shutting_down: false,
            held: None,
            active: None,
            queued: None,
            result: None,
            undo: None,
            desktop_ids: HashMap::new(),
            warning: None,
        }
    }

    fn marker(&self) -> PathBuf {
        self.runtime.join("cosmic-session-manager.login")
    }

    fn last(&self) -> Option<SessionRecord> {
        self.store.read(&self.store.state_path("last.json"))
    }

    fn config(&self, id: &str) -> Option<Configuration> {
        self.store.list().0.into_iter().find(|c| c.id == id)
    }

    fn report<T, E: std::fmt::Display>(&mut self, r: Result<T, E>, what: &str) {
        if let Err(e) = r {
            self.warning = Some(format!("Could not {what}: {e}"));
        }
    }

    fn saved_windows(&mut self, snap: &Snapshot) -> Vec<SavedWin> {
        snap.windows
            .iter()
            .map(|w| {
                let desktop_id = match self.desktop_ids.get(&w.app) {
                    Some(id) => id.clone(),
                    None => {
                        let id = self.desktop.desktop_id(&w.app);
                        self.desktop_ids.insert(w.app.clone(), id.clone());
                        id
                    }
                };
                SavedWin {
                    app: w.app.clone(),
                    title: w.title.clone(),
                    monitor: snap.monitors.get(w.monitor).cloned().unwrap_or_default(),
                    workspace: w.workspace,
                    states: w.states,
                    desktop_id,
                }
            })
            .collect()
    }

    /// Takes over auto-saving. At a new login the previous session becomes "Last session".
    fn become_primary(&mut self, now: f64) {
        let Some(file) = lock(self.runtime.join("cosmic-session-manager.lock")) else {
            return;
        };
        self.primary = Some(file);
        let current = self.store.state_path("current.json");
        if std::fs::read_to_string(self.marker()).is_ok_and(|m| m == self.login_id) {
            self.record = self.store.read(&current).unwrap_or_default();
            return;
        }
        let (last, fresh) = rotate(self.store.read(&current), self.last(), now);
        if let Some(last) = &last {
            let r = self.store.write(&self.store.state_path("last.json"), last);
            self.report(r, "keep the last session");
        }
        self.record = fresh;
        let r = self.store.write(&current, &self.record);
        self.report(r, "start a new session record");
        let _ = std::fs::remove_file(self.store.state_path("hold"));
        let r = write_atomic(&self.marker(), self.login_id.as_bytes());
        self.report(r, "remember this login");
        self.login_pending = true;
    }

    /// Written to ask whichever instance is restoring to stop.
    fn stop_request(&self) -> PathBuf {
        self.runtime.join("cosmic-session-manager.stop")
    }

    fn start(&mut self, target: Target, mode: Mode, now: f64) {
        if let Some(active) = &mut self.active {
            if mode != Mode::Rearrange {
                return;
            }
            // Rearranging doesn't wait for apps that are still missing.
            active.run.stop();
            active.run.step(&mut self.desktop, now);
            self.active = None;
        }
        let Ok(snap) = self.desktop.snapshot() else {
            return;
        };
        let key = snap.monitor_key();
        let windows = match &target {
            Target::Config(id) => self.config(id).map(|c| c.windows),
            Target::Last => self.last().map(|l| {
                if mode == Mode::Rearrange { l.all_places(&key) } else { l.targets(&key) }
            }),
        };
        let Some(windows) = windows else {
            return;
        };
        let Some(lock) = lock(self.runtime.join("cosmic-session-manager.run")) else {
            if mode == Mode::Rearrange && self.queued.is_none() {
                let r = write_atomic(&self.stop_request(), b"");
                self.report(r, "stop the other restore");
                self.queued = Some((target, now + TAKE_OVER));
            } else {
                self.result = Some((target, "Another restore is still running".into()));
            }
            return;
        };
        let _ = std::fs::remove_file(self.stop_request());
        self.result = None;
        let run = Run::new(windows, mode, &snap, now);
        self.active = Some(Active { target, mode, run, stopped: false, _lock: lock });
    }

    pub fn handle(&mut self, command: Command, now: f64) {
        match command {
            Command::SaveNew(name) => {
                let (configs, _) = self.store.list();
                let Ok(name) = validate_name(&name, configs.iter().map(|c| c.name.as_str())) else {
                    return;
                };
                self.save(new_id(), name, now);
            }
            Command::Overwrite(id) => {
                if let Some(old) = self.config(&id) {
                    if self.save(id, old.name.clone(), now) {
                        self.undo = Some(old);
                    }
                }
            }
            Command::Undo => {
                if let Some(old) = self.undo.take() {
                    let r = self.store.save(&old);
                    self.report(r, "undo");
                    self.result = None;
                }
            }
            Command::ClearNotices => {
                self.undo = None;
                self.result = None;
                self.warning = None;
            }
            Command::Rename(id, name) => {
                let (configs, _) = self.store.list();
                let others = configs.iter().filter(|c| c.id != id).map(|c| c.name.as_str());
                if let (Ok(name), Some(mut config)) =
                    (validate_name(&name, others), configs.iter().find(|c| c.id == id).cloned())
                {
                    config.name = name;
                    let r = self.store.save(&config);
                    self.report(r, "rename");
                }
            }
            Command::Delete(id) => {
                let r = self.store.delete(&id);
                self.report(r, "delete");
                if self.settings.login_restore() == LoginRestore::Config(id) {
                    self.settings.set_login_restore(&LoginRestore::Off);
                }
            }
            Command::Reopen(target) => self.start(target, Mode::Reopen, now),
            Command::Rearrange(target) => self.start(target, Mode::Rearrange, now),
            Command::Stop => {
                if let Some(active) = &mut self.active {
                    active.stopped = true;
                    active.run.stop();
                }
            }
            Command::CloseAll => {
                let r = write_atomic(&self.store.state_path("hold"), b"");
                self.report(r, "keep the session list");
                if let Ok(snap) = self.desktop.snapshot() {
                    for w in snap.windows {
                        self.desktop.close(w.id);
                    }
                }
            }
            Command::SetLoginRestore(value) => self.settings.set_login_restore(&value),
            Command::ShuttingDown(yes) => self.shutting_down = yes,
        }
    }

    fn save(&mut self, id: String, name: String, now: f64) -> bool {
        self.desktop_ids.clear();
        let snap = match self.desktop.snapshot() {
            Ok(s) => s,
            Err(e) => {
                self.warning = Some(format!("Could not read the windows: {e}"));
                return false;
            }
        };
        let windows = self.saved_windows(&snap);
        let cannot: BTreeSet<String> =
            windows.iter().filter(|w| w.desktop_id.is_none()).map(|w| w.app.clone()).collect();
        let message = text::saved(windows.len(), &cannot.into_iter().collect::<Vec<_>>());
        let config = Configuration { version: 1, id: id.clone(), name, saved_at: now as u64, windows };
        match self.store.save(&config) {
            Ok(()) => {
                self.undo = None;
                self.result = Some((Target::Config(id), message));
                true
            }
            Err(e) => {
                self.warning = Some(format!("Could not save: {e}"));
                false
            }
        }
    }

    fn auto_save(&mut self, snap: &Snapshot, key: &str, now: f64) {
        let hold = self.store.state_path("hold");
        let keep_open = hold.exists();
        if keep_open {
            let ids: BTreeSet<u64> = snap.windows.iter().map(|w| w.id).collect();
            match &self.held {
                None => self.held = Some(ids),
                Some(known) if !ids.is_subset(known) => {
                    let _ = std::fs::remove_file(hold);
                    self.held = None;
                }
                Some(_) => {}
            }
        } else {
            self.held = None;
        }
        // Another instance may be moving windows right now.
        let busy = self.active.is_some() || lock(self.runtime.join("cosmic-session-manager.run")).is_none();
        if busy || self.shutting_down || now < self.pause_until || now - self.checked_at < SAVE_EVERY {
            return;
        }
        self.checked_at = now;
        let windows = self.saved_windows(snap);
        self.record.observe(&windows, key, now, keep_open);
        let content = format!(
            "{:?}{:?}",
            self.record.open.iter().map(|e| &e.win).collect::<Vec<_>>(),
            self.record.places.values().flatten().map(|e| &e.win).collect::<Vec<_>>()
        );
        if content != self.written || now - self.written_at >= REWRITE_EVERY {
            let r = self.store.write(&self.store.state_path("current.json"), &self.record);
            if r.is_ok() {
                self.written = content;
                self.written_at = now;
            }
            self.report(r, "save the session");
        }
    }

    pub fn tick(&mut self, now: f64) -> State {
        if self.primary.is_none() {
            self.become_primary(now);
        }
        let snap = self.desktop.snapshot();
        let mut open_windows = 0;
        if let Ok(snap) = &snap {
            open_windows = snap.windows.len();
            let key = snap.monitor_key();
            if key != self.monitors.0 {
                if !self.monitors.0.is_empty() {
                    self.pause_until = now + MONITOR_PAUSE;
                }
                self.monitors = (key.clone(), now);
            }
            if self.login_pending && !key.is_empty() && now - self.monitors.1 >= MONITORS_STABLE {
                self.login_pending = false;
                match self.settings.login_restore() {
                    LoginRestore::Off => {}
                    LoginRestore::Last => self.start(Target::Last, Mode::Login, now),
                    LoginRestore::Config(id) => self.start(Target::Config(id), Mode::Login, now),
                }
            }
        }

        if let Some((target, until)) = self.queued.clone() {
            if lock(self.runtime.join("cosmic-session-manager.run")).is_some() || now >= until {
                self.start(target, Mode::Rearrange, now);
                self.queued = None;
            }
        }
        let asked_to_stop = self.active.is_some() && self.stop_request().exists();
        if asked_to_stop {
            let _ = std::fs::remove_file(self.stop_request());
        }
        if let Some(active) = &mut self.active {
            if asked_to_stop {
                active.stopped = true;
                active.run.stop();
            }
            let p = active.run.step(&mut self.desktop, now);
            if p.done {
                let message = text::finished(active.mode, &p, active.stopped);
                self.result = Some((active.target.clone(), message));
                self.active = None;
            }
        }

        if self.primary.is_some() {
            if let Ok(snap) = &snap {
                if !snap.monitors.is_empty() && !self.login_pending {
                    self.auto_save(snap, &snap.monitor_key(), now);
                }
            }
        }
        self.state(open_windows, now, snap.err())
    }

    fn state(&self, open_windows: usize, now: f64, error: Option<String>) -> State {
        let (configs, broken) = self.store.list();
        let key = &self.monitors.0;
        let last = self.last().map(|l| Row::new("", "Last session", &l.targets(key), l.saved_at as u64));
        let mut warnings: Vec<String> = error.into_iter().chain(self.warning.clone()).collect();
        if !broken.is_empty() {
            warnings.push(format!("Unreadable saved files: {}", broken.join(", ")));
        }
        State {
            configs: configs.iter().map(|c| Row::new(&c.id, &c.name, &c.windows, c.saved_at)).collect(),
            last: last.filter(|r| r.windows > 0),
            login_restore: self.settings.login_restore(),
            open_windows,
            running: self.active.as_ref().map(|a| (a.target.clone(), a.run.progress(now))),
            result: self.result.clone(),
            undo: self.undo.as_ref().map(|c| c.id.clone()),
            warnings,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::sim::Sim;
    use crate::store::tests::temp_store;

    struct Fixed(LoginRestore);
    impl Settings for Fixed {
        fn login_restore(&self) -> LoginRestore {
            self.0.clone()
        }
        fn set_login_restore(&mut self, v: &LoginRestore) {
            self.0 = v.clone();
        }
    }

    struct World {
        root: PathBuf,
    }

    impl World {
        fn new() -> Self {
            let root = temp_store().config_dir.parent().unwrap().to_path_buf();
            std::fs::create_dir_all(root.join("run")).unwrap();
            Self { root }
        }
        fn engine(&self, sim: Sim, login: &str, restore: LoginRestore) -> Engine<Sim> {
            let store = Store {
                config_dir: self.root.join("config"),
                state_dir: self.root.join("state"),
                trash_dir: self.root.join("trash"),
            };
            Engine::new(sim, store, self.root.join("run"), login.into(), Box::new(Fixed(restore)))
        }
    }

    fn desk() -> Sim {
        let mut sim = Sim::new(&["eDP-1"], 4);
        sim.open("a", "one", 0, 1);
        sim.open("b", "two", 0, 2);
        sim
    }

    fn run(engine: &mut Engine<Sim>, from: u32, to: u32) -> State {
        let mut state = State::default();
        for t in from..=to {
            state = engine.tick(t as f64);
        }
        state
    }

    #[test]
    fn save_overwrite_undo_rename_delete() {
        let world = World::new();
        let mut e = world.engine(desk(), "1", LoginRestore::Off);
        e.handle(Command::SaveNew(" Work ".into()), 1.0);
        e.handle(Command::SaveNew("work".into()), 2.0);
        let s = run(&mut e, 3, 3);
        assert_eq!((s.configs.len(), s.configs[0].name.as_str(), s.configs[0].windows), (1, "Work", 2));
        let id = s.configs[0].id.clone();
        e.desktop.open("c", "three", 0, 0);
        e.handle(Command::Overwrite(id.clone()), 4.0);
        let s = run(&mut e, 4, 4);
        assert_eq!((s.configs[0].windows, s.undo.as_ref()), (3, Some(&id)));
        e.handle(Command::Undo, 5.0);
        e.handle(Command::Rename(id.clone(), "Home".into()), 5.0);
        let s = run(&mut e, 5, 5);
        assert_eq!((s.configs[0].windows, s.configs[0].name.as_str()), (2, "Home"));
        e.handle(Command::SetLoginRestore(LoginRestore::Config(id.clone())), 6.0);
        e.handle(Command::Delete(id), 6.0);
        let s = run(&mut e, 6, 6);
        assert!(s.configs.is_empty() && s.login_restore == LoginRestore::Off);
    }

    #[test]
    fn second_worker_does_not_autosave() {
        let world = World::new();
        let mut first = world.engine(desk(), "1", LoginRestore::Off);
        run(&mut first, 0, 20);
        let mut second = world.engine(Sim::new(&["eDP-1"], 4), "1", LoginRestore::Off);
        run(&mut second, 21, 60);
        assert!(first.primary.is_some() && second.primary.is_none());
        drop(first);
        run(&mut second, 61, 61);
        assert!(second.primary.is_some());
    }

    #[test]
    fn login_restore_runs_once_per_login() {
        let world = World::new();
        let mut before = world.engine(desk(), "1", LoginRestore::Off);
        run(&mut before, 0, 400);
        drop(before);
        // New login: apps came up on the first workspace.
        let mut sim = Sim::new(&["eDP-1"], 4);
        let a = sim.open("a", "one", 0, 0);
        let mut after = world.engine(sim, "2", LoginRestore::Last);
        let s = run(&mut after, 1000, 1012);
        assert_eq!(s.last.as_ref().map(|l| l.windows), Some(2));
        assert_eq!(after.desktop.window(a).workspace, 1);
        run(&mut after, 1013, 1040);
        assert_eq!(after.desktop.launched, vec![("b".into(), false)]);
        drop(after);
        // The panel restarts: same login, nothing moves.
        let mut sim = Sim::new(&["eDP-1"], 4);
        let a = sim.open("a", "one", 0, 3);
        let mut again = world.engine(sim, "2", LoginRestore::Last);
        run(&mut again, 1100, 1140);
        assert_eq!(again.desktop.window(a).workspace, 3);
        assert!(again.desktop.launched.is_empty());
    }

    #[test]
    fn reopen_last_session_long_after_login() {
        let world = World::new();
        let mut before = world.engine(desk(), "1", LoginRestore::Off);
        run(&mut before, 0, 400);
        drop(before);
        let mut after = world.engine(Sim::new(&["eDP-1"], 4), "2", LoginRestore::Off);
        run(&mut after, 1000, 2000);
        after.handle(Command::Reopen(Target::Last), 2000.0);
        run(&mut after, 2001, 2002);
        assert_eq!(after.desktop.launched.len(), 2);
    }

    #[test]
    fn rearrange_does_not_wait_for_a_missing_app() {
        let world = World::new();
        let mut e = world.engine(desk(), "1", LoginRestore::Off);
        e.handle(Command::SaveNew("w".into()), 1.0);
        let id = run(&mut e, 1, 1).configs[0].id.clone();
        // "b" is closed and never comes up; "a" is elsewhere.
        e.desktop.shut(2);
        e.desktop.move_to(1, 0, 3);
        e.handle(Command::Reopen(Target::Config(id.clone())), 2.0);
        assert!(run(&mut e, 2, 10).running.is_some());
        e.handle(Command::Rearrange(Target::Config(id.clone())), 11.0);
        assert!(run(&mut e, 11, 14).running.is_none());
        assert_eq!(e.desktop.window(1).workspace, 1);

        // The same when the applet on another panel is the one restoring.
        let mut sim = desk();
        sim.shut(2);
        sim.move_to(1, 0, 3);
        let mut other = world.engine(sim, "1", LoginRestore::Off);
        e.handle(Command::Reopen(Target::Config(id.clone())), 20.0);
        run(&mut e, 20, 25);
        other.handle(Command::Rearrange(Target::Config(id)), 26.0);
        run(&mut other, 26, 26);
        assert!(run(&mut e, 27, 27).running.is_none());
        run(&mut other, 28, 31);
        assert_eq!(other.desktop.window(1).workspace, 1);
        assert!(!other.stop_request().exists());
    }

    #[test]
    fn close_all_keeps_the_open_list() {
        let world = World::new();
        let mut e = world.engine(desk(), "1", LoginRestore::Off);
        run(&mut e, 0, 400);
        e.handle(Command::CloseAll, 401.0);
        assert_eq!(e.desktop.closed.len(), 2);
        run(&mut e, 402, 900);
        assert_eq!(e.record.targets(&e.monitors.0).len(), 2);
        // A new window ends the hold.
        e.desktop.open("c", "three", 0, 0);
        run(&mut e, 901, 1200);
        assert_eq!(e.record.targets(&e.monitors.0).len(), 1);
    }
}
