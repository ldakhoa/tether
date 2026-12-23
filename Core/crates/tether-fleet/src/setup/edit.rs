//! Changes one server's entry in a client's configuration file and leaves every other byte as it
//! was: other entries, comments, unknown fields, the order and the indentation.
//!
//! Two formats: JSON, also with comments and trailing commas as some clients accept, and TOML.
//! Every change is checked by reading the new text again: apart from the entry it must say what
//! the old text said, or the change is refused.

use serde_json::{Map, Value};

/// The deepest JSON read.
const DEPTH: usize = 128;

/// Why a file is left alone, without its path.
pub type Refusal = String;

// MARK: JSON

struct Node {
    start: usize,
    end: usize,
    kind: Kind,
}

enum Kind {
    Object(Vec<Member>),
    Array(Vec<Node>),
    Scalar,
}

struct Member {
    key: String,
    key_start: usize,
    value: Node,
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn broken(&self) -> Refusal {
        let line = 1 + self.text.as_bytes()[..self.at.min(self.text.len())]
            .iter()
            .filter(|byte| **byte == b'\n')
            .count();
        format!("is not valid JSON (line {line})")
    }

    /// Past white space and comments.
    fn skip(&mut self) -> Result<(), Refusal> {
        loop {
            let rest = &self.text[self.at..];
            if rest.starts_with([' ', '\t', '\r', '\n']) {
                self.at += 1;
            } else if rest.starts_with("//") {
                self.at += rest.find('\n').unwrap_or(rest.len());
            } else if let Some(comment) = rest.strip_prefix("/*") {
                self.at += comment.find("*/").ok_or_else(|| self.broken())? + 4;
            } else {
                return Ok(());
            }
        }
    }

    fn take(&mut self, byte: u8) -> bool {
        let found = self.peek() == Some(byte);
        self.at += usize::from(found);
        found
    }

    fn string(&mut self) -> Result<String, Refusal> {
        let start = self.at;
        if !self.take(b'"') {
            return Err(self.broken());
        }
        loop {
            match self.peek() {
                None => return Err(self.broken()),
                Some(b'"') => break,
                Some(b'\\') => self.at += 2,
                Some(_) => self.at += 1,
            }
        }
        self.at += 1;
        let quoted = self.text.get(start..self.at).ok_or_else(|| self.broken())?;
        serde_json::from_str(quoted).map_err(|_| self.broken())
    }

    fn value(&mut self, depth: usize) -> Result<Node, Refusal> {
        if depth > DEPTH {
            return Err(self.broken());
        }
        self.skip()?;
        let start = self.at;
        let kind = match self.peek() {
            Some(b'{') => {
                self.at += 1;
                let mut members = Vec::new();
                loop {
                    self.skip()?;
                    if self.take(b'}') {
                        break;
                    }
                    let key_start = self.at;
                    let key = self.string()?;
                    self.skip()?;
                    if !self.take(b':') {
                        return Err(self.broken());
                    }
                    let value = self.value(depth + 1)?;
                    members.push(Member {
                        key,
                        key_start,
                        value,
                    });
                    self.skip()?;
                    if !self.take(b',') {
                        if !self.take(b'}') {
                            return Err(self.broken());
                        }
                        break;
                    }
                }
                Kind::Object(members)
            }
            Some(b'[') => {
                self.at += 1;
                let mut items = Vec::new();
                loop {
                    self.skip()?;
                    if self.take(b']') {
                        break;
                    }
                    items.push(self.value(depth + 1)?);
                    self.skip()?;
                    if !self.take(b',') {
                        if !self.take(b']') {
                            return Err(self.broken());
                        }
                        break;
                    }
                }
                Kind::Array(items)
            }
            Some(b'"') => {
                self.string()?;
                Kind::Scalar
            }
            _ => {
                while self
                    .peek()
                    .is_some_and(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte))
                {
                    self.at += 1;
                }
                serde_json::from_str::<Value>(&self.text[start..self.at])
                    .map_err(|_| self.broken())?;
                Kind::Scalar
            }
        };
        Ok(Node {
            start,
            end: self.at,
            kind,
        })
    }
}

fn document(text: &str) -> Result<Node, Refusal> {
    let mut reader = Reader { text, at: 0 };
    let root = reader.value(0)?;
    reader.skip()?;
    if reader.at != text.len() {
        return Err(reader.broken());
    }
    if !matches!(root.kind, Kind::Object(_)) {
        return Err("does not hold a JSON object".into());
    }
    Ok(root)
}

