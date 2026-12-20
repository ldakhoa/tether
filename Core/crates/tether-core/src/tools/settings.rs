//! The device settings and location tools: `get_device_settings`, `set_device_setting`,
//! `set_location`, `clear_location` and `play_route`.
//!
//! None of them asks the user first: they only change what the device pretends or how it looks,
//! each is undone by setting it back, and they touch nothing of the user's on this Mac. The ones
//! that change something take the device's turn, like input does.
//!
//! A setting the device cannot change fails with the device's own reason and the settings it
//! does support, so the agent never has to guess.

use std::time::Duration;

use serde_json::{Map, Value, json};

use super::args::Args;
use super::catalog::Tool;
use super::{ToolFailure, ToolOutput};
use crate::device::DeviceSession;
use crate::model::{
    Capabilities, DeviceDescriptor, DeviceError, DeviceKind, DevicePlatform, DevicePosture,
    FoldRequest, HINGE_MAX_DEGREES, PostureState,
};
use crate::settings::*;

/// A route is at most this many points.
pub const MAX_ROUTE_POINTS: usize = 500;
/// Speeds are in metres per second: 0.1 is a slow walk, 1000 is faster than any plane.
pub const MIN_SPEED: f64 = 0.1;
pub const MAX_SPEED: f64 = 1000.0;
/// A walking-to-cycling pace for a route that names no speed.
pub const DEFAULT_SPEED: f64 = 10.0;

#[derive(Debug, Clone, PartialEq)]
pub enum SettingsCall {
    Get {
        json: bool,
    },
    Set(DeviceSetting),
    /// `posture` or `hinge_angle` on a foldable.
    Fold(FoldRequest),
    SetLocation(GeoLocation),
    ClearLocation,
    PlayRoute {
        route: Vec<GeoLocation>,
        speed: f64,
    },
}

// MARK: Catalog entries

impl Tool {
    pub fn is_settings(self) -> bool {
        matches!(
            self,
            Self::GetDeviceSettings
                | Self::SetDeviceSetting
                | Self::SetLocation
                | Self::ClearLocation
                | Self::PlayRoute
        )
    }
}

pub fn name(tool: Tool) -> &'static str {
    match tool {
        Tool::GetDeviceSettings => "get_device_settings",
        Tool::SetDeviceSetting => "set_device_setting",
        Tool::SetLocation => "set_location",
        Tool::ClearLocation => "clear_location",
        Tool::PlayRoute => "play_route",
        other => unreachable!("{other:?} is not a settings tool"),
    }
}

pub fn title(tool: Tool) -> &'static str {
    match tool {
        Tool::GetDeviceSettings => "Read device settings",
        Tool::SetDeviceSetting => "Change device setting",
        Tool::SetLocation => "Set location",
        Tool::ClearLocation => "Clear location",
        Tool::PlayRoute => "Play route",
        other => unreachable!("{other:?} is not a settings tool"),
    }
}

pub fn description(tool: Tool) -> &'static str {
    match tool {
        Tool::GetDeviceSettings => {
            "Read the device's settings (appearance, text size, increase contrast, reduce motion, reduce transparency, show borders, VoiceOver, slow animations, colour filter, Liquid Glass, volume, an Android emulator's battery, network link and cellular radio, an Android device's airplane mode, and the simulated location) and say which of them this device can change; simulators, emulators and physical phones differ, so call it before set_device_setting. An iPhone or iPad simulator's volume is its own level, applied on top of the Mac's volume; 0 means it is muted. On a foldable (iPhone Duo or foldable Android) it also gives the posture and the display in use (Cover when closed, Inner when open), whose size coordinates are in."
        }
        Tool::SetDeviceSetting => {
            "Change one device setting, such as appearance, text size, increase contrast, reduce motion, show borders, VoiceOver, slow animations, colour filter or volume, to check an app in Dark Mode, at large text, with an accessibility option on or with its animations slowed. On an Android emulator, battery_level, charger, battery_status and battery_health set what its battery reports, network_speed and network_latency slow its whole network link, and cellular_data, cellular_voice and signal_strength set what its cellular radio reports. On a foldable (iPhone Duo or foldable Android) posture and hinge_angle fold or unfold it, which switches between the cover and the inner display. It fails, naming the settings the device does support, when the device cannot change the one asked for. The setting stays until it is changed back. To keep an iPhone or iPad simulator quiet, set volume to 0: it mutes the simulator's apps without touching the Mac's volume or other apps, until the simulator restarts."
        }
        Tool::SetLocation => {
            "Tell the device it is at a latitude and longitude, so apps that use location see that place; it stays until clear_location or another location replaces it."
        }
        Tool::ClearLocation => {
            "Stop simulating a location and stop any route, so the device uses its own location again."
        }
        Tool::PlayRoute => {
            "Move the device's simulated location along a route of latitude and longitude points at a speed in metres per second, to test navigation or tracking; it runs until set_location, clear_location or another route replaces it."
        }
        other => unreachable!("{other:?} is not a settings tool"),
    }
}

