use super::{Failure, Result};
use crate::flow::format::validate_name;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Clone, Default)]
pub(super) struct Environment(BTreeMap<String, Binding>);

#[derive(Clone)]
struct Binding {
    source: String,
    value: Option<Arc<str>>,
    dependencies: Arc<BTreeSet<String>>,
}

#[derive(Default)]
pub(super) struct Usage {
    secrets: BTreeMap<String, Option<Arc<str>>>,
    public: BTreeSet<String>,
    private: BTreeSet<String>,
    expanded: usize,
}

impl Usage {
    pub fn conflict(&self) -> bool {
        !self.private.is_disjoint(&self.public)
    }
}

fn variable() -> Failure {
    Failure(
        "unresolved-variable",
        "Supply a public variable or use one whole variable for private text.",
    )
}

fn expression() -> Failure {
    Failure("script", "Expressions are not executed during import.")
}

fn reference(text: &str) -> Option<&str> {
    let name = text.strip_prefix("${")?.strip_suffix('}')?.trim();
    validate_name(name).ok()?;
    Some(name)
}

fn fallback(text: &str) -> Option<(&str, &str)> {
    let (name, default) = text
        .strip_prefix("${")?
        .strip_suffix('}')?
        .split_once("||")?;
    validate_name(name.trim()).ok()?;
    let default = default.trim();
    let quote = default.chars().next()?;
    if !matches!(quote, '\'' | '"') {
        return None;
    }
    let value = default.strip_prefix(quote)?.strip_suffix(quote)?;
    (!value.contains([quote, '\\']) && !value.contains("${")).then_some((name.trim(), value))
}

pub(super) fn scalar(value: &Value) -> Result<String> {
    match value {
        Value::String(text) if !text.contains('\0') => Ok(text.clone()),
        Value::Bool(_) | Value::Number(_) => Ok(value.to_string()),
        _ => Err(variable()),
    }
}

impl Environment {
    pub fn cli(pairs: &[String]) -> std::result::Result<Self, String> {
        let mut environment = Self::default();
        for pair in pairs {
            let (key, value) = pair.split_once('=').ok_or("Use --env NAME=value.")?;
            validate_name(key)?;
            if key.len() > 256 || value.contains("${") || value.len() > 65536 {
                return Err("Use a literal public --env value up to 64 KiB.".into());
            }
            environment.0.insert(
                key.into(),
                Binding {
                    source: key.into(),
                    value: Some(value.into()),
                    dependencies: Arc::default(),
                },
            );
        }
        Ok(environment)
    }

    fn binding(&self, name: &str) -> Binding {
        self.0.get(name).cloned().unwrap_or_else(|| Binding {
            source: name.into(),
            value: None,
            dependencies: Arc::default(),
        })
    }

    pub fn extend(&mut self, fields: Value) -> Result<()> {
        let Value::Object(fields) = fields else {
            return Err(variable());
        };
        if fields.len() > 512 {
            return Err(variable());
        }
        let mut pending = BTreeMap::new();
        for (key, value) in fields {
            validate_name(&key).map_err(|_| variable())?;
            if key.len() > 256 {
                return Err(variable());
            }
            let text = scalar(&value)?;
            pending.insert(key, text);
        }
        let mut bytes = 0;
        while !pending.is_empty() {
            let initial = pending.len();
            for key in pending.keys().cloned().collect::<Vec<_>>() {
                let text = &pending[&key];
                if text.split("${").skip(1).any(|part| {
                    let name = part.split(['}', '|']).next().unwrap_or_default().trim();
                    name != key && pending.contains_key(name)
                }) {
                    continue;
                }
                let literal = |value: &str| Binding {
                    source: key.clone(),
                    value: Some(value.into()),
                    dependencies: Arc::default(),
                };
                let binding = if let Some(name) = reference(text) {
                    self.binding(name)
                } else if let Some((name, default)) = fallback(text) {
                    let current = self.binding(name);
                    if current.value.as_deref().is_none_or(str::is_empty) {
                        literal(default)
                    } else {
                        current
                    }
                } else {
                    let mut usage = Usage::default();
                    let value = self.expand(text, &mut usage)?;
                    Binding {
                        dependencies: Arc::new(usage.public),
                        ..literal(&value)
                    }
                };
                bytes += binding.value.as_deref().map_or(0, str::len);
                if bytes > 1_048_576 {
                    return Err(variable());
                }
                pending.remove(&key);
                self.0.insert(key, binding);
            }
            if pending.len() == initial {
                return Err(variable());
            }
        }
        Ok(())
    }

    pub fn expand(&self, text: &str, usage: &mut Usage) -> Result<String> {
        let mut rest = text;
        let mut expanded = String::new();
        while let Some((prefix, tail)) = rest.split_once("${") {
            let (name, suffix) = tail.split_once('}').ok_or_else(expression)?;
            let key = name.trim();
            validate_name(key).map_err(|_| expression())?;
            let binding = self.0.get(key).ok_or_else(variable)?;
            let value = binding.value.as_deref().ok_or_else(variable)?;
            usage.public.insert(binding.source.clone());
            usage.public.extend(binding.dependencies.iter().cloned());
            expanded.push_str(prefix);
            expanded.push_str(value);
            if expanded.len() > 65536 {
                return Err(variable());
            }
            rest = suffix;
        }
        expanded.push_str(rest);
        if expanded.contains("${") || expanded.contains('\0') || expanded.len() > 65536 {
            return Err(variable());
        }
        usage.expanded += expanded.len();
        if usage.expanded > 8 * 1024 * 1024 {
            return Err(super::LIMIT);
        }
        Ok(expanded)
    }

    pub fn resolve(&self, value: &mut Value, usage: &mut Usage) -> Result<()> {
        match value {
            Value::String(text) => *text = self.expand(text, usage)?,
            Value::Array(items) => {
                for item in items {
                    self.resolve(item, usage)?;
                }
            }
            Value::Object(map) => {
                for item in map.values_mut() {
                    self.resolve(item, usage)?;
                }
            }
            _ => (),
        }
        Ok(())
    }

    pub fn input(&self, value: &Value, usage: &mut Usage) -> Result<Value> {
        let text = scalar(value)?;
        let Some(name) = reference(&text) else {
            if text.contains("${") {
                for part in text.split("${").skip(1) {
                    let key = part.split('}').next().unwrap_or_default().trim();
                    if validate_name(key).is_ok() {
                        let binding = self.binding(key);
                        usage.private.insert(binding.source);
                        usage.private.extend(binding.dependencies.iter().cloned());
                    }
                }
                return Err(variable());
            }
            return Ok(Value::String(text));
        };
        let Binding {
            source,
            value,
            dependencies,
        } = self.binding(name);
        usage.private.insert(source.clone());
        usage.private.extend(dependencies.iter().cloned());
        if source.len() > 256
            || matches!(
                source.as_str(),
                "TETHER_HUB_API_TOKEN"
                    | "TETHER_HUB_API_TOKEN_FILE"
                    | "TETHER_HUB_RUN_TOKEN"
                    | tether_hub_link::administration::TOKEN_VARIABLE
                    | tether_hub_link::administration::TOKEN_FILE_VARIABLE
            )
        {
            return Err(variable());
        }
        if usage
            .secrets
            .get(&source)
            .is_some_and(|previous| *previous != value)
        {
            return Err(Failure(
                "unresolved-variable",
                "One private input name would refer to different values.",
            ));
        }
        usage.secrets.insert(source.clone(), value);
        Ok(serde_json::json!({"secret":source}))
    }
}
