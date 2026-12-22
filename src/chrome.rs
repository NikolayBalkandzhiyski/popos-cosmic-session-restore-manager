//! Reads the windows Google Chrome closed, from its session files (read only).
//! Private windows are never in these files.
use crate::matching::similarity;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The app ID of the windows this module knows about.
pub const APP: &str = "google-chrome";
/// How alike the titles must be. A wrong window with many tabs is worse than none.
const ALIKE: f64 = 0.85;

/// A window that was closed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Closed {
    /// Title of the tab that was in front.
    pub title: String,
    /// Titles and addresses of its web pages. Empty for a window with only a new tab.
    pub pages: Vec<(String, String)>,
    /// The profile's folder name.
    pub profile: String,
}

#[derive(Clone, Default)]
struct Tab {
    window: i32,
    position: i32,
    selected: i32,
    pages: BTreeMap<i32, (String, String)>,
}

impl Tab {
    fn page(&self) -> Option<&(String, String)> {
        self.pages.get(&self.selected).or_else(|| self.pages.values().next_back())
    }
}

#[derive(Clone, Default)]
struct Window {
    kind: i32,
    front: i32,
    closed: bool,
}

impl Closed {
    fn urls(&self) -> Vec<String> {
        self.pages.iter().map(|p| p.1.clone()).collect()
    }
}

/// Splits a file into commands: a type and its data. A cut-off end is ignored.
fn commands(data: &[u8]) -> Vec<(u8, &[u8])> {
    let mut out = Vec::new();
    // Other versions are encrypted or unknown.
    if data.len() < 8 || &data[..4] != b"SNSS" || !matches!(int(data, 4), Some(1 | 3)) {
        return out;
    }
    let mut rest = &data[8..];
    while rest.len() > 2 {
        let size = u16::from_le_bytes([rest[0], rest[1]]) as usize;
        if size == 0 || rest.len() < 2 + size {
            break;
        }
        out.push((rest[2], &rest[3..2 + size]));
        rest = &rest[2 + size..];
    }
    out
}

fn int(data: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// Tab, position in its history, address and title of a visited page.
fn page(data: &[u8]) -> Option<(i32, i32, String, String)> {
    // The first four bytes are the size.
    let (tab, index) = (int(data, 4)?, int(data, 8)?);
    let len = usize::try_from(int(data, 12)?).ok()?;
    let url = String::from_utf8_lossy(data.get(16..16usize.checked_add(len)?)?).into_owned();
    let at = 16 + len.next_multiple_of(4);
    let len = usize::try_from(int(data, at)?).ok()?;
    let title = data.get(at + 4..(at + 4).checked_add(len.checked_mul(2)?)?)?;
    let title: Vec<u16> = title.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    Some((tab, index, url, String::from_utf16_lossy(&title)))
}

fn closed<'a>(front: Option<&Tab>, tabs: impl Iterator<Item = &'a Tab>, profile: &str) -> Option<Closed> {
    let title = front?.page()?.1.clone();
    let pages = tabs
        .filter_map(|t| t.page())
        .filter(|(url, _)| url.starts_with("https://") || url.starts_with("http://"))
        .map(|(url, title)| (title.clone(), url.clone()))
        .collect();
    Some(Closed { title, pages, profile: profile.into() })
}

