use saphyr_parser::{Event, Parser, ScalarStyle, Span};
use serde_json::{Value, json};
use std::collections::HashSet;
use tether_core::flow::selector::safe;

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
    let target = if nested {
        args.get("target").or_else(|| args.get("on"))?
    } else {
        args
    };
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

/// Where one `expect` entry sits in the flow file.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CheckLines {
    pub group: &'static str,
    /// Position within its group, from 1.
    pub entry: usize,
    pub first: usize,
    pub last: usize,
    /// The entry fills whole lines of a block list, so its lines can be deleted.
    pub whole: bool,
    /// The id, text and role the entry asks for, as the file writes them. One with a variable in it
    /// is left out: its value came from outside the file.
    pub expected: Value,
}

/// The lines of one step's `expect` block.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ExpectLines {
    pub checks: Vec<CheckLines>,
    /// For each group: its name, the line of its key, and whether that line holds only the key.
    groups: Vec<(&'static str, usize, bool)>,
    expect: Option<(usize, bool)>,
}

impl ExpectLines {
    /// The line of one check.
    pub fn line(&self, group: &str, entry: usize) -> Option<usize> {
        self.checks
            .iter()
            .find(|check| check.group == group && check.entry == entry)
            .map(|check| check.first)
    }

    /// What one check asks for, when the file says it in plain words.
    pub fn expected(&self, group: &str, entry: usize) -> Option<&Value> {
        self.checks
            .iter()
            .find(|check| check.group == group && check.entry == entry)
            .map(|check| &check.expected)
            .filter(|expected| expected.as_object().is_some_and(|names| !names.is_empty()))
    }

    /// The line ranges to delete so that none of `failed` is checked any more, or `None` when the
    /// file's layout does not allow deleting whole lines (for example `expect: {appear: [..]}`).
    /// A group left without checks goes with its key, and an `expect` left empty goes too.
    pub fn removal(&self, failed: &[(&str, usize)]) -> Option<Vec<[usize; 2]>> {
        let mut ranges = Vec::new();
        let mut emptied = 0;
        for (name, key_line, alone) in &self.groups {
            let all: Vec<_> = self
                .checks
                .iter()
                .filter(|check| check.group == *name)
                .collect();
            let gone: Vec<_> = all
                .iter()
                .filter(|check| failed.contains(&(check.group, check.entry)))
                .collect();
            if gone.is_empty() {
                continue;
            }
            if gone.iter().any(|check| !check.whole) {
                return None;
            }
            if gone.len() == all.len() {
                if !alone {
                    return None;
                }
                emptied += 1;
                ranges.push([*key_line, all.last()?.last]);
            } else {
                ranges.extend(gone.iter().map(|check| [check.first, check.last]));
            }
        }
        if ranges.is_empty() {
            return None;
        }
        if emptied == self.groups.len()
            && let Some((line, alone)) = self.expect
        {
            if !alone {
                return None;
            }
            let last = ranges.iter().map(|range| range[1]).max()?;
            ranges = vec![[line, last]];
        }
        Some(ranges)
    }
}

/// The last line of the list entry that starts on `first`: the parser ends a block scalar where the
/// next token starts, so only lines indented below the entry's dash count.
fn entry_end(lines: &[&str], first: usize, reported: usize) -> usize {
    let indent = |line: &str| line.len() - line.trim_start().len();
    let dash = lines
        .get(first.wrapping_sub(1))
        .map_or(0, |line| indent(line));
    (first..reported.min(lines.len()))
        .take_while(|&at| lines[at].trim().is_empty() || indent(lines[at]) > dash)
        .filter(|&at| !lines[at].trim().is_empty())
        .last()
        .map_or(first, |at| at + 1)
}

/// The line each step starts on, from 1. `None` when the file is not the shape the parser reads.
pub(crate) fn step_lines(source: &str) -> Option<Vec<usize>> {
    let mut events = events(source).ok()?;
    let root = node(&mut events, 0).ok()?;
    Some(
        root.get("steps")?
            .list()?
            .iter()
            .map(|step| step.line)
            .collect(),
    )
}

