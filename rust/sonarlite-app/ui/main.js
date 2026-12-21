// The window: tabs, status bar, mixer and apps. The preset editor is in presets.js.
// Data comes from the Rust controller (snapshot/poll) and changes go back as commands.

import { LatestValueSender, clamp, el, fmt, invoke, listen, setOptions } from "./util.js";
import { PresetEditor } from "./presets.js";

const POLL_INTERVAL = 2000;
// Ignore server values for a moment after a local change, so a refresh doesn't yank the
// slider back while the user is still dragging it.
const LOCAL_CHANGE_GRACE = 1500;

const state = {
  connected: false,
  showDb: false,
  sonarStatus: "Iniciando Sonar…",
  channels: [],
  channelOptions: [],
};

// --- Status ------------------------------------------------------------------------------

const statusText = document.getElementById("status");
const statusDot = document.getElementById("status-dot");

export function setStatus(text) {
  statusText.textContent = text;
  statusText.title = text;
}

export function reportError(e) {
  setStatus(`Error al hablar con Sonar: ${e}`);
}

function setConnected(connected) {
  state.connected = connected;
  statusDot.classList.toggle("on", connected);
  document.body.classList.toggle("offline", !connected);
  for (const node of document.querySelectorAll("#tab-presets .toolbar button, #tab-presets .toolbar select")) {
    node.disabled = !connected || node.dataset.disabled === "1";
  }
  if (!connected) setStatus(state.sonarStatus);
}

// --- Tabs --------------------------------------------------------------------------------

for (const tab of document.querySelectorAll("[role=tab]")) {
  tab.addEventListener("click", () => {
    for (const other of document.querySelectorAll("[role=tab]")) {
      other.setAttribute("aria-selected", String(other === tab));
      document.getElementById(`tab-${other.dataset.tab}`).hidden = other !== tab;
    }
    if (tab.dataset.tab === "presets") editor.draw();
  });
}

// --- Volume display ------------------------------------------------------------------------

// Windows' audio-taper curve for Sonar's channels, measured at each 1 % step (VolumeCurve).
const DB_PER_PERCENT = [
  -96.00, -67.50, -58.17, -52.44, -48.28, -45.02, -42.34, -40.06, -38.08, -36.33,
  -34.75, -33.33, -32.03, -30.83, -29.72, -28.68, -27.71, -26.80, -25.94, -25.13,
  -24.35, -23.62, -22.92, -22.25, -21.61, -20.99, -20.40, -19.83, -19.28, -18.75,
  -18.24, -17.74, -17.26, -16.80, -16.34, -15.91, -15.48, -15.07, -14.66, -14.27,
  -13.89, -13.51, -13.15, -12.79, -12.44, -12.10, -11.77, -11.45, -11.13, -10.81,
  -10.51, -10.21, -9.91, -9.63, -9.34, -9.06, -8.79, -8.52, -8.26, -8.00,
  -7.75, -7.50, -7.25, -7.01, -6.77, -6.53, -6.30, -6.07, -5.85, -5.63,
  -5.41, -5.19, -4.98, -4.77, -4.57, -4.36, -4.16, -3.96, -3.77, -3.58,
  -3.38, -3.20, -3.01, -2.83, -2.64, -2.47, -2.29, -2.11, -1.94, -1.77,
  -1.60, -1.43, -1.27, -1.10, -0.94, -0.78, -0.62, -0.46, -0.31, -0.15,
  0.00,
];

function volumeText(percent) {
  if (!state.showDb) return `${fmt(percent)} %`;
  if (percent <= 0) return "−∞ dB";
  const i = Math.min(99, Math.floor(percent));
  const f = percent - i;
  return `${fmt(DB_PER_PERCENT[i] + (DB_PER_PERCENT[i + 1] - DB_PER_PERCENT[i]) * f, 1)} dB`;
}

/** Linear gain as % or, when showing dB, as 20·log10. */
function gainText(gain) {
  if (!state.showDb) return `${fmt(gain * 100)} %`;
  return gain <= 0 ? "−∞ dB" : `${fmt(20 * Math.log10(gain), 1)} dB`;
}

/**
 * Same mapping as Sonar's ChatMixService: the balance is rescaled non-linearly and only the
 * opposite side is attenuated (the side the slider moves towards stays at 100 %).
 */
