mod chrome;
mod applet;
mod apps;
mod desktop;
mod engine;
#[cfg(test)]
mod live_test;
mod matching;
mod model;
mod platform;
mod run;
mod session;
mod store;
mod text;
mod wayland;

fn main() -> cosmic::iced::Result {
    let preview = std::env::args().nth(1).as_deref() == Some("--window");
    let state = std::sync::Arc::new(std::sync::Mutex::new(engine::State::default()));
    let commands = platform::spawn(state.clone(), preview);
    let flags = applet::Flags { state, commands, preview };
    if preview {
        let settings = cosmic::app::Settings::default().size(cosmic::iced::Size::new(460.0, 620.0));
        cosmic::app::run::<applet::App>(settings, flags)
    } else {
        cosmic::applet::run::<applet::App>(flags)
    }
}
