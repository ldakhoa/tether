//! The `lookin_*` tools: read and change an app's live view hierarchy through LookinServer.
//!
//! Every call reads the hierarchy afresh, so ids (`#` and LookinServer's object id) resolve
//! against what is on screen now. Ids are stable while a view lives.

use std::collections::HashMap;
use std::future::Future;

use serde_json::{Map, Value, json};

use super::args::Args;
use super::catalog::Tool;
use super::exec::Executor;
use super::{Content, ToolFailure, ToolOutput};
use crate::device::current_cancellation;
use crate::lookin::*;
use crate::model::{DeviceDescriptor, DeviceKind, DevicePlatform, Rect};
use crate::ui::{fold, format};

/// What `lookin_find_views` looks for. Every given filter must match.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FindQuery {
    pub class: Option<String>,
    pub text: Option<String>,
    pub accessibility: Option<String>,
    pub view_controller: Option<String>,
    pub hidden: Option<bool>,
    pub zero_size: Option<bool>,
}

/// The most views `lookin_view_image` draws in one call (`ids`).
pub const MAX_IMAGE_IDS: usize = 32;
/// Once the images drawn in one call add up to this many bytes of PNG, the rest of `ids` are
/// left for another call and listed as `remaining`.
pub const IMAGE_BYTES_PER_CALL: usize = 3 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum LookinCall {
    Status {
        json: bool,
    },
    Hierarchy {
        app: Option<String>,
        root: Option<u64>,
        max_depth: Option<usize>,
        include_hidden: bool,
        include_text: bool,
        limit: usize,
        json: bool,
    },
    Attributes {
        app: Option<String>,
        id: u64,
        json: bool,
    },
    Image {
        app: Option<String>,
        id: Option<u64>,
        /// Several views at once, each alone or with its subviews as `include_subviews` says.
        ids: Vec<u64>,
        include_subviews: bool,
        json: bool,
    },
    Find {
        app: Option<String>,
        query: FindQuery,
        limit: usize,
    },
    Modify {
        app: Option<String>,
        id: u64,
        attribute: &'static Settable,
        value: LookinValue,
    },
}

// MARK: Settable attributes

/// Whether a setter is called on the view or on its layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    View,
    Layer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Bool,
    Number,
    Integer,
    Text,
    Color,
    Rect,
    Point,
}

/// An attribute `lookin_modify_view` can change: LookinServer's identifiers for it, the setter
/// LookinServer calls, and the value type it is sent as when the server did not say.
#[derive(Debug, PartialEq, Eq)]
pub struct Settable {
    pub name: &'static str,
    pub identifiers: &'static [&'static str],
    pub target: Target,
    pub setter: &'static str,
    pub kind: Kind,
    pub attr_type: i64,
}

const BOOL: i64 = 14;
const FLOAT: i64 = 12;
const DOUBLE: i64 = 13;
const LONG: i64 = 5;
const STRING: i64 = 24;
const COLOR: i64 = 27;
const RECT: i64 = 20;
const POINT: i64 = 17;

const fn settable(
    name: &'static str,
    identifiers: &'static [&'static str],
    target: Target,
    setter: &'static str,
    kind: Kind,
    attr_type: i64,
) -> Settable {
    Settable {
        name,
        identifiers,
        target,
        setter,
        kind,
        attr_type,
    }
}

use Kind as K;
use Target::{Layer, View};

pub static SETTABLE: [Settable; 25] = [
    settable("hidden", &["vl_v_h"], Layer, "setHidden:", K::Bool, BOOL),
    settable("alpha", &["vl_v_o"], Layer, "setOpacity:", K::Number, FLOAT),
    settable("frame", &["l_f_f"], Layer, "setFrame:", K::Rect, RECT),
    settable("bounds", &["l_b_b"], Layer, "setBounds:", K::Rect, RECT),
    settable(
        "position",
        &["l_p_p"],
        Layer,
        "setPosition:",
        K::Point,
        POINT,
    ),
    settable(
        "user_interaction_enabled",
        &["vl_i_i"],
        View,
        "setUserInteractionEnabled:",
        K::Bool,
        BOOL,
    ),
    settable(
        "clips_to_bounds",
        &["vl_i_m"],
        Layer,
        "setMasksToBounds:",
        K::Bool,
        BOOL,
    ),
    settable(
        "corner_radius",
        &["vl_c_r"],
        Layer,
        "setCornerRadius:",
        K::Number,
        DOUBLE,
    ),
    settable(
        "background_color",
        &["vl_b_b"],
        Layer,
        "setLks_backgroundColor:",
        K::Color,
        COLOR,
    ),
    settable(
        "border_color",
        &["vl_b_c"],
        Layer,
        "setLks_borderColor:",
        K::Color,
        COLOR,
    ),
    settable(
        "border_width",
        &["vl_b_w"],
        Layer,
        "setBorderWidth:",
        K::Number,
        DOUBLE,
    ),
    settable(
        "shadow_color",
        &["vl_s_c"],
        Layer,
        "setLks_shadowColor:",
        K::Color,
        COLOR,
    ),
    settable(
        "shadow_opacity",
        &["vl_s_o"],
        Layer,
        "setShadowOpacity:",
        K::Number,
        FLOAT,
    ),
    settable(
        "shadow_radius",
        &["vl_s_r"],
        Layer,
        "setShadowRadius:",
        K::Number,
        DOUBLE,
    ),
    settable(
        "tint_color",
        &["vl_t_c"],
        View,
        "setTintColor:",
        K::Color,
        COLOR,
    ),
    settable("tag", &["vl_t_t"], View, "setTag:", K::Integer, LONG),
    settable(
        "text",
        &["lb_t_t", "tf_t_t", "te_t_t"],
        View,
        "setText:",
        K::Text,
        STRING,
    ),
    settable(
        "text_color",
        &["lb_t_c"],
        View,
        "setTextColor:",
        K::Color,
        COLOR,
    ),
    settable(
        "font_size",
        &["lb_f_s"],
        View,
        "setLks_fontSize:",
        K::Number,
        DOUBLE,
    ),
    settable(
        "number_of_lines",
        &["lb_n_n"],
        View,
        "setNumberOfLines:",
        K::Integer,
        LONG,
    ),
    settable(
        "placeholder",
        &["tf_p_p"],
        View,
        "setPlaceholder:",
        K::Text,
        STRING,
    ),
    settable("enabled", &["ct_e_e"], View, "setEnabled:", K::Bool, BOOL),
    settable("selected", &["ct_e_s"], View, "setSelected:", K::Bool, BOOL),
    settable(
        "content_offset",
        &["sv_o_o"],
        View,
        "setContentOffset:",
        K::Point,
        POINT,
    ),
    settable(
        "spacing",
        &["usv_spa_spa"],
        View,
        "setSpacing:",
        K::Number,
        DOUBLE,
    ),
];

pub fn settable_names() -> Vec<&'static str> {
    SETTABLE.iter().map(|s| s.name).collect()
}

fn settable_named(name: &str) -> Option<&'static Settable> {
    let wanted = name.trim().to_lowercase().replace([' ', '-'], "_");
    let wanted = match wanted.as_str() {
        "opacity" => "alpha",
        "is_hidden" => "hidden",
        "masks_to_bounds" => "clips_to_bounds",
        "backgroundcolor" => "background_color",
        "is_enabled" => "enabled",
        "is_selected" => "selected",
        other => other,
    };
    SETTABLE.iter().find(|s| s.name == wanted)
}

fn settable_for(identifier: &str) -> Option<&'static Settable> {
    SETTABLE
        .iter()
        .find(|s| s.identifiers.contains(&identifier))
}

// MARK: Parsing

