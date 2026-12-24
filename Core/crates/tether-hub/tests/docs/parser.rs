//! Finds the commands the guides tell a person to type, so a test can ask a program whether it
//! knows each one. It is shared by the tests of the three command-line programs (each includes
//! this file with `#[path]`), and it is not a test target of its own.

use std::path::{Path, PathBuf};

/// One command line in a fenced code block of a guide.
pub struct Typed {
    pub file: String,
    pub line: usize,
    /// The words, quotes removed. The first is the program.
    pub words: Vec<String>,
}

impl Typed {
    pub fn at(&self, word: &str) -> String {
        format!(
            "{}:{}: `{word}` in `{}`",
            self.file,
            self.line,
            self.words.join(" ")
        )
    }
}

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap()
}

/// `README.md` and every guide in `docs/`.
fn guides() -> Vec<PathBuf> {
    let root = repository();
    let mut files = vec![root.join("README.md")];
    let mut found: Vec<_> = std::fs::read_dir(root.join("docs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "md"))
        .collect();
    found.sort();
    files.extend(found);
    files
}

/// The words of a shell command line: split at spaces outside quotes, quotes removed. The line
/// ends at a pipe, a redirection, `&&`, `;` or a comment outside quotes.
fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    let mut characters = line.chars().peekable();
    while let Some(c) = characters.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => word.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                started = true;
            }
            (None, '\\') => {
                if let Some(next) = characters.next() {
                    word.push(next);
                    started = true;
                }
            }
            (None, '#') if !started && word.is_empty() => break,
            (None, '|' | '>' | '<' | ';') => break,
            (None, '&') if characters.peek() == Some(&'&') => break,
            (None, c) if c.is_whitespace() => {
                if started || !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            (None, c) => word.push(c),
        }
    }
    if started || !word.is_empty() {
        words.push(word);
    }
    words
}

/// Every command typed in a fenced code block that starts with `program`, after an optional
/// `$ ` prompt. A line that ends in a backslash continues on the next one.
pub fn typed(program: &str) -> Vec<Typed> {
    let root = repository();
    let mut found = Vec::new();
    for path in guides() {
        let text = std::fs::read_to_string(&path).unwrap();
        let file = path.strip_prefix(&root).unwrap().display().to_string();
        let mut inside = false;
        let mut pending: Option<(usize, String)> = None;
        for (index, line) in text.lines().enumerate() {
            if line.trim_start().starts_with("```") {
                inside = !inside;
                pending = None;
                continue;
            }
            if !inside {
                continue;
            }
            let mut text = line.trim().trim_start_matches("$ ").to_owned();
            let number = match pending.take() {
                Some((number, earlier)) => {
                    text = format!("{earlier} {text}");
                    number
                }
                None => index + 1,
            };
            if let Some(stem) = text.strip_suffix('\\') {
                pending = Some((number, stem.trim_end().to_owned()));
                continue;
            }
            if text.split_whitespace().next() != Some(program) {
                continue;
            }
            found.push(Typed {
                file: file.clone(),
                line: number,
                words: words(&text),
            });
        }
    }
    found
}

/// Every `--option` named in `text`, without a `=value` or trailing punctuation.
pub fn options_in(text: &str) -> Vec<String> {
    let mut options = Vec::new();
    for word in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
        if let Some(name) = word.strip_prefix("--")
            && name.starts_with(|c: char| c.is_ascii_alphabetic())
        {
            options.push(format!("--{}", name.trim_end_matches('-')));
        }
    }
    options.sort();
    options.dedup();
    options
}

/// What a program says about itself for `arguments`: its standard output and error together.
pub fn say(binary: &str, arguments: &[&str]) -> String {
    let answer = std::process::Command::new(binary)
        .args(arguments)
        .env_clear()
        .output()
        .unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&answer.stdout),
        String::from_utf8_lossy(&answer.stderr)
    )
}

/// Checks every typed command of `program` against its own help: the first word that is not an
/// option (or an option's value) must be in `commands`, and each `--option` must be named in the
/// main help or in the help of that command (`binary <command> --help`). `commands` is read
/// from the main help by the caller, because each program lists its commands its own way.
/// An option is also accepted when the program's main help names it, which is all a program
/// whose per-command help lists no options can offer. `service` takes the options of the
/// command the service runs, so those count too.
pub fn check(program: &str, binary: &str, commands: &[String]) -> Vec<String> {
    let main = say(binary, &["--help"]);
    let mut help: std::collections::HashMap<String, Vec<String>> = Default::default();
    let mut problems = Vec::new();
    for line in typed(program) {
        let mut words = line.words.iter().skip(1).peekable();
        let mut command = None;
        while let Some(word) = words.next() {
            if word.starts_with('-') {
                // An option's value is the next word unless that is a command or another option.
                if !word.contains('=')
                    && let Some(next) = words.peek()
                    && !next.starts_with('-')
                    && !commands.contains(next)
                {
                    words.next();
                }
                continue;
            }
            command = Some(word.clone());
            break;
        }
        if let Some(command) = &command
            && !commands.contains(command)
        {
            problems.push(format!(
                "{} is not a command in `{program} --help`",
                line.at(command)
            ));
            continue;
        }
        let known = command.as_ref().map(|command| {
            help.entry(command.clone())
                .or_insert_with(|| options_in(&say(binary, &[command, "--help"])))
        });
        let mut known: Vec<String> = known.cloned().unwrap_or_default();
        if command.as_deref() == Some("service") {
            // A hub that this Mac joins (`--join`) also takes the options of `serve`.
            let runs: &[&str] = match line.words.iter().any(|word| word == "hub") {
                true => &["hub", "serve"],
                false => &["serve"],
            };
            for run in runs.iter().filter(|run| commands.iter().any(|c| c == *run)) {
                known.extend(options_in(&say(binary, &[run, "--help"])));
            }
        }
        if let ("tether-fleet", Some("device"), Some(verb)) =
            (program, command.as_deref(), words.next())
            && !verb.starts_with('-')
        {
            // Some commands for a held device have options and a help of their own.
            known.extend(options_in(&say(binary, &["device", verb, "--help"])));
        }
        let from_main = options_in(&main);
        for word in &line.words {
            // What follows a bare `--` belongs to the command the line runs, not to the program.
            if word == "--" {
                break;
            }
            let Some(name) = word.strip_prefix("--") else {
                continue;
            };
            let name = format!("--{}", name.split('=').next().unwrap());
            if name == "--help" || name == "--" || !name.starts_with("--") || name.len() < 3 {
                continue;
            }
            if !known.contains(&name) && !from_main.contains(&name) {
                problems.push(format!(
                    "{} is not an option in `{program} --help`",
                    line.at(&name)
                ));
            }
        }
    }
    problems
}
