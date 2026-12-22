# COSMIC Session Restore Manager: design

A panel applet for the COSMIC desktop that saves the open windows as named
configurations, reopens their apps, and puts windows back on their monitor and
workspace. It brings the idea of the GNOME extension
[Another Window Session Manager](https://extensions.gnome.org/extension/4709/another-window-session-manager/)
to COSMIC.

## Why

COSMIC does not restore apps and windows after a restart. System76 has it on the
roadmap, but it has not shipped. People who spread many apps over several monitors and
workspaces rebuild that by hand after each restart, or when they switch between setups
such as "Work" and "Laptop only".

**It works when** someone can save a setup under a name, restart, click once (or not at
all, if they turned on restore at login), and find each app on its monitor and workspace.

## Requested by the owner

- A panel applet, public and installable by anyone from this repository.
- Any number of saved configurations, each with a name that can be changed later.
- Each configuration has: **save current state**, **reopen saved apps**, **rearrange apps
  to saved positions**, **delete with confirmation**, and **rename**.
- Behaviour like the GNOME extension above.
- A native applet, not a Flatpak.
- Commits carry only the owner's name.

## Non-goals

- Exact window position and size, always on top, and tiling layout. COSMIC lets clients
  read a window's geometry, but has no request to set it.
- Closing apps automatically at log out.
- Restoring documents, tabs or terminal contents. Apps do that themselves or not at all.
- A Flatpak, distribution packages, and desktops other than COSMIC.

## It has failed if

- A shutdown, where windows close one by one, overwrites a good layout with a half-empty one.
- An app that also starts at login is opened twice.
- Windows move when the user did not ask for it (for example after the panel restarts).
- It closes windows or deletes a configuration without a confirmation.
- It sends anything over the network.

## What the user sees

The panel shows one symbolic icon. Clicking it opens the menu:

```
┌───────────────────────────────────────────────┐
│ [Search…]                       [+ Save new]  │
│ Last session                    [Reopen] [⇄]  │
│   14 windows · 3 monitors · 22 Dec, 18:05     │
│ ───────────────────────────────────────────── │
│ Work                   [Save][Reopen][⇄][✎][🗑]│
│   12 windows · 3 monitors · 22 Dec 21:40      │
│ Laptop                 [Save][Reopen][⇄][✎][🗑]│
│   6 windows · 1 monitor · 20 Dec 09:12        │
│ ───────────────────────────────────────────── │
│ Restore at login                 [Off      ▾] │
│ Close all open windows                        │
└───────────────────────────────────────────────┘
```

Buttons are symbolic icons with tooltips, from COSMIC's own icon theme and widgets, so
light, dark and accent colours work. The list scrolls when it is long. Search appears
from six configurations up and matches any part of the name, ignoring case.

| Action | What happens |
|---|---|
| Save new | Asks for a name in the menu, suggesting "Session 1", "Session 2" and so on. Enter saves. |
| Save current state | Replaces that configuration with the windows open now. The row shows "Saved 12 windows · Undo" until the menu closes. |
| Reopen saved apps | Opens the saved apps that are not running, then places the windows it opened. Windows that were already open stay where they are. |
| Rearrange | Moves windows that are open now to their saved places. Opens nothing. |
| Rename | Turns the name into a text field. Enter saves, Esc cancels. |
| Delete | The row becomes "Delete Work? [Cancel] [Delete]". Deleted configurations go to the Trash. |
| Restore at login | Off (default), Last session, or one named configuration. |
| Close all open windows | Asks "Close 14 windows? [Cancel] [Close]", then asks each app to close normally, so apps can still show "save changes?". |

Names are trimmed, 1 to 60 characters, and unique ignoring case; a problem is shown under
the field. While a reopen or rearrange runs, its row shows "Placed 5 of 12" with a Stop
button, and the other action buttons are disabled. The result stays in the row: "12
windows placed", or "10 placed, 2 could not be opened: DBeaver, Slack".

## Behaviour

### What is saved

For each window: app ID, title, monitor, workspace number on that monitor, and whether it
is maximized, minimized, full screen or visible on all workspaces. For each app: the ID
of its `.desktop` entry. Windows without an app ID, and the applet itself, are skipped.
If an app has no `.desktop` entry, its window is still saved and can be rearranged, but
not reopened; the save message says so.

A monitor is stored as its description (make, model and, where given, serial) and its
connector name, such as `DP-3`. On restore, a unique description wins, then the connector
name, because connector names change between docks. If the monitor is not connected, the
window goes to the same workspace number on the built-in screen, or on the first monitor
if there is none.

### Matching windows

Windows are matched within the same app ID. With one saved and one open window, they
match. With several, the closest titles are paired, each used once. Titles change
while apps load, so a new window is matched after its title has been stable for 4 seconds.
Apps with several saved windows are matched when all have appeared, or after 20 seconds.
Once a window is placed, it is not moved again in that run, even if its title changes.

### Placing windows

Move to the workspace first, then set the states. A window saved as not maximized is
un-maximized. COSMIC creates workspaces as the last one fills, so windows are placed from
the lowest workspace up. COSMIC also removes empty workspaces, which would shift the windows
after them when a saved app is closed. So workspaces that stay empty before a needed one are
pinned, and unpinned at the end of the run if a window arrived. If pinning is not available,
the last workspace is used.

Rearrange never waits for a reopen or login restore that is still waiting for apps: it stops
that run, also when the applet on another panel started it, and moves what is open.
After each move the applet checks the result and retries up to five times.

### Reopening apps

- Apps are started from their `.desktop` entry, detached from the applet, so they keep
  running if the panel restarts. Browser web apps with their own entry work the same way.
- Each app is started once. If it opens fewer windows than saved after 20 seconds, the
  applet asks for one more at a time, through the entry's `new-window` action or, if there
  is none, by starting it again. It stops when the number no longer grows.
- A run ends when every window is placed, or after 3 minutes.

### Last session

"Last session" is the desktop as it was when the previous login ended. It does not change
while the user works, so Reopen still works hours after a restart.

- **Two records.** The running session is auto-saved to its own record. At the next login
  that record becomes "Last session". A session replaces it only if it lasted at least 5
  minutes with a window open, so a quick extra restart does not lose anything.
- **Auto-save.** The open windows are checked every 10 seconds and written only if they
  changed. It pauses while a reopen, rearrange or login restore runs, and for 60 seconds
  after monitors change, while COSMIC moves windows around.
- **What was open** is one list for the whole session, whatever monitors were connected.
  Reopen starts exactly these apps.
- **Where it was** is kept per set of connected monitors, and carried over from session to
  session. Reopen and Rearrange use the places for the current monitors. An app without
  one uses its most recent place, with the missing-monitor rule above. Places of apps not
  seen for 30 days are dropped.
- **Closing on purpose or shutting down?** A closed window leaves the "open" list after 2
  minutes. When the system announces a shutdown or restart, the record is frozen at once.
  "Close all open windows" also keeps the list as it was, until a new window is opened.
  Known limit, stated in the README: at a log out that takes over 2 minutes, apps that
  closed first may be missing.

### Restore at login

Runs once per login, identified by the compositor process and its start time, so a panel
restart never triggers it. It starts when the set of monitors has not changed for 5
seconds. For the first 30 seconds it only places windows, which lets the system's own
login apps start. Then it opens the saved apps that are still missing.

### One worker

COSMIC starts one applet process per panel and monitor. All of them show the menu, but
only the one holding a lock file in `$XDG_RUNTIME_DIR` auto-saves and restores at login.
If it exits, for example because its monitor was unplugged, another takes over. Actions
started from any menu use a second lock, so two never run at once. Files are watched, so
every menu shows the same list.

## Storage

- `~/.config/cosmic-ext-applet-session-manager/configurations/<random id>.json`, one file
  each, with a format version. Renaming changes the name inside, not the file name.
- `~/.local/state/cosmic-ext-applet-session-manager/current.json` and
  `last.json`, for the running and the previous session.
- Settings go through `cosmic-config`.
- Files are written to a temporary file and renamed. Window titles can be private, so
  files are readable only by the user. An unreadable file is kept, skipped, and reported
  in the menu instead of being overwritten.

## Constraints

- COSMIC on Wayland. Reference system: Pop!_OS 24.04 with COSMIC 1.12.
- Window control uses `ext_foreign_toplevel_list_v1`, `ext_workspace_manager_v1`,
  `zcosmic_toplevel_info_v1` and `zcosmic_toplevel_manager_v1` (version 4 or later for
  moving windows). If one is missing, the menu says which feature is unavailable.
- Rust, with `libcosmic` pinned to a commit.
- MIT license, as already chosen. No code is copied from the GNOME extension (GPL).

## Approaches

1. **Native Rust applet (chosen by the owner).** Looks like the built-in applets, starts
   apps directly, and has no helper programs. People on other systems may have to build it.
2. **Flatpak.** One package for many systems, and possible in an app store. The sandbox
   needs broad permission to start apps outside it, which is this applet's main job.
3. **Rust menu over a Python script and `cos-cli`.** Quickest to build, but three parts to
   install, and it breaks when the third-party helper does.

## Installing

- `install.sh` downloads the newest release, checks its SHA-256, and installs for the
  current user without `sudo`: the program to `~/.local/bin`, the desktop entry (with an
  absolute path) and icon under `~/.local/share`. `uninstall.sh` removes them, and asks
  before removing saved configurations.
- The user then adds the applet in COSMIC Settings, Desktop, Panel, Applets. Neither
  script edits the panel.
- A GitHub Actions workflow runs the tests on each push, and on a version tag builds the
  x86_64 program on Ubuntu 24.04 and attaches it to a release. ARM users build from source.
- The README covers what it does and its limits, a screenshot without personal data,
  installing, using, updating, uninstalling, building, and where data is stored.

## Testing

- Matching, merging, monitor lookup, names and storage are plain functions with unit tests.
- Reopen, rearrange, login restore and auto-save run against a simulated desktop behind
  the same interface as the real one: staggered shutdown,
  Reopen long after login, a quick second restart, Close all then restart, monitors changing, titles
  changing late, windows never appearing, workspaces being created, two workers.
- On a real COSMIC session, with test windows only: save, reopen, rearrange, states, and
  close. A real log out and login is checked by the owner before version 1.0.0; the first
  release is 0.1.0.

## Left to the builder

Module layout, crates, exact spacing and icons, wording of messages, and translations
(English only at first).

## Added in 0.1.2: missing Chrome windows

Reopen leaves running apps alone, except Google Chrome. Its missing windows are looked up in
the session files of each Chrome profile (`Sessions/Session_*` and `Tabs_*`, read only) and
opened one at a time with `--profile-directory` and `--new-window`. A closed window is used if
its front title is nearly equal to the saved one, or if a tab still has exactly that title;
otherwise it is reported as missing. Files in an unknown format are ignored.