impl LookinCall {
    pub fn parse(tool: Tool, args: &Args) -> Result<Self, ToolFailure> {
        let app = args.non_empty("bundle_id")?;
        let json = args.choice("format", &["text", "json"])? == Some("json");
        Ok(match tool {
            Tool::LookinStatus => Self::Status { json },
            Tool::LookinHierarchy => Self::Hierarchy {
                app,
                root: view_id(args, "root")?,
                max_depth: args.int("max_depth", 0, 200)?.map(|d| d as usize),
                include_hidden: args.bool("include_hidden")?.unwrap_or(false),
                include_text: args.bool("include_text")?.unwrap_or(true),
                limit: args.int("limit", 1, 2000)?.unwrap_or(300) as usize,
                json,
            },
            Tool::LookinViewAttributes => Self::Attributes {
                app,
                id: view_id(args, "id")?.ok_or_else(|| args.required_error("id"))?,
                json,
            },
            Tool::LookinViewImage => {
                let id = view_id(args, "id")?;
                let ids = view_ids(args, "ids")?;
                if id.is_some() && !ids.is_empty() {
                    return Err(ToolFailure::Invalid(
                        "lookin_view_image: give id or ids, not both.".into(),
                    ));
                }
                Self::Image {
                    app,
                    id,
                    ids,
                    include_subviews: args.bool("include_subviews")?.unwrap_or(true),
                    json,
                }
            }
            Tool::LookinFindViews => {
                let query = FindQuery {
                    class: args.non_empty("class")?,
                    text: args.non_empty("text")?,
                    accessibility: args.non_empty("accessibility")?,
                    view_controller: args.non_empty("view_controller")?,
                    hidden: args.bool("hidden")?,
                    zero_size: args.bool("zero_size")?,
                };
                if query == FindQuery::default() {
                    return Err(ToolFailure::Invalid(
                        "lookin_find_views: give at least one of class, text, accessibility, view_controller, hidden or zero_size."
                            .into(),
                    ));
                }
                Self::Find {
                    app,
                    query,
                    limit: args.int("limit", 1, 500)?.unwrap_or(50) as usize,
                }
            }
            Tool::LookinModifyView => {
                let id = view_id(args, "id")?.ok_or_else(|| args.required_error("id"))?;
                let name = args.required_string("attribute")?;
                let Some(attribute) = settable_named(&name) else {
                    return Err(ToolFailure::Invalid(format!(
                        "lookin_modify_view: \"{name}\" is not an attribute Tether can change. Use one of: {}.",
                        settable_names().join(", ")
                    )));
                };
                let Some(raw) = args.value("value") else {
                    return Err(args.required_error("value"));
                };
                let value = parse_value(attribute, raw).map_err(|expected| {
                    ToolFailure::Invalid(format!(
                        "lookin_modify_view: the value for {} must be {expected}.",
                        attribute.name
                    ))
                })?;
                Self::Modify {
                    app,
                    id,
                    attribute,
                    value,
                }
            }
            _ => unreachable!("not a lookin tool: {}", tool.name()),
        })
    }

    pub fn summary(&self) -> String {
        match self {
            Self::Status { .. } => "Check view inspection".into(),
            Self::Hierarchy { root: Some(id), .. } => format!("Read views under #{id}"),
            Self::Hierarchy { .. } => "Read view hierarchy".into(),
            Self::Attributes { id, .. } => format!("Read attributes of #{id}"),
            Self::Image { id: Some(id), .. } => format!("Render view #{id}"),
            Self::Image { ids, .. } if !ids.is_empty() => format!(
                "Render {} {}",
                ids.len(),
                if ids.len() == 1 { "view" } else { "views" }
            ),
            Self::Image { id: None, .. } => "Render the app's screen".into(),
            Self::Find { .. } => "Find views".into(),
            Self::Modify {
                id,
                attribute,
                value,
                ..
            } => format!(
                "Set {} of #{id} to {}",
                attribute.name,
                format::quoted(&describe(value), 40).trim_matches('"')
            ),
        }
    }

    /// For a modification: the question to ask (title, detail) and what is being allowed.
    pub fn approval(&self, client: &str, device: &str) -> Option<(String, String, String)> {
        let Self::Modify {
            app,
            id,
            attribute,
            value,
        } = self
        else {
            return None;
        };
        let app = app.as_deref().unwrap_or("the foreground app");
        Some((
            format!("Change {} of view #{id} on {device}?", attribute.name),
            format!(
                "{client} wants to set {} of view #{id} in {app} to {} through LookinServer. The change lives in the running app only.",
                attribute.name,
                describe(value)
            ),
            format!("change {} of view #{id}", attribute.name),
        ))
    }
}

/// `#42`, `42` or 42.
fn view_id(args: &Args, key: &str) -> Result<Option<u64>, ToolFailure> {
    let invalid = || args.invalid(key, "a view id from lookin_hierarchy, such as \"#42\"");
    match args.value(key) {
        None => Ok(None),
        Some(Value::Number(number)) => number.as_u64().map(Some).ok_or_else(invalid),
        Some(Value::String(text)) => {
            let trimmed = text.trim().trim_start_matches('#');
            if trimmed.is_empty() {
                return Ok(None);
            }
            trimmed.parse().map(Some).map_err(|_| invalid())
        }
        Some(_) => Err(invalid()),
    }
}

/// An array of view ids, each as `view_id` takes them; at most `MAX_IMAGE_IDS`.
fn view_ids(args: &Args, key: &str) -> Result<Vec<u64>, ToolFailure> {
    let invalid = || {
        args.invalid(
            key,
            &format!("an array of at most {MAX_IMAGE_IDS} view ids such as [\"#42\", \"#43\"]"),
        )
    };
    let Some(value) = args.value(key) else {
        return Ok(Vec::new());
    };
    let items = value.as_array().ok_or_else(invalid)?;
    if items.len() > MAX_IMAGE_IDS {
        return Err(invalid());
    }
    let mut ids = Vec::with_capacity(items.len());
    for item in items {
        let id = match item {
            Value::Number(number) => number.as_u64(),
            Value::String(text) => text.trim().trim_start_matches('#').parse().ok(),
            _ => None,
        }
        .ok_or_else(invalid)?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// The value for `attribute` from the agent's JSON, or what was expected.
fn parse_value(attribute: &Settable, raw: &Value) -> Result<LookinValue, &'static str> {
    let number = |value: &Value| -> Option<f64> {
        match value {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        }
    };
    let field = |value: &Value, keys: &[&str]| -> Option<f64> {
        keys.iter().find_map(|k| value.get(*k)).and_then(number)
    };
    let numbers = |value: &Value, count: usize| -> Option<Vec<f64>> {
        let items = value.as_array()?;
        let parsed: Vec<f64> = items.iter().filter_map(number).collect();
        (items.len() == count && parsed.len() == count).then_some(parsed)
    };
    match attribute.kind {
        Kind::Bool => match raw {
            Value::Bool(flag) => Some(*flag),
            Value::Number(n) => n.as_f64().filter(|n| *n == 0.0 || *n == 1.0).map(|n| n == 1.0),
            Value::String(s) => match s.trim().to_lowercase().as_str() {
                "true" | "yes" | "1" => Some(true),
                "false" | "no" | "0" => Some(false),
                _ => None,
            },
            _ => None,
        }
        .map(LookinValue::Bool)
        .ok_or("true or false"),
        Kind::Number => number(raw)
            .filter(|n| n.is_finite())
            .map(LookinValue::Number)
            .ok_or("a number"),
        Kind::Integer => number(raw)
            .filter(|n| n.fract() == 0.0 && n.abs() < 1e15)
            .map(|n| LookinValue::Integer(n as i64))
            .ok_or("a whole number"),
        Kind::Text => match raw {
            Value::String(s) => Ok(LookinValue::Text(s.clone())),
            Value::Number(n) => Ok(LookinValue::Text(n.to_string())),
            _ => Err("a string"),
        },
        Kind::Color => parse_color(raw).ok_or(
            "a colour: \"#RRGGBB\" or \"#RRGGBBAA\", or {\"red\", \"green\", \"blue\", \"alpha\"} from 0 to 1",
        ),
        Kind::Rect => {
            let parsed = match raw {
                Value::Array(_) => numbers(raw, 4),
                Value::Object(_) => [
                    field(raw, &["x"]),
                    field(raw, &["y"]),
                    field(raw, &["width", "w"]),
                    field(raw, &["height", "h"]),
                ]
                .into_iter()
                .collect(),
                _ => None,
            };
            parsed
                .map(|n| LookinValue::Rect(Rect::new(n[0], n[1], n[2], n[3])))
                .ok_or("{\"x\", \"y\", \"width\", \"height\"} in points, or [x, y, width, height]")
        }
        Kind::Point => {
            let parsed = match raw {
                Value::Array(_) => numbers(raw, 2),
                Value::Object(_) => [field(raw, &["x"]), field(raw, &["y"])]
                    .into_iter()
                    .collect(),
                _ => None,
            };
            parsed
                .map(|n| LookinValue::Point { x: n[0], y: n[1] })
                .ok_or("{\"x\", \"y\"} in points, or [x, y]")
        }
    }
}

fn parse_color(raw: &Value) -> Option<LookinValue> {
    let color = |red: f64, green: f64, blue: f64, alpha: f64| {
        [red, green, blue, alpha]
            .iter()
            .all(|c| (0.0..=1.0).contains(c))
            .then_some(LookinValue::Color {
                red,
                green,
                blue,
                alpha,
            })
    };
    match raw {
        Value::String(text) => {
            let hex = text.trim().trim_start_matches('#');
            if !(hex.len() == 6 || hex.len() == 8) || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            let byte = |i: usize| {
                u8::from_str_radix(&hex[i..i + 2], 16)
                    .ok()
                    .map(|b| f64::from(b) / 255.0)
            };
            let alpha = if hex.len() == 8 { byte(6)? } else { 1.0 };
            color(byte(0)?, byte(2)?, byte(4)?, alpha)
        }
        Value::Object(map) => {
            let get = |key: &str| map.get(key).and_then(Value::as_f64);
            color(
                get("red")?,
                get("green")?,
                get("blue")?,
                get("alpha").unwrap_or(1.0),
            )
        }
        _ => None,
    }
}

// MARK: Placement

/// A node placed on screen.
#[derive(Debug, Clone, Copy)]
pub struct Placed<'a> {
    pub node: &'a LookinNode,
    pub index: usize,
    /// In screen points.
    pub screen: Rect,
    pub depth: usize,
    /// Hidden itself or inside something hidden, or transparent.
    pub hidden: bool,
    /// The view controller of the nearest controller's view at or above it.
    pub controller: Option<&'a str>,
}

