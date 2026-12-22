use crate::model::Monitor;
use std::collections::HashMap;

/// 0.0 (nothing in common) to 1.0 (equal), by shared pairs of characters.
pub fn similarity(a: &str, b: &str) -> f64 {
    if a == b {
        return 1.0;
    }
    let pairs = |s: &str| {
        let c: Vec<char> = s.to_lowercase().chars().collect();
        c.windows(2).map(|w| (w[0], w[1])).collect::<Vec<_>>()
    };
    let (a, b) = (pairs(a), pairs(b));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let mut left: HashMap<(char, char), usize> = HashMap::new();
    for p in &a {
        *left.entry(*p).or_default() += 1;
    }
    let shared = b
        .iter()
        .filter(|p| match left.get_mut(p) {
            Some(n) if *n > 0 => {
                *n -= 1;
                true
            }
            _ => false,
        })
        .count();
    0.99 * 2.0 * shared as f64 / (a.len() + b.len()) as f64
}

/// Pairs saved and open windows of one app by title, closest first, each used once.
pub fn pair(saved: &[&str], open: &[&str]) -> Vec<(usize, usize)> {
    let mut all: Vec<(f64, usize, usize)> = Vec::new();
    for (i, s) in saved.iter().enumerate() {
        for (j, o) in open.iter().enumerate() {
            all.push((similarity(s, o), i, j));
        }
    }
    all.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let (mut used_s, mut used_o) = (vec![false; saved.len()], vec![false; open.len()]);
    let mut out = Vec::new();
    for (_, i, j) in all {
        if !used_s[i] && !used_o[j] {
            used_s[i] = true;
            used_o[j] = true;
            out.push((i, j));
        }
    }
    out.sort();
    out
}

/// Which connected monitor a saved one is now.
pub fn resolve_monitor(saved: &Monitor, connected: &[Monitor]) -> Option<usize> {
    let same_desc: Vec<usize> = (0..connected.len())
        .filter(|&i| !saved.desc.is_empty() && connected[i].desc == saved.desc)
        .collect();
    if same_desc.len() == 1 {
        return Some(same_desc[0]);
    }
    same_desc
        .iter()
        .copied()
        .find(|&i| connected[i].connector == saved.connector)
        .or_else(|| same_desc.first().copied())
        .or_else(|| connected.iter().position(|m| m.connector == saved.connector))
        .or_else(|| {
            connected.iter().position(|m| {
                m.connector.starts_with("eDP") || m.connector.starts_with("LVDS")
            })
        })
        .or((!connected.is_empty()).then_some(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(desc: &str, connector: &str) -> Monitor {
        Monitor { desc: desc.into(), connector: connector.into() }
    }

    #[test]
    fn closest_titles_pair_once() {
        let saved = ["Trello board - Chrome", "GitHub pull request - Chrome"];
        let open = ["GitHub issues - Chrome", "Trello - Chrome"];
        assert_eq!(pair(&saved, &open), vec![(0, 1), (1, 0)]);
        assert_eq!(pair(&["a"], &["x", "a"]), vec![(0, 1)]);
    }

    #[test]
    fn unique_description_beats_connector() {
        let connected = [m("Dell U2520D A", "DP-1"), m("Dell U2520D B", "DP-3")];
        assert_eq!(resolve_monitor(&m("Dell U2520D B", "DP-1"), &connected), Some(1));
    }

    #[test]
    fn equal_monitors_are_told_apart_by_connector() {
        let connected = [m("Dell U2520D", "DP-1"), m("Dell U2520D", "DP-3")];
        assert_eq!(resolve_monitor(&m("Dell U2520D", "DP-3"), &connected), Some(1));
    }

    #[test]
    fn missing_monitor_goes_to_builtin() {
        let connected = [m("Other", "DP-2"), m("Laptop", "eDP-1")];
        assert_eq!(resolve_monitor(&m("Gone", "DP-9"), &connected), Some(1));
        assert_eq!(resolve_monitor(&m("Gone", "DP-9"), &[m("Other", "DP-2")]), Some(0));
        assert_eq!(resolve_monitor(&m("Gone", "DP-9"), &[]), None);
    }
}
