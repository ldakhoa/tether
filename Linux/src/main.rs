//! Tether's window on Linux: the simulators, the chosen one's screen, and what is on it. It
//! controls them through the same host as the `tether` command and agents, and starts that host
//! when it does not run.

mod host;
#[cfg(test)]
mod tests;
mod theme;
mod view;
mod window;
mod work;

use std::sync::mpsc::channel;
use std::thread;

use rune::{App, AppSpec};

use host::Place;
use window::Window;
use work::{Eyes, News};

fn main() {
    if std::env::args().any(|argument| argument == "--version") {
        println!("tether-window {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let place = Place::from_environment();
    let eyes = Eyes::new();
    let (asks, asked) = channel();

    let spec = AppSpec {
        min_size: Some(view::SMALLEST),
        ..AppSpec::without_init("Tether", (1180.0, 780.0), view::view)
    };
    let app = App::new(spec)
        .app_id(place.application.clone())
        .on_ime(|window: &mut Window, event, _| window.compose(event))
        .on_visibility(|window: &mut Window, visible, _| window.eyes.hidden(!visible))
        .on_close(|window: &mut Window, _| window.eyes.close());
    let handle = app.handle();
    let tell = move |news: News| handle.update(move |window: &mut Window, _| window.learn(news));

    {
        let (place, eyes, tell) = (place.clone(), eyes.clone(), tell.clone());
        thread::spawn(move || work::look(&place, &eyes, tell));
    }
    {
        let (place, eyes, tell) = (place.clone(), eyes.clone(), tell.clone());
        thread::spawn(move || work::act(&place, &eyes, &asked, tell));
    }
    let power = {
        let eyes = eyes.clone();
        Box::new(move |device, on| {
            let (place, eyes, tell) = (place.clone(), eyes.clone(), tell.clone());
            thread::spawn(move || work::power(place, eyes, device, on, tell));
        })
    };
    app.init(move || Window::new(eyes, asks, power)).run();
}
