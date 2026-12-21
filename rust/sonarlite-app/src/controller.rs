//! Everything the window shows and does through Sonar, minus the drawing: the Rust side of
//! the WPF app's `MainViewModel` (ViewModels.cs, AppsViewModel.cs) and `AppRouter`.
//!
//! It lives for the whole app, not the window: Sonar's events, routing rules and output
//! restore run with the window closed. The page asks for snapshots (`snapshot`, `poll`) and
//! sends changes through the commands at the end of this file.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use sonarlite_core::{
    AudioDevice, AudioSession, ClassicRedirection, ConfigSummary, DeviceSessions, SonarClient, SonarConfig,
    SonarEvent,
};
use tauri::{AppHandle, Emitter, State};
use tracing::{info, warn};
use uuid::Uuid;

use crate::settings::{KnownApp, RoutingRule, SavedOutput, SettingsStore, now_utc_iso};

const MAX_KNOWN_APPS: usize = 40;
const APP_CHANNEL_ROLES: [&str; 4] = ["game", "chatRender", "media", "aux"];
/// Sonar disables endpoints in the background: give it time before trusting a read.
const CHANNEL_TOGGLE_GRACE: Duration = Duration::from_secs(4);
const MOVE_CHECK_DELAY: Duration = Duration::from_millis(1500);

/// The mixer's channels: volume role, name, redirection id, virtual device, data flow.
struct Channel {
    role: &'static str,
    name: &'static str,
    redirection: &'static str,
    vad: &'static str,
    data_flow: &'static str,
}

const CHANNELS: [Channel; 5] = [
    Channel { role: "game", name: "Juego", redirection: "game", vad: "game", data_flow: "render" },
    Channel { role: "chatRender", name: "Chat", redirection: "chat", vad: "chatRender", data_flow: "render" },
    Channel { role: "media", name: "Media", redirection: "media", vad: "media", data_flow: "render" },
    Channel { role: "aux", name: "Aux", redirection: "aux", vad: "aux", data_flow: "render" },
    Channel { role: "chatCapture", name: "Micrófono", redirection: "mic", vad: "chatCapture", data_flow: "capture" },
];

/// Sonar lets only these be turned off; game, chat and mic are always on.
fn can_disable(role: &str) -> bool {
    role == "media" || role == "aux"
}

fn channel_name(role: &str) -> &str {
    CHANNELS.iter().find(|c| c.role == role).map_or(role, |c| c.name)
}

#[derive(Clone, PartialEq)]
struct ChannelOption {
    role: String,
    name: String,
    device_id: String,
}

struct Hint {
    text: String,
    target_role: String,
}

struct State_ {
    settings: SettingsStore,
    preset_cache: HashMap<String, Vec<ConfigSummary>>,
    last_routing: Vec<DeviceSessions>,
    last_devices: Vec<AudioDevice>,
    channel_options: Vec<ChannelOption>,
    /// media/aux on or off, and when the user last toggled it here.
    channel_enabled: HashMap<String, (bool, Option<Instant>)>,
    /// "Always" rules route each process once; a resisting app is not hammered on every refresh.
    routed_pids: HashSet<u32>,
    /// Keyed by lower-case process name.
    hints: HashMap<String, Hint>,
}

pub struct Controller {
    app: AppHandle,
    client: Mutex<Option<SonarClient>>,
    events: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    state: tokio::sync::Mutex<State_>,
}

type CmdResult<T> = Result<T, String>;

fn err(e: anyhow::Error) -> String {
    warn!("Sonar API call failed: {e:#}");
    format!("{e:#}")
}

impl Controller {
    pub fn new(app: AppHandle, settings: SettingsStore) -> Arc<Self> {
        let mut settings = settings;
        // Older versions remembered Sonar's own "Unknown" streams as an app.
        let before = settings.current.known_apps.len();
        settings.current.known_apps.retain(|k| !is_unresolved_process(&k.process_name));
        if settings.current.known_apps.len() != before {
            settings.save();
        }
        Arc::new(Self {
            app,
            client: Mutex::new(None),
            events: Mutex::new(None),
            state: tokio::sync::Mutex::new(State_ {
                settings,
                preset_cache: HashMap::new(),
                last_routing: Vec::new(),
                last_devices: Vec::new(),
                channel_options: Vec::new(),
                channel_enabled: ["media", "aux"].iter().map(|r| (r.to_string(), (true, None))).collect(),
                routed_pids: HashSet::new(),
                hints: HashMap::new(),
            }),
        })
    }