pub fn input_schema(tool: Tool) -> Map<String, Value> {
    let mut properties = Map::new();
    properties.insert(
        "device".into(),
        json!({"type": "string", "description": "Device id or name from list_devices. Optional when exactly one device is booted."}),
    );
    let mut required: Vec<&str> = Vec::new();
    match tool {
        Tool::GetDeviceSettings => {
            properties.insert(
                "format".into(),
                json!({"type": "string", "enum": ["text", "json"], "description": "Output format. Default text."}),
            );
        }
        Tool::SetDeviceSetting => {
            required.extend(["setting", "value"]);
            let names = setting_names();
            properties.insert(
                "setting".into(),
                json!({"type": "string", "description": "The setting to change; get_device_settings says which ones the device supports.", "enum": names}),
            );
            let sizes = ContentSize::names().join(", ");
            properties.insert(
                "value".into(),
                json!({"anyOf": [{"type": "string"}, {"type": "number"}, {"type": "boolean"}], "description": format!(
                    "The new value. appearance: \"light\" or \"dark\". text_size: one of {sizes}. increase_contrast, reduce_motion, reduce_transparency, show_borders, voice_over and slow_animations: true or false (slow_animations plays animations ten times slower on simulators and Android devices). color_filter: \"none\", \"grayscale\", \"protanopia\", \"deuteranopia\" or \"tritanopia\". liquid_glass and volume: a number from 0 to 1 (volume 0 mutes; an iPhone or iPad simulator's volume moves in sixteenths). posture (foldables): \"closed\", \"half_open\" or \"open\". hinge_angle (foldables): degrees from 0 (closed) to 180 (flat). battery_level (Android emulators): percent from 0 to 100. charger: \"none\" or \"ac\". battery_status: \"unknown\", \"charging\", \"discharging\", \"not-charging\" or \"full\". battery_health: \"good\", \"overheat\", \"dead\", \"overvoltage\" or \"failure\". network_speed (Android emulators): a preset (gsm, hscsd, gprs, umts, edge, hsdpa, lte, evdo or full for no limit), kbps for both ways, or \"upload:download\" in kbps. network_latency: a preset (none, umts, edge or gsm), milliseconds, or \"minimum:maximum\" in milliseconds. cellular_data and cellular_voice (Android emulators): \"home\", \"roaming\", \"searching\", \"denied\" or \"off\". signal_strength (Android emulators): a level from 0 (none) to 4, which the device can take half a minute to show. airplane_mode (Android): true takes the device off the network and false brings it back; it stays on through a restart."
                )}),
            );
        }
        Tool::SetLocation => {
            required.extend(["latitude", "longitude"]);
            properties.insert(
                "latitude".into(),
                json!({"type": "number", "description": "Latitude in degrees, -90 to 90 (positive is north).", "minimum": -90, "maximum": 90}),
            );
            properties.insert(
                "longitude".into(),
                json!({"type": "number", "description": "Longitude in degrees, -180 to 180 (positive is east).", "minimum": -180, "maximum": 180}),
            );
        }
        Tool::PlayRoute => {
            required.push("points");
            properties.insert(
                "points".into(),
                json!({
                    "type": "array",
                    "description": format!("The places to pass through, in order: 2 to {MAX_ROUTE_POINTS} points."),
                    "items": {
                        "type": "object",
                        "properties": {
                            "latitude": {"type": "number", "description": "Degrees, -90 to 90."},
                            "longitude": {"type": "number", "description": "Degrees, -180 to 180."},
                        },
                        "required": ["latitude", "longitude"],
                    },
                    "minItems": 2,
                    "maxItems": MAX_ROUTE_POINTS,
                }),
            );
            properties.insert(
                "speed".into(),
                json!({"type": "number", "description": format!("Speed in metres per second, {MIN_SPEED} to {MAX_SPEED}. Default {DEFAULT_SPEED} (about 36 km/h); walking is about 1.4."), "minimum": MIN_SPEED, "maximum": MAX_SPEED}),
            );
        }
        _ => {}
    }
    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), Value::Object(properties));
    if !required.is_empty() {
        schema.insert("required".into(), json!(required));
    }
    schema
}

// MARK: Parsing

impl SettingsCall {
    pub fn parse(tool: Tool, args: &Args) -> Result<Self, ToolFailure> {
        Ok(match tool {
            Tool::GetDeviceSettings => Self::Get {
                json: args.choice("format", &["text", "json"])? == Some("json"),
            },
            Tool::ClearLocation => Self::ClearLocation,
            Tool::SetDeviceSetting => match parse_fold(args)? {
                Some(request) => Self::Fold(request),
                None => Self::Set(parse_setting(args)?),
            },
            Tool::SetLocation => Self::SetLocation(GeoLocation::new(
                coordinate(args, "latitude", 90.0)?,
                coordinate(args, "longitude", 180.0)?,
            )),
            Tool::PlayRoute => {
                let route = parse_route(args)?;
                let speed = match args.number("speed")? {
                    None => DEFAULT_SPEED,
                    Some(speed) if (MIN_SPEED..=MAX_SPEED).contains(&speed) => speed,
                    Some(_) => {
                        return Err(args.invalid(
                            "speed",
                            &format!(
                                "a number of metres per second from {MIN_SPEED} to {MAX_SPEED}"
                            ),
                        ));
                    }
                };
                Self::PlayRoute { route, speed }
            }
            other => unreachable!("{other:?} is not a settings tool"),
        })
    }

    /// The line shown in the activity feed while the call runs.
    pub fn summary(&self) -> String {
        match self {
            Self::Get { .. } => "Read device settings".into(),
            Self::Set(setting) => format!(
                "Set {} to {}",
                setting.key().tool_name(),
                setting.value_text()
            ),
            Self::Fold(request) => format!("Set {}", fold_text(*request)),
            Self::SetLocation(location) => format!("Set location to {}", location.describe()),
            Self::ClearLocation => "Clear location".into(),
            Self::PlayRoute { route, .. } => format!("Play route of {} points", route.len()),
        }
    }
}

/// A latitude or longitude within ±`limit`.
fn coordinate(args: &Args, key: &str, limit: f64) -> Result<f64, ToolFailure> {
    let value = args.required_number(key)?;
    if value.abs() > limit {
        return Err(args.invalid(key, &format!("a number from -{limit} to {limit}")));
    }
    Ok(value)
}

/// The settings `set_device_setting` takes: the device settings, then the two a foldable adds.
fn setting_names() -> Vec<&'static str> {
    SettingKey::changeable()
        .map(SettingKey::tool_name)
        .chain([POSTURE, HINGE_ANGLE])
        .collect()
}

const POSTURE: &str = "posture";
const HINGE_ANGLE: &str = "hinge_angle";

/// "posture to open" or "hinge_angle to 130°", for the feed and the answer.
fn fold_text(request: FoldRequest) -> String {
    match request {
        FoldRequest::Posture(posture) => format!("{POSTURE} to {}", posture.tool_name()),
        FoldRequest::HingeAngle(degrees) => {
            format!("{HINGE_ANGLE} to {}°", crate::ui::format::number(degrees))
        }
    }
}

/// `posture` or `hinge_angle`, or None for any other setting.
fn parse_fold(args: &Args) -> Result<Option<FoldRequest>, ToolFailure> {
    let names = setting_names();
    let Some(name) = args.choice("setting", &names)? else {
        return Err(args.required_error("setting"));
    };
    if name != POSTURE && name != HINGE_ANGLE {
        return Ok(None);
    }
    let Some(value) = args.value("value") else {
        return Err(args.required_error("value"));
    };
    if name == POSTURE {
        return value
            .as_str()
            .and_then(DevicePosture::from_request)
            .map(|posture| Some(FoldRequest::Posture(posture)))
            .ok_or_else(|| {
                args.invalid(
                    "value",
                    "one of \"closed\", \"half_open\", \"open\" for posture",
                )
            });
    }
    let degrees = match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().trim_end_matches('°').trim().parse::<f64>().ok(),
        _ => None,
    };
    match degrees {
        Some(d) if (0.0..=HINGE_MAX_DEGREES).contains(&d) => Ok(Some(FoldRequest::HingeAngle(d))),
        _ => Err(args.invalid(
            "value",
            &format!("a number of degrees from 0 to {HINGE_MAX_DEGREES} for hinge_angle"),
        )),
    }
}

