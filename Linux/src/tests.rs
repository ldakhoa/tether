//! The window as a person uses it, drawn without a display: clicks and keys go in, and what is
//! asked of the host comes out.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use rune::{Env, Ime, Key, KeyEvent, Mods, Runtime, WheelEvent};
use serde_json::json;

use crate::view::{SMALLEST, view};
use crate::window::{Busy, Window};
use crate::work::{Act, Element, Eyes, Frame, News, parse_devices};

const SIZE: (f32, f32) = (1180.0, 780.0);

struct Bench {
    window: Runtime<Window>,
    asked: Receiver<(String, Act)>,
    powered: Rc<RefCell<Vec<(String, bool)>>>,
    clock: f64,
}

impl Bench {
    /// Connected to a host that has listed nothing yet.
    fn new(size: (f32, f32)) -> Self {
        let (asks, asked) = channel();
        let powered = Rc::new(RefCell::new(Vec::new()));
        let log = powered.clone();
        let power = Box::new(move |device, on| log.borrow_mut().push((device, on)));
        let state = Window::new(Eyes::new(), asks, power);
        let look = Env {
            system_dark: true,
            scale: 1.0,
        };
        let mut bench = Self {
            window: Runtime::new(state, view, size, look),
            asked,
            powered,
            clock: 0.0,
        };
        bench.draw();
        bench
    }

    /// A running iPhone with its screen, and an iPad that is off.
    fn ready(size: (f32, f32)) -> Self {
        let mut bench = Self::new(size);
        bench.learn(devices("booted"));
        bench.learn(frame("a"));
        bench
    }

    fn draw(&mut self) {
        self.clock += 0.5;
        self.window.frame(self.clock);
    }

    fn learn(&mut self, news: News) {
        self.window.update(|window, _| window.learn(news));
        self.draw();
    }

    fn at(&self, key: &str) -> (f32, f32) {
        self.window
            .find(key)
            .unwrap_or_else(|| panic!("{key} is not shown"))
    }

    fn click(&mut self, key: &str) {
        let (x, y) = self.at(key);
        self.window.pointer_down(x, y);
        self.window.pointer_up(x, y);
        self.draw();
    }

    fn key(&mut self, key: Key, mods: Mods) {
        self.window.key(KeyEvent { key, mods });
        self.draw();
    }

    fn act(&self) -> Option<Act> {
        self.asked.try_recv().ok().map(|(device, act)| {
            assert_eq!(device, "a");
            act
        })
    }

    fn shows(&self, words: &str) -> bool {
        self.window.elements().iter().any(|element| {
            element
                .text
                .as_deref()
                .is_some_and(|text| text.contains(words))
        })
    }
}

fn devices(state: &str) -> News {
    News::Devices(parse_devices(&json!({"devices": [
        {"id": "b", "name": "Tablet", "os": "26.3", "platform": "iPadOS", "state": "shutdown"},
        {"id": "a", "name": "iPhone 17", "os": "26.3", "platform": "iOS", "state": state},
    ]})))
}

fn frame(device: &str) -> News {
    let frame = Frame {
        points: (400.0, 800.0),
        pixels: (1, 1),
        rgba: vec![255; 4],
    };
    News::Frame(device.into(), frame)
}