/// Screen frames for a tree flattened parents-first. A child sits in its parent's bounds, so a
/// scrolled bounds origin moves it.
pub fn place(nodes: &[LookinNode]) -> Vec<Placed<'_>> {
    let mut placed: Vec<Placed> = Vec::with_capacity(nodes.len());
    for (index, node) in nodes.iter().enumerate() {
        let parent = node
            .parent
            .map(|p| p as usize)
            .filter(|p| *p < index)
            .map(|p| placed[p]);
        let (origin_x, origin_y) = parent.map_or((0.0, 0.0), |p| {
            (p.screen.x - p.node.bounds.x, p.screen.y - p.node.bounds.y)
        });
        placed.push(Placed {
            node,
            index,
            screen: Rect::new(
                origin_x + node.frame.x,
                origin_y + node.frame.y,
                node.frame.width,
                node.frame.height,
            ),
            depth: parent.map_or(0, |p| p.depth + 1),
            hidden: parent.is_some_and(|p| p.hidden) || node.hidden || node.alpha <= 0.01,
            controller: node
                .view_controller
                .as_deref()
                .or(parent.and_then(|p| p.controller)),
        });
    }
    placed
}

/// The placed node with this view or layer id.
fn find<'a>(placed: &[Placed<'a>], id: u64) -> Option<Placed<'a>> {
    placed
        .iter()
        .find(|p| p.node.view_oid == Some(id) || p.node.layer_oid == id)
        .copied()
}

/// The node and everything under it (they follow it in the list).
fn subtree<'a, 'b>(placed: &'b [Placed<'a>], root: Placed<'a>) -> &'b [Placed<'a>] {
    let end = placed[root.index + 1..]
        .iter()
        .position(|p| p.depth <= root.depth)
        .map_or(placed.len(), |offset| root.index + 1 + offset);
    &placed[root.index..end]
}

// MARK: Text and accessibility

/// What the getters said about one view.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ViewText {
    pub text: Option<String>,
    pub placeholder: Option<String>,
    pub identifier: Option<String>,
    pub label: Option<String>,
    pub secure: bool,
}

fn text_property(node: &LookinNode) -> Option<LookinProperty> {
    if node.is_kind_of("UITextField") {
        None // read after checking isSecureTextEntry
    } else if node.is_kind_of("UILabel") || node.is_kind_of("UITextView") {
        Some(LookinProperty::Text)
    } else if node.is_kind_of("UIButton") {
        Some(LookinProperty::CurrentTitle)
    } else {
        None
    }
}

/// Reads text, placeholders and accessibility identifiers (and labels when asked) of views.
/// A secure text field's text is never read.
async fn read_text(
    executor: &Executor<'_>,
    lookin: &dyn LookinHost,
    app: &LookinApp,
    nodes: &[&LookinNode],
    labels: bool,
) -> Result<HashMap<u64, ViewText>, ToolFailure> {
    let mut requests = Vec::new();
    for node in nodes {
        let Some(oid) = node.view_oid else { continue };
        let mut ask = |property| requests.push(LookinPropertyRequest { oid, property });
        ask(LookinProperty::AccessibilityIdentifier);
        if labels {
            ask(LookinProperty::AccessibilityLabel);
        }
        if let Some(property) = text_property(node) {
            ask(property);
        }
        if node.is_kind_of("UITextField") {
            ask(LookinProperty::IsSecureTextEntry);
            ask(LookinProperty::Placeholder);
        }
    }
    let mut result: HashMap<u64, ViewText> = HashMap::new();
    let store = |result: &mut HashMap<u64, ViewText>,
                 requests: &[LookinPropertyRequest],
                 values: Vec<Option<String>>| {
        for (request, value) in requests.iter().zip(values) {
            let Some(value) = value.filter(|v| !v.is_empty()) else {
                continue;
            };
            let entry = result.entry(request.oid).or_default();
            match request.property {
                LookinProperty::Text | LookinProperty::CurrentTitle => entry.text = Some(value),
                LookinProperty::Placeholder => entry.placeholder = Some(value),
                LookinProperty::AccessibilityIdentifier => entry.identifier = Some(value),
                LookinProperty::AccessibilityLabel => entry.label = Some(value),
                LookinProperty::IsSecureTextEntry => entry.secure = is_yes(&value),
            }
        }
    };
    if requests.is_empty() {
        return Ok(result);
    }
    executor.before_input(&app.device_id).await?;
    let values = guarded(lookin.read(app, requests.clone())).await?;
    store(&mut result, &requests, values);

    let fields: Vec<LookinPropertyRequest> = nodes
        .iter()
        .filter(|n| n.is_kind_of("UITextField"))
        .filter_map(|n| n.view_oid)
        .filter(|oid| !result.get(oid).is_some_and(|t| t.secure))
        .map(|oid| LookinPropertyRequest {
            oid,
            property: LookinProperty::Text,
        })
        .collect();
    if !fields.is_empty() {
        executor.before_input(&app.device_id).await?;
        let values = guarded(lookin.read(app, fields.clone())).await?;
        store(&mut result, &fields, values);
    }
    Ok(result)
}

/// Whether the text field hides what is typed into it.
async fn is_secure_field(
    executor: &Executor<'_>,
    lookin: &dyn LookinHost,
    app: &LookinApp,
    oid: u64,
) -> Result<bool, ToolFailure> {
    executor.before_input(&app.device_id).await?;
    let request = LookinPropertyRequest {
        oid,
        property: LookinProperty::IsSecureTextEntry,
    };
    let values = guarded(lookin.read(app, vec![request])).await?;
    Ok(values.into_iter().flatten().any(|value| is_yes(&value)))
}

fn is_yes(value: &str) -> bool {
    matches!(value, "YES" | "1" | "true")
}

// MARK: Formatting

/// `#30 UILabel "Hello" id="title" (16,150 200×21) ivar=ViewController.titleLabel`
pub fn line(placed: &Placed, text: Option<&ViewText>) -> String {
    let node = placed.node;
    let mut parts = vec![format!("#{}", node.id()), node.class_name.clone()];
    if let Some(title) = &node.custom_title {
        parts.push(format!("title={}", format::q(title)));
    }
    if let Some(text) = text {
        if text.secure {
            parts.push("secure".into());
        }
        if let Some(value) = &text.text {
            parts.push(format::q(value));
        }
        if let Some(placeholder) = &text.placeholder {
            parts.push(format!("placeholder={}", format::q(placeholder)));
        }
        if let Some(identifier) = &text.identifier {
            parts.push(format!("id={}", format::q(identifier)));
        }
        if let Some(label) = &text.label
            && text.text.as_deref() != Some(label.as_str())
        {
            parts.push(format!("label={}", format::q(label)));
        }
    }
    parts.push(format::frame(placed.screen));
    if let Some(controller) = &node.view_controller {
        parts.push(format!("vc={controller}"));
    }
    let ivars = ivar_names(&node.ivar_names);
    if !ivars.is_empty() {
        parts.push(format!("ivar={ivars}"));
    }
    if let Some(trace) = &node.special_trace {
        parts.push(format!("role={}", format::quoted(trace, 60)));
    }
    if node.is_key_window {
        parts.push("key-window".into());
    }
    if node.hidden {
        parts.push("hidden".into());
    } else if placed.hidden {
        parts.push("hidden-by-parent".into());
    }
    if node.alpha < 0.999 && node.alpha > 0.01 {
        parts.push(format!(
            "alpha={}",
            format::number(node.alpha * 100.0 / 100.0)
        ));
    } else if node.alpha <= 0.01 {
        parts.push("alpha=0".into());
    }
    if placed.screen.width == 0.0 || placed.screen.height == 0.0 {
        parts.push("zero-size".into());
    }
    parts.join(" ")
}

