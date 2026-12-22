//! One "reopen", "rearrange" or "restore at login", advanced by calling `step`.
use crate::chrome;
use crate::desktop::Desktop;
use crate::matching::{pair, resolve_monitor};
use crate::model::{Open, SavedWin, Snapshot};
use std::collections::{BTreeMap, BTreeSet};

const SETTLE: f64 = 4.0;
const ANYWAY: f64 = 20.0;
const SIBLINGS: f64 = 20.0;
const TIMEOUT: f64 = 180.0;
const LOGIN_QUIET: f64 = 30.0;
const TRIES: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Starts apps that are not running and places only their new windows.
    Reopen,
    /// Places open windows and starts nothing.
    Rearrange,
    /// Places all windows, and after a while starts what is still missing.
    Login,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub placed: usize,
    pub total: usize,
    pub done: bool,
    /// Apps with windows that could not be opened or placed.
    pub failed: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Pending,
    Placed,
    Failed,
}

struct Target {
    win: SavedWin,
    window: Option<u64>,
    status: Status,
    tries: u32,
    waited: u32,
}

struct Seen {
    title: String,
    since: f64,
    first: f64,
}

struct Launch {
    at: f64,
    windows: usize,
    stopped: bool,
}

pub struct Run {
    mode: Mode,
    started: f64,
    targets: Vec<Target>,
    seen: BTreeMap<u64, Seen>,
    existing: BTreeSet<u64>,
    launches: BTreeMap<String, Launch>,
    stopped: bool,
    /// Workspaces (monitor, index) this run pinned.
    pins: BTreeSet<(usize, usize)>,
    opening: Option<Opening>,
}

/// A closed Chrome window that was asked for.
struct Opening {
    target: usize,
    at: f64,
    before: BTreeSet<u64>,
}

impl Run {
    pub fn new(mut wins: Vec<SavedWin>, mode: Mode, snap: &Snapshot, now: f64) -> Self {
        wins.sort_by(|a, b| a.workspace.cmp(&b.workspace));
        let existing: BTreeSet<u64> = snap.windows.iter().map(|w| w.id).collect();
        let seen = snap
            .windows
            .iter()
            .map(|w| (w.id, Seen { title: w.title.clone(), since: f64::MIN, first: f64::MIN }))
            .collect();
        match mode {
            // Apps that are running are left as they are.
            // Of Chrome, the windows that are missing can be opened again.
            Mode::Reopen => {
                let here = open_places(&wins, chrome::APP, snap);
                let mut i = 0;
                wins.retain(|t| {
                    i += 1;
                    if t.app == chrome::APP { !here.contains(&(i - 1)) } else { !snap.windows.iter().any(|w| w.app == t.app) }
                });
            }
            // Only as many places as there are open windows.
            Mode::Rearrange => {
                let apps: BTreeSet<String> = wins.iter().map(|w| w.app.clone()).collect();
                let keep: BTreeSet<usize> = apps.iter().flat_map(|app| open_places(&wins, app, snap)).collect();
                let mut i = 0;
                wins.retain(|_| {
                    i += 1;
                    keep.contains(&(i - 1))
                });
            }
            Mode::Login => {}
        }
        let targets = wins
            .into_iter()
            .map(|win| Target { win, window: None, status: Status::Pending, tries: 0, waited: 0 })
            .collect();
        Self { mode, started: now, targets, seen, existing, launches: BTreeMap::new(), stopped: false, pins: BTreeSet::new(), opening: None }
    }

    pub fn stop(&mut self) {
        self.stopped = true;
    }

    pub fn progress(&self, now: f64) -> Progress {
        let placed = self.targets.iter().filter(|t| t.status == Status::Placed).count();
        let done = self.stopped
            || now - self.started >= TIMEOUT
            || self.targets.iter().all(|t| t.status != Status::Pending);
        let failed: BTreeSet<String> = self
            .targets
            .iter()
            .filter(|t| t.status == Status::Failed || (done && !self.stopped && t.status != Status::Placed))
            .map(|t| t.win.app.clone())
            .collect();
        Progress { placed, total: self.targets.len(), done, failed: failed.into_iter().collect() }
    }