fn parse_setting(args: &Args) -> Result<DeviceSetting, ToolFailure> {
    let names = setting_names();
    let Some(name) = args.choice("setting", &names)? else {
        return Err(args.required_error("setting"));
    };
    let key = SettingKey::changeable()
        .find(|key| key.tool_name() == name)
        .expect("listed; posture and hinge_angle are parsed by parse_fold");
    let Some(value) = args.value("value") else {
        return Err(args.required_error("value"));
    };
    let wrong = |expected: &str| args.invalid("value", &format!("{expected} for {name}"));
    let word = || value.as_str().map(|s| s.trim().to_lowercase());
    // A word from `choices`, ignoring case; spaces and underscores read as hyphens.
    let one_of = |choices: &[&'static str]| -> Result<&'static str, ToolFailure> {
        let wanted = word().map(|w| w.replace(['_', ' '], "-"));
        wanted
            .and_then(|w| choices.iter().copied().find(|c| *c == w))
            .ok_or_else(|| {
                let list: Vec<String> = choices.iter().map(|c| format!("\"{c}\"")).collect();
                wrong(&format!("one of {}", list.join(", ")))
            })
    };
    let on_off = || -> Result<bool, ToolFailure> {
        match value {
            Value::Bool(on) => Ok(*on),
            _ => match word().as_deref() {
                Some("true" | "on") => Ok(true),
                Some("false" | "off") => Ok(false),
                _ => Err(wrong("true or false")),
            },
        }
    };
    let fraction = || -> Result<f64, ToolFailure> {
        let number = match value {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        };
        match number {
            Some(n) if (0.0..=1.0).contains(&n) => Ok(n),
            _ => Err(wrong("a number from 0 to 1")),
        }
    };
    Ok(match key {
        SettingKey::Appearance => {
            let names: Vec<&'static str> = Appearance::ALL.iter().map(|a| a.as_str()).collect();
            let chosen = one_of(&names)?;
            DeviceSetting::Appearance(
                Appearance::ALL
                    .into_iter()
                    .find(|a| a.as_str() == chosen)
                    .expect("listed"),
            )
        }
        SettingKey::ContentSize => {
            let chosen = one_of(&ContentSize::names())?;
            DeviceSetting::ContentSize(
                ContentSize::ALL
                    .into_iter()
                    .find(|s| s.as_str() == chosen)
                    .expect("listed"),
            )
        }
        SettingKey::ColorFilter => {
            let names: Vec<&'static str> = ColorFilter::ALL.iter().map(|f| f.as_str()).collect();
            let chosen = one_of(&names)?;
            DeviceSetting::ColorFilter(
                ColorFilter::ALL
                    .into_iter()
                    .find(|f| f.as_str() == chosen)
                    .expect("listed"),
            )
        }
        SettingKey::IncreaseContrast => DeviceSetting::IncreaseContrast(on_off()?),
        SettingKey::ReduceMotion => DeviceSetting::ReduceMotion(on_off()?),
        SettingKey::ReduceTransparency => DeviceSetting::ReduceTransparency(on_off()?),
        SettingKey::ShowBorders => DeviceSetting::ShowBorders(on_off()?),
        SettingKey::VoiceOver => DeviceSetting::VoiceOver(on_off()?),
        SettingKey::SlowAnimations => DeviceSetting::SlowAnimations(on_off()?),
        SettingKey::AirplaneMode => DeviceSetting::AirplaneMode(on_off()?),
        SettingKey::LiquidGlass => DeviceSetting::LiquidGlass(fraction()?),
        SettingKey::Volume => DeviceSetting::Volume(fraction()?),
        SettingKey::BatteryLevel => {
            let number = match value {
                Value::Number(n) => n.as_f64(),
                Value::String(s) => s.trim().trim_end_matches('%').trim().parse::<f64>().ok(),
                _ => None,
            };
            match number {
                Some(n) if (0.0..=100.0).contains(&n) && n.fract() == 0.0 => {
                    DeviceSetting::BatteryLevel(n as u8)
                }
                _ => return Err(wrong("a whole number of percent from 0 to 100")),
            }
        }
        SettingKey::Charger => {
            let chosen = one_of(&Charger::ALL.map(Charger::as_str))?;
            DeviceSetting::Charger(
                Charger::ALL
                    .into_iter()
                    .find(|c| c.as_str() == chosen)
                    .expect("listed"),
            )
        }
        SettingKey::BatteryStatus => {
            let chosen = one_of(&BatteryStatus::ALL.map(BatteryStatus::as_str))?;
            DeviceSetting::BatteryStatus(
                BatteryStatus::ALL
                    .into_iter()
                    .find(|c| c.as_str() == chosen)
                    .expect("listed"),
            )
        }
        SettingKey::BatteryHealth => {
            let chosen = one_of(&BatteryHealth::ALL.map(BatteryHealth::as_str))?;
            DeviceSetting::BatteryHealth(
                BatteryHealth::ALL
                    .into_iter()
                    .find(|c| c.as_str() == chosen)
                    .expect("listed"),
            )
        }
        SettingKey::NetworkSpeed => {
            DeviceSetting::NetworkSpeed(parse_network_speed(value).ok_or_else(|| {
                wrong(&format!(
                    "one of {}, a speed in kbps, or \"upload:download\" in kbps, each 0 (no limit) or 1 to {}",
                    NetworkSpeed::preset_names().join(", "),
                    MAX_NETWORK_KBPS
                ))
            })?)
        }
        SettingKey::NetworkLatency => {
            DeviceSetting::NetworkLatency(parse_network_latency(value).ok_or_else(|| {
                wrong(&format!(
                    "one of {}, a delay in milliseconds, or \"minimum:maximum\" in milliseconds, each 0 to {MAX_NETWORK_LATENCY_MS}",
                    NetworkLatency::preset_names().join(", ")
                ))
            })?)
        }
        SettingKey::CellularData | SettingKey::CellularVoice => {
            let chosen = one_of(&CellularState::ALL.map(CellularState::as_str))?;
            let state = CellularState::ALL
                .into_iter()
                .find(|c| c.as_str() == chosen)
                .expect("listed");
            if key == SettingKey::CellularData {
                DeviceSetting::CellularData(state)
            } else {
                DeviceSetting::CellularVoice(state)
            }
        }
        SettingKey::SignalStrength => {
            let number = match value {
                Value::Number(n) => n.as_f64(),
                Value::String(s) => s.trim().parse::<f64>().ok(),
                _ => None,
            };
            match number {
                Some(n)
                    if (0.0..=f64::from(MAX_SIGNAL_STRENGTH)).contains(&n) && n.fract() == 0.0 =>
                {
                    DeviceSetting::SignalStrength(n as u8)
                }
                _ => {
                    return Err(wrong(&format!(
                        "a whole number from 0 to {MAX_SIGNAL_STRENGTH}"
                    )));
                }
            }
        }
        SettingKey::SimulatedLocation => unreachable!("not a changeable setting"),
    })
}

/// A preset name, one number for both ways, or `upload:download`, in kbps with an optional
/// unit: `lte`, `500`, `"1000:500 kbps"`.
fn parse_network_speed(value: &Value) -> Option<NetworkSpeed> {
    let speed = match value {
        Value::Number(n) => {
            let kbps = n.as_f64()?;
            NetworkSpeed::new(kbps, kbps)
        }
        Value::String(text) => {
            let text = text.trim().to_lowercase();
            if let Some(speed) = NetworkSpeed::preset(&text) {
                return Some(speed);
            }
            let text = text.trim_end_matches("kbps").trim();
            match text.split_once(':') {
                Some((up, down)) => NetworkSpeed::new(
                    up.trim().parse::<f64>().ok()?,
                    down.trim().parse::<f64>().ok()?,
                ),
                None => {
                    let kbps = text.parse::<f64>().ok()?;
                    NetworkSpeed::new(kbps, kbps)
                }
            }
        }
        _ => return None,
    };
    speed.is_valid().then_some(speed)
}

/// A preset name, one delay, or `minimum:maximum`, in whole milliseconds with an optional unit:
/// `gsm`, `250`, `"100:300 ms"`.
fn parse_network_latency(value: &Value) -> Option<NetworkLatency> {
    let whole = |text: &str| -> Option<u32> {
        let number = text.trim().parse::<f64>().ok()?;
        (number >= 0.0 && number.fract() == 0.0 && number <= f64::from(u32::MAX))
            .then_some(number as u32)
    };
    let latency = match value {
        Value::Number(n) => {
            let ms = whole(&n.to_string())?;
            NetworkLatency::new(ms, ms)
        }
        Value::String(text) => {
            let text = text.trim().to_lowercase();
            if let Some(latency) = NetworkLatency::preset(&text) {
                return Some(latency);
            }
            let text = text.trim_end_matches("ms").trim();
            match text.split_once(':') {
                Some((min, max)) => NetworkLatency::new(whole(min)?, whole(max)?),
                None => {
                    let ms = whole(text)?;
                    NetworkLatency::new(ms, ms)
                }
            }
        }
        _ => return None,
    };
    latency.is_valid().then_some(latency)
}

fn parse_route(args: &Args) -> Result<Vec<GeoLocation>, ToolFailure> {
    let Some(items) = args.object_array("points")? else {
        return Err(args.required_error("points"));
    };
    if items.len() < 2 || items.len() > MAX_ROUTE_POINTS {
        return Err(args.invalid(
            "points",
            &format!("an array of 2 to {MAX_ROUTE_POINTS} points like {{\"latitude\": 37.33, \"longitude\": -122.01}}"),
        ));
    }
    let mut route = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let object = item.as_object().expect("checked by object_array");
        let point = Args::new("play_route", object);
        let number = index + 1;
        let located = || -> Result<GeoLocation, ToolFailure> {
            Ok(GeoLocation::new(
                coordinate(&point, "latitude", 90.0)?,
                coordinate(&point, "longitude", 180.0)?,
            ))
        };
        route.push(located().map_err(|error| match error {
            ToolFailure::Invalid(message) => ToolFailure::Invalid(message.replacen(
                "play_route: ",
                &format!("play_route: point {number}: "),
                1,
            )),
            other => other,
        })?);
    }
    Ok(route)
}

