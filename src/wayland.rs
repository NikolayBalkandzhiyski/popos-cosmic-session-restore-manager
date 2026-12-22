//! The real desktop: windows, workspaces and monitors from COSMIC.
use crate::desktop::Desktop;
use crate::model::{Monitor, Open, Snapshot, States};
use cosmic::cctk;
use cctk::cosmic_protocols::toplevel_info::v1::client::zcosmic_toplevel_handle_v1::State;
use cctk::cosmic_protocols::toplevel_management::v1::client::zcosmic_toplevel_manager_v1;
use cctk::sctk::output::{OutputHandler, OutputState};
use cctk::sctk::registry::{ProvidesRegistryState, RegistryState};
use cctk::toplevel_info::{ToplevelInfo, ToplevelInfoHandler, ToplevelInfoState};
use cctk::toplevel_management::{ToplevelManagerHandler, ToplevelManagerState};
use cctk::wayland_client::globals::registry_queue_init;
use cctk::wayland_client::protocol::wl_output::WlOutput;
use cctk::wayland_client::{Connection, EventQueue, QueueHandle, WEnum};
use cctk::wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1;
use cctk::wayland_protocols::ext::workspace::v1::client::ext_workspace_handle_v1::ExtWorkspaceHandleV1;
use cctk::cosmic_protocols::workspace::v2::client::zcosmic_workspace_handle_v2::{State as PinState, WorkspaceCapabilities};
use cctk::workspace::{WorkspaceHandler, WorkspaceState};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::os::fd::{FromRawFd, RawFd};
use std::os::unix::net::UnixStream;

pub const APP_ID: &str = "io.github.NikolayBalkandzhiyski.CosmicSessionManager";

struct Data {
    registry: RegistryState,
    outputs: OutputState,
    toplevels: ToplevelInfoState,
    manager: ToplevelManagerState,
    workspaces: WorkspaceState,
}

pub struct CosmicDesktop {
    conn: Connection,
    queue: EventQueue<Data>,
    data: Data,
    /// Monitors and workspaces of the latest snapshot, in the same order.
    outputs: Vec<(WlOutput, Vec<ExtWorkspaceHandleV1>)>,
}

/// Whether COSMIC's setting "workspaces span displays" is on.
fn workspaces_linked() -> bool {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|h| h.join(".config")))
        .and_then(|d| std::fs::read_to_string(d.join("cosmic/com.system76.CosmicComp/v1/workspaces")).ok())
        .is_some_and(|s| s.contains("Global"))
}

/// The panel hands applets a connection that may control windows.
fn connect() -> Result<Connection, String> {
    let socket = std::env::var("X_PRIVILEGED_WAYLAND_SOCKET")
        .ok()
        .and_then(|fd| fd.parse::<RawFd>().ok())
        // SAFETY: the panel passes this descriptor to us, and it is used only once.
        .map(|fd| unsafe { UnixStream::from_raw_fd(fd) });
    match socket {
        Some(socket) => Connection::from_socket(socket).map_err(|e| e.to_string()),
        None => Connection::connect_to_env().map_err(|e| e.to_string()),
    }
}

fn number(identifier: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    identifier.hash(&mut hasher);
    hasher.finish()
}