    fn client(&self) -> Option<SonarClient> {
        self.client.lock().unwrap().clone()
    }

    fn require_client(&self) -> CmdResult<SonarClient> {
        self.client().ok_or_else(|| "Sonar no está conectado".to_owned())
    }

    pub fn attach(self: &Arc<Self>, address: &str) {
        self.detach();
        let client = match SonarClient::new(address) {
            Ok(client) => client,
            Err(e) => {
                warn!("Could not create the Sonar client: {e:#}");
                return;
            }
        };
        *self.client.lock().unwrap() = Some(client.clone());

        let this = self.clone();
        let events = tauri::async_runtime::spawn(async move {
            client.run_event_loop(|event| this.on_sonar_event(event)).await;
        });
        *self.events.lock().unwrap() = Some(events);

        // Restores outputs and applies routing rules even if the window never opens.
        let this = self.clone();
        tauri::async_runtime::spawn(async move {
            this.state.lock().await.preset_cache.clear();
            if let Err(e) = this.snapshot().await {
                warn!("Initial refresh failed: {e}");
            }
            let _ = this.app.emit("sonar-changed", ());
        });
    }

    pub fn detach(&self) {
        if let Some(events) = self.events.lock().unwrap().take() {
            events.abort();
        }
        if self.client.lock().unwrap().take().is_some() {
            let _ = self.app.emit("sonar-changed", ());
        }
    }

    fn on_sonar_event(self: &Arc<Self>, event: SonarEvent) {
        match event.name.as_str() {
            "EVENT_SONAR_CHATMIX_DATA" | "SONAR_EVENT_CHATMIX_DATA" => {
                let _ = self.app.emit("chatmix", event.data);
                return;
            }
            // Routing rules must react right away (even with the window closed): this is the
            // moment an app can still be moved before it settles on a device.
            "SONAR_EVENT_AUDIO_SESSION_OPENED_DATA" => {
                if let Ok(opened) = serde_json::from_value::<DeviceSessions>(event.data) {
                    let this = self.clone();
                    tauri::async_runtime::spawn(async move { this.on_session_opened(opened).await });
                }
            }
            _ => {}
        }
        // Anything else (volumes, routing, presets, devices): the page refreshes, coalesced.
        let _ = self.app.emit("sonar-changed", ());
    }

    // --- Snapshots -------------------------------------------------------------------

    /// Everything the window shows (the WPF app's RefreshAllAsync). Also restores lost
    /// outputs and applies routing rules.
    pub async fn snapshot(self: &Arc<Self>) -> CmdResult<Value> {
        let Some(client) = self.client() else {
            let state = self.state.lock().await;
            return Ok(json!({ "connected": false, "showDecibels": state.settings.current.show_decibels }));
        };
        let (volumes, chat_mix, devices, mut redirections, selected, routing) = tokio::try_join!(
            client.get_volumes(),
            client.get_chat_mix(),
            client.get_audio_devices(),
            client.get_redirections(),
            client.get_selected_configs(),
            client.get_routing(),
        )
        .map_err(err)?;

        let mut state = self.state.lock().await;
        if restore_outputs(&mut state, &client, &devices, &redirections).await.map_err(err)? {
            redirections = client.get_redirections().await.map_err(err)?;
        }
        for channel in &CHANNELS {
            if !state.preset_cache.contains_key(channel.vad) {
                let mut presets = client.get_configs(channel.vad).await.map_err(err)?;
                presets.sort_by(|a, b| {
                    b.is_favorite
                        .cmp(&a.is_favorite)
                        .then(a.is_preset.cmp(&b.is_preset))
                        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                });
                state.preset_cache.insert(channel.vad.to_owned(), presets);
            }
        }
        self.refresh_routing(&mut state, &client, routing, devices).await;

        let selected_by_vad: Map<String, Value> = selected
            .iter()
            .map(|c| (c.virtual_audio_device().to_owned(), Value::Object(c.json().clone())))
            .collect();
        let channels: Vec<Value> = CHANNELS
            .iter()
            .map(|channel| {
                let candidates = output_candidates(&state.last_devices, channel.data_flow);
                let mut devices: Vec<&AudioDevice> = candidates.collect();
                devices.sort_by_key(|d| d.friendly_name.to_lowercase());
                let device_id = redirections.iter().find(|r| r.id == channel.redirection).and_then(|r| r.device_id.clone());
                let volume = volumes.devices.get(channel.role);
                let preset_id = selected.iter().find(|c| c.virtual_audio_device() == channel.vad).map(|c| c.id());
                json!({
                    "role": channel.role,
                    "name": channel.name,
                    "redirectionId": channel.redirection,
                    "vad": channel.vad,
                    "canDisable": can_disable(channel.role),
                    "enabled": is_enabled(&state, channel.role),
                    "volume": volume.map(|v| v.volume),
                    "muted": volume.map(|v| v.muted),
                    "devices": devices.iter().map(|d| json!({ "id": d.id, "name": d.friendly_name })).collect::<Vec<_>>(),
                    "deviceId": device_id,
                    "presets": state.preset_cache.get(channel.vad).map(|list| list.iter().map(preset_json).collect::<Vec<_>>()),
                    "presetId": preset_id,
                })
            })
            .collect();

        Ok(json!({
            "connected": true,
            "showDecibels": state.settings.current.show_decibels,
            "master": { "volume": volumes.master.volume, "muted": volumes.master.muted },
            "channels": channels,
            "chatMix": { "balance": chat_mix.balance, "enabled": chat_mix.is_enabled() },
            "selectedConfigs": selected_by_vad,
            "apps": build_apps(&mut state),
            "channelOptions": options_json(&state),
        }))
    }