/// How other objects hold the view, without the back-pointers every view has (its layer's
/// `_layer`, its subviews' `_window`), at most three.
fn ivar_names(names: &[String]) -> String {
    const NOISE: [&str; 3] = ["_layer", "_window", "_windowOfRootViewController"];
    let useful: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| !NOISE.contains(&name.rsplit('.').next().unwrap_or(name)))
        .collect();
    let mut text = useful.iter().take(3).copied().collect::<Vec<_>>().join(",");
    if useful.len() > 3 {
        text.push_str(&format!(",+{}", useful.len() - 3));
    }
    text
}

pub fn describe(value: &LookinValue) -> String {
    let n = format::number;
    match value {
        LookinValue::None => "nil".into(),
        LookinValue::Bool(flag) => flag.to_string(),
        LookinValue::Integer(number) => number.to_string(),
        LookinValue::Number(number) => {
            if number.abs() < 10.0 && (number * 100.0).fract().abs() > 1e-9 {
                format!("{number:.3}").trim_end_matches('0').to_owned()
            } else {
                n(*number)
            }
        }
        LookinValue::Text(text) => format::q(text),
        LookinValue::Color {
            red,
            green,
            blue,
            alpha,
        } => {
            let byte = |c: f64| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
            let mut hex = format!("#{:02X}{:02X}{:02X}", byte(*red), byte(*green), byte(*blue));
            if *alpha < 1.0 {
                hex.push_str(&format!("{:02X}", byte(*alpha)));
            }
            hex
        }
        LookinValue::Rect(rect) => format!(
            "{{x {}, y {}, width {}, height {}}}",
            n(rect.x),
            n(rect.y),
            n(rect.width),
            n(rect.height)
        ),
        LookinValue::Point { x, y } => format!("{{x {}, y {}}}", n(*x), n(*y)),
        LookinValue::Size { width, height } => format!("{}×{}", n(*width), n(*height)),
        LookinValue::Insets {
            top,
            left,
            bottom,
            right,
        } => format!(
            "{{top {}, left {}, bottom {}, right {}}}",
            n(*top),
            n(*left),
            n(*bottom),
            n(*right)
        ),
        LookinValue::Description(text) => {
            let flat = text.replace('\n', " ");
            if flat.chars().count() > 200 {
                format!("{}…", flat.chars().take(200).collect::<String>())
            } else {
                flat
            }
        }
    }
}

fn group_name(identifier: &str) -> &str {
    match identifier {
        "c" => "Class",
        "r" => "Relation",
        "l" => "Layout",
        "a" => "Auto Layout",
        "vl" => "View and layer",
        "i" => "Image view",
        "la" | "lb" => "Label",
        "co" | "ct" => "Control",
        "b" => "Button",
        "s" | "sv" => "Scroll view",
        "ta" | "tv" => "Table view",
        "te" => "Text view",
        "tf" => "Text field",
        "ve" => "Visual effect view",
        "UIStackView" | "usv" => "Stack view",
        "guc" => "Gesture recognizers",
        other => other,
    }
}

// MARK: Running

/// Awaits a host call unless the tool call is cancelled first.
async fn guarded<T>(future: impl Future<Output = LookinResult<T>>) -> Result<T, ToolFailure> {
    let result = match current_cancellation() {
        Some(token) => tokio::select! {
            result = future => result,
            _ = token.cancelled() => return Err(ToolFailure::Cancelled),
        },
        None => future.await,
    };
    result.map_err(|error| match error {
        LookinError::Cancelled => ToolFailure::Cancelled,
        other => ToolFailure::Failed(other.to_string()),
    })
}

const SETUP: &str = "To inspect an app, link LookinServer (https://github.com/QMUI/LookinServer) into its Debug build, run it in the foreground, and quit the Lookin app if it is connected (LookinServer serves one client at a time).";

