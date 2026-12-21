//! Client for the REST API and event websocket of SteelSeriesSonar.exe (see docs/sonar-api.md).

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::Context;
use futures_util::StreamExt;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use crate::{
    AudioDevice, ChatMix, ClassicRedirection, ConfigSummary, DeviceSessions, SonarConfig, SonarEvent,
    VolumeSettings, VolumeState,
};

/// What .NET's Uri.EscapeDataString leaves alone (RFC 3986 unreserved characters).
const DATA_STRING: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

/// Cheap to clone; clones share the connection pool.
#[derive(Clone)]
pub struct SonarClient {
    http: reqwest::Client,
    base: String,
    socket_url: String,
}

impl SonarClient {
    pub fn new(base_address: &str) -> anyhow::Result<Self> {
        let base = base_address.trim_end_matches('/').to_owned();
        Ok(Self {
            http: reqwest::Client::builder().timeout(Duration::from_secs(10)).build()?,
            socket_url: base.replacen("http://", "ws://", 1) + "/sock",
            base,
        })
    }

    // --- Volume -----------------------------------------------------------------

    pub async fn get_volumes(&self) -> anyhow::Result<VolumeSettings> {
        let root: Value = self.get("volumeSettings/classic").await?;
        let read = |e: &Value| -> anyhow::Result<VolumeState> {
            let classic = &e["classic"];
            Ok(VolumeState {
                volume: classic["volume"].as_f64().context("missing volume")?,
                muted: classic["muted"].as_bool().context("missing muted")?,
            })
        };
        let mut devices = BTreeMap::new();
        for (name, device) in root["devices"].as_object().context("missing devices")? {
            devices.insert(name.clone(), read(device)?);
        }
        Ok(VolumeSettings { master: read(&root["masters"])?, devices })
    }

    /// `role` is "master" or a volume role (game, chatRender, chatCapture, media, aux).
    pub async fn set_volume(&self, role: &str, volume: f64) -> anyhow::Result<()> {
        let segment = volume_role_segment(role);
        self.put(&format!("volumeSettings/classic/{segment}/Volume/{}", format_number(volume.clamp(0.0, 1.0))))
            .await
    }

    pub async fn set_mute(&self, role: &str, muted: bool) -> anyhow::Result<()> {
        self.put(&format!("volumeSettings/classic/{}/Mute/{muted}", volume_role_segment(role))).await
    }

    // --- ChatMix ----------------------------------------------------------------

    pub async fn get_chat_mix(&self) -> anyhow::Result<ChatMix> {
        self.get("v1/chatMix").await
    }

    /// `balance`: -1 = all game, 1 = all chat.
    pub async fn set_chat_mix(&self, balance: f64) -> anyhow::Result<()> {
        self.put(&format!("v1/chatMix?balance={}", format_number(balance.clamp(-1.0, 1.0)))).await
    }

    // --- Devices and per-channel output -----------------------------------------

    pub async fn get_audio_devices(&self) -> anyhow::Result<Vec<AudioDevice>> {
        self.get("audioDevices").await
    }

    pub async fn get_redirections(&self) -> anyhow::Result<Vec<ClassicRedirection>> {
        self.get("classicRedirections").await
    }

    /// `redirection_id`: game, chat, media, aux or mic.
    pub async fn set_redirection_device(&self, redirection_id: &str, device_id: &str) -> anyhow::Result<()> {
        self.put(&format!("classicRedirections/{redirection_id}/deviceId/{}", escape(device_id))).await
    }

    /// Shows or hides a channel's virtual endpoint in Windows. Sonar remembers it for media and
    /// aux (the only ones its UI lets you turn off); a disabled channel is missing from
    /// [`Self::get_audio_devices`] and [`Self::get_routing`]. `role`: media or aux.
    pub async fn set_channel_enabled(&self, role: &str, enabled: bool) -> anyhow::Result<()> {
        self.put(&format!("AudioInitialization/{role}/isEnabled/{enabled}")).await
    }

    // --- Presets ----------------------------------------------------------------

    /// `vad`: game, chatRender, chatCapture, media or aux.
    pub async fn get_configs(&self, vad: &str) -> anyhow::Result<Vec<ConfigSummary>> {
        self.get(&format!("configs?vad={vad}")).await
    }

    /// The selected config of each virtual device, with all its settings.
    pub async fn get_selected_configs(&self) -> anyhow::Result<Vec<SonarConfig>> {
        let list: Vec<Value> = self.get("configs/selected").await?;
        Ok(list
            .into_iter()
            .filter_map(|v| match v {
                Value::Object(o) => Some(SonarConfig::new(o)),
                _ => None,
            })
            .collect())
    }