// MARK: Running

/// "It can change: appearance, text_size." or why it can change nothing.
fn supported_list(support: &DeviceSettingsSupport) -> String {
    let names: Vec<&str> = support
        .supported_keys()
        .into_iter()
        .filter(|key| *key != SettingKey::SimulatedLocation)
        .map(SettingKey::tool_name)
        .collect();
    if names.is_empty() {
        "It cannot change any of these settings.".into()
    } else {
        format!("It can change: {}.", names.join(", "))
    }
}

/// A sentence ending in a full stop.
fn sentence(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.ends_with(['.', '!', '?']) {
        trimmed.to_owned()
    } else {
        format!("{trimmed}.")
    }
}

fn unsupported(
    device: &DeviceDescriptor,
    key: SettingKey,
    support: &DeviceSettingsSupport,
) -> ToolFailure {
    let reason = sentence(
        support
            .reason(key)
            .unwrap_or(DeviceSettingsSupport::DEFAULT_REASON),
    );
    let tail = if key == SettingKey::SimulatedLocation {
        String::new()
    } else {
        format!(" {}", supported_list(support))
    };
    let what = match key {
        SettingKey::SimulatedLocation => "simulate a location".to_owned(),
        other => format!("change {}", other.tool_name()),
    };
    ToolFailure::Failed(format!("{} cannot {what}: {reason}{tail}", device.name))
}

/// A refusal turned into the device's own words; other failures pass through.
fn device_failure(error: DeviceError) -> ToolFailure {
    ToolFailure::from(error)
}

pub async fn run(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    call: &SettingsCall,
    executor: &super::exec::Executor<'_>,
) -> Result<ToolOutput, ToolFailure> {
    match call {
        SettingsCall::Get { json } => get(session, device, *json).await,
        SettingsCall::Set(setting) => {
            let key = setting.key();
            let support = session.settings_support().await;
            if !support.is_supported(key) {
                return Err(unsupported(device, key, &support));
            }
            executor.before_input(&device.id).await?;
            session
                .apply_setting(*setting)
                .await
                .map_err(device_failure)?;
            let name = key.tool_name();
            let value = setting.value_text();
            let mut text = format!("Set {name} to {value} on {}.", device.name);
            if matches!(setting, DeviceSetting::SignalStrength(_)) {
                // Reading it back now would only repeat the request: the device is not there yet.
                text.push_str(SIGNAL_STRENGTH_NOTE);
                return Ok(ToolOutput::text(text)
                    .with_summary(format!("Set {name} to {value} on {}", device.name)));
            }
            // Ask the device what it holds now, so the agent hears what really happened.
            let simulator_volume =
                matches!(setting, DeviceSetting::Volume(_)) && is_ios_simulator(device);
            let read = session.settings().await;
            if let Ok(state) = &read
                && let Some(actual) = state.value_text(key)
            {
                if actual == value {
                    text.push_str(&format!(" The device reports {name}: {actual}."));
                } else if simulator_volume
                    && let (DeviceSetting::Volume(asked), Some(level)) = (setting, state.volume)
                    && (asked.clamp(0.0, 1.0) - level).abs() < SIMULATOR_VOLUME_HALF_STEP
                {
                    text.push_str(&format!(
                        " The device reports {name}: {actual}, the nearest step: a simulator's volume moves in sixteenths, one volume button press each."
                    ));
                } else {
                    text.push_str(&format!(
                        " The device reports {name}: {actual}, not {value}; it may have changed or ignored the request."
                    ));
                }
            }
            if matches!(setting, DeviceSetting::VoiceOver(true)) {
                text.push_str(
                    " With VoiceOver on, one tap only selects an element and a double tap activates it; set voice_over to false when you are done.",
                );
            }
            if matches!(setting, DeviceSetting::AirplaneMode(_)) {
                airplane_note(&mut text, read.ok().as_ref());
            }
            if simulator_volume {
                text.push_str(&simulator_volume_note(
                    matches!(setting, DeviceSetting::Volume(v) if *v < SIMULATOR_VOLUME_HALF_STEP),
                ));
            }
            if matches!(
                setting,
                DeviceSetting::NetworkSpeed(_) | DeviceSetting::NetworkLatency(_)
            ) {
                text.push_str(
                    " It shapes all of the emulator's traffic until it is set back (network_speed full, network_latency none) or the emulator restarts; network_set_conditions slows only requests that go through the capture proxy.",
                );
            }
            if let DeviceSetting::CellularData(cellular) | DeviceSetting::CellularVoice(cellular) =
                setting
            {
                match cellular {
                    CellularState::Roaming => text.push_str(
                        " The device may still show home service, because the emulated network belongs to the SIM's own carrier.",
                    ),
                    CellularState::Searching | CellularState::Denied | CellularState::Off => text.push_str(
                        " The device then shows no service for data and voice alike; set both back to home when you are done.",
                    ),
                    CellularState::Home => {}
                }
            }
            if matches!(setting, DeviceSetting::SlowAnimations(true)) {
                text.push_str(
                    " Every animation now takes about ten times longer, so wait longer after a tap before reading the screen; set slow_animations to false when you are done. It resets when the simulator restarts.",
                );
            }
            Ok(ToolOutput::text(text)
                .with_summary(format!("Set {name} to {value} on {}", device.name)))
        }
        SettingsCall::Fold(request) => fold(session, device, *request, executor).await,
        SettingsCall::SetLocation(location) => {
            require_location(session, device).await?;
            executor.before_input(&device.id).await?;
            session
                .set_simulated_location(Some(*location))
                .await
                .map_err(device_failure)?;
            Ok(ToolOutput::text(format!(
                "Set the location of {} to {}. Apps see it until clear_location.",
                device.name,
                location.describe()
            )))
        }
        SettingsCall::ClearLocation => {
            require_location(session, device).await?;
            executor.before_input(&device.id).await?;
            session
                .set_simulated_location(None)
                .await
                .map_err(device_failure)?;
            Ok(ToolOutput::text(format!(
                "Cleared the simulated location of {}; it uses its own location again.",
                device.name
            )))
        }
        SettingsCall::PlayRoute { route, speed } => {
            require_location(session, device).await?;
            executor.before_input(&device.id).await?;
            session
                .play_route(route, *speed)
                .await
                .map_err(device_failure)?;
            let metres = route_length(route);
            let duration = Duration::from_secs_f64(metres / speed);
            let first = route.first().expect("a route has points");
            let last = route.last().expect("a route has points");
            Ok(ToolOutput::text(format!(
                "Playing a route of {} points ({}) on {} at {} m/s, from {} to {}. It takes about {}; set_location or clear_location stops it.",
                route.len(),
                distance_text(metres),
                device.name,
                crate::ui::format::number(*speed),
                first.describe(),
                last.describe(),
                travel_time(duration)
            )))
        }
    }
}