/// Windows in a `Session_` file: closed ones, newest first, and those still open at its end.
fn session(data: &[u8], profile: &str) -> (Vec<Closed>, Vec<Closed>) {
    let mut windows: BTreeMap<i32, Window> = BTreeMap::new();
    let mut tabs: BTreeMap<i32, Tab> = BTreeMap::new();
    let mut order = Vec::new();
    for (kind, data) in commands(data) {
        if kind == 6 {
            if let Some((tab, index, url, title)) = page(data) {
                tabs.entry(tab).or_default().pages.insert(index, (url, title));
            }
            continue;
        }
        let (Some(a), b) = (int(data, 0), int(data, 4).unwrap_or(0)) else {
            continue;
        };
        match kind {
            0 => tabs.entry(b).or_default().window = a,
            2 => tabs.entry(a).or_default().position = b,
            5 => tabs.entry(a).or_default().pages.retain(|i, _| *i < b),
            7 => tabs.entry(a).or_default().selected = b,
            8 => windows.entry(a).or_default().front = b,
            9 => windows.entry(a).or_default().kind = b,
            11 => shift(tabs.entry(a).or_default(), 0, b),
            16 => {
                tabs.remove(&a);
            }
            17 => {
                windows.entry(a).or_default().closed = true;
                order.push(a);
            }
            24 => shift(tabs.entry(a).or_default(), b, int(data, 8).unwrap_or(0)),
            _ => {}
        }
    }
    let read = |id: &i32| {
        let w = windows.get(id).filter(|w| w.kind == 0)?;
        let mut mine: Vec<&Tab> = tabs.values().filter(|t| t.window == *id).collect();
        mine.sort_by_key(|t| t.position);
        let front = mine.get(w.front.max(0) as usize).or(mine.first()).copied();
        closed(front, mine.iter().copied(), profile)
    };
    let gone = order.iter().rev().filter_map(read).collect();
    let open = windows.iter().filter(|(_, w)| !w.closed).filter_map(|(id, _)| read(id)).collect();
    (gone, open)
}

/// Removes `count` pages from `from` on.
fn shift(tab: &mut Tab, from: i32, count: i32) {
    let pages = std::mem::take(&mut tab.pages);
    for (i, p) in pages {
        if i < from {
            tab.pages.insert(i, p);
        } else if i >= from.saturating_add(count) {
            tab.pages.insert(i.saturating_sub(count), p);
        }
    }
}

/// Windows in a `Tabs_` file, which holds "Recently closed", newest first.
fn recent(data: &[u8], profile: &str) -> Vec<Closed> {
    struct Entry {
        id: i32,
        front: usize,
        size: usize,
        tabs: Vec<Tab>,
    }
    let mut found: Vec<Entry> = Vec::new();
    let mut inside = false;
    for (kind, data) in commands(data) {
        match kind {
            9 => {
                let (Some(id), Some(front), Some(size)) = (int(data, 4), int(data, 8), int(data, 12)) else {
                    continue;
                };
                inside = size > 0;
                found.push(Entry { id, front: front.max(0) as usize, size: size.max(0) as usize, tabs: Vec::new() });
            }
            4 => {
                // The start of a tab: of the window before it until that is complete, or on its own.
                inside = inside && found.last().is_some_and(|e| e.tabs.len() < e.size);
                if inside {
                    let selected = int(data, 4).unwrap_or(0);
                    found.last_mut().unwrap().tabs.push(Tab { selected, ..Tab::default() });
                }
            }
            1 if inside => {
                if let (Some(tab), Some((_, index, url, title))) =
                    (found.last_mut().and_then(|e| e.tabs.last_mut()), page(data))
                {
                    tab.pages.insert(index, (url, title));
                }
            }
            // Reopened from the menu since.
            2 => found.retain(|e| Some(e.id) != int(data, 0)),
            _ => {}
        }
    }
    found.iter().rev().filter_map(|e| closed(e.tabs.get(e.front).or(e.tabs.first()), e.tabs.iter(), profile)).collect()
}

/// Windows that were closed and are not open now, the most recent first.
pub fn closed_windows(chrome_dir: &Path) -> Vec<Closed> {
    let mut all = Vec::new();
    for profile in std::fs::read_dir(chrome_dir).into_iter().flatten().flatten() {
        let name = profile.file_name().to_string_lossy().into_owned();
        let mut files: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(profile.path().join("Sessions"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path())))
            .collect();
        files.sort_by(|a, b| b.cmp(a));
        let of = |kind: &str| -> Vec<(SystemTime, Vec<u8>)> {
            files
                .iter()
                .filter(|(_, p)| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(kind)))
                .filter_map(|(t, p)| Some((*t, std::fs::read(p).ok()?)))
                .collect()
        };
        let mut open = Vec::new();
        let mut mine: Vec<(SystemTime, Vec<Closed>)> = Vec::new();
        for (i, (time, data)) in of("Session_").into_iter().enumerate() {
            let (gone, left) = session(&data, &name);
            mine.push((time, gone));
            if i == 0 { open = left } else { mine.push((time, left)) }
        }
        mine.extend(of("Tabs_").into_iter().map(|(t, data)| (t, recent(&data, &name))));
        mine.sort_by(|a, b| b.0.cmp(&a.0));
        let mut known: HashSet<Vec<String>> = open.iter().map(Closed::urls).filter(|u| !u.is_empty()).collect();
        all.extend(
            mine.into_iter()
                .flat_map(|(t, list)| list.into_iter().map(move |w| (t, w)))
                .filter(|(_, w)| w.pages.is_empty() || known.insert(w.urls())),
        );
    }
    all.sort_by(|a: &(SystemTime, Closed), b| b.0.cmp(&a.0));
    all.into_iter().map(|(_, w)| w).collect()
}