    pub fn step(&mut self, desktop: &mut dyn Desktop, now: f64) -> Progress {
        let so_far = self.progress(now);
        if so_far.done {
            self.finish(desktop);
            return so_far;
        }
        let Ok(snap) = desktop.snapshot() else {
            return so_far;
        };
        self.watch(&snap, now);
        self.assign(&snap, now);
        self.keep_gaps(desktop, &snap);
        self.place(desktop, &snap);
        if self.mode == Mode::Reopen || (self.mode == Mode::Login && now - self.started >= LOGIN_QUIET) {
            self.launch(desktop, &snap, now);
        }
        let p = self.progress(now);
        if p.done {
            self.finish(desktop);
        }
        p
    }

    /// Once the run is over: unpins what is in use by now and needs no pin.
    fn finish(&mut self, desktop: &mut dyn Desktop) {
        let Ok(snap) = desktop.snapshot() else {
            return;
        };
        for (monitor, workspace) in std::mem::take(&mut self.pins) {
            if snap.windows.iter().any(|w| (w.monitor, w.workspace) == (monitor, workspace)) {
                desktop.set_pinned(monitor, workspace, false);
            }
        }
    }

    /// COSMIC removes empty workspaces, which would shift the windows after them.
    /// Pins those that stay empty before a workspace that is needed.
    fn keep_gaps(&mut self, desktop: &mut dyn Desktop, snap: &Snapshot) {
        let homes: BTreeMap<u64, (usize, usize)> = self
            .targets
            .iter()
            .filter(|t| t.status != Status::Failed)
            .filter_map(|t| Some((t.window?, (resolve_monitor(&t.win.monitor, &snap.monitors)?, t.win.workspace))))
            .collect();
        // Where windows will be once all moves are done.
        let mut used: BTreeSet<(usize, usize)> = homes.values().copied().collect();
        used.extend(snap.windows.iter().filter(|w| !homes.contains_key(&w.id)).map(|w| (w.monitor, w.workspace)));
        for (monitor, &count) in snap.workspaces.iter().enumerate() {
            let last = homes.values().filter(|h| h.0 == monitor).map(|h| h.1).max().unwrap_or(0);
            for i in 0..last.min(count) {
                let kept = |m: usize| {
                    used.contains(&(m, i)) || snap.pinned.get(m).and_then(|p| p.get(i)).copied().unwrap_or(false)
                };
                let kept = if snap.linked { (0..snap.monitors.len()).any(kept) } else { kept(monitor) };
                if !kept {
                    desktop.set_pinned(monitor, i, true);
                    self.pins.insert((monitor, i));
                }
            }
        }
    }

    fn watch(&mut self, snap: &Snapshot, now: f64) {
        for w in &snap.windows {
            let s = self.seen.entry(w.id).or_insert_with(|| Seen { title: w.title.clone(), since: now, first: now });
            if s.title != w.title {
                s.title = w.title.clone();
                s.since = now;
            }
        }
        // A window that closed, such as a splash screen, gives its place back.
        let open: BTreeSet<u64> = snap.windows.iter().map(|w| w.id).collect();
        for t in &mut self.targets {
            if t.window.is_some_and(|id| !open.contains(&id)) {
                t.window = None;
                t.status = Status::Pending;
                t.tries = 0;
            }
        }
    }