/// Folds or unfolds a foldable, then says what it reports: the posture, the hinge angle and the
/// display now in use.
async fn fold(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    request: FoldRequest,
    executor: &super::exec::Executor<'_>,
) -> Result<ToolOutput, ToolFailure> {
    let what = fold_text(request);
    if !session.capabilities().contains(Capabilities::FOLDABLE) {
        return Err(ToolFailure::Failed(format!(
            "{} cannot fold: only a foldable device (iPhone Duo) has a posture.",
            device.name
        )));
    }
    let state = session.posture_state().await.map_err(device_failure)?;
    let allowed = match request {
        FoldRequest::Posture(posture) => state.settable.contains(&posture),
        FoldRequest::HingeAngle(_) => state.angle_settable,
    };
    if !allowed {
        let reason = state
            .unsupported_reason
            .as_deref()
            .map(sentence)
            .unwrap_or_else(|| "This device cannot fold or unfold from here.".into());
        return Err(ToolFailure::Failed(format!(
            "{} cannot set {what}: {reason}",
            device.name
        )));
    }
    executor.before_input(&device.id).await?;
    session.fold(request).await.map_err(device_failure)?;
    let mut text = format!("Set {what} on {}.", device.name);
    match session.posture_state().await {
        Ok(after) => {
            text.push_str(" The device reports:");
            for line in posture_lines(&after) {
                text.push('\n');
                text.push_str(&line);
            }
        }
        Err(DeviceError::Cancelled) => return Err(ToolFailure::Cancelled),
        Err(error) => text.push_str(&format!(" It could not report its posture: {error}")),
    }
    Ok(ToolOutput::text(text).with_summary(format!("Set {what} on {}", device.name)))
}

/// What is worth knowing after airplane mode was set, from what the device then `held`.
fn airplane_note(text: &mut String, held: Option<&DeviceSettingsState>) {
    let Some((state, on)) = held.and_then(|state| Some((state, state.airplane_mode?))) else {
        text.push_str(" The device did not say what it holds now.");
        return;
    };
    if state.wifi_on_in_airplane_mode {
        text.push_str(
            " Wi-Fi is on in airplane mode on this device, so it is still on the network: turn Wi-Fi off on the device to take it offline.",
        );
    } else if on {
        text.push_str(
            " Airplane mode is the device's own setting: it stays on through a restart and after you are done, until airplane_mode is set to false.",
        );
    }
}

/// What follows a new signal strength.
const SIGNAL_STRENGTH_NOTE: &str = " The device can take half a minute to show it. Recent system images then let the strength drift back towards 4, and may show 0 and 1 only briefly; get_device_settings reads what the device shows (for the first 30 seconds, the level asked for).";

/// Half of one step of an iOS simulator's volume, which the volume buttons move in sixteenths.
const SIMULATOR_VOLUME_HALF_STEP: f64 = 0.5 / 16.0;

/// Whether the device is an iPhone or iPad simulator. Its volume is a level of its own that its
/// apps apply on top of the Mac's volume: the volume buttons step it, CoreSimulator hands it to
/// every app, and at 0 the apps are muted on the Mac's output device. It resets when the
/// simulator boots.
pub(crate) fn is_ios_simulator(device: &DeviceDescriptor) -> bool {
    device.kind == DeviceKind::Simulator
        && matches!(
            device.platform,
            DevicePlatform::Ios | DevicePlatform::IpadOs
        )
}

/// What setting an iOS simulator's volume did, after the device's report.
fn simulator_volume_note(muted: bool) -> String {
    if muted {
        " The simulator's apps are muted; the Mac's volume and its other apps are unchanged. It lasts until the simulator restarts, which sets the volume back to 0.6.".into()
    } else {
        " This is the simulator's own volume, applied on top of the Mac's volume, which no tool changes; set it to 0 to mute the simulator. It goes back to 0.6 when the simulator restarts.".into()
    }
}

async fn require_location(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
) -> Result<(), ToolFailure> {
    let support = session.settings_support().await;
    if support.is_supported(SettingKey::SimulatedLocation) {
        Ok(())
    } else {
        Err(unsupported(device, SettingKey::SimulatedLocation, &support))
    }
}

