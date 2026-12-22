use crate::model::{Snapshot, States};

/// What the restore logic needs from the desktop.
pub trait Desktop {
    fn snapshot(&mut self) -> Result<Snapshot, String>;
    fn move_to(&mut self, id: u64, monitor: usize, workspace: usize);
    fn set_states(&mut self, id: u64, states: States);
    /// Pins a workspace, so COSMIC keeps it while it is empty.
    fn set_pinned(&mut self, monitor: usize, workspace: usize, pinned: bool);
    fn close(&mut self, id: u64);
    /// The `.desktop` entry an app ID belongs to.
    fn desktop_id(&mut self, app_id: &str) -> Option<String>;
    fn launch(&mut self, desktop_id: &str, new_window: bool) -> Result<(), String>;
    /// Opens the closed Chrome window that had this title. False if there is none.
    fn reopen_closed(&mut self, desktop_id: &str, title: &str, open: &[&str]) -> bool;
}

#[cfg(test)]
pub mod sim {
    use super::*;
    use crate::model::{Monitor, Open};

    #[derive(Default)]
    pub struct Sim {
        pub snap: Snapshot,
        pub launched: Vec<(String, bool)>,
        pub closed: Vec<u64>,
        pub moves: usize,
        /// Remove empty workspaces like COSMIC does. The first one counts as active.
        pub tidy: bool,
        pub can_pin: bool,
        /// Titles in Chrome's list of closed windows.
        pub history: Vec<String>,
        pub reopened: Vec<String>,
        next: u64,
    }

    impl Sim {
        pub fn new(monitors: &[&str], workspaces: usize) -> Self {
            let mut sim = Sim { can_pin: true, ..Sim::default() };
            for connector in monitors {
                sim.snap.monitors.push(Monitor { desc: format!("{connector} screen"), connector: connector.to_string() });
                sim.snap.workspaces.push(workspaces);
                sim.snap.pinned.push(vec![false; workspaces]);
            }
            sim
        }

        pub fn open(&mut self, app: &str, title: &str, monitor: usize, workspace: usize) -> u64 {
            self.next += 1;
            self.snap.windows.push(Open {
                id: self.next,
                app: app.into(),
                title: title.into(),
                monitor,
                workspace,
                states: States::default(),
            });
            self.next
        }

        pub fn window(&self, id: u64) -> &Open {
            self.snap.windows.iter().find(|w| w.id == id).expect("window")
        }

        fn window_mut(&mut self, id: u64) -> Option<&mut Open> {
            self.snap.windows.iter_mut().find(|w| w.id == id)
        }

        /// Drops empty workspaces, except pinned ones, `active` and the last, which is always empty.
        pub fn refresh(&mut self, active: usize) {
            for m in 0..self.snap.monitors.len() {
                let used = |s: &Snapshot, i: usize| s.pinned[m][i] || s.windows.iter().any(|w| (w.monitor, w.workspace) == (m, i));
                if used(&self.snap, self.snap.workspaces[m] - 1) {
                    self.snap.workspaces[m] += 1;
                    self.snap.pinned[m].push(false);
                }
                for i in (0..self.snap.workspaces[m] - 1).rev() {
                    if i != active && !used(&self.snap, i) {
                        self.snap.workspaces[m] -= 1;
                        self.snap.pinned[m].remove(i);
                        for w in self.snap.windows.iter_mut().filter(|w| w.monitor == m && w.workspace > i) {
                            w.workspace -= 1;
                        }
                    }
                }
            }
        }

        pub fn shut(&mut self, id: u64) {
            self.snap.windows.retain(|w| w.id != id);
        }
    }

    impl Desktop for Sim {
        fn snapshot(&mut self) -> Result<Snapshot, String> {
            if self.tidy {
                self.refresh(0);
            }
            Ok(self.snap.clone())
        }
        fn move_to(&mut self, id: u64, monitor: usize, workspace: usize) {
            // Like COSMIC: only existing workspaces, and filling the last one adds another.
            if workspace >= self.snap.workspaces[monitor] {
                return;
            }
            if let Some(w) = self.window_mut(id) {
                w.monitor = monitor;
                w.workspace = workspace;
                self.moves += 1;
                if workspace + 1 == self.snap.workspaces[monitor] {
                    self.snap.workspaces[monitor] += 1;
                    self.snap.pinned[monitor].push(false);
                }
            }
        }
        fn set_pinned(&mut self, monitor: usize, workspace: usize, pinned: bool) {
            if self.can_pin && workspace < self.snap.workspaces[monitor] {
                self.snap.pinned[monitor][workspace] = pinned;
            }
        }
        fn set_states(&mut self, id: u64, states: States) {
            if let Some(w) = self.window_mut(id) {
                w.states = states;
            }
        }
        fn close(&mut self, id: u64) {
            self.closed.push(id);
            self.shut(id);
        }
        fn desktop_id(&mut self, app_id: &str) -> Option<String> {
            (app_id != "nameless").then(|| app_id.to_string())
        }
        fn launch(&mut self, desktop_id: &str, new_window: bool) -> Result<(), String> {
            if desktop_id == "broken" {
                return Err("not installed".into());
            }
            self.launched.push((desktop_id.into(), new_window));
            Ok(())
        }
        fn reopen_closed(&mut self, _: &str, title: &str, _: &[&str]) -> bool {
            let found = self.history.iter().any(|t| t == title);
            if found {
                self.reopened.push(title.into());
            }
            found
        }
    }
}
