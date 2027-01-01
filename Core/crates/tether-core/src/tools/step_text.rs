//! Short text commands, one per line, that drive one device: the language `run_steps` reads.
//!
//! ```text
//! fill #email "someone@example.com"
//! fill #password "hunter2"
//! tap "Sign In"
//! ```
//!
//! Each command stands for one call of an existing tool, so approvals, the activity feed, the
//! device's turn and every rule of that tool apply unchanged:
//!
//! | Command                                      | Tool           |
//! |----------------------------------------------|----------------|
//! | `tap <target>`                               | `tap`          |
//! | `fill <target> "<text>"`                     | `fill`         |
//! | `type "<text>"`                              | `type_text`    |
//! | `back`                                       | `go_back`      |
//! | `hide_keyboard`                              | `hide_keyboard`|
//! | `scroll <down\|up\|left\|right> [until <target>]` | `scroll`  |
//! | `wait <target> [value "<text>"] [gone]`      | `wait_for`     |
//! | `alert <accept\|dismiss\|"button label">`    | `handle_alert` |
//! | `launch "<bundle id or app name>"`           | `launch_app`   |
//!
//! `wait … value` waits for the element to hold that value (a field's text, a switch's state).
//!
//! A `<target>` is `#identifier`, a ref `@eN` from the latest screen, or a label in double
//! quotes. Quoted text takes `\"`, `\\` and `\n`. There is deliberately no command that
//! deletes, uninstalls, terminates or changes device settings.
//!
//! The reader is tolerant about form and strict about meaning: blank lines, Markdown code
//! fences and a leading bullet or number are ignored, but a line that is not a command refuses
//! the whole text before anything runs.
//!
//! `done "<answer>"` and `handoff "<reason>"` belong to the language too, for a caller that lets a
//! model end a goal; [`parse`] reads them and the caller decides whether it takes them
//! (`run_steps` does not).

use std::fmt;

use super::ToolFailure;

/// The most commands one text may hold.
pub const MAX_COMMANDS: usize = 100;

/// What a command acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// `#identifier`: the accessibility identifier.
    Identifier(String),
    /// `@eN`: a ref from the latest ref snapshot of the device.
    Ref(String),
    /// `"label"`: the accessibility label, matched as `tap` matches it.
    Label(String),
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Identifier(identifier) => write!(f, "#{identifier}"),
            Self::Ref(reference) => f.write_str(reference),
            Self::Label(label) => f.write_str(&quote(label)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    pub fn name(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

/// How `alert` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlertAnswer {
    Accept,
    Dismiss,
    /// A button's label (or role name), as `handle_alert` takes it.
    Button(String),
}

/// One command. The set is closed: a caller matches on all of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Tap(Target),
    Fill(Target, String),
    Type(String),
    Back,
    HideKeyboard,
    Scroll {
        direction: Direction,
        until: Option<Target>,
    },
    Wait {
        target: Target,
        /// What the element must hold, as `wait_for` compares it.
        value: Option<String>,
        gone: bool,
    },
    Alert(AlertAnswer),
    /// A bundle identifier or an app's name.
    Launch(String),
    /// Ends a goal with its answer. Not taken by `run_steps`.
    Done(String),
    /// Ends a goal because a person is needed. Not taken by `run_steps`.
    Handoff(String),
}

