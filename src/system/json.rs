//! Reads the JSON that `warp-cli` and `tailscale` print, with Windows' own parser.

use windows::Data::Json::{IJsonValue, JsonValue, JsonValueType};
use windows::core::{HSTRING, Interface};

/// One value of a parsed document. A missing key or a wrong type reads as nothing, so callers
/// never have to check each level.
#[derive(Clone)]
pub struct Json(Option<IJsonValue>);

pub fn parse(text: &str) -> Option<Json> {
    let value = JsonValue::Parse(&HSTRING::from(text)).ok()?;
    Some(Json(value.cast().ok()))
}

impl Json {
    fn kind(&self) -> Option<(JsonValueType, &IJsonValue)> {
        let value = self.0.as_ref()?;
        Some((value.ValueType().ok()?, value))
    }

    /// The value under `key` of an object.
    pub fn get(&self, key: &str) -> Json {
        let found = self.kind().filter(|(kind, _)| *kind == JsonValueType::Object).and_then(|(_, value)| {
            let object = value.GetObject().ok()?;
            // `GetNamedValue` fails on a missing key, which is all this needs to know.
            object.GetNamedValue(&HSTRING::from(key)).ok()?.cast().ok()
        });
        Json(found)
    }

    pub fn text(&self) -> Option<String> {
        let (kind, value) = self.kind()?;
        (kind == JsonValueType::String).then(|| value.GetString().ok())?.map(|s| s.to_string())
    }

    pub fn flag(&self) -> bool {
        self.kind().is_some_and(|(kind, value)| kind == JsonValueType::Boolean && value.GetBoolean().unwrap_or(false))
    }

    /// The items of an array.
    pub fn items(&self) -> Vec<Json> {
        let Some((JsonValueType::Array, value)) = self.kind() else { return Vec::new() };
        let Ok(array) = value.GetArray() else { return Vec::new() };
        (0..array.Size().unwrap_or(0)).map(|i| Json(array.GetAt(i).ok())).collect()
    }

    /// A string as it is, anything else as JSON text, nothing for null or a missing value.
    pub fn display(&self) -> Option<String> {
        match self.kind()? {
            (JsonValueType::Null, _) => None,
            (JsonValueType::String, value) => value.GetString().ok().map(|s| s.to_string()),
            (_, value) => value.Stringify().ok().map(|s| s.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_nested_values_and_shrugs_at_missing_ones() {
        let doc = parse(r#"{"a":{"b":"x"},"on":true,"list":["p",{"q":"r"}],"none":null,"n":3}"#).unwrap();
        assert_eq!(doc.get("a").get("b").text().as_deref(), Some("x"));
        assert!(doc.get("on").flag());
        assert!(!doc.get("a").flag());
        let list = doc.get("list").items();
        assert_eq!(list[0].text().as_deref(), Some("p"));
        assert_eq!(list[1].get("q").text().as_deref(), Some("r"));
        assert_eq!(doc.get("missing").get("deeper").text(), None);
        assert_eq!(doc.get("none").display(), None);
        assert_eq!(doc.get("n").display().as_deref(), Some("3"));
        assert!(doc.get("n").items().is_empty());
        assert!(parse("not json").is_none());
    }
}
