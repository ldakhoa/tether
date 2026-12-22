//! Reads `docs/fleet-api.md` and checks JSON values against the field tables in it.
//!
//! The guide is the contract. Its layout, which this file parses:
//!
//! - `### \`METHOD /path\`` starts a route (add a second code span for the `action` of
//!   `POST /api/account`). `### Shape \`Name\`` starts a reusable object shape.
//! - `**Callers:** admin, developer` lists every caller who may use the route (names as in
//!   the guide's "How to call"; `members` and `anyone` stand for groups).
//! - A bold label on its own line says what the next table is: `**Status**`, `**Query**`,
//!   `**Body**`, `**Parts**`, `**Reply `200`**` (JSON) and `**Fields**` for shapes. A reply that is
//!   a file is only a label, `**Reply `200` (`image/png`)**`, with no table. Such a label
//!   after the JSON table of the same status says the route can answer that file instead.
//! - Field tables have the columns `Field | Type | Meaning`; a type is a `|`-separated list
//!   (written `\|` inside a table) of `string`, `integer`, `number`, `boolean`, `object`,
//!   `array`, `null`, `any` (anything, not looked into), `map` (an object with free keys), a
//!   shape name, a quoted word such as `"ios"`, or `[type]` (an array of that type). A trailing
//!   `?` marks a field the reply may leave out. Nested fields are named `parent.child` and
//!   `list[].child`. A reply that is one shape has the single row `.`; a reply that is a list
//!   has rows named `[]` and `[].child`. Query and form tables use `string`, `integer`,
//!   `boolean`, `file` and quoted words only, and the test checks the values it sends.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

#[derive(Debug, Clone)]
pub struct Row {
    pub name: String,
    pub ty: String,
    pub meaning: String,
}

#[derive(Debug, Clone)]
pub enum Reply {
    Json(Vec<Row>),
    Raw(Vec<String>),
}

#[derive(Debug, Default, Clone)]
pub struct Section {
    pub id: String,
    pub callers: Option<Vec<String>>,
    pub status: BTreeMap<u16, String>,
    pub query: Vec<Row>,
    pub body: Vec<Row>,
    pub parts: Vec<Row>,
    pub fields: Vec<Row>,
    pub replies: BTreeMap<u16, Reply>,
    /// Content types a status answers besides the JSON of its table.
    pub also: BTreeMap<u16, Vec<String>>,
}

#[derive(Debug, Default)]
pub struct Guide {
    pub routes: BTreeMap<String, Section>,
    pub shapes: BTreeMap<String, Section>,
    /// The table of refusals: who is not on a Callers line, and the status for each family of
    /// routes.
    pub refusals: Vec<(String, Vec<u16>)>,
}

fn cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    let mut out = vec![String::new()];
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'|') {
            chars.next();
            out.last_mut().unwrap().push('|');
        } else if c == '|' {
            out.push(String::new());
        } else {
            out.last_mut().unwrap().push(c);
        }
    }
    out.into_iter()
        .map(|c| c.trim().trim_matches('`').trim().to_owned())
        .collect()
}

fn spans(line: &str) -> Vec<String> {
    line.split('`')
        .enumerate()
        .filter(|(i, _)| i % 2 == 1)
        .map(|(_, s)| s.to_owned())
        .collect()
}

