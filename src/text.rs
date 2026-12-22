//! Messages the worker reports. All user-facing wording is here and in `applet.rs`.
use crate::model::NameError;
use crate::run::{Mode, Progress};

pub fn count(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// `io.dbeaver.DBeaverCommunity` reads better as `DBeaverCommunity`.
pub fn app_name(app_id: &str) -> &str {
    match app_id.rsplit_once('.') {
        Some((_, "desktop")) => app_id.trim_end_matches(".desktop").rsplit('.').next().unwrap_or(app_id),
        Some((_, last)) => last,
        None => app_id,
    }
}

fn names(apps: &[String]) -> String {
    apps.iter().map(|a| app_name(a)).collect::<Vec<_>>().join(", ")
}

pub fn saved(windows: usize, cannot_reopen: &[String]) -> String {
    let mut s = format!("Saved {}", count(windows, "window"));
    if !cannot_reopen.is_empty() {
        s += &format!(". Can't reopen: {}", names(cannot_reopen));
    }
    s
}

pub fn finished(mode: Mode, p: &Progress, stopped: bool) -> String {
    let verb = if mode == Mode::Rearrange { "rearranged" } else { "placed" };
    if stopped {
        return format!("Stopped. {} {verb}", count(p.placed, "window"));
    }
    if p.total == 0 {
        return match mode {
            Mode::Rearrange => "None of the saved apps are open".into(),
            _ => "All saved apps are already open".into(),
        };
    }
    let mut s = format!("{} {verb}", count(p.placed, "window"));
    if !p.failed.is_empty() {
        s += &format!(", {} missing: {}", p.total - p.placed, names(&p.failed));
    }
    s
}

pub fn name_error(e: NameError) -> &'static str {
    match e {
        NameError::Empty => "Enter a name",
        NameError::TooLong => "Use 60 characters or fewer",
        NameError::Taken => "That name is already used",
    }
}
