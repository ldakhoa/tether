//! The Device Settings tab, with the Mac's sections, labels and order: the display and
//! accessibility settings, the simulated location, sound, language and region, and for an Android
//! emulator its battery, network link, cellular radio, calls and messages, and snapshots.
//!
//! | Control | Tool |
//! |---|---|
//! | Every setting's value | `get_device_settings` |
//! | Toggles, pickers and steppers | `set_device_setting` |
//! | Location | `set_location`, `clear_location` |
//! | Language, Region | `set_device_language` |
//! | Ring, End Call | `incoming_call` |
//! | Send SMS | `incoming_sms` |
//! | Snapshots | `list_emulator_snapshots`, `save_emulator_snapshot`, `load_emulator_snapshot`, `delete_emulator_snapshot` |
//!
//! Return, Space or a click toggles a toggle, or opens a picker's values or a stepper's lower and
//! higher in the status row; the left and right arrows step a picker or a stepper in place. The
//! values are read when the tab opens, after each change and on Control-R. A setting the device
//! does not support is not listed, and one that cannot be read shows "—". Tether asks before a
//! snapshot is loaded or deleted, as it does for any caller.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use chrono::TimeZone as _;
use serde_json::{Map, Value, json};

use super::super::input::Key;
use super::super::panel::fit_text;
use super::calls::first_line;
use super::controls::{Act, Control, Form, Item};
use super::{Answer, Ask, Context, Effects, Tab, Ui, dim, json_of};

const READ: u32 = 1;
const CHANGE: u32 = 2;
const EVENT: u32 = 3;
const SNAPSHOTS: u32 = 4;
const SNAPSHOT: u32 = 5;

/// The ids of menu answers past the values of a picker, and of a prompt.
const CUSTOM: u32 = 100;
const LOWER: u32 = 101;
const RAISE: u32 = 102;
const EXACT: u32 = 103;
const LOAD: u32 = 104;
const DELETE: u32 = 105;
const TYPED: u32 = 106;

/// The keys of a menu's choices, in order.
const CHOICE_KEYS: &str = "1234567890abcdefgh";

/// The Mac's preset places.
const PLACES: [(&str, f64, f64); 8] = [
    ("Cupertino", 37.3349, -122.0090),
    ("New York", 40.7580, -73.9855),
    ("London", 51.5072, -0.1276),
    ("Paris", 48.8584, 2.2945),
    ("Tokyo", 35.6812, 139.7671),
    ("Sydney", -33.8568, 151.2153),
    ("São Paulo", -23.5505, -46.6333),
    ("Cape Town", -33.9249, 18.4241),
];

const NUMBER_HINT: &str = "5550100";
const MESSAGE_HINT: &str = "Your code is 123456.";

/// The display settings, in the Mac's order: the tool's name, the label for an Apple device and
/// for Android.
const DISPLAY: [(&str, &str, &str); 10] = [
    ("appearance", "Appearance", "Theme"),
    ("liquid_glass", "Liquid Glass", "Liquid Glass"),
    ("color_filter", "Color Filter", "Color Correction"),
    ("text_size", "Text Size", "Font Size"),
    ("reduce_motion", "Reduce Motion", "Remove Animations"),
    (
        "increase_contrast",
        "Increase Contrast",
        "High Contrast Text",
    ),
    ("show_borders", "Show Borders", "Show Borders"),
    (
        "reduce_transparency",
        "Reduce Transparency",
        "Reduce Transparency",
    ),
    ("voice_over", "VoiceOver", "VoiceOver"),
    ("slow_animations", "Slow Animations", "Slow Animations"),
];
const BATTERY: [(&str, &str); 4] = [
    ("battery_level", "Level"),
    ("charger", "Charger"),
    ("battery_status", "Status"),
    ("battery_health", "Health"),
];
const AIRPLANE: [(&str, &str); 1] = [("airplane_mode", "Airplane Mode")];
const NETWORK: [(&str, &str); 2] = [("network_speed", "Speed"), ("network_latency", "Latency")];
const CELLULAR: [(&str, &str); 3] = [
    ("cellular_data", "Data"),
    ("cellular_voice", "Voice"),
    ("signal_strength", "Signal"),
];

const APPLE_SIZES: [(&str, &str); 12] = [
    ("Extra Small", "XS"),
    ("Small", "S"),
    ("Medium", "M"),
    ("Large (Default)", "L"),
    ("Extra Large", "XL"),
    ("Extra Extra Large", "XXL"),
    ("Extra Extra Extra Large", "XXXL"),
    ("Accessibility Medium", "AX M"),
    ("Accessibility Large", "AX L"),
    ("Accessibility Extra Large", "AX XL"),
    ("Accessibility XX Large", "AX XXL"),
    ("Accessibility XXX Large", "AX XXXL"),
];
const ANDROID_SIZES: [&str; 12] = [
    "80%",
    "85%",
    "90%",
    "100% (Default)",
    "115%",
    "130%",
    "150%",
    "170%",
    "185%",
    "200%",
    "225%",
    "250%",
];
const SIGNAL: [&str; 5] = [
    "0 (None)",
    "1 (Poor)",
    "2 (Moderate)",
    "3 (Good)",
    "4 (Great)",
];

/// The row a control is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Id {
    Setting(&'static str),
    Location,
    Language,
    Region,
    Number,
    Ring,
    End,
    Message,
    Send,
    Save,
    Snapshot(String),
}

/// One setting as `get_device_settings` reports it.
#[derive(Debug, Clone, PartialEq, Default)]
struct Setting {
    value: Value,
    supported: bool,
    reason: Option<String>,
    choices: Vec<String>,
}

/// A `get_device_settings` result.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Values {
    settings: BTreeMap<String, Setting>,
    language: Option<String>,
    region: Option<String>,
    /// The device's language and region can be read and changed.
    locale: bool,
    /// Liquid Glass is Clear or Tinted, nothing between.
    tint_only: bool,
    error: Option<String>,
}

impl Values {
    pub fn parse(result: &Value) -> Option<Self> {
        let json = json_of(result)?;
        let text = |value: &Value| value.as_str().map(str::to_owned);
        let settings = json
            .get("settings")?
            .as_object()?
            .iter()
            .map(|(name, setting)| {
                let choices = setting["choices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(text)
                    .collect();
                let setting = Setting {
                    value: setting["value"].clone(),
                    supported: setting["supported"].as_bool() == Some(true),
                    reason: text(&setting["reason"]),
                    choices,
                };
                (name.clone(), setting)
            })
            .collect();
        let locale = &json["locale"];
        Some(Self {
            settings,
            language: text(&locale["language"]),
            region: text(&locale["region"]),
            locale: locale["supported"].as_bool() == Some(true),
            tint_only: json["liquidGlassTintOnly"].as_bool() == Some(true),
            error: text(&json["readError"]),
        })
    }

    fn supported(&self, name: &str) -> Option<&Setting> {
        self.settings.get(name).filter(|setting| setting.supported)
    }

    fn value(&self, name: &str) -> &Value {
        self.settings
            .get(name)
            .map_or(&Value::Null, |setting| &setting.value)
    }

    fn set(&mut self, name: &str, value: Value) {
        if let Some(setting) = self.settings.get_mut(name) {
            setting.value = value;
        }
    }

    /// Where the location is said to be.
    fn location(&self) -> Option<(f64, f64)> {
        let value = self.value("location");
        Some((value["latitude"].as_f64()?, value["longitude"].as_f64()?))
    }
}

/// One snapshot of an Android emulator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub id: String,
    pub name: String,
    /// Seconds since 1970.
    pub created: Option<i64>,
    pub bytes: u64,
    pub status: String,
}

/// The snapshots in a `list_emulator_snapshots` result in JSON; `None` when it is not one.
pub fn parse_snapshots(result: &Value) -> Option<Vec<Snapshot>> {
    let snapshots = json_of(result)?.get("snapshots")?.as_array()?.clone();
    Some(
        snapshots
            .iter()
            .filter_map(|snapshot| {
                let name = snapshot["name"].as_str()?.to_owned();
                Some(Snapshot {
                    id: snapshot["id"].as_str().unwrap_or(&name).to_owned(),
                    created: snapshot["created_at"].as_f64().map(|at| at as i64),
                    bytes: snapshot["size_bytes"].as_u64().unwrap_or_default(),
                    status: snapshot["status"].as_str().unwrap_or_default().to_owned(),
                    name,
                })
            })
            .collect(),
    )
}

/// A size as Finder writes one.
fn size_text(bytes: u64) -> String {
    let bytes = bytes as f64;
    if bytes >= 1e9 {
        format!("{:.1} GB", bytes / 1e9)
    } else if bytes >= 1e6 {
        format!("{:.0} MB", bytes / 1e6)
    } else {
        format!("{:.0} KB", bytes / 1e3)
    }
}

/// A snapshot's line under its name: when, how large, and its state.
fn snapshot_detail(snapshot: &Snapshot) -> String {
    let mut parts = Vec::new();
    if let Some(at) = snapshot.created
        && let Some(at) = chrono::Local.timestamp_opt(at, 0).single()
    {
        parts.push(at.format("%-d %b %Y, %H:%M").to_string());
    }
    parts.push(size_text(snapshot.bytes));
    match snapshot.status.as_str() {
        "loaded" => parts.push("Loaded".into()),
        "incompatible" => parts.push("Can't be loaded".into()),
        _ => {}
    }
    parts.join(" · ")
}