async fn get(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    json: bool,
) -> Result<ToolOutput, ToolFailure> {
    let (state, read_error) = match session.settings().await {
        Ok(state) => (state, None),
        Err(DeviceError::Cancelled) => return Err(ToolFailure::Cancelled),
        Err(error) => (DeviceSettingsState::default(), Some(error)),
    };
    let support = session.settings_support().await;
    if json {
        let settings: Map<String, Value> = SettingKey::ALL
            .into_iter()
            .map(|key| {
                let value = match key {
                    SettingKey::Appearance => json!(state.appearance.map(Appearance::as_str)),
                    SettingKey::ContentSize => json!(state.content_size.map(ContentSize::as_str)),
                    SettingKey::IncreaseContrast => json!(state.increase_contrast),
                    SettingKey::ReduceMotion => json!(state.reduce_motion),
                    SettingKey::ReduceTransparency => json!(state.reduce_transparency),
                    SettingKey::ShowBorders => json!(state.show_borders),
                    SettingKey::VoiceOver => json!(state.voice_over),
                    SettingKey::SlowAnimations => json!(state.slow_animations),
                    SettingKey::ColorFilter => json!(state.color_filter.map(ColorFilter::as_str)),
                    SettingKey::LiquidGlass => json!(state.liquid_glass),
                    SettingKey::Volume => json!(state.volume),
                    SettingKey::BatteryLevel => json!(state.battery_level),
                    SettingKey::Charger => json!(state.charger.map(Charger::as_str)),
                    SettingKey::BatteryStatus => {
                        json!(state.battery_status.map(BatteryStatus::as_str))
                    }
                    SettingKey::BatteryHealth => {
                        json!(state.battery_health.map(BatteryHealth::as_str))
                    }
                    SettingKey::NetworkSpeed => json!(state.network_speed.map(|speed| json!({
                        "preset": speed.preset_name(),
                        "upload_kbps": speed.upload_kbps,
                        "download_kbps": speed.download_kbps,
                    }))),
                    SettingKey::NetworkLatency => {
                        json!(state.network_latency.map(|latency| json!({
                            "preset": latency.preset_name(),
                            "minimum_ms": latency.minimum_ms,
                            "maximum_ms": latency.maximum_ms,
                        })))
                    }
                    SettingKey::CellularData => {
                        json!(state.cellular_data.map(CellularState::as_str))
                    }
                    SettingKey::CellularVoice => {
                        json!(state.cellular_voice.map(CellularState::as_str))
                    }
                    SettingKey::SignalStrength => json!(state.signal_strength),
                    SettingKey::AirplaneMode => json!(state.airplane_mode),
                    SettingKey::SimulatedLocation => {
                        json!(state.simulated_location.map(|location| {
                        json!({ "latitude": location.latitude, "longitude": location.longitude })
                    }))
                    }
                };
                let choices = match key {
                    SettingKey::Appearance => Appearance::ALL.map(Appearance::as_str).to_vec(),
                    SettingKey::ContentSize => ContentSize::names(),
                    SettingKey::ColorFilter => ColorFilter::ALL.map(ColorFilter::as_str).to_vec(),
                    SettingKey::Charger => Charger::ALL.map(Charger::as_str).to_vec(),
                    SettingKey::BatteryStatus => {
                        BatteryStatus::ALL.map(BatteryStatus::as_str).to_vec()
                    }
                    SettingKey::BatteryHealth => {
                        BatteryHealth::ALL.map(BatteryHealth::as_str).to_vec()
                    }
                    SettingKey::NetworkSpeed => NetworkSpeed::preset_names(),
                    SettingKey::NetworkLatency => NetworkLatency::preset_names(),
                    SettingKey::CellularData | SettingKey::CellularVoice => {
                        CellularState::ALL.map(CellularState::as_str).to_vec()
                    }
                    _ => Vec::new(),
                };
                (
                    key.tool_name().into(),
                    json!({
                        "value": value,
                        "supported": support.is_supported(key),
                        "reason": support.reason(key),
                        "choices": choices,
                    }),
                )
            })
            .collect();
        let locale = session.locale().await;
        if matches!(locale, Err(DeviceError::Cancelled)) {
            return Err(ToolFailure::Cancelled);
        }
        let locale_json = match locale {
            Ok(locale) => json!({
                "language": locale.language,
                "region": locale.region,
                "supported": true,
                "reason": Value::Null,
            }),
            Err(error) => json!({
                "language": Value::Null,
                "region": Value::Null,
                "supported": false,
                "reason": error.to_string(),
            }),
        };
        return Ok(ToolOutput::text(
            json!({
                "settings": settings,
                "locale": locale_json,
                "liquidGlassTintOnly": state.liquid_glass_tint_only,
                "wifiOnInAirplaneMode": state.wifi_on_in_airplane_mode,
                "readError": read_error.map(|error| error.to_string()),
            })
            .to_string(),
        ));
    }
    let mut lines = vec![format!("Settings of {}:", device.name)];
    let mut cannot: Vec<(String, String)> = Vec::new();
    for key in SettingKey::ALL {
        let name = key.tool_name();
        let value = state.value_text(key);
        if support.is_supported(key) {
            lines.push(match (key, value) {
                (SettingKey::Volume, Some(value)) if is_ios_simulator(device) => {
                    if state.volume == Some(0.0) {
                        format!("{name}: {value} (muted: the simulator's apps play nothing; the Mac's volume is unchanged)")
                    } else {
                        format!("{name}: {value} (the simulator's own volume, applied on top of the Mac's volume; 0 mutes it)")
                    }
                }
                (SettingKey::AirplaneMode, Some(value)) if state.wifi_on_in_airplane_mode => {
                    format!("{name}: {value} (but Wi-Fi is on, so the device is still on the network)")
                }
                (_, Some(value)) => format!("{name}: {value}"),
                (SettingKey::SimulatedLocation, None) => {
                    format!("{name}: not simulated (the device uses its own)")
                }
                (_, None) => format!("{name}: unknown"),
            });
        } else {
            let reason = sentence(
                support
                    .reason(key)
                    .unwrap_or(DeviceSettingsSupport::DEFAULT_REASON),
            );
            match value {
                Some(value) => lines.push(format!("{name}: {value} (cannot be changed: {reason})")),
                // Settings next to each other that fail for the same reason share a line.
                None => match cannot.last_mut() {
                    Some((names, last)) if *last == reason => {
                        *names = format!("{names}, {name}");
                    }
                    _ => cannot.push((name.to_owned(), reason)),
                },
            }
        }
    }
    if session.capabilities().contains(Capabilities::FOLDABLE) {
        match session.posture_state().await {
            Ok(state) => lines.extend(posture_lines(&state)),
            Err(DeviceError::Cancelled) => return Err(ToolFailure::Cancelled),
            Err(error) => lines.push(format!("posture: unknown ({error})")),
        }
    }
    let locale = session.locale().await;
    if matches!(locale, Err(DeviceError::Cancelled)) {
        return Err(ToolFailure::Cancelled);
    }
    let locale_known = locale.is_ok();
    let (locale_lines, locale_cannot) = super::language::settings_lines(device, locale);
    lines.extend(locale_lines);
    let mut cannot: Vec<String> = cannot
        .into_iter()
        .map(|(names, reason)| format!("- {names}: {reason}"))
        .collect();
    cannot.extend(locale_cannot);
    if let Some(error) = read_error {
        lines.push(format!("The device could not read its settings: {error}"));
    }
    if !cannot.is_empty() {
        lines.push("This device cannot change:".into());
        lines.extend(cannot);
    }
    if !support.supported_keys().is_empty() {
        lines.push(
            "Change one with set_device_setting; use set_location, clear_location and play_route for the location."
                .into(),
        );
    }
    if locale_known {
        lines.push("Change the language and region with set_device_language.".into());
    }
    Ok(ToolOutput::text(lines.join("\n")))
}

