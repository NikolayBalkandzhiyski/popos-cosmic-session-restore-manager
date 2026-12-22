//! What the running session remembers about itself, and the previous one.
use crate::matching::pair;
use crate::model::SavedWin;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A closed window stays in the list this long, which covers a shutdown.
pub const CLOSED_AFTER: f64 = 120.0;
/// Places of apps not seen for this long are dropped.
pub const FORGET_AFTER: f64 = 30.0 * 86400.0;
/// A shorter session does not replace "Last session".
pub const MIN_SESSION: f64 = 300.0;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub win: SavedWin,
    /// When it was last seen open.
    pub seen: f64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionRecord {
    /// What was open, whatever monitors were connected.
    pub open: Vec<Entry>,
    /// Where windows were, for each set of monitors.
    pub places: BTreeMap<String, Vec<Entry>>,
    /// First and latest time a window was open in this session.
    pub first_window: Option<f64>,
    pub saved_at: f64,
}

/// Matches old entries to the current windows of the same app.
/// Returns the old entries that have no current window.
fn unmatched<'a>(old: &'a [Entry], now_open: &[SavedWin]) -> Vec<&'a Entry> {
    let mut used = vec![false; old.len()];
    for app in now_open.iter().map(|w| &w.app).collect::<BTreeSet<_>>() {
        let olds: Vec<usize> = (0..old.len()).filter(|&i| &old[i].win.app == app).collect();
        let old_titles: Vec<&str> = olds.iter().map(|&i| old[i].win.title.as_str()).collect();
        let new_titles: Vec<&str> = now_open
            .iter()
            .filter(|w| &w.app == app)
            .map(|w| w.title.as_str())
            .collect();
        for (i, _) in pair(&old_titles, &new_titles) {
            used[olds[i]] = true;
        }
    }
    old.iter().zip(used).filter(|(_, u)| !u).map(|(e, _)| e).collect()
}

impl SessionRecord {
    /// Takes in the windows open now. With `keep_open_list`, nothing leaves the list of
    /// what was open (after "Close all open windows").
    pub fn observe(&mut self, windows: &[SavedWin], key: &str, now: f64, keep_open_list: bool) {
        let fresh = windows.iter().map(|w| Entry { win: w.clone(), seen: now });
        if !windows.is_empty() {
            self.first_window.get_or_insert(now);
        }
        if !keep_open_list {
            let mut open: Vec<Entry> = fresh.clone().collect();
            open.extend(
                unmatched(&self.open, windows)
                    .into_iter()
                    .filter(|e| now - e.seen < CLOSED_AFTER)
                    .cloned(),
            );
            self.open = open;
        }

        let old = self.places.remove(key).unwrap_or_default();
        let mut places: Vec<Entry> = fresh.collect();
        let running: BTreeSet<&str> = windows.iter().map(|w| w.app.as_str()).collect();
        places.extend(
            unmatched(&old, windows)
                .into_iter()
                .filter(|e| {
                    let limit = if keep_open_list || !running.contains(e.win.app.as_str()) {
                        FORGET_AFTER
                    } else {
                        CLOSED_AFTER
                    };
                    now - e.seen < limit
                })
                .cloned(),
        );
        self.places.insert(key.to_string(), places);
        if !windows.is_empty() {
            self.saved_at = now;
        }
    }

    /// True if the session was long enough to become "Last session".
    pub fn lasted(&self) -> bool {
        self.first_window
            .is_some_and(|first| self.saved_at - first >= MIN_SESSION)
    }

    /// What was open, placed for these monitors. This is what "Reopen" restores.
    pub fn targets(&self, key: &str) -> Vec<SavedWin> {
        let mut out: Vec<SavedWin> = self.open.iter().map(|e| e.win.clone()).collect();
        let Some(places) = self.places.get(key) else {
            return out;
        };
        for app in out.iter().map(|w| w.app.clone()).collect::<BTreeSet<_>>() {
            let mine: Vec<usize> = (0..out.len()).filter(|&i| out[i].app == app).collect();
            let there: Vec<&SavedWin> =
                places.iter().map(|e| &e.win).filter(|w| w.app == app).collect();
            let a: Vec<&str> = mine.iter().map(|&i| out[i].title.as_str()).collect();
            let b: Vec<&str> = there.iter().map(|w| w.title.as_str()).collect();
            for (i, j) in pair(&a, &b) {
                let w = &mut out[mine[i]];
                w.monitor = there[j].monitor.clone();
                w.workspace = there[j].workspace;
                w.states = there[j].states;
            }
        }
        out
    }

