//! Input validation with the wording the API has always used (it matches zod's, which the
//! TypeScript runtime reports): every problem at once, each with its path.

use crate::{
    error::{Error, Result},
    time,
};
use serde_json::{json, Map, Value};

pub type Check<T> = std::result::Result<T, String>;
/// `None`: absent. `Some(None)`: explicitly null.
pub type Patch<T> = Option<Option<T>>;

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}
fn expected(what: &str, value: &Value) -> String {
    format!("Invalid input: expected {what}, received {}", kind(value))
}
/// JavaScript string length: UTF-16 units.
pub fn length(text: &str) -> usize {
    text.encode_utf16().count()
}
pub fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

pub fn string(value: &Value) -> Check<String> {
    value.as_str().map(str::to_string).ok_or_else(|| expected("string", value))
}
pub fn text(min: usize, max: usize) -> impl Fn(&Value) -> Check<String> {
    move |value| {
        let text = string(value)?;
        let size = length(&text);
        if size < min {
            Err(format!("Too small: expected string to have >={min} characters"))
        } else if size > max {
            Err(format!("Too big: expected string to have <={max} characters"))
        } else {
            Ok(text)
        }
    }
}
pub fn trimmed(min: usize, max: usize) -> impl Fn(&Value) -> Check<String> {
    move |value| text(min, max)(&Value::String(trim(&string(value)?).to_string()))
}
pub fn title(value: &Value) -> Check<String> {
    trimmed(1, 500)(value)
}
pub fn int(min: i64, max: i64) -> impl Fn(&Value) -> Check<i64> {
    move |value| {
        let number = match value {
            Value::Number(number) => number,
            other => return Err(expected("number", other)),
        };
        let n = number
            .as_i64()
            .or_else(|| number.as_f64().filter(|n| n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0).map(|n| n as i64))
            .ok_or_else(|| "Invalid input: expected int, received number".to_string())?;
        if n < min {
            Err(format!("Too small: expected number to be >={min}"))
        } else if n > max {
            Err(format!("Too big: expected number to be <={max}"))
        } else {
            Ok(n)
        }
    }
}
const SAFE: i64 = 9_007_199_254_740_991;
pub fn any_int(value: &Value) -> Check<i64> {
    int(-SAFE, SAFE)(value)
}
/// A number in a query string.
pub fn query_int(min: i64, max: i64) -> impl Fn(&Value) -> Check<i64> {
    move |value| match value.as_str() {
        Some(text) => match trim(text).parse::<f64>() {
            Ok(n) if n.is_finite() => int(min, max)(&json!(n)),
            _ => Err("Invalid input: expected number, received NaN".into()),
        },
        None => int(min, max)(value),
    }
}
pub fn boolean(value: &Value) -> Check<bool> {
    value.as_bool().ok_or_else(|| expected("boolean", value))
}
pub fn query_bool(value: &Value) -> Check<bool> {
    match value.as_str() {
        Some("true" | "1") => Ok(true),
        Some("false" | "0") => Ok(false),
        _ => boolean(value),
    }
}
pub fn one_of(options: &'static [&'static str]) -> impl Fn(&Value) -> Check<String> {
    move |value| {
        value.as_str().filter(|text| options.contains(text)).map(str::to_string).ok_or_else(|| {
            let list: Vec<_> = options.iter().map(|option| format!("\"{option}\"")).collect();
            if list.len() == 1 {
                format!("Invalid input: expected {}", list[0])
            } else {
                format!("Invalid option: expected one of {}", list.join("|"))
            }
        })
    }
}
/// The shape only, like the contract; whether the day exists is checked where it is used.
pub fn date(value: &Value) -> Check<String> {
    let text = string(value)?;
    let ok = text.len() == 10
        && text.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() });
    ok.then_some(text).ok_or_else(|| "expected YYYY-MM-DD".into())
}
pub fn clock(value: &Value) -> Check<String> {
    let text = string(value)?;
    let ok = matches!(text.as_bytes(), [h1, h2, b':', m1, m2]
        if h1.is_ascii_digit() && h2.is_ascii_digit() && (h1 - b'0') * 10 + (h2 - b'0') < 24
            && (b'0'..=b'5').contains(m1) && m2.is_ascii_digit());
    ok.then_some(text).ok_or_else(|| "expected HH:mm".into())
}
pub fn instant(value: &Value) -> Check<String> {
    text(10, usize::MAX)(value)
}
pub fn uuid(value: &Value) -> Check<String> {
    let text = string(value)?;
    let b = text.as_bytes();
    let ok = b.len() == 36
        && b.iter().enumerate().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { *c == b'-' } else { c.is_ascii_hexdigit() })
        && ((b'1'..=b'8').contains(&b[14]) && b"89abAB".contains(&b[19])
            || text == "00000000-0000-0000-0000-000000000000"
            || text.eq_ignore_ascii_case("ffffffff-ffff-ffff-ffff-ffffffffffff"));
    ok.then_some(text).ok_or_else(|| "Invalid UUID".into())
}
pub fn list<T>(min: usize, max: usize, item: impl Fn(&Value) -> Check<T>) -> impl Fn(&Value) -> Check<Vec<T>> {
    move |value| {
        let items = value.as_array().ok_or_else(|| expected("array", value))?;
        if items.len() < min {
            return Err(format!("Too small: expected array to have >={min} items"));
        }
        if items.len() > max {
            return Err(format!("Too big: expected array to have <={max} items"));
        }
        items.iter().map(&item).collect()
    }
}
/// One value or several (`status=todo` and `status=todo,done`).
pub fn one_or_many(item: impl Fn(&Value) -> Check<String>) -> impl Fn(&Value) -> Check<Vec<String>> {
    move |value| match value {
        Value::Array(items) => items.iter().map(&item).collect(),
        single => item(single).map(|one| vec![one]),
    }
}
pub fn existing_date(value: &str) -> bool {
    time::valid_date(value)
}

