//! Only the fields the client uses; Sonar sends camelCase JSON with string enums.

use std::collections::BTreeMap;

use serde::Deserialize;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolumeState {
    pub volume: f64,
    pub muted: bool,
}

#[derive(Debug, Clone)]
pub struct VolumeSettings {
    pub master: VolumeState,
    /// Keyed by volume role: game, chatRender, chatCapture, media, aux.
    pub devices: BTreeMap<String, VolumeState>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMix {
    pub balance: f64,
    pub state: String,
}

impl ChatMix {
    pub fn is_enabled(&self) -> bool {
        self.state == "enabled"
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDevice {
    pub id: String,
    pub friendly_name: String,
    pub data_flow: String,
    pub role: String,
    pub state: String,
    #[serde(default)]
    pub is_vad: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassicRedirection {
    pub id: String,
    pub device_id: Option<String>,
    #[serde(default)]
    pub is_running: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigSummary {
    pub id: Uuid,
    pub name: String,
    pub virtual_audio_device: String,
    #[serde(default)]
    pub is_preset: bool,
    #[serde(default)]
    pub is_favorite: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioSession {
    pub process_name: String,
    pub process_id: u32,
    #[serde(default)]
    pub display_name: String,
    pub state: String,
    #[serde(default)]
    pub is_system_sound: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSessions {
    pub device_id: String,
    pub role: String,
    pub data_flow: String,
    #[serde(default)]
    pub audio_sessions: Vec<AudioSession>,
}

/// Event pushed by Sonar on its /sock websocket.
#[derive(Debug, Clone, Deserialize)]
pub struct SonarEvent {
    #[serde(rename = "event")]
    pub name: String,
    #[serde(default)]
    pub data: serde_json::Value,
}