impl Command {
    /// The command's word, as written.
    pub fn verb(&self) -> &'static str {
        match self {
            Self::Tap(_) => "tap",
            Self::Fill(..) => "fill",
            Self::Type(_) => "type",
            Self::Back => "back",
            Self::HideKeyboard => "hide_keyboard",
            Self::Scroll { .. } => "scroll",
            Self::Wait { .. } => "wait",
            Self::Alert(_) => "alert",
            Self::Launch(_) => "launch",
            Self::Done(_) => "done",
            Self::Handoff(_) => "handoff",
        }
    }

    /// Whether the command names an element by a ref, which means something on one device only.
    pub fn names_a_ref(&self) -> bool {
        matches!(
            self,
            Self::Tap(Target::Ref(_))
                | Self::Fill(Target::Ref(_), _)
                | Self::Wait {
                    target: Target::Ref(_),
                    ..
                }
                | Self::Scroll {
                    until: Some(Target::Ref(_)),
                    ..
                }
        )
    }

    /// The element that must be on the screen, enabled, for the command to make sense there:
    /// what `tap` and `fill` act on. `scroll … until` and `wait` name what they look for, which
    /// need not be there yet.
    pub fn acts_on(&self) -> Option<&Target> {
        match self {
            Self::Tap(target) | Self::Fill(target, _) => Some(target),
            _ => None,
        }
    }
}

impl Command {
    /// The command written out without the text it types, which may be a password.
    pub(crate) fn without_typed_text(&self) -> String {
        match self {
            Self::Fill(target, _) => format!("fill {target} (text hidden)"),
            Self::Type(_) => "type (text hidden)".into(),
            _ => self.to_string(),
        }
    }
}

impl fmt::Display for Command {
    /// The command written out again in its canonical form.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tap(target) => write!(f, "tap {target}"),
            Self::Fill(target, text) => write!(f, "fill {target} {}", quote(text)),
            Self::Type(text) => write!(f, "type {}", quote(text)),
            Self::Back => f.write_str("back"),
            Self::HideKeyboard => f.write_str("hide_keyboard"),
            Self::Scroll { direction, until } => {
                write!(f, "scroll {}", direction.name())?;
                match until {
                    Some(target) => write!(f, " until {target}"),
                    None => Ok(()),
                }
            }
            Self::Wait {
                target,
                value,
                gone,
            } => {
                write!(f, "wait {target}")?;
                if let Some(value) = value {
                    write!(f, " value {}", quote(value))?;
                }
                f.write_str(if *gone { " gone" } else { "" })
            }
            Self::Alert(AlertAnswer::Accept) => f.write_str("alert accept"),
            Self::Alert(AlertAnswer::Dismiss) => f.write_str("alert dismiss"),
            Self::Alert(AlertAnswer::Button(label)) => write!(f, "alert {}", quote(label)),
            Self::Launch(app) => write!(f, "launch {}", quote(app)),
            Self::Done(answer) => write!(f, "done {}", quote(answer)),
            Self::Handoff(reason) => write!(f, "handoff {}", quote(reason)),
        }
    }
}

/// A command and the line of the text it came from, counted from 1 over every line, blank ones
/// included, so the number points at the line the writer sees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub number: usize,
    pub command: Command,
}

/// The commands as `run_steps` and its schema list them.
pub const GRAMMAR: &str = "tap <target>; fill <target> \"<text>\"; type \"<text>\"; back; hide_keyboard; scroll <down|up|left|right> [until <target>]; wait <target> [value \"<text>\"] [gone]; alert <accept|dismiss|\"button label\">; launch \"<bundle id or app name>\". A <target> is #identifier, a ref @eN, or a \"label\" in double quotes";

/// Reads every line of `text`. Returns the commands in order, or, when any line is not a
/// command, a refusal that names each such line (up to five) and the valid commands; nothing in
/// the text has run then.
pub fn parse(tool: &str, text: &str) -> Result<Vec<Line>, ToolFailure> {
    let mut lines = Vec::new();
    let mut wrong = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let number = index + 1;
        match parse_line(raw) {
            Ok(Some(command)) => lines.push(Line { number, command }),
            Ok(None) => {}
            Err(reason) => wrong.push(format!(
                "line {number} ({}) {reason}",
                quote(&shown_line(raw, 60))
            )),
        }
    }
    let refuse = |what: String| {
        ToolFailure::Invalid(format!(
            "{tool}: {what} The commands are: {GRAMMAR}. Nothing was done."
        ))
    };
    if !wrong.is_empty() {
        let count = wrong.len();
        wrong.truncate(5);
        let more = if count > 5 {
            format!(" ({} more lines are wrong too.)", count - 5)
        } else {
            String::new()
        };
        return Err(refuse(format!("{}.{more}", wrong.join("; "))));
    }
    if lines.is_empty() {
        return Err(refuse("\"commands\" holds no command.".into()));
    }
    if lines.len() > MAX_COMMANDS {
        return Err(refuse(format!(
            "\"commands\" holds {} commands; give at most {MAX_COMMANDS}.",
            lines.len()
        )));
    }
    Ok(lines)
}