fn value_of(text: &str, node: &Node) -> Value {
    match &node.kind {
        Kind::Object(members) => Value::Object(
            members
                .iter()
                .map(|member| (member.key.clone(), value_of(text, &member.value)))
                .collect(),
        ),
        Kind::Array(items) => Value::Array(items.iter().map(|item| value_of(text, item)).collect()),
        // The reader read it once, so it reads again.
        Kind::Scalar => serde_json::from_str(&text[node.start..node.end]).unwrap_or_default(),
    }
}

/// The member `key` of an object, refused when the file has it twice.
fn member<'a>(node: &'a Node, key: &str) -> Result<Option<(usize, &'a Member)>, Refusal> {
    let Kind::Object(members) = &node.kind else {
        return Ok(None);
    };
    let mut found = members
        .iter()
        .enumerate()
        .filter(|(_, member)| member.key == key);
    let first = found.next();
    if found.next().is_some() {
        return Err(format!("has the key {key} twice"));
    }
    Ok(first)
}

/// The object `path` leads to, or `None` when a step of it is not there.
fn object_at<'a>(root: &'a Node, path: &[&str]) -> Result<Option<&'a Node>, Refusal> {
    let mut node = root;
    for key in path {
        let Some((_, found)) = member(node, key)? else {
            return Ok(None);
        };
        if !matches!(found.value.kind, Kind::Object(_)) {
            return Err(format!("has something other than an object at {key}"));
        }
        node = &found.value;
    }
    Ok(Some(node))
}