pub async fn run(
    executor: &Executor<'_>,
    device: &DeviceDescriptor,
    call: &LookinCall,
) -> Result<ToolOutput, ToolFailure> {
    let Some(lookin) = executor.host.lookin.as_deref() else {
        return Err(ToolFailure::Failed(
            "View inspection through LookinServer is not available in this build of Tether.".into(),
        ));
    };
    if device.kind == DeviceKind::Emulator || device.platform == DevicePlatform::Android {
        return Err(ToolFailure::Failed(format!(
            "LookinServer runs in iOS apps; {} is not an iOS device.",
            device.name
        )));
    }
    let physical = device.kind == DeviceKind::Physical;
    executor.before_input(&device.id).await?;
    let mut apps = guarded(lookin.apps(&device.id, physical)).await?;
    apps.retain(|app| app.device_id == device.id && app.physical == physical);
    if let LookinCall::Status { json } = call {
        let foreground = if apps.is_empty() {
            None
        } else {
            foreground_bundle(executor, device).await?
        };
        return Ok(status(foreground, device, &apps, *json));
    }
    let wanted = match call {
        LookinCall::Hierarchy { app, .. }
        | LookinCall::Attributes { app, .. }
        | LookinCall::Image { app, .. }
        | LookinCall::Find { app, .. }
        | LookinCall::Modify { app, .. } => app.as_deref(),
        LookinCall::Status { .. } => None,
    };
    let app = select_app(executor, device, apps, wanted).await?;
    executor.before_input(&device.id).await?;
    let nodes = guarded(lookin.hierarchy(&app)).await?;
    let placed = place(&nodes);
    let node = |id: u64| {
        find(&placed, id).ok_or_else(|| {
            ToolFailure::Failed(format!(
                "There is no view #{id} in {} now. Call lookin_hierarchy or lookin_find_views for current ids.",
                app.display_name()
            ))
        })
    };

    match call {
        LookinCall::Status { .. } => unreachable!("handled above"),
        LookinCall::Hierarchy {
            root,
            max_depth,
            include_hidden,
            include_text,
            limit,
            json,
            ..
        } => {
            let scope: &[Placed] = match root {
                Some(id) => subtree(&placed, node(*id)?),
                None => &placed,
            };
            let base = scope.first().map_or(0, |p| p.depth);
            let in_depth: Vec<Placed> = scope
                .iter()
                .filter(|p| max_depth.is_none_or(|max| p.depth - base <= max))
                .copied()
                .collect();
            let hidden_count = in_depth.iter().filter(|p| p.hidden).count();
            let visible: Vec<Placed> = in_depth
                .iter()
                .filter(|p| *include_hidden || !p.hidden)
                .copied()
                .collect();
            let shown = &visible[..visible.len().min(*limit)];
            let texts = if *include_text {
                let nodes: Vec<&LookinNode> = shown.iter().map(|p| p.node).collect();
                read_text(executor, lookin, &app, &nodes, false).await?
            } else {
                HashMap::new()
            };
            if *json {
                let views: Vec<Value> = shown
                    .iter()
                    .map(|p| {
                        let parent = p.node.parent.and_then(|i| placed.get(i as usize));
                        view_json(
                            p,
                            parent,
                            p.node.view_oid.and_then(|oid| texts.get(&oid)),
                            base,
                        )
                    })
                    .collect();
                let screen = screen_size(&app, &placed);
                let value = json!({
                    "app": app_json(&app),
                    "device": device.name,
                    "screen": {"width": screen.0, "height": screen.1},
                    "views": views,
                    "total": visible.len(),
                    "omitted": visible.len() - shown.len(),
                    "hiddenLeftOut": if *include_hidden { 0 } else { hidden_count },
                });
                return Ok(ToolOutput::text(value.to_string()).with_summary(format!(
                    "Read {} views of {}",
                    visible.len(),
                    app.display_name()
                )));
            }
            let mut lines = vec![format!(
                "{} on {}: {} {}{}. Ids (#) are for the other lookin_ tools; frames are (x,y width×height) in screen points.",
                app.display_name(),
                device.name,
                visible.len(),
                if visible.len() == 1 { "view" } else { "views" },
                if !*include_hidden && hidden_count > 0 {
                    format!(" ({hidden_count} hidden not shown; include_hidden shows them)")
                } else {
                    String::new()
                }
            )];
            for p in shown {
                lines.push(format!(
                    "{}{}",
                    "  ".repeat(p.depth - base),
                    line(p, p.node.view_oid.and_then(|oid| texts.get(&oid)))
                ));
            }
            if visible.len() > shown.len() {
                lines.push(format!(
                    "… {} more. Narrow it with root, max_depth or lookin_find_views.",
                    visible.len() - shown.len()
                ));
            }
            Ok(ToolOutput::text(lines.join("\n")).with_summary(format!(
                "Read {} views of {}",
                visible.len(),
                app.display_name()
            )))
        }
        LookinCall::Attributes { id, json, .. } => {
            let target = node(*id)?;
            executor.before_input(&device.id).await?;
            let attributes = guarded(lookin.attributes(&app, target.node.layer_oid)).await?;
            let texts = read_text(executor, lookin, &app, &[target.node], true).await?;
            let text = target.node.view_oid.and_then(|oid| texts.get(&oid));
            let secure = text.is_some_and(|t| t.secure);
            let settable: Vec<&str> = SETTABLE
                .iter()
                .filter(|s| {
                    attributes
                        .iter()
                        .any(|a| s.identifiers.contains(&a.identifier.as_str()))
                })
                .filter(|s| s.target == Target::Layer || target.node.view_oid.is_some())
                .map(|s| s.name)
                .collect();
            if *json {
                let parent = target.node.parent.and_then(|i| placed.get(i as usize));
                let value = json!({
                    "view": view_json(&target, parent, text, 0),
                    "groups": attribute_groups_json(&attributes, secure),
                    "settable": settable,
                });
                return Ok(ToolOutput::text(value.to_string()));
            }
            let mut lines = vec![format!(
                "{}{}",
                line(
                    &target,
                    target.node.view_oid.and_then(|oid| texts.get(&oid))
                ),
                if target.node.view_oid.is_some() {
                    format!(", layer #{}", target.node.layer_oid)
                } else {
                    String::new()
                }
            )];
            lines.extend(attribute_lines(&attributes, secure));
            if !settable.is_empty() {
                lines.push(format!(
                    "lookin_modify_view can change: {}.",
                    settable.join(", ")
                ));
            }
            Ok(ToolOutput::text(lines.join("\n")))
        }
        LookinCall::Image {
            ids,
            include_subviews,
            json,
            ..
        } if !ids.is_empty() => {
            images(
                executor,
                lookin,
                &app,
                &placed,
                ids,
                *include_subviews,
                *json,
            )
            .await
        }
        LookinCall::Image {
            id,
            include_subviews,
            ..
        } => {
            let (image, text) = match id {
                Some(id) => {
                    let target = node(*id)?;
                    executor.before_input(&device.id).await?;
                    let image =
                        guarded(lookin.image(&app, Some(target.node.layer_oid), *include_subviews))
                            .await?;
                    let text = format!(
                        "#{} {} {}{}, {}×{} pixels.",
                        target.node.id(),
                        target.node.class_name,
                        format::frame(target.screen),
                        if *include_subviews {
                            " with its subviews"
                        } else {
                            " alone, without subviews"
                        },
                        image.pixel_width,
                        image.pixel_height
                    );
                    (image, text)
                }
                None => {
                    executor.before_input(&device.id).await?;
                    let image = guarded(lookin.image(&app, None, true)).await?;
                    let text = format!(
                        "The screen of {} as the app draws it, {}×{} pixels.",
                        app.display_name(),
                        image.pixel_width,
                        image.pixel_height
                    );
                    (image, text)
                }
            };
            Ok(ToolOutput {
                content: vec![
                    Content::Image {
                        data: image.png,
                        mime_type: "image/png",
                    },
                    Content::Text(text),
                ],
                summary: None,
                is_error: false,
            })
        }
        LookinCall::Find { query, limit, .. } => {
            let candidates: Vec<Placed> = placed
                .iter()
                .filter(|p| matches_cheap(p, query))
                .copied()
                .collect();
            // Text filters need every candidate's text; otherwise only the shown ones are read.
            let needs_text = query.text.is_some() || query.accessibility.is_some();
            let read: Vec<&LookinNode> = candidates
                .iter()
                .take(if needs_text { usize::MAX } else { *limit })
                .map(|p| p.node)
                .collect();
            let texts =
                read_text(executor, lookin, &app, &read, query.accessibility.is_some()).await?;
            let found: Vec<(Placed, Option<&ViewText>)> = candidates
                .iter()
                .map(|p| (*p, p.node.view_oid.and_then(|oid| texts.get(&oid))))
                .filter(|(_, text)| matches_text(*text, query))
                .collect();
            if found.is_empty() {
                return Ok(ToolOutput::text(format!(
                    "No view in {} matches. lookin_hierarchy shows them all.",
                    app.display_name()
                ))
                .with_summary("Found no views"));
            }
            let mut lines = vec![format!(
                "{} {} in {}:",
                found.len(),
                if found.len() == 1 { "view" } else { "views" },
                app.display_name()
            )];
            for (p, text) in found.iter().take(*limit) {
                let parent = p
                    .node
                    .parent
                    .and_then(|i| placed.get(i as usize))
                    .map(|parent| format!(" in #{} {}", parent.node.id(), parent.node.class_name))
                    .unwrap_or_default();
                lines.push(format!("{}{parent}", line(p, *text)));
            }
            if found.len() > *limit {
                lines.push(format!("… {} more.", found.len() - limit));
            }
            Ok(ToolOutput::text(lines.join("\n"))
                .with_summary(format!("Found {} views", found.len())))
        }
        LookinCall::Modify {
            id,
            attribute,
            value,
            ..
        } => {
            let target = node(*id)?;
            executor.before_input(&device.id).await?;
            let before = guarded(lookin.attributes(&app, target.node.layer_oid)).await?;
            let Some(current) = before
                .iter()
                .find(|a| attribute.identifiers.contains(&a.identifier.as_str()))
            else {
                let available: Vec<&str> = SETTABLE
                    .iter()
                    .filter(|s| {
                        before
                            .iter()
                            .any(|a| s.identifiers.contains(&a.identifier.as_str()))
                    })
                    .map(|s| s.name)
                    .collect();
                return Err(ToolFailure::Failed(format!(
                    "#{} {} has no {} attribute. It has: {}.",
                    target.node.id(),
                    target.node.class_name,
                    attribute.name,
                    if available.is_empty() {
                        "none Tether can change".into()
                    } else {
                        available.join(", ")
                    }
                )));
            };
            let target_oid = match attribute.target {
                Target::Layer => target.node.layer_oid,
                Target::View => target.node.view_oid.ok_or_else(|| {
                    ToolFailure::Failed(format!(
                        "#{} is a layer without a view; {} is a view attribute.",
                        target.node.id(),
                        attribute.name
                    ))
                })?,
            };
            let change = LookinChange {
                target_oid,
                setter: attribute.setter.into(),
                attr_type: if current.attr_type != 0 {
                    current.attr_type
                } else {
                    attribute.attr_type
                },
                value: value.clone(),
            };
            let identifier = current.identifier.clone();
            let secure = identifier == SECURE_TEXT
                && is_secure_field(executor, lookin, &app, target_oid).await?;
            let shown = |a: &LookinAttribute| {
                shown_value(a, secure).map_or_else(|| "(secure)".into(), describe)
            };
            let previous = shown(current);
            executor.before_input(&device.id).await?;
            let mut after = guarded(lookin.modify(&app, change)).await?;
            executor.report.sent_on_success(Tool::LookinModifyView);
            if !after.iter().any(|a| a.identifier == identifier) {
                executor.before_input(&device.id).await?;
                after = guarded(lookin.attributes(&app, target.node.layer_oid)).await?;
            }
            let now = after.iter().find(|a| a.identifier == identifier);
            let mut text = format!(
                "Set {} of #{} {} from {} to {}.",
                attribute.name,
                target.node.id(),
                target.node.class_name,
                previous,
                describe(value)
            );
            match now {
                Some(now) if describe(&now.value) != describe(value) => {
                    text.push_str(&if secure {
                        " LookinServer now reports a different value; the app may have adjusted it."
                            .into()
                    } else {
                        format!(
                            " LookinServer now reports {}; the app may have adjusted the value.",
                            shown(now)
                        )
                    });
                }
                Some(_) => {}
                None => text.push_str(" LookinServer did not report the new value."),
            }
            text.push_str(" The change lasts until the app updates the view or restarts.");
            Ok(ToolOutput::text(text))
        }
    }
}