impl Guide {
    pub fn parse(text: &str) -> Self {
        let mut guide = Guide::default();
        let mut current: Option<(String, bool, Section)> = None;
        let mut label: Option<String> = None;
        let flush = |guide: &mut Guide, current: &mut Option<(String, bool, Section)>| {
            if let Some((id, shape, section)) = current.take() {
                let map = if shape {
                    &mut guide.shapes
                } else {
                    &mut guide.routes
                };
                assert!(
                    map.insert(id.clone(), section).is_none(),
                    "the guide describes {id} twice"
                );
            }
        };
        let mut lines = text.lines().peekable();
        let mut in_code = false;
        while let Some(line) = lines.next() {
            if line.starts_with("```") {
                in_code = !in_code;
                continue;
            }
            if in_code {
                continue;
            }
            if line.starts_with('#') {
                label = None;
                flush(&mut guide, &mut current);
                if let Some(heading) = line.strip_prefix("### ") {
                    let found = spans(heading);
                    if let Some(rest) = heading.strip_prefix("Shape ") {
                        let name = spans(rest).remove(0);
                        let section = Section {
                            id: name.clone(),
                            ..Section::default()
                        };
                        current = Some((name, true, section));
                    } else if let Some(first) = found.first()
                        && first.split_once(' ').is_some_and(|(method, path)| {
                            method.chars().all(|c| c.is_ascii_uppercase()) && path.starts_with('/')
                        })
                    {
                        let id = match found.get(1) {
                            Some(action) => format!("{first} action={action}"),
                            None => first.clone(),
                        };
                        let section = Section {
                            id: id.clone(),
                            ..Section::default()
                        };
                        current = Some((id, false, section));
                    }
                }
                continue;
            }
            if current.is_none() && line.starts_with("| Caller not listed") {
                lines.next(); // The separator.
                while let Some(next) = lines.peek() {
                    if !next.trim().starts_with('|') {
                        break;
                    }
                    let row = cells(next);
                    let statuses = row[1..]
                        .iter()
                        .map(|c| {
                            c.parse::<u16>()
                                .unwrap_or_else(|_| panic!("a refusal needs a status: {row:?}"))
                        })
                        .collect();
                    guide.refusals.push((row[0].clone(), statuses));
                    lines.next();
                }
                continue;
            }
            let Some((_, _, section)) = current.as_mut() else {
                continue;
            };
            let trimmed = line.trim();
            if let Some(list) = trimmed.strip_prefix("**Callers:**") {
                section.callers = Some(
                    list.trim()
                        .trim_end_matches('.')
                        .split(',')
                        .map(|c| c.trim().trim_matches('`').to_owned())
                        .collect(),
                );
                continue;
            }
            if trimmed.starts_with("**") && trimmed.ends_with("**") && !trimmed.contains('|') {
                let text = trimmed.trim_matches('*').to_owned();
                let found = spans(&text);
                if text.starts_with("Reply") && found.len() > 1 {
                    // A reply that is a file needs no table. After the table of the same
                    // status, it is another form of that reply.
                    let status = found[0].parse().unwrap();
                    let kinds = found[1..].to_vec();
                    if matches!(section.replies.get(&status), Some(Reply::Json(_))) {
                        section.also.insert(status, kinds);
                    } else {
                        section.replies.insert(status, Reply::Raw(kinds));
                    }
                    label = None;
                } else {
                    label = Some(text);
                }
                continue;
            }
            if !trimmed.starts_with('|') {
                continue;
            }
            // A table: header, separator, then rows.
            let mut table = vec![cells(trimmed)];
            while let Some(next) = lines.peek() {
                if !next.trim().starts_with('|') {
                    break;
                }
                table.push(cells(next));
                lines.next();
            }
            let rows: Vec<Vec<String>> = table.into_iter().skip(2).collect();
            let name = label
                .take()
                .unwrap_or_else(|| panic!("a table in {} has no bold label", section.id));
            let fields = |rows: &[Vec<String>]| -> Vec<Row> {
                rows.iter()
                    .map(|r| {
                        assert!(
                            r.len() >= 3,
                            "a row in {} ({name}) needs three columns: {r:?}",
                            section.id
                        );
                        Row {
                            name: r[0].clone(),
                            ty: r[1].clone(),
                            meaning: r[2].clone(),
                        }
                    })
                    .collect()
            };
            match name.split(' ').next().unwrap() {
                "Status" => {
                    for r in &rows {
                        section.status.insert(r[0].parse().unwrap(), r[1].clone());
                    }
                }
                "Query" => section.query = fields(&rows),
                "Body" => section.body = fields(&rows),
                "Parts" => section.parts = fields(&rows),
                "Fields" => section.fields = fields(&rows),
                "Reply" => {
                    let found = spans(&name);
                    section
                        .replies
                        .insert(found[0].parse().unwrap(), Reply::Json(fields(&rows)));
                }
                other => panic!("{}: unknown table label {other}", section.id),
            }
        }
        flush(&mut guide, &mut current);
        guide
    }
}

// MARK: Types

#[derive(Debug, Clone, PartialEq)]
enum Alt {
    Prim(String),
    Shape(String),
    List(Box<Alt>),
    /// A string that must be exactly this, written in quotes.
    Literal(String),
}

const PRIMITIVES: [&str; 9] = [
    "string", "integer", "number", "boolean", "object", "array", "null", "any", "map",
];

fn parse_type(text: &str) -> (Vec<Alt>, bool) {
    let (text, optional) = match text.strip_suffix('?') {
        Some(rest) => (rest, true),
        None => (text, false),
    };
    fn alt(text: &str) -> Alt {
        let text = text.trim();
        if let Some(inner) = text.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
            return Alt::List(Box::new(alt(inner)));
        }
        if let Some(inner) = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
            return Alt::Literal(inner.to_owned());
        }
        if PRIMITIVES.contains(&text) {
            Alt::Prim(text.to_owned())
        } else {
            assert!(
                text.chars().next().is_some_and(|c| c.is_ascii_uppercase()),
                "unknown type {text:?}"
            );
            Alt::Shape(text.to_owned())
        }
    }
    (text.split('|').map(alt).collect(), optional)
}