/// The lines of every step's `expect` entries, one item per step (empty for steps without
/// checks). `None` when the file is not the shape the parser reads.
pub(crate) fn expect_lines(source: &str) -> Option<Vec<ExpectLines>> {
    let mut events = events(source).ok()?;
    let root = node(&mut events, 0).ok()?;
    let lines: Vec<&str> = source.lines().collect();
    let text = |number: usize| lines.get(number.checked_sub(1)?).map(|line| line.trim());
    let key_alone = |number: usize, key: &str| {
        text(number)
            .and_then(|line| line.strip_prefix(key))
            .and_then(|rest| rest.strip_prefix(':'))
            .is_some_and(|rest| {
                let rest = rest.trim();
                rest.is_empty() || rest.starts_with('#')
            })
    };
    let mut steps = Vec::new();
    for step in root.get("steps")?.list()? {
        let mut found = ExpectLines::default();
        if let Some(expect) = step.get("expect") {
            found.expect = Some((expect.line, key_alone(expect.line, "expect")));
            for group in ["appear", "gone"] {
                let Some(list) = expect.get(group) else {
                    continue;
                };
                found
                    .groups
                    .push((group, list.line, key_alone(list.line, group)));
                for (index, item) in list.list().unwrap_or_default().iter().enumerate() {
                    let last = entry_end(&lines, item.line, item.last);
                    let expected = ["id", "text", "role"]
                        .into_iter()
                        .filter_map(|name| {
                            let text = item.get(name)?.text().filter(|text| safe(text))?;
                            Some((name.to_owned(), json!(text)))
                        })
                        .collect();
                    found.checks.push(CheckLines {
                        group,
                        entry: index + 1,
                        first: item.line,
                        last,
                        whole: text(item.line).is_some_and(|line| {
                            line.starts_with("- ")
                                && (last == item.line || !line.contains(['{', '[']))
                        }),
                        expected: Value::Object(expected),
                    });
                }
            }
        }
        steps.push(found);
    }
    Some(steps)
}

#[cfg(test)]
mod check_line_tests {
    use super::*;

    const FLOW: &str = "\
app_id: com.example.Notes
steps:
  - tap: Save
    expect:
      appear:
        - text: Saved
        - id: banner
          role: text
      gone:
        - text: Draft
  - back
  - tap: Next
    expect: {appear: [{text: Page}]}
";

    #[test]
    fn each_check_has_its_line_and_whole_blocks_can_be_removed() {
        let steps = expect_lines(FLOW).unwrap();
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0].line("appear", 1), Some(6));
        assert_eq!(steps[0].line("appear", 2), Some(7));
        assert_eq!(steps[0].line("gone", 1), Some(10));
        assert_eq!(steps[1], ExpectLines::default());
        // One entry of a group of two goes alone; its lines run to the end of its mapping.
        assert_eq!(steps[0].removal(&[("appear", 2)]), Some(vec![[7, 8]]));
        // A group with no check left goes with its key line.
        assert_eq!(steps[0].removal(&[("gone", 1)]), Some(vec![[9, 10]]));
        // Every check of the step: the whole `expect` goes.
        assert_eq!(
            steps[0].removal(&[("appear", 1), ("appear", 2), ("gone", 1)]),
            Some(vec![[4, 10]])
        );
        assert_eq!(steps[0].removal(&[]), None);
        // `expect: {appear: [..]}` on one line cannot be removed line by line, but has its line.
        assert_eq!(steps[2].line("appear", 1), Some(13));
        assert_eq!(steps[2].removal(&[("appear", 1)]), None);
    }

    #[test]
    fn a_check_written_over_several_lines_ends_before_the_next_one() {
        let source = "\
steps:
  - tap: Save
    expect:
      appear:
        - text: |
            Saved

        - text: banner
        - text: \"two
            lines\"
        - text: >-
            folded
  - back
";
        let steps = expect_lines(source).unwrap();
        assert_eq!(steps[0].removal(&[("appear", 1)]), Some(vec![[5, 6]]));
        assert_eq!(steps[0].removal(&[("appear", 2)]), Some(vec![[8, 8]]));
        assert_eq!(steps[0].removal(&[("appear", 3)]), Some(vec![[9, 10]]));
        assert_eq!(steps[0].removal(&[("appear", 4)]), Some(vec![[11, 12]]));
    }

    #[test]
    fn a_check_says_what_it_asks_for_but_never_the_value_of_a_variable() {
        let source = format!(
            "steps:\n  - tap: Save\n    expect: {{appear: [{{id: banner, role: text}}, {{text: 'Order 12', ignore_numbers: true}}, {{text: 'Hi ${{NAME}}', role: text}}, {{text: '${{NAME}}'}}, {{text: {}}}]}}\n",
            "a".repeat(129)
        );
        let steps = expect_lines(&source).unwrap();
        let expected = |entry| steps[0].expected("appear", entry).cloned();
        assert_eq!(expected(1), Some(json!({"id":"banner","role":"text"})));
        assert_eq!(expected(2), Some(json!({"text":"Order 12"})));
        assert_eq!(expected(3), Some(json!({"role":"text"})));
        for nothing in [4, 5, 6] {
            assert_eq!(expected(nothing), None);
        }
    }

    #[test]
    fn each_step_has_its_first_line() {
        assert_eq!(step_lines(FLOW), Some(vec![3, 11, 12]));
    }

    #[test]
    fn a_file_that_is_not_a_flow_has_no_lines() {
        assert!(expect_lines("- a\n- b\n").is_none());
        assert!(expect_lines("steps: [back").is_none());
    }
}