function chatMixGains(balance) {
  const magnitude = Math.abs(balance);
  if (magnitude < 1e-6) return { game: 1, chat: 1 };
  const scaled = (Math.sign(balance) * 2 * magnitude) / (magnitude + 1);
  return { game: clamp(1 - scaled, 0, 1), chat: clamp(1 + scaled, 0, 1) };
}

// --- Mixer -------------------------------------------------------------------------------

/** One mixer column: name, value, slider, mute, output device, preset. */
class ChannelCard {
  constructor(info) {
    this.role = info.role;
    this.name = info.name;
    this.isMaster = info.role === "master";
    this.redirectionId = info.redirectionId;
    this.vad = info.vad;
    this.canDisable = info.canDisable;
    this.volume = 0;
    this.lastLocal = 0;
    this.presets = [];
    this.presetId = null;
    this.sender = new LatestValueSender((v) => invoke("set_volume", { role: this.role, volume: v / 100 }), reportError);

    this.valueLabel = el("div", { class: "value" });
    this.slider = el("input", {
      type: "range", min: "0", max: "100", step: "1",
      oninput: () => {
        this.volume = Number(this.slider.value);
        this.lastLocal = Date.now();
        this.refreshText();
        if (state.connected) this.sender.post(this.volume);
      },
    });
    this.mute = el("button", {
      class: "mute toggle", title: "Silenciar",
      onclick: () => {
        const muted = this.mute.getAttribute("aria-pressed") !== "true";
        this.setMuted(muted);
        this.lastLocal = Date.now();
        invoke("set_mute", { role: this.role, muted }).catch(reportError);
      },
    });
    this.devices = el("select", {
      onchange: () => {
        this.devices.title = this.devices.selectedOptions[0]?.textContent ?? "";
        invoke("set_output", { redirection: this.redirectionId, deviceId: this.devices.value }).catch(reportError);
      },
    });
    this.presetSelect = el("select", {
      title: "Preset de ecualización",
      onchange: () => selectPreset(this, this.presetSelect.value),
    });
    this.node = el("div", { class: "card channel" },
      el("h3", {}, info.name), this.valueLabel,
      el("div", { class: "slider" }, this.slider), this.mute,
      this.isMaster ? null : this.devices, this.isMaster ? null : this.presetSelect);
    this.slider.value = "0";
    this.setMuted(false);
    this.refreshText();
  }

  setMuted(muted) {
    this.mute.setAttribute("aria-pressed", String(muted));
    this.mute.textContent = muted ? "\uE74F" : "\uE767";
  }

  refreshText() {
    this.valueLabel.textContent = volumeText(this.volume);
  }

  applyVolume(volume, muted) {
    if (volume === null || volume === undefined) return;
    if (Date.now() - this.lastLocal < LOCAL_CHANGE_GRACE || this.sender.busy) return;
    this.volume = Math.round(volume * 100);
    this.slider.value = String(this.volume);
    this.setMuted(!!muted);
    this.refreshText();
  }

  applyEnabled(enabled) {
    this.node.hidden = !enabled;
  }

  applyDevices(devices, deviceId) {
    if (document.activeElement === this.devices) return;
    setOptions(this.devices, devices, deviceId, (d) => d.name, (d) => d.id);
    this.devices.title = this.devices.selectedOptions[0]?.textContent ?? "";
  }

  applyPresets(presets, presetId) {
    if (presets) this.presets = presets;
    this.presetId = presetId;
    if (document.activeElement === this.presetSelect) return;
    setOptions(this.presetSelect, this.presets, presetId, presetLabel, (p) => p.id);
  }
}

export const presetLabel = (p) => (p.isFavorite ? `★ ${p.name}` : p.name);

// The controller's channel table (controller.rs CHANNELS), so the mixer shows placeholder
// cards while Sonar starts, like the WPF app does.
const CHANNELS = [
  { role: "game", name: "Juego", redirectionId: "game", vad: "game", canDisable: false },
  { role: "chatRender", name: "Chat", redirectionId: "chat", vad: "chatRender", canDisable: false },
  { role: "media", name: "Media", redirectionId: "media", vad: "media", canDisable: true },
  { role: "aux", name: "Aux", redirectionId: "aux", vad: "aux", canDisable: true },
  { role: "chatCapture", name: "Micrófono", redirectionId: "mic", vad: "chatCapture", canDisable: false },
];

