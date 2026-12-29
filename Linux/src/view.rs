//! How the window looks: the devices, the chosen one's screen, and what is on it. The layout and
//! its words follow docs/DESIGN.md.

use rune::{Color, Cx, El, Icon, KeyEvent, ScrollSpec, Tx, col, el, icon, row, spacer, text};

use crate::theme::{
    APPS, BODY, HEAD, HOME, LABEL, LEFT_PANE, LOCK, NAME, RIGHT_PANE, SMALL, TITLE, Theme,
};
use crate::window::{Busy, Picture, Window};
use crate::work::{Device, Element};

const SIDEBAR: f32 = 240.0;
const INSPECTOR: f32 = 280.0;
/// The canvas gives way first, down to this.
const CANVAS: f32 = 360.0;
/// The smallest window that holds all three parts.
pub const SMALLEST: (f32, f32) = (SIDEBAR + CANVAS + INSPECTOR, 520.0);
/// What stands above and below the device's screen.
const AROUND: f32 = 190.0;
const BEZEL: f32 = 10.0;

pub fn view(window: &Window, cx: &mut Cx<Window>) -> El {
    let theme = Theme::new(cx.system_dark());
    let (width, height) = cx.window_size();
    let mut room = width;
    let mut all = row().w_full().h_full().fill(theme.canvas);
    if window.shows_devices {
        room -= SIDEBAR;
        all = all
            .child(sidebar(window, &theme).key("sidebar"))
            .child(edge(&theme).key("sidebar-edge"));
    }
    if window.shows_inspector {
        room -= INSPECTOR;
    }
    all = all.child(canvas(window, &theme, (room, height)).key("canvas"));
    if window.shows_inspector {
        all = all
            .child(edge(&theme).key("inspector-edge"))
            .child(inspector(window, &theme).key("inspector-pane"));
    }
    all
}

fn edge(theme: &Theme) -> El {
    el().w(1.0).h_full().fill(theme.line)
}

fn words(words: impl Into<String>, color: Color) -> El {
    text(words.into()).font(SMALL).color(color)
}

/// A button with a word on it. The one main thing to do is filled with the accent.
fn button(key: &'static str, label: &str, theme: &Theme, main: bool) -> El {
    let (fill, ink) = if main {
        (theme.accent, theme.on_accent)
    } else {
        (theme.control, theme.text)
    };
    el().key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .h(30.0)
        .px(14.0)
        .center()
        .radius(15.0)
        .fill(fill)
        .hover(theme.hover)
        .focus_ring(2.0, 2.0, theme.accent)
        .child(text(label.to_owned()).font(LABEL).color(ink))
}

/// A button with an icon, whose name shows when the pointer rests on it.
fn tool(key: &'static str, glyph: &'static Icon, name: &'static str, theme: &Theme) -> El {
    el().key(key)
        .role("button")
        .label(name)
        .help(name)
        .focusable(true)
        .size(34.0, 30.0)
        .center()
        .radius(15.0)
        .hover(theme.hover)
        .focus_ring(2.0, 0.0, theme.accent)
        .child(icon(glyph, 17.0).color(theme.text))
}

// MARK: Devices

fn sidebar(window: &Window, theme: &Theme) -> El {
    let mut list = col().w_full().gap(2.0);
    for device in window.devices.iter().flatten() {
        list = list.child(device_row(window, device, theme));
    }
    col()
        .w(SIDEBAR)
        .h_full()
        .px(10.0)
        .py(12.0)
        .gap(6.0)
        .fill(theme.sidebar)
        .child(
            text("Simulators")
                .font(HEAD)
                .color(theme.quiet)
                .px(8.0)
                .py(4.0),
        )
        .child(
            col()
                .key("devices")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(list),
        )
}

/// What a device does when no picture says it.
fn state(window: &Window, device: &Device) -> &'static str {
    match window.busy.get(&device.id) {
        Some(Busy::Starting) => "Starting…",
        Some(Busy::Stopping) => "Shutting down…",
        None if device.running => "Running",
        None if device.unavailable.is_some() => "Unavailable",
        None => "Off",
    }
}