    /// What changes on its own while the window is open: volumes, ChatMix and apps.
    pub async fn poll(self: &Arc<Self>) -> CmdResult<Value> {
        let Some(client) = self.client() else { return Ok(json!({ "connected": false })) };
        let (volumes, chat_mix, routing, devices) =
            tokio::try_join!(client.get_volumes(), client.get_chat_mix(), client.get_routing(), client.get_audio_devices())
                .map_err(err)?;
        let mut state = self.state.lock().await;
        self.refresh_routing(&mut state, &client, routing, devices).await;
        let channels: Map<String, Value> = volumes
            .devices
            .iter()
            .map(|(role, v)| {
                (role.clone(), json!({ "volume": v.volume, "muted": v.muted, "enabled": is_enabled(&state, role) }))
            })
            .collect();
        Ok(json!({
            "connected": true,
            "master": { "volume": volumes.master.volume, "muted": volumes.master.muted },
            "channels": channels,
            "chatMix": { "balance": chat_mix.balance, "enabled": chat_mix.is_enabled() },
            "apps": build_apps(&mut state),
            "channelOptions": options_json(&state),
        }))
    }

    async fn refresh_routing(
        self: &Arc<Self>,
        state: &mut State_,
        client: &SonarClient,
        routing: Vec<DeviceSessions>,
        devices: Vec<AudioDevice>,
    ) {
        apply_channel_states(state, &devices);
        state.last_routing = routing;
        state.last_devices = devices;
        update_channel_options(state);
        remember_apps(state);
        let routing = std::mem::take(&mut state.last_routing);
        self.evaluate_rules(state, client, &routing).await;
        state.last_routing = routing;
    }

    // --- Routing rules (AppRouter) ----------------------------------------------------

    async fn on_session_opened(self: &Arc<Self>, opened: DeviceSessions) {
        let Some(client) = self.client() else { return };
        let mut state = self.state.lock().await;
        if state.settings.current.routing_rules.is_empty() {
            return;
        }
        // The channel's endpoint ids come from a routing snapshot; get one if there is none yet.
        if state.channel_options.is_empty()
            && let Ok((routing, devices)) = tokio::try_join!(client.get_routing(), client.get_audio_devices())
        {
            apply_channel_states(&mut state, &devices);
            state.last_routing = routing;
            state.last_devices = devices;
            update_channel_options(&mut state);
        }
        self.evaluate_rules(&mut state, &client, std::slice::from_ref(&opened)).await;
    }