    pub async fn select_config(&self, config_id: Uuid) -> anyhow::Result<()> {
        self.put(&format!("configs/{config_id}/select")).await
    }

    /// Replaces a config; if it is the selected one, Sonar applies it right away.
    pub async fn update_config(&self, config: &SonarConfig) -> anyhow::Result<()> {
        self.http
            .put(self.url("configs"))
            .header("content-type", "application/json")
            .body(config.to_json_string())
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    /// Creates a config from `config` (Sonar assigns the id). A missing `data` means Sonar's
    /// neutral defaults, which are also the new config's reset values.
    pub async fn create_config(&self, config: &Map<String, Value>) -> anyhow::Result<SonarConfig> {
        let created: Map<String, Value> =
            self.http.post(self.url("configs")).json(config).send().await?.error_for_status()?.json().await?;
        Ok(SonarConfig::new(created))
    }

    /// Deletes a config; if it was selected, Sonar selects the device's default preset.
    pub async fn delete_config(&self, config_id: Uuid) -> anyhow::Result<()> {
        self.http.delete(self.url(&format!("configs/{config_id}"))).send().await?.error_for_status()?;
        Ok(())
    }

    /// Sonar ignores the request when the device already has 9 favorites.
    pub async fn set_config_favorite(&self, config_id: Uuid, favorite: bool) -> anyhow::Result<()> {
        self.http
            .post(self.url(&format!("configs/{config_id}/isFavorite/{favorite}")))
            .header("content-type", "application/json")
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    // --- Per-application routing ------------------------------------------------

    pub async fn get_routing(&self) -> anyhow::Result<Vec<DeviceSessions>> {
        self.get("AudioDeviceRouting").await
    }

    /// `device_id` is the endpoint to send the process to (normally one of Sonar's virtual devices).
    pub async fn route_process(&self, data_flow: &str, device_id: &str, process_id: u32) -> anyhow::Result<()> {
        self.put(&format!("AudioDeviceRouting/{data_flow}/{}/{process_id}", escape(device_id))).await
    }

    // --- Events -----------------------------------------------------------------

    /// Listens to Sonar's /sock websocket forever, reconnecting as needed, and calls
    /// `on_event` for every event. Stop it by dropping or aborting the future.
    pub async fn run_event_loop(&self, mut on_event: impl FnMut(SonarEvent)) {
        loop {
            if let Ok((mut socket, _)) = tokio_tungstenite::connect_async(self.socket_url.as_str()).await {
                while let Some(Ok(message)) = socket.next().await {
                    let event = match &message {
                        Message::Text(text) => serde_json::from_str::<SonarEvent>(text),
                        Message::Binary(bytes) => serde_json::from_slice::<SonarEvent>(bytes),
                        Message::Close(_) => break,
                        _ => continue,
                    };
                    if let Ok(event) = event {
                        on_event(event);
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{path}", self.base)
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> anyhow::Result<T> {
        let response = self.http.get(self.url(path)).send().await?.error_for_status()?;
        response.json().await.with_context(|| format!("GET {path}"))
    }

    async fn put(&self, path: &str) -> anyhow::Result<()> {
        self.http
            .put(self.url(path))
            .header("content-type", "application/json")
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }
}

fn volume_role_segment(role: &str) -> &str {
    if role == "master" { "Master" } else { role }
}

fn escape(s: &str) -> String {
    utf8_percent_encode(s, DATA_STRING).to_string()
}

/// Same as .NET's `ToString("0.###", InvariantCulture)`.
fn format_number(value: f64) -> String {
    let s = format!("{value:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".to_owned() } else { s.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::{escape, format_number};

    #[test]
    fn numbers_match_dotnet_format() {
        assert_eq!(format_number(0.5), "0.5");
        assert_eq!(format_number(1.0), "1");
        assert_eq!(format_number(0.12345), "0.123");
        assert_eq!(format_number(-0.0001), "0");
        assert_eq!(format_number(-1.0), "-1");
    }

    #[test]
    fn device_ids_are_escaped_like_escape_data_string() {
        assert_eq!(
            escape("{0.0.0.00000000}.{1cd4b4d6-1747-4aaf}"),
            "%7B0.0.0.00000000%7D.%7B1cd4b4d6-1747-4aaf%7D"
        );
    }
}