    fn assign(&mut self, snap: &Snapshot, now: f64) {
        if let Some(o) = &self.opening {
            let new = snap.windows.iter().find(|w| w.app == chrome::APP && !o.before.contains(&w.id));
            if let Some(w) = new {
                self.targets[o.target].window = Some(w.id);
                self.opening = None;
            }
        }
        let apps: BTreeSet<String> = self.targets.iter().map(|t| t.win.app.clone()).collect();
        for app in apps {
            let taken: BTreeSet<u64> = self.targets.iter().filter_map(|t| t.window).collect();
            let free: Vec<&Open> = snap
                .windows
                .iter()
                .filter(|w| w.app == app && !taken.contains(&w.id))
                .filter(|w| self.mode != Mode::Reopen || !self.existing.contains(&w.id))
                .collect();
            let waiting: Vec<usize> = (0..self.targets.len())
                .filter(|&i| {
                    let t = &self.targets[i];
                    t.win.app == app && t.window.is_none() && t.status == Status::Pending
                })
                .collect();
            if free.is_empty() || waiting.is_empty() {
                continue;
            }
            let settled = free.iter().all(|w| {
                let s = &self.seen[&w.id];
                now - s.since >= SETTLE || now - s.first >= ANYWAY
            });
            if !settled {
                continue;
            }
            let first = free.iter().map(|w| self.seen[&w.id].first).fold(f64::MAX, f64::min);
            let total = self.targets.iter().filter(|t| t.win.app == app).count();
            if self.mode != Mode::Rearrange
                && total > 1
                && free.len() < waiting.len()
                && now - first.max(self.started) < SIBLINGS
            {
                continue;
            }
            let a: Vec<&str> = waiting.iter().map(|&i| self.targets[i].win.title.as_str()).collect();
            let b: Vec<&str> = free.iter().map(|w| w.title.as_str()).collect();
            for (i, j) in pair(&a, &b) {
                self.targets[waiting[i]].window = Some(free[j].id);
            }
        }
    }

    /// Moves assigned windows. A move is checked on the next step and tried again.
    fn place(&mut self, desktop: &mut dyn Desktop, snap: &Snapshot) {
        for i in 0..self.targets.len() {
            let t = &self.targets[i];
            let (Some(id), Status::Pending) = (t.window, t.status) else {
                continue;
            };
            let Some(w) = snap.windows.iter().find(|w| w.id == id) else {
                continue;
            };
            let Some(monitor) = resolve_monitor(&t.win.monitor, &snap.monitors) else {
                continue;
            };
            let count = snap.workspaces.get(monitor).copied().unwrap_or(1).max(1);
            let mut workspace = t.win.workspace;
            if workspace >= count {
                // COSMIC adds a workspace once the last one is filled, so lower ones go first.
                let lower = self.targets.iter().any(|o| {
                    o.status == Status::Pending
                        && o.window.is_some()
                        && o.win.workspace < t.win.workspace
                });
                if lower {
                    continue;
                }
                // Pinning the last one adds another, one per step.
                if t.waited < 3 + workspace as u32 {
                    self.targets[i].waited += 1;
                    continue;
                }
                workspace = count - 1;
            }
            let there = w.monitor == monitor && w.workspace == workspace;
            let want = t.win.states;
            if there && w.states == want {
                self.targets[i].status = Status::Placed;
                continue;
            }
            if t.tries >= TRIES {
                self.targets[i].status = Status::Failed;
                continue;
            }
            if there {
                desktop.set_states(id, want);
            } else if w.states.minimized {
                // A minimized window can't be moved.
                desktop.set_states(id, crate::model::States { minimized: false, ..w.states });
            } else {
                desktop.move_to(id, monitor, workspace);
            }
            self.targets[i].tries += 1;
        }
    }

    /// Opens missing Chrome windows from its list of closed ones, one at a time.
    fn reopen_closed(&mut self, desktop: &mut dyn Desktop, snap: &Snapshot, now: f64) {
        if let Some(o) = &self.opening {
            if now - o.at >= SIBLINGS {
                self.targets[o.target].status = Status::Failed;
                self.opening = None;
            }
            return;
        }
        // Chrome may still be opening windows by itself.
        let windows: Vec<&Open> = snap.windows.iter().filter(|w| w.app == chrome::APP).collect();
        let starting = self.launches.get(chrome::APP).is_some_and(|l| now - l.at < SIBLINGS);
        let unplaced = windows.iter().any(|w| {
            !(self.mode == Mode::Reopen && self.existing.contains(&w.id))
                && !self.targets.iter().any(|t| t.window == Some(w.id))
        });
        if starting || unplaced {
            return;
        }
        let titles: Vec<&str> = windows.iter().map(|w| w.title.as_str()).collect();
        for i in 0..self.targets.len() {
            let t = &mut self.targets[i];
            if t.win.app != chrome::APP || t.window.is_some() || t.status != Status::Pending {
                continue;
            }
            if t.win.desktop_id.as_ref().is_some_and(|d| desktop.reopen_closed(d, &t.win.title, &titles)) {
                self.opening = Some(Opening { target: i, at: now, before: windows.iter().map(|w| w.id).collect() });
                return;
            }
            t.status = Status::Failed;
        }
    }

