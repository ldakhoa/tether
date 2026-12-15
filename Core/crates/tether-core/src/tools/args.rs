//! Typed access to a `tools/call` argument object. A wrong or missing argument is
//! `ToolFailure::Invalid`, which becomes a JSON-RPC "invalid params" error.

use serde_json::{Map, Value};

use super::ToolFailure;
use crate::model::Point;

pub struct Args<'a> {
    pub tool: &'a str,
    values: &'a Map<String, Value>,
}

impl<'a> Args<'a> {
    pub fn new(tool: &'a str, values: &'a Map<String, Value>) -> Self {
        Self { tool, values }
    }

    pub fn invalid(&self, key: &str, expected: &str) -> ToolFailure {
        ToolFailure::Invalid(format!("{}: \"{key}\" must be {expected}.", self.tool))
    }

    pub fn required_error(&self, key: &str) -> ToolFailure {
        ToolFailure::Invalid(format!("{}: \"{key}\" is required.", self.tool))
    }

    /// A misspelled scope must not silently widen a destructive operation.
    pub(super) fn require_known_fields(&self, properties: &Value) -> Result<(), ToolFailure> {
        if let Some(key) = self
            .values
            .keys()
            .find(|key| properties.get(*key).is_none())
        {
            return Err(ToolFailure::Invalid(format!(
                "{}: unknown argument {key:?}.",
                self.tool
            )));
        }
        Ok(())
    }

    pub fn value(&self, key: &str) -> Option<&'a Value> {
        self.values.get(key).filter(|v| !v.is_null())
    }

    pub fn has(&self, key: &str) -> bool {
        self.value(key).is_some()
    }

    pub fn string(&self, key: &str) -> Result<Option<String>, ToolFailure> {
        match self.value(key) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(self.invalid(key, "a string")),
        }
    }

    /// A string that is present and not empty.
    pub fn non_empty(&self, key: &str) -> Result<Option<String>, ToolFailure> {
        Ok(self.string(key)?.filter(|s| !s.is_empty()))
    }

    pub fn required_string(&self, key: &str) -> Result<String, ToolFailure> {
        self.non_empty(key)?.ok_or_else(|| self.required_error(key))
    }

    /// Models sometimes send numbers as strings, so a numeric string is accepted too.
    pub fn number(&self, key: &str) -> Result<Option<f64>, ToolFailure> {
        let Some(value) = self.value(key) else {
            return Ok(None);
        };
        number_value(value)
            .map(Some)
            .ok_or_else(|| self.invalid(key, "a number"))
    }

    pub fn required_number(&self, key: &str) -> Result<f64, ToolFailure> {
        self.number(key)?.ok_or_else(|| self.required_error(key))
    }

    pub fn int(&self, key: &str, min: i64, max: i64) -> Result<Option<i64>, ToolFailure> {
        let Some(number) = self.number(key)? else {
            return Ok(None);
        };
        if number != number.round() || number < min as f64 || number > max as f64 {
            return Err(self.invalid(key, &format!("a whole number from {min} to {max}")));
        }
        Ok(Some(number as i64))
    }

    pub fn bool(&self, key: &str) -> Result<Option<bool>, ToolFailure> {
        match self.value(key) {
            None => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            Some(Value::String(s)) if s.eq_ignore_ascii_case("true") => Ok(Some(true)),
            Some(Value::String(s)) if s.eq_ignore_ascii_case("false") => Ok(Some(false)),
            Some(_) => Err(self.invalid(key, "true or false")),
        }
    }

    pub fn string_array(&self, key: &str) -> Result<Option<Vec<String>>, ToolFailure> {
        let Some(value) = self.value(key) else {
            return Ok(None);
        };
        let error = || self.invalid(key, "an array of strings");
        let array = value.as_array().ok_or_else(error)?;
        array
            .iter()
            .map(|v| v.as_str().map(str::to_owned).ok_or_else(error))
            .collect::<Result<_, _>>()
            .map(Some)
    }

    /// One of `choices`, ignoring case; returns the spelling from `choices`.
    pub fn choice(
        &self,
        key: &str,
        choices: &[&'static str],
    ) -> Result<Option<&'static str>, ToolFailure> {
        let Some(string) = self.string(key)? else {
            return Ok(None);
        };
        choices
            .iter()
            .find(|c| c.eq_ignore_ascii_case(&string))
            .copied()
            .map(Some)
            .ok_or_else(|| {
                let list: Vec<String> = choices.iter().map(|c| format!("\"{c}\"")).collect();
                self.invalid(key, &format!("one of {}", list.join(", ")))
            })
    }

    /// An array of `{x, y}` points with a length in `min..=max`.
    pub fn points(
        &self,
        key: &str,
        min: usize,
        max: usize,
    ) -> Result<Option<Vec<Point>>, ToolFailure> {
        let Some(value) = self.value(key) else {
            return Ok(None);
        };
        let error = || {
            self.invalid(
                key,
                &format!("an array of {min} to {max} points like {{\"x\": 10, \"y\": 20}}"),
            )
        };
        let array = value.as_array().ok_or_else(error)?;
        if array.len() < min || array.len() > max {
            return Err(error());
        }
        array
            .iter()
            .map(|item| {
                let x = item.get("x").and_then(number_value).ok_or_else(error)?;
                let y = item.get("y").and_then(number_value).ok_or_else(error)?;
                Ok(Point::new(x, y))
            })
            .collect::<Result<_, _>>()
            .map(Some)
    }

    pub fn object_array(&self, key: &str) -> Result<Option<&'a Vec<Value>>, ToolFailure> {
        let Some(value) = self.value(key) else {
            return Ok(None);
        };
        let array = value
            .as_array()
            .ok_or_else(|| self.invalid(key, "an array of objects"))?;
        if array.iter().any(|item| !item.is_object()) {
            return Err(self.invalid(key, "an array of objects"));
        }
        Ok(Some(array))
    }
}