/// `home` as "Home", `not-charging` as "Not Charging".
fn title_case(word: &str) -> String {
    word.split('-')
        .map(|part| {
            let mut chars = part.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn number(value: f64) -> String {
    let text = format!("{value:.4}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// What a choice of `setting` is called, in full and short enough for a menu.
fn choice_titles(setting: &str, choice: &str, index: usize, android: bool) -> (String, String) {
    let both = |title: &str| (title.to_owned(), title.to_owned());
    match setting {
        "text_size" if android => match ANDROID_SIZES.get(index) {
            Some(title) => (
                (*title).to_owned(),
                title.trim_end_matches(" (Default)").to_owned(),
            ),
            None => both(choice),
        },
        "text_size" => match APPLE_SIZES.get(index) {
            Some((full, short)) => ((*full).to_owned(), (*short).to_owned()),
            None => both(choice),
        },
        "color_filter" => match choice {
            "protanopia" => ("Red/Green (Protanopia)".into(), "Protanopia".into()),
            "deuteranopia" => ("Green/Red (Deuteranopia)".into(), "Deuteranopia".into()),
            "tritanopia" => ("Blue/Yellow (Tritanopia)".into(), "Tritanopia".into()),
            _ => both(&title_case(choice)),
        },
        "charger" => both(match choice {
            "ac" => "AC Charger",
            "none" => "Not Plugged In",
            other => other,
        }),
        "battery_health" => both(&match choice {
            "overheat" => "Overheated".into(),
            "overvoltage" => "Over Voltage".into(),
            "failure" => "Failure".into(),
            other => title_case(other),
        }),
        "network_speed" if choice == "full" => both("No Limit"),
        "network_speed" => both(&choice.to_uppercase()),
        "network_latency" if choice == "none" => both("None"),
        "network_latency" => both(&choice.to_uppercase()),
        _ => both(&title_case(choice)),
    }
}

/// The values a picker offers: what is sent and what each is called.
fn choices(values: &Values, setting: &str, android: bool) -> Vec<(Value, String, String)> {
    if setting == "liquid_glass" {
        return vec![
            (json!(0.0), "Clear".into(), "Clear".into()),
            (json!(1.0), "Tinted".into(), "Tinted".into()),
        ];
    }
    let Some(listed) = values.settings.get(setting) else {
        return Vec::new();
    };
    let mut out: Vec<(Value, String, String)> = listed
        .choices
        .iter()
        .enumerate()
        .map(|(index, choice)| {
            let (full, short) = choice_titles(setting, choice, index, android);
            (json!(choice), full, short)
        })
        .collect();
    // The Mac lists the fastest network first.
    if setting == "network_speed" {
        out.reverse();
    }
    out
}

/// Which of the picker's values is chosen now.
fn chosen_index(
    values: &Values,
    setting: &str,
    choices: &[(Value, String, String)],
) -> Option<usize> {
    let value = values.value(setting);
    let wanted = match setting {
        "liquid_glass" => return value.as_f64().map(|v| usize::from(v >= 0.5)),
        "network_speed" | "network_latency" => &value["preset"],
        _ => value,
    };
    choices.iter().position(|(choice, _, _)| choice == wanted)
}

fn is_stepper(values: &Values, setting: &str) -> bool {
    matches!(setting, "volume" | "battery_level" | "signal_strength")
        || (setting == "liquid_glass" && !values.tint_only)
}

fn is_toggle(setting: &str) -> bool {
    matches!(
        setting,
        "increase_contrast"
            | "reduce_motion"
            | "reduce_transparency"
            | "show_borders"
            | "voice_over"
            | "slow_animations"
            | "airplane_mode"
    )
}

/// The control a setting is, with its value.
fn control_of(values: &Values, setting: &str, android: bool) -> Control {
    let value = values.value(setting);
    if is_toggle(setting) {
        return Control::Toggle(value.as_bool());
    }
    if is_stepper(values, setting) {
        let text = match setting {
            "battery_level" => value.as_u64().map(|v| format!("{v}%")),
            "signal_strength" => value
                .as_u64()
                .and_then(|v| SIGNAL.get(v as usize))
                .map(|title| (*title).to_owned()),
            _ => value.as_f64().map(|v| format!("{:.0}%", v * 100.0)),
        };
        return Control::Stepper(text);
    }
    let choices = choices(values, setting, android);
    let mut text = chosen_index(values, setting, &choices).map(|index| choices[index].1.clone());
    // A speed or a delay that is none of the presets.
    if text.is_none() && setting == "network_speed" {
        text = value["upload_kbps"]
            .as_f64()
            .zip(value["download_kbps"].as_f64())
            .map(|(up, down)| format!("↑{} ↓{} kbps", number(up), number(down)));
    }
    if text.is_none() && setting == "network_latency" {
        text = value["minimum_ms"]
            .as_f64()
            .zip(value["maximum_ms"].as_f64())
            .map(|(low, high)| format!("{}–{} ms", number(low), number(high)));
    }
    Control::Picker(text)
}

/// "None", a preset's name, or the coordinates.
fn location_title(location: Option<(f64, f64)>) -> String {
    let Some((latitude, longitude)) = location else {
        return "None".into();
    };
    PLACES
        .iter()
        .find(|(_, lat, lon)| (lat - latitude).abs() < 1e-4 && (lon - longitude).abs() < 1e-4)
        .map_or_else(
            || format!("{}, {}", number(latitude), number(longitude)),
            |(name, _, _)| (*name).to_owned(),
        )
}

/// A latitude and a longitude typed with a comma or a space between them.
pub fn parse_coordinates(text: &str) -> Result<(f64, f64), String> {
    let parts: Vec<&str> = text
        .split([',', ' '])
        .filter(|part| !part.is_empty())
        .collect();
    let [latitude, longitude] = parts[..] else {
        return Err("Type a latitude and a longitude, such as 48.8584, 2.2945.".into());
    };
    match (latitude.parse::<f64>(), longitude.parse::<f64>()) {
        (Ok(lat), Ok(lon)) if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) => {
            Ok((lat, lon))
        }
        _ => Err("A latitude is from -90 to 90, a longitude from -180 to 180.".into()),
    }
}

/// Up to 15 digits, with an optional + first.
fn is_phone_number(text: &str) -> bool {
    let digits = text.strip_prefix('+').unwrap_or(text);
    (1..=15).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Load {
    Idle,
    Loading,
    Ready,
    Failed(String),
}

pub struct DeviceSettings {
    values: Values,
    load: Load,
    snapshots: Vec<Snapshot>,
    listing: Load,
    form: Form<Id>,
    /// The number calls and messages come from, and the message, as typed.
    number: String,
    message: String,
    /// The row a menu or a prompt in the status row is about.
    asking: Option<Id>,
    /// Changes sent and not yet answered; values read meanwhile may be older than them.
    changing: u32,
    /// What is being done, and since when.
    busy: Option<(String, Instant)>,
}

impl Default for DeviceSettings {
    fn default() -> Self {
        Self {
            values: Values::default(),
            load: Load::Idle,
            snapshots: Vec::new(),
            listing: Load::Idle,
            form: Form::default(),
            number: String::new(),
            message: String::new(),
            asking: None,
            changing: 0,
            busy: None,
        }
    }
}

fn is_emulator(context: &Context) -> bool {
    context
        .row
        .map_or_else(|| context.is_android(), |row| row.kind == "emulator")
}

impl DeviceSettings {
    fn read(&mut self, effects: &mut Effects) {
        let mut arguments = Map::new();
        arguments.insert("format".into(), json!("json"));
        effects.call(Ask::read(READ, "get_device_settings", arguments));
        if self.load != Load::Ready {
            self.load = Load::Loading;
        }
    }

    fn list_snapshots(&mut self, context: &Context, effects: &mut Effects) {
        if !is_emulator(context) || !context.has("list_emulator_snapshots") {
            return;
        }
        let mut arguments = Map::new();
        arguments.insert("format".into(), json!("json"));
        effects.call(Ask::read(SNAPSHOTS, "list_emulator_snapshots", arguments));
        if self.listing != Load::Ready {
            self.listing = Load::Loading;
        }
    }

    /// The rows, as the values stand.
    fn items(&self, context: &Context) -> Vec<Item<Id>> {
        let mut items = Vec::new();
        if self.load != Load::Ready {
            return items;
        }
        let android = context.is_android();
        let values = &self.values;
        let row = |name: &'static str, label: &str| {
            values
                .supported(name)
                .map(|_| Item::row(Id::Setting(name), label, control_of(values, name, android)))
        };
        let section = |items: &mut Vec<Item<Id>>, title: &str, rows: Vec<Item<Id>>| {
            if !rows.is_empty() {
                items.push(Item::Heading(title.into()));
                items.extend(rows);
            }
        };
        items.extend(
            DISPLAY
                .iter()
                .filter_map(|(name, apple, other)| row(name, if android { other } else { apple })),
        );
        if values.supported("location").is_some() && context.has("set_location") {
            section(
                &mut items,
                "Location",
                vec![Item::row(
                    Id::Location,
                    "Location",
                    Control::Picker(Some(location_title(values.location()))),
                )],
            );
        }
        let volume = if android { "Media Volume" } else { "Sound" };
        section(
            &mut items,
            "Sound",
            row("volume", volume).into_iter().collect(),
        );
        if values.locale && context.has("set_device_language") {
            let text = |value: &Option<String>| Control::Text(value.clone(), "—");
            section(
                &mut items,
                "Language & Region",
                vec![
                    Item::row(Id::Language, "Language", text(&values.language)),
                    Item::row(Id::Region, "Region", text(&values.region)),
                ],
            );
        }
        let all = |rows: &[(&'static str, &str)]| -> Vec<Item<Id>> {
            rows.iter()
                .filter_map(|(name, label)| row(name, label))
                .collect()
        };
        let airplane = all(&AIRPLANE);
        if !airplane.is_empty() {
            section(&mut items, "Connection", airplane);
            items.push(Item::Note(
                "Takes the device off the network, and stays on through a restart.".into(),
            ));
        }
        section(&mut items, "Battery", all(&BATTERY));
        let network = all(&NETWORK);
        if !network.is_empty() {
            section(&mut items, "Emulated Network", network);
            items.push(Item::Note(
                "Slows all of the emulator's traffic. The Network tab's conditions slow only the requests it captures."
                    .into(),
            ));
        }
        let cellular = all(&CELLULAR);
        if !cellular.is_empty() {
            section(&mut items, "Cellular", cellular);
            items.push(Item::Note(
                "The emulator's status bar takes up to half a minute to show a new signal.".into(),
            ));
        }
        if is_emulator(context) {
            self.event_items(context, &mut items);
            self.snapshot_items(context, &mut items);
        }
        items
    }

    fn event_items(&self, context: &Context, items: &mut Vec<Item<Id>>) {
        let (calls, messages) = (context.has("incoming_call"), context.has("incoming_sms"));
        if !calls && !messages {
            return;
        }
        let typed = |text: &str| Some(text.to_owned()).filter(|text| !text.is_empty());
        items.push(Item::Heading("Calls and Messages".into()));
        items.push(Item::row(
            Id::Number,
            "From",
            Control::Text(typed(&self.number), NUMBER_HINT),
        ));
        if calls {
            items.push(Item::row(Id::Ring, "Ring", Control::Button));
            items.push(Item::row(Id::End, "End Call", Control::Button));
        }
        if messages {
            items.push(Item::row(
                Id::Message,
                "Message",
                Control::Text(typed(&self.message), MESSAGE_HINT),
            ));
            items.push(Item::row(Id::Send, "Send SMS", Control::Button));
        }
    }

    fn snapshot_items(&self, context: &Context, items: &mut Vec<Item<Id>>) {
        if !context.has("list_emulator_snapshots") {
            return;
        }
        items.push(Item::Heading("Snapshots".into()));
        match &self.listing {
            Load::Failed(text) => items.push(Item::Note(text.clone())),
            Load::Ready if self.snapshots.is_empty() => items.push(Item::Note(
                "No snapshots. Save one to come back to this state later.".into(),
            )),
            Load::Ready => {}
            Load::Idle | Load::Loading => {
                items.push(Item::Note("Reading the snapshots…".into()));
            }
        }
        items.extend(self.snapshots.iter().map(|snapshot| Item::Entry {
            id: Id::Snapshot(snapshot.id.clone()),
            title: snapshot.name.clone(),
            detail: snapshot_detail(snapshot),
        }));
        if context.has("save_emulator_snapshot") {
            items.push(Item::row(Id::Save, "Save Snapshot…", Control::Button));
        }
    }

    /// Asks Tether to change something, saying `doing` while it runs.
    fn change(
        &mut self,
        tag: u32,
        tool: &'static str,
        arguments: Value,
        doing: String,
        context: &Context,
        effects: &mut Effects,
    ) -> bool {
        if !context.has(tool) {
            effects.say(format!("This Tether does not offer {tool}."));
            return false;
        }
        let Value::Object(arguments) = arguments else {
            return false;
        };
        effects.call(Ask::act(tag, tool, arguments));
        if tag == CHANGE {
            self.changing += 1;
        }
        self.busy = Some((doing, context.now));
        true
    }

    /// Sets `setting` and shows the new value at once, so that the next step starts from it;
    /// the read that follows says what the device took.
    fn set(
        &mut self,
        setting: &'static str,
        value: Value,
        context: &Context,
        effects: &mut Effects,
    ) {
        let shown = match setting {
            "network_speed" | "network_latency" => json!({"preset": value}),
            _ => value.clone(),
        };
        let arguments = json!({"setting": setting, "value": value});
        let doing = format!("Setting {}", setting.replace('_', " "));
        if self.change(
            CHANGE,
            "set_device_setting",
            arguments,
            doing,
            context,
            effects,
        ) {
            self.values.set(setting, shown);
        }
    }

    fn step(&mut self, setting: &'static str, by: isize, context: &Context, effects: &mut Effects) {
        let android = context.is_android();
        let value = self.values.value(setting);
        if is_stepper(&self.values, setting) {
            let next = match setting {
                "battery_level" => value
                    .as_i64()
                    .map(|v| json!((v + 5 * by as i64).clamp(0, 100))),
                "signal_strength" => value.as_i64().map(|v| json!((v + by as i64).clamp(0, 4))),
                _ => value.as_f64().map(|v| {
                    let tenths = (v * 10.0).round() as i64 + by as i64;
                    json!(tenths.clamp(0, 10) as f64 / 10.0)
                }),
            };
            match next {
                Some(next) if next.as_f64() != value.as_f64() => {
                    self.set(setting, next, context, effects);
                }
                Some(_) => {}
                None => effects.say("Its value could not be read."),
            }
            return;
        }
        let choices = choices(&self.values, setting, android);
        let Some(at) = chosen_index(&self.values, setting, &choices) else {
            effects.say("Press Return to choose a value.");
            return;
        };
        let next = at
            .saturating_add_signed(by)
            .min(choices.len().saturating_sub(1));
        if next != at {
            self.set(setting, choices[next].0.clone(), context, effects);
        }
    }

    fn menu(
        &mut self,
        id: Id,
        title: &str,
        choices: Vec<(char, String, u32)>,
        effects: &mut Effects,
    ) {
        effects.ui = Some(Ui::Menu {
            title: title.to_owned(),
            choices,
        });
        self.asking = Some(id);
    }

    fn prompt(&mut self, id: Id, label: &str, text: String, effects: &mut Effects) {
        effects.ui = Some(Ui::Prompt {
            label: label.to_owned(),
            text,
            id: TYPED,
        });
        self.asking = Some(id);
    }

    /// Return, Space or a click on a setting.
    fn open_setting(&mut self, setting: &'static str, context: &Context, effects: &mut Effects) {
        let android = context.is_android();
        let title = DISPLAY
            .iter()
            .find(|(name, _, _)| *name == setting)
            .map(|(_, apple, other)| if android { *other } else { *apple })
            .or_else(|| {
                [&AIRPLANE[..], &BATTERY[..], &NETWORK[..], &CELLULAR[..]]
                    .concat()
                    .iter()
                    .find(|(name, _)| *name == setting)
                    .map(|(_, label)| *label)
            })
            .unwrap_or(if android { "Media Volume" } else { "Sound" });
        if is_toggle(setting) {
            if let Some(on) = self.values.value(setting).as_bool() {
                self.set(setting, json!(!on), context, effects);
            } else {
                let choices = vec![('y', "On".to_owned(), 1), ('n', "Off".to_owned(), 0)];
                self.menu(Id::Setting(setting), title, choices, effects);
            }
            return;
        }
        if is_stepper(&self.values, setting) {
            let mut offered = vec![
                ('-', "Lower".to_owned(), LOWER),
                ('+', "Higher".to_owned(), RAISE),
            ];
            if setting == "battery_level" {
                offered.push(('e', "Enter…".to_owned(), EXACT));
            }
            self.menu(Id::Setting(setting), title, offered, effects);
            return;
        }
        let mut offered: Vec<(char, String, u32)> = choices(&self.values, setting, android)
            .into_iter()
            .zip(CHOICE_KEYS.chars())
            .enumerate()
            .map(|(index, ((_, _, short), key))| (key, short, index as u32))
            .collect();
        if matches!(setting, "network_speed" | "network_latency") {
            offered.push(('z', "Custom…".to_owned(), CUSTOM));
        }
        if !offered.is_empty() {
            self.menu(Id::Setting(setting), title, offered, effects);
        }
    }

    fn open_location(&mut self, context: &Context, effects: &mut Effects) {
        let mut offered = Vec::new();
        if context.has("clear_location") {
            offered.push(('n', "None".to_owned(), 0));
        }
        offered.extend(
            PLACES
                .iter()
                .zip(CHOICE_KEYS.chars())
                .enumerate()
                .map(|(index, ((name, _, _), key))| (key, (*name).to_owned(), index as u32 + 1)),
        );
        offered.push(('c', "Custom…".to_owned(), CUSTOM));
        self.menu(Id::Location, "Location", offered, effects);
    }

    fn set_location(
        &mut self,
        latitude: f64,
        longitude: f64,
        context: &Context,
        effects: &mut Effects,
    ) {
        let arguments = json!({"latitude": latitude, "longitude": longitude});
        let doing = "Setting the location".to_owned();
        if self.change(
            CHANGE,
            "set_location",
            arguments.clone(),
            doing,
            context,
            effects,
        ) {
            self.values.set("location", arguments);
        }
    }

    /// Ring, End Call and Send SMS, with what is typed.
    fn send_event(&mut self, id: &Id, context: &Context, effects: &mut Effects) {
        if self.number.is_empty() {
            effects.say("Type a number in From first.");
            return;
        }
        let number = self.number.clone();
        let (tool, arguments, doing) = match id {
            Id::Ring => (
                "incoming_call",
                json!({"action": "ring", "number": number}),
                "Ringing",
            ),
            Id::End => (
                "incoming_call",
                json!({"action": "end", "number": number}),
                "Ending the call",
            ),
            _ if self.message.is_empty() => {
                effects.say("Type a message first.");
                return;
            }
            _ => (
                "incoming_sms",
                json!({"number": number, "text": self.message}),
                "Sending the message",
            ),
        };
        self.change(EVENT, tool, arguments, doing.into(), context, effects);
    }

    /// Return, Space or a click on the row `id`.
    fn activate(&mut self, id: Id, context: &Context, effects: &mut Effects) {
        match id {
            Id::Setting(setting) => self.open_setting(setting, context, effects),
            Id::Location => self.open_location(context, effects),
            Id::Language => {
                let text = self.values.language.clone().unwrap_or_default();
                self.prompt(id, "Language (a code such as fr or zh-Hans)", text, effects);
            }
            Id::Region => {
                let text = self.values.region.clone().unwrap_or_default();
                self.prompt(id, "Region (a country code such as FR)", text, effects);
            }
            Id::Number => {
                let text = self.number.clone();
                self.prompt(id, "From the number", text, effects);
            }
            Id::Message => {
                let text = self.message.clone();
                self.prompt(id, "Message", text, effects);
            }
            Id::Ring | Id::End | Id::Send => self.send_event(&id, context, effects),
            Id::Save => {
                let taken = |name: &str| {
                    self.snapshots
                        .iter()
                        .any(|snapshot| snapshot.name.eq_ignore_ascii_case(name))
                };
                let text = (self.snapshots.len() + 1..)
                    .map(|n| format!("Snapshot {n}"))
                    .find(|name| !taken(name))
                    .unwrap_or_default();
                self.prompt(id, "Save the snapshot as", text, effects);
            }
            Id::Snapshot(ref snapshot) => {
                let Some(found) = self.snapshots.iter().find(|s| s.id == *snapshot) else {
                    return;
                };
                let title = found.name.clone();
                let mut offered = Vec::new();
                if context.has("load_emulator_snapshot") && found.status != "incompatible" {
                    offered.push(('l', "Load…".to_owned(), LOAD));
                }
                if context.has("delete_emulator_snapshot") {
                    offered.push(('d', "Delete…".to_owned(), DELETE));
                }
                if offered.is_empty() {
                    effects.say(format!("Nothing to do to {title} from here."));
                    return;
                }
                self.menu(id, &title, offered, effects);
            }
        }
    }

    /// What was typed into the prompt about `id`.
    fn typed(&mut self, id: Id, text: &str, context: &Context, effects: &mut Effects) {
        let trimmed = text.trim();
        match id {
            Id::Location => match parse_coordinates(trimmed) {
                Ok((latitude, longitude)) => {
                    self.set_location(latitude, longitude, context, effects);
                }
                Err(why) => effects.say(why),
            },
            Id::Language | Id::Region if !trimmed.is_empty() => {
                let (key, doing) = if id == Id::Language {
                    ("language", "Setting the language")
                } else {
                    ("region", "Setting the region")
                };
                let arguments = json!({key: trimmed});
                self.change(
                    CHANGE,
                    "set_device_language",
                    arguments,
                    doing.into(),
                    context,
                    effects,
                );
            }
            Id::Number if trimmed.is_empty() || is_phone_number(trimmed) => {
                self.number = trimmed.to_owned();
            }
            Id::Number => effects.say("A number is up to 15 digits, with an optional + first."),
            Id::Message if text.encode_utf16().count() <= 500 => self.message = text.to_owned(),
            Id::Message => effects.say("A message holds up to 500 characters."),
            Id::Save if !trimmed.is_empty() => {
                let arguments = json!({"name": trimmed});
                let doing = format!("Saving {trimmed}");
                self.change(
                    SNAPSHOT,
                    "save_emulator_snapshot",
                    arguments,
                    doing,
                    context,
                    effects,
                );
            }
            Id::Setting("battery_level") => {
                match trimmed.trim_end_matches('%').trim().parse::<u8>() {
                    Ok(level) if level <= 100 => {
                        self.set("battery_level", json!(level), context, effects);
                    }
                    _ => effects.say("A battery level is a whole number from 0 to 100."),
                }
            }
            // The tool reads a speed or a delay as typed, and says what it takes.
            Id::Setting(setting) if !trimmed.is_empty() => {
                let arguments = json!({"setting": setting, "value": trimmed});
                let doing = format!("Setting {}", setting.replace('_', " "));
                self.change(
                    CHANGE,
                    "set_device_setting",
                    arguments,
                    doing,
                    context,
                    effects,
                );
            }
            _ => {}
        }
    }

    /// The answer to a menu about `id`.
    fn picked(&mut self, id: Id, choice: u32, context: &Context, effects: &mut Effects) {
        match id {
            Id::Setting(setting) => match choice {
                LOWER => self.step(setting, -1, context, effects),
                RAISE => self.step(setting, 1, context, effects),
                EXACT => {
                    let text = self.values.value(setting).to_string();
                    self.prompt(id, "Battery level, 0 to 100", text, effects);
                }
                CUSTOM => {
                    let label = if setting == "network_speed" {
                        "Speed in kbps, or upload:download"
                    } else {
                        "Delay in ms, or minimum:maximum"
                    };
                    self.prompt(id, label, String::new(), effects);
                }
                choice if is_toggle(setting) => {
                    self.set(setting, json!(choice == 1), context, effects);
                }
                index => {
                    let choices = choices(&self.values, setting, context.is_android());
                    if let Some((value, _, _)) = choices.get(index as usize) {
                        self.set(setting, value.clone(), context, effects);
                    }
                }
            },
            Id::Location => match choice {
                CUSTOM => {
                    let text = self
                        .values
                        .location()
                        .map_or_else(String::new, |(lat, lon)| {
                            format!("{}, {}", number(lat), number(lon))
                        });
                    self.prompt(id, "Latitude, longitude", text, effects);
                }
                0 => {
                    let doing = "Clearing the location".to_owned();
                    if self.change(CHANGE, "clear_location", json!({}), doing, context, effects) {
                        self.values.set("location", Value::Null);
                    }
                }
                place => {
                    if let Some((_, latitude, longitude)) = PLACES.get(place as usize - 1) {
                        self.set_location(*latitude, *longitude, context, effects);
                    }
                }
            },
            Id::Snapshot(snapshot) => {
                let name = self
                    .snapshots
                    .iter()
                    .find(|s| s.id == snapshot)
                    .map_or_else(|| snapshot.clone(), |s| s.name.clone());
                let (tool, doing) = if choice == LOAD {
                    ("load_emulator_snapshot", "Loading")
                } else {
                    ("delete_emulator_snapshot", "Deleting")
                };
                self.change(
                    SNAPSHOT,
                    tool,
                    json!({"name": snapshot}),
                    format!("{doing} {name}"),
                    context,
                    effects,
                );
            }
            _ => {}
        }
    }

    fn footer(&self, width: usize, context: &Context) -> Option<String> {
        if let Some((doing, since)) = &self.busy {
            let seconds = context.now.saturating_duration_since(*since).as_secs();
            return Some(format!(
                "\x1b[1m{}\x1b[0m",
                fit_text(&format!(" {doing}… {seconds} s"), width)
            ));
        }
        match &self.load {
            Load::Failed(text) => Some(dim(&format!(" {text}"), width)),
            _ => self
                .values
                .error
                .as_ref()
                .map(|text| dim(&format!(" {text}"), width)),
        }
    }
}

impl Tab for DeviceSettings {
    fn title(&self) -> &'static str {
        "Device Settings"
    }

    fn short(&self) -> &'static str {
        "Settings"
    }

    fn unavailable(&self, context: &Context) -> Option<String> {
        if !context.has("get_device_settings") {
            return Some("This Tether does not read device settings (get_device_settings).".into());
        }
        context.is_off().then(|| {
            format!(
                "{} is not running: start it to see its settings.",
                context.name()
            )
        })
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn due(&mut self, context: &Context, effects: &mut Effects) {
        if self.load == Load::Idle {
            self.read(effects);
        }
        // Once the list has said that the device is an emulator.
        if self.listing == Load::Idle {
            self.list_snapshots(context, effects);
        }
    }

    fn deadline(&self) -> Option<Instant> {
        // The clock of a change running.
        self.busy
            .as_ref()
            .map(|(_, since)| *since + Duration::from_secs(since.elapsed().as_secs() + 1))
    }

    fn answer(&mut self, tag: u32, answer: Answer, context: &Context, effects: &mut Effects) {
        let failure = |answer: Answer| match answer {
            Answer::Done(_) => "Tether's answer could not be read.".to_owned(),
            Answer::Failed(text) => text,
            Answer::Declined => "Declined.".into(),
            Answer::Missing(tool) => format!("This Tether does not offer {tool}."),
        };
        match tag {
            READ => {
                // Older than a change still on its way: another read follows that.
                if self.changing > 0 {
                    return;
                }
                let parsed = match &answer {
                    Answer::Done(result) => Values::parse(result),
                    _ => None,
                };
                match parsed {
                    Some(values) => {
                        self.values = values;
                        self.load = Load::Ready;
                    }
                    None => self.load = Load::Failed(failure(answer)),
                }
            }
            SNAPSHOTS => {
                let parsed = match &answer {
                    Answer::Done(result) => parse_snapshots(result),
                    _ => None,
                };
                match parsed {
                    Some(snapshots) => {
                        self.snapshots = snapshots;
                        self.listing = Load::Ready;
                    }
                    None => self.listing = Load::Failed(failure(answer)),
                }
            }
            _ => {
                let doing = self.busy.take().map(|(doing, _)| doing).unwrap_or_default();
                match answer {
                    Answer::Done(result) => effects
                        .say(first_line(&result).unwrap_or_else(|| format!("{doing}: done."))),
                    Answer::Declined => effects.say(format!("{doing}: declined.")),
                    other => effects.say(failure(other)),
                }
                if tag == CHANGE {
                    self.changing = self.changing.saturating_sub(1);
                    self.read(effects);
                } else if tag == SNAPSHOT {
                    // A snapshot loaded brings its own settings back.
                    self.read(effects);
                    self.list_snapshots(context, effects);
                }
            }
        }
    }

    fn key(&mut self, key: Key, context: &Context, effects: &mut Effects) -> bool {
        if key == Key::Control('r') {
            self.read(effects);
            self.list_snapshots(context, effects);
            return true;
        }
        let items = self.items(context);
        match self.form.key(key, &items) {
            Some(Act::Moved) => {}
            Some(Act::Activate(id)) => self.activate(id, context, effects),
            Some(Act::Step(Id::Setting(setting), by)) if !is_toggle(setting) => {
                self.step(setting, by, context, effects);
            }
            Some(Act::Step(Id::Setting(setting), by)) => {
                let on = by > 0;
                if self.values.value(setting).as_bool() != Some(on) {
                    self.set(setting, json!(on), context, effects);
                }
            }
            Some(Act::Step(..)) => {}
            None => return false,
        }
        true
    }

    fn click(&mut self, line: usize, context: &Context, effects: &mut Effects) {
        if let Some(id) = self.form.click(line) {
            self.activate(id, context, effects);
        }
    }

    fn scroll(&mut self, by: isize) {
        self.form.scroll(by);
    }

    fn chosen(&mut self, id: u32, text: Option<String>, context: &Context, effects: &mut Effects) {
        let Some(row) = self.asking.take() else {
            return;
        };
        if id != TYPED {
            self.picked(row, id, context, effects);
        } else if let Some(text) = text {
            self.typed(row, &text, context, effects);
        }
    }

    fn draw(&mut self, width: usize, rows: usize, focused: bool, context: &Context) -> Vec<String> {
        let items = self.items(context);
        if items.is_empty() {
            return match &self.load {
                Load::Idle | Load::Loading => vec![dim(" Reading the settings…", width)],
                Load::Failed(text) => super::controls::wrap(text, width.saturating_sub(2))
                    .into_iter()
                    .map(|line| dim(&format!(" {line}"), width))
                    .collect(),
                Load::Ready => {
                    let why = self.values.error.clone().or_else(|| {
                        self.values
                            .settings
                            .values()
                            .find_map(|setting| setting.reason.clone())
                    });
                    let mut lines = vec![fit_text(" No Settings Available", width)];
                    lines.extend(
                        super::controls::wrap(&why.unwrap_or_default(), width.saturating_sub(2))
                            .into_iter()
                            .map(|line| dim(&format!(" {line}"), width)),
                    );
                    lines
                }
            };
        }
        let footer = self.footer(width, context);
        self.form.draw(&items, footer, width, rows, focused)
    }

    fn hint(&self, context: &Context) -> String {
        let what = match self.form.chosen() {
            Some(Id::Setting(setting)) if is_toggle(setting) => "Return toggles",
            Some(Id::Setting(setting)) if is_stepper(&self.values, setting) => {
                "←/→ lowers and raises"
            }
            Some(Id::Setting(_)) => "Return chooses · ←/→ steps",
            Some(Id::Location) => "Return chooses",
            Some(Id::Ring) => "Return rings",
            Some(Id::End) => "Return ends the call",
            Some(Id::Send) => "Return sends",
            Some(Id::Save) => "Return saves",
            Some(Id::Snapshot(_)) if context.has("load_emulator_snapshot") => {
                "Return loads or deletes"
            }
            _ => "Return types",
        };
        format!("{what} · ^R reloads")
    }
}

#[cfg(test)]
mod tests {
    use super::super::calls::tests::text;
    use super::super::tests::context;
    use super::super::{Mirror, strip};
    use super::*;
    use crate::watch::Meta;
    use crate::watch::sidebar::Row;

    const TOOLS: [&str; 11] = [
        "get_device_settings",
        "set_device_setting",
        "set_location",
        "clear_location",
        "set_device_language",
        "incoming_call",
        "incoming_sms",
        "list_emulator_snapshots",
        "save_emulator_snapshot",
        "load_emulator_snapshot",
        "delete_emulator_snapshot",
    ];

    fn row(kind: &str, platform: &str) -> Row {
        Row {
            id: "00000000-0000-0000-0000-00000000A001".into(),
            name: "Test Device".into(),
            kind: kind.into(),
            platform: platform.into(),
            os: "26.1".into(),
            state: "booted".into(),
            reason: None,
        }
    }

    /// A tab, the device it shows and the tools there are.
    struct Fixture {
        tab: DeviceSettings,
        row: Row,
        meta: Meta,
        mirror: Mirror,
        tools: Vec<String>,
    }

    impl Fixture {
        fn new(kind: &str, platform: &str) -> Self {
            Self {
                tab: DeviceSettings::default(),
                row: row(kind, platform),
                meta: Meta::default(),
                mirror: Mirror::default(),
                tools: TOOLS.map(str::to_owned).to_vec(),
            }
        }

        fn with<T>(&mut self, then: impl FnOnce(&mut DeviceSettings, &Context) -> T) -> T {
            let context = context(Some(&self.row), &self.meta, &self.mirror, &self.tools);
            then(&mut self.tab, &context)
        }

        fn due(&mut self) -> Effects {
            let mut effects = Effects::default();
            self.with(|tab, context| tab.due(context, &mut effects));
            effects
        }

        fn answer(&mut self, tag: u32, answer: Answer) -> Effects {
            let mut effects = Effects::default();
            self.with(|tab, context| tab.answer(tag, answer, context, &mut effects));
            effects
        }

        fn loaded(mut self, result: Value) -> Self {
            self.due();
            self.answer(READ, Answer::Done(result));
            self
        }

        fn key(&mut self, key: Key) -> Effects {
            let mut effects = Effects::default();
            assert!(
                self.with(|tab, context| tab.key(key, context, &mut effects)),
                "{key:?}"
            );
            effects
        }

        fn chosen(&mut self, id: u32, text: Option<&str>) -> Effects {
            let mut effects = Effects::default();
            let text = text.map(str::to_owned);
            self.with(|tab, context| tab.chosen(id, text, context, &mut effects));
            effects
        }

        /// The lines without styles or trailing spaces.
        fn draw(&mut self, width: usize, rows: usize) -> Vec<String> {
            let lines = self.with(|tab, context| tab.draw(width, rows, true, context));
            lines
                .iter()
                .map(|line| {
                    assert_eq!(strip(line).chars().count(), width, "{:?}", strip(line));
                    strip(line).trim_end().to_owned()
                })
                .collect()
        }

        /// Selects the row whose line starts with `label`, by a click that does nothing else.
        fn select(&mut self, label: &str) {
            let lines = self.draw(48, 200);
            let line = lines
                .iter()
                // Rows are indented by two, titles by one.
                .position(|line| line.starts_with(&format!("  {label}")))
                .unwrap_or_else(|| panic!("no {label} in {lines:#?}"));
            self.tab.form.click(line).expect("a row");
        }

        /// Return on the row `label`.
        fn activate(&mut self, label: &str) -> Effects {
            self.select(label);
            self.key(Key::Enter)
        }
    }

    fn setting(value: Value, supported: bool, choices: &[&str]) -> Value {
        json!({"value": value, "supported": supported,
               "reason": (!supported).then_some("This device does not report this setting."),
               "choices": choices})
    }

    const SIZES: [&str; 12] = [
        "extra-small",
        "small",
        "medium",
        "large",
        "extra-large",
        "extra-extra-large",
        "extra-extra-extra-large",
        "accessibility-medium",
        "accessibility-large",
        "accessibility-extra-large",
        "accessibility-extra-extra-large",
        "accessibility-extra-extra-extra-large",
    ];
    const FILTERS: [&str; 5] = [
        "none",
        "grayscale",
        "protanopia",
        "deuteranopia",
        "tritanopia",
    ];
    const STATES: [&str; 5] = ["home", "roaming", "searching", "denied", "off"];

    fn result(settings: Value, locale: bool, tint_only: bool, error: Option<&str>) -> Value {
        let mut all = Map::new();
        for name in [
            "appearance",
            "text_size",
            "increase_contrast",
            "reduce_motion",
            "reduce_transparency",
            "show_borders",
            "voice_over",
            "slow_animations",
            "color_filter",
            "liquid_glass",
            "volume",
            "battery_level",
            "charger",
            "battery_status",
            "battery_health",
            "network_speed",
            "network_latency",
            "cellular_data",
            "cellular_voice",
            "signal_strength",
            "airplane_mode",
            "location",
        ] {
            all.insert(name.into(), setting(Value::Null, false, &[]));
        }
        for (name, value) in settings.as_object().expect("settings") {
            all.insert(name.clone(), value.clone());
        }
        text(
            &json!({
                "settings": all,
                "locale": {"language": locale.then_some("en"), "region": locale.then_some("US"),
                           "supported": locale, "reason": null},
                "liquidGlassTintOnly": tint_only,
                "readError": error,
            })
            .to_string(),
            false,
        )
    }

    fn apple() -> Value {
        result(
            json!({
                "appearance": setting(json!("light"), true, &["light", "dark"]),
                "text_size": setting(json!("large"), true, &SIZES),
                "increase_contrast": setting(json!(false), true, &[]),
                "reduce_motion": setting(json!(true), true, &[]),
                "reduce_transparency": setting(Value::Null, true, &[]),
                "color_filter": setting(json!("none"), true, &FILTERS),
                "liquid_glass": setting(json!(0.5), true, &[]),
                "volume": setting(json!(0.5), true, &[]),
                "location": setting(Value::Null, true, &[]),
            }),
            true,
            false,
            None,
        )
    }

    fn emulator() -> Value {
        result(
            json!({
                "appearance": setting(json!("dark"), true, &["light", "dark"]),
                "text_size": setting(json!("large"), true, &SIZES),
                "reduce_motion": setting(json!(false), true, &[]),
                "volume": setting(json!(1.0), true, &[]),
                "battery_level": setting(json!(80), true, &[]),
                "charger": setting(json!("ac"), true, &["none", "ac"]),
                "battery_status": setting(json!("not-charging"), true,
                    &["unknown", "charging", "discharging", "not-charging", "full"]),
                "battery_health": setting(json!("overheat"), true,
                    &["good", "overheat", "dead", "overvoltage", "failure"]),
                "network_speed": setting(
                    json!({"preset": "full", "upload_kbps": 0.0, "download_kbps": 0.0}), true,
                    &["gsm", "hscsd", "gprs", "umts", "edge", "hsdpa", "lte", "evdo", "full"]),
                "network_latency": setting(
                    json!({"preset": null, "minimum_ms": 100, "maximum_ms": 300}), true,
                    &["none", "umts", "edge", "gsm"]),
                "cellular_data": setting(json!("home"), true, &STATES),
                "cellular_voice": setting(json!("roaming"), true, &STATES),
                "signal_strength": setting(json!(3), true, &[]),
                "location": setting(json!({"latitude": 48.8584, "longitude": 2.2945}), true, &[]),
            }),
            false,
            false,
            None,
        )
    }

    fn snapshots() -> Value {
        text(
            &json!({"snapshots": [
                {"id": "signed_in", "name": "Signed in", "created_at": 1754000000,
                 "size_bytes": 2_100_000_000u64, "status": "loaded"},
                {"id": "old", "name": "Old", "created_at": null, "size_bytes": 512_000_000u64,
                 "status": "incompatible"},
            ]})
            .to_string(),
            false,
        )
    }

    fn sent(effects: &Effects) -> Vec<(u32, &str, Value)> {
        effects
            .calls
            .iter()
            .map(|ask| (ask.tag, ask.tool, Value::Object(ask.arguments.clone())))
            .collect()
    }

    /// The set of one setting and nothing else.
    fn assert_set(effects: &Effects, setting: &str, value: Value) {
        assert_eq!(
            sent(effects),
            [(
                CHANGE,
                "set_device_setting",
                json!({"setting": setting, "value": value})
            )]
        );
    }

    fn menu(effects: &Effects) -> (String, Vec<(char, String, u32)>) {
        match &effects.ui {
            Some(Ui::Menu { title, choices }) => (title.clone(), choices.clone()),
            other => panic!("{other:?} is no menu"),
        }
    }

    fn prompted(effects: &Effects) -> (String, String) {
        match &effects.ui {
            Some(Ui::Prompt { label, text, id }) => {
                assert_eq!(*id, TYPED);
                (label.clone(), text.clone())
            }
            other => panic!("{other:?} is no prompt"),
        }
    }

    #[test]
    fn the_values_are_read_when_shown_and_listed_as_the_mac_lists_them() {
        let mut f = Fixture::new("simulator", "iOS");
        assert_eq!(
            sent(&f.due()),
            [(READ, "get_device_settings", json!({"format": "json"}))]
        );
        assert!(f.due().calls.is_empty());
        assert_eq!(f.draw(40, 4), [" Reading the settings…"]);
        f.answer(READ, Answer::Done(apple()));
        assert_eq!(
            f.draw(44, 40),
            [
                "  Appearance                        Light ▾",
                "  Liquid Glass                      ‹ 50% ›",
                "  Color Filter                       None ▾",
                "  Text Size               Large (Default) ▾",
                "  Reduce Motion                        ● On",
                "  Increase Contrast                   ○ Off",
                "  Reduce Transparency                     —",
                "",
                " Location",
                "  Location                           None ▾",
                "",
                " Sound",
                "  Sound                             ‹ 50% ›",
                "",
                " Language & Region",
                "  Language                               en",
                "  Region                                 US",
            ]
        );
    }

    #[test]
    fn an_emulator_adds_its_battery_network_radio_calls_and_snapshots() {
        let mut f = Fixture::new("emulator", "android");
        assert_eq!(
            sent(&f.due()),
            [
                (READ, "get_device_settings", json!({"format": "json"})),
                (
                    SNAPSHOTS,
                    "list_emulator_snapshots",
                    json!({"format": "json"})
                ),
            ]
        );
        f.answer(READ, Answer::Done(emulator()));
        f.answer(SNAPSHOTS, Answer::Done(snapshots()));
        let lines = f.draw(48, 80);
        // The date is in this Mac's time zone, so only what follows it is looked at.
        let lines: Vec<&str> = lines
            .iter()
            .map(|line| match line.find(" · ") {
                Some(at) => &line[at + " · ".len()..],
                None => line,
            })
            .collect();
        assert_eq!(
            lines,
            [
                "  Theme                                  Dark ▾",
                "  Font Size                    100% (Default) ▾",
                "  Remove Animations                       ○ Off",
                "",
                " Location",
                "  Location                              Paris ▾",
                "",
                " Sound",
                "  Media Volume                         ‹ 100% ›",
                "",
                " Battery",
                "  Level                                 ‹ 80% ›",
                "  Charger                          AC Charger ▾",
                "  Status                         Not Charging ▾",
                "  Health                           Overheated ▾",
                "",
                " Emulated Network",
                "  Speed                              No Limit ▾",
                "  Latency                          100–300 ms ▾",
                "  Slows all of the emulator's traffic. The",
                "  Network tab's conditions slow only the",
                "  requests it captures.",
                "",
                " Cellular",
                "  Data                                   Home ▾",
                "  Voice                               Roaming ▾",
                "  Signal                           ‹ 3 (Good) ›",
                "  The emulator's status bar takes up to half a",
                "  minute to show a new signal.",
                "",
                " Calls and Messages",
                "  From                                  5550100",
                "  Ring",
                "  End Call",
                "  Message                  Your code is 123456.",
                "  Send SMS",
                "",
                " Snapshots",
                "  Signed in",
                "2.1 GB · Loaded",
                "  Old",
                "Can't be loaded",
                "  Save Snapshot…",
            ]
        );
        // Control-R reads both again.
        let again = f.key(Key::Control('r'));
        assert_eq!(
            again.calls.iter().map(|ask| ask.tool).collect::<Vec<_>>(),
            ["get_device_settings", "list_emulator_snapshots"]
        );
    }

    #[test]
    fn a_toggle_is_flipped_by_return_space_a_click_or_an_arrow() {
        let mut f = Fixture::new("simulator", "iOS").loaded(apple());
        f.select("Reduce Motion");
        assert_set(&f.key(Key::Enter), "reduce_motion", json!(false));
        // The new value shows at once, so the next press goes back.
        assert_set(&f.key(Key::Char(' ')), "reduce_motion", json!(true));
        assert_set(&f.key(Key::Left), "reduce_motion", json!(false));
        assert!(f.key(Key::Left).calls.is_empty());
        assert_set(&f.key(Key::Right), "reduce_motion", json!(true));
        let line = f
            .draw(44, 40)
            .iter()
            .position(|line| line.contains("Increase Contrast"))
            .unwrap();
        let mut effects = Effects::default();
        f.with(|tab, context| tab.click(line, context, &mut effects));
        assert_set(&effects, "increase_contrast", json!(true));
        assert_eq!(
            f.with(|tab, context| tab.hint(context)),
            "Return toggles · ^R reloads"
        );

        // One that could not be read asks which.
        let effects = f.activate("Reduce Transparency");
        assert_eq!(
            menu(&effects),
            (
                "Reduce Transparency".into(),
                vec![('y', "On".into(), 1), ('n', "Off".into(), 0)]
            )
        );
        assert_set(&f.chosen(1, Some("")), "reduce_transparency", json!(true));
    }

    #[test]
    fn a_picker_offers_its_values_in_a_menu_and_steps_with_the_arrows() {
        let mut f = Fixture::new("simulator", "iOS").loaded(apple());
        let (title, choices) = menu(&f.activate("Appearance"));
        assert_eq!(title, "Appearance");
        assert_eq!(choices, [('1', "Light".into(), 0), ('2', "Dark".into(), 1)]);
        assert_set(&f.chosen(1, Some("")), "appearance", json!("dark"));
        assert!(f.key(Key::Right).calls.is_empty());
        assert_set(&f.key(Key::Left), "appearance", json!("light"));

        // Short names keep the longest menu on one line.
        let (_, choices) = menu(&f.activate("Text Size"));
        let shown: Vec<String> = choices
            .iter()
            .map(|(key, label, _)| format!("{key} {label}"))
            .collect();
        assert_eq!(
            shown.join(" · "),
            "1 XS · 2 S · 3 M · 4 L · 5 XL · 6 XXL · 7 XXXL · 8 AX M · 9 AX L · 0 AX XL · \
             a AX XXL · b AX XXXL"
        );
        assert_set(&f.key(Key::Right), "text_size", json!("extra-large"));
        let (_, choices) = menu(&f.activate("Color Filter"));
        assert_eq!(choices[2], ('3', "Protanopia".into(), 2));
        assert_set(&f.chosen(2, Some("")), "color_filter", json!("protanopia"));
        assert!(
            f.draw(60, 40)
                .iter()
                .any(|line| line.ends_with("Red/Green (Protanopia) ▾"))
        );
        // Closed without a choice.
        assert!(f.chosen(0, Some("")).calls.is_empty());
    }

    #[test]
    fn airplane_mode_is_a_switch_where_the_device_has_one() {
        let held = json!({"airplane_mode": setting(json!(false), true, &[])});
        let mut f = Fixture::new("emulator", "android").loaded(result(held, false, false, None));
        f.select("Airplane Mode");
        assert_set(&f.key(Key::Right), "airplane_mode", json!(true));
    }

    #[test]
    fn a_stepper_moves_by_its_step_and_stops_at_its_ends() {
        let mut f = Fixture::new("emulator", "android").loaded(emulator());
        f.select("Media Volume");
        assert!(f.key(Key::Right).calls.is_empty());
        assert_set(&f.key(Key::Left), "volume", json!(0.9));
        assert_set(&f.key(Key::Left), "volume", json!(0.8));
        f.select("Level");
        assert_set(&f.key(Key::Right), "battery_level", json!(85));
        f.select("Signal");
        assert_set(&f.key(Key::Right), "signal_strength", json!(4));
        assert!(f.key(Key::Right).calls.is_empty());

        let (title, choices) = menu(&f.activate("Signal"));
        assert_eq!(title, "Signal");
        assert_eq!(
            choices,
            [('-', "Lower".into(), LOWER), ('+', "Higher".into(), RAISE)]
        );
        assert_set(&f.chosen(LOWER, Some("")), "signal_strength", json!(3));
        f.activate("Signal");
        assert_set(&f.chosen(RAISE, Some("")), "signal_strength", json!(4));

        // A battery level can also be typed.
        let (_, choices) = menu(&f.activate("Level"));
        assert_eq!(choices[2], ('e', "Enter…".into(), EXACT));
        assert_eq!(
            prompted(&f.chosen(EXACT, Some(""))),
            ("Battery level, 0 to 100".into(), "85".into())
        );
        assert_set(&f.chosen(TYPED, Some(" 37% ")), "battery_level", json!(37));
        f.activate("Level");
        f.chosen(EXACT, Some(""));
        let refused = f.chosen(TYPED, Some("101"));
        assert!(refused.calls.is_empty());
        assert_eq!(
            refused.say.as_deref(),
            Some("A battery level is a whole number from 0 to 100.")
        );
    }

    #[test]
    fn liquid_glass_with_two_choices_is_a_picker() {
        let tinted = result(
            json!({"liquid_glass": setting(json!(1.0), true, &[])}),
            false,
            true,
            None,
        );
        let mut f = Fixture::new("simulator", "iOS").loaded(tinted);
        assert_eq!(f.draw(30, 4), ["  Liquid Glass       Tinted ▾"]);
        let (_, choices) = menu(&f.activate("Liquid Glass"));
        assert_eq!(
            choices,
            [('1', "Clear".into(), 0), ('2', "Tinted".into(), 1)]
        );
        assert_set(&f.chosen(0, Some("")), "liquid_glass", json!(0.0));
    }

    #[test]
    fn the_network_takes_a_preset_or_typed_numbers() {
        let mut f = Fixture::new("emulator", "android").loaded(emulator());
        let (_, choices) = menu(&f.activate("Speed"));
        assert_eq!(choices[0], ('1', "No Limit".into(), 0));
        assert_eq!(choices[1], ('2', "EVDO".into(), 1));
        assert_eq!(choices.last(), Some(&('z', "Custom…".into(), CUSTOM)));
        assert_set(&f.chosen(2, Some("")), "network_speed", json!("lte"));
        assert!(f.draw(30, 80).iter().any(|line| line.ends_with("LTE ▾")));
        f.activate("Latency");
        assert_eq!(
            prompted(&f.chosen(CUSTOM, Some(""))),
            ("Delay in ms, or minimum:maximum".into(), String::new())
        );
        assert_set(
            &f.chosen(TYPED, Some("50:90")),
            "network_latency",
            json!("50:90"),
        );
    }

    #[test]
    fn the_location_is_a_preset_typed_coordinates_or_none() {
        let mut f = Fixture::new("simulator", "iOS").loaded(apple());
        let (_, choices) = menu(&f.activate("Location"));
        assert_eq!(choices.len(), 10);
        assert_eq!(choices[0], ('n', "None".into(), 0));
        assert_eq!(choices[4], ('4', "Paris".into(), 4));
        let effects = f.chosen(4, Some(""));
        assert_eq!(
            sent(&effects),
            [(
                CHANGE,
                "set_location",
                json!({"latitude": 48.8584, "longitude": 2.2945})
            )]
        );
        assert!(f.draw(30, 40).iter().any(|line| line.ends_with("Paris ▾")));

        f.activate("Location");
        assert_eq!(
            prompted(&f.chosen(CUSTOM, Some(""))),
            ("Latitude, longitude".into(), "48.8584, 2.2945".into())
        );
        let effects = f.chosen(TYPED, Some("-33.5 151"));
        assert_eq!(
            sent(&effects),
            [(
                CHANGE,
                "set_location",
                json!({"latitude": -33.5, "longitude": 151.0})
            )]
        );
        assert!(
            f.draw(30, 40)
                .iter()
                .any(|line| line.ends_with("-33.5, 151 ▾"))
        );
        for bad in ["91, 0", "0, 181", "here", "1, 2, 3"] {
            f.activate("Location");
            f.chosen(CUSTOM, Some(""));
            let refused = f.chosen(TYPED, Some(bad));
            assert!(refused.calls.is_empty() && refused.say.is_some(), "{bad}");
        }
        f.activate("Location");
        assert_eq!(
            sent(&f.chosen(0, Some(""))),
            [(CHANGE, "clear_location", json!({}))]
        );
    }

    #[test]
    fn language_and_region_are_typed() {
        let mut f = Fixture::new("simulator", "iOS").loaded(apple());
        assert_eq!(
            prompted(&f.activate("Language")),
            (
                "Language (a code such as fr or zh-Hans)".into(),
                "en".into()
            )
        );
        assert_eq!(
            sent(&f.chosen(TYPED, Some(" fr "))),
            [(CHANGE, "set_device_language", json!({"language": "fr"}))]
        );
        f.activate("Region");
        assert_eq!(
            sent(&f.chosen(TYPED, Some("FR"))),
            [(CHANGE, "set_device_language", json!({"region": "FR"}))]
        );
        f.activate("Region");
        assert!(f.chosen(TYPED, Some(" ")).calls.is_empty());
        f.activate("Region");
        assert!(f.chosen(TYPED, None).calls.is_empty());
    }

    #[test]
    fn calls_and_messages_need_a_number_and_a_message() {
        let mut f = Fixture::new("emulator", "android").loaded(emulator());
        for row in ["Ring", "End Call", "Send SMS"] {
            let refused = f.activate(row);
            assert!(refused.calls.is_empty());
            assert_eq!(refused.say.as_deref(), Some("Type a number in From first."));
        }
        assert_eq!(
            prompted(&f.activate("From")),
            ("From the number".into(), String::new())
        );
        assert_eq!(
            f.chosen(TYPED, Some("12a")).say.as_deref(),
            Some("A number is up to 15 digits, with an optional + first.")
        );
        f.activate("From");
        f.chosen(TYPED, Some("+15550100"));
        assert_eq!(
            sent(&f.activate("Ring")),
            [(
                EVENT,
                "incoming_call",
                json!({"action": "ring", "number": "+15550100"})
            )]
        );
        assert_eq!(
            sent(&f.activate("End Call")),
            [(
                EVENT,
                "incoming_call",
                json!({"action": "end", "number": "+15550100"})
            )]
        );
        assert_eq!(
            f.activate("Send SMS").say.as_deref(),
            Some("Type a message first.")
        );
        f.activate("Message");
        f.chosen(TYPED, Some("Your code is 123456."));
        assert_eq!(
            sent(&f.activate("Send SMS")),
            [(
                EVENT,
                "incoming_sms",
                json!({"number": "+15550100", "text": "Your code is 123456."})
            )]
        );
        f.activate("Message");
        assert_eq!(
            f.chosen(TYPED, Some(&"x".repeat(501))).say.as_deref(),
            Some("A message holds up to 500 characters.")
        );
        // Answered: said, with nothing to read again.
        let answered = f.answer(EVENT, Answer::Done(text("Ringing from +15550100.", false)));
        assert_eq!(answered.say.as_deref(), Some("Ringing from +15550100."));
        assert!(answered.calls.is_empty());
    }

    #[test]
    fn snapshots_are_saved_loaded_and_deleted() {
        let mut f = Fixture::new("emulator", "android").loaded(emulator());
        f.answer(SNAPSHOTS, Answer::Done(snapshots()));
        assert_eq!(
            prompted(&f.activate("Save Snapshot")),
            ("Save the snapshot as".into(), "Snapshot 3".into())
        );
        let effects = f.chosen(TYPED, Some("Snapshot 3"));
        assert_eq!(
            sent(&effects),
            [(
                SNAPSHOT,
                "save_emulator_snapshot",
                json!({"name": "Snapshot 3"})
            )]
        );
        assert!(
            f.draw(40, 200)
                .last()
                .is_some_and(|line| line == " Saving Snapshot 3… 0 s")
        );
        assert!(f.tab.deadline().is_some());
        let answered = f.answer(SNAPSHOT, Answer::Done(text("Saved.", false)));
        assert_eq!(answered.say.as_deref(), Some("Saved."));
        assert_eq!(
            answered
                .calls
                .iter()
                .map(|ask| ask.tool)
                .collect::<Vec<_>>(),
            ["get_device_settings", "list_emulator_snapshots"]
        );
        assert!(f.tab.deadline().is_none());

        let (title, choices) = menu(&f.activate("Signed in"));
        assert_eq!(title, "Signed in");
        assert_eq!(
            choices,
            [('l', "Load…".into(), LOAD), ('d', "Delete…".into(), DELETE)]
        );
        assert_eq!(
            sent(&f.chosen(LOAD, Some(""))),
            [(
                SNAPSHOT,
                "load_emulator_snapshot",
                json!({"name": "signed_in"})
            )]
        );
        assert_eq!(
            f.answer(SNAPSHOT, Answer::Declined).say.as_deref(),
            Some("Loading Signed in: declined.")
        );
        // One that cannot be loaded can still be deleted.
        let (_, choices) = menu(&f.activate("Old"));
        assert_eq!(choices, [('d', "Delete…".into(), DELETE)]);
        assert_eq!(
            sent(&f.chosen(DELETE, Some(""))),
            [(SNAPSHOT, "delete_emulator_snapshot", json!({"name": "old"}))]
        );
    }

    #[test]
    fn no_snapshots_and_a_list_that_fails_say_so() {
        let mut f = Fixture::new("emulator", "android").loaded(emulator());
        assert!(
            f.draw(60, 200)
                .contains(&"  Reading the snapshots…".to_owned())
        );
        f.answer(SNAPSHOTS, Answer::Done(text(r#"{"snapshots": []}"#, false)));
        let lines = f.draw(70, 200);
        assert!(
            lines
                .contains(&"  No snapshots. Save one to come back to this state later.".to_owned()),
            "{lines:#?}"
        );
        f.answer(
            SNAPSHOTS,
            Answer::Failed("The emulator does not answer.".into()),
        );
        assert!(
            f.draw(60, 200)
                .contains(&"  The emulator does not answer.".to_owned())
        );
    }

    #[test]
    fn a_read_from_before_a_change_still_on_its_way_is_ignored() {
        let mut f = Fixture::new("simulator", "iOS").loaded(apple());
        f.activate("Reduce Motion");
        f.key(Key::Enter);
        // The first change answered: read again, but that value is older than the second change.
        let answered = f.answer(
            CHANGE,
            Answer::Done(text("Set reduce_motion to off.", false)),
        );
        assert_eq!(answered.say.as_deref(), Some("Set reduce_motion to off."));
        assert_eq!(answered.calls[0].tool, "get_device_settings");
        let older = result(
            json!({"reduce_motion": setting(json!(false), true, &[])}),
            false,
            false,
            None,
        );
        f.answer(READ, Answer::Done(older.clone()));
        assert!(
            f.draw(30, 40)
                .contains(&"  Reduce Motion          ● On".to_owned())
        );
        f.answer(CHANGE, Answer::Failed("It could not be set.".into()));
        f.answer(READ, Answer::Done(older));
        assert_eq!(f.draw(30, 4), ["  Reduce Motion         ○ Off"]);
    }

    #[test]
    fn what_cannot_be_read_or_changed_is_said() {
        // A read that fails, then one that is not an answer.
        let mut f = Fixture::new("simulator", "iOS");
        f.due();
        f.answer(READ, Answer::Failed("Test Device is not ready.".into()));
        assert_eq!(f.draw(40, 4), [" Test Device is not ready."]);
        f.key(Key::Control('r'));
        f.answer(READ, Answer::Done(text("nonsense", false)));
        assert_eq!(f.draw(50, 4), [" Tether's answer could not be read."]);

        // A device with nothing to set.
        let mut f = Fixture::new("physical", "iOS").loaded(result(json!({}), false, false, None));
        assert_eq!(
            f.draw(60, 4),
            [
                " No Settings Available",
                " This device does not report this setting."
            ]
        );

        // Values that could not be read show as dashes, with why at the bottom.
        let failed = result(
            json!({"appearance": setting(Value::Null, true, &["light", "dark"])}),
            false,
            false,
            Some("The device did not answer."),
        );
        let mut f = Fixture::new("simulator", "iOS").loaded(failed);
        assert_eq!(
            f.draw(40, 3),
            [
                "  Appearance                          —",
                "",
                " The device did not answer."
            ]
        );
        assert_eq!(
            f.key(Key::Right).say.as_deref(),
            Some("Press Return to choose a value.")
        );

        // Tools that are not there.
        let mut f = Fixture::new("simulator", "iOS");
        f.tools = vec!["get_device_settings".into()];
        let mut f = f.loaded(apple());
        let lines = f.draw(44, 40);
        assert!(!lines.iter().any(|line| line.contains("Location")));
        assert!(!lines.iter().any(|line| line.contains("Language")));
        let refused = f.activate("Reduce Motion");
        assert!(refused.calls.is_empty());
        assert_eq!(
            refused.say.as_deref(),
            Some("This Tether does not offer set_device_setting.")
        );
        f.tools.clear();
        assert_eq!(
            f.with(|tab, context| tab.unavailable(context)).as_deref(),
            Some("This Tether does not read device settings (get_device_settings).")
        );
        f.tools = vec!["get_device_settings".into()];
        f.row.state = "shutdown".into();
        assert_eq!(
            f.with(|tab, context| tab.unavailable(context)).as_deref(),
            Some("Test Device is not running: start it to see its settings.")
        );
    }

    #[test]
    fn a_narrow_and_short_panel_keeps_its_width_and_the_selection_in_view() {
        let mut f = Fixture::new("emulator", "android").loaded(emulator());
        for width in [0, 1, 6, 14, 24] {
            f.draw(width, 5);
        }
        f.draw(30, 6);
        f.key(Key::End);
        let end = f.draw(30, 6);
        assert!(end.contains(&"  Save Snapshot…".to_owned()), "{end:#?}");
        f.with(|tab, _| tab.scroll(-200));
        assert_eq!(f.draw(30, 6)[0], "  Theme                Dark ▾");
        f.tab.reset();
        assert_eq!(f.draw(30, 6), [" Reading the settings…"]);
    }
}
