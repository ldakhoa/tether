//! Tether's colours, type and icons on Linux. The colours are the ones the browser page uses.

use rune::tok::TextStyle;
use rune::{Color, Icon};

pub struct Theme {
    pub canvas: Color,
    pub sidebar: Color,
    pub raised: Color,
    pub card: Color,
    pub line: Color,
    pub text: Color,
    pub quiet: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub selection: Color,
    pub hover: Color,
    pub control: Color,
    pub caution: Color,
    pub error: Color,
    pub shadow: Color,
}

impl Theme {
    pub fn new(dark: bool) -> Self {
        if dark {
            Self {
                canvas: Color::srgb(0x1a1a1c),
                sidebar: Color::srgb(0x222224),
                raised: Color::srgb(0x2c2c2f),
                card: Color::srgba(0xffffff0b),
                line: Color::srgba(0xffffff14),
                text: Color::srgba(0xffffffeb),
                quiet: Color::srgba(0xffffff8f),
                accent: Color::srgb(0x0a84ff),
                on_accent: Color::srgb(0xffffff),
                selection: Color::srgba(0xffffff17),
                hover: Color::srgba(0xffffff0f),
                control: Color::srgba(0xffffff1c),
                caution: Color::srgb(0xffd60a),
                error: Color::srgb(0xff453a),
                shadow: Color::srgba(0x00000059),
            }
        } else {
            Self {
                canvas: Color::srgb(0xffffff),
                sidebar: Color::srgb(0xf3f3f5),
                raised: Color::srgb(0xffffff),
                card: Color::srgba(0x00000008),
                line: Color::srgba(0x00000016),
                text: Color::srgba(0x000000e0),
                quiet: Color::srgba(0x00000085),
                accent: Color::srgb(0x007aff),
                on_accent: Color::srgb(0xffffff),
                selection: Color::srgba(0x00000011),
                hover: Color::srgba(0x0000000b),
                control: Color::srgba(0x00000014),
                caution: Color::srgb(0xffcc00),
                error: Color::srgb(0xff3b30),
                shadow: Color::srgba(0x0000001f),
            }
        }
    }
}

pub const TITLE: TextStyle = TextStyle::new(15.0, 600.0);
pub const NAME: TextStyle = TextStyle::new(14.0, 500.0);
pub const HEAD: TextStyle = TextStyle::new(12.0, 600.0);
pub const BODY: TextStyle = TextStyle::new(13.0, 400.0);
pub const LABEL: TextStyle = TextStyle::new(13.0, 500.0);
pub const SMALL: TextStyle = TextStyle::new(12.0, 400.0);

pub static HOME: Icon = Icon {
    name: "home",
    view: 16.0,
    body: r#"<path d="M2.5 7.5L8 2.75L13.5 7.5M4 6.5V13H6.75V9.5H9.25V13H12V6.5" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" stroke-linecap="round" fill="none"/>"#,
};
pub static APPS: Icon = Icon {
    name: "app-switcher",
    view: 16.0,
    body: r#"<rect x="6" y="2.75" width="7.5" height="10.5" rx="1.75" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M3.75 4.25C3 4.4 2.5 5 2.5 5.75V10.25C2.5 11 3 11.6 3.75 11.75" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" fill="none"/>"#,
};
pub static LOCK: Icon = Icon {
    name: "lock",
    view: 16.0,
    body: r#"<rect x="3.5" y="7" width="9" height="6.5" rx="1.5" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M5.5 7V5A2.5 2.5 0 0 1 10.5 5V7" stroke="currentColor" stroke-width="1.3" fill="none"/>"#,
};
pub static LEFT_PANE: Icon = Icon {
    name: "devices",
    view: 16.0,
    body: r#"<rect x="1.75" y="3" width="12.5" height="10" rx="2" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M6 3V13" stroke="currentColor" stroke-width="1.3"/>"#,
};
pub static RIGHT_PANE: Icon = Icon {
    name: "inspector",
    view: 16.0,
    body: r#"<rect x="1.75" y="3" width="12.5" height="10" rx="2" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M10 3V13" stroke="currentColor" stroke-width="1.3"/>"#,
};
