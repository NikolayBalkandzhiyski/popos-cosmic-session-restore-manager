use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Monitor {
    /// Make and model, with the serial where the monitor reports one.
    pub desc: String,
    /// For example `DP-3`; may change between docks.
    pub connector: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct States {
    pub maximized: bool,
    pub minimized: bool,
    pub fullscreen: bool,
    pub sticky: bool,
}

/// A window as it is remembered.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedWin {
    pub app: String,
    pub title: String,
    pub monitor: Monitor,
    pub workspace: usize,
    #[serde(default)]
    pub states: States,
    pub desktop_id: Option<String>,
}

/// A window that is open now.
#[derive(Clone, Debug, PartialEq)]
pub struct Open {
    pub id: u64,
    pub app: String,
    pub title: String,
    /// Index into `Snapshot::monitors`.
    pub monitor: usize,
    pub workspace: usize,
    pub states: States,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub monitors: Vec<Monitor>,
    /// Number of workspaces on each monitor.
    pub workspaces: Vec<usize>,
    /// Which workspaces on each monitor are pinned: COSMIC keeps those when they are empty.
    pub pinned: Vec<Vec<bool>>,
    /// Workspaces span all monitors, so one is kept while any monitor uses it.
    pub linked: bool,
    pub windows: Vec<Open>,
}

impl Snapshot {
    /// Identifies the set of connected monitors.
    pub fn monitor_key(&self) -> String {
        let mut names: Vec<String> = self
            .monitors
            .iter()
            .map(|m| format!("{} @ {}", m.desc, m.connector))
            .collect();
        names.sort();
        names.join(" + ")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Configuration {
    pub version: u32,
    pub id: String,
    pub name: String,
    /// Unix time in seconds.
    pub saved_at: u64,
    pub windows: Vec<SavedWin>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    Empty,
    TooLong,
    Taken,
}

/// Returns the trimmed name, or why it can't be used. `others` are the names in use.
pub fn validate_name<'a>(
    name: &str,
    others: impl IntoIterator<Item = &'a str>,
) -> Result<String, NameError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name.chars().count() > 60 {
        return Err(NameError::TooLong);
    }
    let lower = name.to_lowercase();
    if others.into_iter().any(|o| o.to_lowercase() == lower) {
        return Err(NameError::Taken);
    }
    Ok(name.to_string())
}
