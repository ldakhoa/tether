use super::{
    Converter, Environment, Failure, MAX_STEPS, Node, Result, Step, UNREADABLE, files, safe_name,
    variables,
};
use serde_json::{Map, Value, json};

pub(super) const CONDITIONAL: Failure = Failure(
    "conditional",
    "Hooks, conditionals and unbounded loops cannot be replayed as a fixed sequence.",
);
pub(super) const APP: Failure = Failure(
    "unsupported-option",
    "Use the exact appId declared in the root flow.",
);
const OPTION: Failure = Failure(
    "unsupported-option",
    "An option or value has no equivalent in the native flow.",
);
const SELECTOR: Failure = Failure(
    "selector",
    "Use a literal label or identifier, without position, state, index or pattern matching.",
);
const CHECKED: Failure = Failure(
    "selector",
    "Use a boolean value for checked, either true or false.",
);
const VARIABLE: Failure = Failure(
    "unresolved-variable",
    "A subflow path cannot contain variables.",
);
const SCRIPT: Failure = Failure("script", "Scripts are never executed by the importer.");
const UNSUPPORTED: Failure = Failure(
    "no-step",
    "No equivalent step can preserve this command's behavior.",
);

fn integer(value: &Value) -> Result<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse().ok())
        .ok_or(OPTION)
}

fn literal(value: &Value, label: bool) -> Result<String> {
    let source = variables::scalar(value).map_err(|_| SELECTOR)?;
    let plain = label && !source.contains('\\');
    let mut chars = source.chars();
    let mut output = String::new();
    while let Some(part) = chars.next() {
        match part {
            '\\' => output.push(
                chars
                    .next()
                    .filter(char::is_ascii_punctuation)
                    .ok_or(SELECTOR)?,
            ),
            '*' | '[' | ']' | '{' | '}' | '^' | '$' | '|' => return Err(SELECTOR),
            '?' | '(' | ')' | '+' if !plain => return Err(SELECTOR),
            _ => output.push(part),
        }
    }
    if output.trim().is_empty() {
        return Err(SELECTOR);
    }
    Ok(output)
}

fn selector(value: Value, millis: u64, notices: &mut Vec<&'static str>) -> Result<Value> {
    if !(1..=600_000).contains(&millis) {
        return Err(OPTION);
    }
    let mut fields = if let Value::Object(map) = value {
        map
    } else {
        Map::from_iter([("text".into(), value)])
    };
    let mut target = json!({"within": millis as f64 / 1000.0});
    if let Some(label) = fields.remove("text") {
        target["label"] = Value::String(literal(&label, true)?);
        target["exact"] = json!(true);
        notices.push("Requires an exact accessibility label, not a hint or a pattern.");
    }
    if let Some(id) = fields.remove("id") {
        target["id"] = Value::String(literal(&id, false)?);
        notices.push("Android may require the full package-qualified resource ID.");
    }
    if !fields.is_empty() || target.get("label").is_none() && target.get("id").is_none() {
        return Err(SELECTOR);
    }
    Ok(target)
}

fn visible(mut value: Value, millis: u64, notices: &mut Vec<&'static str>) -> Result<Value> {
    let checked = value
        .as_object_mut()
        .and_then(|fields| fields.remove("checked"));
    let mut target = selector(value, millis, notices)?;
    if let Some(state) = checked {
        target["checked"] = json!(state.as_bool().ok_or(CHECKED)?);
    }
    Ok(json!({"visible":target}))
}

fn percent(value: &Value) -> Result<[f64; 2]> {
    let (horizontal, vertical) = value
        .as_str()
        .and_then(|text| text.split_once(','))
        .ok_or(OPTION)?;
    let coordinate = |component: &str| {
        let number = component
            .trim()
            .strip_suffix('%')
            .ok_or(OPTION)?
            .parse::<f64>()
            .map_err(|_| OPTION)?;
        if !(0.0..=100.0).contains(&number) {
            return Err(OPTION);
        }
        Ok(number / 100.0)
    };
    Ok([coordinate(horizontal)?, coordinate(vertical)?])
}