    /// Checks a routing snapshot (also catches sessions whose event was missed). Boxed: it
    /// recurses through `check_app_moved`, and the compiler can't prove that cycle `Send`.
    fn evaluate_rules<'a>(
        self: &'a Arc<Self>,
        state: &'a mut State_,
        client: &'a SonarClient,
        routing: &'a [DeviceSessions],
    ) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            if state.settings.current.routing_rules.is_empty() {
                return;
            }
            for device in routing.iter().filter(|d| d.data_flow == "render") {
                for session in &device.audio_sessions {
                    if session.is_system_sound || session.process_id == 0 || session.state == "expired" {
                        continue;
                    }
                    let Some(rule) = find_rule(state, &session.process_name).cloned() else { continue };
                    if rule.always && state.routed_pids.contains(&session.process_id) {
                        continue;
                    }
                    let Some(target) =
                        state.channel_options.iter().find(|o| o.role == rule.channel_role).map(|o| o.device_id.clone())
                    else {
                        continue;
                    };
                    if device.device_id != target {
                        match client.route_process("render", &target, session.process_id).await {
                            Ok(()) => {
                                info!(
                                    "Rule applied: {} (pid {}) -> {}",
                                    session.process_name, session.process_id, rule.channel_role
                                );
                                let this = self.clone();
                                let (process, role) = (session.process_name.clone(), rule.channel_role.clone());
                                tauri::async_runtime::spawn(async move { this.check_app_moved(process, role).await });
                            }
                            Err(e) => {
                                warn!("Could not route {} (pid {}): {e:#}", session.process_name, session.process_id);
                                continue;
                            }
                        }
                    }
                    state.routed_pids.insert(session.process_id);
                    if !rule.always {
                        remove_rule(state, &rule.process_name);
                    }
                }
            }
        })
    }

    /// After moving an app, checks whether it actually followed; some apps keep their stream
    /// on the old device until restarted (Windows has stored the new channel for the next launch).
    async fn check_app_moved(self: &Arc<Self>, process_name: String, role: String) {
        tokio::time::sleep(MOVE_CHECK_DELAY).await;
        let Some(client) = self.client() else { return };
        let Ok((routing, devices)) = tokio::try_join!(client.get_routing(), client.get_audio_devices()) else {
            return;
        };
        let mut state = self.state.lock().await;
        self.refresh_routing(&mut state, &client, routing, devices).await;
        let current = connected_channel(&state, &process_name);
        let key = process_name.to_lowercase();
        match current {
            Some(current) if current.as_deref() != Some(role.as_str()) => {
                let text = format!("No ha cambiado a {}: se aplicará al reiniciar la app", option_name(&state, &role));
                state.hints.insert(key, Hint { text, target_role: role });
            }
            _ => {
                state.hints.remove(&key);
            }
        }
        drop(state);
        let _ = self.app.emit("sonar-changed", ());
    }
}

// --- State helpers (called with the state locked) --------------------------------------

fn is_enabled(state: &State_, role: &str) -> bool {
    state.channel_enabled.get(role).is_none_or(|(on, _)| *on)
}

/// A disabled channel's virtual endpoint is not among Sonar's active devices.
fn apply_channel_states(state: &mut State_, devices: &[AudioDevice]) {
    if !devices.iter().any(|d| d.is_vad) {
        return;
    }
    for (role, (enabled, changed)) in state.channel_enabled.iter_mut() {
        if changed.is_some_and(|t| t.elapsed() < CHANNEL_TOGGLE_GRACE) {
            continue;
        }
        *enabled = devices.iter().any(|d| d.is_vad && d.state == "active" && &d.role == role);
    }
}

fn output_candidates<'a>(devices: &'a [AudioDevice], data_flow: &'a str) -> impl Iterator<Item = &'a AudioDevice> {
    devices.iter().filter(move |d| !d.is_vad && d.state == "active" && d.data_flow == data_flow)
}

fn remember_output(state: &mut State_, redirection: &str, device: &AudioDevice) {
    let saved = SavedOutput { id: device.id.clone(), friendly_name: device.friendly_name.clone() };
    if state.settings.current.output_devices.get(redirection) == Some(&saved) {
        return;
    }
    state.settings.current.output_devices.insert(redirection.to_owned(), saved);
    state.settings.save();
}

/// Sonar keeps each channel's output by endpoint id. When Windows re-enumerates endpoints
/// (an OS update, a driver reinstall) the id is gone and Sonar starts with that channel
/// going nowhere. Learn the working device of each channel and, when a channel has none,
/// put the remembered one back, by id or else by name. Returns whether anything changed.
async fn restore_outputs(
    state: &mut State_,
    client: &SonarClient,
    devices: &[AudioDevice],
    redirections: &[ClassicRedirection],
) -> anyhow::Result<bool> {
    let mut changed = false;
    for channel in &CHANNELS {
        let candidates: Vec<&AudioDevice> = output_candidates(devices, channel.data_flow).collect();
        let current_id = redirections.iter().find(|r| r.id == channel.redirection).and_then(|r| r.device_id.as_deref());
        if let Some(current) = candidates.iter().find(|d| Some(d.id.as_str()) == current_id) {
            remember_output(state, channel.redirection, current);
            continue;
        }
        let Some(saved) = state.settings.current.output_devices.get(channel.redirection).cloned() else { continue };
        let found = candidates
            .iter()
            .find(|d| d.id == saved.id)
            .or_else(|| candidates.iter().find(|d| d.friendly_name.eq_ignore_ascii_case(&saved.friendly_name)));
        // Unplugged for now; try again on a later refresh.
        let Some(found) = found else { continue };
        info!(
            "Restoring output of {} to {} (was {})",
            channel.redirection,
            found.friendly_name,
            current_id.filter(|s| !s.is_empty()).unwrap_or("none")
        );
        client.set_redirection_device(channel.redirection, &found.id).await?;
        remember_output(state, channel.redirection, found);
        changed = true;
    }
    Ok(changed)
}