impl CosmicDesktop {
    pub fn connect() -> Result<Self, String> {
        let conn = connect()?;
        let (globals, queue) = registry_queue_init::<Data>(&conn).map_err(|e| e.to_string())?;
        let qh = queue.handle();
        let registry = RegistryState::new(&globals);
        let toplevels = ToplevelInfoState::try_new(&registry, &qh)
            .ok_or("COSMIC does not offer the list of windows")?;
        let manager = ToplevelManagerState::try_new(&registry, &qh)
            .ok_or("COSMIC does not offer window control")?;
        let data = Data {
            outputs: OutputState::new(&globals, &qh),
            workspaces: WorkspaceState::new(&registry, &qh),
            registry,
            toplevels,
            manager,
        };
        let mut desktop = Self { conn, queue, data, outputs: Vec::new() };
        // Window details follow in the compositor's next refreshes.
        let mut known = usize::MAX;
        for round in 0..20 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            desktop.sync()?;
            let now = desktop.data.toplevels.toplevels().count();
            if now == known && round >= 5 {
                break;
            }
            known = now;
        }
        Ok(desktop)
    }

    fn sync(&mut self) -> Result<(), String> {
        self.queue.roundtrip(&mut self.data).map(drop).map_err(|e| e.to_string())
    }

    fn find(&self, id: u64) -> Option<&ToplevelInfo> {
        self.data.toplevels.toplevels().find(|t| number(&t.identifier) == id)
    }

    fn states(info: &ToplevelInfo) -> States {
        States {
            maximized: info.state.contains(&State::Maximized),
            minimized: info.state.contains(&State::Minimized),
            fullscreen: info.state.contains(&State::Fullscreen),
            sticky: info.state.contains(&State::Sticky),
        }
    }
}

impl Desktop for CosmicDesktop {
    fn snapshot(&mut self) -> Result<Snapshot, String> {
        self.sync()?;
        let mut snap = Snapshot { linked: workspaces_linked(), ..Snapshot::default() };
        self.outputs.clear();
        for output in self.data.outputs.outputs() {
            let Some(info) = self.data.outputs.info(&output) else {
                continue;
            };
            let connector = info.name.clone().unwrap_or_default();
            let desc = info
                .description
                .clone()
                .unwrap_or_else(|| format!("{} {}", info.make, info.model))
                .replace(&format!("({connector})"), "")
                .trim()
                .trim_end_matches(&connector)
                .trim_end_matches([' ', '-'])
                .to_string();
            let mut spaces: Vec<_> = self
                .data
                .workspaces
                .workspace_groups()
                .filter(|g| g.outputs.contains(&output))
                .flat_map(|g| g.workspaces.iter())
                .filter_map(|h| self.data.workspaces.workspace_info(h))
                .collect();
            spaces.sort_by(|a, b| a.coordinates.cmp(&b.coordinates).then(a.name.cmp(&b.name)));
            let handles: Vec<_> = spaces.iter().map(|w| w.handle.clone()).collect();
            snap.monitors.push(Monitor { desc, connector });
            snap.workspaces.push(handles.len());
            snap.pinned.push(spaces.iter().map(|w| w.cosmic_state.contains(PinState::Pinned)).collect());
            self.outputs.push((output, handles));
        }
        for t in self.data.toplevels.toplevels() {
            if t.app_id.is_empty() || t.app_id == APP_ID {
                continue;
            }
            let place = self.outputs.iter().enumerate().find_map(|(m, (_, spaces))| {
                spaces.iter().position(|h| t.workspace.contains(h)).map(|w| (m, w))
            });
            // Windows shown on every workspace have no workspace of their own.
            let place = place.or_else(|| {
                let m = self.outputs.iter().position(|(o, _)| t.output.contains(o))?;
                t.state.contains(&State::Sticky).then_some((m, 0))
            });
            let Some((monitor, workspace)) = place else {
                continue;
            };
            snap.windows.push(Open {
                id: number(&t.identifier),
                app: t.app_id.clone(),
                title: t.title.clone(),
                monitor,
                workspace,
                states: Self::states(t),
            });
        }
        Ok(snap)
    }

    fn move_to(&mut self, id: u64, monitor: usize, workspace: usize) {
        let Some((output, spaces)) = self.outputs.get(monitor) else {
            return;
        };
        let (Some(space), Some(window)) =
            (spaces.get(workspace), self.find(id).and_then(|t| t.cosmic_toplevel.as_ref()))
        else {
            return;
        };
        self.data.manager.manager.move_to_ext_workspace(window, space, output);
        let _ = self.conn.flush();
    }

