use serde_json::{Map, Value};
use uuid::Uuid;

use crate::ConfigSummary;

/// A full Sonar config (preset) as Sonar sends it. Kept as raw JSON so that updates send back
/// every field, including ones this client doesn't know: `PUT /configs` replaces the whole
/// config, and the effect settings live in a free-form `data` object (see docs/sonar-api.md).
#[derive(Debug, Clone, PartialEq)]
pub struct SonarConfig {
    json: Map<String, Value>,
}

impl SonarConfig {
    pub fn new(mut json: Map<String, Value>) -> Self {
        if !json.get("data").is_some_and(Value::is_object) {
            json.insert("data".into(), Value::Object(Map::new()));
        }
        Self { json }
    }

    pub fn json(&self) -> &Map<String, Value> {
        &self.json
    }

    pub fn to_json_string(&self) -> String {
        serde_json::to_string(&self.json).expect("a JSON map always serializes")
    }

    /// Effect settings (EQ, boosts, noise gate, …), addressed with dotted paths.
    pub fn data(&self) -> &Map<String, Value> {
        self.json["data"].as_object().expect("data is always an object")
    }

    fn data_mut(&mut self) -> &mut Map<String, Value> {
        self.json.get_mut("data").and_then(Value::as_object_mut).expect("data is always an object")
    }

    pub fn id(&self) -> Uuid {
        self.str_field("id").and_then(|s| s.parse().ok()).unwrap_or_default()
    }

    pub fn name(&self) -> &str {
        self.str_field("name").unwrap_or("")
    }

    pub fn set_name(&mut self, name: &str) {
        self.json.insert("name".into(), name.into());
    }

    pub fn virtual_audio_device(&self) -> &str {
        self.str_field("virtualAudioDevice").unwrap_or("")
    }

    /// Ships with Sonar: it can be edited and reset, but not renamed or deleted.
    pub fn is_preset(&self) -> bool {
        self.json.get("isPreset").and_then(Value::as_bool).unwrap_or(false)
    }

    pub fn is_favorite(&self) -> bool {
        self.json.get("isFavorite").and_then(Value::as_bool).unwrap_or(false)
    }

    pub fn summary(&self) -> ConfigSummary {
        ConfigSummary {
            id: self.id(),
            name: self.name().to_owned(),
            virtual_audio_device: self.virtual_audio_device().to_owned(),
            is_preset: self.is_preset(),
            is_favorite: self.is_favorite(),
        }
    }

    /// Puts back the factory values (what GG's "Restablecer" does).
    pub fn reset_data(&mut self) {
        if let Some(defaults @ Value::Object(_)) = self.json.get("defaultData").cloned() {
            self.json.insert("data".into(), defaults);
        }
    }

    pub fn get_number(&self, path: &str, fallback: f64) -> f64 {
        self.find(path).and_then(Value::as_f64).unwrap_or(fallback)
    }

    pub fn get_bool(&self, path: &str) -> bool {
        self.find(path).and_then(Value::as_bool).unwrap_or(false)
    }

    pub fn get_string(&self, path: &str) -> Option<&str> {
        self.find(path).and_then(Value::as_str)
    }

    /// Sets a value in `data`, creating the intermediate objects as needed.
    pub fn set(&mut self, path: &str, value: Value) {
        let mut parts: Vec<&str> = path.split('.').collect();
        let last = parts.pop().expect("split always yields one part");
        let mut node = self.data_mut();
        for part in parts {
            let child = node.entry(part).or_insert_with(|| Value::Object(Map::new()));
            if !child.is_object() {
                *child = Value::Object(Map::new());
            }
            node = child.as_object_mut().expect("just made an object");
        }
        node.insert(last.into(), value);
    }

    fn find(&self, path: &str) -> Option<&Value> {
        let mut parts = path.split('.');
        let mut node = self.data().get(parts.next()?)?;
        for part in parts {
            node = node.as_object()?.get(part)?;
        }
        Some(node)
    }

    fn str_field(&self, key: &str) -> Option<&str> {
        self.json.get(key).and_then(Value::as_str)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::SonarConfig;

    fn config(value: serde_json::Value) -> SonarConfig {
        SonarConfig::new(value.as_object().unwrap().clone())
    }

    #[test]
    fn dotted_paths() {
        let mut c = config(json!({
            "id": "e6979db3-3e00-4399-b58c-6f026c9ef6ba",
            "name": "Custom",
            "unknownField": 1,
            "data": { "parametricEQ": { "filter1": { "gain": 3.5 } } },
            "defaultData": { "generalGain": 0 }
        }));
        assert_eq!(c.id().to_string(), "e6979db3-3e00-4399-b58c-6f026c9ef6ba");
        assert_eq!(c.get_number("parametricEQ.filter1.gain", 0.0), 3.5);
        assert_eq!(c.get_number("parametricEQ.filter9.gain", -1.0), -1.0);

        c.set("bassBoostState.enabled", json!(true));
        assert!(c.get_bool("bassBoostState.enabled"));
        assert!(c.to_json_string().contains("unknownField"));

        c.reset_data();
        assert_eq!(c.data(), json!({ "generalGain": 0 }).as_object().unwrap());
    }

    #[test]
    fn missing_data_becomes_empty_object() {
        let c = config(json!({ "name": "x" }));
        assert!(c.data().is_empty());
        assert!(!c.is_preset());
    }
}