fn update_channel_options(state: &mut State_) {
    let options: Vec<ChannelOption> = APP_CHANNEL_ROLES
        .iter()
        .filter_map(|role| state.last_routing.iter().find(|d| d.data_flow == "render" && d.role == *role))
        .filter(|d| is_enabled(state, &d.role))
        .map(|d| ChannelOption { role: d.role.clone(), name: channel_name(&d.role).to_owned(), device_id: d.device_id.clone() })
        .collect();
    state.channel_options = options;
}

fn options_json(state: &State_) -> Value {
    state
        .channel_options
        .iter()
        .map(|o| json!({ "role": o.role, "name": o.name, "deviceId": o.device_id }))
        .collect()
}

fn option_name(state: &State_, role: &str) -> String {
    state.channel_options.iter().find(|o| o.role == role).map_or_else(|| role.to_owned(), |o| o.name.clone())
}

/// Sonar reports "Unknown" when it cannot resolve the owning process. In practice these are
/// Sonar's own streams carrying each channel to the physical device: not an app.
fn is_unresolved_process(name: &str) -> bool {
    name.eq_ignore_ascii_case("Unknown")
}

fn display_name_of(s: &AudioSession) -> String {
    if s.display_name.trim().is_empty() { s.process_name.clone() } else { s.display_name.clone() }
}

fn active_sessions(routing: &[DeviceSessions]) -> impl Iterator<Item = (&AudioSession, &DeviceSessions)> {
    routing.iter().filter(|d| d.data_flow == "render").flat_map(|d| d.audio_sessions.iter().map(move |s| (s, d))).filter(
        |(s, _)| !s.is_system_sound && s.process_id != 0 && s.state != "expired" && !is_unresolved_process(&s.process_name),
    )
}

/// Remembers apps that played audio so they can be configured later while silent.
fn remember_apps(state: &mut State_) {
    let now = now_utc_iso();
    let seen: Vec<(String, String)> =
        active_sessions(&state.last_routing).map(|(s, _)| (s.process_name.clone(), display_name_of(s))).collect();
    let known = &mut state.settings.current.known_apps;
    let mut added = false;
    for (process_name, display_name) in seen {
        let entry = KnownApp { process_name, display_name, last_seen_utc: now.clone() };
        match known.iter_mut().find(|k| k.process_name.eq_ignore_ascii_case(&entry.process_name)) {
            Some(existing) => *existing = entry,
            None => {
                known.push(entry);
                added = true;
            }
        }
    }
    if !added {
        return;
    }
    if known.len() > MAX_KNOWN_APPS {
        known.sort_by(|a, b| b.last_seen_utc.cmp(&a.last_seen_utc));
        known.truncate(MAX_KNOWN_APPS);
    }
    state.settings.save();
}

fn find_rule<'a>(state: &'a State_, process_name: &str) -> Option<&'a RoutingRule> {
    state.settings.current.routing_rules.iter().find(|r| r.process_name.eq_ignore_ascii_case(process_name))
}

fn set_rule(state: &mut State_, process_name: &str, role: &str, always: bool) {
    state.settings.current.routing_rules.retain(|r| !r.process_name.eq_ignore_ascii_case(process_name));
    state.settings.current.routing_rules.push(RoutingRule {
        process_name: process_name.to_owned(),
        channel_role: role.to_owned(),
        always,
    });
    state.routed_pids.clear();
    info!("Rule set: {process_name} -> {role} ({})", if always { "always" } else { "next launch" });
    state.settings.save();
}

fn remove_rule(state: &mut State_, process_name: &str) {
    let rules = &mut state.settings.current.routing_rules;
    let before = rules.len();
    rules.retain(|r| !r.process_name.eq_ignore_ascii_case(process_name));
    if rules.len() != before {
        info!("Rule removed: {process_name}");
        state.settings.save();
    }
}