/// A secure text field's text, which is never shown.
const SECURE_TEXT: &str = "tf_t_t";

/// The attribute's value, unless it is the text of a secure text field.
fn shown_value(attribute: &LookinAttribute, secure: bool) -> Option<&LookinValue> {
    (!(secure && attribute.identifier == SECURE_TEXT)).then_some(&attribute.value)
}

fn attribute_lines(attributes: &[LookinAttribute], secure: bool) -> Vec<String> {
    let mut lines = Vec::new();
    let mut group = None;
    for attribute in attributes {
        if group != Some(attribute.group.as_str()) {
            group = Some(attribute.group.as_str());
            lines.push(format!("[{}]", group_name(&attribute.group)));
        }
        let name = attribute
            .title
            .clone()
            .or_else(|| settable_for(&attribute.identifier).map(|s| s.name.to_owned()))
            .unwrap_or_else(|| attribute.identifier.clone());
        let value = shown_value(attribute, secure).map_or_else(|| "(secure)".into(), describe);
        lines.push(format!("  {name}: {value}"));
    }
    lines
}

// MARK: JSON

fn rect_json(rect: Rect) -> Value {
    json!({"x": rect.x, "y": rect.y, "width": rect.width, "height": rect.height})
}

fn app_json(app: &LookinApp) -> Value {
    json!({"name": app.name, "bundleId": app.bundle_id})
}

/// The screen in points: the app's, else the windows' extent.
fn screen_size(app: &LookinApp, placed: &[Placed]) -> (f64, f64) {
    if let (Some(width), Some(height)) = (app.screen_width, app.screen_height)
        && width > 0.0
        && height > 0.0
    {
        return (width, height);
    }
    let (mut width, mut height) = (0.0_f64, 0.0_f64);
    for p in placed.iter().filter(|p| p.depth == 0) {
        width = width.max(p.screen.x + p.screen.width);
        height = height.max(p.screen.y + p.screen.height);
    }
    (width, height)
}

/// One view for `format: "json"`: ids, class, frames (in its parent and on screen), state,
/// what owns it, and the text read for it. Absent facts are left out.
fn view_json(
    placed: &Placed,
    parent: Option<&Placed>,
    text: Option<&ViewText>,
    base: usize,
) -> Value {
    let node = placed.node;
    let mut view = Map::new();
    let mut put = |key: &str, value: Value| {
        view.insert(key.into(), value);
    };
    put("id", json!(node.id()));
    if node.view_oid.is_some() {
        put("layer", json!(node.layer_oid));
    }
    put("parent", json!(parent.map(|p| p.node.id())));
    put("class", json!(node.class_name));
    let chain: Vec<&str> = node
        .class_chain
        .iter()
        .map(String::as_str)
        .filter(|c| !matches!(*c, "NSObject" | "UIResponder"))
        .collect();
    put("classChain", json!(chain));
    put("frame", rect_json(node.frame));
    put("bounds", rect_json(node.bounds));
    put("screen", rect_json(placed.screen));
    put("depth", json!(placed.depth.saturating_sub(base)));
    put("hidden", json!(node.hidden));
    put("alpha", json!(node.alpha));
    put("effectivelyHidden", json!(placed.hidden));
    if node.is_key_window {
        put("keyWindow", json!(true));
    }
    if let Some(controller) = &node.view_controller {
        put("viewController", json!(controller));
    }
    if let Some(title) = &node.custom_title {
        put("title", json!(title));
    }
    if let Some(text) = text {
        if text.secure {
            put("secure", json!(true));
        }
        for (key, value) in [
            ("text", &text.text),
            ("placeholder", &text.placeholder),
            ("identifier", &text.identifier),
            ("label", &text.label),
        ] {
            if let Some(value) = value {
                put(key, json!(value));
            }
        }
    }
    const NOISE: [&str; 3] = ["_layer", "_window", "_windowOfRootViewController"];
    let ivars: Vec<&str> = node
        .ivar_names
        .iter()
        .map(String::as_str)
        .filter(|name| !NOISE.contains(&name.rsplit('.').next().unwrap_or(name)))
        .take(8)
        .collect();
    if !ivars.is_empty() {
        put("ivars", json!(ivars));
    }
    if let Some(trace) = &node.special_trace {
        put("role", json!(trace));
    }
    if let Some(alpha) = node.background_alpha {
        put("backgroundAlpha", json!(alpha));
    }
    put("canDraw", json!(node.can_capture_image));
    Value::Object(view)
}

/// An attribute value with its kind, so a reader need not parse `display`.
fn value_json(value: &LookinValue) -> Value {
    match value {
        LookinValue::None => json!({"type": "none"}),
        LookinValue::Bool(flag) => json!({"type": "bool", "value": flag}),
        LookinValue::Integer(number) => json!({"type": "integer", "value": number}),
        LookinValue::Number(number) => json!({"type": "number", "value": number}),
        LookinValue::Text(text) => json!({"type": "text", "value": text}),
        LookinValue::Color {
            red,
            green,
            blue,
            alpha,
        } => json!({
            "type": "color", "red": red, "green": green, "blue": blue, "alpha": alpha,
            "hex": describe(value),
        }),
        LookinValue::Rect(rect) => {
            json!({"type": "rect", "x": rect.x, "y": rect.y, "width": rect.width, "height": rect.height})
        }
        LookinValue::Point { x, y } => json!({"type": "point", "x": x, "y": y}),
        LookinValue::Size { width, height } => {
            json!({"type": "size", "width": width, "height": height})
        }
        LookinValue::Insets {
            top,
            left,
            bottom,
            right,
        } => json!({"type": "insets", "top": top, "left": left, "bottom": bottom, "right": right}),
        LookinValue::Description(text) => {
            json!({"type": "description", "value": describe(value), "full": text.chars().take(4000).collect::<String>()})
        }
    }
}

/// The attributes in LookinServer's groups, in its order. A secure text field's text is left
/// out.
fn attribute_groups_json(attributes: &[LookinAttribute], secure: bool) -> Value {
    let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
    for attribute in attributes {
        if groups.last().is_none_or(|(id, _)| *id != attribute.group) {
            groups.push((attribute.group.clone(), Vec::new()));
        }
        let (value, display) = match shown_value(attribute, secure) {
            Some(value) => (value_json(value), describe(value)),
            None => (json!({"type": "secure"}), "Secure".into()),
        };
        let mut entry = Map::new();
        entry.insert("id".into(), json!(attribute.identifier));
        if let Some(title) = &attribute.title {
            entry.insert("title".into(), json!(title));
        }
        if let Some(settable) = settable_for(&attribute.identifier) {
            entry.insert("name".into(), json!(settable.name));
        }
        entry.insert("type".into(), json!(attribute.attr_type));
        entry.insert("value".into(), value);
        entry.insert("display".into(), json!(display));
        if let Some((_, list)) = groups.last_mut() {
            list.push(Value::Object(entry));
        }
    }
    Value::Array(
        groups
            .into_iter()
            .map(|(id, attributes)| {
                json!({"id": id, "title": group_name(&id), "attributes": attributes})
            })
            .collect(),
    )
}