fn key(name: &str, modifiers: &[&'static str]) -> Option<Act> {
    Some(Act::Key {
        name: name.into(),
        modifiers: modifiers.to_vec(),
    })
}

#[test]
fn a_running_simulator_is_shown_first_and_a_click_on_its_screen_taps_there() {
    let mut bench = Bench::ready(SIZE);
    assert_eq!(bench.window.state.chosen, "a");
    bench.click("screen");
    let Some(Act::Tap(x, y)) = bench.act() else {
        panic!("no tap")
    };
    assert_eq!((x.round(), y.round()), (200.0, 400.0));
}

#[test]
fn a_drag_swipes_between_the_same_places_on_the_device() {
    let mut bench = Bench::ready(SIZE);
    let (x, y) = bench.at("screen");
    bench.window.pointer_down(x, y + 100.0);
    bench.window.pointer_move(x, y);
    bench.draw();
    bench.window.pointer_move(x, y - 5000.0);
    bench.draw();
    bench.window.pointer_up(x, y - 5000.0);
    bench.draw();
    let act = bench.act();
    let Some(Act::Swipe { from, to, took }) = act else {
        panic!("no swipe but {act:?}")
    };
    assert!(from.1 > 500.0 && from.1 < 800.0, "{from:?}");
    assert_eq!(to.1, 0.0, "it ends at the edge of the screen");
    assert!(took >= Duration::from_millis(50) && took <= Duration::from_secs(2));
}

#[test]
fn the_wheel_scrolls_what_is_under_the_pointer() {
    let mut bench = Bench::ready(SIZE);
    let (x, y) = bench.at("screen");
    bench.window.pointer_move(x, y);
    bench
        .window
        .wheel_event(WheelEvent::new(0.0, -60.0).at(x, y));
    bench.draw();
    let Some(Act::Scroll { by, screen, .. }) = bench.act() else {
        panic!("no scroll")
    };
    assert!(by.1 < 0.0);
    assert_eq!(screen, (400.0, 800.0));
}

#[test]
fn keys_go_to_the_device_once_its_screen_was_clicked() {
    let mut bench = Bench::ready(SIZE);
    bench.key(Key::Text("x".into()), Mods::NONE);
    assert_eq!(bench.act(), None, "nothing is typed before that");
    bench.click("screen");
    bench.act();

    let shift = Mods {
        shift: true,
        ..Mods::NONE
    };
    let ctrl = Mods {
        ctrl: true,
        cmd: true,
        ..Mods::NONE
    };
    bench.key(Key::Text("ế".into()), Mods::NONE);
    assert_eq!(bench.act(), Some(Act::Type("ế".into())));
    bench.key(Key::Text("@".into()), Mods { alt: true, ..ctrl });
    assert_eq!(bench.act(), Some(Act::Type("@".into())), "AltGr");
    bench.key(Key::Text(" ".into()), Mods::NONE);
    assert_eq!(bench.act(), Some(Act::Type(" ".into())));
    bench.key(Key::Enter, Mods::NONE);
    assert_eq!(bench.act(), key("return", &[]));
    bench.key(Key::Backspace, Mods::NONE);
    assert_eq!(bench.act(), key("delete", &[]));
    bench.key(Key::Left, shift);
    assert_eq!(bench.act(), key("left", &["shift"]));
    bench.key(Key::Command('a'), ctrl);
    assert_eq!(bench.act(), key("a", &["command"]));
    let both = Mods {
        shift: true,
        ..ctrl
    };
    bench.key(Key::Command('h'), both);
    assert_eq!(bench.act(), Some(Act::Button("home")));

    bench.key(Key::Tab, Mods::NONE);
    assert_eq!(bench.act(), None, "Tab moves on in the window");
    assert!(!bench.window.state.typing);
}

#[test]
fn an_input_method_sends_only_finished_words() {
    let mut bench = Bench::ready(SIZE);
    bench.click("screen");
    bench.act();
    assert!(
        bench
            .window
            .state
            .compose(&Ime::Preedit("vie".into(), None, Vec::new()))
    );
    bench.window.invalidate();
    bench.draw();
    assert_eq!(bench.act(), None);
    assert!(bench.shows("vie"), "the person sees what they compose");
    assert!(bench.window.state.compose(&Ime::Commit("việt".into())));
    assert_eq!(bench.act(), Some(Act::Type("việt".into())));
}

#[test]
fn the_buttons_under_the_screen_press_the_devices_own() {
    let mut bench = Bench::ready(SIZE);
    for (shown, sent) in [("home", "home"), ("apps", "app_switcher"), ("lock", "lock")] {
        bench.click(shown);
        assert_eq!(bench.act(), Some(Act::Button(sent)));
    }
}

#[test]
fn a_simulator_that_is_off_offers_to_start_and_says_when_it_does() {
    let mut bench = Bench::ready(SIZE);
    bench.click("device-b");
    assert!(
        bench.window.state.picture.is_none(),
        "the other's screen is gone"
    );
    assert!(bench.shows("This simulator is off"));
    bench.click("power");
    assert_eq!(*bench.powered.borrow(), [("b".to_owned(), true)]);
    assert_eq!(bench.window.state.busy.get("b"), Some(&Busy::Starting));
    assert!(bench.shows("Starting…"));
    assert!(bench.window.find("power").is_none(), "asked once");

    bench.learn(News::Powered("b".into(), Err("No disk space.".into())));
    assert!(bench.shows("No disk space."));
    assert!(
        bench.window.find("power").is_some(),
        "it can be tried again"
    );
    bench.click("dismiss");
    assert!(!bench.shows("No disk space."));
}

#[test]
fn a_running_simulator_shuts_down() {
    let mut bench = Bench::ready(SIZE);
    bench.click("power");
    assert_eq!(*bench.powered.borrow(), [("a".to_owned(), false)]);
    bench.learn(devices("shutdown"));
    bench.learn(News::Powered("a".into(), Ok(())));
    assert!(bench.window.state.picture.is_none());
    assert!(bench.shows("This simulator is off"));
}

#[test]
fn news_about_another_device_changes_nothing_on_screen() {
    let mut bench = Bench::new(SIZE);
    bench.learn(devices("booted"));
    bench.learn(frame("b"));
    assert!(bench.window.state.picture.is_none());
    assert!(bench.shows("Waiting for the screen…"));
}

#[test]
fn says_what_is_wrong_and_what_to_do() {
    let mut bench = Bench::new(SIZE);
    assert!(bench.shows("Connecting to Tether…"));
    bench.learn(News::Lost("Start it with: tether serve".into()));
    assert!(bench.shows("Tether is not running") && bench.shows("tether serve"));
    bench.at("retry");
    bench.learn(News::Devices(Vec::new()));
    assert!(bench.shows("No simulators") && bench.shows("Install x86Sim"));

    bench.learn(devices("booted"));
    bench.learn(News::Blind("a".into(), "It is turned.".into()));
    assert!(bench.shows("The screen cannot be shown") && bench.shows("It is turned."));
    bench.learn(frame("a"));
    bench.at("screen");
}

#[test]
fn everything_fits_in_the_smallest_window_with_long_names() {
    let mut bench = Bench::new(SMALLEST);
    let long = "Khách hàng thử nghiệm: iPhone 17 Pro Max with a very long name indeed";
    bench.learn(News::Devices(parse_devices(&json!({"devices": [
        {"id": "a", "name": long, "model": long, "os": "26.3", "platform": "iOS", "state": "booted"},
    ]}))));
    bench.learn(frame("a"));
    bench.learn(News::Elements(
        "a".into(),
        vec![
            Element {
                role: "StaticText".into(),
                label: long.into(),
                value: long.into(),
            };
            40
        ],
    ));
    for key in [
        "screen",
        "home",
        "lock",
        "power",
        "toggle-inspector",
        "toggle-devices",
    ] {
        let (x, y) = bench.at(key);
        assert!(
            x > 0.0 && x < SMALLEST.0 && y > 0.0 && y < SMALLEST.1,
            "{key}: {x}, {y}"
        );
    }
    let screen = bench.at("screen").0;
    bench.click("toggle-inspector");
    bench.click("toggle-devices");
    assert!(bench.window.find("device-a").is_none());
    bench.click("toggle-devices");
    bench.click("toggle-inspector");
    assert_eq!(bench.at("screen").0, screen);
}