fn number_value(value: &Value) -> Option<f64> {
    let number = match value {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    number.is_finite().then_some(number)
}

/// `~/x` to an absolute path, using `home`.
pub fn expand_tilde(path: &str, home: &std::path::Path) -> String {
    if path == "~" {
        return home.display().to_string();
    }
    match path.strip_prefix("~/") {
        Some(rest) => home.join(rest).display().to_string(),
        None => path.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_and_validates() {
        let values = json!({"n": "12", "f": 1.5, "b": "TRUE", "s": "x", "e": "", "null": null, "arr": ["a"], "pts": [{"x": 1, "y": "2"}, {"x": 3, "y": 4}]});
        let values = values.as_object().unwrap();
        let args = Args::new("t", values);
        assert_eq!(args.number("n").unwrap(), Some(12.0));
        assert_eq!(args.int("n", 0, 20).unwrap(), Some(12));
        assert_eq!(
            args.int("f", 0, 20).unwrap_err().to_string(),
            "t: \"f\" must be a whole number from 0 to 20."
        );
        assert_eq!(args.bool("b").unwrap(), Some(true));
        assert_eq!(args.string("null").unwrap(), None);
        assert_eq!(
            args.required_string("e").unwrap_err().to_string(),
            "t: \"e\" is required."
        );
        assert_eq!(args.string("n").unwrap(), Some("12".into()));
        assert_eq!(
            args.number("s").unwrap_err().to_string(),
            "t: \"s\" must be a number."
        );
        assert_eq!(args.string_array("arr").unwrap(), Some(vec!["a".into()]));
        assert_eq!(args.choice("s", &["X", "y"]).unwrap(), Some("X"));
        assert_eq!(
            args.choice("s", &["a", "b"]).unwrap_err().to_string(),
            "t: \"s\" must be one of \"a\", \"b\"."
        );
        assert_eq!(
            args.points("pts", 2, 5).unwrap().unwrap(),
            vec![Point::new(1.0, 2.0), Point::new(3.0, 4.0)]
        );
        assert!(args.points("pts", 3, 5).is_err());
        assert_eq!(
            expand_tilde("~/a", std::path::Path::new("/Users/me")),
            "/Users/me/a"
        );
    }
}