fn swipe(fields: &mut Map<String, Value>) -> Result<Value> {
    let (from, to) = if let Some(direction) = fields.remove("direction") {
        match direction
            .as_str()
            .ok_or(OPTION)?
            .to_ascii_lowercase()
            .as_str()
        {
            "up" => ([0.5, 0.8], [0.5, 0.2]),
            "down" => ([0.5, 0.2], [0.5, 0.8]),
            "left" => ([0.8, 0.5], [0.2, 0.5]),
            "right" => ([0.2, 0.5], [0.8, 0.5]),
            _ => return Err(OPTION),
        }
    } else {
        (
            percent(&fields.remove("start").ok_or(OPTION)?)?,
            percent(&fields.remove("end").ok_or(OPTION)?)?,
        )
    };
    let duration = fields
        .remove("duration")
        .as_ref()
        .map(integer)
        .transpose()?
        .unwrap_or(400);
    Ok(json!({"swipe":{"from":from,"to":to,"duration_ms":duration}}))
}

impl Converter {
    pub(super) fn walk(&mut self, body: &[Node], env: &Environment, counting: bool, depth: usize) {
        for node in body {
            if self.stopped {
                break;
            }
            self.visits += 1;
            self.visited_bytes += node.size;
            if self.visits > 50_000
                || self.visited_bytes > 32 * 1024 * 1024
                || depth + self.via.len() > 24
            {
                self.stop(node.line);
                break;
            }
            let Some((name, argument)) = node.command() else {
                if !counting {
                    self.gap("command", node.line, UNREADABLE, "");
                }
                continue;
            };
            let assertion = matches!(
                name,
                "assertVisible" | "assertNotVisible" | "assertTrue" | "extendedWaitUntil"
            );
            self.assertions += usize::from(assertion);
            let result = if matches!(name, "repeat" | "runFlow" | "retry") {
                self.nested(name, argument, node.line, env, counting, depth)
            } else if counting {
                if name == "inputText"
                    && let Some(value) = argument
                {
                    let _ = env.input(&value.get("text").unwrap_or(value).value(), &mut self.usage);
                }
                continue;
            } else {
                self.command(name, argument, node.line, env)
            };
            match result {
                Ok(()) if assertion && !self.stopped => self.converted += 1,
                Err(super::LIMIT) => self.stop(node.line),
                Err(error) if !counting => {
                    let document = &self.documents[self.stack.last().unwrap()];
                    let source = document.excerpt(node);
                    let clean = source
                        .trim_start()
                        .strip_prefix("- ")
                        .is_some_and(|text| text.starts_with(name))
                        && safe_name(name) == name
                        && !source.contains(['#', '$', '[', ']'])
                        && !source.contains("env:")
                        && !source.contains("inputText:")
                        && !matches!(
                            name,
                            "inputText"
                                | "launchApp"
                                | "openLink"
                                | "runScript"
                                | "evalScript"
                                | "assertTrue"
                                | "runFlow"
                                | "repeat"
                                | "retry"
                        );
                    let text = if clean {
                        source
                    } else {
                        format!("- {}: …", safe_name(name))
                    };
                    self.gap(name, node.line, error, &text);
                }
                _ => (),
            }
        }
    }