/// Reads one line: `Ok(None)` for a line with nothing to do (blank, a code fence), or the reason
/// the line is not a command.
pub fn parse_line(raw: &str) -> Result<Option<Command>, String> {
    let line = raw.trim();
    if line.is_empty() || line.starts_with("```") {
        return Ok(None);
    }
    let line = strip_marker(line);
    if line.is_empty() {
        return Ok(None);
    }
    let tokens = tokens(line)?;
    let Some((Token::Word(verb), rest)) = tokens.split_first() else {
        return Err("does not start with a command".into());
    };
    let verb = verb.to_ascii_lowercase();
    let usage = |form: &str| Err(format!("is not a {verb} command: write {form}"));
    let command = match verb.as_str() {
        "tap" => match rest {
            [target] => Command::Tap(target_of(target)?),
            _ => return usage("tap <target>"),
        },
        "fill" => match rest {
            [target, Token::Quoted(text)] => Command::Fill(target_of(target)?, text.clone()),
            _ => return usage("fill <target> \"<text>\""),
        },
        "type" => match rest {
            [Token::Quoted(text)] => Command::Type(text.clone()),
            _ => return usage("type \"<text>\""),
        },
        "back" | "hide_keyboard" if !rest.is_empty() => {
            return Err(format!(
                "is not a {verb} command: {verb} takes nothing after it"
            ));
        }
        "back" => Command::Back,
        "hide_keyboard" => Command::HideKeyboard,
        "scroll" => {
            let direction = match rest.first() {
                Some(Token::Word(word)) => match word.to_ascii_lowercase().as_str() {
                    "up" => Some(Direction::Up),
                    "down" => Some(Direction::Down),
                    "left" => Some(Direction::Left),
                    "right" => Some(Direction::Right),
                    _ => None,
                },
                _ => None,
            };
            let form = "scroll <down|up|left|right> [until <target>]";
            let Some(direction) = direction else {
                return usage(form);
            };
            match &rest[1..] {
                [] => Command::Scroll {
                    direction,
                    until: None,
                },
                [Token::Word(until), target] if until.eq_ignore_ascii_case("until") => {
                    Command::Scroll {
                        direction,
                        until: Some(target_of(target)?),
                    }
                }
                _ => return usage(form),
            }
        }
        "wait" => {
            let form = "wait <target> [value \"<text>\"] [gone]";
            let Some((target, rest)) = rest.split_first() else {
                return usage(form);
            };
            let (value, rest) = match rest {
                [Token::Word(word), Token::Quoted(value), rest @ ..]
                    if word.eq_ignore_ascii_case("value") =>
                {
                    (Some(value.clone()), rest)
                }
                _ => (None, rest),
            };
            let gone = match rest {
                [] => false,
                [Token::Word(gone)] if gone.eq_ignore_ascii_case("gone") => true,
                _ => return usage(form),
            };
            Command::Wait {
                target: target_of(target)?,
                value,
                gone,
            }
        }
        "alert" => match rest {
            [Token::Word(word)] if word.eq_ignore_ascii_case("accept") => {
                Command::Alert(AlertAnswer::Accept)
            }
            [Token::Word(word)] if word.eq_ignore_ascii_case("dismiss") => {
                Command::Alert(AlertAnswer::Dismiss)
            }
            [Token::Quoted(label)] if !label.trim().is_empty() => {
                Command::Alert(AlertAnswer::Button(label.clone()))
            }
            _ => return usage("alert accept, alert dismiss or alert \"<button label>\""),
        },
        // A bundle identifier needs no quotes: it holds no spaces.
        "launch" => match rest {
            [Token::Quoted(app) | Token::Word(app)] if !app.trim().is_empty() => {
                Command::Launch(app.trim().to_owned())
            }
            _ => return usage("launch \"<bundle id or app name>\""),
        },
        "done" => match rest {
            [Token::Quoted(answer)] => Command::Done(answer.clone()),
            _ => return usage("done \"<answer>\""),
        },
        "handoff" => match rest {
            [Token::Quoted(reason)] => Command::Handoff(reason.clone()),
            _ => return usage("handoff \"<reason>\""),
        },
        _ if !is_plain_word(&verb) => {
            return Err("is not a command: it does not start with one".into());
        }
        _ => {
            return Err(format!(
                "is not a command: {} is not one of the commands",
                quote(&shorten(&verb, 30))
            ));
        }
    };
    Ok(Some(command))
}