#[derive(Debug, Default, Clone)]
struct Node {
    ty: Vec<Alt>,
    optional: bool,
    children: BTreeMap<String, Node>,
    element: Option<Box<Node>>,
    declared: bool,
}

fn tree(rows: &[Row]) -> BTreeMap<String, Node> {
    let mut root = Node::default();
    for row in rows {
        let mut node = &mut root;
        for segment in row.name.split('.') {
            let (key, listed) = match segment.strip_suffix("[]") {
                Some(key) => (key, true),
                None => (segment, false),
            };
            node = node.children.entry(key.to_owned()).or_default();
            if listed {
                node = node.element.get_or_insert_with(Default::default);
            }
        }
        // `list[].x` makes `list` and its element; the row for `list` itself comes separately.
        let (ty, optional) = parse_type(&row.ty);
        node.ty = ty;
        node.optional = optional;
        node.declared = true;
    }
    root.children
}

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn accepts(alt: &Alt, value: &Value) -> bool {
    match alt {
        Alt::Prim(p) => match p.as_str() {
            "any" => true,
            "map" => value.is_object(),
            "number" => value.is_number(),
            p => p == kind(value),
        },
        Alt::Shape(_) => value.is_object(),
        Alt::List(_) => value.is_array(),
        Alt::Literal(text) => value.as_str() == Some(text.as_str()),
    }
}

/// Whether text sent in a query or a form field fits the type column of its row: `string`,
/// `integer`, `boolean`, `file`, or one or more quoted words.
pub fn fits(ty: &str, value: &str) -> bool {
    ty.trim_end_matches('?')
        .split('|')
        .any(|alt| match alt.trim() {
            "string" | "file" => true,
            "integer" => value.parse::<i64>().is_ok(),
            "boolean" => value == "true" || value == "false",
            quoted => quoted
                .strip_prefix('"')
                .and_then(|t| t.strip_suffix('"'))
                .is_some_and(|word| word == value),
        })
}

/// Whether a type column in a query or form table is one `fits` understands.
pub fn simple_type(ty: &str) -> bool {
    ty.trim_end_matches('?').split('|').all(|alt| {
        matches!(alt.trim(), "string" | "integer" | "boolean" | "file")
            || (alt.trim().len() > 2 && alt.trim().starts_with('"') && alt.trim().ends_with('"'))
    })
}

/// Checks values and remembers which documented fields were seen.
pub struct Checker<'a> {
    shapes: BTreeMap<&'a str, BTreeMap<String, Node>>,
    pub seen: BTreeSet<String>,
    pub errors: Vec<String>,
}

impl<'a> Checker<'a> {
    pub fn new(guide: &'a Guide) -> Self {
        Self {
            shapes: guide
                .shapes
                .iter()
                .map(|(name, shape)| (name.as_str(), tree(&shape.fields)))
                .collect(),
            seen: BTreeSet::new(),
            errors: Vec::new(),
        }
    }

    /// Checks `value`, a JSON object, against `rows` and notes the fields seen under `scope`.
    /// `require` makes absent non-optional fields an error (replies; requests do not).
    pub fn object(&mut self, scope: &str, rows: &[Row], value: &Value, require: bool) {
        if let [row] = rows
            && row.name == "."
        {
            // The whole reply is one shape (or type).
            let (ty, _) = parse_type(&row.ty);
            let top = Node {
                ty,
                declared: true,
                ..Node::default()
            };
            self.node(scope, &top, value, ".", require);
            return;
        }
        let nodes = tree(rows);
        if value.is_array() {
            // A reply that is a list: its rows are named `[]` and `[].field`.
            let top = Node {
                ty: vec![Alt::Prim("array".into())],
                element: nodes.get("").and_then(|n| n.element.clone()),
                declared: true,
                ..Node::default()
            };
            self.node(scope, &top, value, "", require);
        } else {
            self.members(scope, &nodes, value, "", require);
        }
    }