const master = new ChannelCard({ role: "master", name: "Master" });
const mixer = document.getElementById("mixer");
mixer.append(master.node, el("div", { class: "separator" }));

function ensureChannels(infos) {
  if (state.channels.length) return;
  state.channels = infos.map((info) => new ChannelCard(info));
  mixer.append(...state.channels.map((c) => c.node));
  const optional = document.getElementById("optional-channels");
  for (const channel of state.channels.filter((c) => c.canDisable)) {
    channel.enabledBox = el("input", {
      type: "checkbox", checked: true,
      onchange: async () => {
        try {
          await invoke("set_channel_enabled", { role: channel.role, enabled: channel.enabledBox.checked });
          await refreshAll();
        } catch (e) {
          reportError(e);
        }
      },
    });
    optional.append(el("label", {}, channel.enabledBox, channel.name));
  }
  editor.setChannels(state.channels);
}

async function selectPreset(channel, id) {
  try {
    await invoke("select_preset", { id });
    await refreshAll();
  } catch (e) {
    reportError(e);
  }
}

// ChatMix: -100 = all game, 100 = all chat.
const chatMix = {
  card: document.getElementById("chatmix"),
  slider: document.getElementById("chatmix-slider"),
  game: document.getElementById("chatmix-game"),
  chat: document.getElementById("chatmix-chat"),
  lastLocal: 0,
  sender: new LatestValueSender((v) => invoke("set_chat_mix", { balance: v / 100 }), reportError),
};
chatMix.slider.addEventListener("input", () => {
  chatMix.lastLocal = Date.now();
  refreshChatMixText();
  if (state.connected) chatMix.sender.post(Number(chatMix.slider.value));
});

function refreshChatMixText() {
  const gains = chatMixGains(Number(chatMix.slider.value) / 100);
  chatMix.game.textContent = `Juego ${gainText(gains.game)}`;
  chatMix.chat.textContent = `Chat ${gainText(gains.chat)}`;
}

function applyChatMix(mix) {
  if (!mix) return;
  chatMix.card.classList.toggle("dim", !mix.enabled);
  chatMix.slider.disabled = !mix.enabled;
  if (Date.now() - chatMix.lastLocal < LOCAL_CHANGE_GRACE || chatMix.sender.busy) return;
  chatMix.slider.value = String(Math.round(mix.balance * 100));
  refreshChatMixText();
}

const showDb = document.getElementById("show-db");
showDb.addEventListener("change", () => {
  state.showDb = showDb.checked;
  invoke("set_show_decibels", { show: showDb.checked }).catch(reportError);
  for (const channel of [master, ...state.channels]) channel.refreshText();
  refreshChatMixText();
});

// --- Apps --------------------------------------------------------------------------------

const appsList = document.getElementById("apps");
const appRows = new Map();

function appRow(app) {
  const row = {
    node: el("div", { class: "card app" }),
    name: el("span", { class: "name" }),
    detail: el("span", { class: "detail" }),
    channel: el("select"),
    always: el("input", { type: "checkbox" }),
    remove: el("button", { class: "remove" }, "\uE711"),
    app,
  };
  row.channel.addEventListener("change", async () => {
    const a = row.app;
    try {
      await invoke("app_channel_selected", { processName: a.processName, role: row.channel.value, pids: a.pids, connected: a.connected });
    } catch (e) {
      reportError(e);
    }
    await refreshApps();
  });
  row.always.addEventListener("change", async () => {
    const a = row.app;
    const role = row.channel.value || a.channelRole;
    try {
      await invoke("app_set_always", { processName: a.processName, role: role || null, always: row.always.checked });
    } catch (e) {
      setStatus(String(e).replace(a.processName, a.name));
    }
    await refreshApps();
  });
  row.remove.addEventListener("click", async () => {
    const a = row.app;
    await invoke("app_remove", { processName: a.processName, pending: a.pending, connected: a.connected }).catch(reportError);
    await refreshApps();
  });
  row.node.append(row.name, row.detail, row.channel,
    el("label", { title: "Volver a poner la app en este canal cada vez que empiece a sonar" }, row.always, "Siempre"),
    row.remove);
  return row;
}