    fn launch(&mut self, desktop: &mut dyn Desktop, snap: &Snapshot, now: f64) {
        let apps: BTreeSet<String> = self
            .targets
            .iter()
            .filter(|t| t.window.is_none() && t.status == Status::Pending)
            .map(|t| t.win.app.clone())
            .collect();
        for app in apps {
            let open = snap.windows.iter().filter(|w| w.app == app).count();
            if app == chrome::APP && open > 0 {
                self.reopen_closed(desktop, snap, now);
                continue;
            }
            let wanted = self.targets.iter().filter(|t| t.win.app == app).count();
            if open >= wanted {
                continue;
            }
            let new_window = match self.launches.get(&app) {
                None => false,
                // Ask for one more only while asking still adds windows.
                Some(l) if !l.stopped && now - l.at >= SIBLINGS && open > l.windows => true,
                Some(l) => {
                    if now - l.at >= SIBLINGS {
                        self.launches.get_mut(&app).unwrap().stopped = true;
                    }
                    continue;
                }
            };
            let desktop_id = self.targets.iter().find(|t| t.win.app == app).and_then(|t| t.win.desktop_id.clone());
            // At login an app that already has a window was started by someone else.
            let new_window = new_window || open > 0;
            let ok = desktop_id.is_some_and(|d| desktop.launch(&d, new_window).is_ok());
            if !ok && open == 0 {
                for t in self.targets.iter_mut().filter(|t| t.win.app == app) {
                    t.status = Status::Failed;
                }
            }
            self.launches.insert(app, Launch { at: now, windows: open, stopped: !ok });
        }
    }
}