/// The title without the browser's name.
fn page_title(window_title: &str) -> &str {
    window_title.rfind(" - Google Chrome").map_or(window_title, |i| &window_title[..i])
}

/// Addresses to open and the profile, for the closed window a saved title belongs to.
/// `open` are the titles of the windows that are open now.
pub fn find(saved: &str, open: &[&str], windows: &[Closed]) -> Option<(Vec<String>, String)> {
    let saved = page_title(saved);
    let mut best: Option<(f64, &Closed)> = None;
    for w in windows.iter().filter(|w| !open.iter().any(|o| page_title(o) == w.title)) {
        // The saved page may no longer have been in front when the window closed.
        let has = w.pages.iter().any(|(title, _)| title == saved);
        let s = if has { 1.0 } else { similarity(saved, &w.title) };
        if s >= ALIKE && best.is_none_or(|(b, _)| s > b) {
            best = Some((s, w));
        }
    }
    let w = best?.1;
    let mut urls = w.urls();
    // Chrome shows the first address it is given.
    let front = w.pages.iter().position(|(t, _)| t == saved).or(w.pages.iter().position(|(t, _)| *t == w.title));
    if let Some(i) = front {
        let url = urls.remove(i);
        urls.insert(0, url);
    }
    Some((urls, w.profile.clone()))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn command(out: &mut Vec<u8>, kind: u8, data: &[u8]) {
        out.extend((data.len() as u16 + 1).to_le_bytes());
        out.push(kind);
        out.extend(data);
    }

    fn ints(v: &[i32]) -> Vec<u8> {
        v.iter().flat_map(|i| i.to_le_bytes()).collect()
    }

    fn visit(tab: i32, index: i32, url: &str, title: &str) -> Vec<u8> {
        let mut d = ints(&[0, tab, index, url.len() as i32]);
        d.extend(url.as_bytes());
        d.resize(d.len().next_multiple_of(4), 0);
        d.extend((title.encode_utf16().count() as i32).to_le_bytes());
        d.extend(title.encode_utf16().flat_map(u16::to_le_bytes));
        d.resize(d.len().next_multiple_of(4), 0);
        d
    }

    fn header() -> Vec<u8> {
        [b"SNSS".as_slice(), &3i32.to_le_bytes()].concat()
    }

    #[test]
    fn closed_and_open_windows_of_a_session() {
        let mut f = header();
        for (window, tab, position, url, title) in [
            (1, 10, 1, "https://b.example/", "Bé"),
            (1, 11, 0, "https://a.example/", "A"),
            (2, 20, 0, "https://c.example/", "C"),
        ] {
            command(&mut f, 9, &ints(&[window, 0]));
            command(&mut f, 0, &ints(&[window, tab]));
            command(&mut f, 2, &ints(&[tab, position]));
            command(&mut f, 6, &visit(tab, 0, "https://old.example/", "Old"));
            command(&mut f, 6, &visit(tab, 1, url, title));
            command(&mut f, 7, &ints(&[tab, 1]));
        }
        command(&mut f, 8, &ints(&[1, 1]));
        command(&mut f, 17, &ints(&[1, 0, 0, 0]));
        f.extend([50, 0, 6, 1]); // cut off while Chrome was writing
        let (gone, open) = session(&f, "Default");
        assert_eq!(gone.len(), 1);
        assert_eq!(gone[0].title, "Bé");
        assert_eq!(gone[0].urls(), ["https://a.example/", "https://b.example/"]);
        assert_eq!(open[0].urls(), ["https://c.example/"]);
    }

    #[test]
    fn recently_closed_windows_without_single_tabs() {
        let mut f = header();
        command(&mut f, 9, &ints(&[0, 5, 1, 2, 0, 0]));
        for (tab, url) in [(50, "https://a.example/"), (51, "chrome://settings/")] {
            command(&mut f, 4, &ints(&[tab, 0, 0, 0]));
            command(&mut f, 1, &visit(tab, 0, url, url));
        }
        command(&mut f, 4, &ints(&[60, 0, 0, 0]));
        command(&mut f, 1, &visit(60, 0, "https://single.example/", "Single"));
        let found = recent(&f, "P");
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].title.as_str(), found[0].urls()), ("chrome://settings/", vec!["https://a.example/".to_string()]));
        command(&mut f, 2, &ints(&[5]));
        assert!(recent(&f, "P").is_empty());
    }

    #[test]
    fn broken_files_are_ignored() {
        assert!(commands(b"").is_empty() && commands(b"SNSS\x05\0\0\0\x02\0\x01\x01").is_empty());
        let mut f = header();
        command(&mut f, 6, &ints(&[0, 1, 0, i32::MAX]));
        command(&mut f, 6, &ints(&[0, 1, 0, -1]));
        command(&mut f, 9, &[1]);
        command(&mut f, 11, &ints(&[1, i32::MAX]));
        assert_eq!(session(&f, ""), (vec![], vec![]));
        assert!(recent(&f, "").is_empty());
    }

    #[test]
    fn only_a_window_that_fits_is_found() {
        let w = |title: &str, pages: &[&str]| Closed {
            title: title.into(),
            pages: pages.iter().map(|p| (p.to_string(), format!("https://{p}/"))).collect(),
            profile: "Default".into(),
        };
        let list = [w("Board | Trello", &["x", "Board | Trello"]), w("Mail", &["Mail", "Docs"])];
        let urls = |saved: &str, open: &[&str]| find(saved, open, &list).map(|f| f.0);
        assert_eq!(urls("Board | Trello - Google Chrome", &[]).unwrap(), ["https://Board | Trello/", "https://x/"]);
        assert_eq!(urls("Docs - Google Chrome", &[]).unwrap(), ["https://Docs/", "https://Mail/"]);
        assert_eq!(urls("Something else - Google Chrome", &[]), None);
        assert_eq!(urls("Mail - Google Chrome", &["Mail - Google Chrome"]), None);
    }

    /// Prints counts only, never pages.
    #[test]
    #[ignore]
    fn live_chrome_files() {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let windows = closed_windows(&home.join(".config/google-chrome"));
        println!("closed windows: {}", windows.len());
        for w in &windows {
            println!("  {}: {} pages, title {}", w.profile, w.pages.len(), if w.title.is_empty() { "empty" } else { "ok" });
        }
        for f in std::fs::read_dir(home.join(".config/cosmic-ext-applet-session-manager/configurations")).unwrap().flatten() {
            let c: crate::model::Configuration = serde_json::from_slice(&std::fs::read(f.path()).unwrap()).unwrap();
            for w in c.windows.iter().filter(|w| w.app == APP) {
                let hit = find(&w.title, &[], &windows).map(|f| f.0.len());
                println!("saved window on workspace {}: pages {hit:?}", w.workspace + 1);
            }
        }
        for p in std::fs::read_dir(home.join(".config/google-chrome/Default/Sessions")).unwrap().flatten() {
            if p.file_name().to_string_lossy().starts_with("Session_") {
                let (gone, open) = session(&std::fs::read(p.path()).unwrap(), "");
                println!("{:?}: closed {:?} open {:?}", p.file_name(), gone.iter().map(|w| w.pages.len()).collect::<Vec<_>>(), open.iter().map(|w| w.pages.len()).collect::<Vec<_>>());
            }
        }
    }
}