/// The line without a leading list marker: `- `, `* `, `• `, `1. ` or `1) `.
fn strip_marker(line: &str) -> &str {
    for bullet in ["- ", "* ", "• "] {
        if let Some(rest) = line.strip_prefix(bullet) {
            return rest.trim_start();
        }
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0
        && let Some(rest) = line[digits..]
            .strip_prefix(". ")
            .or_else(|| line[digits..].strip_prefix(") "))
    {
        return rest.trim_start();
    }
    line
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Word(String),
    Quoted(String),
}

/// Splits a line into words and double-quoted strings.
fn tokens(line: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        if c == '"' {
            chars.next();
            let mut text = String::new();
            loop {
                match chars.next() {
                    None => return Err("has a quote that is never closed".into()),
                    Some('"') => break,
                    Some('\\') => match chars.next() {
                        Some('"') => text.push('"'),
                        Some('\\') => text.push('\\'),
                        Some('n') => text.push('\n'),
                        Some(other) => {
                            return Err(format!(
                                "has \\{other} in quotes; the escapes are \\\", \\\\ and \\n"
                            ));
                        }
                        None => return Err("has a quote that is never closed".into()),
                    },
                    Some(other) => text.push(other),
                }
            }
            if chars.peek().is_some_and(|c| !c.is_whitespace()) {
                return Err("has text right after a closing quote".into());
            }
            tokens.push(Token::Quoted(text));
        } else {
            let mut word = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                if c == '"' {
                    return Err("has a quote inside a word".into());
                }
                word.push(c);
                chars.next();
            }
            tokens.push(Token::Word(word));
        }
    }
    Ok(tokens)
}

fn target_of(token: &Token) -> Result<Target, String> {
    match token {
        Token::Quoted(label) if label.trim().is_empty() => Err("has an empty label".into()),
        Token::Quoted(label) => Ok(Target::Label(label.clone())),
        Token::Word(word) if crate::ax_refs::is_element_ref(word) => Ok(Target::Ref(word.clone())),
        Token::Word(word) if word.len() > 1 && word.starts_with('#') => {
            Ok(Target::Identifier(word[1..].to_owned()))
        }
        Token::Word(word) => Err(format!(
            "names {} as a target; a target is #identifier, @eN or a \"label\" in double quotes",
            quote(&shorten(word, 30))
        )),
    }
}

