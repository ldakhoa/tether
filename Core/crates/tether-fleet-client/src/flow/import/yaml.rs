use saphyr_parser::{Event, Parser, ScalarStyle, Span};
use serde_json::Value;
use std::collections::HashSet;

pub(super) struct Document {
    pub config: Vec<(String, Node)>,
    pub commands: Vec<Node>,
    lines: Vec<String>,
}

pub(super) struct Node {
    range: std::ops::Range<usize>,
    pub line: usize,
    pub size: usize,
    last: usize,
    data: Data,
}

enum Data {
    Scalar(Value),
    Map(Vec<(String, Node)>),
    List(Vec<Node>),
}

impl Node {
    pub fn fields(&self) -> Option<&[(String, Node)]> {
        match &self.data {
            Data::Map(fields) => Some(fields),
            _ => None,
        }
    }

    pub fn get(&self, name: &str) -> Option<&Node> {
        self.fields()?
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }

    pub fn list(&self) -> Option<&[Node]> {
        match &self.data {
            Data::List(items) => Some(items),
            _ => None,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match &self.data {
            Data::Scalar(value) => value.as_str(),
            _ => None,
        }
    }

    pub fn command(&self) -> Option<(&str, Option<&Node>)> {
        if let Some(name) = self.text() {
            return Some((name, None));
        }
        let [(name, value)] = self.fields()? else {
            return None;
        };
        Some((
            name,
            (!matches!(value.data, Data::Scalar(Value::Null))).then_some(value),
        ))
    }

    pub fn value(&self) -> Value {
        match &self.data {
            Data::Scalar(value) => value.clone(),
            Data::Map(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(key, value)| (key.clone(), value.value()))
                    .collect(),
            ),
            Data::List(items) => Value::Array(items.iter().map(Node::value).collect()),
        }
    }
}

fn scalar(text: &str, style: ScalarStyle) -> Value {
    if style == ScalarStyle::Plain {
        match text {
            "" | "~" | "null" | "Null" | "NULL" => return Value::Null,
            "true" | "True" | "TRUE" => return Value::Bool(true),
            "false" | "False" | "FALSE" => return Value::Bool(false),
            _ => {}
        }
        if let Ok(number) = text.parse::<serde_json::Number>() {
            return Value::Number(number);
        }
    }
    Value::String(text.to_owned())
}

type Events<'input> = std::vec::IntoIter<(Event<'input>, Span)>;

fn node(events: &mut Events<'_>, depth: usize) -> Result<Node, usize> {
    let (event, span) = events.next().ok_or(1usize)?;
    let mut range = span.start.index()..span.end.index();
    let line = span.start.line();
    if depth > 48 {
        return Err(line);
    }
    let mut last = line;
    let data = match event {
        Event::Scalar(text, style, 0, None) => {
            last = span.end.line().max(line);
            Data::Scalar(scalar(&text, style))
        }
        Event::MappingStart(0, None) => {
            let mut entries = Vec::new();
            let mut seen = HashSet::new();
            loop {
                let (key, location) = events.next().ok_or(line)?;
                if key == Event::MappingEnd {
                    if location.end.index() > location.start.index() {
                        range.end = location.start.index() + 1;
                    }
                    break;
                }
                let Event::Scalar(key, _, 0, None) = key else {
                    return Err(location.start.line());
                };
                if key.is_empty() || key == "<<" || !seen.insert(key.clone()) {
                    return Err(location.start.line());
                }
                let mut value = node(events, depth + 1)?;
                range.end = value.range.end;
                value.line = location.start.line();
                last = value.last;
                entries.push((key.into_owned(), value));
            }
            Data::Map(entries)
        }
        Event::SequenceStart(0, None) => {
            let mut items = Vec::new();
            while !matches!(events.as_slice().first(), Some((Event::SequenceEnd, _))) {
                let item = node(events, depth + 1)?;
                last = item.last;
                range.end = item.range.end;
                items.push(item);
            }
            let (_, location) = events.next().ok_or(line)?;
            if location.end.index() > location.start.index() {
                range.end = location.start.index() + 1;
            }
            Data::List(items)
        }
        _ => return Err(line),
    };
    let size = 1 + match &data {
        Data::Scalar(Value::String(text)) => text.len(),
        Data::Scalar(_) => 8,
        Data::Map(entries) => entries
            .iter()
            .map(|(key, node)| key.len() + node.size)
            .sum(),
        Data::List(items) => items.iter().map(|node| node.size).sum(),
    };
    Ok(Node {
        range,
        line,
        last,
        size,
        data,
    })
}

fn events(source: &str) -> Result<Events<'_>, usize> {
    let mut events = Vec::new();
    for item in Parser::new_from_str(source) {
        let (event, span) = item.map_err(|error| error.marker().line())?;
        if events.len() >= 100_000 {
            return Err(span.start.line());
        }
        if !matches!(
            event,
            Event::StreamStart | Event::StreamEnd | Event::DocumentStart(_) | Event::DocumentEnd
        ) {
            events.push((event, span));
        }
    }
    Ok(events.into_iter())
}

pub(crate) fn step_range(
    source: &str,
    index: usize,
    action: Option<&str>,
    nested: bool,
) -> Option<std::ops::Range<usize>> {
    let mut events = events(source).ok()?;
    let root = node(&mut events, 0).ok()?;
    if events.next().is_some() {
        return None;
    }
    let step = root.get("steps")?.list()?.get(index)?;
    let args = if let Some(name) = action {
        step.get(name)?
    } else {
        step
    };
    let target = if nested { args.get("target")? } else { args };
    let start = target.range.start;
    let end = target.range.end;
    let mut offsets = source
        .char_indices()
        .map(|(offset, _)| offset)
        .chain([source.len()]);
    let first = offsets.nth(start)?;
    let mut last = offsets.nth(end.checked_sub(start + 1)?)?;
    let tail = target
        .fields()
        .and_then(|fields| fields.last())
        .map_or(target, |(_, value)| value);
    if tail.range.end == end {
        let offset = source.char_indices().nth(tail.range.start)?.0;
        let mut chars = source.get(offset..last)?.char_indices().peekable();
        let (_, quote) = chars.next()?;
        if matches!(quote, '\'' | '"') {
            loop {
                let (position, letter) = chars.next()?;
                if quote == '"' && letter == '\\' {
                    chars.next()?;
                } else if letter == quote {
                    if quote == '\'' && chars.next_if(|(_, next)| *next == quote).is_some() {
                        continue;
                    }
                    last = offset + position + 1;
                    break;
                }
            }
        }
    }
    Some(first..last)
}

impl Document {
    pub fn parse(source: &str) -> Result<Self, usize> {
        let mut events = events(source)?;
        let first = node(&mut events, 0)?;
        let (config, commands) = match first.data {
            Data::List(commands) => (Vec::new(), commands),
            Data::Map(fields) => {
                let body = node(&mut events, 0)?;
                let Data::List(commands) = body.data else {
                    return Err(body.line);
                };
                (fields, commands)
            }
            _ => return Err(first.line),
        };
        if let Some((_, span)) = events.next() {
            return Err(span.start.line());
        }
        Ok(Self {
            config,
            commands,
            lines: source.lines().map(str::to_owned).collect(),
        })
    }

    pub fn excerpt(&self, node: &Node) -> String {
        let start = node.line.saturating_sub(1);
        let end = node.last.min(self.lines.len());
        let Some(lines) = self.lines.get(start..end) else {
            return String::new();
        };
        let mut text = String::new();
        for line in lines {
            if line.len() + text.len() > 4096 {
                text.push('…');
                break;
            }
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(line);
        }
        text
    }
}