fn device_row(window: &Window, device: &Device, theme: &Theme) -> El {
    let chosen = device.id == window.chosen;
    let id = device.id.clone();
    let now = state(window, device);
    row()
        .key(format!("device-{id}"))
        .role("button")
        .label(format!("{}, {now}", device.name))
        .focusable(true)
        .w_full()
        .px(8.0)
        .py(8.0)
        .gap(10.0)
        .items_center()
        .radius(9.0)
        .fill(if chosen {
            theme.selection
        } else {
            theme.sidebar
        })
        .hover(theme.hover)
        .focus_ring(2.0, 0.0, theme.accent)
        .on_press(move |window: &mut Window| window.show(&id))
        .child(tile(window, device, theme))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(device.name.clone())
                        .font(NAME)
                        .color(theme.text)
                        .truncate()
                        .help_when_truncated(device.name.clone()),
                )
                .child(words(format!("{} · {now}", system(device)), theme.quiet).truncate()),
        )
}

fn system(device: &Device) -> String {
    format!("{} {}", device.platform, device.os)
}

/// A device in the list: a lit screen means it runs, and an outline that it is off. A yellow dot
/// on the edge means it is on its way.
fn tile(window: &Window, device: &Device, theme: &Theme) -> El {
    let wide = device.platform == "iPadOS";
    let (border, screen) = if device.running {
        (theme.accent, theme.accent)
    } else {
        (theme.quiet, theme.control)
    };
    let glyph = el()
        .size(if wide { 14.0 } else { 10.0 }, 17.0)
        .radius(3.0)
        .border(1.5, border)
        .fill(screen);
    let tile = el()
        .size(32.0, 32.0)
        .radius(16.0)
        .center()
        .fill(theme.control)
        .child(glyph);
    if window.busy.contains_key(&device.id) {
        let dot = el()
            .size(9.0, 9.0)
            .radius(4.5)
            .fill(theme.caution)
            .border(1.5, theme.sidebar)
            .absolute(23.0, 23.0);
        return tile.child(dot);
    }
    tile
}

// MARK: The device

fn canvas(window: &Window, theme: &Theme, (width, height): (f32, f32)) -> El {
    let middle = match (&window.picture, window.device()) {
        (Some(picture), Some(_)) => screen(window, picture, theme, (width, height)),
        (_, device) => instead(window, device, theme),
    };
    let mut pane = col()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .child(bar(window, theme).key("bar"))
        .child(
            col()
                .key("middle")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .center()
                .child(middle),
        );
    // Over the canvas, so that nothing moves when it comes or goes.
    if let Some(why) = &window.trouble {
        pane = pane.child(trouble(why, theme));
    }
    pane
}

fn bar(window: &Window, theme: &Theme) -> El {
    let mut name = col().grow(1.0).min_w(0.0).gap(1.0);
    let mut power = None;
    if let Some(device) = window.device() {
        name = name
            .child(
                text(device.name.clone())
                    .font(TITLE)
                    .color(theme.text)
                    .truncate(),
            )
            .child(words(system(device), theme.quiet).truncate());
        if device.running && !window.busy.contains_key(&device.id) {
            let stop = button("power", "Shut Down", theme, false);
            power = Some(stop.on_press(|window: &mut Window| window.toggle_power()));
        }
    }
    let devices = tool(
        "toggle-devices",
        &LEFT_PANE,
        "Show or hide the devices",
        theme,
    )
    .on_press(|window: &mut Window| window.shows_devices = !window.shows_devices);
    let inspector = tool(
        "toggle-inspector",
        &RIGHT_PANE,
        "Show or hide the inspector",
        theme,
    )
    .on_press(|window: &mut Window| window.shows_inspector = !window.shows_inspector);
    let bar = row()
        .w_full()
        .h(56.0)
        .px(12.0)
        .gap(10.0)
        .items_center()
        .child(devices)
        .child(name);
    match power {
        Some(power) => bar.child(power),
        None => bar,
    }
    .child(inspector)
}

