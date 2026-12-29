//! What the window knows, and what a person's clicks and keys do to it.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Duration;

use rune::{Drag, Ime, Key, KeyEvent, Phase, Pixels, WheelEvent};

use crate::work::{Act, Device, Element, Eyes, News};

/// The mouse may move this far, in points on the device, and still tap.
const TAP_SLOP: f32 = 6.0;

pub struct Picture {
    pub pixels: Pixels,
    /// The device's screen in points.
    pub points: (f32, f32),
}

/// What a simulator is busy with until the host says it is done.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Busy {
    Starting,
    Stopping,
}

/// Starts or stops the device with this id, away from the window.
pub type Power = Box<dyn Fn(String, bool)>;

pub struct Window {
    /// Nothing until the host has listed them once.
    pub devices: Option<Vec<Device>>,
    pub chosen: String,
    pub picture: Option<Picture>,
    pub elements: Vec<Element>,
    /// Why there is no connection to the host.
    pub lost: Option<String>,
    /// Why the chosen device's screen cannot be shown.
    pub blind: Option<String>,
    /// Why the last thing the person did failed.
    pub trouble: Option<String>,
    pub busy: BTreeMap<String, Busy>,
    pub shows_devices: bool,
    pub shows_inspector: bool,
    /// Keys go to the device.
    pub typing: bool,
    /// What an input method is composing, which the device does not have yet.
    pub composing: String,
    pressed_at: Option<f64>,
    pub eyes: Arc<Eyes>,
    asks: Sender<(String, Act)>,
    power: Power,
}

impl Window {
    pub fn new(eyes: Arc<Eyes>, asks: Sender<(String, Act)>, power: Power) -> Self {
        Self {
            devices: None,
            chosen: String::new(),
            picture: None,
            elements: Vec::new(),
            lost: None,
            blind: None,
            trouble: None,
            busy: BTreeMap::new(),
            shows_devices: true,
            shows_inspector: true,
            typing: false,
            composing: String::new(),
            pressed_at: None,
            eyes,
            asks,
            power,
        }
    }

    pub fn device(&self) -> Option<&Device> {
        self.devices
            .iter()
            .flatten()
            .find(|device| device.id == self.chosen)
    }

    // MARK: News

    pub fn learn(&mut self, news: News) {
        match news {
            News::Devices(devices) => {
                self.lost = None;
                self.devices = Some(devices);
                if self.device().is_none() {
                    let rows = self.devices.as_deref().unwrap_or_default();
                    let first = rows.iter().find(|row| row.running).or(rows.first());
                    let first = first.map(|row| row.id.clone()).unwrap_or_default();
                    self.show(&first);
                } else if !self.device().is_some_and(|device| device.running) {
                    self.clear();
                }
            }
            News::Lost(why) => {
                self.lost = Some(why);
                self.trouble = None;
                self.devices = None;
                self.busy.clear();
                self.clear();
            }
            // An answer about the device chosen before says nothing about this one.
            News::Frame(device, frame) if device == self.chosen => {
                let (width, height) = frame.pixels;
                self.blind = None;
                self.picture = Some(Picture {
                    pixels: Pixels::from_rgba(width, height, frame.rgba),
                    points: frame.points,
                });
            }
            News::Blind(device, why) if device == self.chosen => {
                self.clear();
                self.blind = Some(why);
            }
            News::Elements(device, elements) if device == self.chosen => self.elements = elements,
            News::Frame(..) | News::Blind(..) | News::Elements(..) => {}
            News::Acted(result) => self.trouble = result.err(),
            News::Powered(device, result) => {
                self.busy.remove(&device);
                self.trouble = result.err();
            }
        }
    }

    fn clear(&mut self) {
        self.picture = None;
        self.elements.clear();
        self.blind = None;
        self.typing = false;
        self.composing.clear();
    }

    // MARK: Choosing

    pub fn show(&mut self, id: &str) {
        if self.chosen == id {
            return;
        }
        self.chosen = id.into();
        self.trouble = None;
        self.clear();
        self.eyes.device(id);
    }