/// Several sessions: the active one (and on a Sonar channel) is what the user hears.
fn main_session<'a>(sessions: &[(&'a AudioSession, &'a DeviceSessions)]) -> Option<(&'a AudioSession, &'a DeviceSessions)> {
    let rank = |s: &AudioSession, d: &DeviceSessions| {
        (if s.state == "active" { 2 } else { 0 }) + i32::from(APP_CHANNEL_ROLES.contains(&d.role.as_str()))
    };
    // max_by_key keeps the last maximum; the .NET version keeps the first.
    sessions.iter().rev().max_by_key(|(s, d)| rank(s, d)).copied()
}

/// For a connected app, the role of the channel it is on (None if outside Sonar);
/// None at the outer level if the app has no audio session.
fn connected_channel(state: &State_, process_name: &str) -> Option<Option<String>> {
    let sessions: Vec<_> =
        active_sessions(&state.last_routing).filter(|(s, _)| s.process_name.eq_ignore_ascii_case(process_name)).collect();
    let (_, device) = main_session(&sessions)?;
    Some(state.channel_options.iter().find(|o| o.device_id == device.device_id).map(|o| o.role.clone()))
}

/// The app list: apps with audio first, then known/ruled apps without audio.
fn build_apps(state: &mut State_) -> Vec<Value> {
    let routing = state.last_routing.clone();
    let mut connected: Vec<(String, Vec<(&AudioSession, &DeviceSessions)>)> = Vec::new();
    for (session, device) in active_sessions(&routing) {
        match connected.iter_mut().find(|(name, _)| name.eq_ignore_ascii_case(&session.process_name)) {
            Some((_, list)) => list.push((session, device)),
            None => connected.push((session.process_name.clone(), vec![(session, device)])),
        }
    }
    let is_connected = |name: &str| connected.iter().any(|(n, _)| n.eq_ignore_ascii_case(name));

    let mut disconnected: Vec<(String, String)> = Vec::new();
    let candidates = state
        .settings
        .current
        .known_apps
        .iter()
        .map(|k| (k.process_name.clone(), k.display_name.clone()))
        .chain(state.settings.current.routing_rules.iter().map(|r| (r.process_name.clone(), r.process_name.clone())));
    for (process_name, name) in candidates {
        if !is_connected(&process_name) && !disconnected.iter().any(|(p, _)| p.eq_ignore_ascii_case(&process_name)) {
            disconnected.push((process_name, name));
        }
    }

    let mut connected_rows: Vec<(String, String, Value)> = Vec::new();
    for (process_name, sessions) in &connected {
        let Some((_, device)) = main_session(sessions) else { continue };
        let name = display_name_of(sessions[0].0);
        let channel = state.channel_options.iter().find(|o| o.device_id == device.device_id).cloned();
        let key = process_name.to_lowercase();
        if let (Some(hint), Some(channel)) = (state.hints.get(&key), &channel)
            && hint.target_role == channel.role
        {
            state.hints.remove(&key);
        }
        let detail = match (state.hints.get(&key), &channel) {
            (Some(hint), _) => hint.text.clone(),
            (None, None) => {
                let device_name = state
                    .last_devices
                    .iter()
                    .find(|d| d.id == device.device_id)
                    .map_or("otro dispositivo", |d| d.friendly_name.as_str());
                format!("Fuera de Sonar · {device_name}")
            }
            (None, Some(_)) => String::new(),
        };
        let mut pids: Vec<u32> = sessions.iter().map(|(s, _)| s.process_id).collect();
        pids.dedup();
        pids.sort_unstable();
        pids.dedup();
        let rule = find_rule(state, process_name);
        let pending = rule.is_some_and(|r| !r.always);
        connected_rows.push((
            name.to_lowercase(),
            process_name.clone(),
            json!({
                "processName": process_name,
                "name": name,
                "connected": true,
                "pids": pids,
                "channelRole": channel.map(|c| c.role),
                "detail": detail,
                "always": rule.is_some_and(|r| r.always),
                "pending": pending,
                "canRemove": pending,
            }),
        ));
    }

    let mut disconnected_rows: Vec<(String, String, Value)> = Vec::new();
    for (process_name, name) in disconnected {
        state.hints.remove(&process_name.to_lowercase());
        let rule = find_rule(state, &process_name);
        let rule_channel =
            rule.and_then(|r| state.channel_options.iter().find(|o| o.role == r.channel_role)).map(|o| (o.role.clone(), o.name.clone()));
        let pending = rule.is_some_and(|r| !r.always);
        let detail = match (&rule_channel, pending) {
            (Some((_, channel)), true) => format!("Sin audio · pasará a {channel} al abrirse"),
            _ => "Sin audio".to_owned(),
        };
        disconnected_rows.push((
            name.to_lowercase(),
            process_name.clone(),
            json!({
                "processName": process_name,
                "name": name,
                "connected": false,
                "pids": [],
                "channelRole": rule_channel.map(|(role, _)| role),
                "detail": detail,
                "always": rule.is_some_and(|r| r.always),
                "pending": pending,
                "canRemove": true,
            }),
        ));
    }

    connected_rows.sort_by(|a, b| a.0.cmp(&b.0));
    disconnected_rows.sort_by(|a, b| a.0.cmp(&b.0));
    connected_rows.into_iter().chain(disconnected_rows).map(|(_, _, v)| v).collect()
}