    fn nested(
        &mut self,
        name: &str,
        argument: Option<&Node>,
        line: usize,
        env: &Environment,
        counting: bool,
        depth: usize,
    ) -> Result<()> {
        let node = argument.ok_or(UNREADABLE)?;
        let file = if name == "runFlow" {
            node.text().or_else(|| node.get("file")?.text())
        } else {
            None
        };
        let body = node.get("commands").and_then(Node::list);
        let mut scope = env.clone();
        let mut times = 1;
        let options = (|| {
            if name == "retry" {
                return Err(UNSUPPORTED);
            }
            if node.get("when").is_some() || node.get("while").is_some() {
                return Err(CONDITIONAL);
            }
            for (key, value) in node.fields().unwrap_or_default() {
                match (name, key.as_str()) {
                    (_, "commands") | ("runFlow", "file") => (),
                    ("runFlow", "env") => scope.extend(value.value())?,
                    ("repeat", "times") => {
                        let mut count = value.value();
                        env.resolve(&mut count, &mut self.usage)?;
                        let count = integer(&count)?;
                        if !(1..=100).contains(&count) {
                            return Err(OPTION);
                        }
                        times = count;
                    }
                    (_, "optional") if value.value() == false => {
                        if !counting {
                            self.removed(key, value.line);
                        }
                    }
                    _ => return Err(OPTION),
                }
            }
            if name == "repeat" && (node.get("times").is_none() || body.is_none()) {
                return Err(OPTION);
            }
            if file.is_some() == body.is_some()
                || node.get("file").is_some() && file.is_none()
                || node.get("commands").is_some() && body.is_none()
            {
                return Err(OPTION);
            }
            Ok(())
        })();
        let count_only = counting || options.is_err();
        if name == "runFlow" {
            self.via.push(json!({"file":self.stack.last(),"line":line}));
        }
        let result = if let Some(body) = body {
            for _ in 0..times {
                self.walk(body, &scope, count_only, depth + 1);
                if self.stopped {
                    break;
                }
            }
            Ok(())
        } else if let Some(file) = file {
            if file.contains("${") {
                Err(VARIABLE)
            } else if let Some(path) = files::subflow(self.stack.last().unwrap(), file) {
                self.file(&path, scope, count_only);
                Ok(())
            } else {
                Err(UNREADABLE)
            }
        } else {
            Err(UNREADABLE)
        };
        if name == "runFlow" {
            self.via.pop();
        }
        options.and(result)
    }