pub struct Reader<'v> {
    map: Option<&'v Map<String, Value>>,
    known: Vec<&'static str>,
    issues: Vec<(String, String)>,
}

impl<'v> Reader<'v> {
    /// A missing body counts as `{}`.
    pub fn new(value: &'v Value) -> Self {
        let mut issues = Vec::new();
        if !value.is_null() && !value.is_object() {
            issues.push((String::new(), expected("object", value)));
        }
        Self { map: value.as_object(), known: Vec::new(), issues }
    }
    pub fn raw(&mut self, key: &'static str) -> Option<&'v Value> {
        self.known.push(key);
        self.map.and_then(|map| map.get(key))
    }
    pub fn issue(&mut self, path: &str, message: impl Into<String>) {
        self.issues.push((path.to_string(), message.into()));
    }
    /// Bring in the problems of a nested object, under its key.
    pub fn nested(&mut self, key: &str, result: Result<()>) {
        let details = result.err().and_then(|error| error.details);
        for issue in details.as_ref().and_then(Value::as_array).into_iter().flatten() {
            let path = issue["path"].as_str().unwrap_or("");
            let path = if path.is_empty() { key.to_string() } else { format!("{key}.{path}") };
            self.issue(&path, issue["message"].as_str().unwrap_or(""));
        }
    }
    fn keep<T>(&mut self, key: &str, result: Check<T>) -> Option<T> {
        result.map_err(|message| self.issue(key, message)).ok()
    }
    pub fn optional<T>(&mut self, key: &'static str, check: impl Fn(&Value) -> Check<T>) -> Option<T> {
        let value = self.raw(key)?;
        self.keep(key, check(value))
    }
    pub fn nullable<T>(&mut self, key: &'static str, check: impl Fn(&Value) -> Check<T>) -> Patch<T> {
        match self.raw(key)? {
            Value::Null => Some(None),
            value => self.keep(key, check(value)).map(Some),
        }
    }
    pub fn required<T: Default>(&mut self, key: &'static str, check: impl Fn(&Value) -> Check<T>) -> T {
        match self.raw(key) {
            Some(value) => self.keep(key, check(value)),
            None => {
                let message = check(&Value::Null).err().unwrap_or_default().replace("received null", "received undefined");
                self.issue(key, message);
                None
            }
        }
        .unwrap_or_default()
    }
    /// Present but possibly null.
    pub fn required_nullable(&mut self, key: &'static str) -> Option<String> {
        match self.raw(key) {
            Some(Value::Null) => None,
            Some(value) => self.keep(key, string(value)),
            None => {
                self.issue(key, "Invalid input: expected string, received undefined");
                None
            }
        }
    }
    /// Reports everything found, unknown keys included.
    pub fn finish(mut self) -> Result<()> {
        let unknown: Vec<_> = self
            .map
            .into_iter()
            .flat_map(Map::keys)
            .filter(|key| !self.known.contains(&key.as_str()))
            .map(|key| format!("\"{key}\""))
            .collect();
        if !unknown.is_empty() {
            let word = if unknown.len() == 1 { "key" } else { "keys" };
            self.issue("", format!("Unrecognized {word}: {}", unknown.join(", ")));
        }
        issues(self.issues)
    }
    /// The same, for shapes that ignore unknown keys.
    pub fn finish_loose(self) -> Result<()> {
        issues(self.issues)
    }
}

pub fn issues(found: Vec<(String, String)>) -> Result<()> {
    if found.is_empty() {
        return Ok(());
    }
    let details = found.into_iter().map(|(path, message)| json!({ "path": path, "message": message })).collect();
    Err(Error::validation("invalid input").with(Value::Array(details)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_problem_is_reported_with_its_path() {
        let value = json!({ "title": "  ", "minutes": 1.5, "surprise": 1 });
        let mut input = Reader::new(&value);
        input.required("title", title);
        input.optional("minutes", int(1, 10));
        input.required("view", one_of(&["all", "today"]));
        let error = input.finish().unwrap_err();
        assert_eq!(
            error.details.unwrap(),
            json!([
                { "path": "title", "message": "Too small: expected string to have >=1 characters" },
                { "path": "minutes", "message": "Invalid input: expected int, received number" },
                { "path": "view", "message": "Invalid option: expected one of \"all\"|\"today\"" },
                { "path": "", "message": "Unrecognized key: \"surprise\"" },
            ])
        );
    }
}