fn preset_json(p: &ConfigSummary) -> Value {
    json!({ "id": p.id, "name": p.name, "isPreset": p.is_preset, "isFavorite": p.is_favorite })
}

// --- Commands --------------------------------------------------------------------------

type Ctl<'a> = State<'a, Arc<Controller>>;

#[tauri::command]
pub async fn snapshot(ctl: Ctl<'_>) -> CmdResult<Value> {
    ctl.snapshot().await
}

#[tauri::command]
pub async fn poll(ctl: Ctl<'_>) -> CmdResult<Value> {
    ctl.poll().await
}

/// `role`: "master" or a volume role; `volume` in 0..1.
#[tauri::command]
pub async fn set_volume(ctl: Ctl<'_>, role: String, volume: f64) -> CmdResult<()> {
    ctl.require_client()?.set_volume(&role, volume).await.map_err(err)
}

#[tauri::command]
pub async fn set_mute(ctl: Ctl<'_>, role: String, muted: bool) -> CmdResult<()> {
    ctl.require_client()?.set_mute(&role, muted).await.map_err(err)
}

/// `balance`: -1 = all game, 1 = all chat.
#[tauri::command]
pub async fn set_chat_mix(ctl: Ctl<'_>, balance: f64) -> CmdResult<()> {
    ctl.require_client()?.set_chat_mix(balance).await.map_err(err)
}

#[tauri::command]
pub async fn set_output(ctl: Ctl<'_>, redirection: String, device_id: String) -> CmdResult<()> {
    let client = ctl.require_client()?;
    client.set_redirection_device(&redirection, &device_id).await.map_err(err)?;
    let mut state = ctl.state.lock().await;
    if let Some(device) = state.last_devices.iter().find(|d| d.id == device_id).cloned() {
        remember_output(&mut state, &redirection, &device);
    }
    Ok(())
}

#[tauri::command]
pub async fn select_preset(ctl: Ctl<'_>, id: Uuid) -> CmdResult<()> {
    ctl.require_client()?.select_config(id).await.map_err(err)
}

/// Shows or hides media/aux; the endpoint appears/disappears asynchronously.
#[tauri::command]
pub async fn set_channel_enabled(ctl: Ctl<'_>, role: String, enabled: bool) -> CmdResult<()> {
    if !can_disable(&role) {
        return Err(format!("{role} no se puede desactivar"));
    }
    let client = ctl.require_client()?;
    ctl.state.lock().await.channel_enabled.insert(role.clone(), (enabled, Some(Instant::now())));
    client.set_channel_enabled(&role, enabled).await.map_err(err)?;
    tokio::time::sleep(Duration::from_secs(1)).await;
    Ok(())
}

#[tauri::command]
pub async fn set_show_decibels(ctl: Ctl<'_>, show: bool) -> CmdResult<()> {
    let mut state = ctl.state.lock().await;
    if state.settings.current.show_decibels != show {
        state.settings.current.show_decibels = show;
        state.settings.save();
    }
    Ok(())
}

// --- Apps tab

#[tauri::command]
pub async fn app_channel_selected(
    ctl: Ctl<'_>,
    process_name: String,
    role: String,
    pids: Vec<u32>,
    connected: bool,
) -> CmdResult<()> {
    let device_id = {
        let mut state = ctl.state.lock().await;
        let always = find_rule(&state, &process_name).is_some_and(|r| r.always);
        if always {
            set_rule(&mut state, &process_name, &role, true);
        }
        if !connected {
            // No audio session: Windows would ignore the change now, so wait for the next one.
            if !always {
                set_rule(&mut state, &process_name, &role, false);
            }
            return Ok(());
        }
        state.channel_options.iter().find(|o| o.role == role).map(|o| o.device_id.clone())
    };
    let Some(device_id) = device_id else { return Err(format!("El canal {role} no está disponible")) };
    let client = ctl.require_client()?;
    for pid in pids {
        client.route_process("render", &device_id, pid).await.map_err(err)?;
    }
    ctl.inner().check_app_moved(process_name, role).await;
    Ok(())
}