/// The posture block of `get_device_settings` on a foldable: the posture, whether it can be
/// changed and why not, and the display in use, whose size every coordinate is in.
pub fn posture_lines(state: &PostureState) -> Vec<String> {
    let posture = state.posture.tool_name();
    let mut lines = vec![if state.settable.is_empty() {
        let reason = state
            .unsupported_reason
            .as_deref()
            .map(sentence)
            .unwrap_or_else(|| "This device cannot fold or unfold from here.".into());
        format!("posture: {posture} (cannot be changed: {reason})")
    } else {
        let settable: Vec<&str> = state.settable.iter().map(|p| p.tool_name()).collect();
        format!("posture: {posture} (can be set to {})", settable.join(", "))
    }];
    match (state.hinge_angle, state.angle_settable) {
        (Some(angle), true) => lines.push(format!(
            "hinge_angle: {}° (0 closed to 180 flat; can be set)",
            crate::ui::format::number(angle)
        )),
        (Some(angle), false) => lines.push(format!(
            "hinge_angle: {}° (0 closed to 180 flat)",
            crate::ui::format::number(angle)
        )),
        (None, true) => {
            lines.push("hinge_angle: unknown (0 closed to 180 flat; can be set)".into())
        }
        (None, false) => {}
    }
    if let Some(display) = &state.display {
        let points = display.info.point_size();
        lines.push(format!(
            "display: {} (screen {}), {}x{} points at {}x; coordinates are on this display and change when it does",
            display.name,
            display.id,
            points.width.round(),
            points.height.round(),
            display.info.scale
        ));
    }
    lines
}

// MARK: Distances

/// Great-circle length of the route in metres.
pub fn route_length(route: &[GeoLocation]) -> f64 {
    const EARTH_RADIUS_M: f64 = 6_371_000.0;
    route
        .windows(2)
        .map(|pair| {
            let (a, b) = (pair[0], pair[1]);
            let (lat_a, lat_b) = (a.latitude.to_radians(), b.latitude.to_radians());
            let d_lat = lat_b - lat_a;
            let d_lon = (b.longitude - a.longitude).to_radians();
            let h = (d_lat / 2.0).sin().powi(2)
                + lat_a.cos() * lat_b.cos() * (d_lon / 2.0).sin().powi(2);
            2.0 * EARTH_RADIUS_M * h.sqrt().asin()
        })
        .sum()
}

/// `45 s`, `18 min 31 s`, `2 h 5 min`.
fn travel_time(duration: Duration) -> String {
    let seconds = duration.as_secs().max(1);
    match seconds {
        0..=59 => format!("{seconds} s"),
        60..=3599 => match seconds % 60 {
            0 => format!("{} min", seconds / 60),
            rest => format!("{} min {rest} s", seconds / 60),
        },
        _ => match (seconds % 3600) / 60 {
            0 => format!("{} h", seconds / 3600),
            minutes => format!("{} h {minutes} min", seconds / 3600),
        },
    }
}