/// `lookin_view_image` with `ids`: each view drawn in turn while the images stay within
/// `IMAGE_BYTES_PER_CALL`; the rest are listed as `remaining` for another call.
async fn images(
    executor: &Executor<'_>,
    lookin: &dyn LookinHost,
    app: &LookinApp,
    placed: &[Placed<'_>],
    ids: &[u64],
    include_subviews: bool,
    json_output: bool,
) -> Result<ToolOutput, ToolFailure> {
    let mut drawn: Vec<(u64, LookinImage)> = Vec::new();
    let mut failed: Vec<(u64, String)> = Vec::new();
    let mut remaining: Vec<u64> = Vec::new();
    let mut bytes = 0;
    for (index, id) in ids.iter().enumerate() {
        let Some(target) = find(placed, *id) else {
            failed.push((*id, format!("There is no view #{id} now.")));
            continue;
        };
        if !target.node.can_capture_image {
            failed.push((*id, "LookinServer cannot draw it.".into()));
            continue;
        }
        executor.before_input(&app.device_id).await?;
        match guarded(lookin.image(app, Some(target.node.layer_oid), include_subviews)).await {
            // Past the budget, the view waits for another call, unless it is the first: one
            // view is always drawn, however large.
            Ok(image) if !drawn.is_empty() && bytes + image.png.len() > IMAGE_BYTES_PER_CALL => {
                remaining.extend_from_slice(&ids[index..]);
                break;
            }
            Ok(image) => {
                bytes += image.png.len();
                drawn.push((target.node.id(), image));
            }
            Err(ToolFailure::Cancelled) => return Err(ToolFailure::Cancelled),
            Err(error) => failed.push((*id, error.to_string())),
        }
    }
    let text = if json_output {
        json!({
            "images": drawn.iter().enumerate().map(|(index, (id, image))| json!({
                "id": id, "image": index, "width": image.pixel_width, "height": image.pixel_height,
            })).collect::<Vec<_>>(),
            "failed": failed.iter().map(|(id, reason)| json!({"id": id, "reason": reason})).collect::<Vec<_>>(),
            "remaining": remaining,
        })
        .to_string()
    } else {
        let mut lines: Vec<String> = drawn
            .iter()
            .enumerate()
            .map(|(index, (id, image))| {
                format!(
                    "Image {}: #{id}, {}×{} pixels{}.",
                    index + 1,
                    image.pixel_width,
                    image.pixel_height,
                    if include_subviews {
                        " with its subviews"
                    } else {
                        " alone, without subviews"
                    }
                )
            })
            .collect();
        lines.extend(failed.iter().map(|(id, reason)| format!("#{id}: {reason}")));
        if !remaining.is_empty() {
            let list: Vec<String> = remaining.iter().map(|id| format!("#{id}")).collect();
            lines.push(format!(
                "Not drawn, to keep the reply small; ask again for: {}.",
                list.join(", ")
            ));
        }
        lines.join("\n")
    };
    let mut content = vec![Content::Text(text)];
    content.extend(drawn.into_iter().map(|(_, image)| Content::Image {
        data: image.png,
        mime_type: "image/png",
    }));
    Ok(ToolOutput {
        content,
        summary: Some(format!(
            "Render {} {}",
            ids.len(),
            if ids.len() == 1 { "view" } else { "views" }
        )),
        is_error: false,
    })
}

fn contains(haystack: &str, needle: &str) -> bool {
    fold(haystack).contains(&fold(needle))
}

/// Filters that need no getter calls.
fn matches_cheap(placed: &Placed, query: &FindQuery) -> bool {
    let node = placed.node;
    if let Some(class) = &query.class {
        let wanted = class.to_lowercase();
        let chain_match = node
            .class_chain
            .iter()
            .chain(std::iter::once(&node.class_name))
            .any(|c| c.eq_ignore_ascii_case(class));
        if !chain_match && !node.class_name.to_lowercase().contains(&wanted) {
            return false;
        }
    }
    if let Some(controller) = &query.view_controller
        && !placed.controller.is_some_and(|c| contains(c, controller))
    {
        return false;
    }
    if let Some(hidden) = query.hidden
        && placed.hidden != hidden
    {
        return false;
    }
    let is_zero = placed.screen.width == 0.0 || placed.screen.height == 0.0;
    query.zero_size.is_none_or(|zero| zero == is_zero)
}

fn matches_text(text: Option<&ViewText>, query: &FindQuery) -> bool {
    if let Some(wanted) = &query.text {
        let found = text.is_some_and(|t| {
            [&t.text, &t.placeholder]
                .into_iter()
                .flatten()
                .any(|value| contains(value, wanted))
        });
        if !found {
            return false;
        }
    }
    if let Some(wanted) = &query.accessibility {
        let found = text.is_some_and(|t| {
            [&t.identifier, &t.label]
                .into_iter()
                .flatten()
                .any(|value| contains(value, wanted))
        });
        if !found {
            return false;
        }
    }
    true
}

async fn foreground_bundle(
    executor: &Executor<'_>,
    device: &DeviceDescriptor,
) -> Result<Option<String>, ToolFailure> {
    executor.before_input(&device.id).await?;
    let Ok(session) = executor.host.registry.session(&device.id).await else {
        return Ok(None);
    };
    executor.before_input(&device.id).await?;
    Ok(session
        .foreground_app()
        .await
        .ok()
        .flatten()
        .map(|app| app.bundle_id))
}

fn same_bundle(app: &LookinApp, bundle_id: &str) -> bool {
    app.bundle_id
        .as_deref()
        .is_some_and(|id| id.eq_ignore_ascii_case(bundle_id))
}

fn list(apps: &[LookinApp]) -> String {
    apps.iter()
        .map(|a| a.display_name())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The app a call is about: the one named, else the foreground app, else the only one.
async fn select_app(
    executor: &Executor<'_>,
    device: &DeviceDescriptor,
    apps: Vec<LookinApp>,
    wanted: Option<&str>,
) -> Result<LookinApp, ToolFailure> {
    let app = if let Some(bundle_id) = wanted {
        let Some(app) = apps.iter().find(|a| same_bundle(a, bundle_id)) else {
            return Err(ToolFailure::Failed(if apps.is_empty() {
                format!(
                    "{bundle_id} is not exposing LookinServer on {}. {SETUP}",
                    device.name
                )
            } else {
                format!(
                    "{bundle_id} is not exposing LookinServer on {}. These apps are: {}.",
                    device.name,
                    list(&apps)
                )
            }));
        };
        app.clone()
    } else {
        match apps.len() {
            0 => {
                return Err(ToolFailure::Failed(format!(
                    "No app on {} is exposing LookinServer. {SETUP}",
                    device.name
                )));
            }
            1 => apps[0].clone(),
            _ => {
                let foreground = foreground_bundle(executor, device).await?;
                let active: Vec<&LookinApp> = apps.iter().filter(|a| !a.in_background).collect();
                match foreground
                    .as_deref()
                    .and_then(|id| apps.iter().find(|a| same_bundle(a, id)))
                {
                    Some(app) => app.clone(),
                    None if active.len() == 1 => active[0].clone(),
                    None => {
                        return Err(ToolFailure::Failed(format!(
                            "Several apps on {} expose LookinServer: {}. Pass bundle_id to choose one.",
                            device.name,
                            list(&apps)
                        )));
                    }
                }
            }
        }
    };
    if !app.supported {
        return Err(ToolFailure::Failed(format!(
            "{} runs LookinServer {} (protocol {}), which Tether cannot talk to. Use LookinServer 1.2.x in the app.",
            app.display_name(),
            app.server_version
                .as_deref()
                .unwrap_or("of an unknown version"),
            app.protocol_version
        )));
    }
    if app.in_background {
        return Err(ToolFailure::Failed(format!(
            "{} is in the background, and LookinServer answers only while the app is active. Bring it to the foreground and try again.",
            app.display_name()
        )));
    }
    Ok(app)
}

fn status(
    foreground: Option<String>,
    device: &DeviceDescriptor,
    apps: &[LookinApp],
    json_output: bool,
) -> ToolOutput {
    if json_output {
        let list: Vec<Value> = apps
            .iter()
            .map(|app| {
                json!({
                    "name": app.name,
                    "bundleId": app.bundle_id,
                    "displayName": app.display_name(),
                    "serverVersion": app.server_version,
                    "protocolVersion": app.protocol_version,
                    "supported": app.supported,
                    "inBackground": app.in_background,
                    "foreground": foreground.as_deref().is_some_and(|id| same_bundle(app, id)),
                    "screen": match (app.screen_width, app.screen_height) {
                        (Some(width), Some(height)) => json!({"width": width, "height": height}),
                        _ => Value::Null,
                    },
                })
            })
            .collect();
        let summary = if apps.is_empty() {
            "No app exposes LookinServer".to_owned()
        } else {
            format!("{} apps expose LookinServer", apps.len())
        };
        return ToolOutput::text(
            json!({
                "device": device.name,
                "foreground": foreground,
                "apps": list,
                "setup": SETUP,
            })
            .to_string(),
        )
        .with_summary(summary);
    }
    if apps.is_empty() {
        return ToolOutput::text(format!(
            "No app on {} is exposing LookinServer. {SETUP}",
            device.name
        ))
        .with_summary("No app exposes LookinServer");
    }
    let mut lines = vec![format!(
        "{} {} on {} {} LookinServer:",
        apps.len(),
        if apps.len() == 1 { "app" } else { "apps" },
        device.name,
        if apps.len() == 1 { "exposes" } else { "expose" }
    )];
    for app in apps {
        let mut notes = vec![format!(
            "LookinServer {}",
            app.server_version.as_deref().unwrap_or("(version unknown)")
        )];
        if foreground.as_deref().is_some_and(|id| same_bundle(app, id)) {
            notes.push("foreground".into());
        }
        if app.in_background {
            notes.push("in the background: bring it to the front to inspect it".into());
        }
        if !app.supported {
            notes.push(format!(
                "protocol {} is not supported; use LookinServer 1.2.x",
                app.protocol_version
            ));
        }
        if let (Some(width), Some(height)) = (app.screen_width, app.screen_height) {
            notes.push(format!(
                "screen {}",
                format::size(crate::model::Size::new(width, height))
            ));
        }
        lines.push(format!("- {}: {}", app.display_name(), notes.join(", ")));
    }
    ToolOutput::text(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, json};

    pub fn node(parent: Option<u32>, view: u64, class: &str, frame: Rect) -> LookinNode {
        LookinNode {
            parent,
            view_oid: Some(view),
            layer_oid: view + 1,
            class_name: class.into(),
            class_chain: vec![class.into(), "UIView".into(), "NSObject".into()],
            frame,
            bounds: Rect::new(0.0, 0.0, frame.width, frame.height),
            hidden: false,
            alpha: 1.0,
            is_key_window: false,
            view_controller: None,
            ivar_names: vec![],
            special_trace: None,
            custom_title: None,
            background_alpha: None,
            can_capture_image: true,
        }
    }

    fn parse(tool: Tool, value: Value) -> Result<LookinCall, ToolFailure> {
        let map: Map<String, Value> = value.as_object().unwrap().clone();
        LookinCall::parse(tool, &Args::new(tool.name(), &map))
    }

    #[test]
    fn places_nodes_in_screen_points() {
        let mut nodes = vec![
            node(None, 1, "UIWindow", Rect::new(0.0, 0.0, 400.0, 800.0)),
            node(
                Some(0),
                10,
                "UIScrollView",
                Rect::new(0.0, 100.0, 400.0, 600.0),
            ),
            node(Some(1), 20, "UILabel", Rect::new(16.0, 300.0, 200.0, 20.0)),
            node(Some(0), 30, "UIView", Rect::new(5.0, 5.0, 0.0, 10.0)),
        ];
        nodes[1].bounds = Rect::new(0.0, 250.0, 400.0, 600.0);
        nodes[1].hidden = true;
        let placed = place(&nodes);
        assert_eq!(placed[2].screen, Rect::new(16.0, 150.0, 200.0, 20.0));
        assert_eq!(
            placed.iter().map(|p| p.depth).collect::<Vec<_>>(),
            [0, 1, 2, 1]
        );
        assert!(placed[2].hidden && !placed[3].hidden);
        assert_eq!(subtree(&placed, placed[1]).len(), 2);
        assert_eq!(subtree(&placed, placed[3]).len(), 1);
        assert_eq!(find(&placed, 21).map(|p| p.index), Some(2));
        assert!(line(&placed[3], None).ends_with("zero-size"));
        assert!(line(&placed[2], None).contains("hidden-by-parent"));
    }

    #[test]
    fn parses_ids_and_values() {
        let call = parse(Tool::LookinViewAttributes, json!({"id": "#42"})).unwrap();
        assert_eq!(
            call,
            LookinCall::Attributes {
                app: None,
                id: 42,
                json: false
            }
        );
        let json_call = parse(
            Tool::LookinViewAttributes,
            json!({"id": 42, "format": "json"}),
        )
        .unwrap();
        assert!(matches!(
            json_call,
            LookinCall::Attributes { json: true, .. }
        ));
        assert!(parse(Tool::LookinStatus, json!({"format": "xml"})).is_err());
        assert_eq!(
            parse(Tool::LookinViewImage, json!({"ids": ["#3", 3, "4"]})).unwrap(),
            LookinCall::Image {
                app: None,
                id: None,
                ids: vec![3, 4],
                include_subviews: true,
                json: false
            }
        );
        assert!(parse(Tool::LookinViewAttributes, json!({"id": "abc"})).is_err());
        assert!(parse(Tool::LookinViewAttributes, json!({})).is_err());

        let modify = |attribute: &str, value: Value| {
            parse(
                Tool::LookinModifyView,
                json!({"id": 7, "attribute": attribute, "value": value}),
            )
            .map(|c| match c {
                LookinCall::Modify {
                    value, attribute, ..
                } => (attribute.name, value),
                _ => unreachable!(),
            })
        };
        assert_eq!(
            modify("hidden", json!("yes")).unwrap().1,
            LookinValue::Bool(true)
        );
        assert_eq!(
            modify("opacity", json!(0.5)).unwrap(),
            ("alpha", LookinValue::Number(0.5))
        );
        assert_eq!(
            modify("text", json!("Hi")).unwrap().1,
            LookinValue::Text("Hi".into())
        );
        assert_eq!(
            modify("background_color", json!("#FF000080")).unwrap().1,
            LookinValue::Color {
                red: 1.0,
                green: 0.0,
                blue: 0.0,
                alpha: 128.0 / 255.0
            }
        );
        assert_eq!(
            modify("frame", json!([1, 2, 3, 4])).unwrap().1,
            LookinValue::Rect(Rect::new(1.0, 2.0, 3.0, 4.0))
        );
        assert_eq!(
            modify("content_offset", json!({"x": 0, "y": 120}))
                .unwrap()
                .1,
            LookinValue::Point { x: 0.0, y: 120.0 }
        );
        assert!(modify("tag", json!(1.5)).is_err());
        assert!(modify("background_color", json!("red")).is_err());
        let unknown = modify("transform", json!(1)).unwrap_err().to_string();
        assert!(unknown.contains("hidden, alpha, frame"), "{unknown}");
    }

    #[test]
    fn find_needs_a_filter() {
        assert!(parse(Tool::LookinFindViews, json!({})).is_err());
        assert!(parse(Tool::LookinFindViews, json!({"zero_size": true})).is_ok());
    }

    #[test]
    fn leaves_out_back_pointers_from_ivar_names() {
        let names: Vec<String> = [
            "ViewController._titleLabel",
            "UILabel : UIView._layer",
            "UITransitionView : UIView._window",
            "UINavigationController : UIViewController._windowOfRootViewController",
        ]
        .map(String::from)
        .into();
        assert_eq!(ivar_names(&names), "ViewController._titleLabel");
        let many: Vec<String> = (1..=5).map(|i| format!("Host._view{i}")).collect();
        assert_eq!(ivar_names(&many), "Host._view1,Host._view2,Host._view3,+2");
        assert_eq!(
            describe(&LookinValue::Description(r#"["UILabel", "UIView"]"#.into())),
            r#"["UILabel", "UIView"]"#
        );
    }

    #[test]
    fn describes_values() {
        assert_eq!(describe(&LookinValue::Number(0.5)), "0.5");
        assert_eq!(describe(&LookinValue::Number(17.0)), "17");
        assert_eq!(
            describe(&LookinValue::Color {
                red: 0.0,
                green: 0.5,
                blue: 1.0,
                alpha: 1.0
            }),
            "#0080FF"
        );
        assert_eq!(
            describe(&LookinValue::Rect(Rect::new(0.0, 1.5, 10.0, 20.0))),
            "{x 0, y 1.5, width 10, height 20}"
        );
    }

    #[test]
    fn every_settable_name_is_unique() {
        let mut names = settable_names();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), SETTABLE.len());
        for settable in &SETTABLE {
            assert!(settable.setter.starts_with("set") && settable.setter.ends_with(':'));
            assert_eq!(settable_named(settable.name), Some(settable));
        }
    }
}
