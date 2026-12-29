//! Test boundaries shared by offline review and the optional agent.
use serde_json::Value;
use std::collections::HashSet;
use std::ops::RangeInclusive;

pub(super) struct Suite {
    pub tests: Vec<Method>,
    helpers: Vec<(String, RangeInclusive<usize>)>,
}

pub(super) struct Method {
    pub name: String,
    pub first: usize,
    pub last: usize,
    // Include the declaration's attribute when cutting out a sibling.
    start: usize,
    class: RangeInclusive<usize>,
    import: usize,
}

pub(super) fn class_name(line: &str) -> Option<&str> {
    let line = line.strip_prefix("@MainActor ").unwrap_or(line);
    let name = line
        .strip_prefix("final ")
        .unwrap_or(line)
        .strip_prefix("class ")?
        .strip_suffix(": XCTestCase {")?;
    (name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
    .then_some(name)
}

/// Split only a file of plain XCTestCase declarations. All unrecognized members
/// stay with every test of the class, including custom setup and teardown.
pub(super) fn swift(source: &str) -> Option<Suite> {
    // A bare return may end a line comment. Extended strings and interpolation
    // need Swift's lexer to identify quoted braces reliably.
    if source.lines().any(|line| line.contains('\r'))
        || source.contains("#\"")
        || source.contains("\\(")
    {
        return None;
    }
    let braces = depths(source)?;
    let lines: Vec<_> = source.lines().map(str::trim).collect();
    let mut code = lines
        .iter()
        .enumerate()
        .filter_map(|(index, &line)| {
            (!line.is_empty() && !line.starts_with("//")).then_some((index + 1, line))
        })
        .peekable();
    let (import, _) = code.next_if(|(_, line)| *line == "import XCTest")?;
    let mut tests = Vec::new();
    let mut helpers = Vec::new();
    while let Some((start, line)) = code.next() {
        let (first, class) = if line == "@MainActor" {
            code.next()?
        } else {
            (start, line)
        };
        let class = class_name(class)?;
        if class.len() > 255 {
            return None;
        }
        let last = ending(&braces, first)?;
        if braces[first - 1] != (true, 1) || lines[last - 1] != "}" {
            return None;
        }
        let before = tests.len();
        let mut attribute = None;
        while let Some((line, text)) = code.next_if(|(line, _)| *line <= last) {
            let annotation = attribute.take();
            if braces[line - 2].1 != 1 {
                continue;
            }
            if text == "@MainActor" {
                attribute = Some(line);
            }
            let text = text.strip_prefix("@MainActor ").unwrap_or(text);
            if !braces[line - 1].0 {
                continue;
            }
            if let Some(name) = text
                .strip_prefix("private func ")
                .and_then(|rest| rest.strip_suffix("() {"))
                .filter(|name| {
                    !name.starts_with("test")
                        && name.starts_with(|c: char| c.is_ascii_lowercase())
                        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                })
            {
                let end = ending(&braces, line)?;
                if end >= last || lines[end - 1] != "}" || braces[end - 1].1 != 1 {
                    return None;
                }
                helpers.push((name.to_owned(), annotation.unwrap_or(line)..=end));
                continue;
            }
            if !text.starts_with("func test") {
                continue;
            }
            let (name, parameters) = text.strip_prefix("func ")?.split_once('(')?;
            if !parameters.starts_with(')')
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return None;
            }
            let end = ending(&braces, line)?;
            // Keep an unsupported one-line test separate, but never cut a
            // second declaration or a helper off that same line.
            let closes = if end == line {
                text.ends_with('}') && text.matches(['{', '}']).count() == 2
            } else {
                lines[end - 1] == "}"
            };
            if end >= last || !closes || braces[end - 1].1 != 1 {
                return None;
            }
            tests.push(Method {
                name: format!("{class}.{name}"),
                first: line,
                last: end,
                start: annotation.unwrap_or(line),
                class: start..=last,
                import,
            });
        }
        if before == tests.len() {
            return None;
        }
    }
    Some(Suite { tests, helpers })
}

impl Method {
    /// Blank out other tests and classes, preserving line numbers for review
    /// and preventing a sibling's links and variables from authorizing actions.
    pub fn source(&self, text: &str, suite: &Suite) -> String {
        let mut selected = String::new();
        let mut siblings = suite
            .tests
            .iter()
            .filter(|m| m.first != self.first)
            .peekable();
        for (i, raw) in text.lines().take(*self.class.end()).enumerate() {
            let line = i + 1;
            while siblings.next_if(|m| m.last < line).is_some() {}
            if line == self.import
                || (self.class.contains(&line) && siblings.peek().is_none_or(|m| m.start > line))
            {
                selected.push_str(raw);
            }
            selected.push('\n');
        }
        // A private function cannot run merely because it was declared.
        // Any reference from this method or shared setup keeps all helper
        // bodies and their checks for manual review. Never infer a call graph.
        let mut helpers = suite
            .helpers
            .iter()
            .filter(|(_, span)| self.class.contains(span.start()))
            .peekable();
        if helpers.peek().is_none() {
            return selected;
        }
        let mut direct = String::new();
        let mut names = HashSet::new();
        for (i, raw) in selected.lines().enumerate() {
            let line = i + 1;
            while helpers.next_if(|(_, span)| *span.end() < line).is_some() {}
            if let Some((name, _)) = helpers.peek().filter(|(_, span)| span.contains(&line)) {
                names.insert(name.as_str());
            } else {
                direct.push_str(raw);
            }
            direct.push('\n');
        }
        if direct
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|name| names.contains(name))
        {
            selected
        } else {
            direct
        }
    }
}