/// Which saved windows of an app the open ones stand for.
fn open_places(wins: &[SavedWin], app: &str, snap: &Snapshot) -> BTreeSet<usize> {
    let mine: Vec<usize> = (0..wins.len()).filter(|&i| wins[i].app == app).collect();
    let a: Vec<&str> = mine.iter().map(|&i| wins[i].title.as_str()).collect();
    let b: Vec<&str> = snap.windows.iter().filter(|w| w.app == app).map(|w| w.title.as_str()).collect();
    pair(&a, &b).into_iter().map(|(i, _)| mine[i]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::sim::Sim;
    use crate::model::States;

    fn saved(sim: &Sim, app: &str, title: &str, monitor: usize, workspace: usize) -> SavedWin {
        SavedWin {
            app: app.into(),
            title: title.into(),
            monitor: sim.snap.monitors[monitor].clone(),
            workspace,
            states: States::default(),
            desktop_id: (app != "nameless").then(|| app.to_string()),
        }
    }

    fn start(sim: &mut Sim, wins: Vec<SavedWin>, mode: Mode) -> Run {
        let snap = sim.snapshot().unwrap();
        Run::new(wins, mode, &snap, 0.0)
    }

    /// Steps once a second from `from` to `to`.
    fn advance(run: &mut Run, sim: &mut Sim, from: u32, to: u32) -> Progress {
        let mut p = run.progress(from as f64);
        for t in from..=to {
            p = run.step(sim, t as f64);
        }
        p
    }

    #[test]
    fn rearrange_launches_nothing() {
        let mut sim = Sim::new(&["eDP-1", "DP-1"], 4);
        let a = sim.open("a", "one", 0, 0);
        let mut want = saved(&sim, "a", "one", 1, 2);
        want.states.maximized = true;
        let other = saved(&sim, "b", "two", 0, 1);
        let mut run = start(&mut sim, vec![want, other], Mode::Rearrange);
        let p = advance(&mut run, &mut sim, 1, 5);
        assert_eq!((p.placed, p.total, p.done), (1, 1, true));
        assert_eq!((sim.window(a).monitor, sim.window(a).workspace), (1, 2));
        assert!(sim.window(a).states.maximized && sim.launched.is_empty());
    }

    #[test]
    fn reopen_leaves_open_windows_alone() {
        let mut sim = Sim::new(&["eDP-1"], 4);
        let a = sim.open("a", "one", 0, 0);
        let wins = vec![saved(&sim, "a", "one", 0, 2), saved(&sim, "b", "two", 0, 1)];
        let mut run = start(&mut sim, wins, Mode::Reopen);
        advance(&mut run, &mut sim, 1, 3);
        assert_eq!(sim.launched, vec![("b".into(), false)]);
        let b = sim.open("b", "two", 0, 0);
        let p = advance(&mut run, &mut sim, 4, 12);
        assert!(p.done && p.failed.is_empty());
        assert_eq!((sim.window(a).workspace, sim.window(b).workspace), (0, 1));
    }

    #[test]
    fn late_title_is_matched() {
        let mut sim = Sim::new(&["eDP-1"], 4);
        let wins = vec![saved(&sim, "c", "GitHub", 0, 1), saved(&sim, "c", "Trello", 0, 2)];
        let mut run = start(&mut sim, wins, Mode::Reopen);
        advance(&mut run, &mut sim, 1, 2);
        let x = sim.open("c", "New Tab", 0, 0);
        let y = sim.open("c", "New Tab", 0, 0);
        advance(&mut run, &mut sim, 3, 4);
        sim.snap.windows[0].title = "Trello".into();
        sim.snap.windows[1].title = "GitHub".into();
        advance(&mut run, &mut sim, 5, 15);
        assert_eq!((sim.window(x).workspace, sim.window(y).workspace), (2, 1));
    }

    #[test]
    fn splash_window_does_not_steal_place() {
        let mut sim = Sim::new(&["eDP-1"], 4);
        let wins = vec![saved(&sim, "d", "Main", 0, 2)];
        let mut run = start(&mut sim, wins, Mode::Reopen);
        advance(&mut run, &mut sim, 1, 2);
        let splash = sim.open("d", "Loading", 0, 0);
        advance(&mut run, &mut sim, 3, 7);
        sim.shut(splash);
        let main = sim.open("d", "Main", 0, 0);
        advance(&mut run, &mut sim, 8, 20);
        assert_eq!(sim.window(main).workspace, 2);
    }

    #[test]
    fn extra_windows_asked_one_at_a_time() {
        let mut sim = Sim::new(&["eDP-1"], 4);
        let wins = vec![saved(&sim, "t", "a", 0, 0), saved(&sim, "t", "b", 0, 1), saved(&sim, "t", "c", 0, 2)];
        let mut run = start(&mut sim, wins, Mode::Reopen);
        advance(&mut run, &mut sim, 1, 1);
        sim.open("t", "a", 0, 0);
        advance(&mut run, &mut sim, 2, 22);
        assert_eq!(sim.launched, vec![("t".into(), false), ("t".into(), true)]);
        // Asking again adds nothing, so it stops asking.
        advance(&mut run, &mut sim, 23, 80);
        assert_eq!(sim.launched.len(), 2);
    }

    #[test]
    fn workspaces_are_created_as_needed() {
        let mut sim = Sim::new(&["eDP-1"], 2);
        let ids: Vec<u64> = (0..4).map(|i| sim.open(&format!("x{i}"), "t", 0, 0)).collect();
        let wins = (0..4).rev().map(|i| saved(&sim, &format!("x{i}"), "t", 0, i)).collect();
        let mut run = start(&mut sim, wins, Mode::Rearrange);
        let p = advance(&mut run, &mut sim, 1, 30);
        assert!(p.done && p.failed.is_empty());
        let got: Vec<usize> = ids.iter().map(|&i| sim.window(i).workspace).collect();
        assert_eq!(got, vec![0, 1, 2, 3]);
    }

    #[test]
    fn closed_apps_do_not_shift_the_others() {
        let mut sim = Sim::new(&["eDP-1"], 2);
        sim.tidy = true;
        let b = sim.open("b", "two", 0, 0);
        let d = sim.open("d", "four", 0, 0);
        let wins = [("a", 0), ("b", 1), ("c", 2), ("d", 3)].map(|(a, w)| saved(&sim, a, a, 0, w)).to_vec();
        let mut run = start(&mut sim, wins, Mode::Rearrange);
        let p = advance(&mut run, &mut sim, 1, 15);
        assert!(p.done && p.failed.is_empty());
        assert_eq!((sim.window(b).workspace, sim.window(d).workspace), (1, 3));
        // Still right after switching to another workspace.
        sim.refresh(1);
        assert_eq!((sim.window(b).workspace, sim.window(d).workspace), (1, 3));
    }

    #[test]
    fn missing_chrome_windows_come_from_its_history() {
        let mut sim = Sim::new(&["eDP-1"], 4);
        sim.history = vec!["Trello".into(), "Mail".into()];
        let here = sim.open(chrome::APP, "GitHub", 0, 3);
        let wins = vec![
            saved(&sim, chrome::APP, "GitHub", 0, 0),
            saved(&sim, chrome::APP, "Trello", 0, 1),
            saved(&sim, chrome::APP, "Mail", 0, 2),
            saved(&sim, chrome::APP, "Forgotten", 0, 2),
        ];
        let mut run = start(&mut sim, wins, Mode::Reopen);
        advance(&mut run, &mut sim, 1, 3);
        assert_eq!(sim.reopened, ["Trello"]);
        // The page has not loaded yet, so the title doesn't fit.
        let trello = sim.open(chrome::APP, "Untitled", 0, 0);
        advance(&mut run, &mut sim, 4, 6);
        assert_eq!(sim.reopened, ["Trello", "Mail"]);
        let mail = sim.open(chrome::APP, "Untitled", 0, 0);
        let p = advance(&mut run, &mut sim, 7, 12);
        assert!(p.done);
        assert_eq!((p.placed, p.failed), (2, vec![chrome::APP.to_string()]));
        assert_eq!([here, trello, mail].map(|w| sim.window(w).workspace), [3, 1, 2]);
        assert!(sim.launched.is_empty());
    }

    #[test]
    fn chrome_gets_time_to_restore_itself() {
        let mut sim = Sim::new(&["eDP-1"], 4);
        sim.history = vec!["Trello".into()];
        let wins = vec![saved(&sim, chrome::APP, "GitHub", 0, 0), saved(&sim, chrome::APP, "Trello", 0, 1)];
        let mut run = start(&mut sim, wins, Mode::Reopen);
        advance(&mut run, &mut sim, 1, 1);
        assert_eq!(sim.launched.len(), 1);
        sim.open(chrome::APP, "GitHub", 0, 0);
        advance(&mut run, &mut sim, 2, 15);
        assert!(sim.reopened.is_empty());
        advance(&mut run, &mut sim, 16, 30);
        assert_eq!(sim.reopened, ["Trello"]);
    }

    #[test]
    fn pins_are_removed_once_apps_are_there() {
        let mut sim = Sim::new(&["eDP-1"], 2);
        sim.tidy = true;
        let b = sim.open("b", "b", 0, 0);
        let wins = vec![saved(&sim, "a", "a", 0, 1), saved(&sim, "b", "b", 0, 2)];
        let mut run = start(&mut sim, wins, Mode::Login);
        advance(&mut run, &mut sim, 1, 10);
        assert_eq!(sim.window(b).workspace, 2);
        assert!(sim.snap.pinned[0][1]);
        let a = sim.open("a", "a", 0, 0);
        let p = advance(&mut run, &mut sim, 11, 25);
        assert!(p.done);
        assert_eq!((sim.window(a).workspace, sim.window(b).workspace), (1, 2));
        assert_eq!(sim.snap.pinned[0], vec![true, false, false, false]);
    }

    #[test]
    fn linked_workspaces_need_no_pin_when_another_monitor_uses_them() {
        let mut sim = Sim::new(&["eDP-1", "DP-1"], 4);
        sim.snap.linked = true;
        sim.open("x", "x", 1, 0);
        sim.open("b", "b", 0, 0);
        let wins = vec![saved(&sim, "b", "b", 0, 1)];
        let mut run = start(&mut sim, wins, Mode::Rearrange);
        advance(&mut run, &mut sim, 1, 5);
        assert!(!sim.snap.pinned.iter().flatten().any(|p| *p));
    }

    #[test]
    fn without_pins_the_last_workspace_is_used() {
        let mut sim = Sim::new(&["eDP-1"], 2);
        (sim.tidy, sim.can_pin) = (true, false);
        sim.open("d", "d", 0, 0);
        let wins = vec![saved(&sim, "d", "d", 0, 3)];
        let mut run = start(&mut sim, wins, Mode::Rearrange);
        assert!(advance(&mut run, &mut sim, 1, 40).done);
    }

    #[test]
    fn minimized_window_is_moved_then_minimized_again() {
        let mut sim = Sim::new(&["eDP-1"], 4);
        let a = sim.open("a", "one", 0, 0);
        sim.snap.windows[0].states.minimized = true;
        let mut want = saved(&sim, "a", "one", 0, 2);
        want.states.minimized = true;
        let mut run = start(&mut sim, vec![want], Mode::Rearrange);
        advance(&mut run, &mut sim, 1, 8);
        assert_eq!(sim.window(a).workspace, 2);
        assert!(sim.window(a).states.minimized);
    }

    #[test]
    fn login_waits_before_launching() {
        let mut sim = Sim::new(&["eDP-1"], 4);
        let wins = vec![saved(&sim, "a", "one", 0, 1), saved(&sim, "b", "two", 0, 2)];
        let mut run = start(&mut sim, wins, Mode::Login);
        advance(&mut run, &mut sim, 1, 10);
        // Started by the system's own login apps.
        let a = sim.open("a", "one", 0, 0);
        advance(&mut run, &mut sim, 11, 29);
        assert!(sim.launched.is_empty());
        assert_eq!(sim.window(a).workspace, 1);
        advance(&mut run, &mut sim, 30, 31);
        assert_eq!(sim.launched, vec![("b".into(), false)]);
    }

    #[test]
    fn run_ends_after_three_minutes() {
        let mut sim = Sim::new(&["eDP-1"], 4);
        let wins = vec![saved(&sim, "slow", "x", 0, 1)];
        let mut run = start(&mut sim, wins, Mode::Reopen);
        let p = advance(&mut run, &mut sim, 1, 181);
        assert!(p.done);
        assert_eq!(p.failed, vec!["slow".to_string()]);
    }

    #[test]
    fn unlaunchable_app_is_reported() {
        let mut sim = Sim::new(&["eDP-1"], 4);
        let wins = vec![saved(&sim, "nameless", "x", 0, 1), saved(&sim, "broken", "y", 0, 1)];
        let mut run = start(&mut sim, wins, Mode::Reopen);
        let p = advance(&mut run, &mut sim, 1, 2);
        assert!(p.done);
        assert_eq!(p.failed, vec!["broken".to_string(), "nameless".to_string()]);
    }

    #[test]
    fn stop_ends_the_run() {
        let mut sim = Sim::new(&["eDP-1"], 4);
        let wins = vec![saved(&sim, "a", "x", 0, 1)];
        let mut run = start(&mut sim, wins, Mode::Reopen);
        run.stop();
        let p = run.step(&mut sim, 1.0);
        assert!(p.done && sim.launched.is_empty());
    }
}