function applyApps(apps, options) {
  if (!apps) return;
  state.channelOptions = options ?? state.channelOptions;
  const seen = new Set();
  apps.forEach((app, index) => {
    const key = app.processName.toLowerCase();
    seen.add(key);
    let row = appRows.get(key);
    if (!row) {
      row = appRow(app);
      appRows.set(key, row);
    }
    row.app = app;
    row.node.classList.toggle("silent", !app.connected);
    row.name.textContent = app.name;
    row.name.title = app.processName;
    row.detail.textContent = app.detail;
    row.detail.title = app.detail;
    if (document.activeElement !== row.channel) {
      setOptions(row.channel, state.channelOptions, app.channelRole, (o) => o.name, (o) => o.role);
    }
    row.always.checked = app.always;
    row.remove.hidden = !app.canRemove;
    row.remove.title = app.pending ? "Cancelar el cambio pendiente" : "Quitar de la lista";
    if (appsList.children[index] !== row.node) appsList.insertBefore(row.node, appsList.children[index] ?? null);
  });
  for (const [key, row] of appRows) {
    if (!seen.has(key)) {
      row.node.remove();
      appRows.delete(key);
    }
  }
}

document.getElementById("app-add").addEventListener("submit", async (event) => {
  event.preventDefault();
  const input = document.getElementById("app-add-name");
  await invoke("app_add", { name: input.value }).catch(reportError);
  input.value = "";
  await refreshApps();
});

// --- Refresh -----------------------------------------------------------------------------

const editor = new PresetEditor({ reportError, setStatus, refreshAll, isConnected: () => state.connected });

let refreshing = null;

/** Everything (the WPF app's RefreshAllAsync). Concurrent calls share one request. */
export function refreshAll() {
  refreshing ??= (async () => {
    try {
      const snap = await invoke("snapshot");
      state.showDb = snap.showDecibels;
      showDb.checked = snap.showDecibels;
      if (!snap.connected) {
        setConnected(false);
        editor.clear();
        return;
      }
      ensureChannels(snap.channels);
      master.applyVolume(snap.master.volume, snap.master.muted);
      for (const info of snap.channels) {
        const channel = state.channels.find((c) => c.role === info.role);
        if (!channel) continue;
        channel.applyVolume(info.volume, info.muted);
        channel.applyEnabled(info.enabled);
        if (channel.enabledBox && document.activeElement !== channel.enabledBox) channel.enabledBox.checked = info.enabled;
        channel.applyDevices(info.devices, info.deviceId);
        channel.applyPresets(info.presets, info.presetId);
      }
      applyChatMix(snap.chatMix);
      applyApps(snap.apps, snap.channelOptions);
      setConnected(true);
      setStatus("Conectado");
      editor.applySelected(snap.selectedConfigs);
    } catch (e) {
      reportError(e);
    } finally {
      refreshing = null;
    }
  })();
  return refreshing;
}

async function poll() {
  if (!state.connected || refreshing) return;
  try {
    const snap = await invoke("poll");
    if (!snap.connected) return refreshAll();
    master.applyVolume(snap.master.volume, snap.master.muted);
    for (const channel of state.channels) {
      const info = snap.channels[channel.role];
      if (!info) continue;
      channel.applyVolume(info.volume, info.muted);
      channel.applyEnabled(info.enabled);
    }
    applyChatMix(snap.chatMix);
    applyApps(snap.apps, snap.channelOptions);
  } catch (e) {
    reportError(e);
  }
}

async function refreshApps() {
  await poll();
}

// Sonar's events: anything triggers one coalesced refresh; ChatMix applies directly.
let refreshQueued = null;
listen("sonar-changed", () => {
  clearTimeout(refreshQueued);
  refreshQueued = setTimeout(refreshAll, 200);
});
listen("chatmix", (event) => applyChatMix({ balance: event.payload.balance, enabled: event.payload.state === "enabled" }));
listen("status", (event) => {
  state.sonarStatus = event.payload;
  if (!state.connected || event.payload !== "Conectado") setStatus(event.payload);
});

invoke("get_status").then((text) => {
  state.sonarStatus = text;
  setStatus(text);
});
ensureChannels(CHANNELS);
refreshChatMixText();
setConnected(false);
refreshAll();
setInterval(poll, POLL_INTERVAL);