/// The white space that starts the line `at` is on.
fn indent_at(text: &str, at: usize) -> &str {
    let start = text[..at].rfind('\n').map_or(0, |found| found + 1);
    let line = &text[start..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// Where the line `at` is on ends, when nothing but space and a comment follows `at` on it.
fn line_end(text: &str, at: usize) -> usize {
    let rest = &text[at..];
    let end = rest.find('\n').unwrap_or(rest.len());
    let tail = rest[..end].trim();
    if tail.is_empty() || tail.starts_with("//") || (tail.starts_with("/*") && tail.ends_with("*/"))
    {
        at + rest[..end].trim_end_matches('\r').len()
    } else {
        at
    }
}

fn rendered(value: &Value, indent: &str) -> String {
    let text = serde_json::to_string_pretty(value).unwrap_or_default();
    text.replace('\n', &format!("\n{indent}"))
}

/// Sets `key` of the object at `path`, which must exist.
fn json_set(text: &str, path: &[&str], key: &str, value: &Value) -> Result<String, Refusal> {
    let root = document(text)?;
    let object = object_at(&root, path)?.ok_or("changed while it was read")?;
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut new = text.to_owned();
    if let Some((_, found)) = member(object, key)? {
        if value_of(text, &found.value) != *value {
            let indent = indent_at(text, found.key_start);
            let value = rendered(value, indent).replace('\n', newline);
            new.replace_range(found.value.start..found.value.end, &value);
        }
        return Ok(new);
    }
    let Kind::Object(members) = &object.kind else {
        return Err("changed while it was read".into());
    };
    let outer = indent_at(text, object.start);
    let indent = match members.first() {
        Some(first)
            if text[..first.key_start]
                .trim_end_matches([' ', '\t'])
                .ends_with('\n') =>
        {
            indent_at(text, first.key_start).to_owned()
        }
        _ => format!("{outer}  "),
    };
    let added = format!(
        "\n{indent}{}: {}",
        Value::from(key),
        rendered(value, &indent)
    )
    .replace('\n', newline);
    match members.last() {
        Some(last) => {
            let mut reader = Reader {
                text,
                at: last.value.end,
            };
            reader.skip()?;
            // After a trailing comma nothing more is needed before the new member.
            let at = if reader.peek() == Some(b',') {
                line_end(text, reader.at + 1).max(reader.at + 1)
            } else {
                line_end(text, last.value.end)
            };
            new.insert_str(at, &added);
            if new[at + added.len()..].starts_with('}') {
                new.insert_str(at + added.len(), &format!("{newline}{outer}"));
            }
            if reader.peek() != Some(b',') {
                new.insert(last.value.end, ',');
            }
        }
        None => {
            let at = object.start + 1;
            let empty = text[at..object.end - 1].trim().is_empty();
            if empty {
                new.replace_range(at..object.end - 1, &format!("{added}{newline}{outer}"));
            } else {
                new.insert_str(at, &added);
            }
        }
    }
    Ok(new)
}

/// Takes out `key` of the object at `path`, if it is there.
fn json_remove(text: &str, path: &[&str], key: &str) -> Result<String, Refusal> {
    let root = document(text)?;
    let Some(object) = object_at(&root, path)? else {
        return Ok(text.to_owned());
    };
    let (Some((index, found)), Kind::Object(members)) = (member(object, key)?, &object.kind) else {
        return Ok(text.to_owned());
    };
    let mut new = text.to_owned();
    let mut reader = Reader {
        text,
        at: found.value.end,
    };
    reader.skip()?;
    let following = (reader.peek() == Some(b',')).then_some(reader.at);
    // The last member takes the comma before it along.
    let preceding = match (following, index.checked_sub(1)) {
        (None, Some(before)) => {
            let mut reader = Reader {
                text,
                at: members[before].value.end,
            };
            reader.skip()?;
            (reader.peek() == Some(b',')).then_some(reader.at)
        }
        _ => None,
    };
    if let Some(comma) = following {
        new.remove(comma);
    }
    let mut start = found.key_start;
    let mut end = found.value.end;
    start = new[..start].trim_end_matches([' ', '\t']).len();
    end += new[end..].len() - new[end..].trim_start_matches([' ', '\t', '\r']).len();
    let own_lines = (start == 0 || new[..start].ends_with('\n')) && new[end..].starts_with('\n');
    if own_lines {
        end += 1;
    } else {
        start = found.key_start;
        end = found.value.end;
    }
    new.replace_range(start..end, "");
    if let Some(comma) = preceding {
        new.remove(comma);
    }
    Ok(new)
}

/// The entry `section.name` of a JSON file, if it has one.
pub fn json_entry(text: &str, section: &str, name: &str) -> Result<Option<Value>, Refusal> {
    let text = body(text);
    if text.trim().is_empty() {
        return Ok(None);
    }
    let root = document(text)?;
    let Some(servers) = object_at(&root, &[section])? else {
        return Ok(None);
    };
    Ok(member(servers, name)?.map(|(_, found)| value_of(text, &found.value)))
}

fn body(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// The file with `section.name` holding `fields`; every other field of an entry that is there is
/// kept.
pub fn json_put(
    text: &str,
    section: &str,
    name: &str,
    fields: &[(&str, Value)],
) -> Result<String, Refusal> {
    let mark = &text[..text.len() - body(text).len()];
    let old = body(text);
    let mut new = if old.trim().is_empty() {
        "{}\n".to_owned()
    } else {
        old.to_owned()
    };
    let empty = Value::Object(Map::new());
    let before = value_of(&new, &document(&new)?);
    if object_at(&document(&new)?, &[section])?.is_none() {
        new = json_set(&new, &[], section, &empty)?;
    }
    let present = object_at(&document(&new)?, &[section, name])?.is_some();
    if !present {
        // Written whole, in the order given.
        new = json_set(&new, &[section], name, &empty)?;
    }
    for (key, value) in fields {
        new = json_set(&new, &[section, name], key, value)?;
    }
    let after = value_of(&new, &document(&new)?);
    same_but(&before, &after, section, name)?;
    let entry = &after[section][name];
    if fields.iter().any(|(key, value)| entry[*key] != *value) {
        return Err("could not be changed safely".into());
    }
    Ok(format!("{mark}{new}"))
}

/// The file without `section.name`.
pub fn json_take(text: &str, section: &str, name: &str) -> Result<String, Refusal> {
    let mark = &text[..text.len() - body(text).len()];
    let old = body(text);
    if old.trim().is_empty() {
        return Ok(text.to_owned());
    }
    let new = json_remove(old, &[section], name)?;
    let (before, after) = (
        value_of(old, &document(old)?),
        value_of(&new, &document(&new)?),
    );
    same_but(&before, &after, section, name)?;
    if after[section].get(name).is_some() {
        return Err("could not be changed safely".into());
    }
    Ok(format!("{mark}{new}"))
}

/// Refuses a change that touched anything but `section.name`.
fn same_but(before: &Value, after: &Value, section: &str, name: &str) -> Result<(), Refusal> {
    let without = |value: &Value| {
        let mut value = value.clone();
        if let Some(servers) = value.get_mut(section).and_then(Value::as_object_mut) {
            servers.remove(name);
        }
        if value.get(section) == Some(&Value::Object(Map::new()))
            && let Some(root) = value.as_object_mut()
        {
            root.remove(section);
        }
        value
    };
    if without(before) != without(after) {
        return Err("could not be changed safely".into());
    }
    Ok(())
}

// MARK: TOML

/// One line of TOML, or the several a value that runs on takes.
struct Statement {
    start: usize,
    end: usize,
    /// Where a comment after the value starts.
    comment: Option<usize>,
    kind: Line,
}

enum Line {
    /// A table header and its path.
    Header(Vec<String>),
    /// A key and its value.
    Key(Vec<String>),
    /// Blank, or only a comment.
    Other,
}

/// The dotted key at the start of `text`, and the rest.
fn dotted(text: &str) -> (Vec<String>, &str) {
    let mut path = Vec::new();
    let mut rest = text.trim_start();
    loop {
        let (part, after) = match rest.chars().next() {
            Some(quote @ ('"' | '\'')) => match rest[1..].find(quote) {
                Some(end) => (rest[1..=end].to_owned(), &rest[end + 2..]),
                None => return (path, rest),
            },
            _ => {
                let end = rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                    .unwrap_or(rest.len());
                (rest[..end].to_owned(), &rest[end..])
            }
        };
        path.push(part);
        rest = after.trim_start();
        match rest.strip_prefix('.') {
            Some(next) => rest = next.trim_start(),
            None => return (path, rest),
        }
    }
}

/// Splits text that is already known to be valid TOML.
fn statements(text: &str) -> Vec<Statement> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let start = at;
        let mut comment = None;
        let mut depth = 0i32;
        while at < bytes.len() {
            let rest = &bytes[at..];
            if let Some(quote) = ["\"\"\"", "'''", "\"", "'"]
                .into_iter()
                .find(|quote| rest.starts_with(quote.as_bytes()))
            {
                let escapes = quote.starts_with('"');
                at += quote.len();
                while at < bytes.len() && !bytes[at..].starts_with(quote.as_bytes()) {
                    at += 1 + usize::from(escapes && bytes[at] == b'\\');
                }
                at += quote.len();
                // A closing run of four or five quotes belongs to a multi-line string.
                while quote.len() == 3 && bytes.get(at) == quote.as_bytes().first() {
                    at += 1;
                }
                continue;
            }
            match bytes[at] {
                b'#' => {
                    if depth == 0 {
                        comment.get_or_insert(at);
                    }
                    while at < bytes.len() && bytes[at] != b'\n' {
                        at += 1;
                    }
                    continue;
                }
                b'[' | b'{' => depth += 1,
                b']' | b'}' => depth -= 1,
                b'\n' if depth <= 0 => {
                    at += 1;
                    break;
                }
                _ => (),
            }
            at += 1;
        }
        let end = at.min(bytes.len());
        let line = text[start..end].trim();
        let kind = if line.is_empty() || line.starts_with('#') {
            Line::Other
        } else if line.starts_with('[') {
            Line::Header(dotted(line.trim_start_matches('[')).0)
        } else {
            Line::Key(dotted(line).0)
        };
        found.push(Statement {
            start,
            end,
            comment,
            kind,
        });
    }
    found
}

fn toml_document(text: &str) -> Result<toml::Table, Refusal> {
    body(text).parse::<toml::Table>().map_err(|error| {
        let line = error.span().map_or(1, |span| {
            1 + body(text).as_bytes()[..span.start.min(body(text).len())]
                .iter()
                .filter(|byte| **byte == b'\n')
                .count()
        });
        format!("is not valid TOML (line {line})")
    })
}

fn json_of(value: &toml::Value) -> Value {
    match value {
        toml::Value::String(text) => text.clone().into(),
        toml::Value::Integer(number) => (*number).into(),
        toml::Value::Float(number) => (*number).into(),
        toml::Value::Boolean(flag) => (*flag).into(),
        toml::Value::Datetime(time) => time.to_string().into(),
        toml::Value::Array(items) => Value::Array(items.iter().map(json_of).collect()),
        toml::Value::Table(table) => Value::Object(
            table
                .iter()
                .map(|(key, value)| (key.clone(), json_of(value)))
                .collect(),
        ),
    }
}

fn toml_all(text: &str) -> Result<Value, Refusal> {
    Ok(json_of(&toml::Value::Table(toml_document(text)?)))
}

/// A value as TOML writes it on one line.
pub fn toml_value(value: &Value) -> String {
    match value {
        // A JSON string is a TOML basic string.
        Value::String(_) | Value::Bool(_) | Value::Number(_) | Value::Null => value.to_string(),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(toml_value).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(fields) => format!(
            "{{ {} }}",
            fields
                .iter()
                .map(|(key, value)| format!("{} = {}", toml_key(key), toml_value(value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn toml_key(key: &str) -> String {
    let bare = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if bare {
        key.to_owned()
    } else {
        Value::from(key).to_string()
    }
}

fn is_table(statement: &Statement, section: &str, name: &str) -> bool {
    matches!(&statement.kind, Line::Header(path) if path.len() == 2 && path[0] == section && path[1] == name)
}

fn is_under(statement: &Statement, section: &str, name: &str) -> bool {
    matches!(&statement.kind, Line::Header(path) if path.len() >= 2 && path[0] == section && path[1] == name)
}

const OTHERWISE: &str =
    "writes the entry as an inline table or with dotted keys; change it by hand";

/// The entry `section.name` of a TOML file, if it has one.
pub fn toml_entry(text: &str, section: &str, name: &str) -> Result<Option<Value>, Refusal> {
    Ok(toml_all(text)?
        .get(section)
        .and_then(|servers| servers.get(name))
        .cloned())
}

/// The file with the table `section.name` holding `fields`; every other key of a table that is
/// there is kept.
pub fn toml_put(
    text: &str,
    section: &str,
    name: &str,
    fields: &[(&str, Value)],
) -> Result<String, Refusal> {
    let mark = &text[..text.len() - body(text).len()];
    let old = body(text);
    let before = toml_all(old)?;
    let present = before.get(section).and_then(|s| s.get(name)).is_some();
    let newline = if old.contains("\r\n") { "\r\n" } else { "\n" };
    let mut new = old.to_owned();
    let has_table = statements(&new)
        .iter()
        .any(|statement| is_table(statement, section, name));
    if !has_table {
        if present {
            return Err(OTHERWISE.into());
        }
        if !new.is_empty() {
            if !new.ends_with('\n') {
                new.push_str(newline);
            }
            new.push_str(newline);
        }
        new.push_str(&format!("[{section}.{}]{newline}", toml_key(name)));
    }
    for (key, value) in fields {
        let lines = statements(&new);
        let header = lines
            .iter()
            .position(|statement| is_table(statement, section, name))
            .ok_or(OTHERWISE)?;
        let inside = || {
            lines[header + 1..]
                .iter()
                .take_while(|statement| !matches!(statement.kind, Line::Header(_)))
        };
        let found = inside()
            .find(|statement| matches!(&statement.kind, Line::Key(path) if path.len() == 1 && path[0] == *key));
        match found {
            Some(statement) => {
                let current = &toml_all(&new)?[section][name][*key];
                if current == value {
                    continue;
                }
                let whole = &new[statement.start..statement.end];
                let from = statement.start + whole.find('=').ok_or(OTHERWISE)? + 1;
                let to = statement.comment.unwrap_or(statement.end);
                let to = from + new[from..to].trim_end().len();
                new.replace_range(from..to, &format!(" {}", toml_value(value)));
            }
            None => {
                let after = inside()
                    .filter(|statement| matches!(statement.kind, Line::Key(_)))
                    .last()
                    .unwrap_or(&lines[header]);
                let mut added = format!("{} = {}{newline}", toml_key(key), toml_value(value));
                if !new[..after.end].ends_with('\n') {
                    added.insert_str(0, newline);
                }
                new.insert_str(after.end, &added);
            }
        }
    }
    // The file was valid, so a table that cannot be added to it is one written another way.
    let after = toml_all(&new).map_err(|_| OTHERWISE)?;
    same_but(&before, &after, section, name)?;
    let entry = &after[section][name];
    if fields.iter().any(|(key, value)| entry[*key] != *value) {
        return Err("could not be changed safely".into());
    }
    Ok(format!("{mark}{new}"))
}

/// The file without the table `section.name` and the tables under it.
pub fn toml_take(text: &str, section: &str, name: &str) -> Result<String, Refusal> {
    let mark = &text[..text.len() - body(text).len()];
    let old = body(text);
    let before = toml_all(old)?;
    if before.get(section).and_then(|s| s.get(name)).is_none() {
        return Ok(text.to_owned());
    }
    let lines = statements(old);
    let mut cut = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        if !is_under(&lines[at], section, name) {
            at += 1;
            continue;
        }
        let mut last = at;
        let mut next = at + 1;
        while next < lines.len() && !matches!(lines[next].kind, Line::Header(_)) {
            if matches!(lines[next].kind, Line::Key(_)) {
                last = next;
            }
            next += 1;
        }
        // One blank line before goes too, so that removal leaves no hole.
        let blank = at
            .checked_sub(1)
            .map(|before| &lines[before])
            .filter(|line| old[line.start..line.end].trim().is_empty());
        cut.push(blank.map_or(lines[at].start, |line| line.start)..lines[last].end);
        at = next;
    }
    if cut.is_empty() {
        return Err(OTHERWISE.into());
    }
    let mut new = old.to_owned();
    for range in cut.into_iter().rev() {
        new.replace_range(range, "");
    }
    let after = toml_all(&new)?;
    same_but(&before, &after, section, name)?;
    if after.get(section).and_then(|s| s.get(name)).is_some() {
        return Err(OTHERWISE.into());
    }
    Ok(format!("{mark}{new}"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn fields() -> Vec<(&'static str, Value)> {
        vec![
            ("command", json!("/usr/local/bin/tether-fleet")),
            ("args", json!(["mcp", "--hub", "https://hub.example.com"])),
        ]
    }

    const WRITTEN: &str = r#"{
  "mcpServers": {
    "tether-fleet": {
      "command": "/usr/local/bin/tether-fleet",
      "args": [
        "mcp",
        "--hub",
        "https://hub.example.com"
      ]
    }
  }
}
"#;

    fn put(text: &str) -> String {
        json_put(text, "mcpServers", "tether-fleet", &fields()).unwrap()
    }

    #[test]
    fn a_missing_or_empty_json_file_gets_one_entry() {
        for text in ["", "  \n", "{}\n"] {
            assert_eq!(put(text), WRITTEN, "{text:?}");
        }
        assert_eq!(put(WRITTEN), WRITTEN);
    }

    #[test]
    fn other_entries_comments_and_unknown_fields_stay_byte_for_byte() {
        let text = r#"// mine
{
    "other": { "keep": [1, 2.5, null, true] },
    "mcpServers": {
        "search": { "command": "search", "note": "// not a comment" }, // trailing
        /* about the next one */
        "files": { "command": "files" },
    }
}
"#;
        let new = put(text);
        let added = r#"
        "tether-fleet": {
          "command": "/usr/local/bin/tether-fleet",
          "args": [
            "mcp",
            "--hub",
            "https://hub.example.com"
          ]
        }"#;
        assert_eq!(
            new,
            text.replace(
                "{ \"command\": \"files\" },",
                &format!("{{ \"command\": \"files\" }},{added}")
            )
        );
        // Taken out again, the file is what it was.
        let back = json_take(&new, "mcpServers", "tether-fleet").unwrap();
        assert_eq!(
            json_entry(&back, "mcpServers", "tether-fleet").unwrap(),
            None
        );
        for line in text.lines() {
            assert!(back.contains(line.trim_end_matches(',')), "{back}");
        }
    }

    #[test]
    fn an_older_entry_changes_only_the_fields_named_and_keeps_the_rest() {
        let text = r#"{"mcpServers":{"tether-fleet":{"command":"old","timeout":9,"args":["mcp"]},"b":{}},"z":1}"#;
        let new = put(text);
        assert!(new.contains(r#""timeout":9"#), "{new}");
        assert!(new.ends_with(r#"},"b":{}},"z":1}"#), "{new}");
        let entry = json_entry(&new, "mcpServers", "tether-fleet")
            .unwrap()
            .unwrap();
        assert_eq!(entry["command"], fields()[0].1);
        assert_eq!(entry["args"], fields()[1].1);
    }

    #[test]
    fn what_was_added_to_a_file_without_servers_leaves_it_as_it_was() {
        let text = "{\n  \"theme\": \"dark\"\n}\n";
        let new = put(text);
        assert!(
            new.starts_with("{\n  \"theme\": \"dark\",\n  \"mcpServers\": {"),
            "{new}"
        );
        let back = json_take(&new, "mcpServers", "tether-fleet").unwrap();
        assert_eq!(
            back,
            "{\n  \"theme\": \"dark\",\n  \"mcpServers\": {\n  }\n}\n"
        );
    }

    #[test]
    fn windows_line_endings_and_a_byte_order_mark_are_kept() {
        let text = "\u{feff}{\r\n  \"a\": 1\r\n}\r\n";
        let new = put(text);
        assert!(new.starts_with('\u{feff}'));
        assert_eq!(
            new.matches('\n').count(),
            new.matches("\r\n").count(),
            "{new:?}"
        );
    }

    #[test]
    fn a_damaged_or_ambiguous_json_file_is_refused() {
        for (text, why) in [
            ("{\"mcpServers\": ", "not valid JSON"),
            ("[1]", "does not hold a JSON object"),
            ("{} extra", "not valid JSON"),
            ("{/* open", "not valid JSON"),
            (r#"{"mcpServers": [] }"#, "other than an object"),
            (r#"{"mcpServers": {}, "mcpServers": {}}"#, "twice"),
            (
                r#"{"mcpServers": {"tether-fleet": {}, "tether-fleet": {}}}"#,
                "twice",
            ),
        ] {
            let refused = json_put(text, "mcpServers", "tether-fleet", &fields()).unwrap_err();
            assert!(refused.contains(why), "{text}: {refused}");
        }
        let deep = format!("{{\"a\": {}{}}}", "[".repeat(200), "]".repeat(200));
        assert!(json_put(&deep, "mcpServers", "tether-fleet", &fields()).is_err());
    }

    const CODEX: &str = r##"# my settings
model = "example"
notes = """
[mcp_servers.tether-fleet] is not a table here
"""

[mcp_servers.search]
command = "search" # keep
args = [
  "a", # ]
  "#b",
]

[profiles.fast]
model = "small"
"##;

    fn codex(text: &str) -> String {
        toml_put(text, "mcp_servers", "tether-fleet", &fields()).unwrap()
    }

    #[test]
    fn a_toml_file_gets_one_table_and_loses_it_again() {
        let new = codex(CODEX);
        let table = "\n[mcp_servers.tether-fleet]\ncommand = \"/usr/local/bin/tether-fleet\"\n\
                     args = [\"mcp\", \"--hub\", \"https://hub.example.com\"]\n";
        assert_eq!(new, format!("{CODEX}{table}"));
        assert_eq!(codex(&new), new);
        assert_eq!(
            toml_take(&new, "mcp_servers", "tether-fleet").unwrap(),
            CODEX
        );
    }

    #[test]
    fn an_older_toml_table_keeps_its_comments_and_other_keys() {
        let text = "[mcp_servers.tether-fleet] # mine\n# why\ncommand = \"old\" # path\n\
                    startup_timeout_sec = 20\n\n[mcp_servers.tether-fleet.env]\nA = \"b\"\n\n\
                    # about other\n[other]\nx = 1\n";
        let new = codex(text);
        assert!(
            new.contains("# why\ncommand = \"/usr/local/bin/tether-fleet\" # path\n"),
            "{new}"
        );
        assert!(new.contains("startup_timeout_sec = 20\nargs = ["), "{new}");
        assert!(
            new.contains("[mcp_servers.tether-fleet.env]\nA = \"b\"\n"),
            "{new}"
        );
        let back = toml_take(&new, "mcp_servers", "tether-fleet").unwrap();
        assert_eq!(back, "\n# about other\n[other]\nx = 1\n");
    }

    #[test]
    fn a_damaged_toml_file_or_an_entry_written_another_way_is_refused() {
        for (text, why) in [
            ("[mcp_servers", "not valid TOML"),
            (
                "mcp_servers = { tether-fleet = { command = \"x\" } }",
                "inline table",
            ),
            (
                "[mcp_servers]\ntether-fleet.command = \"x\"",
                "inline table",
            ),
            ("mcp_servers = {}", "inline table"),
        ] {
            let refused = toml_put(text, "mcp_servers", "tether-fleet", &fields()).unwrap_err();
            assert!(refused.contains(why), "{text}: {refused}");
        }
    }
}