    fn set_pinned(&mut self, monitor: usize, workspace: usize, pinned: bool) {
        let Some(space) = self.outputs.get(monitor).and_then(|(_, s)| s.get(workspace)) else {
            return;
        };
        let info = self.data.workspaces.workspace_info(space);
        let Some(handle) = info
            .filter(|w| w.cosmic_capabilities.contains(WorkspaceCapabilities::Pin))
            .and_then(|w| w.cosmic_handle.as_ref())
        else {
            return;
        };
        if pinned { handle.pin() } else { handle.unpin() }
        if let Ok(manager) = self.data.workspaces.workspace_manager().get() {
            manager.commit();
        }
        let _ = self.conn.flush();
    }

    fn set_states(&mut self, id: u64, want: States) {
        let Some(info) = self.find(id) else {
            return;
        };
        let have = Self::states(info);
        let Some(window) = info.cosmic_toplevel.clone() else {
            return;
        };
        let manager = &self.data.manager.manager;
        if want.maximized != have.maximized {
            if want.maximized { manager.set_maximized(&window) } else { manager.unset_maximized(&window) }
        }
        if want.fullscreen != have.fullscreen {
            if want.fullscreen { manager.set_fullscreen(&window, None) } else { manager.unset_fullscreen(&window) }
        }
        if want.sticky != have.sticky {
            if want.sticky { manager.set_sticky(&window) } else { manager.unset_sticky(&window) }
        }
        if want.minimized != have.minimized {
            if want.minimized { manager.set_minimized(&window) } else { manager.unset_minimized(&window) }
        }
        let _ = self.conn.flush();
    }

    fn close(&mut self, id: u64) {
        if let Some(window) = self.find(id).and_then(|t| t.cosmic_toplevel.as_ref()) {
            self.data.manager.manager.close(window);
            let _ = self.conn.flush();
        }
    }

    fn desktop_id(&mut self, app_id: &str) -> Option<String> {
        crate::apps::desktop_id(app_id)
    }

    fn launch(&mut self, desktop_id: &str, new_window: bool) -> Result<(), String> {
        crate::apps::launch(desktop_id, new_window)
    }

    fn reopen_closed(&mut self, desktop_id: &str, title: &str, open: &[&str]) -> bool {
        let Some(config) = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::home_dir().map(|h| h.join(".config")))
        else {
            return false;
        };
        let closed = crate::chrome::closed_windows(&config.join("google-chrome"));
        crate::chrome::find(title, open, &closed)
            .is_some_and(|(urls, profile)| crate::apps::open_pages(desktop_id, &profile, &urls).is_ok())
    }
}

impl ProvidesRegistryState for Data {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    cctk::sctk::registry_handlers![OutputState];
}

impl OutputHandler for Data {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}
}

impl ToplevelInfoHandler for Data {
    fn toplevel_info_state(&mut self) -> &mut ToplevelInfoState {
        &mut self.toplevels
    }
    fn new_toplevel(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &ExtForeignToplevelHandleV1) {}
    fn update_toplevel(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &ExtForeignToplevelHandleV1) {}
    fn toplevel_closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &ExtForeignToplevelHandleV1) {}
}

impl ToplevelManagerHandler for Data {
    fn toplevel_manager_state(&mut self) -> &mut ToplevelManagerState {
        &mut self.manager
    }
    fn capabilities(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: Vec<WEnum<zcosmic_toplevel_manager_v1::ZcosmicToplelevelManagementCapabilitiesV1>>,
    ) {
    }
}

impl WorkspaceHandler for Data {
    fn workspace_state(&mut self) -> &mut WorkspaceState {
        &mut self.workspaces
    }
    fn done(&mut self) {}
}

cctk::sctk::delegate_registry!(Data);
cctk::sctk::delegate_output!(Data);
cctk::delegate_toplevel_info!(Data);
cctk::delegate_toplevel_manager!(Data);
cctk::delegate_workspace!(Data);