    /// Starts the chosen simulator, or shuts it down.
    pub fn toggle_power(&mut self) {
        let Some((id, on)) = self.device().map(|row| (row.id.clone(), !row.running)) else {
            return;
        };
        if self.busy.contains_key(&id) {
            return;
        }
        let doing = if on { Busy::Starting } else { Busy::Stopping };
        self.trouble = None;
        self.busy.insert(id.clone(), doing);
        (self.power)(id, on);
    }

    // MARK: On the device

    fn ask(&mut self, act: Act) {
        // It fails only while the window closes.
        let _ = self.asks.send((self.chosen.clone(), act));
    }

    pub fn press_button(&mut self, button: &'static str) {
        self.ask(Act::Button(button));
    }

    /// A place on the picture as a place on the device's screen.
    fn place(&self, at: (f32, f32), size: (f32, f32)) -> Option<(f32, f32)> {
        let points = self.picture.as_ref()?.points;
        let along = |at: f32, size: f32, points: f32| {
            (at / size.max(1.0) * points).clamp(0.0, points - 1.0)
        };
        Some((along(at.0, size.0, points.0), along(at.1, size.1, points.1)))
    }

    /// The mouse on the device's screen: a click taps and a drag swipes, as fast as it was made.
    pub fn drag(&mut self, drag: &Drag, now: f64) {
        match drag.phase {
            Phase::Down => self.pressed_at = Some(now),
            Phase::Up => {
                let began = self.pressed_at.take().unwrap_or(now);
                let size = (drag.w, drag.h);
                let from = self.place((drag.start_x, drag.start_y), size);
                let to = self.place((drag.x, drag.y), size);
                if let Some((from, to)) = from.zip(to) {
                    let moved = (to.0 - from.0).hypot(to.1 - from.1);
                    self.ask(if moved <= TAP_SLOP {
                        Act::Tap(from.0, from.1)
                    } else {
                        let took = Duration::from_secs_f64((now - began).clamp(0.05, 2.0));
                        Act::Swipe { from, to, took }
                    });
                }
            }
            _ => {}
        }
    }

    pub fn wheel(&mut self, wheel: &WheelEvent, size: (f32, f32)) -> bool {
        let Some(at) = self.place((wheel.x, wheel.y), size) else {
            return false;
        };
        let Some(screen) = self.picture.as_ref().map(|picture| picture.points) else {
            return false;
        };
        let by = (wheel.dx, wheel.dy);
        self.ask(Act::Scroll { at, by, screen });
        true
    }

    /// A key for the device. Tab stays with the window, so that the keyboard can leave the screen.
    pub fn key(&mut self, event: &KeyEvent) -> bool {
        if self.picture.is_none() {
            return false;
        }
        let held = event.mods;
        let mut modifiers = Vec::new();
        if held.shift {
            modifiers.push("shift");
        }
        if held.alt {
            modifiers.push("option");
        }
        // Ctrl does on Linux what Command does on the device.
        if held.ctrl {
            modifiers.push("command");
        }
        let name = match &event.key {
            Key::Command('h') if held.shift => {
                self.press_button("home");
                return true;
            }
            Key::Command(character) => character.to_string(),
            // Ctrl and Alt together are AltGr, which only chose the character.
            Key::Text(text) if held.ctrl == held.alt => {
                self.ask(Act::Type(text.clone()));
                return true;
            }
            Key::Text(text) if text == " " => "space".into(),
            Key::Text(text) if text.chars().count() == 1 => text.clone(),
            Key::Enter => "return".into(),
            Key::Backspace => "delete".into(),
            Key::Escape => "escape".into(),
            Key::Left => "left".into(),
            Key::Right => "right".into(),
            Key::Up => "up".into(),
            Key::Down => "down".into(),
            Key::Home => "home".into(),
            Key::End => "end".into(),
            Key::PageUp => "pageup".into(),
            Key::PageDown => "pagedown".into(),
            _ => return false,
        };
        self.ask(Act::Key { name, modifiers });
        true
    }

    /// Text from an input method: only what the person has finished goes to the device.
    pub fn compose(&mut self, event: &Ime) -> bool {
        if !self.typing {
            return false;
        }
        match event {
            Ime::Preedit(text, ..) => self.composing.clone_from(text),
            Ime::Commit(text) => {
                self.composing.clear();
                self.ask(Act::Type(text.clone()));
            }
            Ime::Disabled => self.composing.clear(),
            _ => return false,
        }
        true
    }
}
