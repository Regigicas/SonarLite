//! `%LOCALAPPDATA%\SonarLite\settings.json`, in the format of the former .NET app's
//! `AppSettings` (camelCase). Fields this version doesn't know are kept as they are.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default)]
    pub show_decibels: bool,
    /// Apps seen with audio before, so they can be configured while not playing.
    #[serde(default)]
    pub known_apps: Vec<KnownApp>,
    #[serde(default)]
    pub routing_rules: Vec<RoutingRule>,
    /// Last physical device of each channel, keyed by redirection id (game, chat, …).
    #[serde(default)]
    pub output_devices: BTreeMap<String, SavedOutput>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownApp {
    pub process_name: String,
    pub display_name: String,
    /// ISO 8601 UTC, as the former .NET app wrote it, so plain string order is time order.
    pub last_seen_utc: String,
}

/// Channel to apply to an app when it opens an audio session.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutingRule {
    /// Process name without ".exe", as Sonar reports it.
    pub process_name: String,
    /// game, chatRender, media or aux.
    pub channel_role: String,
    /// Re-apply on every launch instead of only the next one.
    pub always: bool,
}

/// A channel's physical device. The name is kept because Windows can re-enumerate endpoints
/// (e.g. after an OS update) and give the same device a new id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedOutput {
    pub id: String,
    pub friendly_name: String,
}

pub struct SettingsStore {
    path: PathBuf,
    pub current: Settings,
}

impl SettingsStore {
    pub fn load(path: PathBuf) -> Self {
        let current = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self { path, current }
    }

    pub fn save(&self) {
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Write-then-rename so a crash mid-write never leaves a truncated file.
        let temp = self.path.with_extension("json.tmp");
        let result = serde_json::to_vec_pretty(&self.current)
            .map_err(std::io::Error::other)
            .and_then(|json| std::fs::write(&temp, json))
            .and_then(|_| std::fs::rename(&temp, &self.path));
        if let Err(e) = result {
            tracing::warn!("Could not save settings: {e}");
        }
    }
}

/// The current time in .NET's round-trip format (what existing files hold): `2026-12-21T01:02:03.4567890Z`.
pub fn now_utc_iso() -> String {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = since.as_secs() as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:07}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60,
        since.subsec_nanos() / 100
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_existing_settings_and_keeps_unknown_fields() {
        let json = r#"{"showDecibels":true,"knownApps":[{"processName":"Discord","displayName":"Discord",
            "lastSeenUtc":"2026-12-20T14:44:00.5436119Z"}],"routingRules":[],"outputDevices":
            {"game":{"id":"{0.0.0}.{x}","friendlyName":"Auriculares"}},"futureField":1}"#;
        let settings: Settings = serde_json::from_str(json).unwrap();
        assert!(settings.show_decibels);
        assert_eq!(settings.known_apps[0].process_name, "Discord");
        assert_eq!(settings.output_devices["game"].friendly_name, "Auriculares");
        assert!(serde_json::to_string(&settings).unwrap().contains("futureField"));
    }

    #[test]
    fn timestamp_format() {
        let now = now_utc_iso();
        assert_eq!(now.len(), "2026-12-20T14:44:00.5436119Z".len());
        assert!(now.starts_with("20") && now.ends_with('Z'));
    }
}