    fn command(
        &mut self,
        name: &str,
        argument: Option<&Node>,
        line: usize,
        env: &Environment,
    ) -> Result<()> {
        let mut value = argument.map(Node::value).unwrap_or(Value::Null);
        let mut notices = Vec::new();
        match name {
            "evalScript" | "runScript" | "assertTrue" => return Err(SCRIPT),
            "assertNotVisible" => return Err(UNSUPPORTED),
            "inputText" => {
                let input = if let Some(fields) = value.as_object_mut() {
                    let input =
                        env.input(&fields.remove("text").ok_or(OPTION)?, &mut self.usage)?;
                    if let Some(optional) = fields.remove("optional") {
                        if optional != false {
                            return Err(OPTION);
                        }
                        self.removed(
                            "optional",
                            argument
                                .and_then(|node| node.get("optional"))
                                .map_or(line, |node| node.line),
                        );
                    }
                    if !fields.is_empty() {
                        return Err(OPTION);
                    }
                    input
                } else {
                    env.input(&value, &mut self.usage)?
                };
                return self.emit(json!({"type":input}), line, &[]);
            }
            _ => env.resolve(&mut value, &mut self.usage)?,
        }
        let mut fields = value
            .as_object_mut()
            .map(std::mem::take)
            .unwrap_or_default();
        let app = self.app.clone();
        let mut remove = |key: &str| {
            let origin = argument
                .and_then(|node| node.get(key))
                .map_or(line, |node| node.line);
            self.removed(key, origin);
        };
        if let Some(optional) = fields.remove("optional") {
            if optional != false {
                return Err(OPTION);
            }
            remove("optional");
        }
        for key in ["waitForAnimationToEnd", "retryTapIfNoChange"] {
            if let Some(setting) = fields.remove(key) {
                if !setting.is_boolean() {
                    return Err(OPTION);
                }
                remove(key);
            }
        }
        let timeout = |fields: &mut Map<String, Value>, default| {
            fields
                .remove("timeout")
                .as_ref()
                .map(integer)
                .transpose()
                .map(|time| time.unwrap_or(default))
        };
        let mut clear = None;
        let mut repeats = 1;
        let step = match name {
            "launchApp" | "clearState" => {
                let app = app.as_ref().ok_or(APP)?;
                if !value.is_null() && !value.is_object() && value != *app {
                    return Err(APP);
                }
                if fields.remove("appId").is_some_and(|target| target != *app) {
                    return Err(APP);
                }
                if name == "clearState" {
                    json!({"clear_state":app})
                } else {
                    if let Some(stop) = fields.remove("stopApp") {
                        if stop != true {
                            return Err(OPTION);
                        }
                        remove("stopApp");
                    }
                    if let Some(reset) = fields.remove("clearState") {
                        match reset.as_bool() {
                            Some(true) => clear = Some(json!({"clear_state":app})),
                            Some(false) => remove("clearState"),
                            None => return Err(OPTION),
                        }
                    }
                    let mut launch = json!({"bundle_id":app,"terminate_running":true});
                    if let Some(arguments) = fields.remove("arguments") {
                        if !arguments.is_object() {
                            return Err(OPTION);
                        }
                        launch["arguments"] = arguments;
                    }
                    notices.push("Permissions are not granted automatically. Check for system prompts on replay.");
                    json!({"launch":launch})
                }
            }
            "tapOn" | "longPressOn" | "assertVisible" => {
                let within = timeout(&mut fields, 17_000)?;
                let target = if value.is_object() {
                    Value::Object(std::mem::take(&mut fields))
                } else {
                    value
                };
                match name {
                    "assertVisible" => visible(target, within, &mut notices)?,
                    "tapOn" => json!({"tap":selector(target, within, &mut notices)?}),
                    _ => {
                        json!({"long_press":{"target":selector(target, within, &mut notices)?,"duration_ms":3000}})
                    }
                }
            }
            "extendedWaitUntil" => {
                if fields.contains_key("notVisible") {
                    return Err(UNSUPPORTED);
                }
                let within = timeout(&mut fields, 17_000)?;
                visible(
                    fields.remove("visible").ok_or(SELECTOR)?,
                    within,
                    &mut notices,
                )?
            }
            "scrollUntilVisible" => {
                let within = timeout(&mut fields, 20_000)?;
                for (key, default) in [
                    ("visibilityPercentage", json!(100)),
                    ("centerElement", json!(false)),
                ] {
                    if let Some(setting) = fields.remove(key) {
                        if setting != default {
                            return Err(OPTION);
                        }
                        remove(key);
                    }
                }
                if fields.remove("speed").is_some() {
                    remove("speed");
                }
                let direction = fields.remove("direction").unwrap_or(json!("down"));
                let direction = direction.as_str().ok_or(OPTION)?.to_ascii_lowercase();
                let target = selector(
                    fields.remove("element").ok_or(SELECTOR)?,
                    within,
                    &mut notices,
                )?;
                notices.push("Scrolling may stop when the center is reachable but part of the element is clipped.");
                json!({"scroll":{"direction":direction,"until":target}})
            }
            "back" | "scroll" if value.is_null() || value.is_object() => json!(name),
            "setOrientation" if value == "PORTRAIT" => json!({"rotate":"portrait"}),
            "openLink" if value.is_string() => json!({"open_url":value}),
            "pressKey" => match value.as_str() {
                Some("Enter" | "Backspace" | "Tab") => {
                    json!({"key":value.as_str().unwrap().to_ascii_lowercase()})
                }
                _ => return Err(OPTION),
            },
            "eraseText" => {
                repeats = if value.is_null() || value.is_object() {
                    fields
                        .remove("charactersToErase")
                        .as_ref()
                        .map(integer)
                        .transpose()?
                        .unwrap_or(50)
                } else {
                    integer(&value)?
                };
                if !(1..=MAX_STEPS as u64).contains(&repeats) {
                    return Err(OPTION);
                }
                json!({"key":"backspace"})
            }
            "swipe" => swipe(&mut fields)?,
            "setOrientation" | "back" | "scroll" | "openLink" => return Err(OPTION),
            _ => return Err(UNSUPPORTED),
        };
        if !fields.is_empty() {
            return Err(OPTION);
        }
        Step::parse(step.clone()).map_err(|_| OPTION)?;
        if let Some(clear) = clear {
            self.emit(clear, line, &[])?;
        }
        for _ in 0..repeats {
            self.emit(step.clone(), line, &notices)?;
        }
        Ok(())
    }

    fn emit(&mut self, step: Value, line: usize, notices: &[&str]) -> Result<()> {
        if self.steps >= MAX_STEPS {
            self.stop(line);
            return Err(super::LIMIT);
        }
        self.steps += 1;
        let mut item = json!({"kind":"step","step":step,"origin":self.origin(line)});
        if !notices.is_empty() {
            item["detail"] = json!(notices.join(" "));
        }
        self.push(item);
        Ok(())
    }
}