    /// Like `targets`, plus places of apps that had been closed. For "Rearrange".
    pub fn all_places(&self, key: &str) -> Vec<SavedWin> {
        let mut out = self.targets(key);
        let apps: BTreeSet<String> = out.iter().map(|w| w.app.clone()).collect();
        if let Some(places) = self.places.get(key) {
            out.extend(
                places
                    .iter()
                    .filter(|e| !apps.contains(&e.win.app))
                    .map(|e| e.win.clone()),
            );
        }
        out
    }
}

/// At a new login: which record is now "Last session", and the new, empty current one.
pub fn rotate(
    current: Option<SessionRecord>,
    last: Option<SessionRecord>,
    now: f64,
) -> (Option<SessionRecord>, SessionRecord) {
    let last = match current {
        Some(c) if c.lasted() => Some(c),
        _ => last,
    };
    let mut places = last.as_ref().map(|l| l.places.clone()).unwrap_or_default();
    for list in places.values_mut() {
        list.retain(|e| now - e.seen < FORGET_AFTER);
    }
    places.retain(|_, list| !list.is_empty());
    (last, SessionRecord { places, ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Monitor;

    pub fn win(app: &str, title: &str, workspace: usize) -> SavedWin {
        SavedWin {
            app: app.into(),
            title: title.into(),
            monitor: Monitor { desc: "Laptop".into(), connector: "eDP-1".into() },
            workspace,
            states: Default::default(),
            desktop_id: Some(app.into()),
        }
    }

    fn apps(list: &[SavedWin]) -> Vec<&str> {
        let mut a: Vec<&str> = list.iter().map(|w| w.app.as_str()).collect();
        a.sort();
        a
    }

    #[test]
    fn staggered_shutdown_keeps_apps() {
        let all = [win("a", "1", 0), win("b", "2", 1), win("b", "3", 2)];
        let mut r = SessionRecord::default();
        r.observe(&all, "k", 0.0, false);
        r.observe(&all, "k", 600.0, false);
        r.observe(&all[..1], "k", 610.0, false);
        r.observe(&[], "k", 620.0, false);
        assert_eq!(apps(&r.targets("k")), vec!["a", "b", "b"]);
        assert!(r.lasted());
    }

    #[test]
    fn closed_window_forgotten_after_two_minutes() {
        let all = [win("a", "1", 0), win("b", "2", 1)];
        let mut r = SessionRecord::default();
        r.observe(&all, "k", 0.0, false);
        r.observe(&all[..1], "k", 60.0, false);
        r.observe(&all[..1], "k", 121.0, false);
        assert_eq!(apps(&r.targets("k")), vec!["a"]);
        assert_eq!(apps(&r.all_places("k")), vec!["a", "b"]);
    }

    #[test]
    fn close_all_keeps_the_open_list() {
        let all = [win("a", "1", 0), win("b", "2", 1)];
        let mut r = SessionRecord::default();
        r.observe(&all, "k", 0.0, false);
        r.observe(&[], "k", 1000.0, true);
        assert_eq!(apps(&r.targets("k")), vec!["a", "b"]);
    }

    #[test]
    fn places_are_kept_per_monitor_set() {
        let mut r = SessionRecord::default();
        r.observe(&[win("a", "1", 3)], "docked", 0.0, false);
        r.observe(&[win("a", "1", 0)], "laptop", 10.0, false);
        assert_eq!(r.targets("docked")[0].workspace, 3);
        assert_eq!(r.targets("laptop")[0].workspace, 0);
        assert_eq!(r.targets("unknown")[0].workspace, 0);
    }

    #[test]
    fn short_session_does_not_replace_last() {
        let mut long = SessionRecord::default();
        long.observe(&[win("a", "1", 0)], "k", 0.0, false);
        long.observe(&[win("a", "1", 0)], "k", 900.0, false);
        let (last, current) = rotate(Some(long), None, 1000.0);
        assert!(current.open.is_empty() && !current.places.is_empty());
        let mut short = current.clone();
        short.observe(&[win("z", "9", 0)], "k", 1100.0, false);
        let (last, _) = rotate(Some(short), last, 1200.0);
        assert_eq!(apps(&last.unwrap().targets("k")), vec!["a"]);
    }
}
