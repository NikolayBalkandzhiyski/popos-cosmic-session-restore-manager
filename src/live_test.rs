//! Manual check on a real COSMIC session: `cargo test live -- --ignored --nocapture`.
//! It moves only windows with the app IDs `smtest.open` and `smtest.closed`: open a window
//! with the first ID, and install a `smtest.closed.desktop` entry that opens one.
use crate::desktop::Desktop;
use crate::engine::{Command, Engine, LoginRestore, Settings, Target};
use crate::model::{Configuration, SavedWin, Snapshot, States};
use crate::store::{Store, tests::temp_store};
use crate::wayland::CosmicDesktop;

struct Off;
impl Settings for Off {
    fn login_restore(&self) -> LoginRestore {
        LoginRestore::Off
    }
    fn set_login_restore(&mut self, _: &LoginRestore) {}
}

fn tests(snap: &Snapshot) -> Vec<String> {
    snap.windows
        .iter()
        .filter(|w| w.app.starts_with("smtest."))
        .map(|w| format!("{} on {} workspace {} {:?}", w.app, snap.monitors[w.monitor].connector, w.workspace + 1, w.states.maximized))
        .collect()
}

#[test]
#[ignore]
fn live_rearrange_and_reopen() {
    let mut desktop = CosmicDesktop::connect().unwrap();
    let before = desktop.snapshot().unwrap();
    let store: Store = temp_store();
    let runtime = store.state_dir.join("run");
    std::fs::create_dir_all(&runtime).unwrap();
    let mut win = |app: &str, monitor: usize, workspace: usize, maximized: bool| SavedWin {
        app: app.into(),
        title: "Session manager test".into(),
        monitor: before.monitors[monitor].clone(),
        workspace,
        states: States { maximized, ..Default::default() },
        desktop_id: desktop.desktop_id(app),
    };
    let last = before.monitors.len() - 1;
    let windows = vec![win("smtest.open", last, 2, true), win("smtest.closed", 0, 1, false)];
    println!("target: smtest.open {} ws3 maximized, smtest.closed {} ws2", before.monitors[last].connector, before.monitors[0].connector);
    println!("before: {:?}", tests(&before));
    store.save(&Configuration { version: 1, id: "t".into(), name: "t".into(), saved_at: 0, windows }).unwrap();
    let mut engine = Engine::new(desktop, store, runtime, "live".into(), Box::new(Off));
    let run = |engine: &mut Engine<CosmicDesktop>, command: Command| {
        engine.handle(command, crate::platform::now());
        for _ in 0..40 {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let state = engine.tick(crate::platform::now());
            if state.running.is_none() {
                println!("result: {:?}", state.result.map(|r| r.1));
                break;
            }
        }
        println!("after:  {:?}", tests(&engine.desktop.snapshot().unwrap()));
    };
    run(&mut engine, Command::Rearrange(Target::Config("t".into())));
    run(&mut engine, Command::Reopen(Target::Config("t".into())));

    let after = engine.desktop.snapshot().unwrap();
    let others = |s: &Snapshot| {
        s.windows.iter().filter(|w| !w.app.starts_with("smtest.")).map(|w| (w.id, w.monitor, w.workspace)).collect::<std::collections::BTreeSet<_>>()
    };
    println!("your windows unchanged: {}", others(&before) == others(&after));
}

/// Needs windows `smtest.b` and `smtest.c`; the app saved on workspace 1 is not open.
#[test]
#[ignore]
fn live_missing_app() {
    let mut desktop = CosmicDesktop::connect().unwrap();
    let before = desktop.snapshot().unwrap();
    let store: Store = temp_store();
    let runtime = store.state_dir.join("run");
    std::fs::create_dir_all(&runtime).unwrap();
    let win = |app: &str, workspace: usize| SavedWin {
        app: app.into(),
        title: app.into(),
        monitor: before.monitors[0].clone(),
        workspace,
        states: States::default(),
        desktop_id: None,
    };
    let windows = vec![win("smtest.a", 0), win("smtest.b", 1), win("smtest.c", 3)];
    store.save(&Configuration { version: 1, id: "t".into(), name: "t".into(), saved_at: 0, windows }).unwrap();
    let mut engine = Engine::new(desktop, store, runtime, "live".into(), Box::new(Off));
    engine.handle(Command::Rearrange(Target::Config("t".into())), crate::platform::now());
    for i in 0..14 {
        let state = engine.tick(crate::platform::now());
        let snap = engine.desktop.snapshot().unwrap();
        let at: Vec<_> = snap.windows.iter().map(|w| (w.app.as_str(), w.workspace + 1)).collect();
        println!("{i}s {:?} of {:?} pinned={:?} running={} {:?}", at, snap.workspaces, snap.pinned, state.running.is_some(), state.result.map(|r| r.1));
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

/// Needs a test Chrome with two windows, one of them with the title "Board" and two tabs.
#[test]
#[ignore]
fn live_closed_chrome_window() {
    let desktop = CosmicDesktop::connect().unwrap();
    let store: Store = temp_store();
    let runtime = store.state_dir.join("run");
    std::fs::create_dir_all(&runtime).unwrap();
    let mut engine = Engine::new(desktop, store, runtime, "live".into(), Box::new(Off));
    let wait = |s: u64| std::thread::sleep(std::time::Duration::from_secs(s));
    let show = |engine: &mut Engine<CosmicDesktop>, what: &str| {
        let snap = engine.desktop.snapshot().unwrap();
        println!("{what}: {:?}", snap.windows.iter().map(|w| (w.title.as_str(), w.workspace + 1)).collect::<Vec<_>>());
        snap
    };
    let snap = show(&mut engine, "start");
    let board = snap.windows.iter().find(|w| w.title.starts_with("Board")).expect("test window").id;
    engine.desktop.move_to(board, 0, 1);
    wait(1);
    engine.handle(Command::SaveNew("t".into()), crate::platform::now());
    show(&mut engine, "saved");
    wait(4);
    engine.desktop.close(board);
    wait(4);
    show(&mut engine, "closed");
    let id = engine.tick(crate::platform::now()).configs[0].id.clone();
    engine.handle(Command::Reopen(Target::Config(id)), crate::platform::now());
    for _ in 0..30 {
        let state = engine.tick(crate::platform::now());
        if state.running.is_none() {
            println!("result: {:?}", state.result.map(|r| r.1));
            break;
        }
        wait(1);
    }
    wait(1);
    show(&mut engine, "reopened");
}