/// `text` in double quotes, with the escapes the reader takes.
pub fn quote(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for c in text.chars() {
        match c {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

/// A line that could not be read, as a refusal quotes it: whole when it starts with a command
/// that types nothing, and otherwise only its first word, since the rest may hold a password.
pub(crate) fn shown_line(raw: &str, limit: usize) -> String {
    let line = strip_marker(raw.trim());
    let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    match word.to_ascii_lowercase().as_str() {
        "tap" | "back" | "hide_keyboard" | "scroll" | "wait" | "alert" | "launch" | "done"
        | "handoff" => shorten(line, limit),
        _ if !is_plain_word(word) => "…".into(),
        _ if rest.is_empty() => shorten(word, limit),
        _ => format!("{} …", shorten(word, limit)),
    }
}

/// Whether a word reads as the name of a command. Anything else may be part of typed text.
fn is_plain_word(word: &str) -> bool {
    !word.is_empty() && word.chars().all(|c| c.is_alphabetic() || c == '_')
}

fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut short: String = text.chars().take(limit - 1).collect();
    short.push('…');
    short
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(line: &str) -> Command {
        parse_line(line).unwrap().unwrap()
    }

    fn label(text: &str) -> Target {
        Target::Label(text.into())
    }

    #[test]
    fn every_command_reads() {
        assert_eq!(
            one("tap #continue"),
            Command::Tap(Target::Identifier("continue".into()))
        );
        assert_eq!(
            one("fill #email \"someone@example.com\""),
            Command::Fill(
                Target::Identifier("email".into()),
                "someone@example.com".into()
            )
        );
        assert_eq!(one("type \"hello\""), Command::Type("hello".into()));
        assert_eq!(one("back"), Command::Back);
        assert_eq!(one("hide_keyboard"), Command::HideKeyboard);
        assert_eq!(
            one("scroll down"),
            Command::Scroll {
                direction: Direction::Down,
                until: None
            }
        );
        assert_eq!(
            one("scroll up until \"Privacy\""),
            Command::Scroll {
                direction: Direction::Up,
                until: Some(label("Privacy"))
            }
        );
        assert_eq!(
            one("scroll left until #card_3"),
            Command::Scroll {
                direction: Direction::Left,
                until: Some(Target::Identifier("card_3".into()))
            }
        );
        assert_eq!(
            one("scroll right"),
            Command::Scroll {
                direction: Direction::Right,
                until: None
            }
        );
        assert_eq!(
            one("wait \"Welcome\""),
            Command::Wait {
                target: label("Welcome"),
                value: None,
                gone: false
            }
        );
        assert_eq!(
            one("wait #save value \"Saved\""),
            Command::Wait {
                target: Target::Identifier("save".into()),
                value: Some("Saved".into()),
                gone: false
            }
        );
        assert!(parse_line("wait #save state \"checked\"").is_err());
        assert!(parse_line("wait #save value Saved").is_err());
        assert_eq!(
            one("wait #spinner gone"),
            Command::Wait {
                target: Target::Identifier("spinner".into()),
                value: None,
                gone: true
            }
        );
        assert_eq!(one("alert accept"), Command::Alert(AlertAnswer::Accept));
        assert_eq!(one("alert dismiss"), Command::Alert(AlertAnswer::Dismiss));
        assert_eq!(
            one("alert \"Don't Allow\""),
            Command::Alert(AlertAnswer::Button("Don't Allow".into()))
        );
        assert_eq!(
            one("launch \"com.example.notes\""),
            Command::Launch("com.example.notes".into())
        );
        assert_eq!(
            one("launch com.example.notes"),
            Command::Launch("com.example.notes".into())
        );
        assert_eq!(one("launch \"Notes\""), Command::Launch("Notes".into()));
        assert_eq!(one("done \"It is 42\""), Command::Done("It is 42".into()));
        assert_eq!(
            one("handoff \"Face ID\""),
            Command::Handoff("Face ID".into())
        );
    }

    #[test]
    fn the_three_target_forms() {
        assert_eq!(
            one("tap #a.b-c_d"),
            Command::Tap(Target::Identifier("a.b-c_d".into()))
        );
        assert_eq!(one("tap @e12"), Command::Tap(Target::Ref("@e12".into())));
        assert_eq!(one("tap \"Sign In\""), Command::Tap(label("Sign In")));
        // A quoted text that looks like another form is still a label.
        assert_eq!(one("tap \"#tag\""), Command::Tap(label("#tag")));
        assert_eq!(one("tap \"@e3\""), Command::Tap(label("@e3")));
        assert!(
            parse_line("tap Continue")
                .unwrap_err()
                .contains("as a target")
        );
        assert!(parse_line("tap #").unwrap_err().contains("as a target"));
        assert!(parse_line("tap @e").unwrap_err().contains("as a target"));
        assert!(parse_line("tap \"\"").unwrap_err().contains("empty label"));
        assert!(
            parse_line("tap \"Sign\" \"In\"")
                .unwrap_err()
                .contains("tap <target>")
        );
    }

    #[test]
    fn quotes_take_three_escapes() {
        assert_eq!(
            one(r#"fill #bio "She said \"hi\"\nC:\\temp""#),
            Command::Fill(
                Target::Identifier("bio".into()),
                "She said \"hi\"\nC:\\temp".into()
            )
        );
        assert_eq!(
            one(r#"type "  spaced  ""#),
            Command::Type("  spaced  ".into())
        );
        assert_eq!(one(r#"type """#), Command::Type(String::new()));
        assert!(parse_line(r#"type "a\tb""#).unwrap_err().contains("\\t"));
        assert!(
            parse_line(r#"type "open"#)
                .unwrap_err()
                .contains("never closed")
        );
        assert!(
            parse_line(r#"type "a"b"#)
                .unwrap_err()
                .contains("after a closing quote")
        );
        assert!(
            parse_line(r#"tap ab"c""#)
                .unwrap_err()
                .contains("inside a word")
        );
        // Writing a command back out round-trips through the reader.
        for line in [
            r#"fill #bio "She said \"hi\"\nC:\\temp""#,
            "scroll down until @e4",
            "wait \"Loading\" gone",
            "alert \"OK\"",
        ] {
            let command = one(line);
            assert_eq!(one(&command.to_string()), command, "{line}");
        }
    }

    #[test]
    fn noise_around_the_commands_is_ignored() {
        let text = "```text\n\n- tap #one\n2. tap #two\n3) tap #three\n* back\n• hide_keyboard\n  TAP #four  \n```\n";
        let lines = parse("run_steps", text).unwrap();
        let commands: Vec<String> = lines.iter().map(|l| l.command.to_string()).collect();
        assert_eq!(
            commands,
            [
                "tap #one",
                "tap #two",
                "tap #three",
                "back",
                "hide_keyboard",
                "tap #four"
            ]
        );
        // Numbers count every line, so they point at what the writer sees.
        let numbers: Vec<usize> = lines.iter().map(|l| l.number).collect();
        assert_eq!(numbers, [3, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn a_line_that_is_not_a_command_refuses_the_whole_text() {
        let error = parse(
            "run_steps",
            "tap #one\nplease tap the button\ntap #two\nscroll sideways",
        )
        .unwrap_err();
        let ToolFailure::Invalid(message) = error else {
            panic!("a refusal is an invalid call");
        };
        assert!(message.starts_with("run_steps: line 2 (\"please …\") is not a command: \"please\" is not one of the commands; line 4 (\"scroll sideways\") is not a scroll command: write scroll <down|up|left|right> [until <target>]."), "{message}");
        assert!(
            message.contains("The commands are: tap <target>; fill"),
            "{message}"
        );
        assert!(message.ends_with("Nothing was done."), "{message}");
        assert!(
            parse("run_steps", "\n```\n```\n")
                .unwrap_err()
                .to_string()
                .contains("holds no command")
        );
        assert!(
            parse("run_steps", &"back\n".repeat(MAX_COMMANDS + 1))
                .unwrap_err()
                .to_string()
                .contains("at most 100")
        );
        assert!(
            parse_line("back now")
                .unwrap_err()
                .contains("takes nothing")
        );
        assert!(
            parse_line("alert maybe")
                .unwrap_err()
                .contains("alert accept")
        );
        assert!(
            parse_line("wait #x soon")
                .unwrap_err()
                .contains("wait <target> [value \"<text>\"] [gone]")
        );
        assert!(
            parse_line("\"tap\" #x")
                .unwrap_err()
                .contains("does not start")
        );
    }
}