#[tauri::command]
pub async fn app_set_always(ctl: Ctl<'_>, process_name: String, role: Option<String>, always: bool) -> CmdResult<()> {
    let mut state = ctl.state.lock().await;
    if !always {
        remove_rule(&mut state, &process_name);
        return Ok(());
    }
    match role {
        Some(role) => {
            set_rule(&mut state, &process_name, &role, true);
            Ok(())
        }
        None => Err(format!("Elige primero un canal para {process_name}")),
    }
}

/// The ✕ button: cancels a pending change, or forgets an app that is not playing.
#[tauri::command]
pub async fn app_remove(ctl: Ctl<'_>, process_name: String, pending: bool, connected: bool) -> CmdResult<()> {
    let mut state = ctl.state.lock().await;
    if pending {
        remove_rule(&mut state, &process_name);
        return Ok(());
    }
    if connected {
        return Ok(());
    }
    // An "always" rule would bring it straight back, so drop it too.
    state.settings.current.known_apps.retain(|k| !k.process_name.eq_ignore_ascii_case(&process_name));
    state.settings.save();
    remove_rule(&mut state, &process_name);
    Ok(())
}

/// Adds an app that has never played audio yet.
#[tauri::command]
pub async fn app_add(ctl: Ctl<'_>, name: String) -> CmdResult<()> {
    let mut name = name.trim().to_owned();
    if name.to_lowercase().ends_with(".exe") {
        name.truncate(name.len() - 4);
    }
    if name.is_empty() {
        return Ok(());
    }
    let mut state = ctl.state.lock().await;
    if !state.settings.current.known_apps.iter().any(|k| k.process_name.eq_ignore_ascii_case(&name)) {
        state.settings.current.known_apps.push(KnownApp {
            process_name: name.clone(),
            display_name: name,
            last_seen_utc: now_utc_iso(),
        });
        state.settings.save();
    }
    Ok(())
}

// --- Presets tab

/// Replaces a config with the page's edited copy (the whole JSON, see SonarConfig).
#[tauri::command]
pub async fn update_config(ctl: Ctl<'_>, config: Map<String, Value>) -> CmdResult<()> {
    ctl.require_client()?.update_config(&SonarConfig::new(config)).await.map_err(err)
}

/// Creates a config and selects it; the channel's preset list is read again on the next snapshot.
#[tauri::command]
pub async fn create_config(ctl: Ctl<'_>, config: Map<String, Value>) -> CmdResult<()> {
    let client = ctl.require_client()?;
    let vad = config.get("virtualAudioDevice").and_then(Value::as_str).unwrap_or_default().to_owned();
    let result = async {
        let created = client.create_config(&config).await?;
        client.select_config(created.id()).await
    }
    .await;
    ctl.state.lock().await.preset_cache.remove(&vad);
    result.map_err(err)
}

/// Renames a config: `PUT` of the whole config, then the list is read again.
#[tauri::command]
pub async fn rename_config(ctl: Ctl<'_>, config: Map<String, Value>) -> CmdResult<()> {
    let config = SonarConfig::new(config);
    let result = ctl.require_client()?.update_config(&config).await;
    ctl.state.lock().await.preset_cache.remove(config.virtual_audio_device());
    result.map_err(err)
}

/// Never called for built-in presets: Sonar can't recreate them.
#[tauri::command]
pub async fn delete_config(ctl: Ctl<'_>, id: Uuid, vad: String, is_preset: bool) -> CmdResult<()> {
    if is_preset {
        return Err("Los presets de SteelSeries no se pueden borrar".to_owned());
    }
    let result = ctl.require_client()?.delete_config(id).await;
    ctl.state.lock().await.preset_cache.remove(&vad);
    result.map_err(err)
}

#[tauri::command]
pub async fn set_config_favorite(ctl: Ctl<'_>, id: Uuid, vad: String, favorite: bool) -> CmdResult<()> {
    let result = ctl.require_client()?.set_config_favorite(id, favorite).await;
    ctl.state.lock().await.preset_cache.remove(&vad);
    result.map_err(err)
}
