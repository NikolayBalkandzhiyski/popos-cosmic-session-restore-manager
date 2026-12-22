# COSMIC Session Restore Manager

A panel applet for the [COSMIC desktop](https://system76.com/cosmic) that saves your open
windows as named sessions, reopens their apps, and puts windows back on their monitor and
workspace. COSMIC does not restore windows after a restart yet; this applet fills that gap.
The idea comes from the GNOME extension
[Another Window Session Manager](https://extensions.gnome.org/extension/4709/another-window-session-manager/).

![The applet menu](docs/menu.png)

## What it does

For each saved session:

| Button | What happens |
|---|---|
| Save current state | Replaces it with the windows open now (with Undo) |
| Reopen saved apps | Starts the saved apps that are not running and places their windows. Also opens missing Chrome windows |
| Rearrange | Moves windows that are already open to their saved places |
| Rename | Changes its name |
| Delete | Asks first, then moves it to the Trash |

It also keeps **Last session** (your desktop as it was before the last restart), can
**restore** it or any saved session **at login** (off until you choose), and can close all
open windows after asking.

## Limits

- COSMIC removes empty workspaces. If a saved app is closed and its workspace is empty, the
  applet pins that workspace so the windows after it keep their places. Unpin it in the
  workspace overview if you don't want it.
- It restores the monitor, workspace, and maximized, minimized, full screen and sticky
  states. It **cannot restore exact position and size** or tiling: COSMIC gives apps no way
  to set them.
- Apps are reopened, but their tabs, documents and chats come back only if the app itself
  restores them.
- Google Chrome: missing windows are opened again, with their tabs, from Chrome's own list of
  recently closed windows, also while other Chrome windows are open. The applet only reads
  that list. A window that is no longer in it, or whose title doesn't fit, is left out. Tabs
  start with the one that was in front, and pinned tabs and tab groups are not kept.
- Several windows of one app are told apart by title, so a changed title can swap them.
- Terminal windows open fresh.
- If logging out takes more than two minutes, apps that closed first may be missing from
  Last session.

## Install

You need COSMIC (tested on Pop!_OS 24.04, COSMIC 1.12) on x86_64.

```bash
curl -fsSL https://raw.githubusercontent.com/NikolayBalkandzhiyski/popos-cosmic-session-restore-manager/main/install.sh | bash
```

This downloads the latest release, checks its SHA-256 and installs it in your home folder,
without `sudo`. Prefer to read the script first? Clone the repository and run
`./install.sh`.

Then add it to the panel: **Settings → Desktop → Panel** (or **Dock**) **→ Applets → Add
applet → Session Manager**.

To update, run the same command again, then log out and in.

## Use

1. Arrange your windows, open the applet and press **Save new**.
2. Later, press **Reopen** to start what is closed, or **Rearrange** to tidy what is open.
3. To come back to your desktop after every restart, set **Restore at login** to **Last
   session**.

If you also start apps at login another way, the applet waits 30 seconds for them before
opening what is still missing, so they are not opened twice.

## Uninstall

```bash
curl -fsSL https://raw.githubusercontent.com/NikolayBalkandzhiyski/popos-cosmic-session-restore-manager/main/uninstall.sh -o uninstall.sh && bash uninstall.sh
```

It asks before deleting your saved sessions.

## Where data is kept

- Saved sessions: `~/.config/cosmic-ext-applet-session-manager/`
- Last and current session: `~/.local/state/cosmic-ext-applet-session-manager/`

These files contain window titles, so only your user can read them. The applet sends
nothing over the network.

## Build from source

You need Rust 1.93 or newer.

```bash
sudo apt install libxkbcommon-dev libwayland-dev pkg-config
```

```bash
./install.sh --build
```

`cargo test` runs the tests against a simulated desktop. `cargo test live -- --ignored`
checks against your running COSMIC session and needs two helper windows; see
`src/live_test.rs`.

## License

[MIT](LICENSE)