    fn members(
        &mut self,
        scope: &str,
        nodes: &BTreeMap<String, Node>,
        value: &Value,
        prefix: &str,
        require: bool,
    ) {
        let Some(object) = value.as_object() else {
            self.errors
                .push(format!("{scope}: {prefix:?} should be an object"));
            return;
        };
        for (key, member) in object {
            let path = format!("{prefix}{key}");
            match nodes.get(key) {
                None => self
                    .errors
                    .push(format!("{scope}: the guide does not document `{path}`")),
                Some(node) => self.node(scope, node, member, &path, require),
            }
        }
        if require {
            for (key, node) in nodes {
                if node.declared && !node.optional && !object.contains_key(key) {
                    self.errors.push(format!(
                        "{scope}: `{prefix}{key}` is missing from a reply, so the guide must mark it optional"
                    ));
                }
            }
        }
    }

    fn node(&mut self, scope: &str, node: &Node, value: &Value, path: &str, require: bool) {
        let Some(alt) = node.ty.iter().find(|a| accepts(a, value)) else {
            self.errors.push(format!(
                "{scope}: `{path}` is {} but the guide says {:?}",
                kind(value),
                node.ty
            ));
            return;
        };
        self.seen.insert(format!("{scope}\u{0}{path}"));
        self.alternative(scope, node, alt, value, path, require);
    }

    fn alternative(
        &mut self,
        scope: &str,
        node: &Node,
        alt: &Alt,
        value: &Value,
        path: &str,
        require: bool,
    ) {
        match alt {
            Alt::Prim(p) if p == "object" => {
                if !node.children.is_empty() {
                    self.members(scope, &node.children, value, &format!("{path}."), require);
                } else if value.as_object().is_some_and(|o| !o.is_empty()) {
                    self.undocumented(scope, path);
                }
            }
            Alt::Prim(p) if p == "array" => {
                if let Some(element) = &node.element {
                    for item in value.as_array().unwrap() {
                        let at = format!("{path}[]");
                        if element.declared {
                            self.node(scope, element, item, &at, require);
                        } else if item.is_object() {
                            self.seen.insert(format!("{scope}\u{0}{at}"));
                            self.members(
                                scope,
                                &element.children,
                                item,
                                &format!("{at}."),
                                require,
                            );
                        } else {
                            self.errors
                                .push(format!("{scope}: items of `{path}` should be objects"));
                        }
                    }
                } else if value.as_array().unwrap().iter().any(Value::is_object) {
                    self.undocumented(scope, path);
                }
            }
            Alt::Shape(name) => {
                let Some(shape) = self.shapes.get(name.as_str()) else {
                    self.errors
                        .push(format!("{scope}: `{path}` names the unknown shape {name}"));
                    return;
                };
                // Borrow the shape's tree without holding `self`.
                let shape = shape.clone();
                self.members(&format!("shape {name}"), &shape, value, "", require);
            }
            Alt::List(inner) => {
                for (i, item) in value.as_array().unwrap().iter().enumerate() {
                    if !accepts(inner, item) {
                        self.errors.push(format!(
                            "{scope}: `{path}[{i}]` is {} but the guide says {inner:?}",
                            kind(item)
                        ));
                        continue;
                    }
                    match (inner.as_ref(), &node.element) {
                        // `[object]` with rows for `path[].field`.
                        (Alt::Prim(p), Some(element)) if p == "object" => {
                            let at = format!("{path}[]");
                            self.seen.insert(format!("{scope}\u{0}{at}"));
                            self.members(
                                scope,
                                &element.children,
                                item,
                                &format!("{at}."),
                                require,
                            );
                        }
                        _ => self.alternative(scope, node, inner, item, path, require),
                    }
                }
            }
            _ => {}
        }
    }

    fn undocumented(&mut self, scope: &str, path: &str) {
        self.errors.push(format!(
            "{scope}: `{path}` has fields the guide does not list (add rows for them, or type it `map`)"
        ));
    }

    /// Every documented path of `rows` that was not seen under `scope`.
    pub fn unseen(&self, scope: &str, rows: &[Row]) -> Vec<String> {
        let mut paths = BTreeSet::new();
        for row in rows {
            paths.insert(row.name.clone());
        }
        paths
            .into_iter()
            .filter(|p| !self.seen.contains(&format!("{scope}\u{0}{p}")))
            .collect()
    }
}

/// A type column for a set of values seen at one place: a union such as `string|null`.
pub fn infer(values: &[&Value]) -> String {
    let kinds: BTreeSet<&str> = values.iter().map(|v| kind(v)).collect();
    let mut kinds: Vec<&str> = kinds.into_iter().collect();
    if kinds.contains(&"number") {
        kinds.retain(|k| *k != "integer");
    }
    kinds.join("|")
}