fn distance_text(metres: f64) -> String {
    if metres < 1000.0 {
        format!("{} m", metres.round() as i64)
    } else {
        format!("{:.1} km", metres / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::Path;

    use crate::tools::call::{ParsedCall, ToolCall};

    fn parse(tool: &str, args: Value) -> Result<ToolCall, String> {
        ParsedCall::parse(
            Tool::from_name(tool).unwrap(),
            args.as_object().unwrap(),
            Path::new("/Users/test"),
        )
        .map(|parsed| parsed.call)
        .map_err(|e| e.to_string())
    }

    fn setting(args: Value) -> Result<DeviceSetting, String> {
        match parse("set_device_setting", args)? {
            ToolCall::Settings(SettingsCall::Set(setting)) => Ok(setting),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn settings_parse_each_kind_of_value() {
        assert_eq!(
            setting(json!({"setting": "appearance", "value": "Dark"})).unwrap(),
            DeviceSetting::Appearance(Appearance::Dark)
        );
        assert_eq!(
            setting(json!({"setting": "text_size", "value": "extra_large"})).unwrap(),
            DeviceSetting::ContentSize(ContentSize::ExtraLarge)
        );
        assert_eq!(
            setting(json!({"setting": "text_size", "value": "Accessibility Large"})).unwrap(),
            DeviceSetting::ContentSize(ContentSize::AccessibilityLarge)
        );
        assert_eq!(
            setting(json!({"setting": "reduce_motion", "value": true})).unwrap(),
            DeviceSetting::ReduceMotion(true)
        );
        assert_eq!(
            setting(json!({"setting": "voice_over", "value": "off"})).unwrap(),
            DeviceSetting::VoiceOver(false)
        );
        assert_eq!(
            setting(json!({"setting": "slow_animations", "value": "on"})).unwrap(),
            DeviceSetting::SlowAnimations(true)
        );
        assert_eq!(
            setting(json!({"setting": "color_filter", "value": "deuteranopia"})).unwrap(),
            DeviceSetting::ColorFilter(ColorFilter::Deuteranopia)
        );
        assert_eq!(
            setting(json!({"setting": "volume", "value": "0.25"})).unwrap(),
            DeviceSetting::Volume(0.25)
        );
        assert_eq!(
            setting(json!({"setting": "liquid_glass", "value": 1})).unwrap(),
            DeviceSetting::LiquidGlass(1.0)
        );
    }

    #[test]
    fn settings_reject_bad_values_before_any_device_is_asked() {
        assert_eq!(
            setting(json!({"setting": "appearance", "value": "sepia"})).unwrap_err(),
            "set_device_setting: \"value\" must be one of \"light\", \"dark\" for appearance."
        );
        assert_eq!(
            setting(json!({"setting": "volume", "value": 1.5})).unwrap_err(),
            "set_device_setting: \"value\" must be a number from 0 to 1 for volume."
        );
        assert_eq!(
            setting(json!({"setting": "reduce_motion", "value": "maybe"})).unwrap_err(),
            "set_device_setting: \"value\" must be true or false for reduce_motion."
        );
        assert_eq!(
            setting(json!({"setting": "reduce_motion"})).unwrap_err(),
            "set_device_setting: \"value\" is required."
        );
        assert!(
            setting(json!({"setting": "brightness", "value": 1}))
                .unwrap_err()
                .starts_with("set_device_setting: \"setting\" must be one of \"appearance\"")
        );
        assert!(
            setting(json!({"setting": "text_size", "value": "huge"}))
                .unwrap_err()
                .contains("one of \"extra-small\"")
        );
    }

    #[test]
    fn battery_and_network_settings_parse_with_their_limits() {
        assert_eq!(
            setting(json!({"setting": "battery_level", "value": "37%"})).unwrap(),
            DeviceSetting::BatteryLevel(37)
        );
        assert_eq!(
            setting(json!({"setting": "battery_level", "value": 100})).unwrap(),
            DeviceSetting::BatteryLevel(100)
        );
        assert_eq!(
            setting(json!({"setting": "battery_level", "value": 101})).unwrap_err(),
            "set_device_setting: \"value\" must be a whole number of percent from 0 to 100 for battery_level."
        );
        assert!(setting(json!({"setting": "battery_level", "value": 12.5})).is_err());
        assert_eq!(
            setting(json!({"setting": "charger", "value": "AC"})).unwrap(),
            DeviceSetting::Charger(Charger::Ac)
        );
        assert_eq!(
            setting(json!({"setting": "battery_status", "value": "not_charging"})).unwrap(),
            DeviceSetting::BatteryStatus(BatteryStatus::NotCharging)
        );
        assert_eq!(
            setting(json!({"setting": "battery_health", "value": "overheat"})).unwrap(),
            DeviceSetting::BatteryHealth(BatteryHealth::Overheat)
        );
        assert_eq!(
            setting(json!({"setting": "charger", "value": "usb"})).unwrap_err(),
            "set_device_setting: \"value\" must be one of \"none\", \"ac\" for charger."
        );

        assert_eq!(
            setting(json!({"setting": "network_speed", "value": "LTE"})).unwrap(),
            DeviceSetting::NetworkSpeed(NetworkSpeed::new(58000.0, 173000.0))
        );
        assert_eq!(
            setting(json!({"setting": "network_speed", "value": 500})).unwrap(),
            DeviceSetting::NetworkSpeed(NetworkSpeed::new(500.0, 500.0))
        );
        assert_eq!(
            setting(json!({"setting": "network_speed", "value": "1000:14.4 kbps"})).unwrap(),
            DeviceSetting::NetworkSpeed(NetworkSpeed::new(1000.0, 14.4))
        );
        assert_eq!(
            setting(json!({"setting": "network_speed", "value": "0"})).unwrap(),
            DeviceSetting::NetworkSpeed(NetworkSpeed::new(0.0, 0.0))
        );
        for bad in [
            json!("0.5"),
            json!("fast"),
            json!("1:2:3"),
            json!(20_000_000),
            json!(-1),
        ] {
            assert!(
                setting(json!({"setting": "network_speed", "value": bad}))
                    .unwrap_err()
                    .contains("one of gsm, hscsd, gprs, umts, edge, hsdpa, lte, evdo, full, a speed in kbps"),
                "{bad}"
            );
        }

        assert_eq!(
            setting(json!({"setting": "network_latency", "value": "gprs"})).unwrap(),
            DeviceSetting::NetworkLatency(NetworkLatency::new(35, 200))
        );
        assert_eq!(
            setting(json!({"setting": "network_latency", "value": 250})).unwrap(),
            DeviceSetting::NetworkLatency(NetworkLatency::new(250, 250))
        );
        assert_eq!(
            setting(json!({"setting": "network_latency", "value": "100:300 ms"})).unwrap(),
            DeviceSetting::NetworkLatency(NetworkLatency::new(100, 300))
        );
        for bad in [json!("300:100"), json!(10_001), json!("12.5"), json!(true)] {
            assert!(
                setting(json!({"setting": "network_latency", "value": bad}))
                    .unwrap_err()
                    .ends_with("each 0 to 10000 for network_latency."),
                "{bad}"
            );
        }
    }

    #[test]
    fn locations_and_routes_are_validated_in_rust() {
        assert_eq!(
            parse("set_location", json!({"latitude": 91, "longitude": 0})).unwrap_err(),
            "set_location: \"latitude\" must be a number from -90 to 90."
        );
        assert_eq!(
            parse("set_location", json!({"latitude": 0, "longitude": -181})).unwrap_err(),
            "set_location: \"longitude\" must be a number from -180 to 180."
        );
        assert_eq!(
            parse("set_location", json!({"latitude": 10})).unwrap_err(),
            "set_location: \"longitude\" is required."
        );
        assert_eq!(
            parse(
                "set_location",
                json!({"latitude": "37.5", "longitude": "-122"})
            )
            .unwrap(),
            ToolCall::Settings(SettingsCall::SetLocation(GeoLocation::new(37.5, -122.0)))
        );
        let good = json!([{"latitude": 1, "longitude": 2}, {"latitude": 3, "longitude": 4}]);
        assert_eq!(
            parse("play_route", json!({"points": good})).unwrap(),
            ToolCall::Settings(SettingsCall::PlayRoute {
                route: vec![GeoLocation::new(1.0, 2.0), GeoLocation::new(3.0, 4.0)],
                speed: DEFAULT_SPEED
            })
        );
        assert_eq!(
            parse(
                "play_route",
                json!({"points": [{"latitude": 1, "longitude": 2}]})
            )
            .unwrap_err(),
            "play_route: \"points\" must be an array of 2 to 500 points like {\"latitude\": 37.33, \"longitude\": -122.01}."
        );
        assert_eq!(
            parse(
                "play_route",
                json!({"points": [{"latitude": 1, "longitude": 2}, {"latitude": 95, "longitude": 4}]})
            )
            .unwrap_err(),
            "play_route: point 2: \"latitude\" must be a number from -90 to 90."
        );
        assert_eq!(
            parse("play_route", json!({"points": good, "speed": 0})).unwrap_err(),
            "play_route: \"speed\" must be a number of metres per second from 0.1 to 1000."
        );
        let many: Vec<Value> = (0..501)
            .map(|i| json!({"latitude": 0, "longitude": i as f64 / 10.0}))
            .collect();
        assert!(parse("play_route", json!({"points": many})).is_err());
    }

    #[test]
    fn routes_have_a_length() {
        // One degree of latitude is about 111 km.
        let route = [GeoLocation::new(0.0, 0.0), GeoLocation::new(1.0, 0.0)];
        let metres = route_length(&route);
        assert!((metres - 111_195.0).abs() < 200.0, "{metres}");
        assert_eq!(distance_text(850.4), "850 m");
        assert_eq!(distance_text(1234.0), "1.2 km");
        assert_eq!(travel_time(Duration::from_millis(400)), "1 s");
        assert_eq!(travel_time(Duration::from_secs(45)), "45 s");
        assert_eq!(travel_time(Duration::from_secs(120)), "2 min");
        assert_eq!(travel_time(Duration::from_secs(1111)), "18 min 31 s");
        assert_eq!(travel_time(Duration::from_secs(7500)), "2 h 5 min");
    }
}