/// Recompute the selection from the original. Never take a slice on the
/// strength of a line range or a file name from a report.
pub(super) fn selected(text: &str, report: &Value) -> Option<String> {
    let suite = swift(text)?;
    let source = &report["source"];
    let test = suite.tests.iter().find(|m| {
        source["test"] == m.name && source["line"] == m.first && source["endLine"] == m.last
    })?;
    Some(test.source(text, &suite))
}

/// Outside strings and comments, whether a block opened on each line
/// and the depth at its end. `None` when the file does not end where it began.
pub(super) fn depths(source: &str) -> Option<Vec<(bool, i32)>> {
    let mut result = Vec::new();
    let mut depth = 0;
    let mut opened = false;
    let mut comment = 0;
    let mut quote: Option<&str> = None;
    let mut rest = source;
    while let Some(character) = rest.chars().next() {
        let width = character.len_utf8();
        if character == '\n' {
            result.push((opened, depth));
            opened = false;
            if quote.is_some_and(|end| end.len() == 1 && end != "`") {
                // A plain string does not run over lines. This is not a string after all.
                return None;
            }
            rest = &rest[width..];
            continue;
        }
        if let Some(end) = quote {
            if character == '\\' {
                let after = rest[width..].chars().next().filter(|c| *c != '\n');
                rest = &rest[width + after.map_or(0, char::len_utf8)..];
            } else if let Some(after) = rest.strip_prefix(end) {
                quote = None;
                rest = after;
            } else {
                rest = &rest[width..];
            }
            continue;
        }
        if let Some(after) = rest.strip_prefix("/*") {
            comment += 1;
            rest = after;
            continue;
        }
        if comment > 0 {
            if let Some(after) = rest.strip_prefix("*/") {
                comment -= 1;
                rest = after;
            } else {
                rest = &rest[width..];
            }
            continue;
        }
        if rest.starts_with("//") {
            rest = &rest[rest.find('\n').unwrap_or(rest.len())..];
            continue;
        }
        if let Some(start) = ["\"\"\"", "\"", "'", "`"]
            .into_iter()
            .find(|start| rest.starts_with(start))
        {
            quote = Some(start);
            rest = &rest[start.len()..];
            continue;
        }
        match character {
            '{' => {
                depth += 1;
                opened = true;
            }
            '}' => depth -= 1,
            _ => {}
        }
        if depth < 0 {
            return None;
        }
        rest = &rest[width..];
    }
    result.push((opened, depth));
    (depth == 0 && comment == 0 && quote.is_none()).then_some(result)
}

/// The line on which the first block opened at or after `first` closes again.
pub(super) fn ending(depths: &[(bool, i32)], first: usize) -> Option<usize> {
    let outside = if first == 1 { 0 } else { depths[first - 2].1 };
    let start = (first..=depths.len())
        .take(8)
        .find(|line| depths[line - 1].0)?;
    (start..=depths.len()).find(|line| depths[line - 1].1 <= outside)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_test_boundaries_separate_methods() {
        let source = r#"import XCTest
@MainActor final class Tests: XCTestCase {
    func testFirst() {
        // }
        if ready {
            show("}")
        }
        /* nested /* } */ comment
        func testHidden() {
        }
        */
        let note = """
        func testQuoted() {
        }
        """
    }

    @MainActor func testSecond() {
        app.launch()
    }
    func testThird() { XCTFail() }
}
"#;
        let suite = swift(source).unwrap();
        let names: Vec<_> = suite.tests.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(
            names,
            ["Tests.testFirst", "Tests.testSecond", "Tests.testThird"]
        );
        let selected = suite.tests[1].source(source, &suite);
        assert!(selected.contains("app.launch()"));
        assert!(!selected.contains("testFirst") && !selected.contains("XCTFail"));
        assert_eq!(
            selected.lines().position(|s| s.contains("app.launch()")),
            source.lines().position(|s| s.contains("app.launch()"))
        );
        for broken in [
            source.replace("// }", "// }\rhidden()"),
            source.replace("if ready {", "if ready {{"),
            source.replace("XCTFail() }", "XCTFail() } func extra() {}"),
            source.replace("show", "/* show"),
        ] {
            assert!(swift(&broken).is_none());
        }
    }
}
