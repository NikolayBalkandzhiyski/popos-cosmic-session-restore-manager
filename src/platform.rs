//! The worker thread and what it needs from the running system.
use crate::engine::{Command, Engine, LoginRestore, Settings, State};
use crate::store::Store;
use crate::wayland::{APP_ID, CosmicDesktop};
use cosmic::cosmic_config::{Config, ConfigGet, ConfigSet};
use std::io::BufRead;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const KEY: &str = "restore_at_login";

struct CosmicSettings(Option<Config>);

impl Settings for CosmicSettings {
    fn login_restore(&self) -> LoginRestore {
        self.0
            .as_ref()
            .and_then(|c| c.get::<String>(KEY).ok())
            .map_or(LoginRestore::Off, |s| LoginRestore::parse(&s))
    }

    fn set_login_restore(&mut self, value: &LoginRestore) {
        if let Some(config) = &self.0 {
            if let Err(e) = config.set(KEY, value.to_setting()) {
                eprintln!("could not save the setting: {e}");
            }
        }
    }
}

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// The compositor process and its start time: the same until the next login.
fn login_id() -> String {
    let Ok(me) = std::fs::metadata("/proc/self").map(|m| m.uid()) else {
        return String::new();
    };
    let mut found: Vec<(u64, String)> = std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.metadata().is_ok_and(|m| m.uid() == me))
        .filter_map(|e| {
            let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
            let (head, tail) = stat.rsplit_once(')')?;
            let (pid, name) = head.split_once(" (")?;
            if name != "cosmic-comp" {
                return None;
            }
            let started: u64 = tail.split_whitespace().nth(19)?.parse().ok()?;
            Some((started, format!("{pid}:{started}")))
        })
        .collect();
    found.sort();
    found.pop().map(|f| f.1).unwrap_or_default()
}

/// Tells the worker when the system is about to shut down or restart.
fn watch_shutdown(commands: Sender<Command>) {
    std::thread::spawn(move || {
        let child = std::process::Command::new("gdbus")
            .args(["monitor", "--system", "--dest", "org.freedesktop.login1"])
            .args(["--object-path", "/org/freedesktop/login1"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .spawn();
        let Ok(mut child) = child else {
            eprintln!("cannot watch for shutdown: gdbus is missing");
            return;
        };
        let Some(output) = child.stdout.take() else {
            return;
        };
        for line in std::io::BufReader::new(output).lines().map_while(Result::ok) {
            if !line.contains("Manager.PrepareForShutdown ") {
                continue;
            }
            if commands.send(Command::ShuttingDown(line.contains("true"))).is_err() {
                break;
            }
        }
        let _ = child.kill();
    });
}

/// Starts the worker. `active` is false for the preview window, which never auto-saves.
pub fn spawn(shared: Arc<Mutex<State>>, preview: bool) -> Sender<Command> {
    let (sender, receiver) = channel::<Command>();
    watch_shutdown(sender.clone());
    std::thread::spawn(move || {
        let desktop = match CosmicDesktop::connect() {
            Ok(d) => d,
            Err(e) => {
                shared.lock().unwrap().warnings = vec![e];
                return;
            }
        };
        let mut runtime = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
        if preview {
            runtime = runtime.join("cosmic-session-manager-preview");
            let _ = std::fs::create_dir_all(&runtime);
        }
        let mut store = Store::user();
        if preview {
            store.state_dir = store.state_dir.join("preview");
        }
        let settings = Box::new(CosmicSettings(Config::new(APP_ID, 1).ok()));
        let mut engine = Engine::new(desktop, store, runtime, login_id(), settings);
        let mut next_tick = 0.0;
        loop {
            let wait = Duration::from_secs_f64((next_tick - now()).clamp(0.0, 1.0));
            match receiver.recv_timeout(wait) {
                Ok(command) => {
                    engine.handle(command, now());
                    next_tick = 0.0;
                    continue;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            let state = engine.tick(now());
            *shared.lock().unwrap() = state;
            next_tick = now() + 1.0;
        }
    });
    sender
}