/// What the canvas says when there is no picture: what happened, then what to do.
fn instead(window: &Window, device: Option<&Device>, theme: &Theme) -> El {
    let say = |title: &str, more: &str| {
        let title = text(title.to_owned()).font(TITLE).color(theme.text);
        let mut both = col()
            .items_center()
            .gap(6.0)
            .px(24.0)
            .child(title.key("title"));
        if !more.is_empty() {
            let more = text(more.to_owned()).font(BODY).color(theme.quiet);
            both = both.child(
                more.key("more")
                    .max_w(320.0)
                    .wrap()
                    .align(rune::Align::Center),
            );
        }
        both
    };
    if let Some(why) = &window.lost {
        let retry = button("retry", "Try Again", theme, true)
            .on_press(|window: &mut Window| window.eyes.nudge());
        return say("Tether is not running", why).child(retry.mt(10.0));
    }
    if window.devices.is_none() {
        return say("Connecting to Tether…", "");
    }
    let Some(device) = device else {
        return say(
            "No simulators",
            "Install x86Sim and create an iPhone or iPad in it. It then appears here.",
        );
    };
    match window.busy.get(&device.id) {
        Some(Busy::Starting) => return say("Starting…", "This can take a few minutes."),
        Some(Busy::Stopping) => return say("Shutting down…", ""),
        None => {}
    }
    if let Some(why) = &window.blind {
        return say("The screen cannot be shown", why);
    }
    if device.running {
        return say("Waiting for the screen…", "");
    }
    if let Some(why) = &device.unavailable {
        return say("This simulator cannot be used now", why);
    }
    let start =
        button("power", "Start", theme, true).on_press(|window: &mut Window| window.toggle_power());
    say("This simulator is off", "").child(start.mt(10.0))
}

/// The device, as large as the canvas allows, and its buttons under it.
fn screen(window: &Window, picture: &Picture, theme: &Theme, (width, height): (f32, f32)) -> El {
    let (across, down) = picture.points;
    let scale = ((height - AROUND) / down)
        .min((width - 48.0) / across)
        .max(0.1);
    let (w, h) = (across * scale, down * scale);
    // An iPad's corners are much less round than an iPhone's.
    let corner = w * if across / down > 0.6 { 0.03 } else { 0.125 };
    let mut glass = el()
        .key("screen")
        .role("image")
        .label("The device's screen. Keys you type go to the device.")
        .size(w, h)
        .radius(corner)
        .continuous_corners()
        .pixels(&picture.pixels)
        .focusable(true)
        .focus_ring(2.0, BEZEL + 3.0, theme.accent)
        .on_focus_change(|window: &mut Window, focused, _| {
            window.typing = focused;
            window.composing.clear();
        })
        .on_layout_bounds_tx(|window: &mut Window, rect, _, tx| {
            window.eyes.edge(rect[2].max(rect[3]) * tx.scale());
        })
        // These go to the device and change nothing here until its next picture.
        .on_drag(|window: &mut Window, drag, tx: &mut Tx| {
            tx.live_only();
            window.drag(drag, tx.clock());
        })
        .on_wheel(move |window: &mut Window, wheel, tx: &mut Tx| {
            tx.live_only();
            window.wheel(&wheel, (w, h))
        })
        .on_key(|window: &mut Window, event: &KeyEvent, tx: &mut Tx| {
            let taken = window.key(event);
            if taken {
                tx.live_only();
            }
            taken
        });
    if window.typing {
        glass = glass.child(composer(window, theme, (w, h)));
    }
    let body = el()
        .padding(BEZEL)
        .radius(corner + BEZEL)
        .continuous_corners()
        .fill(Color::srgb(0x050506))
        .border(1.5, Color::srgb(0x6a6a70))
        .shadow(10.0, 30.0, theme.shadow)
        .child(glass);
    let press = |key, glyph, name, button| {
        tool(key, glyph, name, theme)
            .on_press(move |window: &mut Window| window.press_button(button))
    };
    let buttons = row()
        .padding(3.0)
        .gap(2.0)
        .radius(18.0)
        .fill(theme.raised)
        .border(1.0, theme.line)
        .shadow(3.0, 10.0, theme.shadow)
        .child(press("home", &HOME, "Home", "home"))
        .child(press("apps", &APPS, "App Switcher", "app_switcher"))
        .child(press("lock", &LOCK, "Lock", "lock"));
    col().items_center().gap(18.0).child(body).child(buttons)
}

/// Where an input method shows its choices, and what it is composing until that is finished.
fn composer(window: &Window, theme: &Theme, (w, h): (f32, f32)) -> El {
    let shown = !window.composing.is_empty();
    let mut line = el().ime_cursor().size(1.0, 18.0);
    if shown {
        line = row()
            .ime_cursor()
            .px(12.0)
            .py(6.0)
            .radius(14.0)
            .fill(theme.raised)
            .border(1.0, theme.line)
            .child(text(window.composing.clone()).font(BODY).color(theme.text));
    }
    row()
        .size(w, 40.0)
        .absolute(0.0, h * 0.6)
        .center()
        .child(line)
}

