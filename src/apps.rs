//! Finding and starting apps through their `.desktop` entries.
use freedesktop_desktop_entry::{DesktopEntry, Iter, default_paths};
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn entries() -> Vec<DesktopEntry> {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let paths = default_paths().chain([
        home.join(".local/share/flatpak/exports/share/applications"),
        PathBuf::from("/var/lib/flatpak/exports/share/applications"),
    ]);
    Iter::new(paths).entries(None::<&[&str]>).collect()
}

/// (id, StartupWMClass) of each entry, to the id the app ID belongs to.
pub fn match_app_id<'a>(app_id: &str, list: &[(&'a str, Option<&str>)]) -> Option<&'a str> {
    let want = app_id.to_lowercase();
    list.iter()
        .find(|(id, _)| id.to_lowercase() == want)
        .or_else(|| list.iter().find(|(_, class)| class.is_some_and(|c| c.to_lowercase() == want)))
        .or_else(|| {
            list.iter().find(|(id, _)| {
                id.rsplit('.').next().is_some_and(|last| last.to_lowercase() == want)
            })
        })
        .map(|(id, _)| *id)
}

pub fn desktop_id(app_id: &str) -> Option<String> {
    let entries = entries();
    let list: Vec<(&str, Option<&str>)> =
        entries.iter().map(|e| (e.id(), e.startup_wm_class())).collect();
    match_app_id(app_id, &list).map(str::to_string)
}

/// The command line without the `%f`-style placeholders for files.
pub fn command_line(exec: &str) -> Option<Vec<String>> {
    let mut args = shlex::split(exec)?;
    args.retain(|a| !(a.len() == 2 && a.starts_with('%')) && a != "@@" && a != "@@u");
    (!args.is_empty()).then_some(args)
}

pub fn launch(desktop_id: &str, new_window: bool) -> Result<(), String> {
    let entries = entries();
    let entry = entries
        .iter()
        .find(|e| e.id() == desktop_id)
        .ok_or_else(|| format!("{desktop_id} is not installed"))?;
    let action = new_window
        .then(|| ["new-window", "new-empty-window"].iter().find_map(|a| entry.action_exec(a)))
        .flatten();
    let exec = action.or_else(|| entry.exec()).ok_or("nothing to run")?;
    start(desktop_id, command_line(exec).ok_or("unreadable command")?)
}

/// Opens a new Chrome window with these pages.
pub fn open_pages(desktop_id: &str, profile: &str, urls: &[String]) -> Result<(), String> {
    let entries = entries();
    let exec = entries.iter().find(|e| e.id() == desktop_id).and_then(|e| e.exec()).ok_or("nothing to run")?;
    let mut args = command_line(exec).ok_or("unreadable command")?;
    args.push(format!("--profile-directory={profile}"));
    args.push("--new-window".into());
    args.extend_from_slice(urls);
    start(desktop_id, args)
}

fn start(desktop_id: &str, args: Vec<String>) -> Result<(), String> {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
    // A unit of its own: the app keeps running if the panel restarts, and it gets the
    // session's environment, not the applet's privileged connection.
    let status = Command::new("systemd-run")
        .args(["--user", "--collect", "--quiet", "--property=ExitType=cgroup"])
        .arg(format!("--working-directory={home}"))
        // Without this the system log would show the command, with the pages it opens.
        .arg(format!("--description={desktop_id}"))
        .arg("--")
        .args(args)
        .stdin(Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    status.success().then_some(()).ok_or_else(|| "could not be started".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_by_file_name_and_wm_class() {
        let list = [
            ("google-chrome", None),
            ("cursor", Some("Cursor")),
            ("org.telegram.desktop", None),
            ("io.dbeaver.DBeaverCommunity", Some("DBeaver")),
        ];
        assert_eq!(match_app_id("google-chrome", &list), Some("google-chrome"));
        assert_eq!(match_app_id("Cursor", &list), Some("cursor"));
        assert_eq!(match_app_id("DBeaver", &list), Some("io.dbeaver.DBeaverCommunity"));
        assert_eq!(match_app_id("nothing", &list), None);
    }

    #[test]
    fn exec_field_codes_are_removed() {
        assert_eq!(command_line("/usr/bin/cursor %F").unwrap(), ["/usr/bin/cursor"]);
        assert_eq!(
            command_line("/usr/bin/flatpak run --file-forwarding a.b @@u %U @@").unwrap(),
            ["/usr/bin/flatpak", "run", "--file-forwarding", "a.b"]
        );
        assert_eq!(command_line("\"/opt/My App/app\" --x=%").unwrap(), ["/opt/My App/app", "--x=%"]);
    }
}