fn trouble(why: &str, theme: &Theme) -> El {
    let card = row()
        .key("trouble")
        .role("alert")
        .max_w(460.0)
        .px(14.0)
        .py(10.0)
        .gap(12.0)
        .items_center()
        .radius(12.0)
        .fill(theme.raised)
        .border(1.0, theme.line)
        .shadow(4.0, 16.0, theme.shadow)
        .child(el().size(8.0, 8.0).radius(4.0).fill(theme.error))
        .child(
            text(why.to_owned())
                .font(BODY)
                .color(theme.text)
                .wrap()
                .shrink()
                .max_lines(4),
        )
        .child(
            button("dismiss", "Dismiss", theme, false)
                .on_press(|window: &mut Window| window.trouble = None),
        );
    row()
        .key("trouble-place")
        .pin(Some(16.0), Some(64.0), Some(16.0), None)
        .justify_center()
        .child(card)
}

// MARK: Inspector

fn inspector(window: &Window, theme: &Theme) -> El {
    let side = col()
        .w(INSPECTOR)
        .h_full()
        .py(12.0)
        .px(12.0)
        .gap(8.0)
        .fill(theme.sidebar);
    let Some(device) = window.device() else {
        return side;
    };
    let head = |words: &'static str| text(words).font(HEAD).color(theme.quiet).px(4.0).py(4.0);
    let mut facts = card(theme)
        .child(fact("Model", &device.model, theme))
        .child(fact(&device.platform, &device.os, theme));
    if let Some(picture) = &window.picture {
        let (width, height) = picture.points;
        facts = facts.child(fact("Screen", &format!("{width} × {height} pt"), theme));
    }
    let facts = facts.child(fact("Status", state(window, device), theme));
    let mut all = col().w_full().gap(8.0).child(head("Device")).child(facts);
    if !window.elements.is_empty() {
        let rows = window.elements.iter().map(|element| line(element, theme));
        all = all
            .child(head("On screen"))
            .child(rows.fold(card(theme), El::child));
    }
    side.child(
        col()
            .key("inspector")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(all),
    )
}

fn card(theme: &Theme) -> El {
    col()
        .w_full()
        .px(12.0)
        .py(4.0)
        .radius(10.0)
        .fill(theme.card)
        .border(1.0, theme.line)
}

fn line(element: &Element, theme: &Theme) -> El {
    let name = if element.label.is_empty() {
        &element.value
    } else {
        &element.label
    };
    let said = !element.label.is_empty() && !element.value.is_empty();
    let more = if said {
        element.value.clone()
    } else {
        kind(&element.role)
    };
    fact(name, &more, theme)
}

/// What an element is, in plain words: `TextField` is a text field.
fn kind(role: &str) -> String {
    match role {
        "StaticText" => return "Text".into(),
        "Other" | "other" => return String::new(),
        _ => {}
    }
    let mut words = String::new();
    for letter in role.chars() {
        if letter.is_uppercase() && !words.is_empty() {
            words.push(' ');
            words.extend(letter.to_lowercase());
        } else {
            words.push(letter);
        }
    }
    words
}

/// The name on the leading side and the value on the trailing side, which gives way last.
fn fact(name: &str, value: &str, theme: &Theme) -> El {
    row()
        .w_full()
        .py(7.0)
        .gap(10.0)
        .items_center()
        .child(
            text(name.to_owned())
                .font(BODY)
                .color(theme.text)
                .truncate()
                .shrink()
                .help_when_truncated(name.to_owned()),
        )
        .child(spacer())
        .child(
            text(value.to_owned())
                .font(BODY)
                .color(theme.quiet)
                .truncate()
                .max_w(150.0)
                .help_when_truncated(value.to_owned()),
        )
}

#[cfg(test)]
mod tests {
    use super::kind;

    #[test]
    fn says_what_an_element_is_in_plain_words() {
        let said = ["StaticText", "TextField", "Button", "Other"].map(kind);
        assert_eq!(said, ["Text", "Text field", "Button", ""]);
    }
}
